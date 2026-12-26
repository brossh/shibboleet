//! Work that is broken off, at any point.

use std::future::Future;
use std::pin::{pin, Pin};
use std::task::Poll;

use super::*;
use crate::testing::Line;

/// Lets the work go on for so many steps and drops it then.
async fn steps<F: Future>(count: usize, work: F) -> Option<F::Output> {
    let (mut work, mut left) = (pin!(work), count);
    std::future::poll_fn(move |context| {
        if left == 0 { return Poll::Ready(None); }
        left -= 1;
        work.as_mut().poll(context).map(Some)
    }).await
}

/// All connections are idle and in order, and the server has no others.
async fn at_rest(server: &TestServer, client: &FtpClient) {
    until("all connections come to rest", || {
        let (open, idle) = client.pool().counts();
        open == idle && server.logins() == open
    }).await;
}

type Work = for<'a> fn(&'a FtpClient, &'a Disk, &'a [u8]) -> Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>>;

const WORK: [(&str, Work); 6] = [
    ("list", |client, _, _| Box::pin(async { client.list("/folder").await.map(drop) })),
    ("stat", |client, _, _| Box::pin(async { client.stat("/file").await.map(drop) })),
    ("rename", |client, _, _| Box::pin(async {
        client.rename("/folder/a", "/folder/b").await?;
        client.rename("/folder/b", "/folder/a").await
    })),
    ("small download", |client, disk, _| Box::pin(async { client.download("/file", Some(3000), 0, disk.create("small"), &none).await.map(drop) })),
    ("download", |client, disk, _| Box::pin(async { client.download("/large", None, 0, disk.create("large"), &none).await.map(drop) })),
    ("upload", |client, disk, bytes| Box::pin(async { client.upload(disk.with("up", bytes), 0, bytes.len() as u64, "/up", &none).await.map(drop) })),
];

async fn break_everything_off(settings: Settings) {
    let (server, client) = start(settings).await;
    let (disk, bytes) = (Disk::new(), pattern(MIB));
    server.set("/folder", Item::Folder);
    server.put("/folder/c", *b"c");
    server.put("/file", pattern(3000));
    server.put("/large", bytes.clone());
    for (name, work) in WORK {
        let mut completed = 0;
        for count in 0..400 {
            if name == "rename" { server.put("/folder/a", *b"a"); }
            if steps(count, work(&client, &disk, &bytes)).await.map(|result| result.expect(name)).is_some() { completed += 1; }
            // An answer that belongs to something else would show up here.
            if count % 7 == 0 || completed > 0 {
                let entries = client.list("/folder").await.expect("a listing");
                assert!(entries.iter().any(|entry| entry.name == "c") && entries.len() <= 3, "{name}, {count} steps: {entries:?}");
                assert_eq!(client.stat("/file").await.expect("a file").size, Some(3000), "{name}, {count} steps");
                assert_eq!(client.download("/file", Some(3000), 0, disk.create("check"), &none).await.expect("a download"), 3000);
                assert!(disk.read("check") == pattern(3000), "{name}, {count} steps");
            }
            if completed == 3 { break; }
        }
        assert!(completed > 0, "{name} never came to its end");
        at_rest(&server, &client).await;
    }
    client.upload(disk.with("up", &bytes), 0, bytes.len() as u64, "/up", &none).await.expect("an upload");
    assert!(*server.bytes("/up").expect("a file") == bytes);
    client.download("/large", None, 0, disk.create("large"), &none).await.expect("a download");
    assert!(disk.read("large") == bytes);
    assert!(server.most_logins() <= 8, "{}", server.most_logins());
}

#[tokio::test]
async fn whatever_is_broken_off_the_connections_stay_in_order() {
    break_everything_off(Settings::default()).await;
}

#[tokio::test]
async fn whatever_is_broken_off_the_connections_stay_in_order_with_tls() {
    break_everything_off(Settings { security: Security::Explicit, ..Settings::default() }).await;
}

#[tokio::test]
async fn whatever_is_broken_off_the_connections_stay_in_order_on_a_long_line() {
    break_everything_off(Settings { line: Line { round_trip: millis(3), ..Line::default() }, features: vec!["SIZE", "MDTM", "REST STREAM"], ..Settings::default() }).await;
}

#[tokio::test]
async fn a_transfer_that_is_broken_off_ends_at_the_server_as_well() {
    for security in [Security::None, Security::Explicit] {
        let slow = rule(|_, line| line.starts_with("RETR").then_some(Act::Slow(400_000)));
        let (server, client) = start(Settings { security, rule: slow, ..Settings::default() }).await;
        server.put("/large", pattern(8 * MIB));
        let disk = Disk::new();
        for _ in 0..3 {
            let copy = client.download("/large", Some(8 * MIB as u64), 0, disk.create("x"), &none);
            assert!(tokio::time::timeout(millis(120), copy).await.is_err());
            let begun = Instant::now();
            at_rest(&server, &client).await;
            assert!(begun.elapsed() < millis(700), "{:?}", begun.elapsed());
        }
        assert_eq!(server.count("USER"), 1, "the connection could be used again");
    }
}

#[tokio::test]
async fn a_connection_that_does_not_come_to_rest_is_closed() {
    // The server does not notice that nobody takes its data any more, and does not listen to ABOR either.
    let deaf = rule(|number, line| match line.split(' ').next() {
        Some("RETR") if number == 0 => Some(Act::Ignore),
        Some("ABOR") => Some(Act::Ignore),
        _ => None,
    });
    let (server, client) = start(Settings { rule: deaf, ..Settings::default() }).await;
    server.put("/x", *b"x");
    client.list("/").await.expect("a listing");
    let disk = Disk::new();
    assert!(tokio::time::timeout(millis(100), client.download("/x", Some(1), 0, disk.create("x"), &none)).await.is_err());
    until("the login is given up", || client.pool().counts() == (0, 0) && server.logins() == 0).await;
    assert_eq!(client.list("/").await.expect("a new login").len(), 1);
    assert_eq!(server.count("USER"), 2);
}

#[tokio::test]
async fn abor_helps_when_the_server_does_not_notice_the_end() {
    let slow = rule(|_, line| (line == "RETR /x").then_some(Act::Wait(millis(300))));
    let (server, client) = start(Settings { rule: slow, ..Settings::default() }).await;
    server.put("/x", *b"x");
    client.list("/").await.expect("a listing");
    let disk = Disk::new();
    assert!(tokio::time::timeout(millis(50), client.download("/x", Some(1), 0, disk.create("x"), &none)).await.is_err());
    at_rest(&server, &client).await;
    assert_eq!((server.count("ABOR"), server.count("USER")), (1, 1));
    assert_eq!(client.list("/").await.expect("a listing").len(), 1);
}

#[tokio::test]
async fn a_connection_that_is_out_of_step_after_abor_is_closed() {
    // The transfer still ends by itself, and ABOR gets two answers of its own.
    let chatty = rule(|_, line| match line {
        "RETR /x" => Some(Act::Wait(millis(300))),
        "ABOR" => Some(Act::Say("426 Transfer aborted\r\n226 Abort successful".into())),
        _ => None,
    });
    let (server, client) = start(Settings { rule: chatty, ..Settings::default() }).await;
    server.put("/x", *b"x");
    client.list("/").await.expect("a listing");
    let disk = Disk::new();
    assert!(tokio::time::timeout(millis(50), client.download("/x", Some(1), 0, disk.create("x"), &none)).await.is_err());
    at_rest(&server, &client).await;
    assert_eq!(server.count("ABOR"), 1);
    for _ in 0..3 {
        assert_eq!(client.list("/").await.expect("a listing").len(), 1);
        assert_eq!(client.stat("/x").await.expect("a file").size, Some(1));
    }
}

/// A file that is not whole goes on in the middle, and is broken off at any point.
#[tokio::test]
async fn the_place_in_a_file_is_never_used_for_the_next_one() {
    let bytes = pattern(300_000);
    for (place_for_one, folder, security) in [(false, false, Security::None), (false, true, Security::None), (true, false, Security::None), (true, true, Security::None), (true, true, Security::Explicit)] {
        let server = TestServer::start(Settings { place_for_one, security, line: Line { round_trip: millis(2), ..Line::default() }, ..Settings::default() }).await;
        let mut options = server.options();
        options.connections = 1;
        let client = FtpClient::connect_with(options, quick()).await.expect("a login");
        let disk = Disk::new();
        server.put("/large", bytes.clone());
        let mut completed = 0;
        for count in 0..60 {
            disk.with("large", &bytes[..200_000]);
            let file = File::options().read(true).write(true).open(disk.path("large")).expect("a file");
            if steps(count, client.download("/large", Some(300_000), 200_000, file, &none)).await.is_some() { completed += 1; }
            if folder { client.list("/").await.expect("a listing"); }
            let name = format!("/small{count}");
            client.upload_new(disk.with("small", b"small"), 5, &name, None, &none).await.expect("an upload");
            assert!(*server.bytes(&name).expect("a file") == b"small", "{count} steps, {place_for_one}, {folder}, {security:?}");
            if completed == 2 { break; }
        }
        assert!(completed > 0, "it never came to its end");
        assert!(disk.read("large") == bytes);
    }
}

#[tokio::test]
async fn waiting_for_a_connection_can_be_broken_off() {
    let slow = rule(|_, line| line.starts_with("RETR").then_some(Act::Slow(100_000)));
    let (server, client) = start(Settings { rule: slow, most_logins: 1, features: vec!["SIZE"], ..Settings::default() }).await;
    server.put("/x", pattern(60_000));
    let disk = Disk::new();
    let copy = client.download("/x", Some(60_000), 0, disk.create("x"), &none);
    let others = async {
        until("the copy runs", || server.count("RETR") == 1).await;
        for _ in 0..5 { assert!(tokio::time::timeout(millis(20), client.list("/")).await.is_err()); }
    };
    let (copied, ()) = tokio::join!(copy, others);
    copied.expect("a download");
    server.forget_commands();
    assert_eq!(client.list("/").await.expect("a listing").len(), 1);
    assert_eq!(server.count("LIST"), 1, "nobody waits for the others any more");
}

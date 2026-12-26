//! Many small files at once, as for a folder.

use futures_util::{stream, StreamExt};

use super::*;
use crate::server::FtpOptions;

/// With so many in one task Tokio lets some of them pause at any place, also where a command
/// for later is only handed over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn many_small_files_go_both_ways_without_a_pause() {
    let server = TestServer::start(Settings::default()).await;
    let client = FtpClient::connect(FtpOptions { connections: 9, ..server.options() }).await.expect("a login");
    let (begun, disk) = (Instant::now(), Disk::new());
    let (client, disk) = (&client, &disk);
    let content = |n: usize| pattern(1000 * n + 1);
    let up = stream::iter(0..100).map(|n| async move {
        let bytes = content(n);
        let file = disk.with(&format!("{n}"), &bytes);
        client.upload_dated(file, 0, bytes.len() as u64, &format!("/{n}"), 1_700_000_000 + n as i64, &none).await.expect("an upload");
    });
    up.buffer_unordered(32).collect::<Vec<_>>().await;
    let list = client.list("/").await.expect("a listing");
    assert_eq!(list.len(), 100);
    for entry in list { assert_eq!(entry.modified, entry.name.parse::<i64>().ok().map(|n| 1_700_000_000 + n), "{}", entry.name); }
    let down = stream::iter(0..100).map(|n| async move {
        let name = format!("back {n}");
        client.download(&format!("/{n}"), Some(content(n).len() as u64), 0, disk.create(&name), &none).await.expect("a download");
        assert!(disk.read(&name) == content(n), "{n}");
    });
    down.buffer_unordered(32).collect::<Vec<_>>().await;
    // The shortest time the client waits for an answer in vain is 30 seconds.
    assert!(begun.elapsed() < Duration::from_secs(20), "somebody waited for an answer that does not come");
}

/// The date goes to the server right behind the file. What it answers does not get mixed up
/// with the answers to later commands.
#[tokio::test]
async fn nobody_waits_for_the_date_of_a_file_and_nothing_gets_mixed_up() {
    for (mfmt, refused) in [(true, false), (true, true), (false, false)] {
        let mut settings = Settings::default();
        if !mfmt { settings.features.retain(|feature| *feature != "MFMT"); }
        settings.rule = rule(move |_, line| (refused && line.starts_with("MFMT")).then(|| Act::Say("550 Not today".into())));
        let server = TestServer::start(settings).await;
        let client = FtpClient::connect_with(FtpOptions { connections: 1, ..server.options() }, quick()).await.expect("a login");
        let disk = Disk::new();
        for n in 0..10 {
            let name = format!("/{n}");
            client.upload_dated(disk.with("x", b"hello"), 0, 5, &name, 1_700_000_000, &none).await.expect("an upload");
            // Sometimes another file comes next, sometimes a question.
            if n % 2 == 0 { continue; }
            let entry = client.stat(&name).await.expect("the file");
            assert_eq!((entry.size, entry.modified), (Some(5), Some(if mfmt && !refused { 1_700_000_000 } else { MODIFIED })));
        }
        assert_eq!((server.logins(), server.count("PASS")), (1, 1), "the connection was never given up");
    }
}

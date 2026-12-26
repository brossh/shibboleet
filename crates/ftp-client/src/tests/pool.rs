//! How many logins there are and what becomes of them.

use super::*;

/// Downloads `count` small files at the same time.
async fn copy_many(server: &TestServer, client: &FtpClient, count: usize) -> Vec<crate::Result<u64>> {
    for n in 0..count { server.put(&format!("/many{n}"), pattern(20_000 + n)); }
    let disk = &Disk::new();
    let copies = (0..count).map(|n| async move {
        let name = n.to_string();
        let result = client.download(&format!("/many{n}"), Some(20_000 + n as u64), 0, disk.create(&name), &none).await;
        if result.is_ok() { assert!(disk.read(&name) == pattern(20_000 + n)); }
        result
    });
    futures_util::future::join_all(copies).await
}

#[tokio::test]
async fn more_connections_are_opened_only_when_work_waits() {
    let (server, client) = start(Settings::default()).await;
    for _ in 0..5 { client.list("/").await.expect("a listing"); }
    assert_eq!(server.most_logins(), 1);
    for result in copy_many(&server, &client, 40).await { result.expect("a download"); }
    assert!((3..=8).contains(&server.most_logins()), "{}", server.most_logins());
}

#[tokio::test]
async fn one_connection_is_enough_when_only_one_is_wanted() {
    let server = TestServer::start(Settings::default()).await;
    let mut options = server.options();
    options.connections = 0;
    let client = FtpClient::connect_with(options, quick()).await.expect("a login");
    for result in copy_many(&server, &client, 10).await { result.expect("a download"); }
    assert_eq!(server.most_logins(), 1);
}

#[tokio::test]
async fn a_server_that_lets_nobody_else_in_is_used_with_the_logins_there_are() {
    for refusal in [Refusal::Greeting("421 Too many connections."), Refusal::Login("530 Sorry, the maximum number of clients (2) for this user are already connected."), Refusal::Login("421 Too many users"), Refusal::Reset] {
        let (server, client) = start(Settings { most_logins: 2, refusal, ..Settings::default() }).await;
        for result in copy_many(&server, &client, 30).await { result.expect("a download"); }
        assert_eq!(server.most_logins(), 2, "{refusal:?}");
        let tries = server.count("USER");
        for result in copy_many(&server, &client, 30).await { result.expect("a download"); }
        assert_eq!(server.count("USER"), tries, "it is not asked again and again ({refusal:?})");
    }
}

#[tokio::test]
async fn a_refused_tcp_connection_does_not_disturb_the_ones_that_work() {
    let (server, client) = start(Settings::default()).await;
    server.close_door();
    for result in copy_many(&server, &client, 20).await { result.expect("a download"); }
    assert_eq!(server.most_logins(), 1);
}

#[tokio::test]
async fn after_a_while_a_full_server_is_asked_again() {
    let server = TestServer::start(Settings { most_logins: 1, ..Settings::default() }).await;
    let client = FtpClient::connect_with(server.options(), Limits { crowded: millis(300), ..quick() }).await.expect("a login");
    let connected = || server.commands().iter().map(|(number, _)| *number).max().unwrap_or(0);
    for result in copy_many(&server, &client, 10).await { result.expect("a download"); }
    assert_eq!(connected(), 0, "the greeting already said no");
    // Another program has left, and there is room now.
    server.allow(3);
    tokio::time::sleep(millis(350)).await;
    for result in copy_many(&server, &client, 60).await { result.expect("a download"); }
    assert!(server.most_logins() > 1);
}

#[tokio::test]
async fn whoever_waits_gets_a_login_as_soon_as_there_is_room() {
    let slow = rule(|_, line| (line == "RETR /large").then_some(Act::Slow(100_000)));
    let server = TestServer::start(Settings { most_logins: 1, rule: slow, ..Settings::default() }).await;
    let client = FtpClient::connect_with(server.options(), Limits { crowded: millis(300), keep_alive: millis(900), ..quick() }).await.expect("a login");
    server.put("/large", pattern(300_000));
    let (disk, ended) = (Disk::new(), std::sync::atomic::AtomicBool::new(false));
    let large = async {
        client.download("/large", Some(300_000), 0, disk.create("large"), &none).await.expect("a download");
        ended.store(true, std::sync::atomic::Ordering::SeqCst);
    };
    let small = async {
        until("the large one has the only login", || server.count("RETR") == 1).await;
        let small = client.upload(disk.with("small", b"small"), 0, 5, "/small", &none);
        let leave = async {
            tokio::time::sleep(millis(200)).await;
            server.allow(3);
        };
        tokio::join!(small, leave).0.expect("an upload");
        assert!(!ended.load(std::sync::atomic::Ordering::SeqCst), "nobody had to wait for its end");
    };
    tokio::join!(large, small);
}

#[tokio::test]
async fn a_server_that_never_ends_an_answer_costs_one_login() {
    let endless = rule(|number, line| (number == 0 && line == "EPSV").then(|| Act::Say("x".repeat(200_000))));
    let (server, client) = start(Settings::default()).await;
    server.put("/x", *b"x");
    let disk = Disk::new();
    client.download("/x", Some(1), 0, disk.create("x"), &none).await.expect("a download");
    server.misbehave(endless);
    client.download("/x", Some(1), 0, disk.create("x"), &none).await.expect("a download");
    tokio::time::sleep(millis(50)).await;
    assert_eq!(client.list("/").await.expect("a listing").len(), 1);
    assert_eq!(server.count("USER"), 2);
}

#[tokio::test]
async fn a_wrong_password_is_never_tried_twice() {
    let server = TestServer::start(Settings::default()).await;
    let mut options = server.options();
    options.password = "wrong".to_owned().into();
    let error = FtpClient::connect_with(options, quick()).await.expect_err("a wrong password");
    assert!(matches!(error, FtpError::LoginRefused(_)) && !error.is_temporary(), "{error}");
    assert_eq!(server.count("PASS"), 1);

    // The password was right for the first login and is not any more.
    let changed = rule(|number, line| (number > 0 && line.starts_with("PASS")).then(|| Act::Say("530 Login incorrect.".into())));
    let (server, client) = start(Settings { rule: changed, ..Settings::default() }).await;
    for _ in 0..3 { for result in copy_many(&server, &client, 20).await { result.expect("a download"); } }
    let tries = server.count("PASS");
    assert!(tries <= 1 + 7, "only those that were on their way together: {tries}");
    server.hang_up();
    let error = client.list("/").await.expect_err("nobody gets in any more");
    assert!(matches!(error, FtpError::LoginRefused(_)), "{error}");
    assert_eq!(server.count("PASS"), tries);
}

#[tokio::test]
async fn a_password_that_was_changed_meanwhile_is_tried_by_one_login_only() {
    let changed = || rule(|_, line| line.starts_with("PASS").then(|| Act::Say("530 Login incorrect.".into())));
    for all_are_gone in [false, true] {
        let server = TestServer::start(Settings::default()).await;
        let client = FtpClient::connect_with(server.options(), Limits { spare: millis(50), ..quick() }).await.expect("a login");
        server.misbehave(changed());
        if all_are_gone { server.hang_up(); }
        tokio::time::sleep(millis(100)).await;
        for result in copy_many(&server, &client, 20).await {
            if all_are_gone { assert!(matches!(result, Err(FtpError::LoginRefused(_))), "{result:?}"); } else { result.expect("a download over the old login"); }
        }
        assert_eq!(server.count("PASS"), 1 + 1, "{all_are_gone}");
    }
    // It is still the right one: then the others come at once.
    let server = TestServer::start(Settings::default()).await;
    let client = FtpClient::connect_with(server.options(), Limits { spare: millis(50), ..quick() }).await.expect("a login");
    tokio::time::sleep(millis(100)).await;
    for result in copy_many(&server, &client, 60).await { result.expect("a download"); }
    assert!(server.most_logins() > 2, "{}", server.most_logins());
}

#[tokio::test]
async fn a_server_that_has_moved_is_found_by_its_name() {
    let server = TestServer::start(Settings::default()).await;
    let options = crate::FtpOptions { host: "localhost".into(), ..server.options() };
    let ours = crate::server::Server::new(options, quick()).expect("options");
    // Nobody has this address, it is there for examples only.
    let address = std::net::SocketAddr::from(([192, 0, 2, 1], 21));
    ours.set_found(crate::server::Found { features: Default::default(), home: "/".into(), address, takes_several: true });
    let ours = Arc::new(ours);
    crate::connection::Connection::open(&ours, true).await.expect("a login at the new address");
    assert!(crate::connection::Connection::open(&ours, false).await.is_err(), "the others are still at the old one");
}

#[tokio::test]
async fn a_connection_that_died_while_idle_is_replaced_without_a_word() {
    let (server, client) = start(Settings::default()).await;
    server.put("/x", *b"x");
    let disk = Disk::new();
    for round in 0..3 {
        client.list("/").await.expect("a listing");
        server.hang_up();
        // At once, and also when the end of the connection is known already.
        if round > 0 { tokio::time::sleep(millis(50)).await; }
        client.download("/x", Some(1), 0, disk.create("x"), &none).await.expect("a download");
        server.hang_up();
        client.upload(disk.with("x", b"y"), 0, 1, "/y", &none).await.expect("an upload");
        server.hang_up();
        client.stat("/x").await.expect("a file");
        server.hang_up();
    }
}

#[tokio::test]
async fn a_farewell_after_a_long_silence_is_no_answer_to_the_next_command() {
    let (server, client) = start(Settings::default()).await;
    server.put("/x", *b"x");
    client.list("/").await.expect("a listing");
    server.say_to_all("421 Timeout (600 seconds): closing control connection.");
    tokio::time::sleep(millis(50)).await;
    assert_eq!(client.list("/").await.expect("a listing").len(), 1);
    assert_eq!(server.count("USER"), 2);
}

#[tokio::test]
async fn idle_connections_say_something_and_spare_ones_are_closed() {
    let limits = Limits { keep_alive: millis(270), spare: millis(900), ..quick() };
    let server = TestServer::start(Settings::default()).await;
    let client = FtpClient::connect_with(server.options(), limits).await.expect("a login");
    for result in copy_many(&server, &client, 40).await { result.expect("a download"); }
    let many = server.logins();
    assert!(many > 2);
    until("everyone says something", || server.count("NOOP") >= many).await;
    until("one is left", || server.logins() == 1).await;
    assert_eq!(client.pool().counts(), (1, 1));
    assert_eq!(server.count("QUIT"), many - 1);
    let before = server.count("NOOP");
    until("the last one stays", || server.count("NOOP") >= before + 3).await;
    client.list("/").await.expect("a listing");
    assert_eq!(server.count("USER"), server.most_logins());
}

#[tokio::test]
async fn the_server_is_told_when_the_client_goes() {
    let (server, client) = start(Settings::default()).await;
    for result in copy_many(&server, &client, 20).await { result.expect("a download"); }
    let many = server.logins();
    let clone = client.clone();
    clone.close().await;
    assert_eq!(server.count("QUIT"), many);
    assert!(matches!(client.list("/").await, Err(FtpError::ConnectionLost(_))));

    let (server, client) = start(Settings { security: Security::Explicit, ..Settings::default() }).await;
    drop(client);
    until("the only login ends", || server.logins() == 0).await;
    assert_eq!(server.count("QUIT"), 1);
}

#[tokio::test]
async fn folders_open_while_all_other_connections_copy() {
    let slow = rule(|_, line| line.starts_with("RETR").then_some(Act::Slow(200_000)));
    let server = TestServer::start(Settings { rule: slow, ..Settings::default() }).await;
    let mut options = server.options();
    options.connections = 4;
    let client = FtpClient::connect_with(options, quick()).await.expect("a login");
    for n in 0..12 { server.put(&format!("/{n}"), pattern(100_000)); }
    let disk = Disk::new();
    let copies = futures_util::future::join_all((0..12).map(|n| {
        let (client, file) = (client.clone(), disk.create(&n.to_string()));
        tokio::spawn(async move { client.download(&format!("/{n}"), Some(100_000), 0, file, &none).await })
    }));
    until("the copies run", || server.count("RETR") >= 3).await;
    for _ in 0..5 {
        let begun = Instant::now();
        client.list("/").await.expect("a listing");
        assert!(begun.elapsed() < millis(250), "{:?}", begun.elapsed());
    }
    assert!(server.count("RETR") < 12, "the copies are not done yet");
    for copy in copies.await { copy.expect("a task").expect("a download"); }
    assert_eq!(server.most_logins(), 4);
}

#[tokio::test]
async fn a_folder_opens_during_a_long_download_with_only_one_login() {
    let slow = rule(|_, line| line.starts_with("RETR").then_some(Act::Slow(1_000_000)));
    let (server, client) = start(Settings { rule: slow, most_logins: 1, ..Settings::default() }).await;
    let (disk, bytes) = (Disk::new(), pattern(2 * MIB));
    server.put("/large", bytes.clone());
    let (other, file) = (client.clone(), disk.create("large"));
    let copy = tokio::spawn(async move { other.download("/large", Some(2 * MIB as u64), 0, file, &none).await });
    until("the copy runs", || server.count("RETR") >= 1).await;
    tokio::time::sleep(millis(200)).await;
    let begun = Instant::now();
    assert_eq!(client.list("/").await.expect("a listing").len(), 1);
    assert!(begun.elapsed() < millis(700), "{:?}", begun.elapsed());
    assert!(!copy.is_finished());
    copy.await.expect("a task").expect("a download");
    assert!(disk.read("large") == bytes);
    assert_eq!(server.count("RETR"), 2, "it went on where it was");
}

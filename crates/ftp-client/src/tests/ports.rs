//! Data connections: how the client finds them, and what it does without.

use super::*;

#[tokio::test]
async fn the_address_in_a_pasv_answer_is_ignored() {
    let (server, client) = start(Settings { epsv: false, pasv_address: [10, 1, 2, 3], ..Settings::default() }).await;
    server.put("/x", *b"x");
    for _ in 0..3 { assert_eq!(client.list("/").await.expect("a listing").len(), 1); }
    assert_eq!((server.count("EPSV"), server.count("PASV")), (1, 3), "EPSV is asked for only once");
}

#[tokio::test]
async fn pasv_is_used_when_nobody_can_be_reached_with_epsv() {
    // As behind a router that does not know EPSV: the port is closed.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("a port").local_addr().expect("an address").port();
    let lie = rule(move |_, line| (line == "EPSV").then(|| Act::Say(format!("229 Entering Extended Passive Mode (|||{closed}|)"))));
    let server = TestServer::start(Settings { rule: lie, ..Settings::default() }).await;
    // Windows needs two seconds to find out that a port is closed.
    let client = FtpClient::connect_with(server.options(), Limits { login: millis(6000), ..quick() }).await.expect("a login");
    server.put("/x", *b"x");
    for _ in 0..3 { assert_eq!(client.list("/").await.expect("a listing").len(), 1); }
    assert_eq!(server.count("EPSV"), 1);
}

#[tokio::test]
async fn small_files_need_no_question_but_the_one_for_the_file() {
    let (server, client) = start(Settings::default()).await;
    let disk = Disk::new();
    client.list("/").await.expect("a listing");
    server.forget_commands();
    for n in 0..5 {
        client.upload(disk.with("x", b"small"), 0, 5, &format!("/{n}"), &none).await.expect("an upload");
        client.download(&format!("/{n}"), Some(5), 0, disk.create("y"), &none).await.expect("a download");
    }
    let asked: Vec<String> = server.commands().into_iter().map(|(_, line)| line).filter(|line| line != "EPSV").collect();
    let expected: Vec<String> = (0..5).flat_map(|n| [format!("STOR /{n}"), format!("RETR /{n}")]).collect();
    assert_eq!(asked, expected);
}

#[tokio::test]
async fn a_server_that_answers_an_empty_folder_without_a_connection_is_understood() {
    let nothing = rule(|_, line| line.starts_with("MLSD").then(|| Act::Say("226 Nothing here".into())));
    let (_server, client) = start(Settings { rule: nothing, ..Settings::default() }).await;
    assert!(client.list("/").await.expect("a listing").is_empty());
    assert!(client.list("/").await.expect("a listing").is_empty());
}

#[tokio::test]
async fn a_server_that_loses_one_of_several_commands_is_asked_one_after_the_other() {
    // Without MLST several questions about one file go out together; here only the first one is seen.
    // It says about itself that it is one of the modern ones.
    let server = TestServer::start(Settings { single: true, ..Settings::default() }).await;
    let client = FtpClient::connect_with(server.options(), Limits { login: millis(1200), ..quick() }).await.expect("a login");
    assert_eq!((client.list("/").await.expect("a listing").len(), server.count("USER")), (0, 2));
    let (server, client) = start(Settings { features: vec!["SIZE", "MDTM"], single: true, ..Settings::default() }).await;
    server.put("/x", *b"x");
    assert_eq!(client.stat("/x").await.expect("a file").size, Some(1));
    server.forget_commands();
    let begun = Instant::now();
    assert_eq!(client.stat("/x").await.expect("a file").modified, Some(MODIFIED));
    assert!(begun.elapsed() < millis(500), "{:?}", begun.elapsed());
}

#[tokio::test]
async fn a_refusal_is_told_at_once_and_the_connection_goes_on() {
    let refuse = rule(|_, line| (line == "RETR /secret").then(|| Act::Say("550 Permission denied.".into())));
    for security in [Security::None, Security::Explicit] {
        let (server, client) = start(Settings { rule: refuse.clone(), security, ..Settings::default() }).await;
        server.put("/secret", *b"x");
        server.put("/open", *b"x");
        let disk = Disk::new();
        let begun = Instant::now();
        for _ in 0..5 {
            let error = client.download("/secret", Some(1), 0, disk.create("x"), &none).await.expect_err("it is secret");
            assert!(matches!(error, FtpError::PermissionDenied(_)) && error.to_string().contains("permission denied"), "{error}");
        }
        client.download("/open", Some(1), 0, disk.create("x"), &none).await.expect("a download");
        assert!(begun.elapsed() < Duration::from_secs(1), "{:?}", begun.elapsed());
        assert_eq!(server.count("USER"), 1);
    }
}

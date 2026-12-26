//! TLS: whom we trust, and data connections that take up the session of their login.

use super::*;
use crate::testing::certificate_sha256;

fn tls() -> Settings { Settings { security: Security::Explicit, ..Settings::default() } }

/// Listings, a download and an upload, more than a login has TLS sessions for.
async fn work(server: &TestServer, client: &FtpClient) {
    let (disk, bytes) = (Disk::new(), pattern(300_000));
    server.put("/file", bytes.clone());
    for round in 0..4 {
        assert!(!client.list("/").await.expect("a listing").is_empty());
        client.download("/file", None, 0, disk.create("down"), &none).await.expect("a download");
        assert!(disk.read("down") == bytes);
        client.upload(disk.with("up", &bytes), 0, bytes.len() as u64, &format!("/up{round}"), &none).await.expect("an upload");
        assert!(*server.bytes(&format!("/up{round}")).expect("a file") == bytes);
    }
}

#[tokio::test]
async fn data_connections_take_up_the_session_of_their_login() {
    for tls12_only in [false, true] {
        for security in [Security::Explicit, Security::Implicit] {
            let (server, client) = start(Settings { security, tls12_only, ..Settings::default() }).await;
            work(&server, &client).await;
            assert_eq!(server.most_logins(), 1, "no login was lost ({security:?}, only TLS 1.2: {tls12_only})");
        }
    }
}

#[tokio::test]
async fn several_logins_each_use_their_own_session() {
    for tls12_only in [false, true] {
        let (server, client) = start(Settings { tls12_only, ..tls() }).await;
        for n in 0..24 { server.put(&format!("/{n}"), pattern(50_000 + n)); }
        let disk = Disk::new();
        let (client, disk) = (&client, &disk);
        let copies = (0..24).map(|n| async move {
            let name = n.to_string();
            client.download(&format!("/{n}"), Some(50_000 + n as u64), 0, disk.create(&name), &none).await.expect("a download");
            assert!(disk.read(&name) == pattern(50_000 + n));
        });
        futures_util::future::join_all(copies).await;
        assert!(server.most_logins() > 2, "{}", server.most_logins());
        assert_eq!(server.count("USER"), server.most_logins(), "none was refused and replaced");
    }
}

#[tokio::test]
async fn a_server_that_gives_too_few_sessions_is_used_with_tls_1_2() {
    for sessions in [(1, 0), (0, 0)] {
        let (server, client) = start(Settings { sessions, ..tls() }).await;
        work(&server, &client).await;
        assert!(server.count("USER") <= 2, "one new login is enough: {}", server.count("USER"));
    }
}

#[tokio::test]
async fn a_line_that_breaks_while_it_is_being_secured_is_only_a_lost_connection() {
    // During the login.
    let once = |name: &'static str, act: Act| {
        let done = std::sync::atomic::AtomicBool::new(false);
        rule(move |_, line| (line.starts_with(name) && !done.swap(true, std::sync::atomic::Ordering::SeqCst)).then(|| act.clone()))
    };
    let server = TestServer::start(Settings { rule: once("AUTH", Act::Vanish), ..tls() }).await;
    let error = FtpClient::connect_with(server.options(), quick()).await.expect_err("a broken line");
    assert!(error.is_temporary(), "{error}");
    let client = FtpClient::connect_with(server.options(), quick()).await.expect("a login");
    // And during a copy: the next connection does it, and need not be an old version of TLS.
    let (disk, bytes) = (Disk::new(), pattern(300_000));
    server.put("/x", bytes.clone());
    server.misbehave(once("RETR", Act::Break));
    client.download("/x", None, 0, disk.create("x"), &none).await.expect("a download");
    assert!(disk.read("x") == bytes);
    server.misbehave(once("STOR", Act::Break));
    client.upload(disk.with("y", &bytes), 0, bytes.len() as u64, "/y", &none).await.expect("an upload");
    assert!(*server.bytes("/y").expect("a file") == bytes);
    assert!(!client.pool().server.learned().old_tls);
}

#[tokio::test]
async fn an_unknown_certificate_is_shown_and_can_be_accepted() {
    let server = TestServer::start(tls()).await;
    let mut options = server.options();
    options.pinned_sha256 = None;
    let error = FtpClient::connect_with(options.clone(), quick()).await.expect_err("nobody has signed it");
    let FtpError::UntrustedCertificate { sha256, .. } = &error else { panic!("{error}") };
    assert_eq!(*sha256, certificate_sha256());
    assert!(error.to_string().contains("D4:1C:AE:01:86:6D"), "{error}");
    assert!(!error.is_temporary());
    assert_eq!(server.count("USER") + server.count("PASS"), 0, "neither the name nor the password was told");

    options.pinned_sha256 = Some(*sha256);
    FtpClient::connect_with(options.clone(), quick()).await.expect("a login").list("/").await.expect("a listing");
    options.pinned_sha256 = Some([7; 32]);
    let error = FtpClient::connect_with(options, quick()).await.expect_err("another certificate");
    assert!(matches!(error, FtpError::UntrustedCertificate { sha256, .. } if sha256 == certificate_sha256()), "{error}");
}

#[tokio::test]
async fn nothing_is_sent_unprotected_when_the_server_refuses_tls() {
    for (command, answer) in [("AUTH", "502 Command not implemented"), ("AUTH", "534 Policy requires no SSL"), ("PROT", "536 Not here"), ("PROT", "500 What?")] {
        let refuse = rule(move |_, line| line.starts_with(command).then(|| Act::Say(answer.into())));
        let server = TestServer::start(Settings { rule: refuse, ..tls() }).await;
        let error = FtpClient::connect_with(server.options(), quick()).await.expect_err("no protection");
        assert!(matches!(error, FtpError::Tls(_)), "{error}");
        if command == "AUTH" { assert_eq!(server.count("USER") + server.count("PASS"), 0); }
    }
    // A server without TLS, on the other hand, does not understand implicit TLS at all.
    let server = TestServer::start(Settings::default()).await;
    let mut options = server.options();
    options.security = Security::Implicit;
    let error = FtpClient::connect_with(options, quick()).await.expect_err("no protection");
    assert!(matches!(error, FtpError::Tls(_) | FtpError::Timeout(_)), "{error}");
    assert_eq!(server.count("USER"), 0);
}

#[tokio::test]
async fn answers_from_before_the_protection_are_not_believed() {
    let smuggle = rule(|_, line| (line == "AUTH TLS").then(|| Act::Say("234 Go ahead\r\n331 Password in the clear, please".into())));
    let server = TestServer::start(Settings { rule: smuggle, ..tls() }).await;
    let error = FtpClient::connect_with(server.options(), quick()).await.expect_err("somebody is in between");
    assert!(matches!(error, FtpError::Protocol(_)), "{error}");
    assert_eq!(server.count("USER") + server.count("PASS"), 0);
}

//! Files as root, against a server with a stand-in for sudo.

use std::sync::{Arc, Mutex};

use ssh_transport::{testing, ConnectOptions, Credentials, HostKeyPolicy, KnownHosts, SshSession};

#[tokio::test(flavor = "multi_thread")]
async fn files_are_reached_as_root_with_the_right_password_only() {
    if !testing::shell_available() || !testing::sftp_server_available() { return; }
    let home = tempfile::tempdir().unwrap();
    let _sudo = testing::install_sudo(home.path());
    std::fs::write(home.path().join("a.txt"), b"contents").unwrap();
    let port = testing::spawn_shell_server(home.path()).await;
    let mut options = ConnectOptions::new("127.0.0.1", port, "u");
    options.host_key_policy = HostKeyPolicy::TrustOnFirstUse;
    let known = Arc::new(Mutex::new(KnownHosts::in_memory()));
    let session = SshSession::connect(options, &Credentials::password(testing::PASSWORD), known).await.unwrap();

    let secret = |text: &str| Some(zeroize::Zeroizing::new(text.to_owned()));
    let root = session.with_root_files(secret(testing::SUDO_PASSWORD));
    assert!(root.has_root_files() && !session.has_root_files());
    let files = root.sftp().await.unwrap();
    // The SFTP server of Git for Windows names files in its own way.
    let path = format!("{}/a.txt", files.canonicalize(".").await.unwrap());
    assert_eq!(files.read_file(&path).await.unwrap(), b"contents");

    let started = std::time::Instant::now();
    let error = session.with_root_files(secret("wrong")).sftp().await.unwrap_err().to_string();
    assert!(error.contains("sudo authentication failed"), "{error}");
    assert!(!error.contains("wrong"));
    let error = session.with_root_files(None).sftp().await.unwrap_err().to_string();
    assert!(error.contains("sudo requires a password"), "{error}");
    assert!(started.elapsed().as_secs() < 15);
}

//! A test that ends in the middle of a command must not wait for it. The shell of Git for
//! Windows starts a program by copying itself; a copy whose original was stopped right
//! then waits 300 seconds for it and keeps the output open.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ssh_transport::{testing, ConnectOptions, Credentials, HostKeyPolicy, KnownHosts, SshSession};

/// Stop a server `after` this time in a command, and say how long the end took.
fn cut_off(after: Duration) -> Duration {
    let home = tempfile::tempdir().expect("a folder");
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
    runtime.block_on(async {
        let port = testing::spawn_shell_server(home.path()).await;
        let known = Arc::new(Mutex::new(KnownHosts::in_memory()));
        let mut options = ConnectOptions::new("127.0.0.1", port, "u");
        options.host_key_policy = HostKeyPolicy::TrustOnFirstUse;
        let session = SshSession::connect(options, &Credentials::password(testing::PASSWORD), known).await.expect("connect");
        for _ in 0..3 {
            let session = session.clone();
            tokio::spawn(async move { let _ = session.exec("rm -f file && rm -rf nothing-here && rm -f file && rm -f file").await; });
        }
        tokio::time::sleep(after).await;
    });
    let started = Instant::now();
    drop(runtime);
    started.elapsed()
}

#[test]
fn a_command_cut_off_in_the_middle_does_not_hold_up_the_end() {
    if !testing::shell_available() { return; }
    let rounds: u64 = std::env::var("ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(12);
    let work: Vec<_> = (0..4u64).map(|line| std::thread::spawn(move || {
        (0..rounds).filter(|n| n % 4 == line).map(|n| { let after = 20 + n * 37 % 140; (after, cut_off(Duration::from_millis(after))) }).collect::<Vec<_>>()
    })).collect();
    let ends: Vec<_> = work.into_iter().flat_map(|w| w.join().expect("round")).collect();
    let slow: Vec<_> = ends.iter().filter(|(_, took)| *took > Duration::from_secs(10)).collect();
    assert!(slow.is_empty(), "{} of {} ends waited: {slow:?}", slow.len(), ends.len());
}

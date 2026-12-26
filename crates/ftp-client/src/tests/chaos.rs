//! Much at the same time over a line where everything breaks now and then.
//! Whatever succeeds has to be right.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

use super::*;
use crate::testing::Line;

/// Lets something go wrong with every so many commands, always in the same way for the same seed.
fn trouble(seed: u64, one_in: u64) -> Option<Rule> {
    let count = AtomicU64::new(seed * 1_000_003 + 17);
    rule(move |_, line| {
        let dice = count.fetch_add(1, SeqCst).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29).wrapping_mul(0xBF58_476D_1CE4_E5B9) >> 33;
        if !dice.is_multiple_of(one_in) { return None; }
        let (dice, after) = (dice / one_in, dice % 700_000);
        Some(match dice % 7 {
            0 => Act::HangUp,
            1 if line.starts_with("PASS") => Act::Say("421 Too many users".into()),
            1 => Act::Say("421 Going down for a moment".into()),
            2 if line.starts_with("RETR") => Act::Vanish,
            2 | 3 => Act::Cut(after),
            4 => Act::Stall(after),
            5 => Act::Ignore,
            _ => Act::Wait(millis(after % 60)),
        })
    })
}

/// As the app does it: what may be over in a moment is tried again.
async fn again<T, F: std::future::Future<Output = crate::Result<T>>>(what: &str, work: impl Fn() -> F) -> T {
    for _ in 0..40 {
        match work().await {
            Ok(value) => return value,
            Err(error) => assert!(error.is_temporary(), "{what}: {error}"),
        }
    }
    panic!("{what} never succeeded");
}

async fn survive(seed: u64, security: Security) {
    let line = if seed.is_multiple_of(2) { Line::default() } else { Line { round_trip: millis(6), window: 256 * 1024, rate: 0 } };
    let most_logins = if seed.is_multiple_of(3) { 4 } else { usize::MAX };
    let server = TestServer::start(Settings { security, line, most_logins, ..Settings::default() }).await;
    let limits = Limits { login: millis(1500), reply: millis(500), data: millis(1600), settle: millis(200), crowded: millis(400), ..Limits::default() };
    let client = again("the first login", || FtpClient::connect_with(server.options(), limits)).await;
    server.set("/up", Item::Folder);
    let large = pattern(20 * MIB + 77);
    server.put("/large", large.clone());
    for n in 0..30 { server.put(&format!("/{n}"), pattern(60_000 + n)); }
    server.misbehave(trouble(seed, 12));
    let (disk, client, large) = (&Disk::new(), &client, &large);
    let downloads = futures_util::future::join_all((0..30).map(|n| async move {
        let (name, remote, size) = (format!("down{n}"), format!("/{n}"), 60_000 + n as u64);
        again("a small download", || client.download(&remote, Some(size).filter(|_| n % 2 == 0), 0, disk.create(&name), &none)).await;
        assert!(disk.read(&name) == pattern(60_000 + n), "download {n} is wrong");
    }));
    let uploads = futures_util::future::join_all((0..20).map(|n| async move {
        let bytes = pattern(80_000 + n);
        let (name, remote) = (format!("up{n}"), format!("/up/{n}"));
        disk.with(&name, &bytes);
        let open = || File::open(disk.path(&name)).expect("a file");
        again("an upload", || client.upload(open(), 0, bytes.len() as u64, &remote, &none)).await;
    }));
    let big = async {
        disk.create("large");
        let done = AtomicU64::new(0);
        again("the large download", || async {
            // It goes on where the last one has ended.
            let from = done.load(SeqCst);
            let file = File::options().read(true).write(true).open(disk.path("large")).expect("a file");
            client.download("/large", Some(large.len() as u64), from, file, &|value| done.store(value, SeqCst)).await
        }).await;
        assert!(disk.read("large") == *large, "the large file is wrong");
    };
    let folders = async {
        for _ in 0..20 {
            let entries = again("a listing", || client.list("/up")).await;
            assert!(entries.iter().all(|entry| entry.kind == Kind::File), "{entries:?}");
            assert_eq!(again("a file", || client.stat("/7")).await.size, Some(60_007));
        }
    };
    tokio::join!(downloads, uploads, big, folders);
    server.misbehave(None);
    for n in 0..20 { assert!(*server.bytes(&format!("/up/{n}")).expect("a file") == pattern(80_000 + n), "upload {n} is wrong"); }
    until("all connections come to rest", || { let (open, idle) = client.pool().counts(); open == idle }).await;
    assert_eq!(client.list("/up").await.expect("a listing").len(), 20);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_succeeds_is_right_although_everything_breaks_now_and_then() {
    let seeds = std::env::var("CHAOS").ok().and_then(|text| text.split_once('-').and_then(|(a, b)| Some(a.parse().ok()?..b.parse().ok()?))).unwrap_or(0..2);
    for seed in seeds {
        for security in [Security::None, Security::Explicit] {
            let begun = Instant::now();
            survive(seed, security).await;
            println!("seed {seed}, {security:?}: {:?}", begun.elapsed());
        }
    }
}

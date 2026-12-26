//! Copies over several connections, against the real sftp-server and over a line that is
//! as long as one between two continents.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ssh_transport::bulk::{Connect, Lane, Lanes, Origin, Pulled, Seen, Store, Stored};
use ssh_transport::sftp::Mode;
use ssh_transport::testing::{self, remote_path, Line, Relay};
use ssh_transport::{ConnectOptions, Credentials, HostKeyPolicy, KnownHosts, SshSession, TransportError};

const MB: usize = 1024 * 1024;

fn pattern(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

struct Stand {
    lanes: Lanes,
    relay: Relay,
    logins: Arc<AtomicUsize>,
    folder: testing::Folder,
}

impl Stand {
    async fn new(line: Line, most: usize) -> Self {
        let folder = testing::Folder::new();
        for name in ["here", "there"] { std::fs::create_dir(folder.path().join(name)).expect("folder"); }
        let port = testing::spawn_openssh(folder.path()).await;
        let relay = testing::relay(port, line);
        let known = Arc::new(Mutex::new(KnownHosts::in_memory()));
        let mut options = ConnectOptions::new("127.0.0.1", relay.port, "u");
        options.host_key_policy = HostKeyPolicy::TrustOnFirstUse;
        let home = SshSession::connect(options.clone(), &Credentials::password(testing::PASSWORD), known.clone()).await.expect("connect");
        let logins = Arc::new(AtomicUsize::new(0));
        let count = logins.clone();
        let connect: Connect = Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            let (options, known) = (options.clone().for_files(), known.clone());
            Box::pin(async move { SshSession::connect(options, &Credentials::password(testing::PASSWORD), known).await })
        });
        Self { folder, relay, lanes: Lanes::new(home, Some(connect), most), logins }
    }

    fn here(&self, name: &str) -> PathBuf { self.folder.path().join("here").join(name) }
    fn there(&self, name: &str) -> PathBuf { self.folder.path().join("there").join(name) }

    async fn seen(&self, name: &str) -> Seen {
        let lane = self.lanes.lane(false).await.expect("lane");
        Seen::of(&lane.sftp().stat(&remote_path(&self.there(name))).await.expect("stat"))
    }

    async fn pull(&self, name: &str, from: u64, seen: Seen, told: &mut (dyn FnMut(u64) + Send)) -> Result<Pulled, TransportError> {
        let local = self.here(name);
        let file = File::options().write(true).create(true).truncate(false).open(&local).expect("local file");
        let mut last = from;
        self.lanes.pull(&remote_path(&self.there(name)), &local, file, from, seen, &mut |done, _| {
            assert!(done >= last, "went back from {last} to {done}");
            last = done;
            told(done);
        }).await
    }

    async fn push(&self, name: &str, from: u64, told: &mut (dyn FnMut(u64) + Send)) -> Result<(), TransportError> {
        let (local, remote) = (self.here(name), remote_path(&self.there(name)));
        let file = File::open(&local).expect("local file");
        let size = file.metadata().expect("size").len();
        let lane = self.lanes.lane(true).await?;
        let handle = lane.sftp().open(&remote, if from == 0 { Mode::CreateNew } else { Mode::WriteExisting }).await?;
        let mut last = from;
        let (lane, handle) = self.lanes.push(lane, handle, &remote, &local, file, from, size, &mut |done, total| {
            assert!(done >= last && total == Some(size), "went back from {last} to {done}");
            last = done;
            told(done);
        }).await?;
        lane.requests().close(handle).await
    }
}

fn same(a: &Path, b: &Path) { assert!(std::fs::read(a).expect("read") == std::fs::read(b).expect("read"), "{} and {} differ", a.display(), b.display()); }

macro_rules! needs_a_server { () => { if !testing::sftp_server_available() { eprintln!("no sftp-server here"); return; } } }

#[tokio::test(flavor = "multi_thread")]
async fn a_large_file_goes_over_several_connections_and_arrives_whole() {
    needs_a_server!();
    let stand = Stand::new(Line::of(30), 4).await;
    std::fs::write(stand.there("down"), pattern(150 * MB, 1)).expect("write");
    let seen = stand.seen("down").await;
    let mut last = 0;
    let pulled = stand.pull("down", 0, seen, &mut |done| last = done).await.expect("pull");
    assert!(matches!(pulled, Pulled::Done { end, .. } if end == 150 * MB as u64), "{pulled:?}");
    assert_eq!(last, 150 * MB as u64);
    same(&stand.here("down"), &stand.there("down"));
    let down = stand.logins.load(Ordering::Relaxed);
    assert!((1..=4).contains(&down), "{down} connections were opened");
    let first = stand.relay.moved(0);
    assert!(first < 100 * MB as u64, "the terminal's connection carried {first} bytes");

    std::fs::write(stand.here("up"), pattern(150 * MB, 2)).expect("write");
    stand.push("up", 0, &mut |_| ()).await.expect("push");
    same(&stand.here("up"), &stand.there("up"));
    assert!(stand.logins.load(Ordering::Relaxed) <= 4);
}

impl Stand {
    /// Copy `name` from here to another server, the first `from` bytes of which are there.
    async fn hand_to(&self, other: &Stand, name: &str, seen: Seen, from: u64, told: &mut (dyn FnMut(u64) + Send)) -> Result<bool, TransportError> {
        let (path, target) = (remote_path(&self.there(name)), remote_path(&other.there(name)));
        let lane = other.lanes.lane(true).await?;
        let handle = lane.sftp().open(&target, if from == 0 { Mode::CreateNew } else { Mode::WriteExisting }).await?;
        let mut last = from;
        let open = other.lanes.push_from(Origin { lanes: &self.lanes, path: &path, seen }, lane, handle, &target, from, &mut |done, _| {
            assert!(done >= last, "went back from {last} to {done}");
            last = done;
            told(done);
        }).await?;
        let Some((lane, handle)) = open else { return Ok(false) };
        lane.requests().close(handle).await?;
        Ok(true)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_goes_from_one_server_to_another_without_a_stop_here() {
    needs_a_server!();
    let (a, b) = tokio::join!(Stand::new(Line { rate: Some(30e6), ..Line::of(20) }, 3), Stand::new(Line { rate: Some(30e6), ..Line::of(20) }, 3));
    std::fs::write(a.there("big"), pattern(40 * MB, 5)).expect("write");
    let seen = a.seen("big").await;
    assert!(a.hand_to(&b, "big", seen, 0, &mut |_| ()).await.expect("copy"));
    same(&a.there("big"), &b.there("big"));
    assert_eq!(std::fs::read_dir(a.folder.path().join("here")).expect("list").count(), 0);

    // The rest of one that stopped, and one that is another file by now.
    File::options().write(true).open(b.there("big")).expect("open").set_len(7 * MB as u64 + 13).expect("cut");
    assert!(a.hand_to(&b, "big", seen, 7 * MB as u64 + 13, &mut |_| ()).await.expect("copy"));
    same(&a.there("big"), &b.there("big"));
    std::fs::write(a.there("big"), pattern(30 * MB, 6)).expect("write");
    assert!(!a.hand_to(&b, "big", seen, 9, &mut |_| ()).await.expect("copy"), "it was noticed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_of_either_server_may_break_during_a_copy_between_them() {
    needs_a_server!();
    let line = Line { rate: Some(30e6), ..Line::of(20) };
    let (a, b) = tokio::join!(Stand::new(line, 3), Stand::new(line, 3));
    let (a, b) = (Arc::new(a), Arc::new(b));
    std::fs::write(a.there("big"), pattern(80 * MB, 7)).expect("write");
    let done = Arc::new(AtomicU64::new(0));
    let (one, two, seen_done) = (a.clone(), b.clone(), done.clone());
    let breaking = tokio::spawn(async move {
        for (stand, after) in [(one, 15), (two, 30)] {
            while seen_done.load(Ordering::Relaxed) < after * MB as u64 || stand.relay.made() < 2 { tokio::time::sleep(Duration::from_millis(5)).await; }
            stand.relay.cut(stand.relay.made() - 1);
        }
    });
    let seen = a.seen("big").await;
    assert!(a.hand_to(&b, "big", seen, 0, &mut |at| done.store(at, Ordering::Relaxed)).await.expect("copy"));
    breaking.await.expect("both were cut");
    same(&a.there("big"), &b.there("big"));
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_connections_do_not_stop_a_copy_as_long_as_one_is_left() {
    needs_a_server!();
    let stand = Arc::new(Stand::new(Line { rate: Some(40e6), ..Line::of(20) }, 3).await);
    for (name, down) in [("down", true), ("up", false)] {
        std::fs::write(if down { stand.there(name) } else { stand.here(name) }, pattern(120 * MB, 3)).expect("write");
        let done = Arc::new(AtomicU64::new(0));
        let (theirs, seen_done) = (stand.clone(), done.clone());
        let already = stand.relay.made();
        let breaking = tokio::spawn(async move {
            // The newest one that was opened for the copy, in the middle of it.
            while seen_done.load(Ordering::Relaxed) < 40 * MB as u64 || theirs.relay.made() < 2 { tokio::time::sleep(Duration::from_millis(5)).await; }
            theirs.relay.cut(theirs.relay.made().max(already) - 1);
        });
        if down {
            let seen = stand.seen(name).await;
            stand.pull(name, 0, seen, &mut |at| done.store(at, Ordering::Relaxed)).await.expect("pull");
        } else {
            stand.push(name, 0, &mut |at| done.store(at, Ordering::Relaxed)).await.expect("push");
        }
        breaking.await.expect("a connection was cut");
        same(&stand.here(name), &stand.there(name));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn after_the_last_connection_broke_everything_reported_is_there() {
    needs_a_server!();
    for down in [true, false] {
        let stand = Arc::new(Stand::new(Line { rate: Some(60e6), ..Line::of(20) }, 2).await);
        let (from, to) = if down { (stand.there("f"), stand.here("f")) } else { (stand.here("f"), stand.there("f")) };
        let data = pattern(100 * MB, 4);
        std::fs::write(&from, &data).expect("write");
        let done = Arc::new(AtomicU64::new(0));
        let (theirs, seen_done) = (stand.clone(), done.clone());
        tokio::spawn(async move {
            while seen_done.load(Ordering::Relaxed) < 30 * MB as u64 { tokio::time::sleep(Duration::from_millis(5)).await; }
            theirs.relay.allow(0);
            for n in 0..theirs.relay.made() { theirs.relay.cut(n); }
        });
        let error = if down {
            let seen = stand.seen("f").await;
            stand.pull("f", 0, seen, &mut |at| done.store(at, Ordering::Relaxed)).await.expect_err("the line is gone")
        } else {
            stand.push("f", 0, &mut |at| done.store(at, Ordering::Relaxed)).await.expect_err("the line is gone")
        };
        assert!(error.to_string().contains("connection"), "{error}");
        let done = done.load(Ordering::Relaxed) as usize;
        // The programs that write end a moment after their connection.
        let mut there = Err(std::io::Error::other("not tried"));
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            there = std::fs::read(&to);
            if there.is_ok() { break; }
        }
        let there = there.expect("read");
        assert!(done >= 30 * MB && there.len() >= done && there[..done] == data[..done], "{done} of {}", there.len());

        // And it goes on from there.
        stand.relay.allow(usize::MAX);
        let again = Stand::new(Line::of(5), 2).await;
        std::fs::write(again.here("f"), if down { &there[..done] } else { &data[..] }).expect("write");
        std::fs::write(again.there("f"), if down { &data[..] } else { &there[..done] }).expect("write");
        if down {
            let seen = again.seen("f").await;
            again.pull("f", done as u64, seen, &mut |_| ()).await.expect("the rest");
        } else {
            again.push("f", done as u64, &mut |_| ()).await.expect("the rest");
        }
        same(&again.here("f"), &again.there("f"));
    }
}

/// The copy has a file open that later channels do not find any more: they find a newer one.
#[tokio::test(flavor = "multi_thread")]
async fn a_channel_that_finds_no_file_does_not_decide_how_the_copy_ends() {
    needs_a_server!();
    let stand = Arc::new(Stand::new(Line { rate: Some(40e6), ..Line::of(20) }, 2).await);
    std::fs::write(stand.there("f"), pattern(100 * MB, 7)).expect("write");
    let seen = stand.seen("f").await;
    let done = Arc::new(AtomicU64::new(0));
    let (theirs, seen_done) = (stand.clone(), done.clone());
    let disturbing = tokio::spawn(async move {
        while seen_done.load(Ordering::Relaxed) == 0 { tokio::time::sleep(Duration::from_millis(1)).await; }
        let file = File::options().write(true).open(theirs.there("f")).expect("open");
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000)).expect("another time");
        drop(file);
        while theirs.lanes.open_now().1 < 2 { tokio::time::sleep(Duration::from_millis(5)).await; }
        tokio::time::sleep(Duration::from_millis(300)).await;
        theirs.relay.allow(0);
        for n in 0..theirs.relay.made() { theirs.relay.cut(n); }
    });
    let error = stand.pull("f", 0, seen, &mut |at| done.store(at, Ordering::Relaxed)).await.expect_err("the line is gone");
    disturbing.await.expect("disturbed");
    assert!(error.to_string().contains("connection"), "{error}");
}

/// Copies 100 MB over two connections more, and calls `disturb` in the middle of it.
async fn disturbed(up: bool, disturb: impl FnOnce(&Stand) -> Duration + Send + 'static) -> (Arc<Stand>, Duration) {
    let stand = Arc::new(Stand::new(Line { rate: Some(40e6), ..Line::of(20) }, 2).await);
    let (from, to) = if up { (stand.here("f"), stand.there("f")) } else { (stand.there("f"), stand.here("f")) };
    std::fs::write(&from, pattern(100 * MB, 5)).expect("write");
    let done = Arc::new(AtomicU64::new(0));
    let (theirs, seen_done) = (stand.clone(), done.clone());
    let disturbing = tokio::spawn(async move {
        while seen_done.load(Ordering::Relaxed) < 40 * MB as u64 || theirs.lanes.open_now().1 < 3 { tokio::time::sleep(Duration::from_millis(5)).await; }
        let pause = disturb(&theirs);
        tokio::time::sleep(pause).await;
        for n in 0..theirs.relay.made() { if !pause.is_zero() { theirs.relay.thaw(n); } }
    });
    let mut last = Instant::now();
    let mut longest = Duration::ZERO;
    let mut told = |at| {
        longest = longest.max(last.elapsed());
        last = Instant::now();
        done.store(at, Ordering::Relaxed);
    };
    if up {
        stand.push("f", 0, &mut told).await.expect("push");
    } else {
        let seen = stand.seen("f").await;
        stand.pull("f", 0, seen, &mut told).await.expect("pull");
    }
    disturbing.await.expect("disturbed");
    // On Windows nobody can read a file that a hanging server program has open.
    for n in 0..stand.relay.made() { stand.relay.thaw(n); }
    for _ in 0..100 {
        if File::open(&to).is_ok() { break; }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    same(&from, &to);
    (stand, longest)
}

/// What a hanging connection owes comes over the others, and soon.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_hangs_does_not_hold_up_the_others() {
    needs_a_server!();
    let hang = |stand: &Stand| { stand.relay.freeze(stand.relay.made() - 1); Duration::ZERO };
    let ((_, down), (_, up)) = tokio::join!(disturbed(false, hang), disturbed(true, hang));
    for (what, longest) in [("download", down), ("upload", up)] { assert!(longest < Duration::from_secs(6), "the {what} stood still for {longest:?}"); }
}

#[tokio::test(flavor = "multi_thread")]
async fn when_the_whole_line_stops_for_a_while_nothing_goes_twice() {
    needs_a_server!();
    let stop = |stand: &Stand| { for n in 0..stand.relay.made() { stand.relay.freeze(n); } Duration::from_secs(4) };
    let ((down, _), (up, _)) = tokio::join!(disturbed(false, stop), disturbed(true, stop));
    for (what, stand) in [("download", down), ("upload", up)] {
        let moved: u64 = (0..stand.relay.made()).map(|n| stand.relay.moved(n)).sum();
        assert!(moved < 108 * MB as u64, "the {what} moved {moved} bytes");
        assert_eq!(stand.logins.load(Ordering::Relaxed), 2, "{what}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_lets_nobody_in_again_still_gets_the_copy_done() {
    needs_a_server!();
    let stand = Stand::new(Line::of(20), 4).await;
    stand.relay.allow(1);
    std::fs::write(stand.there("down"), pattern(80 * MB, 6)).expect("write");
    let seen = stand.seen("down").await;
    stand.pull("down", 0, seen, &mut |_| ()).await.expect("pull");
    same(&stand.here("down"), &stand.there("down"));
    assert_eq!(stand.lanes.open_now().0, 0);
    let asked = stand.relay.made() - 1;
    assert!((1..=2).contains(&asked), "asked {asked} times");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_opens_no_channel_is_not_bothered_for_every_file() {
    needs_a_server!();
    let stand = Stand::new(Line::of(0), 4).await;
    let marker = stand.folder.path().join(testing::NO_MORE_CHANNELS);
    std::fs::write(&marker, b"").expect("write");
    for _ in 0..20 { assert!(stand.lanes.lane(true).await.is_err()); }
    assert_eq!(stand.logins.load(Ordering::Relaxed), 1, "a login that did not help is not repeated at once");
    std::fs::remove_file(&marker).expect("remove");
    stand.lanes.lane(true).await.expect("the first connection does it");
    assert_eq!(stand.logins.load(Ordering::Relaxed), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_file_does_not_wait_for_the_end_of_a_large_one() {
    needs_a_server!();
    let stand = Stand::new(Line { rate: Some(20e6), ..Line::of(20) }, 0).await;
    std::fs::write(stand.here("up"), pattern(60 * MB, 1)).expect("write");
    std::fs::write(stand.there("down"), pattern(60 * MB, 2)).expect("write");
    std::fs::write(stand.there("small"), pattern(200_000, 3)).expect("write");
    let seen = stand.seen("down").await;
    let lane = stand.lanes.lane(false).await.expect("lane");
    let (from, to) = (remote_path(&stand.there("small")), remote_path(&stand.there("copy")));
    let after = |at: Instant| at.elapsed().as_secs_f64();
    // One task does both, as for a folder.
    let begun = Instant::now();
    let large = async { stand.pull("down", 0, seen, &mut |_| ()).await.expect("pull"); after(begun) };
    let small = async { tokio::time::sleep(Duration::from_millis(700)).await; lane.fetch(&from, 200_000).await.expect("fetch").expect("whole"); after(begun) };
    let (large, small) = tokio::join!(large, small);
    assert!(small < 0.7 * large, "down: {small} s of {large} s");
    let begun = Instant::now();
    let large = async { stand.push("up", 0, &mut |_| ()).await.expect("push"); after(begun) };
    let small = async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        whole(&lane, Store { path: &to, mode: Mode::CreateNew, permissions: None, modified: None }, pattern(200_000, 4).into()).await;
        after(begun)
    };
    let (large, small) = tokio::join!(large, small);
    assert!(small < 0.7 * large, "up: {small} s of {large} s");
    same(&stand.here("down"), &stand.there("down"));
    same(&stand.here("up"), &stand.there("up"));
}

/// The drive and the FTP bridge read and write files over the channel that also lists folders.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_reads_or_writes_a_file_keeps_nobody_waiting() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    needs_a_server!();
    let stand = Stand::new(Line { rate: Some(2e6), ..Line::of(20) }, 0).await;
    let sftp = stand.lanes.lane(false).await.expect("lane").sftp().clone();
    let (large, copy) = (remote_path(&stand.there("large")), remote_path(&stand.there("copy")));
    std::fs::write(stand.there("large"), pattern(12 * MB, 1)).expect("write");
    let longest = async |sftp: &ssh_transport::SftpClient| {
        // Until the first pieces have shown how fast the line is.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let mut longest = Duration::ZERO;
        for _ in 0..4 {
            let asked = Instant::now();
            sftp.stat(&remote_path(&stand.there("large"))).await.expect("stat");
            longest = longest.max(asked.elapsed());
        }
        longest
    };
    let mut from = sftp.open_read(&large, 0).await.expect("open");
    let reading = tokio::spawn(async move { let mut piece = vec![0; 256 * 1024]; while from.read(&mut piece).await.expect("read") > 0 {} });
    let waited = longest(&sftp).await;
    assert!(!reading.is_finished() && waited < Duration::from_millis(900), "behind a reader: {waited:?}");
    reading.abort();
    let mut to = sftp.open_write(&copy, 0).await.expect("open");
    let writing = tokio::spawn(async move { let piece = vec![1; 256 * 1024]; for _ in 0..48 { to.write_all(&piece).await.expect("write"); } });
    let waited = longest(&sftp).await;
    assert!(!writing.is_finished() && waited < Duration::from_millis(900), "behind a writer: {waited:?}");
    writing.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn another_file_under_the_same_name_is_noticed() {
    needs_a_server!();
    let stand = Stand::new(Line::of(5), 1).await;
    let data = pattern(3 * MB, 7);
    std::fs::write(stand.there("f"), &data).expect("write");
    let old = Seen { size: 2 * MB as u64, modified: Some(1), nanos: None };
    // Nothing is there yet: the new one is simply taken.
    let pulled = stand.pull("f", 0, old, &mut |_| ()).await.expect("pull");
    assert!(matches!(pulled, Pulled::Done { end, seen } if end == 3 * MB as u64 && seen.size == end), "{pulled:?}");
    same(&stand.here("f"), &stand.there("f"));
    // The beginning came from another one: nothing may be added to it.
    let pulled = stand.pull("f", MB as u64, old, &mut |_| ()).await.expect("pull");
    assert!(matches!(pulled, Pulled::Changed), "{pulled:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn small_and_empty_files_and_missing_ones() {
    needs_a_server!();
    let stand = Stand::new(Line::of(5), 2).await;
    for size in [0, 1, 32 * 1024, 32 * 1024 + 1, 700_001] {
        let name = format!("f{size}");
        std::fs::write(stand.there(&name), pattern(size, 8)).expect("write");
        let seen = stand.seen(&name).await;
        stand.pull(&name, 0, seen, &mut |_| ()).await.expect("pull");
        same(&stand.here(&name), &stand.there(&name));
        std::fs::rename(stand.here(&name), stand.here(&format!("up{size}"))).expect("rename");
        stand.push(&format!("up{size}"), 0, &mut |_| ()).await.expect("push");
        same(&stand.here(&format!("up{size}")), &stand.there(&format!("up{size}")));
    }
    let gone = Seen { size: 5, modified: None, nanos: None };
    let error = stand.pull("missing", 0, gone, &mut |_| ()).await.expect_err("it is not there");
    assert!(error.to_string().contains("no such file"), "{error}");
    assert_eq!(stand.logins.load(Ordering::Relaxed), 0, "small files need no connection of their own");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_further_connection_asks_nobody_and_trusts_only_the_same_server() {
    let folder = tempfile::tempdir().expect("folder");
    let port = testing::spawn_openssh(folder.path()).await;
    let mut options = ConnectOptions::new("127.0.0.1", port, "u");
    options.host_key_policy = HostKeyPolicy::TrustOnFirstUse;
    let nothing_known = || Arc::new(Mutex::new(KnownHosts::in_memory()));
    let password = Credentials::password(testing::PASSWORD);
    let first = SshSession::connect(options, &password, nothing_known()).await.expect("connect");
    assert!(!first.came_in_by_hand());
    assert_eq!(first.server_name(), "SSH-2.0-OpenSSH_9.6");
    // The key was accepted for this connection only: that is enough for the next one.
    let more = first.options_for_files();
    // It goes to the same machine, even if the name leads to another one by now.
    let moved = ConnectOptions { host: "nowhere.invalid".into(), ..more.clone() };
    let second = SshSession::connect(moved, &password, nothing_known()).await.expect("connect again");
    assert_eq!(second.exec("nothing").await.map(|_| ()).expect_err("no shell here").to_string().contains("refused"), true);
    // Another server at the same address is not trusted.
    let other = testing::spawn_openssh(folder.path()).await;
    let error = SshSession::connect(ConnectOptions { port: other, ..more }, &password, nothing_known()).await.expect_err("another key");
    assert!(matches!(error, TransportError::HostKeyMismatch { .. }), "{error}");
}

async fn whole(lane: &Lane, file: Store<'_>, data: bytes::Bytes) -> ssh_transport::RemoteStat {
    match lane.store(file, data).await.expect("store") {
        Stored::Whole(stat) => stat,
        Stored::Refused(error) => panic!("{}: {error}", file.path),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn small_files_are_fetched_and_stored_whole_or_not_at_all() {
    needs_a_server!();
    let stand = Stand::new(Line::of(5), 1).await;
    let lane = stand.lanes.lane(true).await.expect("lane");
    for size in [0usize, 1, 32 * 1024 - 1, 32 * 1024, 32 * 1024 + 1, 261_120, 300_000, 1024 * 1024] {
        let (name, data) = (format!("s{size}"), bytes::Bytes::from(pattern(size, size as u64 + 1)));
        let path = remote_path(&stand.there(&name));
        let file = Store { path: &path, mode: Mode::CreateNew, permissions: None, modified: Some(1_600_000_000) };
        let stat = whole(&lane, file, data.clone()).await;
        assert_eq!((stat.size, stat.modified), (size as u64, Some(1_600_000_000)), "{name}");
        assert!(std::fs::read(stand.there(&name)).expect("read") == data, "{name}");
        // The same name once more is refused, and what is there stays.
        assert!(matches!(lane.store(file, bytes::Bytes::from_static(b"other")).await, Ok(Stored::Refused(_))), "{name} exists");
        let (pieces, stat) = lane.fetch(&path, size as u64).await.expect("fetch").expect("whole");
        assert!(pieces.concat() == data && stat.size == size as u64, "{name}");
        // Another length than was thought: longer, and shorter.
        assert!(lane.fetch(&path, size as u64 + 10).await.expect("fetch").is_none(), "{name}");
        if size > 0 { assert!(lane.fetch(&path, size as u64 / 2).await.expect("fetch").is_none(), "{name}"); }
    }
    let error = lane.fetch(&remote_path(&stand.there("none")), 5).await.expect_err("missing");
    assert!(error.to_string().contains("no such file"), "{error}");
    assert_eq!((lane.requests().is_closed(), stand.lanes.open_now()), (false, (0, 1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn small_files_that_are_broken_off_again_and_again_block_nothing() {
    needs_a_server!();
    async fn there_and_back(lane: &Lane, from: &str, to: &str, data: &bytes::Bytes) {
        let file = Store { path: to, mode: Mode::Create, permissions: None, modified: None };
        let (fetched, stored) = tokio::join!(lane.fetch(from, data.len() as u64), lane.store(file, data.clone()));
        let (pieces, _) = fetched.expect("fetch").expect("all of it");
        assert!(pieces.concat() == *data);
        assert!(matches!(stored.expect("store"), Stored::Whole(_)));
    }
    let stand = Stand::new(Line::of(20), 0).await;
    let data = bytes::Bytes::from(pattern(MB - 1, 5));
    std::fs::write(stand.there("small"), &data).expect("write");
    let from = remote_path(&stand.there("small"));
    let lane = stand.lanes.lane(true).await.expect("lane");
    for round in 0..10 {
        let to = remote_path(&stand.there(&format!("broken{round}")));
        // After the answer to the first question and before the one to the last.
        let copy = there_and_back(&lane, &from, &to, &data);
        assert!(tokio::time::timeout(Duration::from_millis(30), copy).await.is_err(), "round {round} was over too early");
    }
    let to = remote_path(&stand.there("whole"));
    tokio::time::timeout(Duration::from_secs(30), there_and_back(&lane, &from, &to, &data)).await.expect("the channel is blocked");
    assert!(std::fs::read(stand.there("whole")).expect("read") == data);
}

#[tokio::test(flavor = "multi_thread")]
async fn hundreds_of_small_files_take_a_few_round_trips_together() {
    needs_a_server!();
    let stand = Stand::new(Line::of(200), 0).await;
    drop(stand.lanes.lane(true).await.expect("lane"));
    let data = bytes::Bytes::from(pattern(3000, 1));
    let began = Instant::now();
    let mut files = tokio::task::JoinSet::new();
    for n in 0..200 {
        let (lanes, path, data) = (stand.lanes.clone(), remote_path(&stand.there(&format!("n{n}"))), data.clone());
        files.spawn(async move {
            let place = lanes.place(true).await.expect("place");
            whole(&place.lane, Store { path: &path, mode: Mode::CreateNew, permissions: None, modified: None }, data).await;
        });
    }
    files.join_all().await;
    let took = began.elapsed();
    assert_eq!(std::fs::read_dir(stand.folder.path().join("there")).expect("list").count(), 200);
    // Much more than it takes, so that a busy computer does not matter.
    assert!(took < Duration::from_secs(25), "one after the other they take 80 s, together {took:?}");
}

/// `SPEED=down:50:256,up:50:256 cargo test --release -p ssh-transport --test bulk speed -- --ignored --nocapture`
/// Mode bits mean little to a server on Windows. It must not take a file that is replaced
/// for a private one, which only its owner could read then.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_new_file_on_windows_has_the_rights_of_its_folder() {
    needs_a_server!();
    let stand = Stand::new(Line::of(0), 1).await;
    let rights = |name: &str| {
        let path = stand.there(name);
        let told = std::process::Command::new("icacls").arg(&path).output().expect("icacls");
        String::from_utf8_lossy(&told.stdout).replace(&*path.to_string_lossy(), "").lines().map(|line| line.trim().to_owned()).collect::<Vec<_>>()
    };
    // S-1-5-32-546 are the guests, who have no rights anywhere else.
    let granted = std::process::Command::new("icacls").arg(stand.folder.path().join("there")).args(["/grant", "*S-1-5-32-546:(OI)(CI)R"]).output().expect("icacls");
    assert!(granted.status.success());
    std::fs::write(stand.there("made-here"), b"x").expect("write");
    let lane = stand.lanes.lane(true).await.expect("lane");
    for (name, mode) in [("plain", None), ("private", Some(0o600)), ("shared", Some(0o664))] {
        whole(&lane, Store { path: &remote_path(&stand.there(name)), mode: Mode::CreateNew, permissions: mode, modified: None }, "x".into()).await;
    }
    for name in ["plain", "private", "shared"] { assert_eq!(rights(name), rights("made-here"), "{name}"); }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn speed() {
    let what = std::env::var("SPEED").unwrap_or_else(|_| "down:50:256,up:50:256,down:0:512,up:0:512".into());
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<f64>().ok());
    for one in what.split(',') {
        let parts: Vec<&str> = one.split(':').collect();
        let (down, trip, size) = (parts[0] == "down", parts[1].parse::<u64>().expect("ms"), parts[2].parse::<usize>().expect("MB") * MB);
        let line = Line { rate: number("MBPS").map(|m| m * 1e6 / 8.0), window: number("WINDOW_MB").map_or(4 * MB, |m| (m * MB as f64) as usize), ..Line::of(trip) };
        let stand = Stand::new(line, number("CONNECTIONS").map_or(4, |n| n as usize)).await;
        std::fs::write(if down { stand.there("f") } else { stand.here("f") }, pattern(size, 9)).expect("write");
        let began = Instant::now();
        let mut marks = Vec::new();
        let mut told = |at: u64| if marks.len() < 200 && began.elapsed().as_secs_f64() > marks.len() as f64 * 0.5 { marks.push(at) };
        if down {
            let seen = stand.seen("f").await;
            stand.pull("f", 0, seen, &mut told).await.expect("pull");
        } else {
            stand.push("f", 0, &mut told).await.expect("push");
        }
        let time = began.elapsed().as_secs_f64();
        let steps: Vec<String> = marks.windows(2).map(|w| format!("{:.0}", (w[1] - w[0]) as f64 / 0.5e6)).collect();
        println!("SPEED {one}: {:.1} MB/s, {time:.2} s, {:?}; every half second: {}", size as f64 / 1e6 / time, stand.lanes, steps.join(" "));
        same(&stand.here("f"), &stand.there("f"));
    }
}

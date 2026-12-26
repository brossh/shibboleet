//! The queue over a line as long as real ones are: what many connections and many files at
//! once have to keep right, and how fast it is.
//!
//! `cargo test --release -p gui --lib transfers::speed -- --ignored --nocapture` measures.
//! `SPEED` chooses what: `down:50:64` is one file of 64 MiB from the server over a line with
//! a round trip of 50 ms, `updir:50:300x8` a folder of 300 files of 8 KiB.

use ssh_transport::testing::{self, Line, Relay};
use ssh_transport::{ConnectOptions, Credentials, HostKeyPolicy, KnownHosts};

use super::*;

const SESSION: u64 = 7;

struct Stand {
    rt: tokio::runtime::Runtime,
    q: Arc<TransferQueue>,
    way: Relay,
    folder: testing::Folder,
}

impl Stand {
    /// `None` where no SFTP server is installed.
    fn new(line: Line) -> Option<Self> {
        if !testing::sftp_server_available() { return None; }
        let folder = testing::Folder::new();
        for name in ["here", "there"] { std::fs::create_dir(folder.path().join(name)).unwrap(); }
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let way = testing::relay(rt.block_on(testing::spawn_openssh(folder.path())), line);
        let known = Arc::new(Mutex::new(KnownHosts::in_memory()));
        let mut options = ConnectOptions::new("127.0.0.1", way.port, "u");
        options.host_key_policy = HostKeyPolicy::TrustOnFirstUse;
        let session = rt.block_on(SshSession::connect(options, &Credentials::password(testing::PASSWORD), known.clone())).unwrap();
        let home = session.clone();
        let q = TransferQueue::new(rt.handle(), Arc::new(move |id| (id == SESSION).then(|| session.clone()).filter(|s| !s.is_closed())));
        q.set_connector(Arc::new(move |_| {
            let (home, known) = (home.clone(), known.clone());
            Some(Arc::new(move || {
                let (options, creds, known) = (home.options_for_files(), home.login_again(), known.clone());
                Box::pin(async move { SshSession::connect(options, &creds.expect("a password"), known).await })
            }))
        }));
        q.adopt("shop", SESSION);
        Some(Self { rt, q, folder, way })
    }

    fn path(&self, side: &str, name: &str) -> PathBuf { self.folder.path().join(side).join(name) }
    fn remote(&self, name: &str) -> String { testing::remote_path(&self.path("there", name)) }
    fn job(&self, id: u64) -> Job { self.q.jobs().into_iter().find(|j| j.id == id).unwrap() }

    fn wait(&self, id: u64, longest: Duration) -> (Duration, Job) {
        let began = Instant::now();
        loop {
            let job = self.job(id);
            if job.state.finished() || job.state == JobState::TargetExists || began.elapsed() > longest { return (began.elapsed(), job); }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn done(&self, id: u64) -> Duration {
        let (time, job) = self.wait(id, Duration::from_secs(60));
        assert_eq!(job.state, JobState::Done, "{job:?}");
        time
    }

    fn sides(direction: Direction) -> (&'static str, &'static str) {
        if direction == Direction::Upload { ("here", "there") } else { ("there", "here") }
    }

    fn file(&self, direction: Direction, name: &str) -> u64 {
        self.q.enqueue(SESSION, direction, self.path("here", name), self.remote(name), IfExists::Ask, false)
    }

    fn files(&self, direction: Direction, name: &str) -> u64 {
        self.q.enqueue_folder(SESSION, direction, self.path("here", name), self.remote(name), IfExists::Ask, false)
    }

    /// The list as an earlier run of the program would have left it.
    fn earlier(&self, jobs: serde_json::Value) -> Arc<TransferQueue> {
        let store = self.folder.path().join("transfers.json");
        std::fs::write(&store, serde_json::to_vec(&serde_json::json!({ "jobs": jobs })).unwrap()).unwrap();
        self.q.restore(store).unwrap();
        self.q.clone()
    }
}

fn random(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

fn seconds(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).unwrap().modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()
}

fn parts_in(folder: &std::path::Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { found.extend(parts_in(&path)); } else if path.extension().is_some_and(|e| e == "brossh-part") { found.push(path); }
    }
    found
}

#[test]
fn one_large_file_uses_several_connections_and_arrives_whole() {
    let Some(stand) = Stand::new(Line { rate: Some(60e6), ..Line::of(20) }) else { return };
    for direction in [Direction::Upload, Direction::Download] {
        let name = format!("big-{direction:?}");
        let (from, to) = Stand::sides(direction);
        let (source, target) = (stand.path(from, &name), stand.path(to, &name));
        std::fs::write(&source, random(150_000_000, 3)).unwrap();
        std::fs::File::options().write(true).open(&source).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000)).unwrap();
        stand.done(stand.file(direction, &name));
        assert!(std::fs::read(&source).unwrap() == std::fs::read(&target).unwrap(), "{name}");
        assert_eq!(seconds(&target), 1_600_000_000, "{name}");
    }
    assert!(stand.way.made() > 2, "{} connections", stand.way.made());
    assert_eq!(parts_in(stand.folder.path()), Vec::<PathBuf>::new());
}

#[test]
fn small_files_that_were_chosen_one_by_one_go_together_too() {
    let Some(stand) = Stand::new(Line::of(150)) else { return };
    const FILES: usize = 300;
    let (name, content) = (|n: usize| format!("{n}.txt"), |n: usize| random(500 + 13 * n, n as u64));
    for direction in [Direction::Upload, Direction::Download] {
        if direction == Direction::Upload {
            for n in 0..FILES { std::fs::write(stand.path("here", &name(n)), content(n)).unwrap(); }
        } else {
            for n in 0..FILES { std::fs::remove_file(stand.path("here", &name(n))).unwrap(); }
        }
        let jobs = (0..FILES).map(|n| NewJob {
            session_id: SESSION, direction, far: None, local: stand.path("here", &name(n)), remote: stand.remote(&name(n)),
            if_exists: IfExists::Ask, paused: false, folder: false, size: Some(content(n).len() as u64), origin: None,
        }).collect();
        let began = Instant::now();
        for id in stand.q.enqueue_many(jobs) { stand.done(id); }
        // Three at a time with two questions each need half a minute.
        assert!(began.elapsed() < Duration::from_secs(15), "{direction:?}: {:?}", began.elapsed());
        for n in 0..FILES { assert!(std::fs::read(stand.path(Stand::sides(direction).1, &name(n))).unwrap() == content(n), "{direction:?}: {n}"); }
    }
    assert!(stand.q.all().iter().all(|job| job.state == JobState::Done));
    assert_eq!(parts_in(stand.folder.path()), Vec::<PathBuf>::new());
}

#[test]
fn what_is_here_already_is_not_fetched_for_a_question() {
    let Some(stand) = Stand::new(Line::of(5)) else { return };
    for side in ["here", "there"] { std::fs::create_dir(stand.path(side, "many")).unwrap(); }
    for n in 0..20 {
        std::fs::write(stand.path("there", &format!("many/{n}")), random(400_000, n)).unwrap();
        std::fs::write(stand.path("here", &format!("many/{n}")), b"another one").unwrap();
    }
    let moved = || (0..stand.way.made()).map(|n| stand.way.moved(n)).sum::<u64>();
    let before = moved();
    let id = stand.files(Direction::Download, "many");
    let (_, job) = stand.wait(id, Duration::from_secs(30));
    assert_eq!((job.state, job.folder.unwrap().exists), (JobState::TargetExists, 20));
    assert!(moved() - before < 400_000, "{} bytes for a question", moved() - before);
    stand.q.start(id).unwrap();
    stand.done(id);
    for n in 0..20 { assert!(std::fs::read(stand.path("here", &format!("many/{n}"))).unwrap() == random(400_000, n), "{n}"); }
}

#[test]
fn many_small_files_go_together_and_a_broken_connection_stops_none() {
    let Some(stand) = Stand::new(Line::of(40)) else { return };
    let tree: Vec<(String, Vec<u8>)> = (0..400).map(|n: usize| {
        let folder = ["", "a/", "a/b/", "a/b/c/", "d/", "d/e/"][n % 6];
        (format!("{folder}{n}.bin"), random(n * n % 30_000, n as u64))
    }).collect();
    for (name, bytes) in &tree {
        let path = stand.path("here", "many").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let up = stand.files(Direction::Upload, "many");
    let took = stand.done(up);
    // One after the other they would take more than a minute.
    assert!(took < Duration::from_secs(12), "{took:?}");
    let same = |root: PathBuf| for (name, bytes) in &tree { assert!(std::fs::read(root.join(name)).unwrap() == *bytes, "{name}"); };
    same(stand.path("there", "many"));

    std::fs::write(stand.path("there", "many").join("large"), random(60_000_000, 9)).unwrap();
    std::fs::rename(stand.path("here", "many"), stand.path("here", "source")).unwrap();
    let down = stand.files(Direction::Download, "many");
    for _ in 0..2000 {
        if stand.way.made() > 1 && stand.job(down).done > 10_000_000 { break; }
        std::thread::sleep(Duration::from_millis(5));
    }
    // The session itself stays; one that was opened for the files breaks.
    stand.way.cut(1);
    stand.done(down);
    same(stand.path("here", "many"));
    assert!(std::fs::read(stand.path("here", "many").join("large")).unwrap() == random(60_000_000, 9));
    assert_eq!(parts_in(stand.folder.path()), Vec::<PathBuf>::new());
}

/// A small new file is written under its own name. What a broken copy left there is ours,
/// and only that.
#[test]
fn half_a_small_file_is_known_by_its_content() {
    let Some(stand) = Stand::new(Line::of(1)) else { return };
    let whole = random(50_000, 5);
    let mut jobs = Vec::new();
    for (name, there) in [("half", Some(whole[..20_000].to_vec())), ("empty", Some(Vec::new())), ("gone", None), ("foreign", Some(b"not ours".to_vec()))] {
        std::fs::write(stand.path("here", name), &whole).unwrap();
        if let Some(there) = there { std::fs::write(stand.path("there", name), there).unwrap(); }
        let stamp = serde_json::json!({ "size": whole.len(), "modified": seconds(&stand.path("here", name)) });
        for (server, name) in [("shop", name.to_owned()), ("other", name.to_owned())] {
            jobs.push(serde_json::json!({
                "server": server, "direction": "upload", "local": stand.path("here", &name), "remote": stand.remote(&name), "if_exists": "ask",
                "size": whole.len(), "done": 0, "part": { "path": stand.remote(&name), "source": stamp, "direct": true, "new": true },
                "created": SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs(),
            }));
        }
    }
    let q = stand.earlier(jobs.into());
    let named = |name: &str, server: &str| q.jobs().into_iter().find(|j| j.server == server && j.local.ends_with(name)).unwrap();

    // Removed from the list: what was begun goes away, the file of somebody else stays.
    // For that the jobs need a connection, but must not run.
    let waiting: Vec<u64> = q.jobs().iter().map(|j| j.id).collect();
    q.pause_ids(&waiting);
    q.adopt("shop", SESSION);
    q.adopt("other", SESSION);
    stand.rt.block_on(async { q.lanes(SESSION).unwrap().lane(true).await.unwrap(); });
    for name in ["half", "foreign"] { q.remove(named(name, "other").id).unwrap(); }
    for _ in 0..500 {
        if !stand.path("there", "half").exists() { break; }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!stand.path("there", "half").exists());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(std::fs::read(stand.path("there", "foreign")).unwrap(), b"not ours");

    std::fs::write(stand.path("there", "half"), &whole[..20_000]).unwrap();
    for name in ["half", "empty", "gone", "foreign"] {
        let id = named(name, "shop").id;
        q.start(id).unwrap();
        let (_, job) = stand.wait(id, Duration::from_secs(20));
        if name == "foreign" {
            assert_eq!(job.state, JobState::TargetExists);
            assert_eq!(std::fs::read(stand.path("there", name)).unwrap(), b"not ours");
        } else {
            assert_eq!(job.state, JobState::Done, "{name}");
            assert!(std::fs::read(stand.path("there", name)).unwrap() == whole, "{name}");
        }
    }
}

#[test]
#[ignore = "a measurement, not a test"]
fn speed() {
    let what = std::env::var("SPEED").unwrap_or_else(|_| "down:50:64,up:50:64,downdir:50:300x8,updir:50:300x8".into());
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<f64>().ok());
    let longest = Duration::from_secs_f64(number("SECONDS").unwrap_or(60.0));
    for one in what.split(',') {
        let parts: Vec<&str> = one.split(':').collect();
        let (kind, trip, size) = (parts[0], parts[1].parse::<u64>().unwrap(), parts[2]);
        let mut line = Line { rate: number("MBPS").map(|m| m * 1e6 / 8.0), ..Line::of(trip) };
        if let Some(window) = number("WINDOW_MB") { line.window = (window * 1048576.0) as usize; }
        let stand = Stand::new(line).expect("an SFTP server");
        if let Some(files) = number("PARALLEL") { stand.q.set_parallel(files as usize); }
        if let Some(most) = number("CONNECTIONS") { stand.q.set_connections(most as usize); }
        let direction = if kind.starts_with("up") { Direction::Upload } else { Direction::Download };
        let (from, to) = Stand::sides(direction);
        let (total, files, id) = if kind.ends_with("dir") {
            let (count, kib) = size.split_once('x').unwrap();
            let (count, bytes) = (count.parse::<usize>().unwrap(), kib.parse::<f64>().unwrap() * 1024.0);
            for n in 0..count {
                let dir = stand.path(from, "many").join(format!("d{}", n % 20));
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join(format!("{n}.bin")), random(bytes as usize, n as u64 + 1)).unwrap();
            }
            (count as u64 * bytes as u64, count, stand.files(direction, "many"))
        } else {
            let bytes = (size.parse::<f64>().unwrap() * 1048576.0) as usize;
            std::fs::write(stand.path(from, "big"), random(bytes, 1)).unwrap();
            (bytes as u64, 1, stand.file(direction, "big"))
        };
        let (time, job) = stand.wait(id, longest);
        let (seconds, open) = (time.as_secs_f64(), stand.q.open_for(SESSION));
        if job.state != JobState::Done {
            let files = job.folder.as_ref().map_or(0, |f| f.done);
            println!("SPEED {one}: {:.2} MB/s, {:.1} files/s, stopped after {seconds:.1} s at {} of {total} bytes ({}), {open:?} open",
                job.done as f64 / 1e6 / seconds, files as f64 / seconds, job.done, job.state.label());
            let _ = stand.q.remove(id);
            std::thread::sleep(Duration::from_millis(500));
        } else {
            println!("SPEED {one}: {:.2} MB/s, {:.1} files/s, {seconds:.2} s, {open:?} open", total as f64 / 1e6 / seconds, files as f64 / seconds);
            let names: Vec<String> = if files == 1 { vec!["big".into()] } else { (0..files).step_by((files / 50).max(1)).map(|n| format!("many/d{}/{n}.bin", n % 20)).collect() };
            for name in names { assert!(std::fs::read(stand.path(from, &name)).unwrap() == std::fs::read(stand.path(to, &name)).unwrap(), "{name}"); }
        }
        stand.rt.shutdown_timeout(Duration::from_secs(2));
    }
}

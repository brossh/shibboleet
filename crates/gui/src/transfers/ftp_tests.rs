//! Files and folders over FTP, through the queue.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use ftp_client::testing::{Act, Item, Line, Rule, Settings, TestServer, MODIFIED};
use ftp_client::Security;

use super::tests::pattern;
use super::*;

const WINDOW: u64 = 3 << 61;

/// An FTP server that keeps its files in memory, and a folder on this computer.
struct Rig {
    rt: tokio::runtime::Runtime,
    q: Arc<TransferQueue>,
    server: TestServer,
    folder: tempfile::TempDir,
}

fn ruled(rule: impl Fn(usize, &str) -> Option<Act> + Send + Sync + 'static) -> Settings {
    let rule: Rule = Arc::new(rule);
    Settings { rule: Some(rule), ..Settings::default() }
}

/// vsftpd knows no MLST: who may read a file, and what is a link, is told only by its lists,
/// and those tell the time only to the minute or, as here, to the day.
fn like_vsftpd(settings: Settings) -> Settings {
    Settings { features: vec!["EPSV", "MDTM", "MFMT", "REST STREAM", "SIZE", "UTF8"], gone: "550 Could not get file size.", ..settings }
}

/// True for the first caller only.
fn once() -> impl Fn() -> bool {
    let first = AtomicBool::new(true);
    move || first.swap(false, Ordering::SeqCst)
}

impl Rig {
    fn new(settings: Settings) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let q = TransferQueue::new(rt.handle(), Arc::new(|_| None));
        let (server, client) = rt.block_on(async {
            let server = TestServer::start(settings).await;
            let options = ftp_client::FtpOptions { connections: q.ftp_connections(), ..server.options() };
            (server, FtpClient::connect(options).await.unwrap())
        });
        q.register_ftp(WINDOW, client);
        Self { rt, q, server, folder: tempfile::tempdir().unwrap() }
    }

    fn here(&self, name: &str) -> PathBuf { name.split('/').fold(self.folder.path().to_owned(), |path, part| path.join(part)) }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.here(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        path
    }

    fn add(&self, direction: Direction, local: &str, remote: &str, if_exists: IfExists, folder: bool) -> u64 {
        self.q.add(NewJob { session_id: WINDOW, direction, far: None, local: self.here(local), remote: remote.into(), if_exists, paused: false, folder, size: None, origin: None })
    }

    fn job(&self, id: u64) -> Job { self.q.jobs().into_iter().find(|job| job.id == id).unwrap() }

    fn until(&self, id: u64, done: impl Fn(&Job) -> bool) -> Job {
        let begun = Instant::now();
        loop {
            let job = self.job(id);
            if done(&job) { return job; }
            assert!(begun.elapsed() < Duration::from_secs(60), "{job:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn ends(&self, id: u64) -> Job { self.until(id, |job| job.state.finished() || job.state == JobState::TargetExists) }

    fn copy(&self, direction: Direction, local: &str, remote: &str, if_exists: IfExists) -> Job { self.ends(self.add(direction, local, remote, if_exists, false)) }

    /// The names in a folder of the server.
    fn names(&self, folder: &str) -> Vec<String> {
        let client = lock(&self.q.inner).ftp[&WINDOW].clone();
        self.rt.block_on(client.list(folder)).unwrap().into_iter().map(|entry| entry.name).collect()
    }

    /// All that is on the server, without the folders.
    fn text(&self, path: &str) -> String { String::from_utf8_lossy(&self.server.bytes(path).unwrap()).into_owned() }

    fn parts_there(&self, paths: &[&str]) -> usize {
        paths.iter().flat_map(|folder| self.names(folder)).filter(|name| name.ends_with(".brossh-part")).count()
    }

    fn mode(&self, path: &str) -> u32 { match self.server.item(path) { Some(Item::File { mode, .. }) => mode, other => panic!("{other:?}") } }

    fn parts_here(&self) -> Vec<String> {
        let names = std::fs::read_dir(self.folder.path()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned());
        names.filter(|name| name.ends_with(".brossh-part")).collect()
    }
}

#[test]
fn files_go_both_ways_whole_and_keep_their_time() {
    let rig = Rig::new(Settings { security: Security::Explicit, ..Settings::default() });
    for (name, content) in [("large.bin", pattern(3_000_000)), ("small.bin", pattern(5000)), ("empty.bin", Vec::new())] {
        let original = rig.write(name, &content);
        let remote = format!("/{name}");
        assert_eq!(rig.copy(Direction::Upload, name, &remote, IfExists::Ask).state, JobState::Done, "{name}");
        let Some(Item::File { bytes, modified, .. }) = rig.server.item(&remote) else { panic!("{name} is not there") };
        assert!(*bytes == content && modified == 1_700_000_000, "{name}");
        let back = format!("back-{name}");
        let job = rig.copy(Direction::Download, &back, &remote, IfExists::Ask);
        assert_eq!((job.state, job.done, job.size), (JobState::Done, content.len() as u64, Some(content.len() as u64)), "{name}");
        assert!(std::fs::read(rig.here(&back)).unwrap() == content, "{name}");
        assert_eq!(std::fs::metadata(rig.here(&back)).unwrap().modified().unwrap(), std::fs::metadata(original).unwrap().modified().unwrap());
    }
    rig.write("deploy.sh", b"#!/bin/sh\r\necho 1\r\n");
    let job = rig.copy(Direction::Upload, "deploy.sh", "/deploy.sh", IfExists::Ask);
    assert!(job.state == JobState::Done && job.corrected, "{job:?}");
    assert_eq!(rig.server.bytes("/deploy.sh").unwrap()[..], b"#!/bin/sh\necho 1\n"[..]);
    let job = rig.copy(Direction::Download, "nothing.bin", "/nothing.bin", IfExists::Ask);
    assert!(matches!(&job.state, JobState::Failed(why) if why.contains("no such file")), "{job:?}");
    assert_eq!(rig.names("/"), ["deploy.sh", "empty.bin", "large.bin", "small.bin"]);
    assert_eq!(rig.parts_here(), Vec::<String>::new());
}

#[test]
fn a_folder_goes_both_ways_over_several_connections_and_is_known_the_second_time() {
    let rig = Rig::new(Settings::default());
    let content = |n: usize| pattern(1000 * n + 1);
    let name = |n: usize| format!("{}/file {n}.txt", ["a", "a/b", "c d", "c d/e/f"][n % 4]);
    for n in 0..60 { rig.write(&format!("site/{}", name(n)), &content(n)); }
    let up = rig.ends(rig.add(Direction::Upload, "site", "/www/site", IfExists::Ask, true));
    assert_eq!((up.state, up.folder.map(|info| (info.files, info.done, info.failed))), (JobState::Done, Some((60, 60, 0))));
    for n in 0..60 { assert!(*rig.server.bytes(&format!("/www/site/{}", name(n))).unwrap() == content(n), "{}", name(n)); }
    assert!(rig.server.most_logins() > 2, "{}", rig.server.most_logins());

    let down = rig.ends(rig.add(Direction::Download, "copy", "/www/site", IfExists::Ask, true));
    assert_eq!(down.state, JobState::Done, "{down:?}");
    for n in 0..60 { assert!(std::fs::read(rig.here(&format!("copy/{}", name(n)))).unwrap() == content(n), "{}", name(n)); }

    rig.server.forget_commands();
    for (direction, local) in [(Direction::Upload, "site"), (Direction::Download, "copy")] {
        assert_eq!(rig.ends(rig.add(direction, local, "/www/site", IfExists::Ask, true)).state, JobState::Done);
    }
    assert_eq!((rig.server.count("STOR"), rig.server.count("RETR")), (0, 0), "nothing has changed");
}

#[test]
fn a_copy_that_breaks_off_goes_on_where_it_stopped() {
    let (up, down) = (once(), once());
    let rig = Rig::new(ruled(move |_, line| match line {
        line if line.starts_with("STOR") && up() => Some(Act::Cut(4_000_000)),
        "RETR /large.bin" if down() => Some(Act::Cut(4_000_000)),
        _ => None,
    }));
    let content = pattern(6_000_000);
    rig.write("large.bin", &content);
    assert_eq!(rig.copy(Direction::Upload, "large.bin", "/large.bin", IfExists::Ask).state, JobState::Done);
    assert!(*rig.server.bytes("/large.bin").unwrap() == content);
    assert_eq!(rig.copy(Direction::Download, "back.bin", "/large.bin", IfExists::Ask).state, JobState::Done);
    assert!(std::fs::read(rig.here("back.bin")).unwrap() == content);
    let mut commands = rig.server.commands();
    commands.sort_by_key(|(login, _)| *login);
    let went_on = |name: &str| commands.windows(2).filter(|two| two[0].1.starts_with("REST ") && two[0].1 != "REST 0" && two[1].1.starts_with(name)).count();
    assert_eq!((went_on("STOR "), commands.iter().filter(|(_, line)| line.starts_with("STOR ")).count()), (1, 2), "{commands:?}");
    assert!(went_on("RETR ") >= 2, "one to compare, one to go on: {commands:?}");
    assert_eq!((rig.names("/"), rig.parts_here()), (vec!["large.bin".to_owned()], Vec::new()));
}

#[test]
fn a_folder_is_whole_after_many_pauses() {
    let rig = Rig::new(Settings { line: Line { window: 65_536, rate: 20_000_000, ..Line::default() }, ..Settings::default() });
    let content = |n: usize| pattern(10_000 + n * 1709);
    for n in 0..120 { rig.write(&format!("many/{}/{n}", n % 5), &content(n)); }
    for (direction, local) in [(Direction::Upload, "many"), (Direction::Download, "back")] {
        let id = rig.add(direction, local, "/many", IfExists::Ask, true);
        for _ in 0..12 {
            let before = rig.job(id).done;
            if rig.until(id, |job| job.done > before || job.state.finished()).state.finished() { break; }
            // It may have come to its end a moment ago.
            let _ = rig.q.pause(id);
            let _ = rig.q.start(id);
        }
        let job = rig.ends(id);
        assert_eq!(job.state, JobState::Done, "{direction:?}: {job:?}");
        for n in 0..120 {
            let name = format!("{}/{n}", n % 5);
            let whole = if direction == Direction::Upload { *rig.server.bytes(&format!("/many/{name}")).unwrap() == content(n) } else { std::fs::read(rig.here(&format!("back/{name}"))).unwrap() == content(n) };
            assert!(whole, "{direction:?}: {name}");
        }
    }
}

#[test]
fn a_file_that_exists_is_replaced_only_when_somebody_says_so() {
    // Like the FTP server of Windows, this one does not rename onto a file that exists.
    let first = once();
    let rig = Rig::new(ruled(move |_, line| (line == "RNTO /report.txt" && first()).then(|| Act::Say("550 Cannot create a file when that file already exists.".into()))));
    rig.write("report.txt", b"new");
    rig.server.put("/report.txt", "old");
    let job = rig.copy(Direction::Upload, "report.txt", "/report.txt", IfExists::Ask);
    assert_eq!((job.state, &rig.server.bytes("/report.txt").unwrap()[..]), (JobState::TargetExists, &b"old"[..]));
    rig.q.start(job.id).unwrap();
    assert_eq!((rig.ends(job.id).state, &rig.server.bytes("/report.txt").unwrap()[..]), (JobState::Done, &b"new"[..]));
    assert_eq!(rig.names("/"), ["report.txt"]);

    rig.server.put("/report.txt", "newer");
    let job = rig.copy(Direction::Download, "report.txt", "/report.txt", IfExists::Ask);
    assert_eq!((job.state, std::fs::read(rig.here("report.txt")).unwrap()), (JobState::TargetExists, b"new".to_vec()));
    rig.q.start(job.id).unwrap();
    assert_eq!((rig.ends(job.id).state, std::fs::read(rig.here("report.txt")).unwrap()), (JobState::Done, b"newer".to_vec()));
    let refused = rig.copy(Direction::Upload, "report.txt", "/report.txt", IfExists::Fail);
    assert_eq!(refused.state, JobState::Failed("the target file exists".into()));
}

#[test]
fn what_was_private_stays_private() {
    for can_change_modes in [true, false] {
        let rig = Rig::new(ruled(move |_, line| (line.starts_with("SITE") && !can_change_modes).then(|| Act::Say("500 What?".into()))));
        rig.server.set("/keys.txt", Item::File { bytes: Arc::new(b"old".to_vec()), modified: MODIFIED, mode: 0o600 });
        rig.write("keys.txt", b"new secret");
        assert_eq!(rig.copy(Direction::Upload, "keys.txt", "/keys.txt", IfExists::Overwrite).state, JobState::Done);
        assert_eq!((&rig.server.bytes("/keys.txt").unwrap()[..], rig.mode("/keys.txt")), (&b"new secret"[..], 0o600));
        assert_eq!(rig.names("/"), ["keys.txt"]);
        if can_change_modes {
            let commands = rig.server.commands();
            let at = |begin: &str| commands.iter().rposition(|(_, line)| line.starts_with(begin)).unwrap();
            assert!(at("SITE CHMOD 600") < at("STOR"), "before the content was there: {commands:?}");
        }
    }
}

#[test]
fn a_file_in_a_closed_folder_and_the_target_of_a_link_are_written_themselves() {
    let rig = Rig::new(ruled(|_, line| (line.starts_with("STOR") && line.ends_with(".brossh-part")).then(|| Act::Say("553 Permission denied.".into()))));
    rig.write("site.conf", b"new");
    rig.server.put("/site.conf", "old and longer");
    rig.server.set("/link.conf", Item::Link("/site.conf".into()));
    assert_eq!(rig.copy(Direction::Upload, "site.conf", "/site.conf", IfExists::Overwrite).state, JobState::Done);
    assert_eq!(rig.server.bytes("/site.conf").unwrap()[..], b"new"[..]);
    let job = rig.copy(Direction::Upload, "site.conf", "/link.conf", IfExists::Overwrite);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    assert_eq!(rig.server.count("RNFR"), 0);
}

#[test]
fn a_transfer_that_is_taken_away_and_a_window_that_is_closed_leave_nothing_behind() {
    let rig = Rig::new(Settings { line: Line { window: 65_536, rate: 2_000_000, ..Line::default() }, ..Settings::default() });
    rig.server.put("/source.bin", pattern(5_000_000));
    rig.write("large.bin", &pattern(20_000_000));
    let moves = |job: &Job| job.done > 0;
    let down = rig.add(Direction::Download, "copy.bin", "/source.bin", IfExists::Ask, false);
    rig.until(down, moves);
    rig.q.remove(down).unwrap();
    let begun = Instant::now();
    while !rig.parts_here().is_empty() { assert!(begun.elapsed() < Duration::from_secs(20), "{:?}", rig.parts_here()); std::thread::sleep(TICK); }

    let up = rig.add(Direction::Upload, "large.bin", "/large.bin", IfExists::Ask, false);
    let down = rig.add(Direction::Download, "copy.bin", "/source.bin", IfExists::Ask, false);
    rig.until(up, moves);
    rig.until(down, moves);
    let waiting = rig.q.enqueue(WINDOW, Direction::Upload, rig.here("large.bin"), "/later.bin".into(), IfExists::Ask, true);
    rig.q.close_network(WINDOW);
    for id in [up, down, waiting] { assert_eq!(rig.job(id).state, JobState::Failed("the window of this server was closed".into())); }
    let begun = Instant::now();
    while rig.server.logins() > 0 || !rig.parts_here().is_empty() { assert!(begun.elapsed() < Duration::from_secs(20), "{:?}, {} logins", rig.parts_here(), rig.server.logins()); std::thread::sleep(TICK); }
    assert!(rig.server.item("/large.bin").is_none());
    let deleted = rig.server.commands().iter().filter(|(_, line)| line.starts_with("DELE") && line.ends_with(".brossh-part")).count();
    assert_eq!(deleted, 1, "{:?}", rig.server.commands());
}

#[test]
fn a_server_that_starts_again_in_the_middle_loses_no_file() {
    let rig = Rig::new(ruled(|_, line| line.starts_with("STOR").then_some(Act::Wait(Duration::from_millis(30)))));
    for n in 0..40 { rig.write(&format!("many/{n}.bin"), &pattern(20_000 + n)); }
    let id = rig.add(Direction::Upload, "many", "/many", IfExists::Ask, true);
    rig.until(id, |job| job.folder.as_ref().is_some_and(|info| info.done > 5));
    rig.server.hang_up();
    let job = rig.ends(id);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    for n in 0..40 { assert!(*rig.server.bytes(&format!("/many/{n}.bin")).unwrap() == pattern(20_000 + n), "{n}"); }
    assert_eq!(rig.names("/many").len(), 40);
}

#[test]
fn nothing_of_anybody_else_is_overwritten_or_deleted_without_a_question() {
    for settings in [Settings::default(), like_vsftpd(Settings::default())] {
        // Time enough to put something there after the files were counted.
        let rule: Rule = Arc::new(|_, line| (line == "MKD /www/new").then_some(Act::Wait(Duration::from_millis(400))));
        let rig = Rig::new(Settings { rule: Some(rule), ..settings });
        rig.server.set("/www", Item::Folder);
        rig.server.set("/srv", Item::Folder);
        for (path, text) in [("/env", "SECRET=1, and more than is sent"), ("/short", "s"), ("/srv/a.css", "the style of somebody else")] { rig.server.put(path, text); }
        for (link, target) in [("/www/.env", "/env"), ("/www/short", "/short"), ("/www/static", "/srv")] { rig.server.set(link, Item::Link(target.into())); }
        for name in [".env", "short", "static/a.css", "later.txt", "new/plain.txt"] { rig.write(&format!("www/{name}"), format!("mine: {name}").as_bytes()); }
        let id = rig.add(Direction::Upload, "www", "/www", IfExists::Ask, true);
        rig.until(id, |job| job.folder.as_ref().is_some_and(|info| info.counted));
        rig.server.put("/www/later.txt", "came later");
        let job = rig.ends(id);
        assert_eq!((job.state, job.folder.unwrap().exists), (JobState::TargetExists, 4));
        let theirs = ["/env", "/short", "/srv/a.css", "/www/later.txt"];
        assert_eq!(theirs.map(|path| rig.text(path)), ["SECRET=1, and more than is sent", "s", "the style of somebody else", "came later"]);
        assert_eq!(rig.text("/www/new/plain.txt"), "mine: new/plain.txt");

        // Now it may, but a link stays a link.
        rig.q.start(id).unwrap();
        assert_eq!(rig.ends(id).state, JobState::Done);
        assert_eq!(theirs.map(|path| rig.text(path)), ["mine: .env", "mine: short", "mine: static/a.css", "mine: later.txt"]);
        for link in ["/www/.env", "/www/short", "/www/static"] { assert!(matches!(rig.server.item(link), Some(Item::Link(_))), "{link}"); }
        assert_eq!(rig.parts_there(&["/", "/www", "/srv", "/www/new"]), 0);
    }
}

#[test]
fn rights_and_links_outlive_a_new_content_also_if_only_a_list_tells_them() {
    let rig = Rig::new(like_vsftpd(Settings::default()));
    let secret = |text: &str| Item::File { bytes: Arc::new(text.into()), modified: MODIFIED, mode: 0o600 };
    rig.server.set("/keys.txt", secret("old"));
    rig.server.set("/link.txt", Item::Link("/keys.txt".into()));
    for (n, name) in ["keys.txt", "link.txt"].into_iter().enumerate() {
        rig.write(name, format!("new {n}").as_bytes());
        assert_eq!(rig.copy(Direction::Upload, name, &format!("/{name}"), IfExists::Overwrite).state, JobState::Done);
        assert_eq!((rig.text("/keys.txt"), rig.mode("/keys.txt")), (format!("new {n}"), 0o600));
    }
    assert!(matches!(rig.server.item("/link.txt"), Some(Item::Link(_))));
    let commands = rig.server.commands();
    let at = |begin: &str| commands.iter().enumerate().filter(|(_, (_, line))| line.starts_with(begin)).map(|(at, _)| at).collect::<Vec<_>>();
    // The first one makes an empty file.
    assert!(at("SITE CHMOD 600")[0] < at("STOR")[1], "private before the content was there: {commands:?}");
    assert_eq!((rig.server.count("RNTO"), rig.server.count("LIST")), (1, 1), "the second file needs no list of its own");

    // The server of Windows knows no such rights at all.
    let listing = "12-24-26  03:30PM                    3 page.htm\r\n12-24-26  03:30PM                    1 page.htm.bak\r\n";
    for (listing, renames) in [(listing, 1), ("total 0\r\n", 0)] {
        let rig = Rig::new(like_vsftpd(Settings { listing: Some(listing.into()), ..Settings::default() }));
        rig.server.put("/page.htm", "old");
        rig.write("page.htm", b"new page");
        assert_eq!(rig.copy(Direction::Upload, "page.htm", "/page.htm", IfExists::Overwrite).state, JobState::Done);
        assert_eq!((rig.text("/page.htm").as_str(), rig.server.count("RNTO")), ("new page", renames), "what cannot be known is kept by writing into the file");
    }
}

/// ProFTPD as it is installed: it adds nothing to a file, and lets nobody write over one.
fn like_proftpd(first: Act) -> Settings {
    let (once, there, middle) = (once(), Mutex::new(HashSet::new()), Mutex::new(HashSet::new()));
    ruled(move |login, line| {
        let (name, path) = line.split_once(' ')?;
        match name {
            "REST" if path != "0" => { lock(&middle).insert(login); None }
            "DELE" => { lock(&there).remove(path); None }
            "STOR" | "APPE" if lock(&middle).remove(&login) || name == "APPE" => Some(Act::Say(format!("451 {path}: Append/Restart not permitted, try again"))),
            "STOR" if !lock(&there).insert(path.to_owned()) => Some(Act::Say(format!("550 {path}: Overwrite permission denied"))),
            "STOR" if once() => Some(first.clone()),
            _ => None,
        }
    })
}

#[test]
fn a_server_that_adds_nothing_to_a_file_gets_it_once_more_from_the_beginning() {
    let content = pattern(6_000_000);
    let rig = Rig::new(like_proftpd(Act::Cut(3_000_000)));
    rig.write("large.bin", &content);
    let job = rig.copy(Direction::Upload, "large.bin", "/large.bin", IfExists::Ask);
    assert_eq!(job.state, JobState::Done);
    assert!(*rig.server.bytes("/large.bin").unwrap() == content);
    assert_eq!(rig.names("/"), ["large.bin"]);

    // Meanwhile somebody else has put a file there.
    let rig = Rig::new(like_proftpd(Act::Cut(3_000_000)));
    rig.write("large.bin", &content);
    let id = rig.add(Direction::Upload, "large.bin", "/large.bin", IfExists::Ask, false);
    rig.until(id, |job| job.retry.is_some());
    rig.server.put("/large.bin", "theirs");
    assert_eq!((rig.ends(id).state, rig.text("/large.bin").as_str()), (JobState::TargetExists, "theirs"));
    assert_eq!(rig.names("/"), ["large.bin"]);
    rig.q.start(id).unwrap();
    assert_eq!(rig.ends(id).state, JobState::Done);
    assert!(*rig.server.bytes("/large.bin").unwrap() == content);
    assert_eq!(rig.names("/"), ["large.bin"]);

    // The program was closed before it knew that anything had arrived.
    let rig = Rig::new(like_proftpd(Act::Wait(Duration::ZERO)));
    let (local, path) = (rig.write("large.bin", &content), "/large.bin.0011223344.brossh-part");
    let client = lock(&rig.q.inner).ftp[&WINDOW].clone();
    rig.rt.block_on(client.upload(tempfile::tempfile().unwrap(), 0, 0, path, &|_| {})).unwrap();
    let source = copy::Stamp::of(&std::fs::metadata(&local).unwrap());
    let id = rig.q.add(NewJob { session_id: WINDOW, direction: Direction::Upload, far: None, local, remote: "/large.bin".into(), if_exists: IfExists::Ask, paused: true, folder: false, size: None, origin: None });
    rig.q.update(id, |job| job.part = Some(Part { path: path.into(), source, direct: false, new: false }));
    rig.q.start(id).unwrap();
    assert_eq!(rig.ends(id).state, JobState::Done);
    assert!(*rig.server.bytes("/large.bin").unwrap() == content);
    assert_eq!(rig.names("/"), ["large.bin"]);

    // Half a small file under its own name is not in the way either.
    let rig = Rig::new(like_proftpd(Act::Cut(20_000)));
    rig.write("many/small.bin", &content[..90_000]);
    assert_eq!(rig.ends(rig.add(Direction::Upload, "many", "/many", IfExists::Ask, true)).state, JobState::Done);
    assert!(rig.server.bytes("/many/small.bin").unwrap()[..] == content[..90_000]);
}

#[test]
fn a_copy_goes_on_only_behind_its_own_bytes() {
    // Nobody may create anything in the folder, so the file itself is written.
    let closed = |line: &str| line.starts_with("STOR ") && line.ends_with(".brossh-part");
    let first = once();
    let rig = Rig::new(ruled(move |_, line| match line {
        line if closed(line) => Some(Act::Say("553 Permission denied".into())),
        line if line.starts_with("STOR ") && first() => Some(Act::Stall(400_000)),
        _ => None,
    }));
    let content = pattern(3_000_000);
    rig.write("app.bin", &content);
    rig.server.put("/app.bin", *b"the old one");
    let id = rig.add(Direction::Upload, "app.bin", "/app.bin", IfExists::Overwrite, false);
    rig.until(id, |job| job.done > 0);
    rig.q.pause(id).unwrap();
    rig.until(id, |job| job.state == JobState::Paused);
    // Somebody else has put a version of their own there.
    let other: Vec<u8> = pattern(600_000).iter().map(|byte| byte ^ 0x55).collect();
    let begun = Instant::now();
    while rig.server.bytes("/app.bin").unwrap().len() < 400_000 && begun.elapsed() < Duration::from_secs(10) { std::thread::sleep(Duration::from_millis(5)); }
    rig.server.put("/app.bin", other);
    rig.q.start(id).unwrap();
    assert_eq!(rig.ends(id).state, JobState::Done);
    assert!(*rig.server.bytes("/app.bin").unwrap() == content, "two files are mixed");
}

#[test]
fn a_log_that_never_stops_growing_is_copied_as_far_as_it_was() {
    let rig = Arc::new(Rig::new(Settings::default()));
    let all = pattern(4_000_000);
    let length = Arc::new(std::sync::atomic::AtomicUsize::new(2_000_000));
    let set = { let (rig, all) = (Arc::downgrade(&rig), all.clone()); move |length: usize| if let Some(rig) = rig.upgrade() { rig.server.put("/app.log", &all[..length]); } };
    set(2_000_000);
    // With every question and every copy there is more of it.
    let rule: Rule = Arc::new(move |_, line| {
        if line.ends_with("/app.log") { set(length.fetch_add(1000, Ordering::SeqCst)); }
        None
    });
    rig.server.misbehave(Some(rule));
    let job = rig.copy(Direction::Download, "app.log", "/app.log", IfExists::Ask);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    let got = std::fs::read(rig.here("app.log")).unwrap();
    assert!(got.len() >= 2_000_000 && all.starts_with(&got), "{} bytes", got.len());
    assert_eq!(rig.parts_here(), Vec::<String>::new());
}

#[test]
fn a_server_that_tells_only_the_day_is_no_reason_to_copy_anything_twice() {
    let first = once();
    let rule: Rule = Arc::new(move |_, line| (line.starts_with("RETR") && line.ends_with("large.bin") && first()).then_some(Act::Cut(4_000_000)));
    let rig = Rig::new(like_vsftpd(Settings { rule: Some(rule), ..Settings::default() }));
    let sizes = [("large.bin", 6_000_000), ("middle.bin", 1_500_000), ("a/small.txt", 5000), ("a/tiny.txt", 1)];
    for (name, size) in sizes { rig.write(&format!("site/{name}"), &pattern(size)); }
    assert_eq!(rig.ends(rig.add(Direction::Upload, "site", "/site", IfExists::Ask, true)).state, JobState::Done);
    rig.server.forget_commands();
    let down = rig.ends(rig.add(Direction::Download, "copy", "/site", IfExists::Ask, true));
    assert_eq!(down.state, JobState::Done, "{down:?}");
    for (name, size) in sizes { assert!(std::fs::read(rig.here(&format!("copy/{name}"))).unwrap() == pattern(size), "{name}"); }
    let went_on = rig.server.commands().iter().any(|(_, line)| line.strip_prefix("REST ").and_then(|place| place.parse::<u64>().ok()).is_some_and(|place| place > 1_000_000));
    assert!(went_on, "the large file did not begin anew: {:?}", rig.server.commands());

    rig.server.forget_commands();
    for (direction, local) in [(Direction::Upload, "site"), (Direction::Download, "copy")] {
        for _ in 0..2 {
            let job = rig.ends(rig.add(direction, local, "/site", IfExists::Ask, true));
            assert_eq!(job.state, JobState::Done, "{direction:?}: {job:?} {:?}", rig.server.commands());
        }
    }
    assert_eq!((rig.server.count("STOR"), rig.server.count("RETR")), (0, 0), "nothing has changed");
    // Another content of the same day and length is noticed.
    rig.server.set("/site/large.bin", Item::File { bytes: Arc::new(vec![7; 6_000_000]), modified: 1_700_000_060, mode: 0o644 });
    let down = rig.ends(rig.add(Direction::Download, "copy", "/site", IfExists::Ask, true));
    assert_eq!((down.state, down.folder.unwrap().exists), (JobState::TargetExists, 1));
}

#[test]
fn a_closed_window_takes_what_failed_before_with_it() {
    let rig = Rig::new(ruled(|_, line| line.starts_with("STOR").then_some(Act::Full(2_000_000))));
    rig.write("large.bin", &pattern(5_000_000));
    let job = rig.copy(Direction::Upload, "large.bin", "/large.bin", IfExists::Ask);
    assert!(matches!(&job.state, JobState::Failed(why) if why.contains("no space left")), "{job:?}");
    let parts = rig.names("/");
    assert!(parts.len() == 1 && parts[0].ends_with(".brossh-part"), "another try could go on here: {parts:?}");
    rig.q.close_network(WINDOW);
    let begun = Instant::now();
    while rig.server.item(&format!("/{}", parts[0])).is_some() { assert!(begun.elapsed() < Duration::from_secs(20), "{:?}", rig.server.commands()); std::thread::sleep(TICK); }
    assert_eq!(rig.job(job.id).state, job.state, "why it failed is still told");
}

#[test]
fn a_closed_folder_does_not_stop_the_others_and_is_named() {
    for settings in [Settings::default(), like_vsftpd(Settings::default())] {
        let rule: Rule = Arc::new(|_, line| (line == "MLSD /srv/shut" || line == "CWD /srv/shut").then(|| Act::Say("550 Failed to change directory.".into())));
        let rig = Rig::new(Settings { rule: Some(rule), ..settings });
        for folder in ["/srv", "/srv/open", "/srv/shut"] { rig.server.set(folder, Item::Folder); }
        rig.server.put("/srv/open/a", "a");
        let job = rig.ends(rig.add(Direction::Download, "copy", "/srv", IfExists::Ask, true));
        let JobState::Failed(why) = &job.state else { panic!("{job:?}") };
        assert!(why.starts_with("1 of 2 files were not copied. shut: ") && why.contains("Failed to change directory"), "{why}");
        assert_eq!(std::fs::read(rig.here("copy/open/a")).unwrap(), b"a");
    }
}

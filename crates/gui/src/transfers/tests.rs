use super::*;

fn queue() -> (tokio::runtime::Runtime, Arc<TransferQueue>) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("rt");

    let q = TransferQueue::new(rt.handle(), Arc::new(|_| None));
    (rt, q)
}

fn settle() {
    std::thread::sleep(Duration::from_millis(100));
}

#[cfg(feature = "smb")]
#[test]
fn unknown_publication_remains_failed_after_pause() {
    let (_rt, q) = queue();
    let id = q.enqueue(1, Direction::Upload, "/tmp/source".into(), "/destination".into(), IfExists::Overwrite, true);
    let message = "SMB publication result is unknown; check destination".to_owned();
    let outcome = smb_outcome(Ok(Some(JobState::Failed(message.clone()))), true);
    let Some(Ok(Some(state))) = outcome else { panic!("unknown result must survive cancellation"); };
    q.update(id, |job| job.state = state);
    settle();
    assert_eq!(q.jobs().iter().find(|job| job.id == id).unwrap().state, JobState::Failed(message));
    assert!(smb_outcome(Err("Transfer cancelled".into()), true).is_none());
}

#[test]
fn the_name_of_a_file_does_not_decide_whether_it_is_tried_again() {
    for text in ["/srv/timeout.js: failure", "C:\\work\\timeout.js: Access is denied. (os error 5)", "\\\\nas\\connection lost\\a: the disk is full", "not a folder (/srv/a b/timeout): refused"] {
        assert!(!is_temporary(text), "{text}");
    }
    for text in ["/srv/permission denied.txt: connection lost", "/srv/no such file: timed out", "timed out while reading", "connection problem: /srv/a: broken pipe", CLOSED, "read /srv/a and/or b: the connection timed out"] {
        assert!(is_temporary(text), "{text}");
    }
    assert_eq!(without_paths("copy D:/a b/c: d: no space"), "copy : d: no space");
    assert_eq!(without_paths("5 MB/s: too slow /x"), "5 MB/s: too slow /x");
}

#[test]
fn timestamp_rename_rejects_non_conflicts_without_changing_the_job() {
    let (_rt, q) = queue();
    let id = q.enqueue(1, Direction::Upload, "/local/report.txt".into(), "/remote/report.txt".into(), IfExists::Ask, true);
    assert_eq!(q.rename_with_timestamp(999), Err(QueueError::NoSuchJob));
    assert_eq!(q.rename_with_timestamp(id), Err(QueueError::NotApplicable("only a transfer waiting for its destination can be renamed")));
    let job = q.jobs().pop().unwrap();
    assert_eq!(job.local, PathBuf::from("/local/report.txt"));
    assert_eq!(job.remote, "/remote/report.txt");
    assert_eq!(job.state, JobState::Paused);
}

#[test]
fn paused_jobs_wait_and_state_rules_hold() {
    let (_rt, q) = queue();
    let a = q.enqueue(
        1,
        Direction::Upload,
        "/tmp/a".into(),
        "/r/a".into(),
        IfExists::Ask,
        true,
    );
    let b = q.enqueue(
        1,
        Direction::Download,
        "/tmp/b".into(),
        "/r/b".into(),
        IfExists::Fail,
        true,
    );
    settle();
    assert!(
        q.jobs().iter().all(|j| j.state == JobState::Paused),
        "enqueued paused, nothing runs"
    );
    assert_eq!(
        q.pause(a),
        Err(QueueError::NotApplicable(
            "only a queued or running transfer can be paused"
        ))
    );
    q.shift(b, -1).expect("shift");
    assert_eq!(q.remove(99), Err(QueueError::NoSuchJob));
    q.remove(a).expect("remove");
    assert_eq!(q.jobs().len(), 1);
}

#[test]
fn a_started_job_runs_and_reports_why_it_failed() {
    let (_rt, q) = queue();
    let changes = Arc::new(Mutex::new(0));
    let c2 = changes.clone();
    q.set_on_change(move |_| *lock(&c2) += 1);
    let a = q.enqueue(
        7,
        Direction::Upload,
        "/tmp/a".into(),
        "/r/a".into(),
        IfExists::Ask,
        true,
    );
    q.start(a).expect("start");
    wait_until("the end", || q.jobs()[0].state.finished());
    settle();
    let job = q.jobs().into_iter().find(|j| j.id == a).expect("job");
    assert_eq!(job.state, JobState::Failed("the session is closed".into()));
    assert!(
        *lock(&changes) >= 3,
        "enqueue, start, run and finish are announced"
    );
    q.start(a).expect("a failed job can be started again");
    wait_until("the end", || q.jobs()[0].state.finished());
    settle();
    q.clear_finished(Direction::Upload);
    assert!(q.jobs().is_empty());
}

#[test]
fn pause_all_and_start_all_cover_one_direction() {
    let (_rt, q) = queue();
    q.enqueue(
        1,
        Direction::Download,
        "/tmp/a".into(),
        "/r/a".into(),
        IfExists::Ask,
        true,
    );
    q.enqueue(
        1,
        Direction::Download,
        "/tmp/b".into(),
        "/r/b".into(),
        IfExists::Ask,
        true,
    );
    let up = q.enqueue(
        1,
        Direction::Upload,
        "/tmp/c".into(),
        "/r/c".into(),
        IfExists::Ask,
        true,
    );
    q.start_all(Direction::Download);
    wait_until("the end", || q.jobs().iter().all(|job| job.id == up || job.state.finished()));
    settle();
    let jobs = q.jobs();
    assert!(jobs
        .iter()
        .filter(|j| j.direction == Direction::Download)
        .all(|j| matches!(j.state, JobState::Failed(_))));
    assert_eq!(
        jobs.iter().find(|j| j.id == up).expect("up").state,
        JobState::Paused,
        "other direction untouched"
    );
}

/// A real SFTP server with two folders: `here` on this computer, `there` on it.
struct Rig {
    rt: tokio::runtime::Runtime,
    q: Arc<TransferQueue>,
    session: Arc<Mutex<Option<(u64, SshSession)>>>,
    port: u16,
    folder: ssh_transport::testing::Folder,
}

const SESSION: u64 = 7;

pub(super) async fn connect(port: u16) -> SshSession {
    use ssh_transport::testing;
    let known = Arc::new(Mutex::new(ssh_transport::KnownHosts::in_memory()));
    let mut options = ssh_transport::ConnectOptions::new("127.0.0.1", port, "u");
    options.host_key_policy = ssh_transport::HostKeyPolicy::TrustOnFirstUse;
    SshSession::connect(options, &ssh_transport::Credentials::password(testing::PASSWORD), known).await.unwrap()
}

impl Rig {
    fn new() -> Option<Self> { Self::at(None) }

    /// `rate`: so many bytes a second get through.
    fn at(rate: Option<f64>) -> Option<Self> {
        use ssh_transport::testing;
        if !testing::sftp_server_available() { return None; }
        let folder = testing::Folder::new();
        for name in ["here", "there"] { std::fs::create_dir(folder.path().join(name)).unwrap(); }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (port, session) = rt.block_on(async {
            let port = testing::spawn_server_with_home(folder.path()).await;
            let port = if rate.is_some() { testing::relay(port, testing::Line { rate, ..testing::Line::of(0) }).port } else { port };
            (port, connect(port).await)
        });
        let session = Arc::new(Mutex::new(Some((SESSION, session))));
        let q = Self::queue(&rt, &session);
        q.adopt("shop", SESSION);
        Some(Self { rt, q, session, port, folder })
    }

    fn queue(rt: &tokio::runtime::Runtime, session: &Arc<Mutex<Option<(u64, SshSession)>>>) -> Arc<TransferQueue> {
        let session = session.clone();
        TransferQueue::new(rt.handle(), Arc::new(move |id| lock(&session).clone().filter(|(live, s)| *live == id && !s.is_closed()).map(|(_, s)| s)))
    }

    fn here(&self, name: &str) -> PathBuf { self.folder.path().join("here").join(name) }
    fn there(&self, name: &str) -> PathBuf { self.folder.path().join("there").join(name) }
    fn remote(&self, name: &str) -> String { ssh_transport::testing::remote_path(&self.there(name)) }
    fn job(&self, id: u64) -> Job { self.q.jobs().into_iter().find(|j| j.id == id).unwrap() }

    fn wait(&self, what: &str, id: u64, done: impl Fn(&Job) -> bool) -> Job {
        for _ in 0..3000 {
            let job = self.job(id);
            if done(&job) { return job; }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{what}: {:?}", self.job(id));
    }

    fn finished(&self, id: u64) -> Job {
        self.wait("end of the transfer", id, |j| j.state.finished() || j.state == JobState::TargetExists)
    }

    /// A server on Windows deletes a file only when it is closed there.
    fn no_parts(&self) {
        for _ in 0..700 {
            if self.parts().is_empty() { return; }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("left over: {:?}", self.parts());
    }

    fn parts(&self) -> Vec<String> {
        ["here", "there"].iter().flat_map(|dir| std::fs::read_dir(self.folder.path().join(dir)).unwrap())
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.ends_with(".brossh-part")).collect()
    }
}

pub(super) fn pattern(len: usize) -> Vec<u8> { (0..len as u32).flat_map(|n| (n.wrapping_mul(2_654_435_761)).to_le_bytes()).take(len).collect() }

#[test]
fn a_file_appears_only_when_it_is_complete_and_keeps_its_date() {
    let Some(rig) = Rig::new() else { return };
    let bytes = pattern(300_000);
    std::fs::write(rig.here("a.bin"), &bytes).unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    std::fs::File::options().write(true).open(rig.here("a.bin")).unwrap().set_modified(old).unwrap();
    std::fs::write(rig.there("a.bin"), b"before").unwrap();

    let id = rig.q.enqueue(SESSION, Direction::Upload, rig.here("a.bin"), rig.remote("a.bin"), IfExists::Ask, false);
    assert_eq!(rig.finished(id).state, JobState::TargetExists);
    assert_eq!(std::fs::read(rig.there("a.bin")).unwrap(), b"before");
    rig.q.start(id).unwrap();
    assert_eq!(rig.finished(id).state, JobState::Done);
    assert_eq!(std::fs::read(rig.there("a.bin")).unwrap(), bytes);
    assert_eq!(std::fs::metadata(rig.there("a.bin")).unwrap().modified().unwrap(), old);

    let down = rig.q.enqueue(SESSION, Direction::Download, rig.here("b.bin"), rig.remote("a.bin"), IfExists::Fail, false);
    assert_eq!(rig.finished(down).state, JobState::Done);
    assert_eq!(std::fs::read(rig.here("b.bin")).unwrap(), bytes);
    assert_eq!(std::fs::metadata(rig.here("b.bin")).unwrap().modified().unwrap(), old);
    let again = rig.q.enqueue(SESSION, Direction::Download, rig.here("b.bin"), rig.remote("a.bin"), IfExists::Fail, false);
    assert_eq!(rig.finished(again).state, JobState::Failed("the target file exists".into()));
    rig.no_parts();
}

/// A copy of the file `big` that was on its way when the program was closed, and is started
/// again now.
fn after_a_restart(rig: &Rig, store: &std::path::Path, direction: Direction, done: usize, source: copy::Stamp) -> Arc<TransferQueue> {
    let part = "big.0011223344.brossh-part";
    let part = if direction == Direction::Upload { rig.remote(part) } else { rig.here(part).display().to_string() };
    std::fs::write(store, serde_json::to_vec(&serde_json::json!({"jobs": [{
        "server": "shop", "direction": direction, "local": rig.here("big"), "remote": rig.remote("big"), "if_exists": "ask",
        "size": source.size, "done": done, "part": {"path": part, "source": source},
        "created": SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs(),
    }]})).unwrap()).unwrap();
    let q = Rig::queue(&rig.rt, &rig.session);
    assert_eq!(q.restore(store.to_owned()).unwrap(), [("shop".to_owned(), 1)]);
    assert_eq!(q.jobs()[0].state, JobState::Waiting);
    assert_eq!(q.adopt("other", SESSION), 0);
    assert_eq!(q.adopt("shop", SESSION), 1);
    wait_until("the end", || q.jobs()[0].state.finished() || q.jobs()[0].state == JobState::TargetExists);
    q
}

#[test]
fn a_restart_goes_on_where_the_copy_stopped_if_the_source_is_the_same() {
    let Some(rig) = Rig::new() else { return };
    let bytes = pattern(9_000_000);
    let store = rig.folder.path().join("transfers.json");
    for (direction, change) in [(Direction::Upload, false), (Direction::Download, false), (Direction::Upload, true), (Direction::Download, true)] {
        let (source, target) = match direction {
            Direction::Upload => (rig.here("big"), rig.there("big")),
            Direction::Download => (rig.there("big"), rig.here("big")),
        };
        let _ = std::fs::remove_file(&target);
        std::fs::write(&source, &bytes).unwrap();
        // What a program that was closed in the middle leaves behind. One byte
        // that is copied already differs, which shows whether it is copied again.
        let part = target.with_file_name("big.0011223344.brossh-part");
        let mut begun = bytes[..8_000_000].to_vec();
        begun[0] ^= 1;
        std::fs::write(&part, &begun).unwrap();
        let stamp = copy::Stamp::of(&std::fs::metadata(&source).unwrap());
        let expected = if change { let mut other = bytes.clone(); other.push(9); other } else { bytes.clone() };
        if change { std::fs::write(&source, &expected).unwrap(); }

        let q = after_a_restart(&rig, &store, direction, 8_000_000, stamp);
        assert_eq!(q.jobs()[0].state, JobState::Done, "{direction:?} {change}");
        let mut copied = std::fs::read(&target).unwrap();
        assert_eq!(copied[0] != bytes[0], !change, "{direction:?} {change}: only a changed source is copied from the start");
        copied[0] = bytes[0];
        assert!(copied == expected, "{direction:?} {change}");
        rig.no_parts();
        q.mark_dirty();
        q.save();
        assert!(std::fs::read_to_string(&store).unwrap().contains(r#""jobs":[]"#), "nothing is left to do");
    }
}

#[test]
fn a_copy_that_was_done_but_not_noted_is_neither_repeated_nor_asked_about() {
    let Some(rig) = Rig::new() else { return };
    let store = rig.folder.path().join("transfers.json");
    let dated = |path: &std::path::Path, bytes: &[u8]| {
        std::fs::write(path, bytes).unwrap();
        std::fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
    };
    for (direction, size) in [(Direction::Upload, 300_000), (Direction::Upload, 3_000_000), (Direction::Download, 300_000)] {
        let (source, target) = match direction {
            Direction::Upload => (rig.here("big"), rig.there("big")),
            Direction::Download => (rig.there("big"), rig.here("big")),
        };
        dated(&source, &pattern(size));
        // The partial file has its name already. One byte shows whether it is copied again.
        let mut copied = pattern(size);
        copied[0] ^= 1;
        dated(&target, &copied);
        let stamp = copy::Stamp::of(&std::fs::metadata(&source).unwrap());
        let q = after_a_restart(&rig, &store, direction, size, stamp);
        assert_eq!(q.jobs()[0].state, JobState::Done, "{direction:?} {size}");
        assert!(std::fs::read(&target).unwrap() == copied, "{direction:?} {size}");
        // With another date it is the file of somebody else.
        std::fs::write(&target, &copied).unwrap();
        let q = after_a_restart(&rig, &store, direction, size, stamp);
        assert_eq!(q.jobs()[0].state, JobState::TargetExists, "{direction:?} {size}");
        rig.no_parts();
        std::fs::remove_file(&target).unwrap();
    }
}

#[test]
fn a_lost_connection_leaves_the_job_waiting_for_the_next_one() {
    let Some(rig) = Rig::new() else { return };
    std::fs::write(rig.here("a"), b"contents").unwrap();
    let id = rig.q.enqueue(SESSION, Direction::Upload, rig.here("a"), rig.remote("a"), IfExists::Ask, true);
    let agent = rig.q.enqueue(SESSION, Direction::Upload, rig.here("a"), rig.remote("b"), IfExists::Ask, true);
    rig.q.tag_origin(agent, "helper".into());
    let (_, session) = lock(&rig.session).take().unwrap();
    rig.rt.block_on(async { let _ = session.disconnect().await; });
    rig.q.start(id).unwrap();
    rig.q.start(agent).unwrap();
    rig.wait("waiting", id, |j| j.state == JobState::Waiting);
    assert!(matches!(rig.finished(agent).state, JobState::Failed(_)), "an agent gets its answer now");
    *lock(&rig.session) = Some((SESSION + 1, rig.rt.block_on(connect(rig.port))));
    assert_eq!(rig.q.adopt("shop", SESSION + 1), 1);
    assert_eq!(rig.finished(id).state, JobState::Done);
    assert_eq!(std::fs::read(rig.there("a")).unwrap(), b"contents");
}

#[test]
fn a_folder_is_one_job_and_only_the_rest_is_tried_again() {
    let Some(rig) = Rig::new() else { return };
    let source = rig.here("site");
    std::fs::create_dir_all(source.join("css/deep")).unwrap();
    std::fs::create_dir(source.join("empty")).unwrap();
    for n in 0..20 { std::fs::write(source.join(format!("css/{n}.css")), pattern(1000 * n)).unwrap(); }
    std::fs::write(source.join("css/deep/big.bin"), pattern(500_000)).unwrap();
    std::fs::write(source.join("index.html"), b"new").unwrap();
    std::fs::create_dir_all(rig.there("site/css/3.css")).unwrap();
    std::fs::write(rig.there("site/index.html"), b"the old page").unwrap();

    let id = rig.q.enqueue_folder(SESSION, Direction::Upload, source.clone(), rig.remote("site"), IfExists::Ask, false);
    let job = rig.finished(id);
    assert_eq!(job.state, JobState::TargetExists);
    let folder = job.folder.unwrap();
    assert_eq!((folder.files, folder.done, folder.exists, folder.failed), (22, 20, 1, 1));
    assert_eq!(std::fs::read(rig.there("site/index.html")).unwrap(), b"the old page");
    assert!(rig.there("site/empty").is_dir());
    assert_eq!(std::fs::read(rig.there("site/css/deep/big.bin")).unwrap(), pattern(500_000));

    rig.q.skip_existing(id).unwrap();
    let JobState::Failed(why) = rig.job(id).state else { panic!("one file could not be copied") };
    assert!(why.contains("css/3.css"), "{why}");
    std::fs::remove_dir(rig.there("site/css/3.css")).unwrap();
    let untouched = std::fs::metadata(rig.there("site/css/5.css")).unwrap().modified().unwrap();
    std::fs::write(rig.there("site/css/5.css"), b"changed there").unwrap();
    std::fs::File::options().write(true).open(rig.there("site/css/5.css")).unwrap().set_modified(untouched).unwrap();
    rig.q.retry_failed(SESSION);
    let job = rig.finished(id);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    assert_eq!(std::fs::read(rig.there("site/css/3.css")).unwrap(), pattern(3000));
    assert_eq!(std::fs::read(rig.there("site/css/5.css")).unwrap(), b"changed there", "a file that is done is not copied again");

    let down = rig.q.enqueue_folder(SESSION, Direction::Download, rig.here("copy"), rig.remote("site"), IfExists::Fail, false);
    let job = rig.finished(down);
    assert_eq!(job.state, JobState::Done);
    assert_eq!(job.size, Some(job.done));
    assert_eq!(std::fs::read(rig.here("copy/css/deep/big.bin")).unwrap(), pattern(500_000));
    let second = rig.q.enqueue_folder(SESSION, Direction::Download, rig.here("copy"), rig.remote("site"), IfExists::Fail, false);
    assert_eq!(rig.finished(second).state, JobState::Done, "identical files are no conflict");
}

#[test]
fn a_folder_of_small_files_is_whole_after_many_pauses() {
    let Some(rig) = Rig::new() else { return };
    let content = |n: usize| pattern(20_000 + n * 731);
    for n in 0..400 {
        let folder = rig.here(&format!("many/{}", n % 9));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(n.to_string()), content(n)).unwrap();
    }
    for (direction, local) in [(Direction::Upload, "many"), (Direction::Download, "back")] {
        let id = rig.q.enqueue_folder(SESSION, direction, rig.here(local), rig.remote("many"), IfExists::Ask, false);
        for _ in 0..15 {
            let before = rig.job(id).done;
            if rig.wait("some progress", id, |job| job.done > before || job.state.finished()).state.finished() { break; }
            // It may have come to its end a moment ago.
            let _ = rig.q.pause(id);
            let _ = rig.q.start(id);
        }
        let job = rig.finished(id);
        assert_eq!(job.state, JobState::Done, "{direction:?}: {job:?}");
        for n in 0..400 {
            let name = format!("{}/{n}", n % 9);
            let copy = if direction == Direction::Upload { rig.there("many") } else { rig.here("back") }.join(name);
            assert!(std::fs::read(&copy).unwrap() == content(n), "{} is not whole", copy.display());
        }
    }
    assert!(rig.parts().is_empty());
}

#[test]
fn removing_a_started_transfer_deletes_its_partial_file() {
    let Some(rig) = Rig::new() else { return };
    std::fs::write(rig.here("huge"), pattern(60_000_000)).unwrap();
    let id = rig.q.enqueue(SESSION, Direction::Upload, rig.here("huge"), rig.remote("huge"), IfExists::Ask, false);
    rig.wait("some progress", id, |j| j.done > 0 || j.state.finished());
    rig.q.pause(id).unwrap();
    assert!(!rig.there("huge").exists());
    assert_eq!(rig.parts().len(), 1);
    rig.q.remove(id).unwrap();
    rig.no_parts();
}

#[test]
fn several_files_are_copied_at_once_but_not_more_than_wanted() {
    let Some(rig) = Rig::new() else { return };
    rig.q.set_parallel(2);
    let most = Arc::new(Mutex::new(0));
    let (seen, weak) = (most.clone(), Arc::downgrade(&rig.q));
    rig.q.set_on_change(move |_| {
        let Some(q) = weak.upgrade() else { return };
        let running = q.jobs().iter().filter(|j| j.state == JobState::Running).count();
        let mut most = lock(&seen);
        *most = running.max(*most);
    });
    let ids: Vec<u64> = (0..6).map(|n| {
        let name = format!("f{n}");
        std::fs::write(rig.here(&name), pattern(3_000_000)).unwrap();
        rig.q.enqueue(SESSION, Direction::Upload, rig.here(&name), rig.remote(&name), IfExists::Ask, false)
    }).collect();
    for id in ids { assert_eq!(rig.finished(id).state, JobState::Done); }
    assert_eq!(*lock(&most), 2);
}

#[test]
fn scripts_from_windows_arrive_with_linux_line_endings() {
    let Some(rig) = Rig::new() else { return };
    let script = rig.here("deploy.sh");
    std::fs::write(&script, "#!/bin/bash\r\necho 'it works'\r\n").unwrap();
    let id = rig.q.enqueue(SESSION, Direction::Upload, script.clone(), rig.remote("deploy.sh"), IfExists::Overwrite, false);
    let job = rig.finished(id);
    assert_eq!((job.state, job.corrected), (JobState::Done, true));
    assert_eq!(std::fs::read(rig.there("deploy.sh")).unwrap(), b"#!/bin/bash\necho 'it works'\n");
    assert_eq!(std::fs::read(&script).unwrap(), b"#!/bin/bash\r\necho 'it works'\r\n", "the file here stays");

    let folder = rig.here("tools");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.sh"), "ls\r\n").unwrap();
    std::fs::write(folder.join("b"), "#!/usr/bin/env python3\r\nprint(1)\r\n").unwrap();
    std::fs::write(folder.join("table.csv"), "1;2\r\n").unwrap();
    let up = || rig.finished(rig.q.enqueue_folder(SESSION, Direction::Upload, folder.clone(), rig.remote("tools"), IfExists::Ask, false));
    let job = up();
    assert_eq!((job.state, job.folder.unwrap().corrected, job.size), (JobState::Done, 2, Some(job.done)));
    assert_eq!(std::fs::read(rig.there("tools/a.sh")).unwrap(), b"ls\n");
    assert_eq!(std::fs::read(rig.there("tools/b")).unwrap(), b"#!/usr/bin/env python3\nprint(1)\n");
    assert_eq!(std::fs::read(rig.there("tools/table.csv")).unwrap(), b"1;2\r\n", "other files stay as they are");
    let again = up();
    assert_eq!((again.state, again.folder.unwrap().corrected), (JobState::Done, 0), "corrected scripts count as copied");
}

#[test]
fn names_windows_cannot_store_get_near_ones_and_nothing_meets() {
    use crate::mirror::{local_name, local_name_ok, local_names};
    for (name, near) in [("api:01.log", "api_01.log"), ("CON.txt", "CON_.txt"), ("nul", "nul_"), ("a?b*", "a_b_"), ("end. ", "end__"),
        ("..\\..\\evil", ".._.._evil"), ("...", "___"), ("C:\\x", "C__x"), ("com1.tar.gz", "com1_.tar.gz")] {
        assert_eq!(local_name(name).as_deref(), Some(near), "{name}");
        assert!(local_name_ok(near));
    }
    for name in ["", ".", "..", "a/b"] { assert_eq!(local_name(name), None, "{name}"); }
    let names = |list: &[&str]| { let mut all: Vec<_> = local_names(list.iter().map(|n| n.to_string())).into_iter().collect(); all.sort(); all };
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    // The real api_01.log keeps its name, whatever comes first.
    assert_eq!(names(&["api:01.log", "api_01.log", "api?01.log"]), [pair("api:01.log", "api_01 (2).log"), pair("api?01.log", "api_01 (3).log"), pair("api_01.log", "api_01.log")]);
    if cfg!(windows) {
        assert_eq!(names(&["Report.csv", "report.csv", "report (2).csv"]), [pair("Report.csv", "Report.csv"), pair("report (2).csv", "report (2).csv"), pair("report.csv", "report (3).csv")]);
    }
}

#[test]
fn a_folder_without_room_stops_before_the_first_file() {
    let Some(rig) = Rig::new() else { return };
    std::fs::create_dir(rig.here("site")).unwrap();
    for n in 0..3 { std::fs::write(rig.here(&format!("site/{n}")), pattern(10_000)).unwrap(); }
    *lock(&rig.q.pretend_free) = Some(20_000);
    let id = rig.q.enqueue_folder(SESSION, Direction::Upload, rig.here("site"), rig.remote("site"), IfExists::Ask, false);
    let JobState::Failed(why) = rig.finished(id).state else { panic!("there is no room") };
    assert!(why.contains("Not enough space on the server"), "{why}");
    assert!(!rig.there("site").exists());
    rig.q.start(id).unwrap();
    assert_eq!(rig.finished(id).state, JobState::Done, "the person said to copy anyway");

    *lock(&rig.q.pretend_free) = None;
    let id = rig.q.enqueue_folder(SESSION, Direction::Download, rig.here("back"), rig.remote("site"), IfExists::Ask, false);
    let job = rig.finished(id);
    assert_eq!(job.state, JobState::Done);
    let folder = job.folder.unwrap();
    assert_eq!(folder.needed, 30_000);
    if cfg!(windows) { assert!(folder.free.is_some_and(|free| free > 0)); }
}

/// A queue whose scheduler never gets a turn: every step is taken by hand.
fn still() -> (tokio::runtime::Runtime, Arc<TransferQueue>) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let q = TransferQueue::new(rt.handle(), Arc::new(|_| None));
    (rt, q)
}

fn new_jobs(count: usize, paused: bool) -> Vec<NewJob> {
    (0..count).map(|n| NewJob {
        session_id: 1, direction: Direction::Upload, far: None, local: format!("/here/folder/file {n}.dat").into(), remote: format!("/there/folder/file {n}.dat"),
        if_exists: IfExists::Ask, paused, folder: false, size: None, origin: None,
    }).collect()
}

/// How often a queue told about new states and about progress.
fn notices(q: &TransferQueue) -> impl Fn() -> (usize, usize) {
    let count = Arc::new((AtomicUsize::new(0), AtomicUsize::new(0)));
    let told = count.clone();
    q.set_on_change(move |state| { if state { &told.0 } else { &told.1 }.fetch_add(1, Ordering::SeqCst); });
    move || (count.0.swap(0, Ordering::SeqCst), count.1.swap(0, Ordering::SeqCst))
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..3000 {
        if done() { return; }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what} did not happen");
}

#[test]
fn ten_thousand_jobs_are_added_listed_paused_and_removed_in_a_moment() {
    let (_rt, q) = still();
    let told = notices(&q);
    let began = Instant::now();
    let ids = q.enqueue_many(new_jobs(10_000, false));
    assert_eq!((ids.len(), told()), (10_000, (1, 0)), "one notice for all of them");
    // The window asks in every frame, and there is something new every time.
    let mut held = q.snapshot(1);
    for id in ids.iter().step_by(50) {
        q.mark_seen(*id);
        held = q.snapshot(1);
    }
    assert_eq!(held.iter().map(|job| job.id).collect::<Vec<_>>(), ids);
    assert!(Arc::ptr_eq(&held, &q.snapshot(1)), "nothing changed");
    // The scheduler looks after every file; all places are taken meanwhile.
    for _ in 0..PARALLEL_DEFAULT { assert!(q.next_job().is_some()); }
    for _ in 0..10_000 { assert!(q.next_job().is_none()); }
    assert_eq!((q.pause_ids(&ids), told()), (10_000, (1, 0)));
    assert!(q.all().iter().all(|job| job.state == JobState::Paused));
    assert_eq!((q.start_ids(&ids), told()), (10_000, (1, 0)));
    assert_eq!((q.changes_since(0).jobs.len(), q.summary(1).queued), (10_000, 10_000));
    q.pause_all(Direction::Upload);
    q.start_all(Direction::Upload);
    assert_eq!(told(), (2, 0));
    assert_eq!((q.remove_ids(&ids), told()), (10_000, (1, 0)));
    assert!(q.all().is_empty());
    assert_eq!((q.remove_ids(&ids), told()), (0, (0, 0)), "nothing to do is no news");
    let took = began.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
}

#[test]
fn ten_thousand_short_jobs_run_through_without_a_jam() {
    let (_rt, q) = queue();
    let began = Instant::now();
    q.enqueue_many(new_jobs(10_000, false));
    wait_until("the end of all jobs", || q.all().iter().all(|job| job.state.finished()));
    let took = began.elapsed();
    assert!(took < Duration::from_secs(20), "{took:?}");
    q.clear_finished(Direction::Upload);
    assert!(q.jobs().is_empty());
}

#[test]
fn jobs_start_in_the_order_on_the_screen() {
    let (_rt, q) = still();
    let ids = q.enqueue_many(new_jobs(4, false));
    for _ in 0..2 { q.shift(ids[3], -1).unwrap(); }
    assert_eq!(q.snapshot(1).iter().map(|job| job.id).collect::<Vec<_>>(), [ids[0], ids[3], ids[1], ids[2]]);
    let order: Vec<u64> = std::iter::from_fn(|| q.next_job()).map(|(job, ..)| job.id).collect();
    assert_eq!(order, [ids[0], ids[3], ids[1]], "as many as there are places");
    // A connection of its own has places of its own.
    let other = q.enqueue(2, Direction::Upload, "/x".into(), "/x".into(), IfExists::Ask, false);
    assert_eq!(q.next_job().map(|(job, ..)| job.id), Some(other));
}

#[test]
fn two_copies_never_write_to_one_destination() {
    let (_rt, q) = still();
    let mut jobs = new_jobs(3, false);
    jobs[1].remote = jobs[0].remote.clone();
    let ids = q.enqueue_many(jobs);
    let first = q.next_job().unwrap().0;
    assert_eq!((first.id, q.next_job().unwrap().0.id), (ids[0], ids[2]), "the second one has to wait");
    // It was paused and started again, while the old copy still comes to its end.
    q.pause(ids[0]).unwrap();
    q.start(ids[0]).unwrap();
    assert!(q.next_job().is_none());
    assert!(q.finish(&first, None).is_ok());
    lock(&q.inner).busy.clear();
    assert_eq!(q.next_job().unwrap().0.id, ids[0]);
}

#[test]
fn what_an_agent_asked_for_is_marked_from_the_start() {
    let (_rt, q) = still();
    let mut jobs = new_jobs(2, true);
    jobs[0].origin = Some("mcp:helper".into());
    jobs[1].folder = true;
    q.enqueue_many(jobs);
    let jobs = q.jobs();
    assert_eq!((jobs[0].origin.as_deref(), jobs[0].unseen), (Some("mcp:helper"), true));
    assert_eq!((jobs[1].origin.as_deref(), jobs[1].unseen, jobs[1].folder.is_some()), (None, false, true));
}

/// Three of six files are there already. Returns the ids; the first one has met its file.
fn half_there(rig: &Rig) -> Vec<u64> {
    let jobs = (0..6).map(|n| {
        let name = format!("{n}.txt");
        std::fs::write(rig.here(&name), format!("new {n}")).unwrap();
        if n % 2 == 0 { std::fs::write(rig.there(&name), "old").unwrap(); }
        NewJob { session_id: SESSION, direction: Direction::Upload, far: None, local: rig.here(&name), remote: rig.remote(&name), if_exists: IfExists::Ask, paused: true, folder: false, size: None, origin: None }
    }).collect();
    let ids = rig.q.enqueue_many(jobs);
    rig.q.start(ids[0]).unwrap();
    rig.wait("the conflict", ids[0], |job| job.state == JobState::TargetExists);
    ids
}

#[test]
fn one_answer_counts_for_all_files_that_exist_and_those_that_may() {
    for decision in [Decision::Policy(IfExists::Overwrite), Decision::Skip, Decision::KeepBoth, Decision::Policy(IfExists::Fail)] {
        let Some(rig) = Rig::new() else { return };
        let ids = half_there(&rig);
        let other = rig.q.enqueue(SESSION, Direction::Download, rig.here("0.txt"), rig.remote("0.txt"), IfExists::Ask, true);
        let told = notices(&rig.q);
        assert_eq!(rig.q.decide_all(SESSION, Direction::Upload, decision), 6);
        rig.q.start_ids(&ids);
        wait_until("the end", || rig.q.snapshot(SESSION).iter().all(|job| job.id == other || job.state.finished()));
        assert!(told().0 > 0);
        let read = |n: usize| std::fs::read_to_string(rig.there(&format!("{n}.txt"))).unwrap();
        let left: Vec<(usize, JobState)> = rig.q.jobs().iter().filter_map(|job| Some((ids.iter().position(|id| *id == job.id)?, job.state.clone()))).collect();
        let failed = JobState::Failed("the target file exists".into());
        for n in 0..6 {
            let state = left.iter().find(|(at, _)| *at == n).map(|(_, state)| state);
            let replaced = n % 2 == 1 || decision == IfExists::Overwrite.into();
            assert_eq!(read(n), if replaced { format!("new {n}") } else { "old".into() }, "{decision:?}");
            assert_eq!(state, match decision {
                Decision::Skip if n % 2 == 0 => None,
                Decision::Policy(IfExists::Fail) if n % 2 == 0 => Some(&failed),
                _ => Some(&JobState::Done),
            }, "{decision:?} {n}");
        }
        let copies = std::fs::read_dir(rig.folder.path().join("there")).unwrap().count();
        assert_eq!(copies, if decision == Decision::KeepBoth { 9 } else { 6 }, "{decision:?}");
        assert_eq!(rig.job(other).state, JobState::Paused, "the other direction is asked by itself");
        rig.no_parts();
    }
}

#[test]
fn an_answer_for_all_reaches_the_copy_that_is_on_its_way() {
    let (_rt, q) = still();
    let met = |decision: Decision| {
        q.enqueue_many(new_jobs(1, false));
        let job = q.next_job().expect("a job").0;
        assert_eq!(q.decide_all(1, Direction::Upload, decision), 1);
        assert_eq!(q.jobs()[0].state, JobState::Running, "it is not disturbed");
        assert!(q.finish(&job, Some(Ok(JobState::TargetExists))).is_ok());
        let after = q.jobs().pop().map(|job| (job.state, job.if_exists));
        q.remove_ids(&[job.id]);
        lock(&q.inner).busy.clear();
        after
    };
    assert_eq!(met(IfExists::Overwrite.into()), Some((JobState::Queued, IfExists::Overwrite)));
    assert_eq!(met(Decision::KeepBoth), Some((JobState::Queued, IfExists::Ask)));
    assert_eq!(met(Decision::Skip), None);
    assert_eq!(met(IfExists::Ask.into()), Some((JobState::TargetExists, IfExists::Ask)));
}

#[test]
fn a_folder_that_has_to_skip_what_exists_does_not_ask() {
    let Some(rig) = Rig::new() else { return };
    for name in ["here", "there"] {
        std::fs::create_dir(rig.folder.path().join(name).join("site")).unwrap();
        std::fs::write(rig.folder.path().join(name).join("site/both.txt"), name).unwrap();
    }
    std::fs::write(rig.here("site/new.txt"), "new").unwrap();
    let id = rig.q.enqueue_folder(SESSION, Direction::Upload, rig.here("site"), rig.remote("site"), IfExists::Ask, true);
    assert_eq!(rig.q.decide_all(SESSION, Direction::Upload, Decision::Skip), 1);
    rig.q.start(id).unwrap();
    let job = rig.finished(id);
    assert_eq!((job.state, job.folder.map(|f| (f.files, f.done, f.exists))), (JobState::Done, Some((2, 2, 0))));
    assert_eq!(std::fs::read_to_string(rig.there("site/both.txt")).unwrap(), "there");
    assert_eq!(std::fs::read_to_string(rig.there("site/new.txt")).unwrap(), "new");
}

#[test]
fn a_copy_goes_on_while_somebody_holds_the_list() {
    let Some(rig) = Rig::at(Some(50e6)) else { return };
    std::fs::File::create(rig.here("huge")).unwrap().set_len(500_000_000).unwrap();
    let id = rig.q.enqueue(SESSION, Direction::Upload, rig.here("huge"), rig.remote("huge"), IfExists::Ask, false);
    rig.wait("some progress", id, |job| job.done > 0);
    let list = lock(&rig.q.inner);
    let meter = list.running.iter().find(|run| run.job.id == id).expect("it runs").meter.clone();
    let before = meter.done();
    wait_until("progress without the list", || meter.done() > before + 5_000_000);
    drop(list);
    rig.q.remove(id).unwrap();
    rig.no_parts();
}

#[test]
fn a_finished_job_shows_its_exact_size_and_the_clock_stops() {
    let Some(rig) = Rig::new() else { return };
    let told = notices(&rig.q);
    std::fs::write(rig.here("a"), pattern(5_000_001)).unwrap();
    let id = rig.q.enqueue(SESSION, Direction::Upload, rig.here("a"), rig.remote("a"), IfExists::Ask, false);
    let job = rig.finished(id);
    assert_eq!((job.done, job.shown, job.size), (5_000_001, 5_000_001, Some(5_000_001)));
    assert_eq!((job.speed, job.seconds_left(), job.stalled, job.retry, job.note), (0.0, None, None, None, None));
    assert!(job.elapsed > Duration::ZERO);
    wait_until("the end of the clock", || !lock(&rig.q.inner).ticking);
    settle();
    told();
    std::thread::sleep(3 * TICK);
    assert_eq!((told(), rig.q.summary(SESSION)), ((0, 0), Summary::default()));
}

#[test]
fn a_pause_keeps_the_place_and_forgets_the_speed() {
    let Some(rig) = Rig::new() else { return };
    std::fs::write(rig.here("huge"), pattern(40_000_000)).unwrap();
    let id = rig.q.enqueue(SESSION, Direction::Upload, rig.here("huge"), rig.remote("huge"), IfExists::Ask, false);
    rig.wait("some progress", id, |job| job.done > 1_000_000);
    rig.q.pause(id).unwrap();
    assert_eq!((rig.job(id).state, rig.job(id).speed, rig.job(id).seconds_left()), (JobState::Paused, 0.0, None));
    wait_until("the end of the copy", || lock(&rig.q.inner).running.is_empty());
    let paused = rig.job(id);
    assert!(paused.done > 1_000_000 && paused.speed == 0.0, "{paused:?}");
    rig.q.start(id).unwrap();
    let job = rig.finished(id);
    assert_eq!((job.state, job.done), (JobState::Done, 40_000_000));
    assert!(std::fs::read(rig.there("huge")).unwrap() == pattern(40_000_000));
}

/// A queue whose connection is gone, although it is told that it is still there,
/// and a way to repair it.
fn broken(rig: &Rig) -> (Arc<TransferQueue>, impl Fn()) {
    let gone = rig.rt.block_on(async { let session = connect(rig.port).await; let _ = session.disconnect().await; session });
    let session = Arc::new(Mutex::new(gone));
    let lookup = session.clone();
    let q = TransferQueue::new(rig.rt.handle(), Arc::new(move |_| Some(lock(&lookup).clone())));
    let good = lock(&rig.session).clone().expect("the good one").1;
    (q, move || *lock(&session) = good.clone())
}

#[test]
fn what_a_broken_try_left_at_the_destination_is_no_file_of_somebody_else() {
    let Some(rig) = Rig::new() else { return };
    let names = ["half", "nothing", "other", "unknown"];
    let (q, repair) = broken(&rig);
    let ids = names.map(|name| {
        std::fs::write(rig.here(name), b"contents").unwrap();
        q.enqueue(SESSION, Direction::Upload, rig.here(name), rig.remote(name), IfExists::Ask, false)
    });
    q.set_parallel(4);
    wait_until("a try", || q.all().iter().all(|job| job.retry.is_some()));
    // The connection breaks in the middle of a small file, which has no other name.
    for (name, left) in names.iter().zip(["con", "", "mine", "con"]) { std::fs::write(rig.there(name), left).unwrap(); }
    for (id, name) in ids.iter().zip(names).take(3) {
        let source = super::copy::Stamp { size: 8, modified: None };
        q.update(*id, |job| job.part = Some(Part { path: rig.remote(name), source, direct: true, new: true }));
    }
    repair();
    wait_until("the end", || q.all().iter().all(|job| job.state.finished() || job.state == JobState::TargetExists));
    let ended: Vec<_> = q.all().iter().zip(names).map(|(job, name)| (job.state.clone(), std::fs::read_to_string(rig.there(name)).unwrap())).collect();
    let whole = (JobState::Done, "contents".to_owned());
    // Somebody put another file there, or nothing is known about it: the person decides.
    let asks = |left: &str| (JobState::TargetExists, left.to_owned());
    assert_eq!(ended, [whole.clone(), whole, asks("mine"), asks("con")]);
    q.remove_ids(&ids);
    rig.no_parts();
}

#[test]
fn an_error_of_the_connection_is_shown_and_tried_again() {
    let Some(rig) = Rig::new() else { return };
    std::fs::write(rig.here("a"), b"contents").unwrap();
    let (q, repair) = broken(&rig);
    let id = q.enqueue(SESSION, Direction::Upload, rig.here("a"), rig.remote("a"), IfExists::Ask, false);
    wait_until("a try", || q.jobs()[0].retry.is_some() || q.jobs()[0].state.finished());
    let job = q.jobs().remove(0);
    assert_eq!((job.id, &job.state, job.speed), (id, &JobState::Running, 0.0), "{job:?}");
    assert!(job.retry.is_some_and(|(tries, wait)| tries == 1 && wait <= Duration::from_secs(1)) && job.note.is_some(), "{job:?}");
    repair();
    wait_until("the end", || q.jobs()[0].state.finished());
    let job = q.jobs().remove(0);
    assert_eq!((job.state, job.retry, job.note), (JobState::Done, None, None));
    assert_eq!(std::fs::read(rig.there("a")).unwrap(), b"contents");
}

#[test]
fn a_mistake_in_the_program_ends_the_job_and_not_the_queue() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let q = TransferQueue::new(rt.handle(), Arc::new(|id| { assert!(id != 1, "a mistake, on purpose"); None }));
    q.enqueue_many(new_jobs(5, false));
    let other = q.enqueue(2, Direction::Upload, "/x".into(), "/x".into(), IfExists::Ask, false);
    wait_until("the end", || q.all().iter().all(|job| job.state.finished()));
    let states = |id: u64| q.all().iter().filter(|job| (job.id == other) == (id == other)).map(|job| job.state.clone()).collect::<Vec<_>>();
    assert!(states(1).iter().all(|state| matches!(state, JobState::Failed(why) if why.contains("internal error"))), "{:?}", states(1));
    assert_eq!(states(other), [JobState::Failed(CLOSED.into())]);
}

#[test]
fn a_queue_nobody_uses_any_more_leaves_nothing_behind() {
    let (_rt, q) = queue();
    q.enqueue_many(new_jobs(20, false));
    wait_until("the end", || q.all().iter().all(|job| job.state.finished()));
    let (weak, wake) = (Arc::downgrade(&q), q.wake.clone());
    drop(q);
    wait_until("the end of the queue", || weak.upgrade().is_none());
    wait_until("the end of the scheduler", || Arc::strong_count(&wake) == 1);
}

#[test]
fn a_crash_while_the_list_is_written_leaves_the_old_one_whole() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("transfers.json");
    let (_rt, q) = still();
    q.restore(path.clone()).unwrap();
    q.adopt("shop", 1);
    q.enqueue_many(new_jobs(3, true));
    q.save();
    let whole = std::fs::read(&path).unwrap();
    // The program ends when half of the next list is written and it has no name yet.
    let (half, left) = store::prepare(&path, &whole[..whole.len() / 2]).unwrap().keep().unwrap();
    drop(half);
    assert_eq!(std::fs::read(&path).unwrap(), whole);
    let (_rt, next) = still();
    assert!(next.restore(path.clone()).unwrap().is_empty(), "paused jobs wait for the person");
    assert_eq!(next.jobs().iter().map(|job| (job.remote.clone(), job.state.clone(), job.earlier)).collect::<Vec<_>>(),
        (0..3).map(|n| (format!("/there/folder/file {n}.dat"), JobState::Paused, true)).collect::<Vec<_>>());
    assert!(!left.exists() && path.exists(), "nobody needs the half list");
}

#[test]
fn the_list_is_written_by_itself_and_once_more_at_the_end() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("transfers.json");
    let (_rt, q) = queue();
    q.restore(path.clone()).unwrap();
    q.adopt("shop", 1);
    let held = |text: &str| std::fs::read_to_string(&path).is_ok_and(|list| list.contains(text));
    q.enqueue(1, Direction::Upload, "/a".into(), "/first".into(), IfExists::Ask, true);
    let began = Instant::now();
    wait_until("the list on the disk", || held("/first"));
    assert!(began.elapsed() < Duration::from_secs(6), "{:?}", began.elapsed());
    q.enqueue(1, Direction::Upload, "/b".into(), "/second".into(), IfExists::Ask, true);
    assert!(!held("/second"), "not for every single change");
    drop(q);
    wait_until("the last list", || held("/first") && held("/second"));
}

#[test]
fn a_damaged_list_is_put_aside_and_the_next_one_is_kept_again() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("transfers.json");
    std::fs::write(&path, b"{\"jobs\": [{\"server\": \"sh").unwrap();
    let (_rt, q) = still();
    let error = q.restore(path.clone()).unwrap_err();
    let aside = folder.path().join("transfers.broken.json");
    assert!(error.contains(&aside.display().to_string()) && aside.exists() && !path.exists(), "{error}");
    q.adopt("shop", 1);
    q.enqueue_many(new_jobs(2, true));
    q.save();
    let (_rt, next) = still();
    next.restore(path).unwrap();
    assert_eq!(next.jobs().len(), 2);
}

#[test]
fn the_summary_holds_between_two_small_files() {
    let (_rt, q) = still();
    let ids = q.enqueue_many(new_jobs(300, false));
    q.set_parallel(1);
    let mut now = Instant::now();
    for left in (0..300).rev() {
        let (job, _, _, meter) = q.next_job().unwrap();
        meter.report(1_000_000, Some(1_000_000));
        now += TICK;
        assert!(q.tick(now).is_some());
        assert!(q.finish(&job, Some(Ok(JobState::Done))).is_ok());
        lock(&q.inner).busy.clear();
        // Here the next one has not started yet.
        assert_eq!(q.tick(now).is_some(), left > 0);
        let summary = q.summary(1);
        assert_eq!((summary.running, summary.queued), (0, left));
        if (1..200).contains(&left) {
            assert!((9_000_000.0..11_000_000.0).contains(&summary.bytes_per_sec) && (9.0..11.0).contains(&summary.files_per_sec), "{left}: {summary:?}");
            let seconds = left as u64 / 10;
            assert!(summary.seconds_left.is_some_and(|shown| shown.abs_diff(seconds) <= 8), "{left}: {summary:?}");
        }
    }
    assert_eq!(q.summary(1), Summary::default());
    assert_eq!(q.changes_since(0).jobs.len(), ids.len());
}

#[test]
fn several_copies_are_told_about_together_ten_times_a_second() {
    let Some(rig) = Rig::at(Some(50e6)) else { return };
    let ids: Vec<u64> = ["x", "y", "z"].iter().map(|name| {
        std::fs::File::create(rig.here(name)).unwrap().set_len(200_000_000).unwrap();
        rig.q.enqueue(SESSION, Direction::Upload, rig.here(name), rig.remote(name), IfExists::Ask, false)
    }).collect();
    for id in &ids { rig.wait("some progress", *id, |job| job.done > 0); }
    settle();
    let told = notices(&rig.q);
    let (before, began) = (rig.q.all(), Instant::now());
    std::thread::sleep(12 * TICK);
    wait_until("progress of all three", || before.iter().zip(rig.q.all().iter()).all(|(before, now)| now.done > before.done && now.speed > 0.0));
    let ((states, progress), ticks) = (told(), began.elapsed().as_millis() / TICK.as_millis());
    assert!((1..=ticks as usize + 2).contains(&progress), "{progress} notices in {ticks} ticks");
    assert_eq!(states, 0);
    let summary = rig.q.summary(SESSION);
    assert!((summary.running, summary.queued) == (3, 0) && summary.bytes_per_sec > 0.0, "{summary:?}");
    assert_eq!(rig.q.remove_ids(&ids), 3);
    rig.no_parts();
}

#[test]
fn a_list_from_an_earlier_version_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("transfers.json");
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
    let part = r#"{"path":"/srv/film.mkv.3f11c61c52.brossh-part","source":{"size":9000,"modified":1700000000}}"#;
    std::fs::write(&path, format!(r#"{{"jobs":[
        {{"server":"shop","direction":"upload","local":"film.mkv","remote":"/srv/film.mkv","if_exists":"overwrite","folder":false,"state":"waiting","size":9000,"done":4200,"part":{part},"created":{now}}},
        {{"server":"shop","direction":"download","local":"site","remote":"/srv/site","if_exists":"ask","folder":true,"state":"paused","size":500,"done":100,"part":null,"parts":[["a/b.txt",{part},50]],"created":{now}}},
        {{"server":"backup","direction":"upload","local":"x","remote":"/x","if_exists":"fail","state":{{"failed":"no space"}},"created":{now}}},
        {{"server":"gone","direction":"upload","local":"y","remote":"/y","if_exists":"ask","created":1000}}
    ]}}"#)).unwrap();
    let (_rt, q) = still();
    assert_eq!(q.restore(path.clone()).unwrap(), [("shop".to_owned(), 1)]);
    let jobs = q.jobs();
    assert_eq!(jobs.iter().map(|job| (job.remote.as_str(), job.state.clone(), job.done, job.shown)).collect::<Vec<_>>(), [
        ("/srv/film.mkv", JobState::Waiting, 4200, 4200), ("/srv/site", JobState::Paused, 100, 100), ("/x", JobState::Failed("no space".into()), 0, 0),
    ]);
    assert!(jobs[0].part.is_some() && jobs[0].if_exists == IfExists::Overwrite && jobs.iter().all(|job| job.earlier));
    assert_eq!(q.adopt("shop", 5), 1);
    assert_eq!(q.next_job().unwrap().0.done, 4200, "it goes on where it was");
    q.save();
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!((written["jobs"][0]["part"]["path"].as_str(), written["jobs"][1]["parts"][0][0].as_str()), (Some("/srv/film.mkv.3f11c61c52.brossh-part"), Some("a/b.txt")));
}

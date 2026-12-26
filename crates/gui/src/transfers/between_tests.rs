//! Copies from one server to another: two servers with a connection each.

use super::tests::pattern;
use super::*;
use crate::core::lock;
use ssh_transport::testing;

const LEFT: u64 = 21;
const RIGHT: u64 = 22;

type Sessions = Arc<Mutex<HashMap<u64, SshSession>>>;

struct Two {
    rt: tokio::runtime::Runtime,
    q: Arc<TransferQueue>,
    sessions: Sessions,
    ports: [u16; 2],
    folder: testing::Folder,
}

impl Two {
    fn new(rate: Option<f64>) -> Option<Self> {
        if !testing::sftp_server_available() { return None; }
        let folder = testing::Folder::new();
        for name in ["left", "right"] { std::fs::create_dir(folder.path().join(name)).unwrap(); }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let ports = [(); 2].map(|()| {
            let port = rt.block_on(testing::spawn_server_with_home(folder.path()));
            if rate.is_some() { testing::relay(port, testing::Line { rate, ..testing::Line::of(0) }).port } else { port }
        });
        let sessions = Sessions::default();
        let two = Self { q: Self::queue(&rt, &sessions), rt, sessions, ports, folder };
        two.come(0, LEFT);
        two.come(1, RIGHT);
        Some(two)
    }

    fn queue(rt: &tokio::runtime::Runtime, sessions: &Sessions) -> Arc<TransferQueue> {
        let sessions = sessions.clone();
        TransferQueue::new(rt.handle(), Arc::new(move |id| lock(&sessions).get(&id).filter(|s| !s.is_closed()).cloned()))
    }

    /// One of the two servers is connected as `id`.
    fn come(&self, which: usize, id: u64) -> usize {
        let session = self.rt.block_on(super::tests::connect(self.ports[which]));
        lock(&self.sessions).insert(id, session);
        self.q.adopt(["left", "right"][which], id)
    }

    fn leave(&self, id: u64) {
        let session = lock(&self.sessions).remove(&id).unwrap();
        self.rt.block_on(async { let _ = session.disconnect().await; });
    }

    fn at(&self, side: &str, name: &str) -> PathBuf { self.folder.path().join(side).join(name) }
    fn remote(&self, side: &str, name: &str) -> String { testing::remote_path(&self.at(side, name)) }

    /// The window is that of the right server; the left one takes the place of this computer.
    fn copy(&self, direction: Direction, from: &str, to: &str, folder: bool, if_exists: IfExists) -> u64 {
        let (left, right) = if direction == Direction::Upload { (from, to) } else { (to, from) };
        self.q.add(NewJob {
            session_id: RIGHT, direction, local: PathBuf::new(), far: Some(Far::new(LEFT, self.remote("left", left))), remote: self.remote("right", right),
            if_exists, paused: false, folder, size: None, origin: None,
        })
    }

    fn job(&self, id: u64) -> Job { self.q.jobs().into_iter().find(|job| job.id == id).unwrap() }

    fn wait(&self, what: &str, id: u64, done: impl Fn(&Job) -> bool) -> Job {
        for _ in 0..3000 {
            let job = self.job(id);
            if done(&job) { return job; }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{what}: {:?}", self.job(id));
    }

    fn ended(&self, id: u64) -> JobState { self.wait("the end", id, |j| j.state.finished() || j.state == JobState::TargetExists).state }

    fn no_parts(&self) {
        let parts = || ["left", "right"].iter().flat_map(|side| std::fs::read_dir(self.folder.path().join(side)).unwrap())
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.ends_with(".brossh-part")).collect::<Vec<_>>();
        for _ in 0..700 {
            if parts().is_empty() { return; }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("left over: {:?}", parts());
    }
}

#[test]
fn files_go_from_one_server_to_the_other_and_keep_their_date() {
    let Some(two) = Two::new(None) else { return };
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    for (n, len) in [0, 700, 6_000_000].into_iter().enumerate() {
        let bytes = pattern(len);
        for (direction, from, to) in [(Direction::Upload, "left", "right"), (Direction::Download, "right", "left")] {
            let (source, target) = (format!("{from} {n}.bin"), format!("copy of {from} {n}.bin"));
            std::fs::write(two.at(from, &source), &bytes).unwrap();
            std::fs::File::options().write(true).open(two.at(from, &source)).unwrap().set_modified(old).unwrap();
            let id = two.copy(direction, &source, &target, false, IfExists::Ask);
            assert_eq!(two.ended(id), JobState::Done, "{direction:?} {len}");
            let job = two.job(id);
            assert_eq!((job.done, job.size, job.destination_name()), (len as u64, Some(len as u64), target.clone()));
            assert!(std::fs::read(two.at(to, &target)).unwrap() == bytes, "{direction:?} {len}");
            assert_eq!(std::fs::metadata(two.at(to, &target)).unwrap().modified().unwrap(), old);
        }
    }
    assert!(two.job(two.q.jobs()[0].id).other_side().starts_with("left:"), "the name of the other server is told");
    two.no_parts();
}

#[test]
fn a_file_that_is_there_already_is_asked_about_on_either_server() {
    let Some(two) = Two::new(None) else { return };
    for (direction, from, to) in [(Direction::Upload, "left", "right"), (Direction::Download, "right", "left")] {
        std::fs::write(two.at(from, "a.txt"), b"new and longer").unwrap();
        std::fs::write(two.at(to, "a.txt"), b"old").unwrap();
        let id = two.copy(direction, "a.txt", "a.txt", false, IfExists::Ask);
        assert_eq!(two.ended(id), JobState::TargetExists);
        assert_eq!(std::fs::read(two.at(to, "a.txt")).unwrap(), b"old");
        two.q.rename_with_timestamp(id).unwrap();
        assert_eq!(two.ended(id), JobState::Done);
        assert_eq!(std::fs::read(two.at(to, "a.txt")).unwrap(), b"old");
        let copy = two.job(id).destination_name();
        assert_ne!(copy, "a.txt");
        assert_eq!(std::fs::read(two.at(to, &copy)).unwrap(), b"new and longer");
        let id = two.copy(direction, "a.txt", "a.txt", false, IfExists::Overwrite);
        assert_eq!(two.ended(id), JobState::Done);
        assert_eq!(std::fs::read(two.at(to, "a.txt")).unwrap(), b"new and longer");
        for name in ["a.txt", copy.as_str()] { std::fs::remove_file(two.at(to, name)).unwrap(); }
        std::fs::remove_file(two.at(from, "a.txt")).unwrap();
    }
    two.no_parts();
}

#[test]
fn a_folder_goes_over_whole_in_both_directions_and_is_known_the_second_time() {
    let Some(two) = Two::new(None) else { return };
    for (direction, from, to) in [(Direction::Upload, "left", "right"), (Direction::Download, "right", "left")] {
        let folder = format!("site {from}");
        let root = two.at(from, &folder);
        std::fs::create_dir_all(root.join("img/empty")).unwrap();
        for n in 0..60 { std::fs::write(root.join(format!("img/{n}.png")), pattern(n * 97)).unwrap(); }
        std::fs::write(root.join("large.bin"), pattern(3_000_000)).unwrap();
        let id = two.copy(direction, &folder, "copy", true, IfExists::Ask);
        assert_eq!(two.ended(id), JobState::Done, "{direction:?}");
        let info = two.job(id).folder.unwrap();
        assert_eq!((info.files, info.done), (61, 61));
        for n in 0..60 { assert!(std::fs::read(two.at(to, &format!("copy/img/{n}.png"))).unwrap() == pattern(n * 97), "{n}"); }
        assert!(std::fs::read(two.at(to, "copy/large.bin")).unwrap() == pattern(3_000_000));
        assert!(two.at(to, "copy/img/empty").is_dir());
        // Everything is there with the same size and date: nothing is asked.
        let again = two.copy(direction, &folder, "copy", true, IfExists::Ask);
        assert_eq!(two.ended(again), JobState::Done, "{direction:?}");
        std::fs::remove_dir_all(two.at(to, "copy")).unwrap();
    }
}

#[test]
fn a_pause_and_the_loss_of_either_connection_keep_the_place() {
    let Some(two) = Two::new(Some(6e6)) else { return };
    let bytes = pattern(9_000_000);
    std::fs::write(two.at("left", "big"), &bytes).unwrap();
    let id = two.copy(Direction::Upload, "big", "big", false, IfExists::Ask);
    let started = |least: u64| two.wait("some of it", id, |job| job.done >= least || job.state.finished()).done;
    started(1 << 20);
    two.q.pause(id).unwrap();
    let held = two.wait("the pause", id, |job| job.state == JobState::Paused).done;
    two.q.start(id).unwrap();
    started(held + (1 << 20));
    assert_ne!(two.job(id).state, JobState::Done);

    two.leave(LEFT);
    two.wait("waiting for the source", id, |job| job.state == JobState::Waiting);
    assert_eq!(two.come(0, LEFT + 10), 1);
    two.wait("going on", id, |job| job.state == JobState::Running || job.state.finished());
    two.leave(RIGHT);
    two.wait("waiting for the target", id, |job| job.state == JobState::Waiting || job.state.finished());
    two.come(1, RIGHT + 10);
    assert_eq!(two.ended(id), JobState::Done);
    let job = two.job(id);
    assert_eq!((job.session_id, job.far.unwrap().session_id), (RIGHT + 10, LEFT + 10));
    assert!(std::fs::read(two.at("right", "big")).unwrap() == bytes);
    two.no_parts();
}

#[test]
fn after_a_restart_a_copy_waits_for_both_servers() {
    let Some(two) = Two::new(None) else { return };
    let store = two.folder.path().join("transfers.json");
    std::fs::write(two.at("left", "a"), b"contents").unwrap();
    assert!(two.q.restore(store.clone()).unwrap().is_empty());
    let id = two.q.add(NewJob {
        session_id: RIGHT, direction: Direction::Upload, local: PathBuf::new(), far: Some(Far::new(LEFT, two.remote("left", "a"))), remote: two.remote("right", "a"),
        if_exists: IfExists::Ask, paused: true, folder: false, size: None, origin: None,
    });
    two.q.mark_dirty();
    two.q.save();
    two.q.remove(id).unwrap();

    let sessions = Sessions::default();
    let next = Two { q: Two::queue(&two.rt, &sessions), sessions, ports: two.ports, rt: two.rt, folder: two.folder };
    next.q.restore(store).unwrap();
    let id = next.q.jobs()[0].id;
    next.q.start(id).unwrap();
    next.wait("nobody there", id, |job| job.state == JobState::Waiting);
    assert_eq!(next.come(1, 31), 0, "the source is still missing");
    assert_eq!(next.job(id).state, JobState::Waiting);
    assert_eq!(next.come(0, 32), 1);
    assert_eq!(next.ended(id), JobState::Done);
    assert_eq!(std::fs::read(next.at("right", "a")).unwrap(), b"contents");
}

#[test]
fn two_folders_of_one_server_need_one_connection_and_a_file_never_replaces_itself() {
    let Some(two) = Two::new(None) else { return };
    let bytes = pattern(5_000_000);
    std::fs::write(two.at("left", "a.bin"), &bytes).unwrap();
    let copy = |from: String, to: String| two.q.add(NewJob {
        session_id: LEFT, direction: Direction::Upload, local: PathBuf::new(), far: Some(Far::new(LEFT, from)), remote: to,
        if_exists: IfExists::Overwrite, paused: false, folder: false, size: None, origin: None,
    });
    let id = copy(two.remote("left", "a.bin"), two.remote("right", "b.bin"));
    assert_eq!(two.ended(id), JobState::Done);
    assert!(std::fs::read(two.at("right", "b.bin")).unwrap() == bytes);
    let same = copy(two.remote("left", "a.bin"), two.remote("left", "a.bin"));
    assert!(two.ended(same).finished());
    assert!(std::fs::read(two.at("left", "a.bin")).unwrap() == bytes, "it is still whole");
    two.no_parts();
}

#[test]
fn a_copy_that_is_taken_away_leaves_nothing_on_the_other_server() {
    let Some(two) = Two::new(Some(4e6)) else { return };
    std::fs::write(two.at("right", "big"), pattern(9_000_000)).unwrap();
    let id = two.copy(Direction::Download, "big", "big", false, IfExists::Ask);
    two.wait("some of it", id, |job| job.done > 1 << 20);
    two.q.remove(id).unwrap();
    two.no_parts();
    assert!(!two.at("left", "big").exists() && two.at("right", "big").exists());
}

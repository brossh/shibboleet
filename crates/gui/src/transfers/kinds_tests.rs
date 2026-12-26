//! Copies between servers of different kinds, every one with every other.

use ftp_client::testing::{Item, Line, Settings, TestServer};
use ssh_transport::testing;

use super::tests::pattern;
use super::*;
use crate::remote_fs::{Backend, RemoteFilesystem};

const SSH: usize = 0;
const FTP: usize = 1;
const DAV: usize = 2;
/// Shows a file only when it is whole, as S3 does.
const ATOMIC: usize = 3;
/// A share of Windows, only with an address in `BROSSH_TEST_SHARE` such as `127.0.0.1/share/folder`.
const SHARE: usize = 4;
const NAMES: [&str; 5] = ["ssh", "ftp", "dav", "atomic", "share"];
const OLD: u64 = 1_600_000_000;

struct Kinds {
    rt: tokio::runtime::Runtime,
    q: Arc<TransferQueue>,
    ftp: TestServer,
    folder: testing::Folder,
    /// Where the files of the share are, for Windows and for the server.
    share: Option<(PathBuf, String)>,
    _drives: Vec<webdav_drive::Drive>,
}

impl Kinds {
    fn new(ftp: Settings) -> Option<Self> {
        if !testing::sftp_server_available() { return None; }
        let folder = testing::Folder::new();
        for name in NAMES { std::fs::create_dir(folder.path().join(name)).unwrap(); }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let port = rt.block_on(testing::spawn_server_with_home(folder.path()));
        let session = rt.block_on(super::tests::connect(port));
        let theirs = session.clone();
        let q = TransferQueue::new(rt.handle(), Arc::new(move |id| (id == SSH as u64).then(|| theirs.clone())));
        let (server, client) = rt.block_on(async {
            let server = TestServer::start(ftp).await;
            let options = ftp_client::FtpOptions { connections: q.ftp_connections(), ..server.options() };
            (server, FtpClient::connect(options).await.unwrap())
        });
        q.register_ftp(FTP as u64, client);
        let mut drives = Vec::new();
        for kind in [DAV, ATOMIC] {
            let root = testing::remote_path(&folder.path().join(NAMES[kind]));
            let drive = webdav_drive::Drive::start(Arc::new(rt.block_on(session.sftp()).unwrap()), root, false, rt.handle().clone()).unwrap();
            let url = drive.address();
            let fs = rt.block_on(RemoteFilesystem::connect(Backend::Webdav { url, username: "u".into(), password: "p".into() })).unwrap();
            let fs = match fs { RemoteFilesystem::Webdav(fs, _) if kind == ATOMIC => RemoteFilesystem::Other(fs), fs => fs };
            q.register_net(kind as u64, Arc::new(fs));
            drives.push(drive);
        }
        let share = std::env::var("BROSSH_TEST_SHARE").ok().map(|address| {
            let mut parts = address.splitn(3, '/').map(str::to_owned);
            let [host, share, below] = [(); 3].map(|()| parts.next().unwrap());
            let mine = format!("/{below}/brossh-test-{}", folder.path().file_name().unwrap().to_string_lossy());
            let path = PathBuf::from(format!(r"\\{host}\{share}{}", mine.replace('/', "\\")));
            std::fs::create_dir_all(&path).unwrap();
            let backend = Backend::Smb { server: format!("smb://{host}"), share: format!("/{share}"), username: String::new(), password: String::new(), workgroup: String::new() };
            q.register_net(SHARE as u64, Arc::new(rt.block_on(RemoteFilesystem::connect(backend)).unwrap()));
            (path, mine)
        });
        Some(Self { rt, q, ftp: server, folder, share, _drives: drives })
    }

    fn kinds(&self) -> Vec<usize> { (0..if self.share.is_some() { 5 } else { 4 }).collect() }

    fn at(&self, kind: usize, name: &str) -> PathBuf {
        if kind == SHARE { return self.share.as_ref().unwrap().0.join(name); }
        self.folder.path().join(NAMES[kind]).join(name)
    }

    fn remote(&self, kind: usize, name: &str) -> String {
        match kind {
            SSH => testing::remote_path(&self.at(SSH, name)),
            SHARE => format!("{}/{name}", self.share.as_ref().unwrap().1),
            _ => format!("/{name}"),
        }
    }

    fn write(&self, kind: usize, name: &str, bytes: &[u8]) {
        if kind == FTP {
            for (at, _) in name.match_indices('/') { self.ftp.set(&format!("/{}", &name[..at]), Item::Folder); }
            return self.ftp.set(&format!("/{name}"), Item::File { bytes: Arc::new(bytes.to_vec()), modified: OLD as i64, mode: 0o644 });
        }
        let path = self.at(kind, name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(OLD)).unwrap();
    }

    fn read(&self, kind: usize, name: &str) -> Option<Vec<u8>> {
        if kind == FTP { return self.ftp.bytes(&format!("/{name}")).map(|bytes| bytes.to_vec()); }
        std::fs::read(self.at(kind, name)).ok()
    }

    fn modified(&self, kind: usize, name: &str) -> u64 {
        if kind == FTP { return match self.ftp.item(&format!("/{name}")) { Some(Item::File { modified, .. }) => modified as u64, other => panic!("{other:?}") }; }
        std::fs::metadata(self.at(kind, name)).unwrap().modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()
    }

    /// The window belongs to the target, or to the source.
    fn add(&self, from: (usize, &str), to: (usize, &str), folder: bool, if_exists: IfExists, turned: bool) -> u64 {
        let (source, target) = (self.remote(from.0, from.1), self.remote(to.0, to.1));
        let (session_id, direction, remote, far) = if turned { (from.0, Direction::Download, source, Far::new(to.0 as u64, target)) }
            else { (to.0, Direction::Upload, target, Far::new(from.0 as u64, source)) };
        self.q.add(NewJob { session_id: session_id as u64, direction, local: PathBuf::new(), far: Some(far), remote, if_exists, paused: false, folder, size: None, origin: None })
    }

    fn until(&self, id: u64, done: impl Fn(&Job) -> bool) -> Job {
        let begun = Instant::now();
        loop {
            let job = self.q.jobs().into_iter().find(|job| job.id == id).unwrap();
            if done(&job) { return job; }
            assert!(begun.elapsed() < Duration::from_secs(60), "{job:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn ends(&self, id: u64) -> Job { self.until(id, |job| job.state.finished() || job.state == JobState::TargetExists) }

    fn parts(&self) -> Vec<String> {
        let mut found = Vec::new();
        for kind in self.kinds().into_iter().filter(|kind| *kind != FTP) {
            found.extend(std::fs::read_dir(self.at(kind, "")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()));
        }
        let client = lock(&self.q.inner).ftp[&(FTP as u64)].clone();
        found.extend(self.rt.block_on(client.list("/")).unwrap().into_iter().map(|entry| entry.name));
        found.retain(|name| name.ends_with(".brossh-part"));
        found
    }

    fn no_parts(&self) {
        for _ in 0..700 {
            if self.parts().is_empty() { return; }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("left over: {:?}", self.parts());
    }

    /// Every pair of different servers, and whether the target keeps the date of a file.
    fn pairs(&self) -> Vec<(usize, usize, bool)> {
        let all = self.kinds();
        all.iter().flat_map(|from| all.iter().map(move |to| (*from, *to))).filter(|(from, to)| from != to)
            .map(|(from, to)| (from, to, ![DAV, ATOMIC].contains(&to))).collect()
    }
}

impl Drop for Kinds {
    fn drop(&mut self) { if let Some((path, _)) = &self.share { let _ = std::fs::remove_dir_all(path); } }
}

#[test]
fn files_go_whole_from_every_kind_of_server_to_every_other() {
    let Some(all) = Kinds::new(Settings::default()) else { return };
    let sizes = [0, 700, 300_000, 5_000_000];
    for kind in all.kinds() { for len in sizes { all.write(kind, &format!("from {kind} {len}.bin"), &pattern(len + kind)[kind..]); } }
    for (from, to, dated) in all.pairs() {
        let jobs = sizes.map(|len| {
            let name = format!("from {from} {len}.bin");
            (len, name.clone(), all.add((from, &name), (to, &name), false, IfExists::Ask, len % 3 == 0))
        });
        for (len, name, id) in jobs {
            let job = all.ends(id);
            assert_eq!((job.state, job.done, job.size), (JobState::Done, len as u64, Some(len as u64)), "{} -> {}: {name}", NAMES[from], NAMES[to]);
            assert!(all.read(to, &name).unwrap() == pattern(len + from)[from..], "{} -> {}: {name}", NAMES[from], NAMES[to]);
            if dated && from != ATOMIC && from != DAV { assert_eq!(all.modified(to, &name), OLD, "{} -> {}: {name}", NAMES[from], NAMES[to]); }
        }
    }
    all.no_parts();
}

#[test]
fn whatever_has_the_name_already_is_asked_about_on_every_kind_of_server() {
    let Some(all) = Kinds::new(Settings::default()) else { return };
    for (from, to, _) in all.pairs() {
        let pair = format!("{} -> {}", NAMES[from], NAMES[to]);
        let name = format!("{from} to {to}.txt");
        all.write(from, &name, b"new and longer");
        all.write(to, &name, b"old");
        let id = all.add((from, &name), (to, &name), false, IfExists::Ask, true);
        assert_eq!(all.ends(id).state, JobState::TargetExists, "{pair}");
        assert_eq!(all.read(to, &name).unwrap(), b"old", "{pair}");
        all.q.rename_with_timestamp(id).unwrap();
        let job = all.ends(id);
        assert_eq!(job.state, JobState::Done, "{pair}");
        assert_eq!(all.read(to, &job.destination_name()).unwrap(), b"new and longer", "{pair}");
        assert_eq!(all.read(to, &name).unwrap(), b"old", "{pair}");
        assert_eq!(all.ends(all.add((from, &name), (to, &name), false, IfExists::Overwrite, false)).state, JobState::Done, "{pair}");
        assert_eq!(all.read(to, &name).unwrap(), b"new and longer", "{pair}");
        let job = all.ends(all.add((from, "nothing"), (to, "nothing"), false, IfExists::Ask, false));
        assert!(matches!(job.state, JobState::Failed(_)), "{pair}: {job:?}");
        assert!(all.read(to, "nothing").is_none(), "{pair}");
    }
    all.no_parts();
}

#[test]
fn folders_go_whole_from_every_kind_of_server_to_every_other() {
    let Some(all) = Kinds::new(Settings::default()) else { return };
    let files = |kind: usize| (0..24).map(move |n| (format!("{}/file {n}.txt", ["a", "a/b", "c d", "c d/e/f"][n % 4]), pattern(n * 1711 + kind)));
    for kind in all.kinds() { for (name, bytes) in files(kind) { all.write(kind, &format!("from {kind}/{name}"), &bytes); } }
    for (from, to, dated) in all.pairs() {
        let (pair, folder) = (format!("{} -> {}", NAMES[from], NAMES[to]), format!("from {from}"));
        let job = all.ends(all.add((from, &folder), (to, &folder), true, IfExists::Ask, from > to));
        assert_eq!((job.state, job.folder.map(|info| (info.files, info.done))), (JobState::Done, Some((24, 24))), "{pair}");
        for (name, bytes) in files(from) { assert!(all.read(to, &format!("{folder}/{name}")).unwrap() == bytes, "{pair}: {name}"); }
        if !dated { continue; }
        let again = all.ends(all.add((from, &folder), (to, &folder), true, IfExists::Ask, from > to));
        assert_eq!(again.state, JobState::Done, "{pair}: everything is there with the same date");
    }
}

#[test]
fn a_pause_and_a_removal_leave_nothing_behind() {
    let line = Line { window: 65_536, rate: 8_000_000, ..Line::default() };
    let Some(all) = Kinds::new(Settings { line, ..Settings::default() }) else { return };
    let bytes = pattern(6_000_000);
    all.write(FTP, "big", &bytes);
    all.write(SSH, "big", &bytes);
    let mut ways: Vec<(usize, usize)> = all.kinds().into_iter().filter(|kind| *kind != FTP).map(|to| (FTP, to)).collect();
    ways.push((SSH, FTP));
    for (from, to) in ways {
        let pair = format!("{} -> {}", NAMES[from], NAMES[to]);
        let id = all.add((from, "big"), (to, "copy"), false, IfExists::Ask, false);
        all.until(id, |job| job.done > 2 << 20 || job.state.finished());
        all.q.pause(id).unwrap();
        let paused = all.until(id, |job| job.state == JobState::Paused);
        assert!(all.read(to, "copy").is_none(), "{pair}: nobody sees half a file");
        all.q.start(id).unwrap();
        if [SSH, FTP, SHARE].contains(&to) {
            let next = all.until(id, |job| job.state == JobState::Running && job.done > 0 || job.state.finished());
            assert!(next.done + (2 << 20) >= paused.done, "{pair}: it goes on, {} after {}", next.done, paused.done);
        }
        assert_eq!(all.ends(id).state, JobState::Done, "{pair}");
        assert!(all.read(to, "copy").unwrap() == bytes, "{pair}");
        let id = all.add((from, "big"), (to, "gone"), false, IfExists::Ask, false);
        all.until(id, |job| job.done > 1 << 20 || job.state.finished());
        all.q.remove(id).unwrap();
    }
    all.no_parts();
    for kind in all.kinds() { assert!(all.read(kind, "gone").is_none(), "{}", NAMES[kind]); }
}

#[test]
fn a_server_whose_window_is_closed_ends_its_copies_in_both_directions() {
    let line = Line { window: 65_536, rate: 4_000_000, ..Line::default() };
    let Some(all) = Kinds::new(Settings { line, ..Settings::default() }) else { return };
    all.write(FTP, "big", &pattern(6_000_000));
    let id = all.add((FTP, "big"), (SSH, "copy"), false, IfExists::Ask, false);
    all.until(id, |job| job.done > 1 << 20);
    assert!(all.q.needs(FTP as u64) && all.q.needs(SSH as u64) && !all.q.needs(DAV as u64));
    all.q.close_network(FTP as u64);
    assert!(matches!(all.ends(id).state, JobState::Failed(why) if why.contains("window")));
    assert!(!all.q.needs(FTP as u64));
    let begun = Instant::now();
    while std::fs::read_dir(all.at(SSH, "")).unwrap().count() > 0 {
        assert!(begun.elapsed() < Duration::from_secs(20), "the part is still there");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_copy_of_a_saved_server_waits_when_its_window_is_closed_and_goes_on_in_the_next_one() {
    let line = Line { window: 65_536, rate: 4_000_000, ..Line::default() };
    let Some(all) = Kinds::new(Settings { line, ..Settings::default() }) else { return };
    let place = |name: &str| crate::remote_fs::Place {
        title: name.into(), saved: Some("1".into()),
        backend: Backend::Ftps { host: "nas.test".into(), port: 21, username: String::new(), password: String::new(), connections: 1 },
    };
    let open = |id: u64, name: &str| {
        let options = ftp_client::FtpOptions { connections: all.q.ftp_connections(), ..all.ftp.options() };
        all.q.register_ftp(id, all.rt.block_on(FtpClient::connect(options)).unwrap());
        all.q.register_place(id, place(name));
        all.q.adopt(&place(name).key().unwrap(), id)
    };
    all.q.adopt("ssh", SSH as u64);
    all.q.register_place(FTP as u64, place("nas"));
    all.q.adopt(&place("nas").key().unwrap(), FTP as u64);
    let bytes = pattern(6_000_000);
    all.write(FTP, "big", &bytes);
    let id = all.add((FTP, "big"), (SSH, "copy"), false, IfExists::Ask, false);
    all.until(id, |job| job.done > 1 << 20);
    all.q.close_network(FTP as u64);
    all.until(id, |job| job.state == JobState::Waiting);
    // The server has another name in the meantime.
    all.q.rename_server(&place("nas").key().unwrap(), &place("home").key().unwrap());
    assert_eq!(open(71, "home"), 1);
    assert_eq!(open(72, "home"), 0, "a second window takes nothing away from the first");
    let job = all.ends(id);
    assert_eq!((&job.state, job.far.as_ref().unwrap().session_id), (&JobState::Done, 71), "{job:?}");
    assert!(all.read(SSH, "copy").unwrap() == bytes);
    assert_eq!(std::fs::read_dir(all.at(SSH, "")).unwrap().count(), 1, "no part is left over");
}

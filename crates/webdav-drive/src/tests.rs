use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ssh_transport::{testing, ConnectOptions, Credentials, HostKeyPolicy, KnownHosts, SshSession};
use tokio::runtime::Runtime;

use super::*;

/// A folder on the test SSH server and a drive on it. The tests run outside
/// the runtime, as a program that maps a drive does.
struct Fixture {
    drive: Drive,
    folder: tempfile::TempDir,
    _session: SshSession,
    runtime: Runtime,
}

fn fixture(read_only: bool) -> Option<Fixture> {
    if !testing::sftp_server_available() {
        eprintln!("skipped: OpenSSH sftp-server is not installed");
        return None;
    }
    let runtime = Runtime::new().unwrap();
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("shared")).unwrap();
    std::fs::write(folder.path().join("outside.txt"), "private").unwrap();
    let (session, client) = runtime.block_on(async {
        let port = testing::spawn_server_with_home(folder.path()).await;
        let mut options = ConnectOptions::new("127.0.0.1", port, "drive-test");
        options.host_key_policy = HostKeyPolicy::TrustOnFirstUse;
        let known = Arc::new(Mutex::new(KnownHosts::in_memory()));
        let session = SshSession::connect(options, &Credentials::password(testing::PASSWORD), known).await.unwrap();
        let client = session.sftp().await.unwrap();
        (session, client)
    });
    let root = testing::remote_path(&folder.path().join("shared"));
    let drive = Drive::start(Arc::new(client), root, read_only, runtime.handle().clone()).unwrap();
    Some(Fixture { drive, folder, _session: session, runtime })
}

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Answer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn chunks(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(end) = data.windows(2).position(|pair| pair == b"\r\n") {
        let size = usize::from_str_radix(std::str::from_utf8(&data[..end]).unwrap(), 16).unwrap();
        if size == 0 {
            break;
        }
        out.extend_from_slice(&data[end + 2..end + 2 + size]);
        data = &data[end + 4 + size..];
    }
    out
}

impl Fixture {
    fn path(&self, name: &str) -> std::path::PathBuf {
        self.folder.path().join("shared").join(name)
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.drive.port)
    }

    /// Send a request as it is written.
    fn raw(&self, method: &str, path: &str, host: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
        let mut stream = TcpStream::connect(("127.0.0.1", self.drive.port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
        for (name, value) in headers {
            head += &format!("{name}: {value}\r\n");
        }
        if !body.is_empty() || method == "PUT" {
            head += &format!("Content-Length: {}\r\n", body.len());
        }
        stream.write_all((head + "\r\n").as_bytes()).unwrap();
        // A refusal can arrive, and the connection close, before all is sent.
        let _ = stream.write_all(body);
        let mut data = Vec::new();
        let _ = stream.read_to_end(&mut data);
        let end = data.windows(4).position(|part| part == b"\r\n\r\n").expect("an HTTP answer");
        let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let body = data.split_off(end + 4);
        let body = if head.contains("transfer-encoding: chunked") { chunks(&body) } else { body };
        Answer { status, head, body }
    }

    /// Send a request for `path` with the right secret and host.
    fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
        self.raw(method, &format!("/{}/{path}", self.drive.secret), &self.host(), headers, body)
    }

    fn status(&self, method: &str, path: &str) -> u16 {
        self.ask(method, path, &[], b"").status
    }

    fn move_to(&self, method: &str, from: &str, to: &str, overwrite: &str) -> u16 {
        let to = format!("{}{to}", self.drive.address());
        self.ask(method, from, &[("Destination", &to), ("Overwrite", overwrite)], b"").status
    }

    /// All names in the shared folder on the server.
    fn names(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.path("")).unwrap();
        let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(15), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

#[test]
fn a_folder_is_listed() {
    let Some(f) = fixture(false) else { return };
    std::fs::write(f.path("отчёт & план.txt"), "12345").unwrap();
    std::fs::create_dir(f.path("sub")).unwrap();
    std::fs::write(f.path("sub/deep.txt"), "x").unwrap();

    let list = f.ask("PROPFIND", "", &[("Depth", "1")], b"");
    assert_eq!(list.status, 207, "{}", list.head);
    let text = list.text();
    assert!(text.contains("%D0%BE%D1%82%D1%87%D1%91%D1%82%20%26%20"), "{text}");
    assert!(text.contains("getcontentlength>5<"), "{text}");
    assert!(text.contains("/sub/<"), "{text}");
    assert!(!text.contains("deep.txt"), "{text}");
    assert_eq!(f.drive.skipped(), 0);

    let only = f.ask("PROPFIND", "", &[("Depth", "0")], b"").text();
    assert!(!only.contains("sub"), "{only}");
    let file = f.ask("PROPFIND", "sub/deep.txt", &[("Depth", "1")], b"");
    assert_eq!(file.status, 207);
    assert!(file.text().contains("getcontentlength>1<"));
    assert_eq!(f.ask("PROPFIND", "none", &[("Depth", "1")], b"").status, 404);
    assert_eq!(f.ask("PROPFIND", "", &[("Depth", "infinity")], b"").status, 403);
}

#[test]
fn names_windows_cannot_show_are_counted_and_unreachable() {
    use dav_server::fs::ReadDirMeta;
    use ssh_transport::sftp::{EntryKind, RemoteEntry, RemoteStat};
    let Some(f) = fixture(false) else { return };
    // The listing of a Linux server; the test server may run on Windows.
    let entry = |name: &str, kind, permissions| RemoteEntry {
        name: name.into(),
        path: format!("/srv/{name}"),
        stat: RemoteStat {
            kind,
            size: 1,
            permissions,
            modified: None,
            modified_nanos: None,
            created: None,
            owner: None,
            group: None,
            uid: None,
            gid: None,
        },
    };
    let entries = vec![
        entry("good.txt", EntryKind::File, Some(0o644)),
        entry("what?", EntryKind::File, Some(0o644)),
        entry("aux.txt", EntryKind::File, Some(0o644)),
        entry("dot.", EntryKind::Directory, Some(0o755)),
        entry("nowhere", EntryKind::Symlink, Some(0o777)),
        entry("pipe", EntryKind::Other, Some(0o644)),
        entry("unknown", EntryKind::Other, None),
    ];
    let mut fs = f.drive.fs.clone();
    fs.listing = Some(Arc::new(("/srv".into(), entries)));
    // The same names are not counted twice.
    for _ in 0..2 {
        let shown = f.runtime.block_on(fs.entries("/srv".into(), ReadDirMeta::Data)).unwrap();
        assert_eq!(shown.iter().map(|entry| &entry.name[..]).collect::<Vec<_>>(), ["good.txt", "unknown"]);
        assert_eq!(f.drive.skipped(), 5);
    }
    for name in ["aux.txt", "what%3f", "dot."] {
        assert_eq!(f.status("GET", name), 404);
        assert_eq!(f.ask("PUT", name, &[], b"x").status, 404);
    }
}

#[test]
fn deleting_does_not_reach_through_a_link() {
    let Some(f) = fixture(false) else { return };
    std::fs::create_dir_all(f.path("real/sub")).unwrap();
    std::fs::write(f.path("real/keep.txt"), "x").unwrap();
    std::fs::write(f.path("real/sub/keep.txt"), "x").unwrap();
    if platform::fs::symlink(&f.path("real"), &f.path("link")).is_err() {
        eprintln!("skipped: links cannot be made here");
        return;
    }
    for inside in ["link/keep.txt", "link/sub/keep.txt", "link/sub"] {
        // A folder is refused with the list of what could not be deleted.
        assert!(matches!(f.status("DELETE", inside), 403 | 207), "{inside}");
    }
    assert!(f.path("real/keep.txt").exists() && f.path("real/sub/keep.txt").exists());
    f.status("DELETE", "link");
    assert!(f.path("real/keep.txt").exists(), "the folder behind the link stays");
    assert_eq!(f.status("DELETE", "real/keep.txt"), 204);
}

#[test]
fn files_are_read_whole_and_in_parts() {
    let Some(f) = fixture(false) else { return };
    let data = pattern(3 * fs::CHUNK + 17);
    std::fs::write(f.path("big.bin"), &data).unwrap();
    std::fs::write(f.path("empty"), "").unwrap();

    let all = f.ask("GET", "big.bin", &[], b"");
    assert_eq!(all.status, 200);
    assert!(all.body == data);
    let from = fs::CHUNK - 5;
    let part = f.ask("GET", "big.bin", &[("Range", &format!("bytes={from}-{}", from + 9))], b"");
    assert_eq!(part.status, 206);
    assert!(part.head.contains(&format!("content-range: bytes {from}-{}/{}", from + 9, data.len())), "{}", part.head);
    assert_eq!(part.body, &data[from..from + 10]);
    let end = f.ask("GET", "big.bin", &[("Range", "bytes=-7")], b"");
    assert_eq!((end.status, &end.body[..]), (206, &data[data.len() - 7..]));
    assert_eq!(f.ask("GET", "big.bin", &[("Range", "bytes=99999999-")], b"").status, 416);

    let head = f.ask("HEAD", "big.bin", &[], b"");
    assert!(head.head.contains(&format!("content-length: {}", data.len())) && head.body.is_empty());
    assert_eq!(f.ask("GET", "empty", &[], b"").body, b"");
    assert_eq!(f.status("GET", "none"), 404);
}

#[test]
fn files_are_written_and_replaced() {
    let Some(f) = fixture(false) else { return };
    let data = pattern(2 * fs::CHUNK + 3);
    assert_eq!(f.ask("PUT", "new%20file.bin", &[], &data).status, 201);
    assert!(std::fs::read(f.path("new file.bin")).unwrap() == data);
    assert_eq!(f.ask("PUT", "new%20file.bin", &[], b"short").status, 204);
    assert_eq!(std::fs::read(f.path("new file.bin")).unwrap(), b"short");
    assert_eq!(f.ask("PUT", "new%20file.bin", &[], b"").status, 204);
    assert_eq!(std::fs::read(f.path("new file.bin")).unwrap(), b"");
    assert_eq!(f.ask("PUT", "none/file", &[], b"x").status, 409);
    assert_eq!(f.ask("PUT", "new%20file.bin", &[("Content-Range", "bytes 0-0/9")], b"x").status, 400);
    assert_eq!(f.status("PATCH", "new%20file.bin"), 405);
    // The old content is moved aside while it is replaced, and then removed.
    wait_until("no other file is left", || f.names() == ["new file.bin"]);

    // What Windows does around a new file.
    let lock = b"<?xml version=\"1.0\"?><D:lockinfo xmlns:D=\"DAV:\"><D:lockscope><D:exclusive/></D:lockscope>\
        <D:locktype><D:write/></D:locktype><D:owner><D:href>PC\\me</D:href></D:owner></D:lockinfo>";
    let locked = f.ask("LOCK", "locked.txt", &[("Timeout", "Second-3600")], lock);
    assert_eq!(locked.status, 201);
    assert!(f.path("locked.txt").exists());
    let token = locked.head.lines().find_map(|line| line.strip_prefix("lock-token: ")).unwrap().to_owned();
    let tagged = format!("<{}locked.txt> ({token})", f.drive.address());
    assert_eq!(f.ask("PUT", "locked.txt", &[("If", &tagged)], b"content").status, 204);
    let times = b"<?xml version=\"1.0\"?><D:propertyupdate xmlns:D=\"DAV:\" xmlns:Z=\"urn:schemas-microsoft-com:\"><D:set><D:prop>\
        <Z:Win32LastModifiedTime>Sun, 09 Sep 2001 01:46:40 GMT</Z:Win32LastModifiedTime>\
        <Z:Win32FileAttributes>00000020</Z:Win32FileAttributes></D:prop></D:set></D:propertyupdate>";
    let patched = f.ask("PROPPATCH", "locked.txt", &[("If", &format!("({token})"))], times);
    assert_eq!(patched.status, 207);
    assert!(patched.text().contains("200 OK"), "{}", patched.text());
    let modified = std::fs::metadata(f.path("locked.txt")).unwrap().modified().unwrap();
    assert_eq!(modified.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(), 1_000_000_000);
    assert_eq!(f.ask("UNLOCK", "locked.txt", &[("Lock-Token", &token)], b"").status, 204);
    assert_eq!(std::fs::read(f.path("locked.txt")).unwrap(), b"content");
}

#[test]
fn files_and_folders_are_renamed_copied_and_deleted() {
    let Some(f) = fixture(false) else { return };
    assert_eq!(f.status("MKCOL", "dir"), 201);
    assert!(f.path("dir").is_dir());
    assert_eq!(f.status("MKCOL", "dir"), 405);
    assert_eq!(f.status("MKCOL", "none/dir"), 409);
    f.ask("PUT", "dir/a.txt", &[], b"a");
    f.ask("PUT", "b.txt", &[], b"b");

    assert_eq!(f.move_to("MOVE", "dir/a.txt", "dir/c.txt", "F"), 201);
    assert_eq!(f.move_to("MOVE", "dir/c.txt", "b.txt", "F"), 412);
    assert_eq!(std::fs::read(f.path("b.txt")).unwrap(), b"b");
    assert_eq!(f.move_to("MOVE", "dir/c.txt", "b.txt", "T"), 204);
    assert_eq!(std::fs::read(f.path("b.txt")).unwrap(), b"a");
    assert_eq!(f.move_to("COPY", "b.txt", "dir/copy.txt", "F"), 201);
    assert_eq!(f.move_to("COPY", "dir", "dir2", "F"), 201);
    assert_eq!(std::fs::read(f.path("dir2/copy.txt")).unwrap(), b"a");
    // A folder is never emptied to make room for something else.
    assert_eq!(f.move_to("MOVE", "b.txt", "dir2", "T"), 403);
    assert!(f.path("dir2/copy.txt").exists());

    assert_eq!(f.status("DELETE", "b.txt"), 204);
    assert_eq!(f.status("DELETE", "dir"), 204);
    assert_eq!(f.status("DELETE", "dir"), 404);
    wait_until("only the copy is left", || f.names() == ["dir2"]);
}

#[test]
fn nothing_outside_the_folder_can_be_reached() {
    let Some(f) = fixture(false) else { return };
    f.ask("PUT", "a.txt", &[], b"a");
    for path in ["../outside.txt", "%2e%2e/outside.txt", "..%2foutside.txt", "..%5coutside.txt", "x/../../outside.txt"] {
        assert_eq!(f.status("GET", path), 404, "{path}");
        assert_eq!(f.ask("PUT", path, &[], b"x").status, 404, "{path}");
        assert_eq!(f.move_to("MOVE", "a.txt", path, "T"), 403, "{path}");
    }
    // The folder itself stays, and so does what is in it.
    for path in ["", "/", "//"] {
        assert_eq!(f.status("DELETE", path), 403);
        assert_eq!(f.move_to("COPY", "a.txt", path, "T"), 403);
    }
    assert_eq!(std::fs::read(f.path("a.txt")).unwrap(), b"a");
    assert_eq!(std::fs::read(f.folder.path().join("outside.txt")).unwrap(), b"private");
}

#[test]
fn read_only_refuses_every_change() {
    let Some(f) = fixture(true) else { return };
    std::fs::write(f.path("a.txt"), "a").unwrap();
    assert_eq!(f.ask("GET", "a.txt", &[], b"").body, b"a");
    assert_eq!(f.ask("PROPFIND", "", &[("Depth", "1")], b"").status, 207);
    for method in ["PUT", "DELETE", "MKCOL", "PROPPATCH", "LOCK", "UNLOCK"] {
        assert_eq!(f.status(method, "a.txt"), 403, "{method}");
        assert_eq!(f.status(method, "new.txt"), 403, "{method}");
    }
    assert_eq!(f.move_to("MOVE", "a.txt", "b.txt", "T"), 403);
    assert_eq!(f.move_to("COPY", "a.txt", "b.txt", "T"), 403);
    assert_eq!(f.names(), ["a.txt"]);
    assert_eq!(std::fs::read(f.path("a.txt")).unwrap(), b"a");
    assert_eq!(f.drive.unsaved(), ["a.txt", "new.txt"]);
}

#[test]
fn write_protected_files_are_shown_as_such() {
    let attribute = |f: &Fixture, path: &str, depth: &str| {
        let list = f.ask("PROPFIND", path, &[("Depth", depth), ("User-Agent", "Microsoft-WebDAV-MiniRedir/10")], b"");
        let text = list.text();
        // The file is the last entry; its end tag has no value behind it.
        let value = text.rfind("Win32FileAttributes>0").expect("attributes") + "Win32FileAttributes>".len();
        text[value..value + 8].to_owned()
    };
    for read_only in [false, true] {
        let Some(f) = fixture(read_only) else { return };
        std::fs::write(f.path("a.txt"), "a").unwrap();
        for (path, depth) in [("", "1"), ("a.txt", "0")] {
            assert_eq!(attribute(&f, path, depth), if read_only { "00000021" } else { "00000020" });
        }
        let mut permissions = std::fs::metadata(f.path("a.txt")).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(f.path("a.txt"), permissions.clone()).unwrap();
        assert_eq!(attribute(&f, "", "1"), "00000021");
        assert_eq!(f.ask("PUT", "a.txt", &[], b"b").status, 403);
        assert_eq!(f.drive.unsaved(), ["a.txt"]);
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(f.path("a.txt"), permissions).unwrap();
        if !read_only {
            assert_eq!(f.ask("PUT", "a.txt", &[], b"b").status, 204);
            assert!(f.drive.unsaved().is_empty());
        }
    }
}

#[test]
fn only_the_secret_and_the_right_host_open_the_door() {
    let Some(f) = fixture(false) else { return };
    std::fs::write(f.path("a.txt"), "a").unwrap();
    let (host, secret) = (f.host(), f.drive.secret.clone());
    assert_eq!(secret.len(), 64);
    let right = format!("/{secret}/a.txt");
    assert_eq!(f.raw("GET", &right, &host, &[], b"").status, 200);

    let (short, long, upper) = (&secret[1..], format!("{secret}0"), secret.to_uppercase());
    let wrong = ["0".repeat(64), short.to_owned(), long, upper, String::new(), "DavWWWRoot".to_owned()];
    for secret in &wrong {
        for method in ["GET", "PROPFIND", "OPTIONS", "PUT"] {
            assert_eq!(f.raw(method, &format!("/{secret}/a.txt"), &host, &[], b"").status, 404, "{method}");
        }
    }
    let port = f.drive.port;
    for host in ["evil.example", "127.0.0.1", "localhost", &format!("evil.example:{port}"), &format!("localhost:{port}"), ""] {
        assert_eq!(f.raw("GET", &right, host, &[], b"").status, 404, "{host}");
    }
    assert_eq!(f.raw("GET", &right, &host, &[("Host", "evil.example")], b"").status, 404, "two hosts");
    assert_eq!(f.raw("GET", &format!("http://evil.example{right}"), &host, &[], b"").status, 404, "a proxy request");
    assert!(!format!("{:?}", f.drive).contains(&secret));
}

#[test]
fn the_top_only_says_that_webdav_is_spoken() {
    let Some(f) = fixture(false) else { return };
    std::fs::write(f.path("a.txt"), "a").unwrap();
    let answer = f.raw("OPTIONS", "/", &f.host(), &[], b"");
    assert_eq!(answer.status, 200);
    assert!(answer.head.contains("dav: 1,2") && answer.body.is_empty());
    assert!(!answer.head.contains("allow"), "{}", answer.head);
    assert_eq!(f.raw("OPTIONS", "/", "evil.example", &[], b"").status, 404);
    assert_eq!(f.raw("OPTIONS", "*", &f.host(), &[], b"").status, 404);
    for method in ["GET", "HEAD", "PROPFIND", "PUT", "DELETE", "MKCOL", "LOCK", "PROPPATCH", "TRACE"] {
        let answer = f.raw(method, "/", &f.host(), &[], b"");
        assert_eq!(answer.status, 404, "{method}");
        assert!(answer.body.is_empty() && !answer.head.contains("dav"), "{}", answer.head);
    }
}

#[test]
fn a_broken_upload_changes_nothing() {
    let Some(f) = fixture(false) else { return };
    std::fs::write(f.path("a.txt"), "old").unwrap();
    for name in ["a.txt", "new.txt"] {
        let mut stream = TcpStream::connect(("127.0.0.1", f.drive.port)).unwrap();
        let head = format!("PUT /{}/{name} HTTP/1.1\r\nHost: {}\r\nContent-Length: 9000000\r\n\r\n", f.drive.secret, f.host());
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(&pattern(2 * fs::CHUNK)).unwrap();
        wait_until("the upload has begun", || f.drive.fs.unfinished() == 1 && f.names().len() == 2);
        assert_eq!(std::fs::read(f.path("a.txt")).unwrap(), b"old");
        let list = f.ask("PROPFIND", "", &[("Depth", "1")], b"").text();
        assert!(!list.contains("brossh-upload"), "{list}");
        drop(stream);
        wait_until("the unfinished file is removed", || f.names() == ["a.txt"]);
        assert_eq!(std::fs::read(f.path("a.txt")).unwrap(), b"old");
    }

    // Stopping in the middle cleans up as well, before it returns.
    let mut stream = TcpStream::connect(("127.0.0.1", f.drive.port)).unwrap();
    let head = format!("PUT /{}/a.txt HTTP/1.1\r\nHost: {}\r\nContent-Length: 9\r\n\r\nhalf", f.drive.secret, f.host());
    stream.write_all(head.as_bytes()).unwrap();
    wait_until("the upload has begun", || f.names().len() == 2);
    f.drive.stop().unwrap();
    assert_eq!(f.names(), ["a.txt"]);
    assert_eq!(std::fs::read(f.path("a.txt")).unwrap(), b"old");
    assert!(TcpStream::connect(("127.0.0.1", f.drive.port)).is_err());
    assert!(matches!(f.drive.map(None), Err(Error::Stopped)));
    f.drive.stop().unwrap();
}

#[test]
fn errors_are_plain_sentences() {
    assert_eq!(Error::LetterInUse('Q').to_string(), "Drive letter Q: is not free.");
    for error in [Error::ServiceDisabled, Error::ServiceMissing] {
        assert!(error.to_string().contains("WebClient"));
    }
    let error = Error::Unmap('Q', 5).to_string();
    assert!(error.starts_with("Windows could not disconnect drive Q: ") && error.ends_with('.'), "{error}");
}

/// Really connects a drive letter. Windows starts its WebClient service for it.
/// `cargo test -p webdav-drive -- --ignored --nocapture`
#[cfg(windows)]
#[test]
#[ignore = "connects a real drive letter"]
fn a_real_drive_letter_reads_and_writes() {
    /// Prints what Windows asked, also when the test fails.
    struct Report<'a>(&'a Fixture);
    impl Drop for Report<'_> {
        fn drop(&mut self) {
            for line in lock(&self.0.drive.gate.seen).iter() {
                eprintln!("  {line}");
            }
        }
    }

    let f = fixture(false).expect("the test SFTP server");
    println!("available: {:?}, size limit: {:?}", available(), size_limit());
    std::fs::write(f.path("from server.txt"), "hello from the server").unwrap();
    let report = Report(&f);
    let start = Instant::now();
    let letter = f.drive.map(None).unwrap();
    println!("connected as {letter}: after {:?}", start.elapsed());
    assert_eq!(f.drive.letter(), Some(letter));
    assert!(matches!(f.drive.map(None), Err(Error::AlreadyMapped(_))));

    let drive = format!("{letter}:\\");
    let drive = Path::new(&drive);
    let names: Vec<_> = std::fs::read_dir(drive).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, ["from server.txt"]);
    assert_eq!(std::fs::read(drive.join("from server.txt")).unwrap(), b"hello from the server");

    let data = pattern(5_000_000);
    std::fs::create_dir(drive.join("папка")).unwrap();
    let file = drive.join("папка").join("new file.bin");
    let start = Instant::now();
    std::fs::write(&file, &data).unwrap();
    println!("wrote 5 MB in {:?}", start.elapsed());
    assert!(std::fs::read(f.path("папка/new file.bin")).unwrap() == data, "on the server");
    assert!(std::fs::read(&file).unwrap() == data, "through the drive");
    std::fs::write(&file, "shorter").unwrap();
    assert_eq!(std::fs::read(f.path("папка/new file.bin")).unwrap(), b"shorter");
    std::fs::rename(&file, drive.join("renamed.bin")).unwrap();
    assert_eq!(std::fs::read(f.path("renamed.bin")).unwrap(), b"shorter");
    std::fs::rename(drive.join("renamed.bin"), drive.join("from server.txt")).unwrap();
    assert_eq!(std::fs::read(f.path("from server.txt")).unwrap(), b"shorter");
    std::fs::remove_file(drive.join("from server.txt")).unwrap();
    std::fs::remove_dir(drive.join("папка")).unwrap();
    wait_until("everything is gone", || f.names().is_empty());

    drop(report);
    f.drive.stop().unwrap();
    assert_eq!(f.drive.letter(), None);
    assert!(!drive.exists(), "{letter}: is disconnected");
    assert_eq!(super::windows::target(letter), None);

    // A drive for reading only, taken away while a program has a file open.
    let f = fixture(true).unwrap();
    std::fs::write(f.path("a.txt"), "a").unwrap();
    let report = Report(&f);
    assert!(matches!(f.drive.map(Some('c')), Err(Error::LetterInUse('C'))));
    assert_eq!(f.drive.map(Some(letter.to_ascii_lowercase())).unwrap(), letter);
    assert_eq!(std::fs::read(drive.join("a.txt")).unwrap(), b"a");
    let attributes = std::fs::metadata(drive.join("a.txt")).unwrap().permissions();
    println!("shown as read-only: {}", attributes.readonly());
    println!("writing: {}", std::fs::write(drive.join("a.txt"), "b").unwrap_err());
    println!("creating: {}", std::fs::write(drive.join("b.txt"), "b").unwrap_err());
    println!("deleting: {}", std::fs::remove_file(drive.join("a.txt")).unwrap_err());
    assert_eq!(f.names(), ["a.txt"]);
    assert_eq!(std::fs::read(f.path("a.txt")).unwrap(), b"a");
    let open = std::fs::File::open(drive.join("a.txt")).unwrap();
    drop(report);
    drop(f);
    assert_eq!(super::windows::target(letter), None);
    drop(open);
}

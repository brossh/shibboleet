//! Against a server somebody else has written, with a real folder.

use std::fmt::Debug;
use std::net::IpAddr;
use std::ops::RangeInclusive;
use std::path::Path;
use std::time::SystemTime;

use futures_util::stream::{self, StreamExt};
use libunftp::options::Binder;
use libunftp::ServerBuilder;
use tokio::io::{AsyncRead, AsyncSeekExt};
use tokio::net::{TcpListener, TcpSocket};
use tokio::task::JoinHandle;
use unftp_core::auth::DefaultUser;
use unftp_core::storage::{Error, ErrorKind, Fileinfo, Metadata, Result, StorageBackend, FEATURE_RESTART};

use super::*;
use crate::testing::{CERTIFICATE, KEY};
use crate::FtpOptions;

#[derive(Debug, Clone)]
struct Folder(PathBuf);

#[derive(Debug)]
struct Meta(std::fs::Metadata);

impl Metadata for Meta {
    fn len(&self) -> u64 { self.0.len() }
    fn is_dir(&self) -> bool { self.0.is_dir() }
    fn is_file(&self) -> bool { self.0.is_file() }
    fn is_symlink(&self) -> bool { false }
    fn modified(&self) -> Result<SystemTime> { self.0.modified().map_err(problem) }
    fn uid(&self) -> u32 { 0 }
    fn gid(&self) -> u32 { 0 }
}

fn problem(error: std::io::Error) -> Error {
    let kind = if error.kind() == std::io::ErrorKind::NotFound { ErrorKind::PermanentFileNotAvailable } else { ErrorKind::LocalError };
    Error::new(kind, error)
}

impl Folder {
    fn at(&self, path: impl AsRef<Path>) -> PathBuf { self.0.join(path.as_ref().to_string_lossy().trim_start_matches(['/', '\\'])) }
}

#[async_trait::async_trait]
impl StorageBackend<DefaultUser> for Folder {
    type Metadata = Meta;

    fn supported_features(&self) -> u32 { FEATURE_RESTART }

    async fn metadata<P: AsRef<Path> + Send + Debug>(&self, _user: &DefaultUser, path: P) -> Result<Meta> {
        tokio::fs::metadata(self.at(path)).await.map(Meta).map_err(problem)
    }

    async fn list<P: AsRef<Path> + Send + Debug>(&self, _user: &DefaultUser, path: P) -> Result<Vec<Fileinfo<PathBuf, Meta>>> {
        std::fs::read_dir(self.at(path)).map_err(problem)?.map(|entry| {
            let entry = entry.map_err(problem)?;
            Ok(Fileinfo { path: entry.file_name().into(), metadata: Meta(entry.metadata().map_err(problem)?) })
        }).collect()
    }

    async fn get<P: AsRef<Path> + Send + Debug>(&self, _user: &DefaultUser, path: P, start: u64) -> Result<Box<dyn AsyncRead + Send + Sync + Unpin>> {
        let mut file = tokio::fs::File::open(self.at(path)).await.map_err(problem)?;
        file.seek(std::io::SeekFrom::Start(start)).await.map_err(problem)?;
        Ok(Box::new(file))
    }

    async fn put<P: AsRef<Path> + Send + Debug, R: AsyncRead + Send + Sync + Unpin + 'static>(&self, _user: &DefaultUser, mut input: R, path: P, start: u64) -> Result<u64> {
        let mut file = tokio::fs::OpenOptions::new().write(true).create(true).truncate(false).open(self.at(path)).await.map_err(problem)?;
        file.set_len(start).await.map_err(problem)?;
        file.seek(std::io::SeekFrom::Start(start)).await.map_err(problem)?;
        tokio::io::copy(&mut input, &mut file).await.map_err(problem)
    }

    async fn del<P: AsRef<Path> + Send + Debug>(&self, _user: &DefaultUser, path: P) -> Result<()> { tokio::fs::remove_file(self.at(path)).await.map_err(problem) }
    async fn mkd<P: AsRef<Path> + Send + Debug>(&self, _user: &DefaultUser, path: P) -> Result<()> { tokio::fs::create_dir(self.at(path)).await.map_err(problem) }
    async fn rename<P: AsRef<Path> + Send + Debug>(&self, _user: &DefaultUser, from: P, to: P) -> Result<()> { tokio::fs::rename(self.at(from), self.at(to)).await.map_err(problem) }
    async fn rmd<P: AsRef<Path> + Send + Debug>(&self, _user: &DefaultUser, path: P) -> Result<()> { tokio::fs::remove_dir(self.at(path)).await.map_err(problem) }

    async fn cwd<P: AsRef<Path> + Send + Debug>(&self, user: &DefaultUser, path: P) -> Result<()> {
        if self.metadata(user, path).await?.is_dir() { Ok(()) } else { Err(ErrorKind::PermanentDirectoryNotAvailable.into()) }
    }
}

/// Ports nobody else has. The way libunftp chooses them, two logins may wait at
/// the same port on Windows, and then each gets the files of the other one.
#[derive(Debug)]
struct OwnPorts;

#[async_trait::async_trait]
impl Binder for OwnPorts {
    async fn bind(&mut self, address: IpAddr, _ports: RangeInclusive<u16>) -> std::io::Result<TcpSocket> {
        let socket = TcpSocket::new_v4()?;
        socket.bind((address, 0).into())?;
        Ok(socket)
    }
}

/// Ends the server together with the test.
struct Unftp {
    folder: TempDir,
    task: JoinHandle<()>,
}

impl Drop for Unftp { fn drop(&mut self) { self.task.abort(); } }

async fn unftp(security: Security) -> (Unftp, FtpClient) {
    let (folder, keys) = (TempDir::new().expect("a folder"), TempDir::new().expect("a folder"));
    let (certificate, key) = (keys.path().join("cert.pem"), keys.path().join("key.pem"));
    std::fs::write(&certificate, CERTIFICATE).expect("a file");
    std::fs::write(&key, KEY).expect("a file");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let storage = Folder(folder.path().to_owned());
    let task = tokio::spawn(async move {
        let _keys = keys;
        while let Ok((login, _)) = listener.accept().await {
            let storage = storage.clone();
            // A server for each login, because only the first one of a server gets its own ports.
            let mut builder = ServerBuilder::new(Box::new(move || storage.clone())).binder(OwnPorts);
            if security == Security::Explicit { builder = builder.ftps(&certificate, &key).ftps_required(true, true); }
            tokio::spawn(builder.build().expect("a server").service(login));
        }
    });
    let mut options = FtpOptions::new("127.0.0.1", port, "anonymous", "someone@example.org", security);
    options.pinned_sha256 = Some(crate::testing::certificate_sha256());
    let limits = Limits { login: Duration::from_secs(10), reply: Duration::from_secs(5), ..quick() };
    let mut tries = 0;
    let client = loop {
        match FtpClient::connect_with(options.clone(), limits).await {
            // On a busy computer this server sometimes takes the first word of TLS for a command.
            Err(FtpError::Tls(_)) if tries < 5 => tries += 1,
            client => break client.expect("a login"),
        }
    };
    (Unftp { folder, task }, client)
}

async fn everything(security: Security) {
    let (server, client) = unftp(security).await;
    let there = |name: &str| server.folder.path().join(name);
    let (disk, bytes) = (Disk::new(), pattern(5 * MIB + 3));

    client.make_dir("/folder with space").await.expect("a folder");
    client.make_dir("/folder with space").await.expect("it is there already");
    assert!(there("folder with space").is_dir());
    client.upload(disk.with("a", &bytes), 0, bytes.len() as u64, "/folder with space/ä.bin", &none).await.expect("an upload");
    assert!(std::fs::read(there("folder with space/ä.bin")).expect("a file") == bytes);

    let entries = client.list("/folder with space").await.expect("a listing");
    assert_eq!(entries.len(), 1);
    assert_eq!((entries[0].name.as_str(), entries[0].kind, entries[0].size), ("ä.bin", Kind::File, Some(bytes.len() as u64)));
    assert!(entries[0].modified.is_some());
    assert_eq!(client.stat("/folder with space").await.expect("a folder").kind, Kind::Directory);
    assert_eq!(client.stat("/folder with space/ä.bin").await.expect("a file").size, Some(bytes.len() as u64));
    let error = client.stat("/nothing").await.expect_err("no file");
    assert!(matches!(error, FtpError::NotFound(_)), "{error}");

    client.download("/folder with space/ä.bin", None, 0, disk.create("b"), &none).await.expect("a download");
    assert!(disk.read("b") == bytes);
    // Both directions go on in the middle.
    disk.with("b", &bytes[..MIB]);
    client.download("/folder with space/ä.bin", None, MIB as u64, disk.append("b"), &none).await.expect("a download");
    assert!(disk.read("b") == bytes);
    std::fs::write(there("part"), &bytes[..2 * MIB]).expect("a file");
    client.upload(disk.with("a", &bytes), 3 * MIB as u64, bytes.len() as u64, "/part", &none).await.expect("an upload");
    assert!(std::fs::read(there("part")).expect("a file") == bytes);

    client.rename("/part", "/whole").await.expect("another name");
    assert!(there("whole").is_file() && !there("part").exists());
    client.remove_file("/whole").await.expect("gone");
    assert!(client.remove_file("/whole").await.is_err());
    client.remove_file("/folder with space/ä.bin").await.expect("gone");
    client.remove_dir("/folder with space").await.expect("gone");
    assert!(client.list("/").await.expect("a listing").is_empty());

    // Many small files over several connections.
    let (client, disk) = (&client, &disk);
    let all: Vec<_> = (0..40).map(|n| (n, disk.with(&n.to_string(), &pattern(5000 + n)))).collect();
    stream::iter(all).for_each_concurrent(12, |(n, file)| async move {
        client.upload(file, 0, 5000 + n as u64, &format!("/{n}"), &none).await.expect("an upload");
    }).await;
    assert_eq!(client.list("/").await.expect("a listing").len(), 40);
    stream::iter(0..40).for_each_concurrent(12, |n| async move {
        let name = format!("back{n}");
        client.download(&format!("/{n}"), Some(5000 + n as u64), 0, disk.create(&name), &none).await.expect("a download");
        assert!(disk.read(&name) == pattern(5000 + n));
    }).await;
    for n in 0..40 { assert!(std::fs::read(there(&n.to_string())).expect("a file") == pattern(5000 + n)); }
    assert!(client.read("/7", 1_000_000).await.expect("a file") == pattern(5007));
    client.write("/7", b"short").await.expect("a file");
    assert_eq!(std::fs::read(there("7")).expect("a file"), b"short");
    client.write("/7", &pattern(5007)).await.expect("a file");

    // One that is broken off does not disturb the next one.
    std::fs::write(there("large"), pattern(30 * MIB)).expect("a file");
    for wait in [5, 20, 60] {
        let _ = tokio::time::timeout(millis(wait), client.download("/large", Some(30 * MIB as u64), 0, disk.create("large"), &none)).await;
        assert_eq!(client.list("/").await.expect("a listing").len(), 41);
        client.download("/7", Some(5007), 0, disk.create("7"), &none).await.expect("a download");
        assert!(disk.read("7") == pattern(5007));
    }
    client.download("/large", Some(30 * MIB as u64), 0, disk.create("large"), &none).await.expect("a download");
    assert!(disk.read("large") == pattern(30 * MIB));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everything_works_with_libunftp() { everything(Security::None).await; }

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everything_works_with_libunftp_and_tls() { everything(Security::Explicit).await; }

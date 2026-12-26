//! The whole client against the server in `testing`.

use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::server::{Limits, Security};
use crate::testing::{pattern, Act, Item, Refusal, Rule, Settings, TestServer, MODIFIED};
use crate::{FtpClient, FtpError, Kind};

mod cancel;
mod chaos;
mod copies;
mod many;
mod names;
mod pool;
mod ports;
mod secure;
mod speed;
mod unftp;

const MIB: usize = 1024 * 1024;

fn millis(count: u64) -> Duration { Duration::from_millis(count) }

fn rule(rule: impl Fn(usize, &str) -> Option<Act> + Send + Sync + 'static) -> Option<Rule> { Some(Arc::new(rule)) }

/// Everything happens sooner, so that nobody has to wait for a test.
fn quick() -> Limits {
    Limits { login: millis(3000), reply: millis(1500), data: millis(2400), settle: millis(400), ..Limits::default() }
}

async fn start(settings: Settings) -> (TestServer, FtpClient) {
    let server = TestServer::start(settings).await;
    let client = FtpClient::connect_with(server.options(), quick()).await.expect("a login");
    (server, client)
}

/// Waits until something has happened in the background.
async fn until(what: &str, happened: impl Fn() -> bool) {
    let begun = Instant::now();
    while !happened() {
        assert!(begun.elapsed() < Duration::from_secs(10), "waited in vain: {what}");
        tokio::time::sleep(millis(5)).await;
    }
}

struct Disk(TempDir);

impl Disk {
    fn new() -> Self { Self(TempDir::new().expect("a folder")) }
    fn path(&self, name: &str) -> PathBuf { self.0.path().join(name) }
    fn create(&self, name: &str) -> File { File::create(self.path(name)).expect("a file") }
    fn append(&self, name: &str) -> File { File::options().write(true).open(self.path(name)).expect("a file") }
    fn read(&self, name: &str) -> Vec<u8> { std::fs::read(self.path(name)).expect("a file") }
    fn with(&self, name: &str, bytes: &[u8]) -> File {
        std::fs::write(self.path(name), bytes).expect("a file");
        File::open(self.path(name)).expect("a file")
    }
}

fn none(_: u64) {}

/// Remembers what was reported.
#[derive(Default)]
struct Reports(std::sync::Mutex<Vec<u64>>);

impl Reports {
    fn all(&self) -> Vec<u64> { self.0.lock().expect("lock").clone() }
    fn note(&self, value: u64) { self.0.lock().expect("lock").push(value); }
}

#[tokio::test]
async fn a_file_goes_up_and_comes_back_unchanged() {
    let (server, client) = start(Settings::default()).await;
    let (disk, bytes) = (Disk::new(), pattern(3 * MIB + 17));
    let sent = client.upload(disk.with("here", &bytes), 0, bytes.len() as u64, "/there", &none).await.expect("an upload");
    assert_eq!(sent, bytes.len() as u64);
    assert!(*server.bytes("/there").expect("a file") == bytes);
    assert_eq!(client.download("/there", None, 0, disk.create("back"), &none).await.expect("a download"), bytes.len() as u64);
    assert!(disk.read("back") == bytes);
}

#[tokio::test]
async fn the_futures_can_be_moved_between_threads() {
    fn may_move<T: Send>(future: T) -> T { future }
    let (_server, client) = start(Settings::default()).await;
    let disk = Disk::new();
    may_move(client.list("/")).await.expect("a listing");
    may_move(client.make_dir("/a")).await.expect("a folder");
    may_move(client.upload(disk.with("x", b"x"), 0, 1, "/a/x", &none)).await.expect("an upload");
    may_move(client.download("/a/x", None, 0, disk.create("y"), &none)).await.expect("a download");
    may_move(client.set_modified("/a/x", MODIFIED)).await.expect("an answer");
    let clone = client.clone();
    tokio::spawn(async move { clone.stat("/a/x").await }).await.expect("a task").expect("a file");
}

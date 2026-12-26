//! How fast it is on a long line. Nothing is compared here, somebody has to
//! look at the numbers:
//! `cargo test --release -p ftp-client --lib speed -- --ignored --nocapture`

use std::future::Future;
use std::pin::Pin;

use futures_util::stream::{self, StreamExt};

use super::*;
use crate::testing::Line;

const LARGE: usize = 128 * MIB;
const SMALL: usize = 200;

/// 50 ms there and back; one connection gets at most 20 MB/s, all together 120.
async fn far(security: Security, connections: usize) -> (TestServer, FtpClient) {
    let line = Line { round_trip: millis(50), window: MIB, rate: 120_000_000 };
    let server = TestServer::start(Settings { security, line, ..Settings::default() }).await;
    let mut options = server.options();
    options.connections = connections;
    let client = FtpClient::connect_with(options, Limits::default()).await.expect("a login");
    (server, client)
}

fn megabytes(begun: Instant) -> String { format!("{:.1} MB/s", LARGE as f64 / 1e6 / begun.elapsed().as_secs_f64()) }
fn files(begun: Instant) -> String { format!("{:.1} files/s", SMALL as f64 / begun.elapsed().as_secs_f64()) }

async fn large_down(server: TestServer, client: FtpClient) -> String {
    let (disk, bytes) = (Disk::new(), pattern(LARGE));
    server.put("/large", bytes.clone());
    let mut speeds = Vec::new();
    for _ in 0..2 {
        let begun = Instant::now();
        client.download("/large", Some(LARGE as u64), 0, disk.create("down"), &none).await.expect("a download");
        speeds.push(megabytes(begun));
        assert!(disk.read("down") == bytes);
    }
    format!("one large file down {}, the next one {}", speeds[0], speeds[1])
}

async fn large_up(server: TestServer, client: FtpClient) -> String {
    let (disk, bytes) = (Disk::new(), pattern(LARGE));
    let file = disk.with("up", &bytes);
    let begun = Instant::now();
    client.upload(file, 0, LARGE as u64, "/up", &none).await.expect("an upload");
    let speed = megabytes(begun);
    assert!(*server.bytes("/up").expect("a file") == bytes);
    format!("one large file up {speed}")
}

// As in the app, several files are on their way at the same time.
async fn small_down(server: TestServer, client: FtpClient) -> String {
    let (disk, client) = (&Disk::new(), &client);
    for n in 0..SMALL { server.put(&format!("/{n}"), pattern(10_000)); }
    let begun = Instant::now();
    stream::iter(0..SMALL).for_each_concurrent(16, |n| async move {
        client.download(&format!("/{n}"), Some(10_000), 0, disk.create(&n.to_string()), &none).await.expect("a download");
    }).await;
    format!("{SMALL} small files down {}", files(begun))
}

async fn small_up(_server: TestServer, client: FtpClient) -> String {
    let (disk, client) = (Disk::new(), &client);
    let all: Vec<_> = (0..SMALL).map(|n| (n, disk.with(&n.to_string(), &pattern(10_000)))).collect();
    let begun = Instant::now();
    stream::iter(all).for_each_concurrent(16, |(n, file)| async move {
        client.upload(file, 0, 10_000, &format!("/{n}"), &none).await.expect("an upload");
    }).await;
    format!("{SMALL} small files up {}", files(begun))
}

type Measure = fn(TestServer, FtpClient) -> Pin<Box<dyn Future<Output = String> + Send>>;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute and is read by a person"]
async fn speed_with_fifty_milliseconds_of_delay() {
    let measures: [Measure; 4] = [|s, c| Box::pin(large_down(s, c)), |s, c| Box::pin(large_up(s, c)), |s, c| Box::pin(small_down(s, c)), |s, c| Box::pin(small_up(s, c))];
    let mut running = Vec::new();
    for security in [Security::None, Security::Explicit] {
        for connections in [1, 8] {
            for measure in measures {
                running.push(tokio::spawn(async move {
                    let (server, client) = far(security, connections).await;
                    format!("{security:?}, {connections} connections: {}", measure(server, client).await)
                }));
            }
        }
    }
    for measure in running { println!("{}", measure.await.expect("a measure")); }
}

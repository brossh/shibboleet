//! Serving the FTP programs of this computer.
//!
//! The library could accept their connections itself, but then it opens the data ports
//! with SO_REUSEADDR, and with that Windows lets two sessions listen on the same port:
//! now and then a file went to the program that had asked for another one.

use std::{
    io,
    net::{IpAddr, Shutdown, SocketAddr},
    ops::RangeInclusive,
    sync::{
        atomic::{AtomicU32, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use libunftp::{options::Binder, Server};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    task::JoinSet,
};
use unftp_core::auth::DefaultUser;

use super::SftpStorage;

/// So many ports are tried before a program hears that there is none.
const TRIES: u32 = 1000;

/// The data ports of all sessions, handed out one after another.
#[derive(Debug, Clone)]
pub(crate) struct Ports(Arc<AtomicU32>);

impl Ports {
    /// A bridge that starts again does not begin with the ports it had just before.
    fn new() -> Self {
        Self(Arc::new(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.subsec_micros()).into()))
    }
}

#[async_trait]
impl Binder for Ports {
    async fn bind(&mut self, address: IpAddr, range: RangeInclusive<u16>) -> io::Result<TcpSocket> {
        let first = u32::from(*range.start());
        let count = (u32::from(*range.end()) + 1).saturating_sub(first);
        let mut problem = io::Error::from(io::ErrorKind::AddrNotAvailable);
        for _ in 0..count.min(TRIES) {
            let port = (first + self.0.fetch_add(1, Relaxed) % count) as u16;
            let socket = if address.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
            // Other systems only take back a port with this whose last connection has just
            // ended. Windows does so anyway, and would share the port as well.
            #[cfg(not(windows))]
            socket.set_reuseaddr(true)?;
            match socket.bind(SocketAddr::new(address, port)) {
                Ok(()) => return Ok(socket),
                Err(error) => problem = error,
            }
        }
        Err(problem)
    }
}

/// Hangs up when the bridge is stopped. The library would let the session go on for as
/// long as the program likes.
struct Line(std::net::TcpStream);

impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

fn split(stream: TcpStream) -> io::Result<(TcpStream, Line)> {
    let stream = stream.into_std()?;
    let line = Line(platform::copy_stream(&stream)?);
    Ok((TcpStream::from_std(stream)?, line))
}

/// Serve everybody who connects to `port` of this computer, each with a server that
/// `make` builds, until this future is dropped.
pub(crate) async fn serve(
    port: u16,
    make: impl Fn(Ports) -> Result<Server<SftpStorage, DefaultUser>, String>,
) -> Result<(), String> {
    let ports = Ports::new();
    // Wrong settings are known at once and not only when a program connects.
    make(ports.clone())?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await.map_err(|error| {
        if error.kind() == io::ErrorKind::AddrInUse { format!("port {port} of this computer is in use by another program") } else { format!("port {port} of this computer cannot be opened: {error}") }
    })?;
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            connection = listener.accept() => match connection.and_then(|(stream, _)| split(stream)) {
                Ok((stream, line)) => {
                    let server = make(ports.clone())?;
                    sessions.spawn(async move {
                        let _line = line;
                        let _ = server.service(stream).await;
                    });
                }
                // Such as too many open files, which passes.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(_) = sessions.join_next() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_port_is_given_to_two_sessions_at_the_same_time() {
        let mut ports = Ports::new();
        let address = IpAddr::from([127, 0, 0, 1]);
        let range = 43100..=43103;
        for _ in 0..3 {
            let mut open = Vec::new();
            for _ in 0..4 {
                // Every session has its own copy.
                open.push(ports.clone().bind(address, range.clone()).await.expect("a port").listen(8).expect("a listener"));
            }
            let mut seen: Vec<u16> = open.iter().map(|listener| listener.local_addr().unwrap().port()).collect();
            seen.sort_unstable();
            assert_eq!(seen, [43100, 43101, 43102, 43103]);
            assert!(ports.bind(address, range.clone()).await.is_err(), "all of them are taken");
            // Used and closed, they can be had again at once.
            for listener in open {
                let mut program = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
                let (mut data, _) = listener.accept().await.unwrap();
                tokio::io::AsyncWriteExt::write_all(&mut data, b"file").await.unwrap();
                drop(data);
                let mut file = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut program, &mut file).await.unwrap();
                assert_eq!(file, b"file");
            }
        }
    }
}

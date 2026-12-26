//! TCP connections, plain or protected by TLS.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, HandshakeKind, ProtocolVersion};
use tokio_rustls::TlsConnector;

use crate::error::{FtpError, Result};

/// How long one address of a host may be silent before the next one is tried too.
const NEXT_ADDRESS: Duration = Duration::from_millis(300);
/// So much encrypted data may wait for the network.
pub(crate) const UNSENT: usize = 128 * 1024;

pub(crate) enum Stream {
    Plain(TcpStream),
    /// Read through a buffer: TLS itself asks the system for 4 KB at a time.
    Tls(Box<TlsStream<BufReader<TcpStream>>>),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(tcp) => tcp,
            Self::Tls(tls) => tls.get_ref().0.get_ref(),
        }
    }

    /// Makes the end of this connection an error for the server: it must not
    /// take what it has got so far for a whole file.
    pub fn reset(&self) {
        let _ = self.tcp().set_zero_linger();
    }

    /// Whether the TLS session of the control connection was taken up.
    pub fn resumed(&self) -> bool {
        match self {
            Self::Plain(_) => true,
            Self::Tls(tls) => tls.get_ref().1.handshake_kind() == Some(HandshakeKind::Resumed),
        }
    }

    /// TLS 1.3 gives sessions that can be taken up only once.
    pub fn is_tls13(&self) -> bool {
        matches!(self, Self::Tls(tls) if tls.get_ref().1.protocol_version() == Some(ProtocolVersion::TLSv1_3))
    }
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(tcp) => Pin::new(tcp).poll_read(cx, buf),
            Self::Tls(tls) => Pin::new(tls.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(tcp) => Pin::new(tcp).poll_write(cx, buf),
            Self::Tls(tls) => Pin::new(tls.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(tcp) => Pin::new(tcp).poll_flush(cx),
            Self::Tls(tls) => Pin::new(tls.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(tcp) => Pin::new(tcp).poll_shutdown(cx),
            Self::Tls(tls) => Pin::new(tls.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Connects to the address of the host that answers first. A dead address, for
/// example IPv6 without a route, costs only a moment.
pub(crate) async fn connect_host(host: &str, port: u16) -> Result<TcpStream> {
    let host = host.trim_matches(['[', ']']);
    let addresses = tokio::net::lookup_host((host, port)).await.map_err(|_| FtpError::Connect(format!("the address of {host} is not known")))?;
    let mut addresses = addresses.collect::<Vec<_>>().into_iter();
    let (mut attempts, mut problem) = (FuturesUnordered::new(), None);
    loop {
        if let Some(address) = addresses.next() { attempts.push(connect(address)); }
        if attempts.is_empty() { return Err(problem.unwrap_or_else(|| FtpError::Connect(format!("{host} has no address")))); }
        tokio::select! {
            Some(result) = attempts.next() => match result {
                Ok(tcp) => return Ok(tcp),
                Err(error) => problem = Some(error),
            },
            () = tokio::time::sleep(NEXT_ADDRESS), if addresses.len() > 0 => {}
        }
    }
}

pub(crate) async fn connect(address: SocketAddr) -> Result<TcpStream> {
    let tcp = TcpStream::connect(address).await.map_err(|error| FtpError::connect(&error, &address.to_string()))?;
    // Commands are short and every one is waited for.
    let _ = tcp.set_nodelay(true);
    // Routers forget connections nothing goes through, and the control connection rests while a file is copied.
    let alive = socket2::TcpKeepalive::new().with_time(Duration::from_secs(30)).with_interval(Duration::from_secs(10));
    let _ = socket2::SockRef::from(&tcp).set_tcp_keepalive(&alive);
    Ok(tcp)
}

pub(crate) async fn secure(config: Arc<ClientConfig>, name: ServerName<'static>, tcp: TcpStream, buffer: usize) -> Result<Stream> {
    let connected = TlsConnector::from(config).connect(name, BufReader::with_capacity(buffer, tcp)).await;
    let mut tls = connected.map_err(|error| crate::tls::problem(&error))?;
    tls.get_mut().1.set_buffer_limit(Some(UNSENT));
    Ok(Stream::Tls(Box::new(tls)))
}

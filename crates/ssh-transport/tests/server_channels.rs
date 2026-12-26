//! Channels that the server opens: reverse tunnels, X11 and the agent. And what happens to
//! the others when nobody reads one of them.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::{Algorithm, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Handle, Msg, Session};
use russh::{Channel, ChannelId};
use ssh_transport::{start_remote, ConnectOptions, Credentials, HostKeyPolicy, HostPort, KnownHosts, PtyOptions, ShellEvent, SshSession, X11Target};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;

/// The port that the server says it listens on.
const PORT: u32 = 4242;
const FLOOD: usize = 8 * 1024 * 1024;

/// What the server learned about its only client.
#[derive(Default)]
struct Seen {
    handle: Option<Handle>,
    cookie: String,
}

#[derive(Clone, Default)]
struct Server(Arc<Mutex<Seen>>);

impl Server {
    fn handle(&self) -> Handle { self.0.lock().expect("lock").handle.clone().expect("a client") }
}

impl russh::server::Handler for Server {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> { Ok(Auth::Accept) }

    async fn auth_succeeded(&mut self, session: &mut Session) -> Result<(), Self::Error> {
        self.0.lock().expect("lock").handle = Some(session.handle());
        Ok(())
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        // Only the client, or a command, closes it.
        std::mem::forget(channel);
        Ok(())
    }

    async fn pty_request(&mut self, id: ChannelId, _: &str, _: u32, _: u32, _: u32, _: u32, _: &[(russh::Pty, u32)], session: &mut Session) -> Result<(), Self::Error> { session.channel_success(id) }

    async fn shell_request(&mut self, id: ChannelId, session: &mut Session) -> Result<(), Self::Error> { session.channel_success(id) }

    async fn agent_request(&mut self, id: ChannelId, session: &mut Session) -> Result<bool, Self::Error> {
        session.channel_success(id)?;
        Ok(true)
    }

    async fn x11_request(&mut self, id: ChannelId, _: bool, _: &str, cookie: &str, _: u32, session: &mut Session) -> Result<(), Self::Error> {
        self.0.lock().expect("lock").cookie = cookie.to_owned();
        session.channel_success(id)
    }

    async fn tcpip_forward(&mut self, _: &str, port: &mut u32, _: &mut Session) -> Result<bool, Self::Error> {
        *port = PORT;
        Ok(true)
    }

    /// `flood` sends much more than fits into a window and closes the channel, all else is repeated.
    async fn exec_request(&mut self, id: ChannelId, command: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        session.channel_success(id)?;
        let text = if command == b"flood" { vec![b'x'; FLOOD] } else { command.to_vec() };
        session.data(id, text)?;
        session.exit_status_request(id, 0)?;
        session.close(id)
    }
}

async fn connect() -> (Server, SshSession) {
    let mut config = russh::server::Config::default();
    config.keys = vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("host key")];
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = Server::default();
    let theirs = server.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("client");
        if let Ok(session) = russh::server::run_stream(Arc::new(config), stream, theirs).await { let _ = session.await; }
    });
    let mut options = ConnectOptions::new("127.0.0.1", port, "u");
    options.host_key_policy = HostKeyPolicy::TrustOnFirstUse;
    options.ssh_config = None;
    let session = SshSession::connect(options, &Credentials::password("p"), Arc::new(Mutex::new(KnownHosts::in_memory()))).await.expect("connect");
    (server, session)
}

/// Sends back whatever comes.
async fn echo(stream: impl AsyncRead + AsyncWrite) {
    let (mut read, mut write) = tokio::io::split(stream);
    let _ = tokio::io::copy(&mut read, &mut write).await;
    let _ = write.shutdown().await;
}

/// More than one window goes there and comes back.
async fn there_and_back(channel: Channel<Msg>) {
    let sent: Vec<u8> = (0..FLOOD as u32 / 4).flat_map(u32::to_le_bytes).collect();
    let (mut read, mut write) = tokio::io::split(channel.into_stream());
    let mut got = vec![0; sent.len()];
    let (written, received) = tokio::time::timeout(Duration::from_secs(60), async { tokio::join!(write.write_all(&sent), read.read_exact(&mut got)) }).await.expect("in time");
    written.expect("sent");
    received.expect("received");
    assert!(got == sent, "it came back changed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reverse_tunnel_reaches_its_target_and_nothing_else_does() {
    let (server, session) = connect().await;
    let target = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = target.local_addr().expect("address").port();
    tokio::spawn(async move { while let Ok((stream, _)) = target.accept().await { tokio::spawn(echo(stream)); } });
    let place = |port| HostPort { host: "127.0.0.1".into(), port };
    let open = |port| { let handle = server.handle(); async move { handle.channel_open_forwarded_tcpip("127.0.0.1", port, "192.0.2.1", 5).await } };
    assert!(open(PORT).await.is_err(), "nobody asked for a tunnel yet");
    let tunnel = start_remote(&session, place(0), place(port)).await.expect("tunnel");
    assert_eq!(u32::from(tunnel.remote_port().expect("port")), PORT);
    let (one, two) = (open(PORT).await.expect("accepted"), open(PORT).await.expect("accepted"));
    tokio::join!(there_and_back(one), there_and_back(two));
    assert_eq!(tunnel.connections(), 2);
    assert!(open(PORT + 1).await.is_err(), "another port");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_is_reached_only_when_it_was_offered() {
    let (server, session) = connect().await;
    let _shell = session.open_shell(&PtyOptions::default()).await.expect("shell");
    assert!(server.handle().channel_open_agent().await.is_err());

    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("agent.sock");
    let agent = platform::ipc::Listener::bind(&path).expect("agent");
    tokio::spawn(async move { while let Ok((stream, _)) = agent.accept().await { tokio::spawn(echo(stream)); } });
    let _shell = session.open_shell(&PtyOptions { agent: Some(path), ..PtyOptions::default() }).await.expect("shell");
    there_and_back(server.handle().channel_open_agent().await.expect("accepted")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_reaches_the_display_only_with_the_cookie_it_was_given() {
    let (server, session) = connect().await;
    assert!(server.handle().channel_open_x11("127.0.0.1", 1).await.is_err());

    let mut display = None;
    for number in 90..140 {
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", 6000 + number)).await { display = Some((number, listener)); break; }
    }
    let (number, listener) = display.expect("a free display");
    let target = X11Target { display: format!("127.0.0.1:{number}"), cookie: Some(vec![7; 16]) };
    let _shell = session.open_shell(&PtyOptions { x11: Some(target), ..PtyOptions::default() }).await.expect("shell");
    let hello = |cookie: &[u8]| {
        let mut hello = vec![b'l', 0, 11, 0, 0, 0, 18, 0, 16, 0, 0, 0];
        hello.extend_from_slice(b"MIT-MAGIC-COOKIE-1\0\0");
        hello.extend_from_slice(cookie);
        hello
    };
    let mut wrong = server.handle().channel_open_x11("127.0.0.1", 1).await.expect("accepted").into_stream();
    wrong.write_all(&hello(&[1; 16])).await.expect("sent");
    assert_eq!(tokio::time::timeout(Duration::from_secs(10), wrong.read(&mut [0; 8])).await.expect("in time").unwrap_or(0), 0, "it is closed");

    let given = server.0.lock().expect("lock").cookie.clone();
    let given: Vec<u8> = (0..given.len()).step_by(2).map(|at| u8::from_str_radix(&given[at..at + 2], 16).expect("hex")).collect();
    let mut program = server.handle().channel_open_x11("127.0.0.1", 1).await.expect("accepted").into_stream();
    program.write_all(&hello(&given)).await.expect("sent");
    let (mut screen, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept()).await.expect("in time").expect("a program");
    let mut got = vec![0; 48];
    screen.read_exact(&mut got).await.expect("the hello");
    assert!(got == hello(&[7; 16]), "with the cookie of the display");
    screen.write_all(b"welcome").await.expect("sent");
    let mut answer = [0; 7];
    program.read_exact(&mut answer).await.expect("answer");
    assert_eq!(&answer, b"welcome");
}

/// A full window once stopped the whole connection, and for good when the server then closed
/// the channel: <https://github.com/Eugeny/russh/issues/789>.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_that_nobody_reads_does_not_stop_the_others() {
    let (_server, session) = connect().await;
    let (mut unread, _writer) = session.exec_dialog("flood").await.expect("command");
    for n in 0..20 {
        let said = tokio::time::timeout(Duration::from_secs(10), session.exec(&format!("answer {n}"))).await.expect("in time").expect("answer");
        assert_eq!(said.stdout_lossy(), format!("answer {n}"));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut got = 0;
    let end = async { loop { match unread.next().await { Some(ShellEvent::Output(data)) => got += data.len(), Some(ShellEvent::Exit(_)) => {} Some(ShellEvent::Closed) | None => break } } };
    tokio::time::timeout(Duration::from_secs(30), end).await.expect("in time");
    assert_eq!(got, FLOOD, "nothing is lost when it is read at last");
}

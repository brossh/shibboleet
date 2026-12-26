





use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::{Algorithm, PrivateKey};
use russh::server::{Auth, Msg, Session};
use russh::{Channel, ChannelId};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;


pub const PASSWORD: &str = "right";
/// What the stand-in of [`install_sudo`] asks for.
pub const SUDO_PASSWORD: &str = "secret-not-in-logs";

pub const BANNER: &str = "Authorized use only. Shibboleet test server.\n";

pub const SFTP_SERVER: &str = "/usr/lib/openssh/sftp-server";

/// A folder for a test that is gone afterwards, whatever is in it. A program that is about to
/// end may still have one of its files open, and Windows does not delete it before.
/// Whoever owns this drops it last.
#[derive(Debug)]
pub struct Folder(std::path::PathBuf);

impl Folder {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let name = format!("brossh-test-{}-{now}-{}", std::process::id(), COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).expect("a folder for the test");
        Self(path)
    }

    pub fn path(&self) -> &std::path::Path { &self.0 }
}

impl Drop for Folder {
    fn drop(&mut self) {
        for _ in 0..500 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() { return; }
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!("{} could not be deleted", self.0.display());
    }
}

#[derive(Clone, Default)]
struct Server {
    channels: Arc<Mutex<HashMap<ChannelId, Channel<Msg>>>>,
    
    shells: Arc<Mutex<std::collections::HashSet<ChannelId>>>,
    
    home: Option<Arc<std::path::PathBuf>>,
    real_shell: bool,
    terminals: std::collections::HashSet<ChannelId>,
}

static SUDO: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// A stand-in for sudo that wants [`SUDO_PASSWORD`]. Commands run through it have
/// `ROOT=yes` in their environment. The path of the script is used instead of
/// the usual places as long as the returned value lives; one test at a time has it.
#[must_use]
pub fn install_sudo(home: &std::path::Path) -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(home.join("bin")).expect("a folder for the stand-in");
    let script = home.join("bin").join("sudo");
    std::fs::write(&script, include_str!("testing_sudo.sh").replace("\r\n", "\n")).expect("write the stand-in for sudo");
    #[cfg(unix)]
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("make it executable");
    let mut path = script.display().to_string();
    if cfg!(windows) { path = path.replace('\\', "/"); }
    *SUDO.lock().expect("lock") = Some(path);
    turn
}

pub(crate) fn sudo() -> Option<String> { SUDO.lock().expect("lock").clone() }

impl russh::server::Handler for Server {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        Ok(Some(BANNER.to_string()))
    }

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if password == PASSWORD {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels
            .lock()
            .expect("lock")
            .insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _term: &str,
        _cols: u32,
        _rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.terminals.insert(id);
        session.channel_success(id)?;
        Ok(())
    }

    
    async fn channel_close(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.lock().expect("lock").remove(&id);
        self.shells.lock().expect("lock").remove(&id);
        session.close(id)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.lock().expect("lock").remove(&id);
        if self.real_shell {
            let channel = channel.expect("shell channel");
            let mut child = shell_command().expect("a shell for the fixture")
                .env("PS1", "fixture@localhost:/tmp$ ")
                .env("HISTFILE", "/dev/null")
                .env("TERM", "xterm")
                .current_dir(self.home.as_deref().expect("shell home"))
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true).spawn().expect("spawn fixture PTY shell");
            // The shell and what it started end together with this server.
            #[cfg(windows)]
            let job = platform::Job::for_process(child.raw_handle().expect("running shell"), true).expect("job for the shell");
            session.channel_success(id)?;
            tokio::spawn(async move {
                #[cfg(windows)]
                let _job = job;
                let mut stdin = child.stdin.take().expect("stdin");
                let mut stdout = child.stdout.take().expect("stdout");
                let (mut rx, mut tx) = tokio::io::split(channel.into_stream());
                tokio::select! {
                    _ = tokio::io::copy(&mut rx, &mut stdin) => {},
                    _ = tokio::io::copy(&mut stdout, &mut tx) => {},
                }
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
            });
            return Ok(());
        }
        self.shells.lock().expect("lock").insert(id);
        session.channel_success(id)?;
        session.data(id, b"READY\n".to_vec())?;
        Ok(())
    }

    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.shells.lock().expect("lock").contains(&id) {
            return Ok(());
        }
        
        if data == b"exit\n" || data == b"exit\r" {
            session.exit_status_request(id, 0)?;
            session.eof(id)?;
            session.close(id)?;
            return Ok(());
        }
        let mut out = b"ECHO:".to_vec();
        out.extend_from_slice(data);
        session.data(id, out)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        id: ChannelId,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.shells.lock().expect("lock").contains(&id) {
            session.data(id, format!("SIZE {cols}x{rows}\n").into_bytes())?;
        }
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.lock().expect("lock").remove(&id);
        let refused = self.home.as_ref().is_some_and(|home| home.join(NO_MORE_CHANNELS).exists());
        let (Some(channel), "sftp", false) = (channel, name, refused) else {
            session.channel_failure(id)?;
            return Ok(());
        };
        serve_sftp(channel, id, session, self.home.clone())
    }

    
    async fn exec_request(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.lock().expect("lock").remove(&id);
        match (channel, data == SFTP_SERVER.as_bytes()) {
            (Some(channel), true) => serve_sftp(channel, id, session, self.home.clone()),
            (Some(channel), false) if self.real_shell && (self.terminals.contains(&id) || data.windows(11).any(|w| w == b"OXIDE_SUDO_" || w == b"BROSSH_ROOT")) => {
                let command = String::from_utf8_lossy(data).into_owned();
                // A script that came over stdin works on after its end.
                let patience = Duration::from_secs(if command.contains("BROSSH_ROOT") { 30 } else { 2 });
                let mut bash = if self.terminals.contains(&id) {
                    in_terminal(&["-c", &command]).expect("a terminal for the fixture")
                } else {
                    let mut bash = bash_command().expect("bash for the fixture");
                    bash.args(["--noprofile", "--norc", "-c", &command]);
                    bash
                };
                let mut child = bash.env("TERM", "dumb").env("SHELL", "/bin/sh").current_dir(self.home.as_deref().expect("shell home"))
                    .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
                    .kill_on_drop(true).spawn().expect("run bash");
                // When the test ends in the middle of a command, all it started ends too. Otherwise
                // the pipes stay open, and the end of the test waits for them.
                #[cfg(windows)]
                let job = child.raw_handle().map(|handle| platform::Job::for_process(handle, true).expect("job for the command"));
                session.channel_success(id)?;
                let handle = session.handle();
                tokio::spawn(async move {
                    #[cfg(windows)]
                    let job = job;
                    let mut stdin = child.stdin.take().expect("stdin");
                    let (mut stdout, mut stderr) = (child.stdout.take().expect("stdout"), child.stderr.take().expect("stderr"));
                    let (mut read, _write) = channel.split();
                    let input = async {
                        let mut reader = read.make_reader();
                        let _ = tokio::io::copy(&mut reader, &mut stdin).await;
                        drop(stdin);
                    };
                    let output = async {
                        let out = async {
                            let mut buffer = vec![0; 32 * 1024];
                            while let Ok(n @ 1..) = tokio::io::AsyncReadExt::read(&mut stdout, &mut buffer).await { let _ = handle.data(id, buffer[..n].to_vec()).await; }
                        };
                        let err = async {
                            let mut buffer = vec![0; 4096];
                            while let Ok(n @ 1..) = tokio::io::AsyncReadExt::read(&mut stderr, &mut buffer).await { let _ = handle.extended_data(id, 1, buffer[..n].to_vec()).await; }
                        };
                        tokio::join!(out, err);
                    };
                    tokio::pin!(input);
                    tokio::pin!(output);
                    tokio::select! {
                        _ = &mut output => {}
                        _ = &mut input => { let _ = tokio::time::timeout(patience, &mut output).await; }
                    }
                    let ended = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                    if ended.is_err() { let _ = child.kill().await; }
                    let status = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(255);
                    // As on a server, a program left in the background goes on.
                    #[cfg(windows)]
                    std::mem::forget(job);
                    let _ = handle.exit_status_request(id, status as u32).await;
                    let _ = handle.eof(id).await;
                    let _ = handle.close(id).await;
                });
                Ok(())
            }
            (Some(channel), false) if self.real_shell => {
                let command = String::from_utf8_lossy(data).into_owned();
                let home = self.home.clone().expect("shell home");
                session.channel_success(id)?;
                let handle = session.handle();
                tokio::spawn(async move {
                    // The channel stays open until the answer is on its way.
                    let _channel = channel;
                    let mut bash = bash_command().expect("bash for the fixture");
                    let child = bash.args(["--noprofile", "--norc", "-c", &command]).current_dir(home.as_ref())
                        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
                        .kill_on_drop(true).spawn().expect("run bash");
                    // This bash starts a program by copying itself. If only the original ends, the copy
                    // waits 300 seconds for it, and the end of the test waits for the copy.
                    #[cfg(windows)]
                    let job = child.raw_handle().map(|handle| platform::Job::for_process(handle, true).expect("job for the command"));
                    let output = child.wait_with_output().await.expect("output of bash");
                    // As on a server, a program left in the background goes on.
                    #[cfg(windows)]
                    std::mem::forget(job);
                    if !output.stdout.is_empty() { let _ = handle.data(id, output.stdout).await; }
                    if !output.stderr.is_empty() { let _ = handle.extended_data(id, 1, output.stderr).await; }
                    let _ = handle.exit_status_request(id, output.status.code().unwrap_or(255) as u32).await;
                    let _ = handle.eof(id).await;
                    let _ = handle.close(id).await;
                });
                Ok(())
            }
            _ => {
                session.channel_failure(id)?;
                Ok(())
            }
        }
    }
}

fn serve_sftp(
    channel: Channel<Msg>,
    id: ChannelId,
    session: &mut Session,
    home: Option<Arc<std::path::PathBuf>>,
) -> Result<(), russh::Error> {
    {
        let mut cmd = tokio::process::Command::new(sftp_server_binary().unwrap_or(SFTP_SERVER));
        if let Some(home) = home {
            cmd.arg("-d").arg(home.as_os_str());
        }
        let mut child = cmd
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn sftp-server");
        session.channel_success(id)?;
        tokio::spawn(async move {
            let mut stdin = child.stdin.take().expect("stdin");
            let mut stdout = child.stdout.take().expect("stdout");
            let (mut rx, mut tx) = tokio::io::split(channel.into_stream());
            // The program ends, and closes its files, when nothing more can come.
            let up = async move {
                let _ = tokio::io::copy(&mut rx, &mut stdin).await;
                drop(stdin);
            };
            // Nor does it wait for ever with an answer that nobody takes any more.
            let down = async move {
                let _ = tokio::io::copy(&mut stdout, &mut tx).await;
                drop(stdout);
                let _ = tx.shutdown().await;
            };
            tokio::join!(up, down);
            let _ = child.wait().await;
        });
        Ok(())
    }
}


/// How the test SFTP server names a local file: `/C:/dir/file` on Windows.
pub fn remote_path(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    if cfg!(windows) {
        let text = text.trim_start_matches(r"\\?\").replace('\\', "/");
        // The one that comes with Git calls drive C `/c`.
        if sftp_server_binary().is_some_and(|binary| binary.contains("Git")) {
            if let Some((drive, rest)) = text.split_once(':') { return format!("/{}{rest}", drive.to_lowercase()); }
        }
        return format!("/{text}");
    }
    text
}

pub fn sftp_server_available() -> bool {
    sftp_server_binary().is_some()
}


pub async fn spawn_server() -> u16 {
    spawn_server_as(None).await
}

/// With another name than that of the library.
pub async fn spawn_server_as(name: Option<&'static str>) -> u16 { spawn(None, false, name).await }

/// What a server with the SFTP program of Windows calls itself, if that is the one used here.
pub fn windows_name() -> Option<&'static str> {
    sftp_server_binary().filter(|path| path.contains("\\OpenSSH")).map(|_| "SSH-2.0-OpenSSH_for_Windows_8.0")
}


pub async fn spawn_server_with_home(home: &std::path::Path) -> u16 {
    spawn(Some(Arc::new(home.to_path_buf())), false, None).await
}

/// As long as this file is in its home, a server opens no further channel for SFTP.
pub const NO_MORE_CHANNELS: &str = "no-more-channels";

/// A server that calls itself OpenSSH, as most servers do.
pub async fn spawn_openssh(home: &std::path::Path) -> u16 {
    spawn(Some(Arc::new(home.to_path_buf())), false, Some("SSH-2.0-OpenSSH_9.6")).await
}

/// bash without a terminal, for single commands.
fn bash_command() -> Option<tokio::process::Command> {
    if !cfg!(windows) { return Some(tokio::process::Command::new("bash")); }
    let bin = std::path::Path::new(&std::env::var_os("ProgramFiles")?).join("Git").join("usr").join("bin");
    let mut path = bin.clone().into_os_string();
    path.push(";");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    let mut command = tokio::process::Command::new(bin.join("bash.exe"));
    command.env("PATH", path);
    Some(command)
}

/// bash in a real pseudo-terminal, connected to stdin and stdout.
fn shell_command() -> Option<tokio::process::Command> { in_terminal(&["-i"]) }

fn in_terminal(arguments: &[&str]) -> Option<tokio::process::Command> {
    if cfg!(windows) {
        let root = std::env::var_os("ProgramFiles")?;
        let bin = std::path::Path::new(&root).join("Git").join("usr").join("bin");
        let (perl, bash) = (bin.join("perl.exe"), bin.join("bash.exe"));
        if !perl.is_file() || !bash.is_file() {
            return None;
        }
        let mut path = bin.into_os_string();
        path.push(";");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let mut command = tokio::process::Command::new(perl);
        command.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/src/testing_pty.pl"))
            .args(["bash", "--noprofile", "--norc"]).args(arguments).env("PATH", path);
        return Some(command);
    }
    std::process::Command::new("script").arg("--version").output().ok()?;
    let mut command = tokio::process::Command::new("script");
    let words: Vec<String> = ["/bin/bash", "--noprofile", "--norc"].iter().chain(arguments).map(|word| oxideterm_parts::shell::shell_quote(word)).collect();
    command.args(["--quiet", "--flush", "--return", "--command", &words.join(" "), "/dev/null"]);
    Some(command)
}

/// Whether [`spawn_shell_server`] works here: it needs util-linux `script`, or
/// Git for Windows.
pub fn shell_available() -> bool {
    shell_command().is_some()
}

/// A real local bash PTY for integration tests; see [`shell_available`].
pub async fn spawn_shell_server(home: &std::path::Path) -> u16 {
    spawn(Some(Arc::new(home.to_path_buf())), true, None).await
}

async fn spawn(home: Option<Arc<std::path::PathBuf>>, real_shell: bool, name: Option<&'static str>) -> u16 {
    let mut config = russh::server::Config::default();
    config.keys = vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("host key")];
    config.auth_rejection_time = Duration::from_millis(1);
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    config.nodelay = true;
    if let Some(name) = name { config.server_id = russh::SshId::Standard(name.into()); }
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let config = config.clone();
            let server = Server {
                home: home.clone(),
                real_shell,
                ..Server::default()
            };
            tokio::spawn(async move {
                if let Ok(s) = russh::server::run_stream(config, stream, server).await {
                    let _ = s.await;
                }
            });
        }
    });
    port
}


/// `BROSSH_SFTP_SERVER` chooses another one than the first that is found.
fn sftp_server_binary() -> Option<&'static str> {
    static CHOSEN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let chosen = CHOSEN.get_or_init(|| std::env::var("BROSSH_SFTP_SERVER").ok().filter(|path| std::path::Path::new(path).is_file()));
    if let Some(chosen) = chosen { return Some(chosen); }
    [
        SFTP_SERVER,
        "/usr/lib/ssh/sftp-server",
        r"C:\Windows\System32\OpenSSH\sftp-server.exe",
        r"C:\Program Files\OpenSSH-Win64\sftp-server.exe",
        r"C:\Program Files\OpenSSH\sftp-server.exe",
    ]
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file())
}

/// The way between two computers.
#[derive(Debug, Clone, Copy)]
pub struct Line {
    /// The time a question and its answer need.
    pub trip: Duration,
    /// Bytes one connection can have on the way, as TCP allows it.
    pub window: usize,
    /// Bytes per second for each direction, shared by all connections.
    pub rate: Option<f64>,
}

impl Line {
    pub fn of(trip_ms: u64) -> Self { Self { trip: Duration::from_millis(trip_ms), window: 4 * 1024 * 1024, rate: None } }
}

/// Stands between a client and a server on this computer, as if they were far apart.
pub struct Relay {
    pub port: u16,
    state: Arc<RelayState>,
}

#[derive(Default)]
struct RelayState {
    ways: Mutex<Vec<Arc<Way>>>,
    /// Connections after this many are closed at once.
    most: std::sync::atomic::AtomicUsize,
}

/// One connection through the relay.
#[derive(Default)]
struct Way {
    ends: Mutex<Vec<std::net::TcpStream>>,
    frozen: std::sync::atomic::AtomicBool,
    moved: std::sync::atomic::AtomicU64,
}

impl Relay {
    /// How many connections were made.
    pub fn made(&self) -> usize { self.state.ways.lock().expect("lock").len() }

    /// Bytes that went over connection `n`, both ways.
    pub fn moved(&self, n: usize) -> u64 {
        self.state.ways.lock().expect("lock").get(n).map_or(0, |way| way.moved.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Break connection `n`.
    pub fn cut(&self, n: usize) {
        if let Some(way) = self.state.ways.lock().expect("lock").get(n) {
            for end in way.ends.lock().expect("lock").iter() { let _ = end.shutdown(std::net::Shutdown::Both); }
        }
    }

    /// Connection `n` stays, but nothing comes through any more.
    pub fn freeze(&self, n: usize) {
        if let Some(way) = self.state.ways.lock().expect("lock").get(n) { way.frozen.store(true, std::sync::atomic::Ordering::Relaxed); }
    }

    /// Everything that waited goes on.
    pub fn thaw(&self, n: usize) {
        if let Some(way) = self.state.ways.lock().expect("lock").get(n) { way.frozen.store(false, std::sync::atomic::Ordering::Relaxed); }
    }

    /// Let in `most` connections altogether.
    pub fn allow(&self, most: usize) { self.state.most.store(most, std::sync::atomic::Ordering::Relaxed); }
}

pub fn relay(port: u16, line: Line) -> Relay {
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::atomic::Ordering;
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let here = listener.local_addr().expect("address").port();
    let state = Arc::new(RelayState { most: usize::MAX.into(), ..RelayState::default() });
    let theirs = state.clone();
    let free = [Arc::new(Mutex::new(std::time::Instant::now())), Arc::new(Mutex::new(std::time::Instant::now()))];
    std::thread::spawn(move || for client in listener.incoming() {
        let Ok(client) = client else { return };
        let way = Arc::new(Way::default());
        {
            let mut ways = theirs.ways.lock().expect("lock");
            ways.push(way.clone());
            if ways.len() > theirs.most.load(Ordering::Relaxed) { let _ = client.shutdown(Shutdown::Both); continue; }
        }
        let free = free.clone();
        std::thread::spawn(move || {
            // Opening a connection takes a round trip.
            std::thread::sleep(line.trip);
            let Ok(server) = TcpStream::connect(("127.0.0.1", port)) else { return };
            let _ = (client.set_nodelay(true), server.set_nodelay(true));
            let copy = |stream: &TcpStream| stream.try_clone().expect("a second end");
            *way.ends.lock().expect("lock") = vec![copy(&client), copy(&server)];
            carry(copy(&client), copy(&server), line, free[0].clone(), way.clone());
            carry(server, client, line, free[1].clone(), way);
        });
    });
    Relay { port: here, state }
}

/// What is on the way: when it arrives, and what.
#[derive(Default)]
struct UnderWay {
    pieces: std::collections::VecDeque<(std::time::Instant, Vec<u8>)>,
    bytes: usize,
    ended: bool,
}

fn carry(mut from: std::net::TcpStream, mut to: std::net::TcpStream, line: Line, free: Arc<Mutex<std::time::Instant>>, way: Arc<Way>) {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;
    use std::time::Instant;
    let shared = Arc::new((Mutex::new(UnderWay::default()), std::sync::Condvar::new()));
    let end = shared.clone();
    std::thread::spawn(move || {
        let (state, moved) = &*shared;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let n = from.read(&mut buffer).unwrap_or(0);
            let mut state = state.lock().expect("lock");
            if n == 0 || state.ended { state.ended = true; moved.notify_all(); return; }
            let now = Instant::now();
            let sent = match line.rate {
                Some(rate) => { let mut free = free.lock().expect("lock"); *free = (*free).max(now) + Duration::from_secs_f64(n as f64 / rate); *free }
                None => now,
            };
            state.pieces.push_back((sent + line.trip / 2, buffer[..n].to_vec()));
            state.bytes += n;
            moved.notify_all();
            while state.bytes >= line.window && !state.ended { state = moved.wait(state).expect("lock"); }
        }
    });
    std::thread::spawn(move || {
        let (state, moved) = &*end;
        loop {
            let (due, bytes) = {
                let mut state = state.lock().expect("lock");
                loop {
                    if let Some(next) = state.pieces.pop_front() { break next; }
                    if state.ended { let _ = to.shutdown(std::net::Shutdown::Write); return; }
                    state = moved.wait(state).expect("lock");
                }
            };
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            while way.frozen.load(Ordering::Relaxed) { std::thread::sleep(Duration::from_millis(50)); }
            let good = to.write_all(&bytes).is_ok();
            way.moved.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            let mut state = state.lock().expect("lock");
            state.bytes -= bytes.len();
            state.ended |= !good;
            moved.notify_all();
            if !good { return; }
        }
    });
}

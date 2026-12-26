//! A small FTP server for tests. It keeps its files in memory, can be told to
//! behave like the odd ones out there, and can sit at the end of a long line.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, sleep_until, timeout, Instant};
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::server::ServerSessionMemoryCache;
use tokio_rustls::rustls::{version, HandshakeKind, ServerConfig};
use tokio_rustls::TlsAcceptor;

use crate::listing::{format_time, parse_time};
use crate::server::{FtpOptions, Security};

pub const USER: &str = "me";
pub const PASSWORD: &str = "right";

/// Made with OpenSSL for these tests and good for nothing else: the key is no secret.
pub const CERTIFICATE: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBwjCCAWigAwIBAgIUfYP5dd2r7RjOXhX2v3gHCpwm3WYwCgYIKoZIzj0EAwIw\n\
HTEbMBkGA1UEAwwSQnJvU1NIIHRlc3Qgc2VydmVyMCAXDTI2MTIyNDIyMzgyMloY\n\
DzIxMjYxMTMwMjIzODIyWjAdMRswGQYDVQQDDBJCcm9TU0ggdGVzdCBzZXJ2ZXIw\n\
WTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAS3HgrJj7d0D8QpU2EBgPps/6yJnKix\n\
/blx0OS9CA14aREiqXd/VJTNFNGwj1LZsnm91oADojO8cAyEgs7QbFwCo4GDMIGA\n\
MCwGA1UdEQQlMCOCCWxvY2FsaG9zdIcEfwAAAYcQAAAAAAAAAAAAAAAAAAAAATAM\n\
BgNVHRMBAf8EAjAAMA4GA1UdDwEB/wQEAwIHgDATBgNVHSUEDDAKBggrBgEFBQcD\n\
ATAdBgNVHQ4EFgQU+6UepoMLyGIwbHRBwuKjrp8Vv0wwCgYIKoZIzj0EAwIDSAAw\n\
RQIgXD8JqUr4HItLjfUctnKJqR8CI3VEhXOlkjDqh7KXN8kCIQDq43EsTwszDLhj\n\
fhG7gHPKEyaLErqCpGhYWWH3F58fAQ==\n\
-----END CERTIFICATE-----\n\
";
pub const KEY: &str = "\
-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg/NwdYD/khVtPjzNZ\n\
ItiSqEdKhTtNDD/w9zkq3SGvtWmhRANCAAS3HgrJj7d0D8QpU2EBgPps/6yJnKix\n\
/blx0OS9CA14aREiqXd/VJTNFNGwj1LZsnm91oADojO8cAyEgs7QbFwC\n\
-----END PRIVATE KEY-----\n\
";

pub fn certificate_sha256() -> [u8; 32] {
    Sha256::digest(CertificateDer::from_pem_slice(CERTIFICATE.as_bytes()).expect("a certificate")).into()
}

/// Bytes that are different at every place of a file.
pub fn pattern(len: usize) -> Vec<u8> {
    (0..len.div_ceil(8) as u64).flat_map(|n| (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ n).to_le_bytes()).take(len).collect()
}

/// What a rule makes of a command.
#[derive(Debug, Clone)]
pub enum Act {
    /// Says this and does nothing.
    Say(String),
    /// Neither does nor says anything.
    Ignore,
    /// Closes the connection.
    HangUp,
    /// Does it a little later.
    Wait(Duration),
    /// Does it, but breaks the data connection after so many bytes.
    Cut(u64),
    /// Sends only so many bytes of a file and says that this was all.
    Short(u64),
    /// Does it, but nothing moves any more after so many bytes.
    Stall(u64),
    /// Does it, but sends only so many bytes a second.
    Slow(u64),
    /// Does it, but has no space left after so many bytes.
    Full(u64),
    /// Does it, and loses the control connection before it can say so.
    Vanish,
    /// Loses all connections when the one for the data has come, before it is secure.
    Break,
}

/// Sees the number of the login and the command.
pub type Rule = Arc<dyn Fn(usize, &str) -> Option<Act> + Send + Sync>;

/// How one login too many is turned away.
#[derive(Debug, Clone, Copy)]
pub enum Refusal {
    Greeting(&'static str),
    Login(&'static str),
    Reset,
}

/// What lies between the client and the server.
#[derive(Debug, Clone, Copy, Default)]
pub struct Line {
    pub round_trip: Duration,
    /// So many bytes of one connection may be on their way at once.
    pub window: usize,
    /// Bytes a second for all connections together; 0: no limit.
    pub rate: u64,
}

#[derive(Clone)]
pub struct Settings {
    pub security: Security,
    pub tls12_only: bool,
    /// Data connections have to take up the TLS session of their own control
    /// connection, as vsftpd, ProFTPD and FileZilla Server want it.
    pub same_session: bool,
    /// How many sessions of TLS 1.3 come with a login and with a data connection.
    pub sessions: (usize, usize),
    pub most_logins: usize,
    pub refusal: Refusal,
    pub features: Vec<&'static str>,
    pub epsv: bool,
    pub pasv_address: [u8; 4],
    /// What LIST says, in every folder.
    pub listing: Option<String>,
    /// The answer to a name that is not there.
    pub gone: &'static str,
    /// Answers arrive byte by byte.
    pub pieces: bool,
    /// Only the first command of those that arrive together is seen.
    pub single: bool,
    /// The next copy uses up the place that REST names, whatever becomes of it, and lists
    /// leave it alone, as with vsftpd. Otherwise it is forgotten after whatever went well.
    pub place_for_one: bool,
    pub greeting: &'static str,
    pub line: Line,
    pub rule: Option<Rule>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            security: Security::None, tls12_only: false, same_session: true, sessions: (2, 1), most_logins: usize::MAX, refusal: Refusal::Greeting("421 Too many connections."),
            features: vec!["EPSV", "MDTM", "MFMT", "MLST type*;size*;modify*;UNIX.mode*;", "REST STREAM", "SIZE", "UTF8"],
            epsv: true, pasv_address: [127, 0, 0, 1], listing: None, gone: "550 No such file or directory", pieces: false, single: false, place_for_one: false, greeting: "220 Test server", line: Line::default(), rule: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Item {
    File { bytes: Arc<Vec<u8>>, modified: i64, mode: u32 },
    Folder,
    Link(String),
}

struct Shared {
    settings: Settings,
    rule: Mutex<Option<Rule>>,
    tls: ServerConfig,
    items: Mutex<BTreeMap<String, Item>>,
    commands: Mutex<Vec<(usize, String)>>,
    logins: AtomicUsize,
    most: AtomicUsize,
    /// How many may be there.
    allowed: AtomicUsize,
    /// When the line can take the next byte.
    free: Mutex<Instant>,
    /// Something for all to say; without a text the connection breaks.
    all: watch::Sender<Option<String>>,
}

pub struct TestServer {
    pub port: u16,
    shared: Arc<Shared>,
    door: JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.close_door();
        self.hang_up();
    }
}

/// 24 December 2026, 15:30:00.
pub const MODIFIED: i64 = 1_798_126_200;

impl TestServer {
    pub async fn start(settings: Settings) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let versions = if settings.tls12_only { vec![&version::TLS12] } else { vec![&version::TLS13, &version::TLS12] };
        let (certificate, key) = (CertificateDer::from_pem_slice(CERTIFICATE.as_bytes()).expect("a certificate"), PrivateKeyDer::from_pem_slice(KEY.as_bytes()).expect("a key"));
        let tls = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider())).with_protocol_versions(&versions).expect("versions")
            .with_no_client_auth().with_single_cert(vec![certificate], key).expect("a key that fits");
        let shared = Arc::new(Shared {
            allowed: AtomicUsize::new(settings.most_logins), rule: Mutex::new(settings.rule.clone()), settings, tls, items: Mutex::new(BTreeMap::from([("/".to_owned(), Item::Folder)])), commands: Mutex::default(), logins: AtomicUsize::new(0),
            most: AtomicUsize::new(0), free: Mutex::new(Instant::now()), all: watch::channel(None).0,
        });
        let all = shared.clone();
        let door = tokio::spawn(async move {
            for number in 0.. {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let _ = tcp.set_nodelay(true);
                let (shared, mut hang_up) = (all.clone(), all.all.subscribe());
                tokio::spawn(async move {
                    let broken = async { while hang_up.changed().await.is_ok() { if hang_up.borrow().is_none() { return; } } };
                    tokio::select! { _ = Session::run(shared, number, tcp) => {}, () = broken => {} }
                });
            }
        });
        Self { port, shared, door }
    }

    pub fn options(&self) -> FtpOptions {
        let mut options = FtpOptions::new("127.0.0.1", self.port, USER, PASSWORD, self.shared.settings.security);
        options.pinned_sha256 = Some(certificate_sha256());
        options
    }

    /// Nobody new gets in, the TCP connection itself is refused.
    pub fn close_door(&self) { self.door.abort(); }
    /// Breaks all connections, as when the server is restarted.
    pub fn hang_up(&self) { self.shared.all.send_replace(None); }
    /// Says something on every control connection and closes it, as after a long silence.
    pub fn say_to_all(&self, text: &str) { self.shared.all.send_replace(Some(text.into())); }
    /// Another rule from now on.
    pub fn misbehave(&self, rule: Option<Rule>) { *self.shared.rule.lock().expect("lock") = rule; }
    /// From now on so many logins are let in.
    pub fn allow(&self, logins: usize) { self.shared.allowed.store(logins, SeqCst); }

    pub fn put(&self, path: &str, bytes: impl Into<Vec<u8>>) {
        self.shared.set(path, Item::File { bytes: Arc::new(bytes.into()), modified: MODIFIED, mode: 0o644 });
    }
    pub fn set(&self, path: &str, item: Item) { self.shared.set(path, item); }
    pub fn item(&self, path: &str) -> Option<Item> { self.shared.item(path) }
    pub fn bytes(&self, path: &str) -> Option<Arc<Vec<u8>>> { self.shared.file(path).map(|(bytes, _)| bytes) }

    /// All commands so far with the number of their login, without the password.
    pub fn commands(&self) -> Vec<(usize, String)> { self.shared.commands.lock().expect("lock").clone() }
    pub fn count(&self, name: &str) -> usize { self.commands().iter().filter(|(_, line)| line.split(' ').next() == Some(name)).count() }
    pub fn forget_commands(&self) { self.shared.commands.lock().expect("lock").clear(); }
    /// How many are connected now, and how many there were at the same time at most.
    pub fn logins(&self) -> usize { self.shared.logins.load(SeqCst) }
    pub fn most_logins(&self) -> usize { self.shared.most.load(SeqCst) }
}

impl Shared {
    fn set(&self, path: &str, item: Item) { self.items.lock().expect("lock").insert(path.to_owned(), item); }

    fn item(&self, path: &str) -> Option<Item> { self.items.lock().expect("lock").get(path).cloned() }

    /// The path without links: in its folders, and with `all` at its end as well.
    fn real(&self, path: &str, all: bool) -> String {
        let items = self.items.lock().expect("lock");
        let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
        let mut real = String::new();
        for (at, name) in names.iter().enumerate() {
            real = format!("{real}/{name}");
            for _ in 0..8 {
                match items.get(&real) {
                    Some(Item::Link(target)) if all || at + 1 < names.len() => real = target.clone(),
                    _ => break,
                }
            }
        }
        if real.is_empty() { "/".into() } else { real }
    }

    fn find(&self, path: &str) -> Option<Item> { self.item(&self.real(path, true)) }
    fn file(&self, path: &str) -> Option<(Arc<Vec<u8>>, i64)> {
        match self.find(path)? { Item::File { bytes, modified, .. } => Some((bytes, modified)), _ => None }
    }
    fn children(&self, folder: &str) -> Vec<(String, Item)> {
        let prefix = format!("{}/", folder.trim_end_matches('/'));
        let items = self.items.lock().expect("lock");
        items.iter().filter_map(|(path, item)| path.strip_prefix(&prefix).filter(|name| !name.is_empty() && !name.contains('/')).map(|name| (name.to_owned(), item.clone()))).collect()
    }
}

fn facts(item: &Item) -> String {
    match item {
        Item::File { bytes, modified, mode } => format!("type=file;size={};modify={};UNIX.mode={mode:04o};", bytes.len(), format_time(*modified).unwrap_or_default()),
        Item::Folder => "type=dir;modify=20261224153000;UNIX.mode=0755;".into(),
        Item::Link(target) => format!("type=OS.unix=slink:{target};"),
    }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// As `ls -l` shows a file that is older than half a year: with the day, but without the time.
fn table(name: &str, item: &Item) -> String {
    match item {
        Item::File { bytes, mode, modified } => {
            let mode: String = (0..9).map(|at| if mode >> (8 - at) & 1 == 1 { ['r', 'w', 'x'][at % 3] } else { '-' }).collect();
            let time = format_time(*modified).unwrap_or_else(|| "20261224153000".into());
            let month = time[4..6].parse().ok().and_then(|month: usize| MONTHS.get(month.checked_sub(1)?)).unwrap_or(&"Dec");
            format!("-{mode}   1 me       users {:>10} {month} {}  {} {name}", bytes.len(), &time[6..8], &time[..4])
        }
        Item::Folder => format!("drwxr-xr-x   2 me       users       4096 Dec 24  2026 {name}"),
        Item::Link(target) => format!("lrwxrwxrwx   1 me       users         11 Dec 24  2026 {name} -> {target}"),
    }
}

trait Both: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Both for T {}
type Pipe = Box<dyn Both>;

struct Session {
    shared: Arc<Shared>,
    number: usize,
    stream: Pipe,
    unread: Vec<u8>,
    tls: Option<ServerConfig>,
    protected: bool,
    /// The next data connection. It opens by itself, as in a real system.
    passive: Option<JoinHandle<Option<Pipe>>>,
    /// Where the next transfer begins.
    restart: u64,
    rename: Option<String>,
}

struct Present(Arc<Shared>);
impl Drop for Present { fn drop(&mut self) { self.0.logins.fetch_sub(1, SeqCst); } }

/// What the rule has to say about the data of this command.
#[derive(Clone, Copy, Default)]
struct Trouble { cut: Option<u64>, short: Option<u64>, stall: Option<u64>, slow: Option<u64>, full: Option<u64>, vanish: bool, lost: bool }

impl Session {
    async fn run(shared: Arc<Shared>, number: usize, tcp: TcpStream) -> Option<()> {
        let there = shared.logins.fetch_add(1, SeqCst) + 1;
        let _present = Present(shared.clone());
        let settings = shared.settings.clone();
        let full = there > shared.allowed.load(SeqCst);
        if let (true, Refusal::Reset) = (full, settings.refusal) {
            let _ = tcp.set_zero_linger();
            return None;
        }
        let stream = connected(&shared, tcp, Instant::now()).await;
        let mut me = Self { shared: shared.clone(), number, stream, unread: Vec::new(), tls: None, protected: false, passive: None, restart: 0, rename: None };
        if settings.security == Security::Implicit { me = me.secured().await?; }
        if let (true, Refusal::Greeting(text)) = (full, settings.refusal) {
            me.say(text).await?;
            return None;
        }
        me.say(settings.greeting).await?;
        let (mut inside, mut all) = (false, shared.all.subscribe());
        loop {
            let line = tokio::select! {
                line = me.line() => line?,
                _ = all.changed() => {
                    let text = all.borrow().clone()?;
                    me.say(&text).await?;
                    return None;
                }
            };
            let (name, argument) = line.split_once(' ').unwrap_or((&line, ""));
            let name = name.to_ascii_uppercase();
            shared.commands.lock().expect("lock").push((number, if name == "PASS" { name.clone() } else { line.clone() }));
            let mut trouble = Trouble::default();
            let rule = shared.rule.lock().expect("lock").clone();
            match rule.and_then(|rule| rule(number, &line)) {
                Some(Act::Say(text)) => { me.say(&text).await?; continue; }
                Some(Act::Ignore) => continue,
                Some(Act::HangUp) => return None,
                Some(Act::Wait(pause)) => sleep(pause).await,
                Some(Act::Cut(after)) => trouble.cut = Some(after),
                Some(Act::Short(after)) => trouble.short = Some(after),
                Some(Act::Stall(after)) => trouble.stall = Some(after),
                Some(Act::Slow(rate)) => trouble.slow = Some(rate),
                Some(Act::Full(after)) => trouble.full = Some(after),
                Some(Act::Vanish) => trouble.vanish = true,
                Some(Act::Break) => trouble.lost = true,
                None => {}
            }
            match name.as_str() {
                "AUTH" if settings.security == Security::Explicit => {
                    me.say("234 Go ahead").await?;
                    if trouble.vanish { return None; }
                    me = me.secured().await?;
                }
                "USER" if settings.security == Security::Explicit && me.tls.is_none() => me.say("530 Non-anonymous sessions must use encryption.").await?,
                "USER" => me.say("331 Password, please").await?,
                "PASS" if argument != PASSWORD => me.say("530 Login incorrect.").await?,
                "PASS" => {
                    if let (true, Refusal::Login(text)) = (full, settings.refusal) {
                        me.say(text).await?;
                        return None;
                    }
                    inside = true;
                    shared.most.fetch_max(there, SeqCst);
                    me.say("230-Welcome\r\n230 Have fun").await?;
                }
                "QUIT" => { me.say("221 Bye").await?; return Some(()); }
                _ if !inside => me.say("530 Please login with USER and PASS.").await?,
                _ => me.command(&name, argument, trouble).await?,
            }
        }
    }

    async fn secured(self) -> Option<Self> {
        let (login, data) = self.shared.settings.sessions;
        let mut config = self.shared.tls.clone();
        // Every login has its own keys, as with a server that starts a process for each.
        config.ticketer = aws_lc_rs::Ticketer::new().expect("random numbers");
        config.session_storage = ServerSessionMemoryCache::new(64);
        config.send_tls13_tickets = login;
        let stream = TlsAcceptor::from(Arc::new(config.clone())).accept(self.stream).await.ok()?;
        config.send_tls13_tickets = data;
        Some(Self { stream: Box::new(stream), tls: Some(config), ..self })
    }

    async fn say(&mut self, text: &str) -> Option<()> {
        let text = format!("{text}\r\n");
        if !self.shared.settings.pieces {
            self.stream.write_all(text.as_bytes()).await.ok()?;
            return self.stream.flush().await.ok();
        }
        for byte in text.as_bytes() {
            self.stream.write_all(&[*byte]).await.ok()?;
            self.stream.flush().await.ok()?;
            tokio::task::yield_now().await;
        }
        Some(())
    }

    async fn line(&mut self) -> Option<String> {
        loop {
            if let Some(end) = self.unread.iter().position(|byte| *byte == b'\n') {
                let line = String::from_utf8_lossy(&self.unread[..end]).trim_end_matches('\r').to_owned();
                self.unread.drain(..=end);
                if self.shared.settings.single { self.unread.clear(); }
                return Some(line);
            }
            if self.stream.read_buf(&mut self.unread).await.ok()? == 0 { return None; }
        }
    }

    fn offers(&self, name: &str) -> bool { self.shared.settings.features.iter().any(|feature| feature.split(' ').next() == Some(name)) }

    async fn command(&mut self, name: &str, argument: &str, trouble: Trouble) -> Option<()> {
        let shared = self.shared.clone();
        let missing = match name { "MLSD" | "MLST" => !self.offers("MLST"), "SIZE" | "MDTM" | "MFMT" | "REST" => !self.offers(name), "EPSV" => !shared.settings.epsv, _ => false };
        if missing { return self.say("500 What?").await; }
        let itself = matches!(name, "MLST" | "DELE" | "RMD" | "RNFR" | "RNTO");
        let (path, gone) = (shared.real(argument, !itself), shared.settings.gone);
        match name {
            "FEAT" => {
                let mut lines: Vec<String> = vec!["211-Features:".into()];
                lines.extend(shared.settings.features.iter().map(|feature| format!(" {feature}")));
                self.say(&format!("{}\r\n211 End", lines.join("\r\n"))).await
            }
            "TYPE" | "NOOP" | "OPTS" | "PBSZ" => self.say("200 Fine").await,
            "PROT" => { self.protected = argument == "P"; self.say("200 Fine").await }
            "PWD" => self.say("257 \"/\" is the current folder").await,
            "ABOR" => self.say("226 Nothing to break off").await,
            "REST" => { self.restart = argument.parse().ok()?; self.say(&format!("350 Going on at {argument}")).await }
            "EPSV" | "PASV" => {
                let listener = TcpListener::bind("127.0.0.1:0").await.ok()?;
                let port = listener.local_addr().ok()?.port();
                let line = shared.clone();
                self.passive = Some(tokio::spawn(async move {
                    let tcp = listener.accept().await.ok()?.0;
                    let _ = tcp.set_nodelay(true);
                    Some(connected(&line, tcp, Instant::now()).await)
                }));
                let [a, b, c, d] = shared.settings.pasv_address;
                if name == "EPSV" { self.say(&format!("229 Entering Extended Passive Mode (|||{port}|)")).await } else { self.say(&format!("227 Entering Passive Mode ({a},{b},{c},{d},{},{})", port >> 8, port & 255)).await }
            }
            "CWD" => match shared.find(&path) { Some(Item::Folder) => self.say("250 You are there").await, _ => self.say(gone).await },
            "SIZE" => match shared.file(&path) { Some((bytes, _)) => self.say(&format!("213 {}", bytes.len())).await, None => self.say(gone).await },
            "MDTM" => match shared.file(&path) { Some((_, modified)) => self.say(&format!("213 {}", format_time(modified)?)).await, None => self.say(gone).await },
            "MLST" => match shared.item(&path) { Some(item) => self.say(&format!("250-Listing\r\n {} {path}\r\n250 End", facts(&item))).await, None => self.say(gone).await },
            "MFMT" => {
                let (time, path) = argument.split_once(' ')?;
                let Some(Item::File { bytes, mode, .. }) = shared.find(path) else { return self.say(gone).await };
                shared.set(&shared.real(path, true), Item::File { bytes, modified: parse_time(time)?, mode });
                self.say(&format!("213 Modify={time}; {path}")).await
            }
            "SITE" => {
                let mut words = argument.splitn(3, ' ');
                let (Some("CHMOD"), Some(mode), Some(path)) = (words.next(), words.next(), words.next()) else { return self.say("500 What?").await };
                let Some(Item::File { bytes, modified, .. }) = shared.find(path) else { return self.say(gone).await };
                shared.set(&shared.real(path, true), Item::File { bytes, modified, mode: u32::from_str_radix(mode, 8).ok()? });
                self.say("200 Fine").await
            }
            "MKD" => {
                if shared.find(&path).is_some() { return self.say("550 It is there already").await; }
                shared.set(&path, Item::Folder);
                self.say(&format!("257 \"{path}\" created")).await
            }
            "DELE" | "RMD" => {
                let there = match shared.item(&path) { None => false, Some(Item::Folder) => name == "RMD", Some(_) => name == "DELE" };
                if !there { return self.say(gone).await; }
                if !shared.children(&path).is_empty() { return self.say("550 Directory not empty").await; }
                shared.items.lock().expect("lock").remove(&path);
                self.say("250 Gone").await
            }
            "RNFR" => {
                if shared.find(&path).is_none() { return self.say(gone).await; }
                self.rename = Some(path);
                self.say("350 To what?").await
            }
            "RNTO" => {
                let Some(from) = self.rename.take() else { return self.say("503 RNFR first").await };
                let item = shared.items.lock().expect("lock").remove(&from)?;
                shared.set(&path, item);
                self.say("250 Done").await
            }
            "LIST" | "MLSD" => {
                let folder = if name == "MLSD" { path } else { shared.real(&self.commands_folder(), true) };
                let Some(Item::Folder) = shared.find(&folder) else { return self.say("550 Not a folder").await };
                let mut lines: Vec<String> = shared.children(&folder).iter().map(|(name, item)| if argument.starts_with('/') { format!("{} {name}", facts(item)) } else { table(name, item) }).collect();
                if name == "MLSD" { lines.insert(0, format!("type=cdir;modify=20261224153000; {folder}")); }
                let mut text = lines.iter().map(|line| format!("{line}\r\n")).collect::<String>();
                if let Some(listing) = shared.settings.listing.as_ref().filter(|_| name == "LIST") { text = listing.clone(); }
                self.give(text.as_bytes(), trouble).await
            }
            "RETR" => {
                let Some((bytes, _)) = shared.file(&path) else { return self.say(gone).await };
                let from = usize::try_from(self.place()).ok()?.min(bytes.len());
                self.give(&bytes[from..], trouble).await
            }
            "STOR" | "APPE" if matches!(shared.find(&path), Some(Item::Folder)) => self.say("553 Could not create file.").await,
            "STOR" | "APPE" => {
                let old = shared.file(&path).map(|(bytes, _)| bytes.to_vec()).unwrap_or_default();
                let place = usize::try_from(self.place()).ok()?;
                let from = if name == "APPE" { old.len() } else { place };
                self.take(&path, old, from, trouble).await
            }
            _ => self.say("502 I do not know that").await,
        }
    }

    /// Where a copy begins now.
    fn place(&mut self) -> u64 { if self.shared.settings.place_for_one { std::mem::take(&mut self.restart) } else { self.restart } }

    fn went_well(&mut self) { if !self.shared.settings.place_for_one { self.restart = 0; } }

    /// Where the last CWD of this login has led to.
    fn commands_folder(&self) -> String {
        let commands = self.shared.commands.lock().expect("lock");
        commands.iter().rev().filter(|(number, _)| *number == self.number).find_map(|(_, line)| line.strip_prefix("CWD ")).unwrap_or("/").to_owned()
    }

    async fn data(&mut self) -> Result<Pipe, &'static str> {
        let Some(passive) = self.passive.take() else { return Err("425 Use EPSV or PASV first.") };
        let Ok(Ok(Some(stream))) = timeout(Duration::from_secs(5), passive).await else { return Err("425 Nobody came.") };
        let Some(config) = &self.tls else { return Ok(stream) };
        if !self.protected { return Err("521 PROT P first."); }
        let Ok(Ok(stream)) = timeout(Duration::from_secs(5), TlsAcceptor::from(Arc::new(config.clone())).accept(stream)).await else { return Err("522 SSL connection failed.") };
        let resumed = stream.get_ref().1.handshake_kind() == Some(HandshakeKind::Resumed);
        if self.shared.settings.same_session && !resumed { return Err("522 SSL connection failed; session reuse required"); }
        Ok(Box::new(stream))
    }

    async fn give(&mut self, bytes: &[u8], trouble: Trouble) -> Option<()> {
        self.say("150 Here it comes").await?;
        if trouble.lost { let _ = self.passive.take()?.await; return None; }
        let mut data = match self.data().await {
            Ok(data) => data,
            Err(text) => return self.say(text).await,
        };
        let end = [trouble.cut, trouble.short, trouble.stall].into_iter().flatten().min().map_or(bytes.len(), |end| bytes.len().min(end as usize));
        for piece in bytes[..end].chunks(if trouble.slow.is_some() { 8192 } else { 65_536 }) {
            if data.write_all(piece).await.is_err() { return self.say("426 Connection closed; transfer aborted.").await; }
            if let Some(rate) = trouble.slow { sleep(Duration::from_secs_f64(piece.len() as f64 / rate as f64)).await; }
        }
        if trouble.cut.is_some() {
            let _ = data.flush().await;
            drop(data);
            return self.say("426 Connection closed; transfer aborted.").await;
        }
        if trouble.stall.is_some() {
            let _ = data.flush().await;
            // Until the other side has had enough.
            let _ = data.read(&mut [0; 16]).await;
            return self.say("426 Connection closed; transfer aborted.").await;
        }
        if data.shutdown().await.is_err() { return self.say("426 Connection closed; transfer aborted.").await; }
        drop(data);
        self.went_well();
        if trouble.vanish { return None; }
        self.say("226 That was all").await
    }

    async fn take(&mut self, path: &str, mut file: Vec<u8>, from: usize, trouble: Trouble) -> Option<()> {
        self.say("150 I am listening").await?;
        if trouble.lost { let _ = self.passive.take()?.await; return None; }
        let mut data = match self.data().await {
            Ok(data) => data,
            Err(text) => return self.say(text).await,
        };
        if from == 0 { file.clear(); }
        file.resize(file.len().max(from), 0);
        let (mut at, mut piece, mut broken, mut full) = (from, vec![0; 65_536], false, false);
        loop {
            let received = (at - from) as u64;
            if trouble.cut.is_some_and(|after| received >= after) { broken = true; break; }
            if trouble.stall.is_some_and(|after| received >= after) { std::future::pending::<()>().await; }
            if trouble.full.is_some_and(|after| received >= after) { full = true; break; }
            match data.read(&mut piece).await {
                Ok(0) => break,
                Ok(count) => {
                    file.truncate(file.len().max(at + count));
                    if file.len() < at + count { file.resize(at + count, 0); }
                    file[at..at + count].copy_from_slice(&piece[..count]);
                    at += count;
                }
                Err(_) => { broken = true; break; }
            }
        }
        // New content does not change who may read a file.
        let mode = match self.shared.find(path) { Some(Item::File { mode, .. }) => mode, _ => 0o644 };
        self.shared.set(path, Item::File { bytes: Arc::new(file), modified: MODIFIED, mode });
        if broken { return self.say("426 Connection closed; transfer aborted.").await; }
        if full { return self.say("552 Requested file action aborted, storage allocation exceeded.").await; }
        self.went_well();
        let _ = data.shutdown().await;
        drop(data);
        if trouble.vanish { return None; }
        self.say("226 Got it").await
    }
}

/// The server end of a connection the client began at `came`. On a long line it
/// is open for the client after one round trip and for the server after one and
/// a half, and every byte needs its time.
async fn connected(shared: &Arc<Shared>, tcp: TcpStream, came: Instant) -> Pipe {
    let line = shared.settings.line;
    if line.round_trip.is_zero() && line.rate == 0 { return Box::new(tcp); }
    let (near, far) = tokio::io::duplex(256 * 1024);
    let (from_client, to_client) = tcp.into_split();
    let (from_server, to_server) = tokio::io::split(far);
    tokio::spawn(carry(shared.clone(), from_client, to_server, came + line.round_trip));
    tokio::spawn(carry(shared.clone(), from_server, to_client, came));
    sleep_until(came + line.round_trip * 3 / 2).await;
    Box::new(near)
}

/// One direction: like TCP it begins with a few packets and sends twice as much
/// with every round trip, up to the window.
async fn carry(shared: Arc<Shared>, mut from: impl AsyncRead + Unpin, mut to: impl AsyncWrite + Unpin, begin: Instant) {
    let line = shared.settings.line;
    let most = if line.window == 0 { usize::MAX } else { line.window };
    let (sender, mut receiver) = mpsc::channel::<(Instant, Vec<u8>)>(4096);
    let send = async move {
        let (mut window, mut flying, mut on_the_way) = (14_600.min(most), 0, VecDeque::<(Instant, usize)>::new());
        loop {
            while let Some((_, count)) = on_the_way.front().copied().filter(|(confirmed, _)| *confirmed <= Instant::now()) {
                on_the_way.pop_front();
                flying -= count;
                window = window.saturating_add(count).min(most);
            }
            if flying >= window {
                if let Some((confirmed, _)) = on_the_way.front() { sleep_until(*confirmed).await; }
                continue;
            }
            let mut bytes = vec![0; (window - flying).min(65_536)];
            let Ok(count @ 1..) = from.read(&mut bytes).await else { return };
            bytes.truncate(count);
            let mut sent = Instant::now().max(begin);
            if line.rate > 0 {
                let mut free = shared.free.lock().expect("lock");
                *free = (*free).max(sent) + Duration::from_secs_f64(count as f64 / line.rate as f64);
                sent = *free;
            }
            flying += count;
            on_the_way.push_back((sent + line.round_trip, count));
            if sender.send((sent + line.round_trip / 2, bytes)).await.is_err() { return; }
        }
    };
    let deliver = async move {
        while let Some((arrival, bytes)) = receiver.recv().await {
            sleep_until(arrival).await;
            if to.write_all(&bytes).await.is_err() { return; }
        }
        let _ = to.shutdown().await;
    };
    tokio::join!(send, deliver);
}

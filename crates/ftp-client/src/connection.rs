//! One login: its control connection, and one data connection at a time.
//!
//! Every method may be dropped at any point. What is still open is written down
//! in the connection itself, commands that are not sent completely as well as
//! answers the server still owes, so that it can be brought back to rest
//! afterwards or is closed. It is never used again in an unknown state.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use bytes::BufMut;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::task::unconstrained;
use tokio::time::{sleep, sleep_until, timeout, timeout_at, Instant};
use tokio_rustls::rustls::ClientConfig;
use zeroize::Zeroize;

use crate::error::{FtpError, Result};
use crate::reply::{extended_port, passive_port, quoted_path, Features, Replies, Reply, LONGEST};
use crate::server::{Found, Limits, Security, Server};
use crate::stream::{self, Stream, UNSENT};

const CONTROL_BUFFER: usize = 8 * 1024;
const DATA_BUFFER: usize = 256 * 1024;
/// A port that was asked for ahead is used within this time. Some servers close it soon after.
const FRESH: Duration = Duration::from_secs(5);
/// How long the server may take to announce a transfer before it begins anyway.
const ANNOUNCED: Duration = Duration::from_secs(1);
/// For the first try to reach a data port: behind some routers it never works with EPSV.
const FIRST_PORT: Duration = Duration::from_secs(8);
/// So much of an upload may still be on this computer when everything was handed over ...
const BUFFERED: u64 = 4 * 1024 * 1024;
/// ... and a line is taken for dead when it is slower than so many bytes a second.
const SLOWEST: u64 = 16 * 1024;
/// More than this is no listing.
const LONGEST_LISTING: usize = 256 * 1024 * 1024;

/// Where the server waits for the next data connection.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Port {
    None,
    /// The question is on its way, its answer is the last one to come.
    Asked(Instant),
    Known(u16, Instant),
}

pub(crate) struct Connection {
    server: Arc<Server>,
    stream: Stream,
    peer: SocketAddr,
    /// Keeps the TLS session that the data connections take up.
    tls: Option<Arc<ClientConfig>>,
    replies: Replies,
    /// Commands on their way, and how much of them is sent.
    out: Vec<u8>,
    sent: usize,
    /// How many answers are still to come, and how many of them, the first ones, nobody needs.
    owed: usize,
    unwanted: usize,
    broken: bool,
    port: Port,
    /// The place in a file where the server would begin the next transfer.
    /// Some keep it when a transfer was broken off.
    restart: u64,
    /// When somebody had a use for it, and when the server was last heard.
    pub used: Instant,
    pub heard: Instant,
}

/// The data connection of a transfer, and what the server has already said about it.
pub(crate) struct Data {
    /// `None`: the server had nothing to send and did without a connection.
    stream: Option<Stream>,
    /// It has announced the transfer, as it should before it sends anything.
    announced: bool,
    /// And how it has ended.
    last: Option<Result<Reply>>,
    /// The TLS session of the control connection was taken up.
    resumed: bool,
    /// Something has arrived.
    moved: bool,
    /// The connection may end in peace.
    done: bool,
}

impl Data {
    /// The server has begun with the transfer.
    pub fn is_announced(&self) -> bool { self.announced }

    /// How long there may be no data after what the server has said.
    fn patience(&self, usual: Duration, limits: &Limits) -> Duration {
        match &self.last {
            Some(Ok(reply)) if reply.code >= 400 => if self.moved { limits.settle } else { Duration::ZERO },
            // Nothing was announced and nothing came: there is nothing, and nobody takes the connection.
            Some(Ok(_)) if !self.announced && !self.moved => ANNOUNCED.min(usual),
            None if !self.announced => usual.min(limits.reply),
            _ => usual,
        }
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.as_ref().filter(|_| !self.done) { stream.reset(); }
    }
}

impl Connection {
    /// Connects and logs in. `alone`: no other connection to this server works,
    /// so its address may have changed.
    pub async fn open(server: &Arc<Server>, alone: bool) -> Result<Self> {
        timeout(server.limits.login, Self::log_in(server, alone)).await.unwrap_or(Err(FtpError::Timeout("connecting and logging in")))
    }

    async fn log_in(server: &Arc<Server>, alone: bool) -> Result<Self> {
        let options = &server.options;
        let known = match server.found() {
            // An address that nobody has any more is silent for longer than a login may take.
            Some(found) => match timeout(server.limits.login / 3, stream::connect(found.address)).await.unwrap_or(Err(FtpError::Timeout("connecting"))) {
                Err(_) if alone => None,
                other => Some(other?),
            },
            None => None,
        };
        let tcp = match known {
            Some(tcp) => tcp,
            None => stream::connect_host(&options.host, options.port).await?,
        };
        let peer = tcp.peer_addr().map_err(|error| FtpError::lost(&error))?;
        let now = Instant::now();
        let mut me = Self {
            server: server.clone(), stream: Stream::Plain(tcp), peer, tls: None, replies: Replies::new(), out: Vec::new(), sent: 0,
            owed: 1, unwanted: 0, broken: false, port: Port::None, restart: 0, used: now, heard: now,
        };
        if options.security == Security::Implicit { me = me.secured().await?; }
        let greeting = me.login_answer().await?;
        if !greeting.is_done() { return Err(FtpError::Server { code: greeting.code, text: greeting.text() }); }
        me.replies.strict = false;
        if options.security == Security::Explicit {
            let reply = me.login_ask("AUTH TLS").await?;
            if !matches!(reply.code, 234 | 334) { return Err(FtpError::Tls(format!("the server does not offer it ({reply})"))); }
            // Somebody in between could put answers here that would be believed later.
            if !me.replies.is_empty() { return Err(FtpError::Protocol("something came before the connection was secure".into())); }
            me = me.secured().await?;
        }
        let (user, password) = if options.username.is_empty() { ("anonymous", "anonymous@") } else { (options.username.as_str(), options.password.as_str()) };
        let mut reply = me.login_ask(&format!("USER {user}")).await?;
        if reply.code == 331 { reply = me.login_ask(&zeroize::Zeroizing::new(format!("PASS {password}"))).await?; }
        if reply.wants_more() { return Err(FtpError::LoginRefused(format!("it wants more than a name and a password ({reply})"))); }
        if !reply.is_done() { return Err(FtpError::login_refused(&reply)); }
        me.prepare(&greeting).await?;
        Ok(me)
    }

    /// The same connection, from now on through TLS.
    async fn secured(self) -> Result<Self> {
        let server = self.server.clone();
        let (Some(tls), Stream::Plain(tcp)) = (&server.tls, self.stream) else { return Err(FtpError::Tls("it was not asked for".into())) };
        let old = server.learned().old_tls;
        let config = tls.for_login(old);
        let stream = stream::secure(config.clone(), tls.name.clone(), tcp, CONTROL_BUFFER).await.inspect_err(|error| {
            // Then the server wants the new version, whatever that means for its data connections.
            if old && matches!(error, FtpError::Tls(_) | FtpError::ConnectionLost(_)) { server.learn(|learned| learned.old_tls = false); }
        })?;
        Ok(Self { stream, tls: Some(config), ..self })
    }

    async fn login_answer(&mut self) -> Result<Reply> {
        loop {
            let reply = self.reply().await?;
            if !reply.is_preliminary() { return Ok(reply); }
        }
    }

    /// Like `ask`, but a server that is full is not a lost connection yet.
    async fn login_ask(&mut self, line: &str) -> Result<Reply> {
        self.put(line)?;
        let reply = self.login_answer().await?;
        if reply.code == 421 { return Err(FtpError::login_refused(&reply)); }
        Ok(reply)
    }

    /// Settings every login needs. The first one also finds out what the server can do.
    async fn prepare(&mut self, greeting: &Reply) -> Result<()> {
        let server = self.server.clone();
        if server.found().is_none() {
            let features = Features::parse(&self.ask("FEAT").await?);
            let home = quoted_path(&self.ask("PWD").await?).unwrap_or_else(|| "/".into());
            // These lose commands that arrive together with others.
            let greeting = greeting.lines.join(" ").to_lowercase();
            let single = ["microsoft ftp service", "mikrotik"].iter().any(|name| greeting.contains(name));
            let takes_several = features.is_modern() && !single;
            server.set_found(Found { features, home, address: self.peer, takes_several });
        }
        let features = server.features();
        let mut lines = vec!["TYPE I"];
        if features.utf8 { lines.push("OPTS UTF8 ON"); }
        lines.extend(features.facts.as_deref());
        if self.tls.is_some() { lines.extend(["PBSZ 0", "PROT P"]); }
        let together = server.takes_several();
        let Ok(replies) = timeout(server.limits.login / 4, self.ask_all(&lines)).await else {
            // Nothing here takes long, so it was probably too much at once.
            if together { server.learn(|learned| learned.single = true); }
            return Err(FtpError::Timeout("logging in"));
        };
        for (line, reply) in lines.iter().zip(&replies?).filter(|(_, reply)| !reply.is_done()) {
            // With implicit TLS everything is protected, and servers may refuse to talk about it.
            let told = server.options.security == Security::Implicit && (reply.is_unknown() || reply.code == 503);
            match *line {
                "TYPE I" => return Err(FtpError::Protocol(format!("files cannot be copied unchanged ({reply})"))),
                "PROT P" if !told => return Err(FtpError::Tls(format!("the server does not protect the contents of files ({reply})"))),
                _ => {}
            }
        }
        Ok(())
    }

    /// Nothing is on its way that somebody has to look after.
    pub fn is_quiet(&self) -> bool {
        !self.broken && self.sent == self.out.len() && self.owed == self.unwanted + usize::from(matches!(self.port, Port::Asked(_)))
    }
    pub fn is_broken(&self) -> bool { self.broken }
    pub fn is_tls13(&self) -> bool { self.stream.is_tls13() }

    /// Looks, without waiting, whether an idle connection was closed.
    pub fn is_alive(&mut self) -> bool {
        let mut context = Context::from_waker(Waker::noop());
        while !self.broken {
            self.replies.buffer().reserve(1024);
            let read = pin!(unconstrained(self.stream.read_buf(self.replies.buffer()))).poll(&mut context);
            match read {
                // Only answers that are still to come may arrive here, and no farewell.
                Poll::Pending => return self.replies.is_empty() || (self.owed > 0 && !self.replies.buffer().starts_with(b"421")),
                Poll::Ready(Ok(count)) if count > 0 && self.replies.buffer().len() <= LONGEST => {}
                Poll::Ready(_) => self.broken = true,
            }
        }
        false
    }

    fn put(&mut self, line: &str) -> Result<()> {
        check(line)?;
        // The server may begin there from now on, whether or not anybody still hears its answer.
        if let Some(place) = place_in(line) { self.restart = self.restart.max(place); }
        self.out.extend_from_slice(line.as_bytes());
        self.out.extend_from_slice(b"\r\n");
        self.owed += 1;
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        if self.out.is_empty() { return Ok(()); }
        while self.sent < self.out.len() {
            match self.stream.write(&self.out[self.sent..]).await {
                Ok(count) if count > 0 => self.sent += count,
                Ok(_) => return Err(FtpError::ConnectionLost("the server takes no commands any more".into())),
                Err(error) => return Err(FtpError::lost(&error)),
            }
        }
        self.stream.flush().await.map_err(|error| FtpError::lost(&error))?;
        // The password is among the commands.
        self.out.zeroize();
        self.sent = 0;
        Ok(())
    }

    /// The next answer, however long it takes, or `limit` without a byte. When
    /// this is dropped, nothing of the answer is lost.
    async fn receive(&mut self, limit: Option<Duration>) -> Result<Reply> {
        let result = async {
            let slow = |_| FtpError::Timeout("waiting for an answer of the server");
            match limit {
                Some(limit) => timeout(limit, self.flush()).await.map_err(slow)??,
                None => self.flush().await?,
            }
            loop {
                if let Some(reply) = self.replies.next()? { return Ok(reply); }
                self.replies.buffer().reserve(1024);
                let read = self.stream.read_buf(self.replies.buffer());
                let count = match limit {
                    Some(limit) => timeout(limit, read).await.map_err(slow)?,
                    None => read.await,
                };
                if count.map_err(|error| FtpError::lost(&error))? == 0 { return Err(FtpError::ConnectionLost("the server closed it".into())); }
                self.heard = Instant::now();
            }
        }.await;
        match &result {
            Ok(reply) if !reply.is_preliminary() => (self.owed, self.unwanted) = (self.owed.saturating_sub(1), self.unwanted.saturating_sub(1)),
            Ok(_) => {}
            Err(error) => {
                self.broken = true;
                // Perhaps the server has lost one of several commands.
                if matches!(error, FtpError::Timeout(_)) && self.owed > 1 { self.server.learn(|learned| learned.single = true); }
            }
        }
        result
    }

    async fn reply(&mut self) -> Result<Reply> { self.receive(Some(self.server.limits.reply)).await }

    /// The answer that ends a command.
    async fn answer(&mut self) -> Result<Reply> {
        loop {
            let reply = self.reply().await?;
            if reply.code == 421 {
                self.broken = true;
                return Err(FtpError::refused(&reply));
            }
            if !reply.is_preliminary() { return Ok(reply); }
        }
    }

    /// Takes the answers that are still to come, so that the next one belongs
    /// to the next command. The last one may tell the port that was asked for ahead.
    async fn ready(&mut self) -> Result<()> {
        // The question about the port may not even be sent yet: that is no answer more to wait for.
        while self.owed > usize::from(matches!(self.port, Port::Asked(_))) { self.answer().await?; }
        if let Port::Asked(since) = self.port {
            let reply = self.answer().await?;
            self.port = read_port(&reply).map_or(Port::None, |port| Port::Known(port, since));
        }
        Ok(())
    }

    pub async fn ask(&mut self, line: &str) -> Result<Reply> {
        self.ready().await?;
        self.put(line)?;
        let begun = Instant::now();
        let reply = self.answer().await?;
        let took = begun.elapsed();
        self.server.learn(|learned| learned.round_trip = Some(learned.round_trip.map_or(took, |least| least.min(took))));
        Ok(reply)
    }

    /// Sends the commands together if the server can cope with it, which saves
    /// a round trip for each.
    pub async fn ask_all<L: AsRef<str>>(&mut self, lines: &[L]) -> Result<Vec<Reply>> {
        for line in lines { check(line.as_ref())?; }
        self.ready().await?;
        let together = self.server.takes_several();
        if together { for line in lines { self.put(line.as_ref())?; } }
        let mut replies = Vec::with_capacity(lines.len());
        for line in lines { replies.push(if together { self.answer().await? } else { self.ask(line.as_ref()).await? }); }
        Ok(replies)
    }

    /// Asks for the port of the next data connection while nobody waits for it.
    /// This may also be done while the last words about a transfer are still to come.
    pub fn ask_ahead(&mut self) {
        let possible = !self.broken && !matches!(self.port, Port::Asked(_)) && (self.is_quiet() || self.server.takes_several());
        let Some(extended) = self.server.learned().extended.filter(|_| possible) else { return };
        if self.put(port_command(extended)).is_err() { return; }
        self.port = Port::Asked(Instant::now());
        self.flush_soon();
    }

    /// So few bytes fit into the buffers of the system; if not, the next command takes them along.
    fn flush_soon(&mut self) { let _ = pin!(unconstrained(self.flush())).poll(&mut Context::from_waker(Waker::noop())); }

    /// Sends a command nobody waits for: its answer is passed over when the next one is needed.
    /// `false`: this server wants to be asked one thing after another.
    pub fn tell(&mut self, line: &str) -> bool {
        if self.broken || self.owed > 0 || !self.server.takes_several() || self.put(line).is_err() { return false; }
        self.unwanted += 1;
        self.flush_soon();
        true
    }

    /// What the server needs to hear before a transfer that begins at `from`.
    pub fn place(&self, from: u64) -> Vec<String> {
        if from > 0 || self.restart > 0 { vec![format!("REST {from}")] } else { Vec::new() }
    }

    /// Checks the answer to one of the commands in front of a transfer.
    fn accepted(&mut self, line: &str, reply: &Reply) -> Result<()> {
        if line == port_command(true) || line == port_command(false) {
            if !reply.is_done() {
                self.server.learn(|learned| learned.extended = None);
                return Err(FtpError::refused(reply));
            }
            self.port = Port::Known(read_port(reply)?, Instant::now());
            return Ok(());
        }
        if let Some((_, path)) = line.split_once(' ').filter(|(name, _)| matches!(*name, "MLST" | "SIZE")) {
            // Somebody wants to know whether a name is free.
            if reply.is_done() { return Err(FtpError::Exists(path.into())); }
            let error = FtpError::refused(reply);
            return if error.is_missing() { Ok(()) } else { Err(FtpError::Unsupported(error.to_string())) };
        }
        let Some(place) = place_in(line) else {
            return if reply.is_done() { Ok(()) } else { Err(FtpError::refused(reply)) };
        };
        if reply.wants_more() || reply.is_done() {
            self.restart = place;
            if place > 0 { self.server.learn(|learned| { learned.rest.get_or_insert(true); }); }
        } else {
            self.restart = 0;
            if place > 0 { return Err(FtpError::Unsupported(format!("going on in the middle of a file ({reply})"))); }
        }
        Ok(())
    }

    /// Finds out how data connections work here, before the server is told to do
    /// anything with a file. EPSV only names a port and cannot be misunderstood
    /// by routers, but some servers and firewalls know nothing but PASV.
    async fn first_data(&mut self) -> Result<TcpStream> {
        let mut problem = None;
        for extended in [true, false] {
            if !extended && self.peer.is_ipv6() { break; }
            let reply = self.ask(port_command(extended)).await?;
            let port = if reply.is_done() { read_port(&reply) } else { Err(FtpError::refused(&reply)) };
            let opened = match port {
                Ok(port) => timeout(FIRST_PORT.min(self.server.limits.login), stream::connect(self.address(port))).await.unwrap_or(Err(FtpError::Timeout("opening a data connection"))),
                Err(error) => Err(error),
            };
            match opened {
                Ok(tcp) => {
                    self.server.learn(|learned| learned.extended = Some(extended));
                    return Ok(tcp);
                }
                Err(error) => problem = Some(error),
            }
        }
        Err(problem.unwrap_or(FtpError::Unsupported("passive data connections".into())))
    }

    /// Always the computer the control connection leads to.
    fn address(&self, port: u16) -> SocketAddr {
        let mut address = self.peer;
        address.set_port(port);
        address
    }

    /// Sends a command that moves data, after the ones in `before` were
    /// accepted, and opens the data connection for it at the same time.
    pub async fn begin(&mut self, mut before: Vec<String>, command: &str) -> Result<Data> {
        for line in before.iter().map(String::as_str).chain([command]) { check(line)?; }
        self.ready().await?;
        let server = self.server.clone();
        let (mut tcp, mut port) = (None, None);
        match (std::mem::replace(&mut self.port, Port::None), server.learned().extended) {
            (Port::Known(known, since), _) if since.elapsed() < FRESH => port = Some(known),
            (_, None) => tcp = Some(self.first_data().await?),
            (_, Some(extended)) => before.insert(0, port_command(extended).into()),
        }
        // An upload must not begin before its place in the file is settled, and a new file not
        // before its name is known to be free.
        let upload = ["STOR", "APPE"].iter().any(|name| command.starts_with(name));
        if upload || port.is_none() || !server.takes_several() {
            // Where the port is known already, the way for the data is opened meanwhile.
            let ahead = port.filter(|_| !before.is_empty()).map(|port| self.address(port));
            let open = async {
                let Some(address) = ahead else { return Ok(None) };
                timeout(server.limits.login, stream::connect(address)).await.unwrap_or(Err(FtpError::Timeout("opening a data connection"))).map(Some)
            };
            let (replies, opened) = tokio::try_join!(self.ask_all(&before), open)?;
            for (line, reply) in before.drain(..).zip(&replies) { self.accepted(&line, reply)?; }
            tcp = tcp.or(opened);
            if let Port::Known(known, _) = std::mem::replace(&mut self.port, Port::None) { port = Some(known); }
        }

        let (address, tls) = (self.address(port.unwrap_or_default()), self.tls.clone().zip(server.tls.as_ref()));
        // With TLS 1.3 a session is good for one time only. After a refusal none
        // is spent before the server has agreed to the transfer.
        let careful = server.learned().careful && tls.is_some() && self.stream.is_tls13();
        let agreed = Notify::new();
        let connect = async {
            let tcp = match tcp {
                Some(tcp) => tcp,
                None => stream::connect(address).await?,
            };
            let Some((config, tls)) = tls else { return Ok(Stream::Plain(tcp)) };
            if careful { let _ = timeout(ANNOUNCED, agreed.notified()).await; }
            stream::secure(config, tls.name.clone(), tcp, DATA_BUFFER).await
        };
        let mut connect = pin!(timeout(server.limits.login, connect));
        for line in &before { self.put(line)?; }
        self.put(command)?;

        let mut data = Data { stream: None, announced: false, last: None, resumed: true, moved: false, done: false };
        let mut before = before.into_iter();
        let mut patience = pin!(sleep(server.limits.login + server.limits.reply));
        // What the server says about the transfer itself may also come later.
        while data.stream.is_none() || before.len() > 0 {
            tokio::select! {
                biased;
                reply = self.reply(), if data.last.is_none() => {
                    let reply = reply?;
                    if let Some(line) = before.next() {
                        self.accepted(&line, &reply)?;
                        continue;
                    }
                    if reply.code >= 300 { return Err(self.refusal(&reply, &data)); }
                    data.announced = reply.is_preliminary();
                    agreed.notify_one();
                    if !data.announced {
                        // Already finished: there was nothing to send, and perhaps no connection is made for that.
                        data.last = Some(Ok(reply));
                        patience.as_mut().reset(Instant::now() + ANNOUNCED);
                    }
                }
                opened = &mut connect, if data.stream.is_none() => match opened.unwrap_or(Err(FtpError::Timeout("opening a data connection"))) {
                    Ok(stream) => {
                        data.resumed = stream.resumed();
                        data.stream = Some(stream);
                    }
                    Err(_) if data.last.is_some() => break,
                    Err(error) => {
                        data.resumed = !matches!(error, FtpError::Tls(_) | FtpError::ConnectionLost(_));
                        return Err(self.explain(error, &mut data).await);
                    }
                },
                () = &mut patience => break,
            }
        }
        Ok(data)
    }

    /// An error reply about a transfer.
    fn refusal(&mut self, reply: &Reply, data: &Data) -> FtpError {
        self.server.learn(|learned| learned.careful = true);
        if reply.code == 421 { self.broken = true; }
        self.without_session(FtpError::refused(reply), data, matches!(reply.code, 425 | 522 | 521 | 435 | 534 | 535))
    }

    /// Many servers insist on the TLS session of the control connection. With
    /// TLS 1.3 every session is good for one connection, and a server may give
    /// too few. TLS 1.2 knows no such limit, so a new login with it helps.
    fn without_session(&mut self, error: FtpError, data: &Data, because_of_tls: bool) -> FtpError {
        if !because_of_tls || data.resumed || !self.stream.is_tls13() || self.server.learned().old_tls { return error; }
        self.server.learn(|learned| learned.old_tls = true);
        self.broken = true;
        FtpError::Server { code: 425, text: format!("the server refused a data connection ({error})") }
    }

    /// The data connection broke. The server may say why.
    async fn explain(&mut self, error: FtpError, data: &mut Data) -> FtpError {
        let last = match data.last.take() {
            Some(last) => last,
            None => timeout(self.server.limits.settle, self.answer()).await.unwrap_or(Err(FtpError::Timeout("waiting for an answer of the server"))),
        };
        match last {
            Ok(reply) if reply.code >= 400 => self.refusal(&reply, data),
            // The whole line is gone, which has nothing to do with TLS sessions.
            Err(FtpError::ConnectionLost(_)) => error,
            _ => {
                let begun = data.stream.is_some();
                self.without_session(error, data, !begun)
            }
        }
    }

    /// Reads up to `most` bytes that have arrived; 0 is the end of the data.
    pub async fn read(&mut self, data: &mut Data, block: &mut Vec<u8>, most: usize, patience: Duration) -> Result<usize> {
        let begun = Instant::now();
        loop {
            let silence = sleep_until(begun + data.patience(patience, &self.server.limits));
            let Some(stream) = &mut data.stream else { return Ok(0) };
            let mut space = (&mut *block).limit(most);
            tokio::select! {
                biased;
                read = stream.read_buf(&mut space) => return match read {
                    Ok(count) => {
                        data.moved |= count > 0;
                        Ok(count)
                    }
                    // Many servers do without the farewell of TLS. Their last word on the control connection counts.
                    Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
                    Err(error) => Err(self.explain(FtpError::lost(&error), data).await),
                },
                // The last word may come before the last bytes, or the control connection breaks: neither ends the data.
                reply = self.receive(None), if data.last.is_none() => match reply {
                    Ok(reply) if reply.is_preliminary() => data.announced = true,
                    last => data.last = Some(last),
                },
                () = silence => return match data.last.take() {
                    Some(Ok(reply)) if reply.code >= 400 => Err(self.refusal(&reply, data)),
                    Some(Ok(reply)) if !data.announced && !data.moved => {
                        data.last = Some(Ok(reply));
                        Ok(0)
                    }
                    _ => Err(FtpError::Timeout("waiting for data")),
                },
            }
        }
    }

    /// The data has come to its end; now the server says whether that was all.
    pub async fn finish(&mut self, mut data: Data) -> Result<()> {
        data.done = true;
        // Some servers wait for the farewell of TLS before they go on.
        if let Some(stream) = data.stream.as_mut().filter(|stream| matches!(stream, Stream::Tls(_))) { let _ = timeout(self.server.limits.settle, stream.shutdown()).await; }
        data.stream = None;
        let reply = match data.last.take() {
            Some(last) => last?,
            None => self.answer().await?,
        };
        if !reply.is_done() { return Err(self.refusal(&reply, &data)); }
        self.went_well();
        Ok(())
    }

    fn went_well(&mut self) {
        self.restart = 0;
        if self.server.learned().careful { self.server.learn(|learned| learned.careful = false); }
    }

    /// Everything a command like MLSD has to say.
    pub async fn fetch(&mut self, before: Vec<String>, command: &str) -> Result<Vec<u8>> {
        let mut data = self.begin(before, command).await?;
        let mut all = Vec::new();
        while self.read(&mut data, &mut all, DATA_BUFFER, self.server.limits.data).await? > 0 {
            if all.len() > LONGEST_LISTING { return Err(FtpError::Protocol("an endless listing".into())); }
        }
        // A list does not use up the place in a file that somebody had asked for.
        let restart = self.restart;
        self.finish(data).await?;
        self.restart = restart;
        Ok(all)
    }

    /// `most` bytes of a file, or what there is of them, from the byte `from` on.
    pub async fn load(&mut self, path: &str, from: u64, most: usize) -> Result<Vec<u8>> {
        let mut data = self.begin(self.place(from), &format!("RETR {path}")).await?;
        let mut all = Vec::new();
        while all.len() < most {
            let next = (most - all.len()).min(DATA_BUFFER);
            if self.read(&mut data, &mut all, next, self.server.limits.data).await? > 0 { continue; }
            self.finish(data).await?;
            // Somebody may save this again, so nothing must be missing.
            if self.size(path).await?.is_some_and(|size| size > from + all.len() as u64) { return Err(FtpError::ConnectionLost("the file ended too early".into())); }
            break;
        }
        Ok(all)
    }

    /// Writes a whole file.
    pub async fn store(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        let mut data = self.begin(self.place(0), &format!("STOR {path}")).await?;
        self.send(&mut data, bytes, &mut |_| {}).await?;
        self.finish_upload(&mut data, bytes.len() as u64).await
    }

    /// Hands `block` to the network. `moved` hears about every piece that TCP has taken.
    pub async fn send(&mut self, data: &mut Data, block: &[u8], moved: &mut (dyn FnMut(usize) + Send)) -> Result<()> {
        let mut rest = block;
        while !rest.is_empty() {
            let Some(stream) = &mut data.stream else { return Err(FtpError::Protocol("the server wants no data".into())) };
            // TLS takes more than it passes on, so it gets as little as can be waited for on a slow line.
            let piece = if matches!(stream, Stream::Tls(_)) { &rest[..rest.len().min(UNSENT / 2)] } else { rest };
            let mut step = pin!(timeout(self.server.limits.data, async {
                let count = stream.write(piece).await?;
                stream.flush().await?;
                Ok(count)
            }));
            let result = loop {
                tokio::select! {
                    biased;
                    result = &mut step => break result,
                    // The disk may be full, or the control connection is gone: then nobody would confirm the file.
                    reply = self.receive(None) => match reply? {
                        reply if reply.is_preliminary() => data.announced = true,
                        reply if reply.code >= 400 => return Err(self.refusal(&reply, data)),
                        reply => return Err(FtpError::Protocol(format!("the server ended the transfer too early ({reply})"))),
                    }
                }
            };
            match result {
                Ok(Ok(count)) if count > 0 => {
                    rest = &rest[count..];
                    moved(count);
                }
                Ok(Ok(_)) => return Err(FtpError::ConnectionLost("the server takes no data any more".into())),
                Ok(Err(error)) => return Err(self.explain(FtpError::lost(&error), data).await),
                Err(_) => return Err(FtpError::Timeout("sending data")),
            }
        }
        Ok(())
    }

    /// Everything is handed over: waits until the server has it all and says so.
    pub async fn finish_upload(&mut self, data: &mut Data, sent: u64) -> Result<()> {
        let limits = self.server.limits;
        if let Some(last) = data.last.take() {
            let reply = last?;
            if sent > 0 || !reply.is_done() { return Err(FtpError::Protocol(format!("the server ended the transfer too early ({reply})"))); }
            data.done = true;
            self.went_well();
            return Ok(());
        }
        let Some(stream) = &mut data.stream else { return Err(FtpError::Protocol("the server wants no data".into())) };
        match timeout(limits.data, stream.shutdown()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(self.explain(FtpError::lost(&error), data).await),
            Err(_) => return Err(FtpError::Timeout("sending data")),
        }
        let mut patience = pin!(sleep(limits.data + Duration::from_secs(sent.min(BUFFERED) / SLOWEST)));
        let (mut closed, mut scrap) = (false, [0; 1024]);
        let reply = loop {
            tokio::select! {
                biased;
                // New TLS sessions come this way, and at last the sign that the server has read everything.
                read = stream.read(&mut scrap), if !closed => if !matches!(read, Ok(count) if count > 0) {
                    closed = true;
                    let end = patience.deadline().min(Instant::now() + limits.reply);
                    patience.as_mut().reset(end);
                },
                reply = self.receive(None) => {
                    let reply = reply?;
                    if !reply.is_preliminary() { break reply; }
                    data.announced = true;
                }
                () = &mut patience => {
                    self.broken = true;
                    return Err(FtpError::Timeout("waiting for the server to confirm the file"));
                }
            }
        };
        if !reply.is_done() { return Err(self.refusal(&reply, data)); }
        data.done = true;
        // A new TLS session for a later data connection may still be on its way.
        if let Some(mut stream) = data.stream.take().filter(|stream| !closed && stream.is_tls13()) {
            tokio::spawn(timeout(limits.settle, async move { while stream.read(&mut [0; 1024]).await.is_ok_and(|count| count > 0) {} }));
        }
        self.went_well();
        Ok(())
    }

    /// Brings the connection back to rest after something was broken off;
    /// `false`: it cannot be used any more. The server notices by itself when
    /// nobody reads its data, and one that does not is told so.
    pub async fn settle(&mut self) -> bool {
        let (limit, mut told) = (self.server.limits.settle, false);
        let end = Instant::now() + limit;
        while !self.broken {
            match timeout_at(if told { end } else { end - limit / 2 }, self.ready()).await {
                Ok(Ok(())) if !told => return true,
                // Servers differ in how many answers ABOR gets. One more question shows whether they fit.
                Ok(Ok(())) => {
                    let fits = matches!(timeout_at(end, self.ask("NOOP")).await, Ok(Ok(reply)) if reply.code == 200) && self.is_quiet();
                    self.broken |= !fits;
                    return fits;
                }
                Ok(Err(_)) => break,
                Err(_) if told || self.put("ABOR").is_err() => break,
                // Now the answer about a port is not the last one any more.
                Err(_) => (told, self.port) = (true, Port::None),
            }
        }
        self.broken = true;
        false
    }

    /// Whether the server still answers, at most `limit` later.
    pub async fn noop(&mut self, limit: Duration) -> bool {
        let answered = matches!(timeout(limit, self.ask("NOOP")).await, Ok(Ok(_)));
        if !answered { self.broken = true; }
        answered
    }

    /// Takes leave of the server, at most `limit` long.
    pub async fn close(mut self, limit: Duration) {
        let _ = timeout(limit, self.ask("QUIT")).await;
    }

    /// Takes leave without waiting for an answer.
    pub fn close_now(&mut self) {
        if !self.is_quiet() || self.put("QUIT").is_err() { return; }
        self.flush_soon();
    }

    pub fn server(&self) -> &Arc<Server> { &self.server }
}

/// Line breaks would end the command, and the rest of a name would be the next one.
pub(crate) fn check(line: &str) -> Result<()> {
    if line.contains(['\r', '\n', '\0']) { return Err(FtpError::Unsupported("names with a line break in them".into())); }
    Ok(())
}

fn port_command(extended: bool) -> &'static str { if extended { "EPSV" } else { "PASV" } }

fn place_in(line: &str) -> Option<u64> { line.strip_prefix("REST ").and_then(|place| place.parse().ok()) }

fn read_port(reply: &Reply) -> Result<u16> {
    match reply.code {
        229 => extended_port(reply),
        227 => passive_port(reply),
        _ => Err(FtpError::Protocol(format!("no port in {reply}"))),
    }
}

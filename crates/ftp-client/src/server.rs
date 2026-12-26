//! What all connections to one server share: how to get in, and what was found
//! out about it.

use std::fmt;
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use zeroize::Zeroizing;

use crate::error::Result;
use crate::reply::Features;
use crate::tls::Tls;

/// How the connection is protected. There is no way back to an unprotected
/// connection when a server cannot do what is wanted here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// The connection begins without TLS and switches to it before the login (port 21).
    Explicit,
    /// TLS from the first byte on (port 990).
    Implicit,
    /// Everything can be read on the way, the password too.
    None,
}

#[derive(Clone)]
pub struct FtpOptions {
    pub host: String,
    pub port: u16,
    /// Empty for an anonymous login.
    pub username: String,
    pub password: Zeroizing<String>,
    pub security: Security,
    /// SHA-256 of the one certificate that is accepted. Without it the
    /// certificate authorities of the system decide.
    pub pinned_sha256: Option<[u8; 32]>,
    /// So many logins are used at the same time at most; at least one.
    pub connections: usize,
}

impl FtpOptions {
    /// Eight connections, and the certificate has to be one the system trusts.
    pub fn new(host: impl Into<String>, port: u16, username: impl Into<String>, password: impl Into<String>, security: Security) -> Self {
        Self { host: host.into(), port, username: username.into(), password: Zeroizing::new(password.into()), security, pinned_sha256: None, connections: 8 }
    }
}

impl fmt::Debug for FtpOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FtpOptions").field("host", &self.host).field("port", &self.port).field("username", &self.username)
            .field("security", &self.security).field("pinned_sha256", &self.pinned_sha256).field("connections", &self.connections).finish_non_exhaustive()
    }
}

/// How long is waited for what. Only silence counts, never the whole duration
/// of a transfer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// To connect and to log in.
    pub login: Duration,
    pub reply: Duration,
    /// Without a single byte on a data connection.
    pub data: Duration,
    /// For the last words about a transfer that was broken off.
    pub settle: Duration,
    /// An idle connection says something after this time.
    pub keep_alive: Duration,
    /// Idle connections that are not needed are closed after this time.
    pub spare: Duration,
    /// After the server let nobody else in.
    pub crowded: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        let seconds = Duration::from_secs;
        Self { login: seconds(20), reply: seconds(30), data: seconds(60), settle: seconds(2), keep_alive: seconds(45), spare: seconds(60), crowded: seconds(60) }
    }
}

/// What the first login has found out.
#[derive(Debug)]
pub(crate) struct Found {
    pub features: Features,
    /// The folder the login begins in.
    pub home: String,
    /// Behind one name may be several computers; all connections go to the same one.
    pub address: SocketAddr,
    /// Several commands may be sent at once, as far as one can tell by its greeting.
    pub takes_several: bool,
}

/// What comes to light on the way.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Learned {
    /// EPSV leads to working data connections, or else PASV has to be used.
    pub extended: Option<bool>,
    /// Several commands at once were too much for the server.
    pub single: bool,
    /// REST works for downloads.
    pub rest: Option<bool>,
    /// The server refused REST for uploads.
    pub no_rest_for_uploads: bool,
    /// The server does not know MLSD although it says so.
    pub no_mlsd: bool,
    /// `LIST -a` shows hidden files, or else means a file with the name "-a".
    pub list_all: Option<bool>,
    /// The last transfer was refused, so the next one may be too.
    pub careful: bool,
    /// Sessions of TLS 1.3 run out with this server.
    pub old_tls: bool,
    /// MDTM with two arguments sets the time.
    pub mdtm_sets: Option<bool>,
    pub no_chmod: bool,
    /// Seconds the clock in listings is ahead of UTC.
    pub zone: Option<i64>,
    /// So many connections were the best for a large file.
    pub worth: Option<usize>,
    /// The shortest time a command took.
    pub round_trip: Option<Duration>,
}

pub(crate) struct Server {
    pub options: FtpOptions,
    pub limits: Limits,
    pub tls: Option<Tls>,
    found: OnceLock<Found>,
    learned: Mutex<Learned>,
}

impl Server {
    pub fn new(options: FtpOptions, limits: Limits) -> Result<Self> {
        let tls = if options.security == Security::None { None } else { Some(Tls::new(&options.host, options.pinned_sha256)?) };
        Ok(Self { options, limits, tls, found: OnceLock::new(), learned: Mutex::new(Learned::default()) })
    }

    pub fn found(&self) -> Option<&Found> { self.found.get() }
    pub fn set_found(&self, found: Found) { let _ = self.found.set(found); }
    pub fn features(&self) -> Features { self.found().map(|found| found.features.clone()).unwrap_or_default() }
    /// A transfer can probably go on in the middle of a file.
    pub fn restarts(&self) -> bool { self.learned().rest.unwrap_or_else(|| self.found().is_some_and(|found| found.features.rest)) }
    pub fn takes_several(&self) -> bool { self.found().is_some_and(|found| found.takes_several) && !self.learned().single }

    pub fn learned(&self) -> Learned { *self.learned.lock().unwrap_or_else(PoisonError::into_inner) }
    pub fn learn(&self, change: impl FnOnce(&mut Learned)) { change(&mut self.learned.lock().unwrap_or_else(PoisonError::into_inner)); }
}

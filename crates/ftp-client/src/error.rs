//! What can go wrong, in words a person understands. The app also decides by
//! these words whether it tries a transfer again: "connection lost" and "timed
//! out" may be over in a moment, "permission denied" will not.

use std::io;

use crate::reply::Reply;

pub type Result<T, E = FtpError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum FtpError {
    /// No connection came about.
    #[error("cannot connect: {0}")]
    Connect(String),
    #[error("no secure connection: {0}")]
    Tls(String),
    /// Whoever looks at the certificate and accepts it can put its fingerprint
    /// into [`FtpOptions::pinned_sha256`](crate::FtpOptions::pinned_sha256).
    #[error("the certificate of the server is not trusted, {reason} (SHA-256 {})", fingerprint(.sha256))]
    UntrustedCertificate { sha256: [u8; 32], reason: String },
    #[error("the server refused the login: {0}")]
    LoginRefused(String),
    #[error("no such file or folder ({0})")]
    NotFound(String),
    #[error("permission denied ({0})")]
    PermissionDenied(String),
    #[error("no space left on the server ({0})")]
    NoSpace(String),
    #[error("the server does not support this: {0}")]
    Unsupported(String),
    /// Nothing was sent, because the name of a new file is taken.
    #[error("something with this name exists on the server ({0})")]
    Exists(String),
    #[error("timed out while {0}")]
    Timeout(&'static str),
    #[error("connection lost: {0}")]
    ConnectionLost(String),
    #[error("unexpected answer of the server: {0}")]
    Protocol(String),
    /// Something about a file on this computer.
    #[error("{0}")]
    Local(#[from] io::Error),
    /// Any other refusal, in the words of the server.
    #[error("the server answered {code} {text}")]
    Server { code: u16, text: String },
}

/// The usual way to write a fingerprint, so that it can be compared.
fn fingerprint(sha256: &[u8; 32]) -> String {
    sha256.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(":")
}

// Servers use code 550 for nearly everything; the text tells more.
const MISSING: &[&str] = &["no such file", "no such dir", "not found", "cannot find", "can't find", "does not exist", "doesn't exist", "not exist", "не удается найти", "не удаётся найти", "нет такого файла"];
const DENIED: &[&str] = &["permission", "access denied", "access is denied", "not permitted", "not allowed", "forbidden", "privilege", "read-only", "отказано в доступе"];
const FULL: &[&str] = &["no space", "not enough space", "out of space", "disk full", "disk is full", "quota", "insufficient storage", "insufficient disk", "недостаточно места"];
/// Somebody has it open, perhaps only a login of our own that broke a moment ago.
const IN_USE: &[&str] = &["used by another process", "in use", "file is locked", "занят другим процессом"];
const CROWDED: &[&str] = &["too many", "maximum", "limit", "already logged in", "already connected", "try again", "busy", "connections"];

fn says(text: &str, words: &[&str]) -> bool {
    let text = text.to_lowercase();
    words.iter().any(|word| text.contains(word))
}

impl FtpError {
    /// Whether the same may work a little later.
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Connect(_) | Self::Timeout(_) | Self::ConnectionLost(_) => true,
            Self::Server { code, text } => code / 100 == 4 || (*code == 530 && says(text, CROWDED)) || self.is_in_use(),
            _ => false,
        }
    }

    /// Windows lets nobody change or replace a file that a program has open.
    pub fn is_in_use(&self) -> bool { matches!(self, Self::Server { code: 550, text } if says(text, IN_USE)) }

    /// It is about the connection and says nothing about the file.
    pub(crate) fn is_lost(&self) -> bool { matches!(self, Self::Connect(_) | Self::Timeout(_) | Self::ConnectionLost(_)) }

    /// The transfer did not even begin because no data connection came about.
    pub(crate) fn is_without_data(&self) -> bool { matches!(self, Self::Server { code: 425, .. }) }

    /// The server does not do what it was told, and will not do it a little later either.
    pub fn is_refusal(&self) -> bool {
        matches!(self, Self::Unsupported(_) | Self::PermissionDenied(_) | Self::Server { .. }) && !self.is_temporary()
    }

    /// This is what a server says about a name that is not there, whatever words it has for it.
    pub(crate) fn is_missing(&self) -> bool { matches!(self, Self::NotFound(_) | Self::Server { code: 550, .. }) && !self.is_temporary() }

    pub(crate) fn refused(reply: &Reply) -> Self {
        let (all, text) = (reply.lines.join(" "), reply.to_string());
        match reply.code {
            421 => Self::ConnectionLost(format!("the server closed it with {text}")),
            452 | 552 => Self::NoSpace(text),
            500 | 502 | 504 => Self::Unsupported(text),
            _ if says(&all, FULL) => Self::NoSpace(text),
            _ if says(&all, MISSING) => Self::NotFound(text),
            _ if says(&all, DENIED) => Self::PermissionDenied(text),
            code => Self::Server { code, text: reply.text() },
        }
    }

    /// What a refusal during the login means: a wrong password, or only too many logins.
    pub(crate) fn login_refused(reply: &Reply) -> Self {
        let all = reply.lines.join(" ");
        if reply.code / 100 == 4 || says(&all, CROWDED) { return Self::Server { code: reply.code, text: reply.text() }; }
        Self::LoginRefused(reply.to_string())
    }

    /// `io::Error` in words that are the same on every computer: the ones of
    /// Windows come in the language of the system.
    pub(crate) fn connect(error: &io::Error, what: &str) -> Self {
        use io::ErrorKind as Kind;
        Self::Connect(format!("{what}: {}", match error.kind() {
            Kind::ConnectionRefused => "connection refused".into(),
            Kind::TimedOut => "timed out".into(),
            Kind::ConnectionReset | Kind::ConnectionAborted => "the other side closed the connection".into(),
            Kind::HostUnreachable => "the host cannot be reached".into(),
            Kind::NetworkUnreachable | Kind::NetworkDown => "the network cannot be reached".into(),
            _ => error.to_string(),
        }))
    }

    pub(crate) fn lost(error: &io::Error) -> Self {
        use io::ErrorKind as Kind;
        Self::ConnectionLost(match error.kind() {
            Kind::ConnectionReset | Kind::ConnectionAborted | Kind::BrokenPipe | Kind::NotConnected | Kind::UnexpectedEof | Kind::WriteZero => "the other side closed it".into(),
            Kind::TimedOut => "nothing gets through any more".into(),
            _ => error.to_string(),
        })
    }

    /// The same error for another caller that waited for the same thing.
    pub(crate) fn again(&self) -> Self {
        match self {
            Self::Connect(t) => Self::Connect(t.clone()),
            Self::Tls(t) => Self::Tls(t.clone()),
            Self::UntrustedCertificate { sha256, reason } => Self::UntrustedCertificate { sha256: *sha256, reason: reason.clone() },
            Self::LoginRefused(t) => Self::LoginRefused(t.clone()),
            Self::NotFound(t) => Self::NotFound(t.clone()),
            Self::PermissionDenied(t) => Self::PermissionDenied(t.clone()),
            Self::NoSpace(t) => Self::NoSpace(t.clone()),
            Self::Unsupported(t) => Self::Unsupported(t.clone()),
            Self::Exists(t) => Self::Exists(t.clone()),
            Self::Timeout(t) => Self::Timeout(t),
            Self::ConnectionLost(t) => Self::ConnectionLost(t.clone()),
            Self::Protocol(t) => Self::Protocol(t.clone()),
            Self::Local(e) => Self::Local(io::Error::new(e.kind(), e.to_string())),
            Self::Server { code, text } => Self::Server { code: *code, text: text.clone() },
        }
    }
}

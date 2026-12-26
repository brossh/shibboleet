//! A PowerShell console on a Windows computer over WinRM.
//!
//! WinRM runs commands and returns what they write; it has no terminal. So the line is edited
//! here, PowerShell formats its output for the width of the window, and questions of a command
//! come back to the person.

mod console;
mod editor;
mod trust;

use std::sync::Arc;

use psrp_rs::{PsrpError, ReceiveLimits, RunspacePoolBuilder, WinrmClientBuilder, WinrmConfig, WinrmCredentials, WinrmError};
use tokio::sync::mpsc::UnboundedReceiver;
use zeroize::Zeroizing;

pub use console::run;
use console::Host;

pub struct Settings {
    pub host: String,
    pub port: u16,
    pub https: bool,
    /// The SHA-256 of a certificate the person accepted.
    pub certificate: Option<String>,
    /// `user` or `DOMAIN\user`.
    pub user: String,
    pub password: Zeroizing<String>,
}

pub enum Input { Keys(Vec<u8>), Resize(u16, u16), Close }

/// Where the output goes.
pub trait Output: Send + Sync {
    fn write(&self, text: &str);
    /// What a long command says about how far it is.
    fn progress(&self, text: Option<String>);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The person can accept this certificate.
    Certificate { sha256: String, reason: String },
    Login(String),
    Unreachable(String),
    Other(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Certificate { reason, .. } => write!(f, "The certificate of the server is not trusted: {reason}."),
            Self::Login(text) => write!(f, "The server refused the login: {text}"),
            Self::Unreachable(text) => write!(f, "The server does not answer: {text}"),
            Self::Other(text) => f.write_str(text),
        }
    }
}

impl From<PsrpError> for Problem {
    fn from(error: PsrpError) -> Self {
        match error {
            PsrpError::Winrm(WinrmError::AuthRejected(text)) => Self::Login(text),
            PsrpError::Winrm(error @ (WinrmError::Http(_) | WinrmError::Connection(_) | WinrmError::Timeout(_))) => Self::Unreachable(error.to_string()),
            error => Self::Other(error.to_string()),
        }
    }
}

/// The user as Windows wants it, with the domain apart.
fn account(user: &str) -> (&str, &str) {
    match user.trim().split_once('\\') { Some((".", user)) => ("", user), Some(parts) => parts, None => ("", user.trim()) }
}

/// The address as a URL has it.
fn address(host: &str) -> String {
    let bare = host.trim().trim_matches(['[', ']']);
    bare.parse::<std::net::Ipv6Addr>().map_or_else(|_| bare.to_owned(), |ip| format!("[{ip}]"))
}

/// Memory for the output of one command. What is shown is not kept here.
fn limits() -> ReceiveLimits { ReceiveLimits::default().with_max_pipeline_size(1 << 30) }

/// Log in to a server and stay there until the person leaves. `ready` is told of the login.
pub async fn session(settings: Settings, size: (u16, u16), output: Arc<dyn Output>, keyboard: &mut Keyboard, ready: impl FnOnce()) -> Result<(), Problem> {
    let host = address(&settings.host);
    let mut config = if settings.https { WinrmConfig::https() } else { WinrmConfig::http() };
    config.port = Some(settings.port);
    config.connect_timeout_secs = 15;
    let mut client = WinrmClientBuilder::new(config);
    if settings.https {
        let accepted = settings.certificate.as_deref().filter(|sha256| !sha256.is_empty());
        let checked = tokio::time::timeout(std::time::Duration::from_secs(20), trust::check(&host, settings.port, accepted)).await
            .map_err(|_| Problem::Unreachable("no answer in 20 seconds".into()))??;
        client = if checked { client.platform_roots(true) } else { client.pin_server_certificate_sha256(accepted.unwrap_or_default()) };
    }
    let (domain, user) = account(&settings.user);
    let client = client.credentials(WinrmCredentials::new(user, settings.password.as_str(), domain)).build().map_err(PsrpError::from)?;
    let (console, builder) = prepare(size, output);
    drop(settings);
    let pool = builder.open_winrm(&client, &host).await?;
    ready();
    run(pool, console, keyboard).await
}

/// The console and the builder of the session it belongs to.
pub fn prepare(size: (u16, u16), output: Arc<dyn Output>) -> (console::Console, RunspacePoolBuilder) {
    let (host, console) = Host::new(size, output);
    (console, RunspacePoolBuilder::new().host_arc(host).receive_limits(limits()))
}

/// What the keyboard and the window send.
pub type Keyboard = UnboundedReceiver<Input>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_and_addresses_are_written_as_windows_wants_them() {
        assert_eq!(account("anna"), ("", "anna"));
        assert_eq!(account(r"OFFICE\anna"), ("OFFICE", "anna"));
        assert_eq!(account(r".\anna"), ("", "anna"));
        assert_eq!(account("anna@office.example"), ("", "anna@office.example"));
        assert_eq!((address("win.home"), address("[fd00:0::7]"), address("fd00::7")), ("win.home".into(), "[fd00::7]".into(), "[fd00::7]".into()));
    }

    struct Silent;
    impl Output for Silent { fn write(&self, _: &str) {} fn progress(&self, _: Option<String>) {} }

    #[tokio::test]
    async fn a_closed_port_is_told_from_a_wrong_password() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        for https in [true, false] {
            let settings = Settings { host: "127.0.0.1".into(), port: free, https, certificate: None, user: "anna".into(), password: Zeroizing::new("word".into()) };
            let (_keys, mut keyboard) = tokio::sync::mpsc::unbounded_channel();
            let problem = session(settings, (80, 24), Arc::new(Silent), &mut keyboard, || panic!("nobody is there")).await.unwrap_err();
            assert!(matches!(problem, Problem::Unreachable(_)), "{https}: {problem:?}");
        }
    }

    /// Counts the bytes of a request, that is of a password, after the TLS handshake.
    async fn secret_door() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
        use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
        let certificate = CertificateDer::from_pem_slice(ftp_client::testing::CERTIFICATE.as_bytes()).unwrap();
        let key = PrivateKeyDer::from_pem_slice(ftp_client::testing::KEY.as_bytes()).unwrap();
        let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
        let config = tokio_rustls::rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap()
            .with_no_client_auth().with_single_cert(vec![certificate], key).unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (port, asked) = (listener.local_addr().unwrap().port(), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let count = asked.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let Ok(mut stream) = acceptor.accept(stream).await else { continue };
                let read = tokio::io::AsyncReadExt::read(&mut stream, &mut [0; 4096]).await.unwrap_or(0);
                count.fetch_add(read, std::sync::atomic::Ordering::SeqCst);
            }
        });
        (port, asked)
    }

    #[tokio::test]
    async fn nothing_is_asked_of_a_server_whose_certificate_is_not_trusted() {
        let (port, asked) = secret_door().await;
        let sha256: String = ftp_client::testing::certificate_sha256().iter().map(|byte| format!("{byte:02x}")).collect();
        let open = |certificate: Option<String>| async move {
            let settings = Settings { host: "127.0.0.1".into(), port, https: true, certificate, user: "anna".into(), password: Zeroizing::new("word".into()) };
            let (_keys, mut keyboard) = tokio::sync::mpsc::unbounded_channel();
            session(settings, (80, 24), Arc::new(Silent), &mut keyboard, || panic!("this is no WinRM")).await.unwrap_err()
        };
        for certificate in [None, Some(String::new()), Some("00".repeat(32))] {
            let problem = open(certificate).await;
            assert!(matches!(&problem, Problem::Certificate { sha256: shown, .. } if *shown == sha256), "{problem:?}");
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
        // The accepted one lets the login begin.
        let problem = open(Some(sha256)).await;
        assert!(!matches!(problem, Problem::Certificate { .. }), "{problem:?}");
        assert!(asked.load(std::sync::atomic::Ordering::SeqCst) > 0, "{problem:?}");
    }

    /// Asks the WinRM of this computer once, with a user that does not exist.
    #[tokio::test]
    #[ignore = "needs the WinRM of this computer"]
    async fn the_real_service_refuses_an_unknown_user() {
        let settings = Settings { host: "127.0.0.1".into(), port: 5985, https: false, certificate: None, user: "no-such-user".into(), password: Zeroizing::new("word".into()) };
        let (_keys, mut keyboard) = tokio::sync::mpsc::unbounded_channel();
        let problem = session(settings, (80, 24), Arc::new(Silent), &mut keyboard, || panic!("nobody has this name")).await.unwrap_err();
        assert!(matches!(problem, Problem::Login(_)), "{problem:?}");
    }
}

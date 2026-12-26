
use crate::server::BroSshMcp;
use axum::{
    extract::{
        connect_info::{ConnectInfo, Connected},
        Request, State,
    },
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
    serve::IncomingStream,
    Router,
};
use rand::{rngs::SysRng, TryCryptoRng};
use rmcp::{
    transport::{
        stdio,
        streamable_http_server::{
            session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
        },
    },
    ServiceExt,
};
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
};
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("file or listener operation failed")]
    Io(#[from] std::io::Error),
    #[error("token must contain exactly 64 hexadecimal characters")]
    InvalidToken,
    #[error("token file must be an owner-only regular file owned by this user")]
    InsecureToken,
    #[error("MCP service failed")]
    Service,
}

fn fill_random<R: TryCryptoRng>(rng: &mut R, bytes: &mut [u8]) -> Result<(), Error>
where
    R::Error: std::fmt::Display,
{
    rng.try_fill_bytes(bytes).map_err(|error| {
        Error::Io(std::io::Error::other(format!("OS random source failed: {error}")))
    })
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}
#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(path)?;
    platform::fs::restrict_dir(path)
}

/// Open the token without following a symbolic link.
fn open_token(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}

#[cfg(unix)]
fn token_is_private(_path: &Path, meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    platform::current_uid().is_ok_and(|uid| meta.uid() == uid)
        && meta.mode() & 0o077 == 0
        && meta.nlink() == 1
}
#[cfg(not(unix))]
fn token_is_private(path: &Path, _meta: &std::fs::Metadata) -> bool {
    platform::fs::is_private(path).unwrap_or(false)
}

#[derive(Clone)]
pub struct HttpToken(Zeroizing<String>);
impl std::fmt::Debug for HttpToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        audit::observe(
            f.write_str("HttpToken([REDACTED])"),
            "mcp",
            "fmt",
            file!(),
            line!(),
        )
    }
}
impl HttpToken {
    pub fn parse(token: String) -> Result<Self, Error> {
        let token = Zeroizing::new(token);
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return audit::observe(Err(Error::InvalidToken), "mcp", "parse", file!(), line!());
        }
        audit::observe(Ok(Self(token)), "mcp", "parse", file!(), line!())
    }
    
    pub fn load_or_create(path: &Path) -> Result<Self, Error> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            audit::observe(
                create_private_dir(parent),
                "mcp",
                "load_or_create",
                file!(),
                line!(),
            )?;
        }
        let load = || -> Result<Self, Error> {
            let file = audit::observe(
                open_token(path),
                "mcp",
                "load_or_create",
                file!(),
                line!(),
            )?;
            let meta = audit::observe(file.metadata(), "mcp", "load_or_create", file!(), line!())?;
            if !meta.is_file() || meta.len() > 128 || !token_is_private(path, &meta) {
                return audit::observe(
                    Err(Error::InsecureToken),
                    "mcp",
                    "load_or_create",
                    file!(),
                    line!(),
                );
            }
            let mut text = Zeroizing::new(String::new());
            audit::observe(
                file.take(129).read_to_string(&mut text),
                "mcp",
                "load_or_create",
                file!(),
                line!(),
            )?;
            Self::parse(text.trim_end_matches(['\r', '\n']).to_owned())
        };
        audit::observe(
            match audit::observe(load(), "mcp", "load_or_create", file!(), line!()) {
                Ok(token) => Ok(token),
                Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                    let mut bytes = Zeroizing::new([0u8; 32]);
                    fill_random(&mut SysRng, bytes.as_mut())?;
                    let mut text = Zeroizing::new(String::with_capacity(64));
                    use std::fmt::Write as _;
                    for byte in bytes.iter() {
                        audit::observe(
                            audit::observe(
                                write!(&mut *text, "{byte:02x}").map_err(|_| Error::InvalidToken),
                                "mcp",
                                "load_or_create",
                                file!(),
                                line!(),
                            ),
                            "mcp",
                            "load_or_create",
                            file!(),
                            line!(),
                        )?;
                    }
                    let parent = path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or(Path::new("."));
                    let mut file = audit::observe(
                        tempfile::NamedTempFile::new_in(parent),
                        "mcp",
                        "load_or_create",
                        file!(),
                        line!(),
                    )?;
                    platform::fs::restrict(file.path())?;
                    audit::observe(
                        file.write_all(text.as_bytes()),
                        "mcp",
                        "load_or_create",
                        file!(),
                        line!(),
                    )?;
                    audit::observe(
                        file.as_file().sync_all(),
                        "mcp",
                        "load_or_create",
                        file!(),
                        line!(),
                    )?;
                    match audit::observe(
                        file.persist_noclobber(path),
                        "mcp",
                        "load_or_create",
                        file!(),
                        line!(),
                    ) {
                        Ok(_) => {
                            audit::observe(
                                platform::fs::sync_dir(parent),
                                "mcp",
                                "load_or_create",
                                file!(),
                                line!(),
                            )?;
                            Ok(Self(text))
                        }
                        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                            load()
                        }
                        Err(error) => audit::observe(
                            Err(Error::Io(error.error)),
                            "mcp",
                            "load_or_create",
                            file!(),
                            line!(),
                        ),
                    }
                }
                Err(error) => audit::observe(Err(error), "mcp", "load_or_create", file!(), line!()),
            },
            "mcp",
            "load_or_create",
            file!(),
            line!(),
        )
    }

    
    pub fn secret(&self) -> &str {
        &self.0
    }

    
    
    pub fn regenerate(path: &Path) -> Result<Self, Error> {
        let _existing = audit::observe(
            Self::load_or_create(path),
            "mcp",
            "regenerate",
            file!(),
            line!(),
        )?;
        let mut bytes = Zeroizing::new([0u8; 32]);
        fill_random(&mut SysRng, bytes.as_mut())?;
        let mut text = Zeroizing::new(String::with_capacity(64));
        use std::fmt::Write as _;
        for byte in bytes.iter() {
            audit::observe(
                audit::observe(
                    write!(&mut *text, "{byte:02x}").map_err(|_| Error::InvalidToken),
                    "mcp",
                    "regenerate",
                    file!(),
                    line!(),
                ),
                "mcp",
                "regenerate",
                file!(),
                line!(),
            )?;
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = audit::observe(
            tempfile::NamedTempFile::new_in(parent),
            "mcp",
            "regenerate",
            file!(),
            line!(),
        )?;
        platform::fs::restrict(file.path())?;
        audit::observe(
            file.write_all(text.as_bytes()),
            "mcp",
            "regenerate",
            file!(),
            line!(),
        )?;
        audit::observe(
            file.as_file().sync_all(),
            "mcp",
            "regenerate",
            file!(),
            line!(),
        )?;
        audit::observe(
            audit::observe(
                file.persist(path).map_err(|e| Error::Io(e.error)),
                "mcp",
                "regenerate",
                file!(),
                line!(),
            ),
            "mcp",
            "regenerate",
            file!(),
            line!(),
        )?;
        audit::observe(
            platform::fs::sync_dir(parent),
            "mcp",
            "regenerate",
            file!(),
            line!(),
        )?;
        audit::observe(Ok(Self(text)), "mcp", "regenerate", file!(), line!())
    }

    pub fn matches(&self, value: &str) -> bool {
        bool::from(self.0.as_bytes().ct_eq(value.as_bytes()))
    }
}
#[derive(Debug, Clone)]
pub struct HttpConfig {
    pub address: SocketAddr,
}
impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8765),
        }
    }
}
/// The assistant a token belongs to; `None` for the common token.
#[derive(Debug, Clone)]
pub struct Holder(pub Option<String>);

/// Decides whose token this is. `None` refuses the request.
pub type CheckToken = Arc<dyn Fn(&str) -> Option<Holder> + Send + Sync>;

impl From<HttpToken> for CheckToken {
    fn from(token: HttpToken) -> Self {
        Arc::new(move |value| token.matches(value).then_some(Holder(None)))
    }
}

async fn authorize(
    State(check): State<CheckToken>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let provided = request
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "));
    let Some(holder) = provided.and_then(|value| check(value)) else {
        return audit::observe(
            Err(StatusCode::UNAUTHORIZED),
            "mcp",
            "authorize",
            file!(),
            line!(),
        );
    };
    request.extensions_mut().insert(holder);
    audit::observe(
        Ok(next.run(request).await),
        "mcp",
        "authorize",
        file!(),
        line!(),
    )
}
/// Both ends of a connection.
#[derive(Debug, Clone, Copy)]
struct Ends {
    peer: SocketAddr,
    /// The address of this computer that the client connected to.
    local: Option<IpAddr>,
}

impl Connected<IncomingStream<'_, tokio::net::TcpListener>> for Ends {
    fn connect_info(stream: IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Self { peer: *stream.remote_addr(), local: stream.io().local_addr().ok().map(|a| a.ip().to_canonical()) }
    }
}

/// A listener on every address (0.0.0.0) has no address of its own to expect in
/// `Host`. The address the client connected to is right; a name is not, because a
/// web page could make any name point here.
async fn own_host(request: Request, next: Next) -> Result<Response, StatusCode> {
    let local = request.extensions().get::<ConnectInfo<Ends>>().and_then(|ends| ends.0.local);
    let host = request.headers().get(axum::http::header::HOST).and_then(|h| h.to_str().ok()).or_else(|| request.uri().authority().map(|a| a.as_str()));
    let own = host.and_then(|h| h.parse::<axum::http::uri::Authority>().ok()).is_some_and(|authority| {
        let name = authority.host().trim_matches(['[', ']']);
        name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback() || Some(ip.to_canonical()) == local)
    });
    if own { Ok(next.run(request).await) } else { Err(StatusCode::FORBIDDEN) }
}

/// What passes through the HTTP server, for whoever writes it down.
pub enum Exchange<'a> {
    Request {
        number: u64, peer: String, method: &'a str, path: &'a str,
        /// What the program calls itself.
        agent: &'a str,
        holder: Option<&'a str>,
        /// Whether the token was accepted.
        known: bool,
        body: &'a [u8],
    },
    Answer { number: u64, status: u16, took: std::time::Duration, body: &'a [u8] },
}

/// The number that ties an answer and everything in between to its request.
#[derive(Debug, Clone, Copy)]
pub struct Numbered(pub u64);

/// Hears every request before it is carried out. An error refuses the request.
#[derive(Clone)]
pub struct Listener {
    pub on: Arc<dyn Fn() -> bool + Send + Sync>,
    #[allow(clippy::type_complexity)]
    pub hear: Arc<dyn Fn(&Exchange<'_>) -> Result<(), String> + Send + Sync>,
}

const BODY_LIMIT: usize = 16 * 1024 * 1024;

async fn listen(State((listener, check)): State<(Listener, CheckToken)>, request: Request, next: Next) -> Result<Response, StatusCode> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if !(listener.on)() { return Ok(next.run(request).await); }
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let started = std::time::Instant::now();
    let (mut parts, body) = request.into_parts();
    let too_large = StatusCode::PAYLOAD_TOO_LARGE;
    let body = axum::body::to_bytes(body, BODY_LIMIT).await;
    let header = |name: axum::http::HeaderName| parts.headers.get(name).and_then(|h| h.to_str().ok());
    let holder = header(axum::http::header::AUTHORIZATION).and_then(|h| h.strip_prefix("Bearer ")).and_then(|token| check(token));
    let peer = parts.extensions.get::<ConnectInfo<Ends>>().map(|p| p.0.peer.to_string()).unwrap_or_default();
    let heard = (listener.hear)(&Exchange::Request {
        number, peer, method: parts.method.as_str(), path: parts.uri.path(), agent: header(axum::http::header::USER_AGENT).unwrap_or_default(),
        holder: holder.as_ref().and_then(|h| h.0.as_deref()), known: holder.is_some(),
        body: body.as_deref().unwrap_or(b"(too large, refused)"),
    });
    if let Err(error) = heard {
        tracing::error!(%error, "an MCP request was refused because it could not be written down");
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let body = body.map_err(|_| too_large)?;
    parts.extensions.insert(Numbered(number));
    let response = next.run(Request::from_parts(parts, axum::body::Body::from(body))).await;
    let (parts, body) = response.into_parts();
    let answered = |body: &[u8]| { let _ = (listener.hear)(&Exchange::Answer { number, status: parts.status.as_u16(), took: started.elapsed(), body }); };
    // A stream of events has no end to wait for.
    let stream = parts.headers.get(axum::http::header::CONTENT_TYPE).and_then(|h| h.to_str().ok()).is_some_and(|kind| kind.starts_with("text/event-stream"));
    if stream { answered(b"(a stream of events)"); return Ok(Response::from_parts(parts, body)); }
    let body = axum::body::to_bytes(body, BODY_LIMIT * 4).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    answered(&body);
    Ok(Response::from_parts(parts, axum::body::Body::from(body)))
}

pub fn http_router(
    server: BroSshMcp,
    token: impl Into<CheckToken>,
    config: &HttpConfig,
    cancel: CancellationToken,
) -> Router {
    http_router_heard(server, token.into(), config, cancel, None)
}

fn http_router_heard(
    server: BroSshMcp,
    token: CheckToken,
    config: &HttpConfig,
    cancel: CancellationToken,
    listener: Option<Listener>,
) -> Router {
    let everywhere = config.address.ip().is_unspecified();
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .enforce_origin_validation()
        .with_allowed_origins([
            format!("http://localhost:{}", config.address.port()),
            format!("http://127.0.0.1:{}", config.address.port()),
            format!("http://[::1]:{}", config.address.port()),
            format!("http://{}", config.address),
        ])
        .with_allowed_hosts([
            "localhost".to_owned(),
            "127.0.0.1".to_owned(),
            "[::1]".to_owned(),
            config.address.ip().to_string(),
        ])
        .with_cancellation_token(cancel);
    let config = if everywhere { config.disable_allowed_hosts() } else { config };
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        LocalSessionManager::default().into(),
        config,
    );
    let router = Router::new().nest_service("/mcp", service);
    let router = if everywhere { router.layer(middleware::from_fn(own_host)) } else { router };
    let router = router.layer(middleware::from_fn_with_state(token.clone(), authorize));
    match listener {
        // The outermost layer: it also hears those who are turned away.
        Some(listener) => router.layer(middleware::from_fn_with_state((listener, token), listen)),
        None => router,
    }
}
pub async fn run_stdio(server: BroSshMcp) -> Result<(), Error> {
    let service = audit::observe(
        audit::observe(
            server.serve(stdio()).await.map_err(|_| Error::Service),
            "mcp",
            "run_stdio",
            file!(),
            line!(),
        ),
        "mcp",
        "run_stdio",
        file!(),
        line!(),
    )?;
    audit::observe(
        audit::observe(
            service.waiting().await.map_err(|_| Error::Service),
            "mcp",
            "run_stdio",
            file!(),
            line!(),
        ),
        "mcp",
        "run_stdio",
        file!(),
        line!(),
    )?;
    audit::observe(Ok(()), "mcp", "run_stdio", file!(), line!())
}
pub async fn run_http(server: BroSshMcp, addr: SocketAddr, token: HttpToken) -> Result<(), Error> {
    let cancel = CancellationToken::new();
    let listener = audit::observe(
        tokio::net::TcpListener::bind(addr).await,
        "mcp",
        "run_http",
        file!(),
        line!(),
    )?;
    let serving = serve_http(server, listener, token, cancel.clone());
    tokio::pin!(serving);
    tokio::select! {
        result = &mut serving => result,
        _ = tokio::signal::ctrl_c() => {
            cancel.cancel();
            serving.await
        }
    }
}


pub async fn serve_http(
    server: BroSshMcp,
    listener: tokio::net::TcpListener,
    token: impl Into<CheckToken>,
    cancel: CancellationToken,
) -> Result<(), Error> {
    serve_http_heard(server, listener, token, cancel, None).await
}

pub async fn serve_http_heard(
    server: BroSshMcp,
    listener: tokio::net::TcpListener,
    token: impl Into<CheckToken>,
    cancel: CancellationToken,
    ear: Option<Listener>,
) -> Result<(), Error> {
    let addr = audit::observe(listener.local_addr(), "mcp", "serve_http", file!(), line!())?;
    let config = HttpConfig { address: addr };
    if !addr.ip().is_loopback() {
        tracing::warn!(address=%addr,"MCP is explicitly exposed beyond loopback; bearer token required");
    }
    let shutdown = cancel.clone();
    audit::observe(
        axum::serve(listener, http_router_heard(server, token.into(), &config, cancel, ear).into_make_service_with_connect_info::<Ends>())
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await,
        "mcp",
        "serve_http",
        file!(),
        line!(),
    )?;
    audit::observe(Ok(()), "mcp", "serve_http", file!(), line!())
}

pub fn init_logging() {
    use tracing_subscriber::prelude::*;
    let mut filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| {
            std::env::var("BROSSH_LOG_LEVEL")
                .unwrap_or_else(|_| "info".into())
                .into()
        });
    if let Ok(directive) = "rmcp=warn".parse() {
        filter = filter.add_directive(directive);
    }
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(crate::audit_layer::AuditLayer)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(false),
        )
        .try_init();
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    struct Nothing;
    #[async_trait::async_trait]
    impl crate::backend::CoreBackend for Nothing {
        async fn call(&self, _: brossh_control::Command) -> Result<brossh_control::Reply, crate::backend::CoreError> {
            Err(crate::backend::CoreError::Unavailable)
        }
    }

    async fn status(listening: &str, host: &str, local: Option<&str>) -> StatusCode {
        let token = "a".repeat(64);
        let config = HttpConfig { address: listening.parse().unwrap() };
        let app = http_router(BroSshMcp::new(Arc::new(Nothing)), HttpToken::parse(token.clone()).unwrap(), &config, CancellationToken::new());
        let mut request = axum::http::Request::post("/mcp").header("host", host).header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json").header("accept", "application/json, text/event-stream").header("mcp-protocol-version", "2025-06-18")
            .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#)).unwrap();
        if let Some(local) = local {
            request.extensions_mut().insert(ConnectInfo(Ends { peer: "192.0.2.9:5000".parse().unwrap(), local: Some(local.parse().unwrap()) }));
        }
        app.oneshot(request).await.unwrap().status()
    }

    #[tokio::test]
    async fn a_listener_on_every_address_accepts_the_one_that_was_used() {
        for (listening, host, local) in [
            ("0.0.0.0:8765", "192.168.1.10:8765", Some("192.168.1.10")), ("0.0.0.0:8765", "127.0.0.1:8765", Some("127.0.0.1")), ("0.0.0.0:8765", "localhost:8765", None),
            ("[::]:8765", "[fd00::5]:8765", Some("fd00::5")), ("192.168.1.10:8765", "192.168.1.10:8765", None),
        ] {
            assert_eq!(status(listening, host, local).await, StatusCode::OK, "{listening} {host}");
        }
        for (listening, host, local) in [
            ("0.0.0.0:8765", "evil.example:8765", Some("192.168.1.10")), ("0.0.0.0:8765", "192.168.1.11:8765", Some("192.168.1.10")), ("0.0.0.0:8765", "192.168.1.10:8765", None),
            ("127.0.0.1:8765", "192.168.1.10:8765", Some("192.168.1.10")),
        ] {
            assert_eq!(status(listening, host, local).await, StatusCode::FORBIDDEN, "{listening} {host}");
        }
    }

    #[tokio::test]
    async fn the_server_knows_both_ends_of_a_connection() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().route("/", axum::routing::get(|ConnectInfo(ends): ConnectInfo<Ends>| async move { format!("{} {:?}", ends.peer, ends.local) }));
        let server = tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<Ends>()).await });
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let peer = stream.local_addr().unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(answer.ends_with(&format!("{peer} Some(127.0.0.1)")), "{answer}");
        server.abort();
    }
}

#[cfg(test)]
mod random_tests {
    use super::*;

    #[test]
    fn os_random_failure_is_returned() {
        struct FailingRng;
        impl rand::TryRng for FailingRng {
            type Error = std::io::Error;
            fn try_next_u32(&mut self) -> std::result::Result<u32, Self::Error> {
                Err(std::io::Error::other("unavailable"))
            }
            fn try_next_u64(&mut self) -> std::result::Result<u64, Self::Error> {
                Err(std::io::Error::other("unavailable"))
            }
            fn try_fill_bytes(&mut self, _: &mut [u8]) -> std::result::Result<(), Self::Error> {
                Err(std::io::Error::other("unavailable"))
            }
        }
        impl rand::TryCryptoRng for FailingRng {}
        let error = fill_random(&mut FailingRng, &mut [0; 32]).unwrap_err();
        let Error::Io(error) = error else {
            panic!("expected IO error")
        };
        assert!(error.to_string().contains("unavailable"));
    }
}

//! The HTTP side: who may ask, and what is refused before the protocol code sees it.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dav_server::body::Body;
use dav_server::fakels::FakeLs;
use dav_server::fs::FsError;
use dav_server::{DavConfig, DavHandler, DavMethodSet};
use http::header::{HeaderValue, CONTENT_LENGTH, CONTENT_RANGE, HOST};
use http_body_util::BodyExt;
use http::{HeaderMap, Request, Response, StatusCode, Uri};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use subtle::ConstantTimeEq;
use tokio::sync::oneshot;
use tokio::task::JoinSet;

use crate::fs::{mark_protected, SftpFs, CHUNK};
use crate::{lock, names};

/// More connections than Windows opens; a limit for programs that only knock.
const CONNECTIONS: usize = 128;

pub struct Gate {
    /// The only accepted Host header, `127.0.0.1:port`.
    host: String,
    secret: String,
    read_only: bool,
    fs: SftpFs,
    handler: DavHandler,
    /// Files whose last upload failed.
    unsaved: Mutex<BTreeSet<String>>,
    /// Requests with the secret taken out, for looking at what Windows asks.
    #[cfg(test)]
    pub seen: Mutex<Vec<String>>,
}

/// Accept connections until `stop` fires or its sender is gone.
pub async fn run(listener: std::net::TcpListener, gate: Arc<Gate>, mut stop: oneshot::Receiver<()>) {
    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
    let mut connections = JoinSet::new();
    loop {
        let accepted = tokio::select! {
            _ = &mut stop => break,
            Some(_) = connections.join_next() => continue,
            accepted = listener.accept() => accepted,
        };
        let Ok((stream, _)) = accepted else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        if connections.len() >= CONNECTIONS {
            continue;
        }
        let _ = stream.set_nodelay(true);
        let gate = gate.clone();
        connections.spawn(async move {
            let service = service_fn(|request| {
                let gate = gate.clone();
                async move {
                    let listing = request.method().as_str() == "PROPFIND";
                    let answer = gate.answer(request).await;
                    Ok::<_, Infallible>(answer.map(|body| {
                        body.map_frame(move |part| if listing { part.map_data(mark_protected) } else { part })
                    }))
                }
            });
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(60));
            let _ = http.serve_connection(TokioIo::new(stream), service).await;
        });
    }
    drop(listener);
    connections.shutdown().await;
    // Broken uploads are being removed from the server.
    for _ in 0..150 {
        if gate.fs.unfinished() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn status(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response.headers_mut().insert(CONTENT_LENGTH, HeaderValue::from_static("0"));
    response
}

impl Gate {
    pub fn new(port: u16, secret: String, read_only: bool, fs: SftpFs) -> Self {
        let methods = if read_only { DavMethodSet::WEBDAV_RO } else { DavMethodSet::WEBDAV_RW };
        let handler = DavHandler::builder()
            .strip_prefix(format!("/{secret}"))
            // One program, the Windows client, uses the server, and it keeps
            // order among its own files. It only insists that locks exist.
            .locksystem(FakeLs::new())
            .methods(methods)
            .read_buf_size(CHUNK)
            .build_handler();
        Self {
            host: format!("{}:{port}", Ipv4Addr::LOCALHOST),
            secret,
            read_only,
            fs,
            handler,
            unsaved: Mutex::default(),
            #[cfg(test)]
            seen: Default::default(),
        }
    }

    async fn answer(&self, request: Request<Incoming>) -> Response<Body> {
        #[cfg(test)]
        let line = format!("{} {}", request.method(), request.uri().path().replace(&self.secret, "SECRET"));
        let changed = match request.method().as_str() {
            "PUT" | "DELETE" => self.names(request.uri().path()).map(|names| names.join("/")),
            _ => None,
        };
        let put = request.method() == http::Method::PUT;
        let response = self.check(request).await.unwrap_or_else(status);
        if let Some(name) = changed {
            let mut unsaved = lock(&self.unsaved);
            if response.status().is_success() {
                unsaved.remove(&name);
            } else if put && unsaved.len() < 1000 {
                unsaved.insert(name);
            }
        }
        #[cfg(test)]
        lock(&self.seen).push(format!("{line} {}", response.status().as_u16()));
        response
    }

    pub fn unsaved(&self) -> Vec<String> {
        lock(&self.unsaved).iter().cloned().collect()
    }

    /// One Host header with our own address: a web page that points its own
    /// name at 127.0.0.1 sends that name.
    fn right_host(&self, uri: &Uri, headers: &HeaderMap) -> bool {
        let mut hosts = headers.get_all(HOST).iter();
        hosts.next().is_some_and(|host| host.as_bytes() == self.host.as_bytes())
            && hosts.next().is_none()
            && uri.authority().is_none_or(|authority| authority.as_str() == self.host)
    }

    /// The names behind the secret in `path`.
    fn names(&self, path: &str) -> Option<Vec<String>> {
        let path = path.strip_prefix('/')?;
        let (secret, rest) = path.split_once('/').unwrap_or((path, ""));
        if !bool::from(secret.as_bytes().ct_eq(self.secret.as_bytes())) {
            return None;
        }
        names::decode(rest)
    }

    async fn check(&self, mut request: Request<Incoming>) -> Result<Response<Body>, StatusCode> {
        if !self.right_host(request.uri(), request.headers()) {
            return Err(StatusCode::NOT_FOUND);
        }
        let method = request.method().as_str().to_owned();
        if method == "OPTIONS" && request.uri().path() == "/" {
            // Windows asks this before it opens the share. It learns that
            // WebDAV is spoken here and nothing else.
            let mut response = status(StatusCode::OK);
            response.headers_mut().insert("DAV", HeaderValue::from_static("1,2"));
            return Ok(response);
        }
        let names = self.names(request.uri().path()).ok_or(StatusCode::NOT_FOUND)?;

        let changes = match method.as_str() {
            "OPTIONS" | "GET" | "HEAD" | "PROPFIND" => false,
            "PUT" | "DELETE" | "MKCOL" | "MOVE" | "COPY" | "PROPPATCH" | "LOCK" | "UNLOCK" => true,
            _ => return Err(StatusCode::METHOD_NOT_ALLOWED),
        };
        if changes && self.read_only {
            return Err(StatusCode::FORBIDDEN);
        }
        // Not even an emptied folder may be left of the shared folder itself.
        if names.is_empty() && matches!(method.as_str(), "PUT" | "DELETE" | "MOVE") {
            return Err(StatusCode::FORBIDDEN);
        }
        let headers = request.headers_mut();
        if method == "PUT" {
            // A part of a file cannot replace the whole file at the end.
            if headers.contains_key(CONTENT_RANGE) {
                return Err(StatusCode::BAD_REQUEST);
            }
            headers.remove("x-expected-entity-length");
        }
        if matches!(method.as_str(), "MOVE" | "COPY") {
            let path = self.destination(headers)?;
            headers.insert("destination", path);
        }
        self.strip_resource_tags(headers);

        let depth = request.headers().get("depth").map(HeaderValue::as_bytes);
        let fs = match method.as_str() {
            "PROPFIND" if depth.is_none_or(|depth| depth == b"1") => {
                self.fs.with_listing(&names).await.map_err(|error| match error {
                    FsError::NotFound => StatusCode::NOT_FOUND,
                    FsError::Forbidden => StatusCode::FORBIDDEN,
                    _ => StatusCode::BAD_GATEWAY,
                })?
            }
            "COPY" => self.fs.for_copy(),
            _ => self.fs.clone(),
        };
        Ok(self.handler.handle_with(DavConfig::new().filesystem(Box::new(fs)), request).await)
    }

    /// The path of the Destination header, checked like that of the request.
    fn destination(&self, headers: &HeaderMap) -> Result<HeaderValue, StatusCode> {
        let mut values = headers.get_all("destination").iter();
        let (Some(value), None) = (values.next(), values.next()) else { return Err(StatusCode::BAD_REQUEST) };
        let uri: Uri = value.as_bytes().try_into().map_err(|_| StatusCode::BAD_REQUEST)?;
        match self.names(uri.path()) {
            Some(names) if !names.is_empty() => {
                HeaderValue::from_str(uri.path()).map_err(|_| StatusCode::BAD_REQUEST)
            }
            _ => Err(StatusCode::FORBIDDEN),
        }
    }

    /// Take our own address out of the If header. The protocol code can write
    /// that header to the log, and locks here do not depend on the address.
    fn strip_resource_tags(&self, headers: &mut HeaderMap) {
        let Some(value) = headers.get("if") else { return };
        let mut text = String::from_utf8_lossy(value.as_bytes()).into_owned();
        while let Some(at) = text.find(&self.secret) {
            let start = text[..at].rfind('<').unwrap_or(at);
            let end = text[at..].find('>').map_or(text.len(), |end| at + end + 1);
            text.replace_range(start..end, "");
        }
        headers.remove("if");
        if let Ok(value) = HeaderValue::from_str(text.trim()) {
            if !value.is_empty() {
                headers.insert("if", value);
            }
        }
    }
}

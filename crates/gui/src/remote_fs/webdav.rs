
use super::stream::{lost, PATIENCE};
use super::{Result, error};
use tokio_util::bytes::Bytes;
use remotefs_webdav::dav_xml_client::{
    AsyncDavClient, Auth, dav_xml::elements::Depth, headers::Overwrite,
};

type Give = tokio::sync::mpsc::Sender<std::io::Result<Bytes>>;

/// What the server says about a request, in words by which the queue knows whether another
/// try can help.
fn good(response: &reqwest::Response, what: &str) -> std::result::Result<(), String> {
    let status = response.status();
    if status.is_success() { return Ok(()); }
    let error = format!("WebDAV {what} failed: HTTP {status}");
    Err(match status.as_u16() {
        408 | 429 | 500 | 502 | 503 | 504 => lost(error),
        401 | 403 => format!("permission denied: {error}"),
        404 | 410 => format!("no such file: {error}"),
        507 => format!("there is no space left on the server: {error}"),
        _ => error,
    })
}

pub struct ConditionalDav {
    root: reqwest::Url,
    http: reqwest::Client,
    dav: AsyncDavClient<reqwest::Client>,
    username: String,
    password: zeroize::Zeroizing<String>,
}

impl ConditionalDav {
    pub(super) fn new(root: &str, username: String, password: String) -> Result<Self> {
        let root = reqwest::Url::parse(root).map_err(error)?;
        if !matches!(root.scheme(), "http" | "https")
            || root.host_str().is_none()
            || !root.username().is_empty()
            || root.password().is_some()
            || root.query().is_some()
            || root.fragment().is_some()
        {
            return Err(error("invalid WebDAV base URL"));
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(error)?;
        let dav = AsyncDavClient::reqwest_with(http.clone(), Auth::basic(&username, &password));
        Ok(Self {
            root,
            http,
            dav,
            username,
            password: zeroize::Zeroizing::new(password),
        })
    }

    fn resource(&self, path: &str, collection: bool) -> Result<String> {
        if !path.starts_with('/') || path.split('/').any(|p| matches!(p, "." | "..")) {
            return Err(error("invalid WebDAV path"));
        }
        let mut url = self.root.clone();
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|_| error("invalid WebDAV base URL"))?;
            segments.pop_if_empty();
            for component in path.split('/').filter(|p| !p.is_empty()) {
                segments.push(component);
            }
            if collection {
                segments.push("");
            }
        }
        Ok(url.to_string())
    }

    pub(super) async fn create_new(&self, path: &str, data: &[u8]) -> Result<()> {
        let url = self.resource(path, false)?;
        let response = self
            .http
            .put(url)
            .basic_auth(&self.username, Some(&*self.password))
            .header(reqwest::header::IF_NONE_MATCH, "*")
            .body(data.to_vec())
            .send()
            .await
            .map_err(error)?;
        if !response.status().is_success() {
            return Err(error(format!(
                "WebDAV create failed: HTTP {}",
                response.status()
            )));
        }
        Ok(())
    }

    fn ask(&self, method: reqwest::Method, path: &str) -> std::result::Result<reqwest::RequestBuilder, String> {
        let url = self.resource(path, false).map_err(|e| e.to_string())?;
        Ok(self.http.request(method, url).basic_auth(&self.username, Some(&*self.password)))
    }

    /// Hands on the content of a file from the byte `from` on.
    pub(super) async fn read_into(&self, path: &str, from: u64, give: &Give) -> std::result::Result<(), String> {
        let mut request = self.ask(reqwest::Method::GET, path)?;
        if from > 0 { request = request.header(reqwest::header::RANGE, format!("bytes={from}-")); }
        let silent = |_| lost("the server does not answer any more");
        let mut response = tokio::time::timeout(PATIENCE, request.send()).await.map_err(silent)?.map_err(lost)?;
        // Nothing is left behind `from`.
        if response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE { return Ok(()); }
        good(&response, "download")?;
        // Some servers know no ranges and send everything.
        let mut skip = if response.status() == reqwest::StatusCode::PARTIAL_CONTENT { 0 } else { from };
        while let Some(mut block) = tokio::time::timeout(PATIENCE, response.chunk()).await.map_err(silent)?.map_err(lost)? {
            let over = skip.min(block.len() as u64);
            skip -= over;
            let block = block.split_off(over as usize);
            if !block.is_empty() && give.send(Ok(block)).await.is_err() { return Ok(()); }
        }
        Ok(())
    }

    /// Sends a whole file as it comes.
    pub(super) async fn put(&self, path: &str, size: u64, content: impl futures::Stream<Item = std::io::Result<Bytes>> + Send + 'static) -> std::result::Result<(), String> {
        let request = self.ask(reqwest::Method::PUT, path)?.header(reqwest::header::CONTENT_LENGTH, size);
        let response = request.body(reqwest::Body::wrap_stream(content)).send().await.map_err(lost)?;
        good(&response, "upload")
    }

    /// Move or copy within the server.
    pub(super) async fn transfer(
        &self,
        source: &str,
        destination: &str,
        collection: bool,
        copy: bool,
        replace: bool,
    ) -> Result<()> {
        let overwrite = || if replace { Overwrite::True } else { Overwrite::False };
        let source = self.resource(source, collection)?;
        let destination = self.resource(destination, collection)?;
        if copy {
            self.dav
                .copy(&source, &destination, Depth::Infinity, overwrite())
                .await
                .map_err(error)
        } else {
            self.dav
                .mv(&source, &destination, overwrite())
                .await
                .map_err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_paths_under_the_share_and_rejects_dot_segments() {
        let dav = ConditionalDav::new("http://localhost/dav/root/", String::new(), String::new())
            .unwrap();
        assert_eq!(
            dav.resource("/a b?#%.txt", false).unwrap(),
            "http://localhost/dav/root/a%20b%3F%23%25.txt"
        );
        assert!(dav.resource("/../outside", false).is_err());
        assert!(dav.resource("relative", false).is_err());
    }
}

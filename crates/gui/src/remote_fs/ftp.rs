//! Files of an FTP server for the window that shows them. Copies of files and folders go
//! through the transfer queue.

use ftp_client::{Entry, FtpClient, FtpError, FtpOptions, Kind, Security};
use ssh_transport::{EntryKind, RemoteEntry, RemoteStat};

use super::{error, Result};

/// Servers at this port speak TLS from the first byte on.
const IMPLICIT: u16 = 990;

pub struct Ftp(pub FtpClient);

fn stat(entry: &Entry) -> RemoteStat {
    RemoteStat {
        kind: match entry.kind {
            Kind::File => EntryKind::File,
            Kind::Directory => EntryKind::Directory,
            Kind::Symlink => EntryKind::Symlink,
            Kind::Other => EntryKind::Other,
        },
        size: entry.size.unwrap_or(0), permissions: entry.permissions, modified: entry.modified.and_then(|time| u32::try_from(time).ok()),
        modified_nanos: None, created: None, owner: None, group: None, uid: None, gid: None,
    }
}

impl Ftp {
    /// Files are never sent without TLS, and the certificate has to be one the system trusts.
    pub async fn connect(host: String, port: u16, username: String, password: String, connections: usize) -> Result<Self> {
        let security = if port == IMPLICIT { Security::Implicit } else { Security::Explicit };
        // Public servers know this name for everybody.
        let (username, password) = if username.is_empty() { ("anonymous".into(), "anonymous@".into()) } else { (username, password) };
        let options = FtpOptions { connections, ..FtpOptions::new(host, port, username, password, security) };
        FtpClient::connect(options).await.map(Self).map_err(error)
    }

    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        if matches!(path, "" | ".") { return Ok(self.0.home().to_owned()); }
        if self.0.stat(path).await.map_err(error)?.kind != Kind::Directory { return Err(error("not a directory")); }
        Ok(path.to_owned())
    }

    pub async fn list_dir(&self, path: &str) -> Result<Vec<RemoteEntry>> {
        let found = self.0.list(path).await.map_err(error)?;
        Ok(found.into_iter().map(|entry| RemoteEntry { path: ssh_transport::sftp::join_remote(path, &entry.name), stat: stat(&entry), name: entry.name }).collect())
    }

    pub async fn stat(&self, path: &str) -> Result<RemoteStat> { self.0.stat(path).await.map(|entry| stat(&entry)).map_err(error) }

    pub async fn set_permissions(&self, path: &str, mode: u32) -> Result<()> {
        if self.0.set_permissions(path, mode).await.map_err(error)? { Ok(()) } else { Err(error("this server cannot change permissions")) }
    }

    /// FTP has no way to create or rename something only if the name is free, so the server
    /// is asked right before.
    async fn check_free(&self, path: &str) -> Result<()> {
        match self.0.stat(path).await {
            Err(FtpError::NotFound(_)) => Ok(()),
            Ok(_) => Err(error(format!("{path} exists already"))),
            Err(e) => Err(error(e)),
        }
    }

    pub async fn read_file(&self, path: &str) -> Result<Vec<u8>> { self.0.read(path, usize::MAX).await.map_err(error) }

    pub async fn download_to(&self, path: &str, output: &tokio::fs::File) -> Result<()> {
        let output = output.try_clone().await.map_err(error)?.into_std().await;
        self.0.download(path, None, 0, output, &|_| {}).await.map(|_| ()).map_err(error)
    }

    pub async fn upload_from(&self, path: &str, input: tokio::fs::File, overwrite: bool) -> Result<()> {
        if !overwrite { self.check_free(path).await?; }
        let input = input.into_std().await;
        let size = input.metadata().map_err(error)?.len();
        self.0.upload(input, 0, size, path, &|_| {}).await.map(|_| ()).map_err(error)
    }

    pub async fn write_file(&self, path: &str, data: &[u8], overwrite: bool) -> Result<()> {
        if !overwrite { self.check_free(path).await?; }
        self.0.write(path, data).await.map_err(error)
    }

    pub async fn create_dir(&self, path: &str) -> Result<()> { self.0.make_dir(path).await.map_err(error) }
    pub async fn remove_file(&self, path: &str) -> Result<()> { self.0.remove_file(path).await.map_err(error) }
    pub async fn remove_dir(&self, path: &str) -> Result<()> { self.0.remove_dir(path).await.map_err(error) }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.check_free(to).await?;
        self.0.rename(from, to).await.map_err(error)
    }
}

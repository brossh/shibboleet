//! What the app uses.

use std::collections::HashMap;
use std::fs::File;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::OnceCell;

use crate::commands::split;
use crate::download::{download, Output, Progress};
use crate::error::{FtpError, Result};
use crate::listing::Entry;
use crate::pool::{Class, Pool};
use crate::server::{FtpOptions, Limits};
use crate::upload::{Content, Stream, Upload};

/// So long the list of a folder answers questions about single files.
const FRESH: Duration = Duration::from_secs(10);
/// Blocks that wait in memory for whoever takes a stream.
const AHEAD: usize = 8;
/// Lists of so many folders are kept for that.
const KEPT: usize = 64;

/// A folder, when it was listed, and what was in it.
struct Listed {
    folder: String,
    at: Instant,
    entries: Arc<OnceCell<HashMap<String, Entry>>>,
}

/// Does something that may be done twice without harm. That is needed when a
/// connection turns out to be dead only when it is used.
macro_rules! twice {
    ($client:ident, $connection:ident => $work:expr) => {{
        let mut lease = $client.pool.lease(Class::Command).await?;
        let $connection = lease.connection();
        match $work.await {
            Err(error) if error.is_lost() || error.is_without_data() => {
                drop(lease);
                let mut lease = $client.pool.lease(Class::Command).await?;
                let $connection = lease.connection();
                $work.await
            }
            result => result,
        }
    }};
}

/// A server and the logins to it. Clones share them, and all methods may be
/// used at the same time: more connections are opened when work waits.
///
/// Any future may be dropped to break its work off. The connection it used is
/// brought back to rest in the background, or closed.
#[derive(Clone)]
pub struct FtpClient {
    pool: Arc<Pool>,
    listed: Arc<Mutex<Vec<Listed>>>,
}

impl std::fmt::Debug for FtpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_tuple("FtpClient").field(&self.pool.server.options).finish() }
}

impl FtpClient {
    /// Connects and logs in once, so that a wrong password or a certificate
    /// nobody knows comes to light here.
    pub async fn connect(options: FtpOptions) -> Result<Self> { Self::connect_with(options, Limits::default()).await }

    pub(crate) async fn connect_with(options: FtpOptions, limits: Limits) -> Result<Self> {
        Ok(Self { pool: Pool::connect(options, limits).await?, listed: Arc::default() })
    }

    /// The folder in which the login begins. Paths without a leading `/` are looked for there.
    pub fn home(&self) -> &str { self.pool.server.found().map_or("/", |found| &found.home) }

    fn path(&self, path: &str) -> String {
        let path = match path {
            "" | "." => self.home().to_owned(),
            path if path.starts_with('/') => path.to_owned(),
            path => format!("{}/{path}", self.home().trim_end_matches('/')),
        };
        let end = path.trim_end_matches('/').len().max(1);
        path[..end].to_owned()
    }

    /// What is in a folder, without `.` and `..`, in the order of the server.
    pub async fn list(&self, folder: &str) -> Result<Vec<Entry>> {
        let folder = self.path(folder);
        twice!(self, connection => connection.list(&folder))
    }

    pub async fn stat(&self, path: &str) -> Result<Entry> {
        let path = self.path(path);
        twice!(self, connection => connection.stat(&path))
    }

    /// What has this name, `None` if nothing has it. Whoever only wants to know that asks
    /// here: [`Self::stat`] has to list the whole folder on some servers to tell why it finds
    /// nothing.
    pub async fn find(&self, path: &str) -> Result<Option<Entry>> {
        let path = self.path(path);
        twice!(self, connection => connection.find(&path))
    }

    /// The same as the list of its folder has it. Some servers tell only there whether
    /// something is a link and who may do what with it. Files of one folder that are asked for
    /// within a few seconds share one list, so this is not the place to look for what has just
    /// changed.
    pub async fn find_in_list(&self, path: &str) -> Result<Option<Entry>> {
        let path = self.path(path);
        let (folder, name) = split(&path);
        let entries = {
            let mut listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
            listed.retain(|list| list.at.elapsed() < FRESH);
            match listed.iter().find(|list| list.folder == folder) {
                Some(list) => list.entries.clone(),
                None => {
                    if listed.len() >= KEPT { listed.remove(0); }
                    listed.push(Listed { folder: folder.into(), at: Instant::now(), entries: Arc::default() });
                    listed[listed.len() - 1].entries.clone()
                }
            }
        };
        let entries = entries.get_or_try_init(async || self.list(folder).await.map(|entries| entries.into_iter().map(|entry| (entry.name.clone(), entry)).collect())).await?;
        Ok(entries.get(name).cloned())
    }

    /// Copies the file from the byte `from` on into `file`, and returns where it
    /// ends. `size` is what a listing said; without it the server is asked. The
    /// file may have become longer or shorter since then.
    ///
    /// `file` is written without gaps from front to back, and `progress` hears
    /// how much of it is written: at this byte the download can go on another
    /// time, also after an error. Large files come over several connections if
    /// that is faster. Something longer that was in `file` before is cut off.
    ///
    /// With `from` it is compared whether the last bytes that are there belong
    /// to this file, if `file` is open for reading too. `Protocol` with "not the
    /// beginning of this file" means that it has to be copied from 0.
    pub async fn download(&self, remote: &str, size: Option<u64>, from: u64, file: File, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<u64> {
        let remote = self.path(remote);
        let size = match size {
            Some(size) => Some(size),
            None => twice!(self, connection => connection.size(&remote))?,
        };
        download(&self.pool, &remote, size, from, Output::File(file), progress as Progress<'_>).await
    }

    /// The content of a file from the byte `from` on, in order and as it comes. Whoever takes
    /// it slowly slows the server down, and whoever drops it breaks the download off.
    pub fn stream(&self, remote: &str, size: Option<u64>, from: u64) -> Stream {
        let (give, stream) = tokio::sync::mpsc::channel(AHEAD);
        let (pool, remote) = (self.pool.clone(), self.path(remote).to_string());
        tokio::spawn(async move {
            let work = download(&pool, &remote, size, from, Output::Stream(give.clone()), &|_| {});
            let ended = tokio::select! { ended = work => ended, () = give.closed() => return };
            if let Err(error) = ended {
                let error = match error { FtpError::Local(error) => error, error => std::io::Error::other(error) };
                let _ = give.send(Err(error)).await;
            }
        });
        stream
    }

    /// Copies `file`, which has `size` bytes, to the server and returns `size`
    /// when the server has confirmed the whole file.
    ///
    /// With `from` an upload that was broken off goes on: at this byte, or
    /// earlier when less has arrived at the server. `progress` hears up to
    /// which byte the file was handed over to TCP. That is not a confirmation:
    /// the last part of it may still be on this computer or on the way, only
    /// `Ok` means that all has arrived.
    pub async fn upload(&self, file: impl Into<Content>, from: u64, size: u64, remote: &str, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<u64> {
        let remote = self.path(remote);
        let mut upload = Upload::new(file, size, &remote, progress);
        upload.from = from;
        upload.run(&self.pool).await
    }

    /// The same, and the file gets this time of its last change, in seconds since 1970, if
    /// the server can do that. This costs hardly any time.
    pub async fn upload_dated(&self, file: impl Into<Content>, from: u64, size: u64, remote: &str, modified: i64, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<u64> {
        let remote = self.path(remote);
        let mut upload = Upload::new(file, size, &remote, progress);
        (upload.from, upload.modified) = (from, Some(modified));
        upload.run(&self.pool).await
    }

    /// Copies a file to a name that has to be free: with [`FtpError::Exists`] nothing was
    /// sent, because something has the name, be it a file, a folder or a link. The question
    /// takes no time of its own.
    pub async fn upload_new(&self, file: impl Into<Content>, size: u64, remote: &str, modified: Option<i64>, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<u64> {
        let remote = self.path(remote);
        let mut upload = Upload::new(file, size, &remote, progress);
        (upload.modified, upload.new) = (modified, true);
        upload.run(&self.pool).await
    }

    /// The first `most` bytes of a file, to show or edit it. Whoever has to know
    /// whether there is more asks for one byte more than wanted.
    pub async fn read(&self, remote: &str, most: usize) -> Result<Vec<u8>> { self.read_from(remote, 0, most).await }

    /// The same from the byte `from` on, if the server can begin there.
    pub async fn read_from(&self, remote: &str, from: u64, most: usize) -> Result<Vec<u8>> {
        let remote = self.path(remote);
        twice!(self, connection => connection.load(&remote, from, most))
    }

    /// Writes something short from memory. A file that is there already is replaced.
    pub async fn write(&self, remote: &str, bytes: &[u8]) -> Result<()> {
        let remote = self.path(remote);
        twice!(self, connection => connection.store(&remote, bytes))
    }

    /// It is no error when the folder is there already.
    pub async fn make_dir(&self, path: &str) -> Result<()> {
        let path = self.path(path);
        twice!(self, connection => connection.make_dir(&path))
    }

    pub async fn remove_file(&self, path: &str) -> Result<()> {
        self.pool.lease(Class::Command).await?.connection().remove_file(&self.path(path)).await
    }

    /// Only an empty folder.
    pub async fn remove_dir(&self, path: &str) -> Result<()> {
        self.pool.lease(Class::Command).await?.connection().remove_dir(&self.path(path)).await
    }

    /// Most servers replace a file that is already called `to`, others refuse it.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.pool.lease(Class::Command).await?.connection().rename(&self.path(from), &self.path(to)).await
    }

    /// Sets the time of the last change, in seconds since 1970. `false`: the server cannot do it.
    pub async fn set_modified(&self, path: &str, seconds: i64) -> Result<bool> {
        let path = self.path(path);
        twice!(self, connection => connection.set_modified(&path, seconds))
    }

    /// Sets the rights as in `0o644`. `false`: the server cannot do it.
    pub async fn set_permissions(&self, path: &str, mode: u32) -> Result<bool> {
        let path = self.path(path);
        twice!(self, connection => connection.set_permissions(&path, mode))
    }

    /// Takes leave of the server. What is still running comes to its end,
    /// nothing new begins. Without this the last clone does it when it is
    /// dropped, but does not wait.
    pub async fn close(&self) { self.pool.close().await; }

    #[cfg(test)]
    pub(crate) fn pool(&self) -> &Arc<Pool> { &self.pool }
}

//! The SFTP folder in the shape the WebDAV protocol code asks for.

use std::collections::{HashMap, HashSet};
use std::io::SeekFrom;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::{Buf, Bytes};
use dav_server::davpath::DavPath;
use dav_server::fs::{
    DavDirEntry, DavFile, DavFileSystem, DavMetaData, FsError, FsFuture, FsResult, FsStream, OpenOptions, ReadDirMeta,
};
use futures_util::{stream, FutureExt, StreamExt};
use ssh_transport::sftp::{join_remote, parent_remote, EntryKind, RemoteEntry, RemoteFile, RemoteStat, SftpClient};
use ssh_transport::{SftpErrorKind, TransportError};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::runtime::Handle;

use crate::{lock, names};

/// The end of the ETag of a write-protected file, see [`mark_protected`].
const PROTECTED: &str = "-ro";

/// Set the read-only attribute in the part of a listing that describes one
/// file. The protocol code cannot express it, so the ETag carries it there.
/// Windows then refuses to open the file for writing; otherwise a program would
/// only hear of the refusal when it closes the file, where few look.
pub fn mark_protected(part: Bytes) -> Bytes {
    let value = |name: &str| {
        let start = part.windows(name.len()).position(|bytes| bytes == name.as_bytes())? + name.len();
        let len = part[start..].iter().position(|byte| *byte == b'<')?;
        Some(start..start + len)
    };
    let (Some(tag), Some(attributes)) = (value("getetag>"), value("Win32FileAttributes>")) else { return part };
    let marked = part[tag].windows(PROTECTED.len()).any(|bytes| bytes == PROTECTED.as_bytes());
    let old = std::str::from_utf8(&part[attributes.clone()]).ok().and_then(|text| u32::from_str_radix(text, 16).ok());
    match old {
        Some(old) if marked => {
            let new = format!("{:08x}", old | 1);
            [&part[..attributes.start], new.as_bytes(), &part[attributes.end..]].concat().into()
        }
        _ => part,
    }
}

/// How much is read from the server at a time.
pub const CHUNK: usize = 256 * 1024;

struct Shared {
    client: Arc<SftpClient>,
    root: String,
    read_only: bool,
    runtime: Handle,
    /// Unfinished uploads. They are not listed, and stopping waits for them to go.
    unfinished: Mutex<HashSet<String>>,
    /// How many names were left out, by folder.
    skipped: Mutex<HashMap<String, usize>>,
}

#[derive(Clone)]
pub struct SftpFs {
    shared: Arc<Shared>,
    /// A listing that was made before the answer began: the protocol code would
    /// show a folder that cannot be read as an empty one.
    pub listing: Option<Arc<(String, Vec<RemoteEntry>)>>,
    /// Copying does not enter links to folders, which could lead in a circle.
    copying: bool,
}

fn fs_error(error: TransportError) -> FsError {
    match error {
        TransportError::Sftp { kind: SftpErrorKind::NotFound, .. } => FsError::NotFound,
        TransportError::Sftp { kind: SftpErrorKind::PermissionDenied, .. } => FsError::Forbidden,
        _ => FsError::GeneralFailure,
    }
}

/// Pipes, sockets and devices: opening one could wait forever. A server that
/// does not report the kind at all is taken to mean an ordinary file.
fn special(stat: &RemoteStat) -> bool {
    stat.kind == EntryKind::Other && stat.permissions.is_some()
}

/// Nobody may write to it. Replacing would get round that.
fn protected(stat: &RemoteStat) -> bool {
    stat.permissions.is_some_and(|mode| mode & 0o222 == 0)
}

impl SftpFs {
    pub fn new(client: Arc<SftpClient>, root: String, read_only: bool, runtime: Handle) -> Self {
        let root = if root.is_empty() { ".".to_owned() } else { root };
        let (unfinished, skipped) = Default::default();
        let shared = Shared { client, root, read_only, runtime, unfinished, skipped };
        Self { shared: Arc::new(shared), listing: None, copying: false }
    }

    pub fn for_copy(&self) -> Self {
        Self { copying: true, ..self.clone() }
    }

    pub fn skipped(&self) -> usize {
        lock(&self.shared.skipped).values().sum()
    }

    pub fn unfinished(&self) -> usize {
        lock(&self.shared.unfinished).len()
    }

    pub async fn root_is_folder(&self) -> Result<bool, TransportError> {
        self.shared.client.stat(&self.shared.root).await.map(|stat| stat.is_dir())
    }

    /// Read the folder at `names` now, for the answer to one request.
    pub async fn with_listing(&self, names: &[String]) -> FsResult<Self> {
        let path = self.join(names);
        match self.shared.client.list_dir(&path).await {
            Ok(entries) => Ok(Self { listing: Some(Arc::new((path, entries))), ..self.clone() }),
            // Not a folder: the protocol code answers for the file itself.
            Err(error) => match self.shared.client.stat(&path).await {
                Ok(stat) if stat.is_dir() => Err(fs_error(error)),
                Ok(_) => Ok(self.clone()),
                Err(error) => Err(fs_error(error)),
            },
        }
    }

    /// Explorer deletes a folder by deleting everything it finds in it. It does
    /// not know links, so it would empty the folder a link leads to. Nothing
    /// that is reached through a link is deleted; the link itself can be.
    async fn not_through_a_link(&self, path: &str) -> FsResult<()> {
        let root = self.shared.root.trim_end_matches('/');
        let mut folder = path;
        while let Some((above, _)) = folder.rsplit_once('/').filter(|(above, _)| above.len() > root.len()) {
            if self.shared.client.lstat(above).await.map_err(fs_error)?.kind == EntryKind::Symlink {
                return Err(FsError::Forbidden);
            }
            folder = above;
        }
        Ok(())
    }

    fn meta(&self, stat: &RemoteStat) -> Meta {
        Meta {
            size: if stat.is_dir() { 0 } else { stat.size },
            modified: stat.modified.map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds.into())),
            folder: stat.is_dir(),
            link: stat.kind == EntryKind::Symlink,
            protected: self.shared.read_only || protected(stat),
        }
    }

    fn join(&self, names: &[String]) -> String {
        names.iter().fold(self.shared.root.clone(), |path, name| join_remote(&path, name))
    }

    /// Where `path` is on the server.
    fn remote(&self, path: &DavPath) -> FsResult<String> {
        let text = std::str::from_utf8(path.as_bytes()).map_err(|_| FsError::NotFound)?;
        let names: Vec<String> = text.split('/').filter(|name| !name.is_empty()).map(str::to_owned).collect();
        if names.iter().all(|name| names::showable(name)) {
            Ok(self.join(&names))
        } else {
            Err(FsError::NotFound)
        }
    }

    /// Like [`Self::remote`], for changes that must never hit the folder itself.
    fn below_root(&self, path: &DavPath) -> FsResult<String> {
        let remote = self.remote(path)?;
        if remote == self.shared.root {
            return Err(FsError::Forbidden);
        }
        Ok(remote)
    }

    pub async fn entries(&self, path: String, meta: ReadDirMeta) -> FsResult<Vec<Entry>> {
        let listed = match &self.listing {
            Some(listing) if listing.0 == path => listing.1.clone(),
            _ => self.shared.client.list_dir(&path).await.map_err(fs_error)?,
        };
        let unfinished = lock(&self.shared.unfinished).clone();
        let listed: Vec<_> = listed.into_iter().filter(|entry| !unfinished.contains(&entry.path)).collect();
        let total = listed.len();
        let follow = self.copying || !matches!(meta, ReadDirMeta::DataSymlink);
        let out: Vec<Entry> = stream::iter(listed)
            .map(|entry| async move {
                if !names::showable(&entry.name) {
                    return None;
                }
                let mut stat = entry.stat;
                if stat.kind == EntryKind::Symlink && follow {
                    // A link that leads nowhere cannot be shown.
                    stat = self.shared.client.stat(&entry.path).await.ok()?;
                    if self.copying && stat.is_dir() {
                        return None;
                    }
                }
                (!special(&stat)).then(|| Entry { name: entry.name, meta: self.meta(&stat) })
            })
            .buffered(16)
            .filter_map(|entry| async move { entry })
            .collect()
            .await;
        let mut skipped = lock(&self.shared.skipped);
        match total - out.len() {
            0 => skipped.remove(&path),
            count => skipped.insert(path, count),
        };
        Ok(out)
    }

    /// A new name next to `target`.
    fn temporary(&self, target: &str, kind: &str) -> FsResult<Temporary> {
        let random = crate::random_hex::<12>().map_err(|_| FsError::GeneralFailure)?;
        let path = join_remote(&parent_remote(target), &format!(".brossh-{kind}-{random}"));
        lock(&self.shared.unfinished).insert(path.clone());
        Ok(Temporary { fs: self.clone(), path, remove: true })
    }

    /// An empty file next to `target`, open for writing.
    async fn begin(&self, target: &str, mode: Option<u32>) -> FsResult<(RemoteFile, Temporary)> {
        let client = &self.shared.client;
        let temporary = self.temporary(target, "upload")?;
        let file = client.open_new(&temporary.path, mode).await.map_err(fs_error)?;
        Ok((file, temporary))
    }

    /// Put `new` in the place of `target`. It runs to its end even when the
    /// request that asked for it is gone.
    async fn replace(&self, new: Temporary, target: String) -> FsResult<()> {
        let fs = self.clone();
        let task = self.shared.runtime.spawn(async move {
            fs.swap(&new.path, &target).await?;
            new.keep();
            Ok(())
        });
        task.await.map_err(|_| FsError::GeneralFailure)?
    }

    async fn swap(&self, new: &str, target: &str) -> FsResult<()> {
        let client = &self.shared.client;
        let Err(error) = client.rename(new, target).await else { return Ok(()) };
        // Most servers do not rename onto a file that exists: move it aside first.
        let Ok(old) = client.lstat(target).await else { return Err(fs_error(error)) };
        if old.is_dir() {
            return Err(FsError::Forbidden);
        }
        let mut aside = self.temporary(target, "old")?;
        // From here on the old file has this name, and it may be the only copy.
        aside.remove = false;
        client.rename(target, &aside.path).await.map_err(fs_error)?;
        if let Err(error) = client.rename(new, target).await {
            let _ = client.rename(&aside.path, target).await;
            return Err(fs_error(error));
        }
        aside.remove = true;
        Ok(())
    }

    async fn write(&self, path: String, options: OpenOptions) -> FsResult<Box<dyn DavFile>> {
        let client = &self.shared.client;
        let (target, old) = match client.lstat(&path).await {
            // Keep the link and change the file it leads to.
            Ok(stat) if stat.kind == EntryKind::Symlink => {
                let real = client.canonicalize(&path).await.map_err(fs_error)?;
                let stat = client.stat(&real).await.map_err(fs_error)?;
                (real, Some(stat))
            }
            Ok(stat) => (path, Some(stat)),
            Err(error) => match fs_error(error) {
                FsError::NotFound => (path, None),
                error => return Err(error),
            },
        };
        match &old {
            Some(_) if options.create_new => return Err(FsError::Exists),
            None if !options.create => return Err(FsError::NotFound),
            Some(old) if old.is_dir() || special(old) || protected(old) => return Err(FsError::Forbidden),
            _ => {}
        }
        if !options.truncate {
            // LOCK on a new name creates an empty file and writes nothing.
            if old.is_none() {
                client.create_file(&target).await.map_err(fs_error)?;
            }
            return Ok(Box::new(Locked));
        }
        let file = self.begin(&target, old.and_then(|old| old.permissions)).await?;
        Ok(Box::new(Upload { file: Some(file), fs: self.clone(), target, written: 0, size: options.size }))
    }
}

/// A file with a passing name, removed again unless it became the real one.
struct Temporary {
    fs: SftpFs,
    path: String,
    remove: bool,
}

impl Temporary {
    /// Forget the name without removing anything.
    fn keep(mut self) {
        self.remove = false;
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let (fs, path) = (self.fs.clone(), std::mem::take(&mut self.path));
        if !self.remove {
            lock(&fs.shared.unfinished).remove(&path);
            return;
        }
        let runtime = fs.shared.runtime.clone();
        runtime.spawn(async move {
            // Some servers refuse while the file is still being closed.
            for _ in 0..5 {
                match fs.shared.client.remove_file(&path).await.map_err(fs_error) {
                    Ok(()) | Err(FsError::NotFound) => break,
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            }
            lock(&fs.shared.unfinished).remove(&path);
        });
    }
}

#[derive(Clone, Debug)]
struct Meta {
    size: u64,
    modified: Option<SystemTime>,
    folder: bool,
    link: bool,
    protected: bool,
}

impl DavMetaData for Meta {
    fn len(&self) -> u64 {
        self.size
    }
    fn modified(&self) -> FsResult<SystemTime> {
        self.modified.ok_or(FsError::NotImplemented)
    }
    fn is_dir(&self) -> bool {
        self.folder
    }
    fn is_symlink(&self) -> bool {
        self.link
    }
    fn is_file(&self) -> bool {
        !self.folder && !self.link
    }
    fn etag(&self) -> Option<String> {
        let time = self.modified?.duration_since(UNIX_EPOCH).ok()?.as_secs();
        let mark = if self.protected && !self.folder { PROTECTED } else { "" };
        Some(format!("{:x}-{time:x}{mark}", self.size))
    }
}

pub struct Entry {
    pub name: String,
    meta: Meta,
}

impl DavDirEntry for Entry {
    fn name(&self) -> Vec<u8> {
        self.name.clone().into_bytes()
    }
    fn metadata(&self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        async { Ok(Box::new(self.meta.clone()) as Box<dyn DavMetaData>) }.boxed()
    }
}

/// What LOCK gets for a file: it never reads or writes it.
#[derive(Debug)]
struct Locked;

impl DavFile for Locked {
    fn metadata(&mut self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        async { Err(FsError::NotImplemented) }.boxed()
    }
    fn write_buf(&mut self, _: Box<dyn Buf + Send>) -> FsFuture<'_, ()> {
        async { Err(FsError::Forbidden) }.boxed()
    }
    fn write_bytes(&mut self, _: Bytes) -> FsFuture<'_, ()> {
        async { Err(FsError::Forbidden) }.boxed()
    }
    fn read_bytes(&mut self, _: usize) -> FsFuture<'_, Bytes> {
        async { Err(FsError::Forbidden) }.boxed()
    }
    fn seek(&mut self, _: SeekFrom) -> FsFuture<'_, u64> {
        async { Err(FsError::NotImplemented) }.boxed()
    }
    fn flush(&mut self) -> FsFuture<'_, ()> {
        async { Ok(()) }.boxed()
    }
}

struct Upload {
    /// `None` after the end or an error. When dropped, the remote file is
    /// closed first and then its passing name removed.
    file: Option<(RemoteFile, Temporary)>,
    fs: SftpFs,
    target: String,
    written: u64,
    size: Option<u64>,
}

impl std::fmt::Debug for Upload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Upload")
    }
}

impl DavFile for Upload {
    fn metadata(&mut self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        async { Err(FsError::NotImplemented) }.boxed()
    }
    fn write_buf(&mut self, mut data: Box<dyn Buf + Send>) -> FsFuture<'_, ()> {
        async move {
            while data.has_remaining() {
                let part = data.copy_to_bytes(data.chunk().len());
                self.write_bytes(part).await?;
            }
            Ok(())
        }
        .boxed()
    }
    fn write_bytes(&mut self, data: Bytes) -> FsFuture<'_, ()> {
        async move {
            let (file, _) = self.file.as_mut().ok_or(FsError::GeneralFailure)?;
            if file.write_all(&data).await.is_err() {
                self.file = None;
                return Err(FsError::GeneralFailure);
            }
            self.written += data.len() as u64;
            Ok(())
        }
        .boxed()
    }
    fn read_bytes(&mut self, _: usize) -> FsFuture<'_, Bytes> {
        async { Err(FsError::Forbidden) }.boxed()
    }
    fn seek(&mut self, _: SeekFrom) -> FsFuture<'_, u64> {
        async { Err(FsError::NotImplemented) }.boxed()
    }
    /// The end of the upload, which only comes after its last byte.
    fn flush(&mut self) -> FsFuture<'_, ()> {
        async move {
            let (mut file, temporary) = self.file.take().ok_or(FsError::GeneralFailure)?;
            if self.size.is_some_and(|size| size != self.written) || file.shutdown().await.is_err() {
                // In this order, as when dropped.
                drop(file);
                drop(temporary);
                return Err(FsError::GeneralFailure);
            }
            drop(file);
            self.fs.replace(temporary, self.target.clone()).await
        }
        .boxed()
    }
}

struct Download {
    fs: SftpFs,
    path: String,
    meta: Meta,
    position: u64,
    file: Option<RemoteFile>,
}

impl std::fmt::Debug for Download {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Download")
    }
}

impl DavFile for Download {
    fn metadata(&mut self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        async { Ok(Box::new(self.meta.clone()) as Box<dyn DavMetaData>) }.boxed()
    }
    fn write_buf(&mut self, _: Box<dyn Buf + Send>) -> FsFuture<'_, ()> {
        async { Err(FsError::Forbidden) }.boxed()
    }
    fn write_bytes(&mut self, _: Bytes) -> FsFuture<'_, ()> {
        async { Err(FsError::Forbidden) }.boxed()
    }
    fn read_bytes(&mut self, count: usize) -> FsFuture<'_, Bytes> {
        async move {
            if self.file.is_none() {
                let client = &self.fs.shared.client;
                self.file = Some(client.open_read(&self.path, self.position).await.map_err(fs_error)?);
            }
            let file = self.file.as_mut().ok_or(FsError::GeneralFailure)?;
            let mut buffer = vec![0; count.min(CHUNK)];
            let read = file.read(&mut buffer).await.map_err(|_| FsError::GeneralFailure)?;
            // The protocol code fills up a file that became shorter with zeros,
            // which would look like a good copy. Break the transfer instead.
            if read == 0 && count > 0 {
                return Err(FsError::GeneralFailure);
            }
            buffer.truncate(read);
            self.position += read as u64;
            Ok(buffer.into())
        }
        .boxed()
    }
    fn seek(&mut self, position: SeekFrom) -> FsFuture<'_, u64> {
        async move {
            let SeekFrom::Start(position) = position else { return Err(FsError::NotImplemented) };
            if let Some(file) = &mut self.file {
                file.seek(SeekFrom::Start(position)).await.map_err(|_| FsError::GeneralFailure)?;
            }
            self.position = position;
            Ok(position)
        }
        .boxed()
    }
    fn flush(&mut self) -> FsFuture<'_, ()> {
        async { Ok(()) }.boxed()
    }
}

impl DavFileSystem for SftpFs {
    fn open<'a>(&'a self, path: &'a DavPath, options: OpenOptions) -> FsFuture<'a, Box<dyn DavFile>> {
        async move {
            if options.write {
                return self.write(self.below_root(path)?, options).await;
            }
            let path = self.remote(path)?;
            let stat = self.shared.client.stat(&path).await.map_err(fs_error)?;
            if special(&stat) {
                return Err(FsError::Forbidden);
            }
            let download = Download { fs: self.clone(), path, meta: self.meta(&stat), position: 0, file: None };
            Ok(Box::new(download) as Box<dyn DavFile>)
        }
        .boxed()
    }

    fn read_dir<'a>(&'a self, path: &'a DavPath, meta: ReadDirMeta) -> FsFuture<'a, FsStream<Box<dyn DavDirEntry>>> {
        async move {
            let entries = self.entries(self.remote(path)?, meta).await?;
            let entries: Vec<_> = entries.into_iter().map(|entry| Ok(Box::new(entry) as Box<dyn DavDirEntry>)).collect();
            Ok(Box::pin(stream::iter(entries)) as FsStream<_>)
        }
        .boxed()
    }

    fn metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        async move {
            let stat = self.shared.client.stat(&self.remote(path)?).await.map_err(fs_error)?;
            Ok(Box::new(self.meta(&stat)) as Box<dyn DavMetaData>)
        }
        .boxed()
    }

    fn symlink_metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        async move {
            let stat = self.shared.client.lstat(&self.remote(path)?).await.map_err(fs_error)?;
            Ok(Box::new(self.meta(&stat)) as Box<dyn DavMetaData>)
        }
        .boxed()
    }

    fn create_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        async move {
            let path = self.remote(path)?;
            let Err(error) = self.shared.client.create_dir(&path).await else { return Ok(()) };
            // SFTP has no error of its own for a name that is taken.
            if self.shared.client.lstat(&path).await.is_ok() {
                return Err(FsError::Exists);
            }
            Err(fs_error(error))
        }
        .boxed()
    }

    fn remove_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        async move {
            let path = self.below_root(path)?;
            self.not_through_a_link(&path).await?;
            self.shared.client.remove_dir(&path).await.map_err(fs_error)
        }
        .boxed()
    }

    fn remove_file<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        async move {
            let path = self.below_root(path)?;
            self.not_through_a_link(&path).await?;
            self.shared.client.remove_file(&path).await.map_err(fs_error)
        }
        .boxed()
    }

    fn rename<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        async move {
            let (from, to) = (self.below_root(from)?, self.below_root(to)?);
            self.shared.client.rename(&from, &to).await.map_err(fs_error)
        }
        .boxed()
    }

    /// Rename onto something that exists. Without this the protocol code would
    /// delete the target, whole folders included, before it tries to rename.
    fn rename_replace<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        async move {
            let (from, to) = (self.below_root(from)?, self.below_root(to)?);
            let fs = self.clone();
            let task = self.shared.runtime.spawn(async move { fs.swap(&from, &to).await });
            task.await.map_err(|_| FsError::GeneralFailure)?
        }
        .boxed()
    }

    fn copy<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        async move {
            let (from, to) = (self.remote(from)?, self.below_root(to)?);
            let client = &self.shared.client;
            let stat = client.stat(&from).await.map_err(fs_error)?;
            if stat.is_dir() || special(&stat) {
                return Err(FsError::Forbidden);
            }
            let source = client.open_read(&from, 0).await.map_err(fs_error)?;
            let (mut file, temporary) = self.begin(&to, stat.permissions).await?;
            let mut source = BufReader::with_capacity(CHUNK, source);
            let copied = tokio::io::copy_buf(&mut source, &mut file).await;
            if copied.is_err() || file.shutdown().await.is_err() {
                return Err(FsError::GeneralFailure);
            }
            self.replace(temporary, to).await
        }
        .boxed()
    }

    fn set_modified<'a>(&'a self, path: &'a DavPath, time: SystemTime) -> FsFuture<'a, ()> {
        async move {
            let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
            let seconds = u32::try_from(seconds).map_err(|_| FsError::Forbidden)?;
            self.shared.client.set_modified(&self.remote(path)?, seconds).await.map_err(fs_error)
        }
        .boxed()
    }
}

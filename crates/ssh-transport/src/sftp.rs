

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use lftp_sftp_codec as codec;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::client::SshSession;
use crate::error::{sftp_error, Result, SftpErrorKind, TransportError};
use crate::sftp_v6::{Handle, V6Client};

pub use crate::sftp_file::RemoteFile;

/// How much goes between a local file and the server at once.
const BUFFER: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteStat {
    pub kind: EntryKind,
    pub size: u64,
    
    pub permissions: Option<u32>,
    
    pub modified: Option<u32>,
    
    pub modified_nanos: Option<u32>,
    
    pub created: Option<i64>,
    
    pub owner: Option<String>,
    pub group: Option<String>,
    
    
    
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

impl RemoteStat {
    pub(crate) fn from_attrs(a: &codec::Attrs, version: u32) -> Self {
        let kind = match a.kind {
            codec::TYPE_DIRECTORY => EntryKind::Directory,
            codec::TYPE_SYMLINK => EntryKind::Symlink,
            codec::TYPE_REGULAR => EntryKind::File,
            _ => EntryKind::Other,
        };
        let has = |flag| a.flags & flag != 0;
        let named = version >= 4 && has(codec::ATTR_OWNERGROUP);
        let numbered = version < 4 && has(codec::ATTR_UIDGID);
        Self {
            kind,
            size: a.size.unwrap_or(0),
            permissions: has(codec::ATTR_PERMISSIONS).then_some(a.permissions & 0o7777),
            // Version 3 counts in 32 bits without a sign.
            modified: a.mtime.and_then(|t| if version < 4 { Some(t as u32) } else { u32::try_from(t).ok() }),
            modified_nanos: (version >= 4 && has(codec::ATTR_SUBSECOND_TIMES) && a.mtime.is_some()).then_some(a.mtime_nseconds),
            created: a.createtime.filter(|_| version >= 4),
            owner: named.then(|| a.owner.clone()),
            group: named.then(|| a.group.clone()),
            uid: numbered.then_some(a.uid),
            gid: numbered.then_some(a.gid),
        }
    }

    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Directory
    }
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub stat: RemoteStat,
}


pub fn join_remote(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}


pub fn parent_remote(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() && path.starts_with('/') {
        return "/".into();
    }
    match trimmed.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => trimmed[..i].to_string(),
        None => ".".into(),
    }
}


pub fn sort_entries(entries: &mut [RemoteEntry]) {
    entries.sort_by(|a, b| {
        b.stat
            .is_dir()
            .cmp(&a.stat.is_dir())
            .then_with(|| a.name.cmp(&b.name))
    });
}


/// Where sudo is looked for on a server.
pub fn sudo_paths() -> Vec<String> {
    #[cfg(any(test, feature = "testing"))]
    if let Some(path) = crate::testing::sudo() { return vec![path]; }
    oxideterm_parts::elevation::SUDO_PATHS.iter().map(|path| (*path).to_owned()).collect()
}

pub type Progress<'a> = &'a mut (dyn FnMut(u64, Option<u64>) + Send);

#[derive(Clone)]
pub struct SftpClient {
    inner: Arc<V6Client>,
    pipeline_kb: Option<u32>,
    /// The server runs on Windows.
    windows: bool,
    /// It is OpenSSH there, which lists a junction like an ordinary folder.
    hides_junctions: bool,
}

impl std::fmt::Debug for SftpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SftpClient")
    }
}

impl SshSession {
    async fn sftp_as_root(&self, elevation: &crate::client::Elevation) -> Result<SftpClient> {
        use oxideterm_parts::elevation;
        let mut random = [0u8; 16];
        platform::random(&mut random).map_err(|e| TransportError::Protocol(format!("sudo: {e}")))?;
        let nonce: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let refused = |e: elevation::SftpElevationError| TransportError::Protocol(format!("administrator rights: {e}"));
        let opened = elevation::open_elevated_sftp(self, elevation.password.clone(), &nonce, &sudo_paths()).await.map_err(refused)?;
        let mut check = opened.check;
        let start = V6Client::connect(crate::sftp_wire::Pipe::Stream(Box::new(opened.stream)), 3, 3);
        let started = tokio::select! {
            started = tokio::time::timeout(std::time::Duration::from_secs(20), start) => started.ok(),
            _ = check.ended() => None,
        };
        match started {
            Some(Ok(inner)) => {
                check.succeeded();
                Ok(self.client_of(inner))
            }
            _ => Err(refused(check.failed("the SFTP server did not start").await)),
        }
    }

    
    
    
    
    
    
    
    pub async fn sftp(&self) -> Result<SftpClient> {
        if let Some(elevation) = self.elevation.clone() { return self.sftp_as_root(&elevation).await; }
        let (min, max) = self.options().sftp_versions;
        // Once a server has answered with version 3, it is not asked for more again.
        let known = self.shared.sftp_version.load(Ordering::Relaxed);
        let max = if known == 3 && min <= 3 { 3 } else { max.max(3) };
        let channel = self.sftp_channel().await?;
        let client = audit::observe(
            tokio::time::timeout(self.options().timeout, V6Client::connect(channel, min.max(3), max)).await
                .unwrap_or(Err(TransportError::Timeout("starting SFTP"))),
            "sftp", "sftp", file!(), line!(),
        )?;
        self.shared.sftp_version.store(client.version(), Ordering::Relaxed);
        Ok(self.client_of(client))
    }

    fn client_of(&self, inner: V6Client) -> SftpClient {
        let windows = ["Windows", "WinSSHD"].iter().any(|name| self.server_name().contains(name));
        let hides_junctions = self.server_name().contains("OpenSSH_for_Windows");
        SftpClient { inner: Arc::new(inner), pipeline_kb: self.options().sftp_pipeline_kb, windows, hides_junctions }
    }

    /// The SFTP channel as a plain stream of bytes.
    pub async fn sftp_stream(&self) -> Result<russh::ChannelStream<russh::client::Msg>> {
        self.sftp_channel().await.map(russh::Channel::into_stream)
    }

    async fn sftp_channel(&self) -> Result<russh::Channel<russh::client::Msg>> {
        let closed = || TransportError::ConnectionLost("the session is closed".into());
        // In a task of its own, so that a channel that opens after somebody gave up is closed too.
        let session = self.clone();
        let opening = tokio::spawn(async move { session.open_session_channel().await.map(|channel| Starting(Some(channel))) });
        let mut starting = audit::observe(opening.await.unwrap_or_else(|_| Err(closed())), "sftp", "sftp_stream", file!(), line!())?;
        let Some(ch) = starting.0.as_mut() else { return Err(closed()) };
        let target = self.options().sftp_subsystem.trim().to_string();
        audit::observe(
            audit::observe(
                if target.starts_with('/') {
                    ch.exec(true, target.as_str()).await
                } else {
                    ch.request_subsystem(true, if target.is_empty() { "sftp" } else { &target })
                        .await
                }
                .map_err(|e| self.map_err(e)),
                "sftp",
                "sftp_stream",
                file!(),
                line!(),
            ),
            "sftp",
            "sftp_stream",
            file!(),
            line!(),
        )?;
        
        
        let answer = tokio::time::timeout(self.options().timeout, async {
            loop {
                match ch.wait().await {
                    Some(russh::ChannelMsg::Success) => return Ok(()),
                    Some(russh::ChannelMsg::Failure) | None => {
                        return audit::observe(Err(()), "sftp", "sftp_stream", file!(), line!())
                    }
                    Some(_) => continue,
                }
            }
        })
        .await;
        if answer.is_err() { return Err(TransportError::Timeout("starting SFTP")); }
        if !matches!(answer, Ok(Ok(()))) {
            // Not the server refused, the whole connection is gone.
            self.ensure_open()?;
            let what = if target.is_empty() {
                "sftp"
            } else {
                target.as_str()
            };
            return audit::observe(
                Err(TransportError::Protocol(format!(
                    "the server refused to start SFTP ({what})"
                ))),
                "sftp",
                "sftp_stream",
                file!(),
                line!(),
            );
        }
        starting.0.take().ok_or_else(closed)
    }
}

/// A channel on which SFTP is not running yet. If the server refuses that, or somebody gives
/// up, the channel is closed: a server allows only a few.
struct Starting(Option<russh::Channel<russh::client::Msg>>);

impl Drop for Starting {
    fn drop(&mut self) {
        let (Some(channel), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current()) else { return };
        runtime.spawn(async move { let _ = channel.close().await; });
    }
}


/// How a file is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Read,
    
    Create,
    
    WriteExisting,
    
    CreateNew,
}

impl SftpClient {
    /// The SFTP version the server and this client agreed on.
    pub fn protocol_version(&self) -> u32 {
        self.inner.version()
    }

    /// The requests that only versions 4 to 6 have.
    pub fn v6(&self) -> Option<&V6Client> {
        (self.inner.version() >= 4).then_some(&*self.inner)
    }

    /// Single requests, for whoever wants many under way at once.
    pub fn requests(&self) -> &Arc<V6Client> { &self.inner }

    pub fn is_closed(&self) -> bool { self.inner.is_closed() }

    /// The most bytes that may be under way, if the person has set a limit.
    pub(crate) fn most_under_way(&self) -> Option<usize> {
        self.pipeline_kb.filter(|kb| *kb > 0).map(|kb| kb as usize * 1024)
    }

    fn stat_of(&self, attrs: &codec::Attrs) -> RemoteStat { RemoteStat::from_attrs(attrs, self.inner.version()) }

    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        self.inner.realpath(path, None, &[]).await.map(|(path, _)| path)
    }

    pub async fn list_dir(&self, path: &str) -> Result<Vec<RemoteEntry>> {
        self.list_dir_in_parts(path, |_| ()).await
    }

    /// Like `list_dir`, but tells how many entries are there so far.
    pub async fn list_dir_in_parts(&self, path: &str, so_far: impl FnMut(usize)) -> Result<Vec<RemoteEntry>> {
        let mut out: Vec<RemoteEntry> = self.inner.list_in_parts(path, so_far).await?.into_iter()
            .filter(|entry| entry.name != "." && entry.name != "..")
            .map(|entry| RemoteEntry { path: join_remote(path, &entry.name), stat: self.stat_of(&entry.attrs), name: entry.name })
            .collect();
        sort_entries(&mut out);
        Ok(out)
    }

    pub async fn stat(&self, path: &str) -> Result<RemoteStat> {
        self.inner.stat(path).await.map(|attrs| self.stat_of(&attrs))
    }

    /// Like stat, but describes a symbolic link itself.
    pub async fn lstat(&self, path: &str) -> Result<RemoteStat> {
        self.inner.lstat(path).await.map(|attrs| self.stat_of(&attrs))
    }

    pub async fn read_link(&self, path: &str) -> Result<String> {
        self.inner.readlink(path).await
    }

    /// Whether what is listed as a folder only leads to one. Links are never listed as
    /// folders, but a Windows server does so with junctions. Only the question where a link
    /// leads tells them apart there: for a folder the answer is a failure, not a bad message.
    pub async fn is_junction(&self, path: &str) -> bool {
        self.hides_junctions && matches!(self.read_link(path).await, Ok(_) | Err(TransportError::Sftp { kind: SftpErrorKind::Protocol(_), .. }))
    }

    pub async fn exists(&self, path: &str) -> Result<bool> {
        match self.inner.stat(path).await {
            Ok(_) => Ok(true),
            Err(TransportError::Sftp { kind: SftpErrorKind::NotFound, .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Open a file for single requests.
    pub async fn open(&self, path: &str, mode: Mode) -> Result<Handle> {
        self.open_with(path, mode, None).await
    }

    /// Like `open`, but a new file gets these mode bits at once. Not on Windows, where some
    /// servers would make rights for its owner alone of them, instead of those of the folder.
    pub async fn open_with(&self, path: &str, mode: Mode, permissions: Option<u32>) -> Result<Handle> {
        let (access, flags) = match mode {
            Mode::Read => (codec::ACE4_READ_DATA, codec::FXF_OPEN_EXISTING),
            Mode::Create => (codec::ACE4_WRITE_DATA, codec::FXF_CREATE_TRUNCATE),
            Mode::WriteExisting => (codec::ACE4_WRITE_DATA, codec::FXF_OPEN_EXISTING),
            Mode::CreateNew => (codec::ACE4_WRITE_DATA, codec::FXF_CREATE_NEW),
        };
        let attrs = permissions.filter(|_| !self.windows).map_or_else(codec::Attrs::default, |mode| codec::Attrs {
            flags: codec::ATTR_PERMISSIONS, kind: codec::TYPE_REGULAR, permissions: mode, ..Default::default()
        });
        self.inner.open(path, access, flags, &attrs).await
    }

    async fn open_mode(&self, path: &str, mode: Mode, op: &'static str) -> Result<RemoteFile> {
        // The size comes with the same round trip. It only tells where to stop asking ahead.
        let size = async { if mode == Mode::Read { self.inner.stat(path).await.ok().and_then(|a| a.size) } else { None } };
        let (handle, size) = tokio::join!(self.open(path, mode), size);
        Ok(self.file(handle.map_err(|error| error.during(op))?, size))
    }

    fn file(&self, handle: Handle, size: Option<u64>) -> RemoteFile {
        RemoteFile::new(self.inner.clone(), handle, size, self.pipeline_kb)
    }

    /// The whole file, but an error if it turns out longer than `most`: the size a server
    /// tells is only a claim, and files such as those in /proc have none.
    pub async fn read_file_up_to(&self, path: &str, most: u64) -> Result<Vec<u8>> {
        let file = self.open_mode(path, Mode::Read, "read").await?;
        let mut out = Vec::new();
        file.take(most + 1).read_to_end(&mut out).await.map_err(|e| sftp_error("read", path, e))?;
        if out.len() as u64 > most {
            return Err(sftp_error("read", path, std::io::Error::other("the file is longer than Shibboleet reads at once")));
        }
        Ok(out)
    }

    pub async fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        let mut file = self.open_mode(path, Mode::Read, "read").await?.whole();
        let mut out = Vec::new();
        audit::observe(file.read_to_end(&mut out).await.map_err(|e| sftp_error("read", path, e)), "sftp", "read_file", file!(), line!())?;
        Ok(out)
    }

    pub async fn write_file(&self, path: &str, data: &[u8]) -> Result<()> {
        let mut file = self.open_mode(path, Mode::Create, "write").await?;
        let written = async {
            file.write_all(data).await?;
            file.shutdown().await
        }.await;
        audit::observe(written.map_err(|e| sftp_error("write", path, e)), "sftp", "write_file", file!(), line!())
    }

    /// Bytes the user may still write in the file system of `path`. `None` when
    /// the server does not tell.
    pub async fn free_space(&self, path: &str) -> Option<u64> {
        self.inner.free_space(path).await
    }

    pub async fn create_dir(&self, path: &str) -> Result<()> {
        self.inner.mkdir(path, &codec::Attrs::default()).await
    }

    pub async fn remove_dir(&self, path: &str) -> Result<()> {
        self.inner.rmdir(path).await
    }

    pub async fn remove_file(&self, path: &str) -> Result<()> {
        self.inner.remove(path).await
    }

    /// Rename, but not over a file that is there.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.inner.rename(from, to, 0).await
    }

    /// Whether the server can put a file in the place of another in one step.
    pub fn can_replace(&self) -> bool { self.inner.can_replace() }

    /// Rename, taking the place of a file with the new name in one step.
    pub async fn replace(&self, from: &str, to: &str) -> Result<()> {
        self.inner.replace(from, to).await
    }

    pub async fn symlink(&self, target_path: &str, link_path: &str) -> Result<()> {
        self.inner.symlink(target_path, link_path).await
    }

    pub async fn download(&self, remote: &str, local: &Path, progress: Progress<'_>) -> Result<u64> {
        self.download_from(remote, local, 0, progress).await
    }

    /// Read `remote` from `offset` to its end into `local`, whose bytes before `offset` stay.
    pub async fn download_from(&self, remote: &str, local: &Path, offset: u64, progress: Progress<'_>) -> Result<u64> {
        let (total, source) = tokio::join!(self.stat(remote), self.open(remote, Mode::Read));
        let total = total.ok().map(|stat| stat.size);
        let mut source = self.file(source.map_err(|error| error.during("download"))?, total).at(offset).whole();
        let local_error = |source| TransportError::LocalIo { path: local.display().to_string(), source };
        let opened = async {
            if offset == 0 { return tokio::fs::File::create(local).await; }
            let mut file = tokio::fs::OpenOptions::new().write(true).open(local).await?;
            file.set_len(offset).await?;
            file.seek(std::io::SeekFrom::Start(offset)).await?;
            Ok(file)
        }.await;
        let mut target = audit::observe(opened.map_err(local_error), "sftp", "download_from", file!(), line!())?;
        target.set_max_buf_size(BUFFER);
        let mut buffer = vec![0u8; BUFFER];
        let mut done = offset;
        progress(done, total);
        loop {
            let read = audit::observe(
                source.read(&mut buffer).await.map_err(|e| sftp_error("download", remote, e)),
                "sftp", "download_from", file!(), line!(),
            )?;
            if read == 0 { break; }
            audit::observe(target.write_all(&buffer[..read]).await.map_err(local_error), "sftp", "download_from", file!(), line!())?;
            done += read as u64;
            progress(done, total);
        }
        audit::observe(target.flush().await.map_err(local_error), "sftp", "download_from", file!(), line!())?;
        Ok(done)
    }

    /// Change Unix mode bits without sending size, ownership or timestamps.
    pub async fn set_permissions(&self, path: &str, mode: u32) -> Result<()> {
        if mode & !0o7777 != 0 {
            return Err(TransportError::Protocol("permissions must be between 0000 and 7777".into()));
        }
        let kind = self.lstat(path).await.map_err(|error| error.during("set permissions"))?.kind;
        if !matches!(kind, EntryKind::File | EntryKind::Directory) {
            return Err(TransportError::Protocol("permissions can be changed only on regular files and folders; symbolic links are not changed".into()));
        }
        let attrs = codec::Attrs { flags: codec::ATTR_PERMISSIONS, permissions: mode, ..Default::default() };
        self.inner.setstat(path, &attrs).await.map_err(|error| error.during("set permissions"))
    }

    /// Mode bits of a file that was just created here, so nobody has to look what it is.
    pub async fn set_permissions_of_new(&self, path: &str, mode: u32) -> Result<()> {
        let attrs = codec::Attrs { flags: codec::ATTR_PERMISSIONS, permissions: mode & 0o7777, ..Default::default() };
        self.inner.setstat(path, &attrs).await.map_err(|error| error.during("set permissions"))
    }

    pub async fn set_modified(&self, path: &str, mtime: u32) -> Result<()> {
        self.inner.setstat(path, &modified_attrs(mtime)).await.map_err(|error| error.during("set times"))
    }

    /// Copy a file on the server to a new name there. The bytes stay on the server if it
    /// can do that; otherwise they come here and go back.
    pub async fn copy(&self, from: &str, to: &str) -> Result<u64> {
        let (source, stat) = tokio::join!(self.open(from, Mode::Read), self.stat(from));
        let (source, stat) = (source.map_err(|error| error.during("copy"))?, stat?);
        // Nobody may read the copy who may not read the file.
        let target = self.open_with(to, Mode::CreateNew, stat.permissions.map(|mode| mode & 0o777)).await.map_err(|error| error.during("copy"))?;
        // Files without a size, such as those in /proc, are read.
        let copied = if stat.size > 0 && self.inner.can_copy() {
            async {
                self.copy_there(&source, &target, 0, stat.size, &mut |_, _| {}).await?;
                self.inner.close(target).await?;
                Ok(stat.size)
            }.await
        } else {
            let source = self.file(source, (stat.size > 0).then_some(stat.size)).whole();
            self.copy_through(from, source, to, self.file(target, None)).await
        };
        // A part of a file must not stand there as if it were all of it.
        if copied.is_err() { let _ = self.inner.remove(to).await; }
        copied
    }

    /// Whether the server copies between its own files, so that nothing has to come here.
    pub fn can_copy(&self) -> bool { self.inner.can_copy() }

    /// Let the server copy from one open file to another, from `offset` on up to `size`.
    pub async fn copy_there(&self, source: &Handle, target: &Handle, mut offset: u64, size: u64, told: crate::bulk::Told<'_>) -> Result<()> {
        /// The least and the most for one request.
        const PIECE: (u64, u64) = (256 * 1024, 32 * 1024 * 1024);
        /// Whoever else uses the channel waits as long as one request takes.
        const LONG: std::time::Duration = std::time::Duration::from_secs(1);
        let mut piece = 4 * 1024 * 1024;
        while offset < size {
            let (length, began) = (piece.min(size - offset), std::time::Instant::now());
            self.inner.copy_data(source, target, offset, length).await?;
            offset += length;
            told(offset, Some(size));
            // A smaller piece makes the way there no shorter.
            let long = LONG + 2 * self.inner.round_trip().unwrap_or_default();
            piece = if began.elapsed() < long { piece * 2 } else { piece / 2 }.clamp(PIECE.0, PIECE.1);
        }
        Ok(())
    }

    async fn copy_through(&self, from: &str, mut source: RemoteFile, to: &str, mut target: RemoteFile) -> Result<u64> {
        let mut buffer = vec![0u8; BUFFER];
        let mut done = 0;
        loop {
            let read = source.read(&mut buffer).await.map_err(|e| sftp_error("copy", from, e))?;
            if read == 0 { break; }
            target.write_all(&buffer[..read]).await.map_err(|e| sftp_error("copy", to, e))?;
            done += read as u64;
        }
        audit::observe(target.shutdown().await.map_err(|e| sftp_error("copy", to, e)), "sftp", "copy", file!(), line!())?;
        Ok(done)
    }

    pub async fn digest<D: sha2::Digest>(&self, remote: &str) -> Result<(Vec<u8>, u64)> {
        let mut source = self.open_mode(remote, Mode::Read, "hash").await?.whole();
        let mut hasher = D::new();
        let mut buffer = vec![0u8; BUFFER];
        let mut done = 0u64;
        loop {
            let read = audit::observe(source.read(&mut buffer).await.map_err(|e| sftp_error("hash", remote, e)), "sftp", "digest", file!(), line!())?;
            if read == 0 { break; }
            hasher.update(&buffer[..read]);
            done += read as u64;
        }
        Ok((hasher.finalize().to_vec(), done))
    }

    pub async fn upload(&self, local: &Path, remote: &str, progress: Progress<'_>) -> Result<u64> {
        self.upload_from(local, remote, 0, progress).await
    }

    /// Write `local` from `offset` to its end into `remote`, whose bytes before `offset` stay.
    pub async fn upload_from(&self, local: &Path, remote: &str, offset: u64, progress: Progress<'_>) -> Result<u64> {
        let local_error = |source| TransportError::LocalIo { path: local.display().to_string(), source };
        let opened = async {
            let mut file = tokio::fs::File::open(local).await?;
            let total = file.metadata().await?.len();
            if offset > 0 { file.seek(std::io::SeekFrom::Start(offset)).await?; }
            Ok((file, total))
        }.await;
        let (mut source, total) = audit::observe(opened.map_err(local_error), "sftp", "upload_from", file!(), line!())?;
        source.set_max_buf_size(BUFFER);
        let mode = if offset == 0 { Mode::Create } else { Mode::WriteExisting };
        let mut target = self.open_mode(remote, mode, "upload").await?.at(offset);
        let mut buffer = vec![0u8; BUFFER];
        let mut done = offset;
        progress(done, Some(total));
        loop {
            let read = audit::observe(source.read(&mut buffer).await.map_err(local_error), "sftp", "upload_from", file!(), line!())?;
            if read == 0 { break; }
            audit::observe(
                target.write_all(&buffer[..read]).await.map_err(|e| sftp_error("upload", remote, e)),
                "sftp", "upload_from", file!(), line!(),
            )?;
            done += read as u64;
            progress(done, Some(total));
        }
        audit::observe(target.shutdown().await.map_err(|e| sftp_error("upload", remote, e)), "sftp", "upload_from", file!(), line!())?;
        Ok(done)
    }

    pub async fn open_read(&self, path: &str, offset: u64) -> Result<RemoteFile> {
        let (stat, handle) = tokio::join!(self.stat(path), self.open(path, Mode::Read));
        let size = stat?.size;
        if offset > size {
            return audit::observe(Err(offset_error("read", path, offset, size)), "sftp", "open_read", file!(), line!());
        }
        Ok(self.file(handle.map_err(|error| error.during("read"))?, Some(size)).at(offset))
    }

    /// Write from `offset` on; what the file has after it is cut off.
    pub async fn open_write(&self, path: &str, offset: u64) -> Result<RemoteFile> {
        if offset == 0 {
            return self.open_mode(path, Mode::Create, "write").await;
        }
        let size = self.stat(path).await?.size;
        if offset > size {
            return audit::observe(Err(offset_error("write", path, offset, size)), "sftp", "open_write", file!(), line!());
        }
        if offset < size {
            let attrs = codec::Attrs { flags: codec::ATTR_SIZE, size: Some(offset), ..Default::default() };
            self.inner.setstat(path, &attrs).await.map_err(|error| error.during("write"))?;
        }
        Ok(self.open_mode(path, Mode::WriteExisting, "write").await?.at(offset))
    }

    /// A new file, open for writing. It has the mode bits before its first byte is there,
    /// so that private content is never public.
    pub async fn open_new(&self, path: &str, mode: Option<u32>) -> Result<RemoteFile> {
        let mode = mode.map(|mode| mode & 0o777);
        let handle = self.open_with(path, Mode::CreateNew, mode).await.map_err(|error| error.during("create file"))?;
        // The server's own mask may have taken some of the bits away.
        if let Some(mode) = mode { let _ = self.set_permissions_of_new(path, mode).await; }
        Ok(self.file(handle, None))
    }

    pub async fn create_file(&self, path: &str) -> Result<()> {
        let handle = self.open(path, Mode::CreateNew).await.map_err(|error| error.during("create file"))?;
        self.inner.close(handle).await.map_err(|error| error.during("create file"))
    }

    /// The channel closes when the client is dropped.
    pub async fn close(&self) -> Result<()> { Ok(()) }
}

/// Attributes that set the time of the last change, and of the last access with it.
pub(crate) fn modified_attrs(mtime: u32) -> codec::Attrs {
    codec::Attrs {
        flags: codec::ATTR_ACCESSTIME | codec::ATTR_MODIFYTIME,
        atime: Some(i64::from(mtime)),
        mtime: Some(i64::from(mtime)),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> RemoteEntry {
        RemoteEntry {
            name: name.into(),
            path: join_remote("/d", name),
            stat: RemoteStat {
                kind,
                size: 0,
                permissions: None,
                modified: None,
                modified_nanos: None,
                created: None,
                owner: None,
                group: None,
                uid: None,
                gid: None,
            },
        }
    }

    #[test]
    fn join_and_parent() {
        assert_eq!(join_remote("/home/u", "f"), "/home/u/f");
        assert_eq!(join_remote("/", "f"), "/f");
        assert_eq!(join_remote("", "f"), "f");
        assert_eq!(parent_remote("/home/u/f"), "/home/u");
        assert_eq!(parent_remote("/home/u/"), "/home");
        assert_eq!(parent_remote("/home"), "/");
        assert_eq!(parent_remote("/"), "/");
        assert_eq!(parent_remote("rel"), ".");
    }

    #[test]
    fn directories_sort_first_then_by_name() {
        let mut v = vec![
            entry("b.txt", EntryKind::File),
            entry("z", EntryKind::Directory),
            entry("a.txt", EntryKind::File),
            entry("c", EntryKind::Directory),
        ];
        sort_entries(&mut v);
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["c", "z", "a.txt", "b.txt"]);
    }

    #[test]
    fn attributes_become_kind_mode_and_owner() {
        let folder = codec::Attrs {
            flags: codec::ATTR_PERMISSIONS | codec::ATTR_UIDGID,
            kind: codec::TYPE_DIRECTORY, permissions: 0o040755, size: Some(4096), uid: 1000, gid: 100,
            ..Default::default()
        };
        let s = RemoteStat::from_attrs(&folder, 3);
        assert_eq!((s.kind, s.permissions), (EntryKind::Directory, Some(0o755)));
        assert_eq!((s.uid, s.gid, s.owner), (Some(1000), Some(100), None));
        let named = codec::Attrs {
            flags: codec::ATTR_OWNERGROUP, kind: codec::TYPE_REGULAR, owner: "ann".into(), group: "staff".into(),
            ..Default::default()
        };
        let s = RemoteStat::from_attrs(&named, 6);
        assert_eq!((s.kind, s.permissions), (EntryKind::File, None));
        assert_eq!((s.uid, s.owner.as_deref(), s.group.as_deref()), (None, Some("ann"), Some("staff")));
        // A time after 2038 is negative for the packet code, but not in version 3.
        let late = codec::Attrs { mtime: Some(i64::from(3_000_000_000u32 as i32)), ..Default::default() };
        assert_eq!(RemoteStat::from_attrs(&late, 3).modified, Some(3_000_000_000));
    }
}

fn offset_error(op: &'static str, path: &str, offset: u64, size: u64) -> TransportError {
    let text = format!("offset {offset} is beyond the end of the file ({size} bytes)");
    TransportError::Sftp { op, path: path.to_owned(), kind: SftpErrorKind::Failure(text) }
}

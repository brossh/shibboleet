//! The content of files as a stream, for copies from one server to another: nothing is kept
//! on this computer, and only a few blocks at a time are in memory.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::{StreamExt, TryStreamExt};
use remotefs::fs::{ReadOptions, WriteOptions};
use remotefs::RemoteErrorType;
use ssh_transport::bulk::Stream;
use ssh_transport::RemoteStat;
use tokio::sync::mpsc;
use tokio_util::bytes::Bytes;
use tokio_util::compat::TokioAsyncWriteCompatExt;

use super::RemoteFilesystem;

const BLOCK: usize = 256 * 1024;
/// Blocks that wait in memory for the slower one of two servers.
const AHEAD: usize = 32;
/// A server that says nothing for so long is gone.
pub(super) const PATIENCE: Duration = Duration::from_secs(60);
/// What a server may need to put a large file together that has arrived.
const LAST_WORD: Duration = Duration::from_secs(10 * 60);
const TICK: Duration = Duration::from_millis(100);

type Give = mpsc::Sender<io::Result<Bytes>>;

/// Of what kind an error is, for whoever has to decide what comes next.
#[derive(Debug)]
pub(crate) enum StoreError {
    /// The content did not come as announced: the source is another file by now.
    Source(io::Error),
    Target(String),
}

fn text(error: impl std::fmt::Display) -> String { error.to_string() }

/// Tells the queue that another try can help.
pub(super) fn lost(error: impl std::fmt::Display) -> String { format!("connection problem: {error}") }

fn remote(error: &remotefs::RemoteError) -> String {
    if matches!(error.kind(), RemoteErrorType::ConnectionError | RemoteErrorType::NotConnected) { lost(error) } else { text(error) }
}

impl RemoteFilesystem {
    /// What has this name, or `None`.
    pub(crate) async fn find(&self, path: &str) -> Result<Option<RemoteStat>, String> {
        let Ok(fs) = self.fs() else { return Err("an FTP server has a client of its own".into()) };
        match fs.stat(Path::new(path)).await {
            Ok(file) => Ok(Some(super::entry(file).stat)),
            Err(error) if error.kind() == RemoteErrorType::NoSuchFileOrDirectory => Ok(None),
            Err(error) => Err(remote(&error)),
        }
    }

    /// Whether a file that broke off can be continued.
    pub(crate) fn can_go_on(&self) -> bool { cfg!(windows) && matches!(self, Self::Smb(..)) }

    /// Whether a new file is seen under its name only when it is whole. Such a server also
    /// knows no renaming.
    pub(crate) fn is_atomic(&self) -> bool { matches!(self, Self::Other(_)) }

    /// Whether names have to be such that Windows can store them.
    pub(crate) fn has_windows_names(&self) -> bool { matches!(self, Self::Smb(..)) }

    pub(crate) async fn free_space(&self, folder: &str) -> Option<u64> {
        #[cfg(all(windows, feature = "smb"))]
        if let Self::Smb(_, native) = self {
            let (native, folder) = (native.clone(), folder.to_owned());
            return tokio::task::spawn_blocking(move || {
                let path = native.path(&folder).ok()?;
                platform::fs::free_space(path.ancestors().find(|path| path.is_dir())?)
            }).await.ok()?;
        }
        let _ = folder;
        None
    }

    /// The content of a file from the byte `from` on.
    pub(crate) fn stream(self: &Arc<Self>, path: String, from: u64) -> Stream {
        let (give, stream) = mpsc::channel(AHEAD);
        let fs = self.clone();
        tokio::spawn(async move {
            let ended = tokio::select! { ended = fs.read_into(&path, from, &give) => ended, () = give.closed() => return };
            if let Err(error) = ended { let _ = give.send(Err(io::Error::other(error))).await; }
        });
        stream
    }

    async fn read_into(&self, path: &str, from: u64, give: &Give) -> Result<(), String> {
        #[cfg(all(windows, feature = "smb"))]
        if let Self::Smb(_, native) = self {
            let (native, path, give) = (native.clone(), path.to_owned(), give.clone());
            return tokio::task::spawn_blocking(move || {
                use std::io::{Read, Seek};
                let mut file = std::fs::File::open(native.path(&path)?).map_err(|error| share(&error))?;
                file.seek(io::SeekFrom::Start(from)).map_err(|error| share(&error))?;
                loop {
                    let mut block = Vec::with_capacity(4 * BLOCK);
                    if file.by_ref().take(4 * BLOCK as u64).read_to_end(&mut block).map_err(|error| share(&error))? == 0 { return Ok(()); }
                    if give.blocking_send(Ok(block.into())).is_err() { return Ok(()); }
                }
            }).await.map_err(text)?;
        }
        if let Self::Webdav(_, dav) = self { return dav.read_into(path, from, give).await; }
        let Ok(fs) = self.fs() else { return Err("an FTP server has a client of its own".into()) };
        let (into, mut out) = tokio::io::duplex(4 * BLOCK);
        let read = async move {
            let mut into = into.compat_write();
            fs.read_file(Path::new(path), &ReadOptions::default().offset(from), &mut into).await.map(|_| ()).map_err(|error| remote(&error))
        };
        let hand_on = async {
            loop {
                let mut block = tokio_util::bytes::BytesMut::with_capacity(BLOCK);
                if tokio::io::AsyncReadExt::read_buf(&mut out, &mut block).await.map_err(text)? == 0 { return Ok(()); }
                if give.send(Ok(block.freeze())).await.is_err() { return Ok(()); }
            }
        };
        tokio::try_join!(read, hand_on).map(|_| ())
    }

    /// Write `content` into the file `path` from the byte `from` on, up to `size`. `progress`
    /// hears how much was handed over.
    pub(crate) async fn store(&self, path: &str, from: u64, size: u64, content: Stream, progress: &mut (dyn FnMut(u64) + Send)) -> Result<(), StoreError> {
        let (feed, content) = Feed::new(content, from, size);
        let work = async {
            #[cfg(all(windows, feature = "smb"))]
            if let Self::Smb(_, native) = self { return write_share(native.clone(), path.to_owned(), from, size, content).await; }
            if from > 0 { return Err("this server cannot go on with a file".into()); }
            if let Self::Webdav(_, dav) = self { return dav.put(path, size, content).await; }
            let Ok(fs) = self.fs() else { return Err("an FTP server has a client of its own".into()) };
            let mut content = Box::pin(content).into_async_read();
            fs.write_file(Path::new(path), &WriteOptions::default().size_hint(size), &mut content).await.map(|_| ()).map_err(|error| remote(&error))
        };
        tokio::pin!(work);
        let (mut told, mut moved) = (from, Instant::now());
        let result = loop {
            tokio::select! {
                result = &mut work => break result,
                () = tokio::time::sleep(TICK) => {
                    let now = feed.at.load(Ordering::Relaxed);
                    if now != told { (told, moved) = (now, Instant::now()); progress(now); }
                    if moved.elapsed() > if now < size { 2 * PATIENCE } else { LAST_WORD } { break Err(lost("the server does not answer any more")); }
                }
            }
        };
        // Whatever the server says about half a file, this is the reason.
        if let Some(error) = feed.failed.lock().unwrap_or_else(|e| e.into_inner()).take() { return Err(StoreError::Source(error)); }
        result.map_err(StoreError::Target)?;
        if feed.at.load(Ordering::Relaxed) != size { return Err(StoreError::Target("the server did not take the whole file".into())); }
        progress(size);
        Ok(())
    }

    /// Give a finished file its name. False if something has the name and may not be replaced.
    pub(crate) async fn put_in_place(&self, part: &str, target: &str, replace: bool) -> Result<bool, String> {
        let named = match self {
            #[cfg(feature = "smb")]
            Self::Smb(_, native) => native.rename(part, target, replace).await,
            Self::Webdav(_, dav) => dav.transfer(part, target, false, false, replace).await.map_err(text),
            _ => Err("this server cannot rename files".into()),
        };
        match named {
            Ok(()) => Ok(true),
            Err(_) if !replace && matches!(self.find(target).await, Ok(Some(_))) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Give a file on a share its date. The others set the date themselves.
    pub(crate) async fn set_modified(&self, path: &str, seconds: Option<u64>) {
        #[cfg(all(windows, feature = "smb"))]
        if let (Self::Smb(_, native), Some(seconds)) = (self, seconds) {
            let (native, path) = (native.clone(), path.to_owned());
            let _ = tokio::task::spawn_blocking(move || {
                let file = std::fs::File::options().write(true).open(native.path(&path).ok()?).ok()?;
                file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds)).ok()
            }).await;
        }
        #[cfg(not(all(windows, feature = "smb")))]
        let _ = (path, seconds);
    }
}

/// Windows has many words for a line to a network drive that broke.
#[cfg(all(windows, feature = "smb"))]
pub(crate) fn is_lost(error: &io::Error) -> bool {
    const LOST: [i32; 9] = [51, 53, 55, 59, 64, 121, 1231, 1232, 1236];
    error.raw_os_error().is_some_and(|code| LOST.contains(&code))
}

/// An error of the network drive.
#[cfg(all(windows, feature = "smb"))]
fn share(error: &io::Error) -> String { if is_lost(error) { lost(error) } else { text(error) } }

#[cfg(all(windows, feature = "smb"))]
async fn write_share(native: Arc<crate::smb_transfer::SmbNative>, path: String, from: u64, size: u64, content: impl futures::Stream<Item = io::Result<Bytes>>) -> Result<(), String> {
    // Whoever drops this work ends the thread as well, because nothing comes any more.
    let (give, mut blocks) = mpsc::channel::<Bytes>(4);
    let writer = tokio::task::spawn_blocking(move || {
        use std::io::{Seek, Write};
        let mut options = std::fs::File::options();
        // A new partial file has a name that nothing else uses.
        if from > 0 { options.write(true); } else { options.write(true).create_new(true); }
        let mut file = options.open(native.path(&path)?).map_err(|error| share(&error))?;
        if from > 0 { file.set_len(from).and_then(|()| file.seek(io::SeekFrom::Start(from))).map_err(|error| share(&error))?; }
        let mut at = from;
        while let Some(block) = blocks.blocking_recv() {
            file.write_all(&block).map_err(|error| share(&error))?;
            at += block.len() as u64;
        }
        if at == size { file.sync_all().map_err(|error| share(&error))?; }
        Ok::<_, String>(at)
    });
    let mut content = std::pin::pin!(content);
    while let Some(block) = content.next().await {
        // A writer that is gone has left its error.
        let Ok(block) = block else { break };
        if give.send(block).await.is_err() { break; }
    }
    drop(give);
    writer.await.map_err(text)?.map(|_| ())
}

/// Watches the content on its way: how much has gone, and why it stopped.
struct Feed {
    at: AtomicU64,
    failed: Mutex<Option<io::Error>>,
}

impl Feed {
    fn new(content: Stream, from: u64, size: u64) -> (Arc<Self>, impl futures::Stream<Item = io::Result<Bytes>> + Send + 'static) {
        let feed = Arc::new(Self { at: AtomicU64::new(from), failed: Mutex::default() });
        let theirs = feed.clone();
        let blocks = futures::stream::unfold((content, false), move |(mut content, ended)| {
            let feed = theirs.clone();
            async move {
                let left = size - feed.at.load(Ordering::Relaxed);
                if ended || left == 0 { return None; }
                let error = match content.recv().await {
                    Some(Ok(mut block)) => {
                        block.truncate(usize::try_from(left).unwrap_or(usize::MAX));
                        feed.at.fetch_add(block.len() as u64, Ordering::Relaxed);
                        return Some((Ok(block), (content, false)));
                    }
                    Some(Err(error)) => error,
                    None => io::Error::new(io::ErrorKind::UnexpectedEof, "the file became shorter while it was copied"),
                };
                let told = io::Error::new(error.kind(), error.to_string());
                *feed.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(error);
                Some((Err(told), (content, true)))
            }
        });
        (feed, blocks)
    }
}

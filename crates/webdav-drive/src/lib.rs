//! An SFTP folder as a Windows drive letter, without installing a driver.
//!
//! A small WebDAV server on 127.0.0.1 answers from an [`SftpClient`], and the
//! WebClient service that is part of Windows connects it as a drive.
//!
//! The address contains a random secret and is only as private as that secret:
//! it is never logged here, and [`Drive::address`] should not be either. Other
//! users of the computer cannot get in. Programs of the same user can use the
//! drive letter like any other drive while it is connected.
//!
//! Things to know about the drive:
//! - Windows refuses files above [`size_limit`], 50 MB unless changed, and
//!   folders whose listing is above about 1 MB (some thousand files).
//! - Windows downloads a file completely when it is opened and uploads it
//!   completely when it is closed; it keeps copies in a cache of its own. A
//!   program may not notice a failed upload, see [`Drive::unsaved`].
//! - Names that Windows cannot show are left out, see [`Drive::skipped`].
//! - Links are followed. Deleting a linked folder in Explorer deletes what is
//!   in it, because Explorer empties a folder before it removes it.
//! - Saving replaces a file by a new one with the same permissions, so it then
//!   belongs to the signed-in SSH user.

mod fs;
mod names;
mod server;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;

use std::net::{Ipv4Addr, TcpListener};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ssh_transport::sftp::SftpClient;
use ssh_transport::{SftpErrorKind, TransportError};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The local WebDAV server could not start: {0}.")]
    Listen(std::io::Error),
    #[error("The folder does not exist on the server.")]
    NoFolder,
    #[error("The folder on the server cannot be opened: {0}.")]
    Folder(TransportError),
    #[error("The server did not answer in time.")]
    Timeout,
    #[error("The drive was already disconnected.")]
    Stopped,
    #[error("The folder is already connected as drive {0}:.")]
    AlreadyMapped(char),
    #[error("Drive letter {0}: is not free.")]
    LetterInUse(char),
    #[error("There is no free drive letter.")]
    NoFreeLetter,
    #[error("The Windows service WebClient is disabled. Drive letters need it.")]
    ServiceDisabled,
    #[error("The Windows service WebClient is not installed. Drive letters need it.")]
    ServiceMissing,
    #[error("Drive letters are only available on Windows.")]
    NotWindows,
    #[error("Windows could not connect the drive: {}.", reason(*.0))]
    Windows(u32),
    #[error("Windows could not disconnect drive {0}: {reason}.", reason = reason(*.1))]
    Unmap(char, u32),
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(windows)]
use windows::reason;
#[cfg(not(windows))]
fn reason(code: u32) -> String {
    format!("error {code}")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn random_hex<const BYTES: usize>() -> std::io::Result<String> {
    let mut bytes = [0u8; BYTES];
    platform::random(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Whether drive letters can work here: an error says that the WebClient
/// service is missing or disabled. Only reads the registry.
pub fn available() -> Result<()> {
    #[cfg(windows)]
    return windows::available();
    #[cfg(not(windows))]
    Err(Error::NotWindows)
}

/// The largest file, in bytes, that Windows opens on a WebDAV drive. `None`
/// when there is no WebClient service. Only reads the registry.
pub fn size_limit() -> Option<u64> {
    #[cfg(windows)]
    return windows::size_limit();
    #[cfg(not(windows))]
    None
}

/// A folder on the server, offered on 127.0.0.1 until stopped or dropped.
pub struct Drive {
    port: u16,
    secret: String,
    runtime: Handle,
    fs: fs::SftpFs,
    letter: Mutex<Option<char>>,
    /// Held while Windows connects or disconnects, one at a time.
    working: Mutex<()>,
    /// Tells the server to end; `None` once it was told.
    stop: Mutex<Option<oneshot::Sender<()>>>,
    ended: Mutex<mpsc::Receiver<()>>,
    gate: Arc<server::Gate>,
}

impl std::fmt::Debug for Drive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drive").field("letter", &self.letter()).finish_non_exhaustive()
    }
}

impl Drive {
    /// Offer the folder `root` of the server. An empty `root` is the folder the
    /// server starts in. With `read_only` every change is refused here, whatever
    /// the client tries. Does not block.
    pub fn start(client: Arc<SftpClient>, root: String, read_only: bool, runtime: Handle) -> Result<Drive> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(Error::Listen)?;
        listener.set_nonblocking(true).map_err(Error::Listen)?;
        let port = listener.local_addr().map_err(Error::Listen)?.port();
        let secret = random_hex::<32>().map_err(Error::Listen)?;
        let fs = fs::SftpFs::new(client, root, read_only, runtime.clone());
        let gate = Arc::new(server::Gate::new(port, secret.clone(), read_only, fs.clone()));
        let (stop, stopped) = oneshot::channel();
        let (end, ended) = mpsc::channel();
        let server = gate.clone();
        runtime.spawn(async move {
            server::run(listener, server, stopped).await;
            let _ = end.send(());
        });
        Ok(Drive {
            port,
            secret,
            runtime,
            fs,
            letter: Mutex::new(None),
            working: Mutex::new(()),
            stop: Mutex::new(Some(stop)),
            ended: Mutex::new(ended),
            gate,
        })
    }

    /// The address for another WebDAV program. Whoever knows it can use the
    /// folder: show it only when asked, and never log it.
    pub fn address(&self) -> String {
        format!("http://{}:{}/{}/", Ipv4Addr::LOCALHOST, self.port, self.secret)
    }

    /// The drive letter, once [`map`](Self::map) gave one. Does not block.
    pub fn letter(&self) -> Option<char> {
        *lock(&self.letter)
    }

    /// How many files and folders were left out of the folders seen so far:
    /// names Windows cannot show, broken links, pipes and devices.
    pub fn skipped(&self) -> usize {
        self.fs.skipped()
    }

    /// The files, relative to the folder, whose last upload failed. Windows
    /// uploads when a program closes a file, and most programs do not look
    /// whether that worked, so a window should show this list.
    pub fn unsaved(&self) -> Vec<String> {
        self.gate.unsaved()
    }

    /// Connect the folder as `letter`, or as a free letter, until sign-out.
    ///
    /// **Blocks** for up to half a minute while Windows starts its service and
    /// asks the server. Call it on a thread of its own: neither on the UI thread
    /// nor inside the async runtime that serves the folder.
    pub fn map(&self, letter: Option<char>) -> Result<char> {
        let _working = lock(&self.working);
        if let Some(mapped) = self.letter() {
            return Err(Error::AlreadyMapped(mapped));
        }
        if lock(&self.stop).is_none() {
            return Err(Error::Stopped);
        }
        available()?;
        self.check_root()?;
        let letter = self.connect(letter)?;
        *lock(&self.letter) = Some(letter);
        Ok(letter)
    }

    fn check_root(&self) -> Result<()> {
        let (send, answer) = mpsc::channel();
        let fs = self.fs.clone();
        self.runtime.spawn(async move { send.send(fs.root_is_folder().await) });
        match answer.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false) | Err(TransportError::Sftp { kind: SftpErrorKind::NotFound, .. })) => Err(Error::NoFolder),
            Ok(Err(error)) => Err(Error::Folder(error)),
            Err(_) => Err(Error::Timeout),
        }
    }

    #[cfg(windows)]
    fn share(&self) -> String {
        // The secret is the share itself. Under `DavWWWRoot` Windows would first
        // open the server's top folder, which nobody may see.
        format!("\\\\{}@{}\\{}", Ipv4Addr::LOCALHOST, self.port, self.secret)
    }

    #[cfg(windows)]
    fn connect(&self, letter: Option<char>) -> Result<char> {
        windows::map(&self.share(), letter)
    }

    #[cfg(not(windows))]
    fn connect(&self, _: Option<char>) -> Result<char> {
        Err(Error::NotWindows)
    }

    /// Disconnect the drive letter and close the server; the second call does
    /// nothing. Uploads that are still running are broken off, and their
    /// unfinished files removed. The server is closed even after an error.
    ///
    /// **Blocks** like [`map`](Self::map), and so does dropping a `Drive` that
    /// was not stopped.
    pub fn stop(&self) -> Result<()> {
        // First the letter: Windows may still have something to write.
        let _working = lock(&self.working);
        #[cfg(windows)]
        let result = match self.letter() {
            Some(letter) => windows::unmap(&self.share(), letter),
            None => Ok(()),
        };
        #[cfg(not(windows))]
        let result = Ok(());
        if result.is_ok() {
            *lock(&self.letter) = None;
        }
        if let Some(stop) = lock(&self.stop).take() {
            let _ = stop.send(());
            // A thread of the runtime must not wait for the runtime.
            if Handle::try_current().is_err() {
                let _ = lock(&self.ended).recv_timeout(Duration::from_secs(5));
            }
        }
        result
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

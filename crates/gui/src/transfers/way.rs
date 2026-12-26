//! The way files of a connection take, over SSH or over FTP. The queue and the folders in
//! it work the same with both.

use std::sync::Arc;

use ftp_client::{FtpClient, FtpError, Kind};
use ssh_transport::bulk::{Demand, Lane, Lanes, SMALL};
use ssh_transport::SftpClient;

use super::copy::{discard, Copied, FileCopy, NotePart, OneFile, Part, Progress, Source};
use super::ftp::{self, words, FtpCopy};
use super::net::NetCopy;
use super::Direction;
use crate::remote_fs::RemoteFilesystem;
use crate::mirror::{walk_remote, Folders, Found, Node, Unread, Walk};

/// Files up to this size do not wait for their turn over FTP: each one needs a connection
/// of its own anyway, and there are only so many of those.
const SMALL_FOR_FTP: u64 = 16 * 1024 * 1024;

#[derive(Clone)]
pub(super) enum Way {
    Ssh(Lanes),
    Ftp(FtpClient),
    /// WebDAV, S3 or a Windows share. Only copies from one server to another go this way.
    Net(Arc<RemoteFilesystem>),
}

/// An open channel for questions about files.
pub(super) enum Channel {
    Ssh(Arc<Lane>),
    Ftp(FtpClient),
    Net(Arc<RemoteFilesystem>),
}

impl Way {
    pub async fn channel(&self, upload: bool) -> Result<Channel, String> {
        Ok(match self {
            Self::Ssh(lanes) => Channel::Ssh(lanes.lane(upload).await.map_err(|e| e.to_string())?),
            Self::Ftp(client) => Channel::Ftp(client.clone()),
            Self::Net(fs) => Channel::Net(fs.clone()),
        })
    }

    /// `done` is how much of `part` was reported as copied before.
    pub async fn copy(&self, file: OneFile<'_>, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        match self {
            Self::Ssh(lanes) => FileCopy { lanes, file }.run(part, done, note, progress).await,
            Self::Ftp(client) => FtpCopy { client, file }.run(part, done, note, progress).await,
            Self::Net(fs) => NetCopy { fs, file }.run(part, done, note, progress).await,
        }
    }

    /// Whether many files of this size go at the same time.
    pub fn is_small(&self, size: u64) -> bool {
        size <= match self { Self::Ssh(_) | Self::Net(_) => SMALL, Self::Ftp(_) => SMALL_FOR_FTP }
    }

    /// How many of them, if the server lets so many be open. Over SSH each of them only
    /// waits for the line, so together they take hardly longer than one.
    pub fn small_at_once(&self) -> usize { match self { Self::Ssh(_) => 256, Self::Ftp(_) => 32, Self::Net(_) => 12 } }

    /// Tell how much is still to come, so that enough connections are opened for it.
    pub fn demand(&self, upload: bool, bytes: u64, at_once: usize) -> Option<Arc<Demand>> {
        match self {
            Self::Ssh(lanes) => Some(lanes.demand(upload, bytes, at_once)),
            Self::Ftp(_) | Self::Net(_) => None,
        }
    }

    /// Whether names have to be such that Windows can store them.
    pub fn has_windows_names(&self) -> bool { matches!(self, Self::Net(fs) if fs.has_windows_names()) }

    /// Another file has arrived.
    pub fn finished(&self) { if let Self::Ssh(lanes) = self { lanes.finished(); } }
}

impl Channel {
    pub async fn is_folder(&self, path: &str) -> Result<bool, String> {
        match self {
            Self::Ssh(lane) => lane.sftp().stat(path).await.map(|stat| stat.is_dir()).map_err(|e| e.to_string()),
            Self::Ftp(client) => client.stat(path).await.map(|entry| entry.kind == Kind::Directory).map_err(words),
            Self::Net(fs) => Ok(fs.find(path).await?.is_some_and(|stat| stat.is_dir())),
        }
    }

    pub async fn walk(&self, root: &str) -> Result<Walk, String> {
        match self {
            Self::Ssh(lane) => walk_remote(lane.sftp(), root).await,
            Self::Ftp(client) => walk_remote(client, root).await,
            Self::Net(fs) => walk_remote(fs.as_ref(), root).await,
        }
    }

    /// `None`: the server does not tell.
    pub async fn free_space(&self, folder: &str) -> Option<u64> {
        let lane = match self {
            Self::Ssh(lane) => lane,
            Self::Ftp(_) => return None,
            Self::Net(fs) => return fs.free_space(folder).await,
        };
        match lane.sftp().free_space(folder).await {
            // The folder itself may not be there yet.
            None => lane.sftp().free_space(&ssh_transport::sftp::parent_remote(folder)).await,
            free => free,
        }
    }

    pub async fn make_folder(&self, path: String) -> Result<(), String> {
        match self {
            Self::Ssh(lane) => {
                let Err(error) = lane.sftp().create_dir(&path).await else { return Ok(()); };
                // SFTP has no error of its own for a folder that is there already.
                if lane.sftp().stat(&path).await.is_ok_and(|stat| stat.is_dir()) { Ok(()) } else { Err(error.to_string()) }
            }
            Self::Ftp(client) => client.make_dir(&path).await.map_err(words),
            Self::Net(fs) => {
                let Err(error) = fs.create_dir(&path).await else { return Ok(()) };
                if matches!(fs.find(&path).await, Ok(Some(there)) if there.is_dir()) { Ok(()) } else { Err(error.to_string()) }
            }
        }
    }

    /// Delete a partial file nobody needs any more. Those on this computer need no channel.
    pub async fn discard(channel: Option<&Self>, direction: Direction, part: &Part, source: Option<Source<'_>>) {
        match channel {
            None => discard(None, direction, part, source).await,
            Some(Self::Ssh(lane)) => discard(Some(lane.sftp()), direction, part, source).await,
            Some(Self::Ftp(client)) => ftp::discard(client, direction, part, source).await,
            Some(Self::Net(fs)) => super::net::discard(fs, part).await,
        }
    }
}

impl Folders for SftpClient {
    async fn read(&self, folder: &str) -> Result<Vec<Found>, Unread> {
        use ssh_transport::{EntryKind, SftpErrorKind, TransportError};
        match self.list_dir(folder).await {
            Ok(entries) => Ok(entries.into_iter().map(|entry| {
                let mtime = entry.stat.modified.map(u64::from);
                (entry.name, match entry.stat.kind {
                    EntryKind::Directory => Some(Node { dir: true, size: 0, mtime }),
                    EntryKind::File => Some(Node { dir: false, size: entry.stat.size, mtime }),
                    _ => None,
                })
            }).collect()),
            Err(error) => Err(match error {
                TransportError::Sftp { kind: SftpErrorKind::NotFound, .. } => Unread::Missing,
                TransportError::Sftp { kind: SftpErrorKind::PermissionDenied, .. } => Unread::Closed(error.to_string()),
                error => Unread::Failed(error.to_string()),
            }),
        }
    }

    async fn is_there(&self, path: &str) -> Result<bool, String> { self.exists(path).await.map_err(|e| e.to_string()) }
}

impl Folders for FtpClient {
    async fn read(&self, folder: &str) -> Result<Vec<Found>, Unread> {
        match self.list(folder).await {
            Ok(entries) => Ok(entries.into_iter().map(|entry| {
                let mtime = entry.modified.and_then(|time| u64::try_from(time).ok());
                (entry.name, match entry.kind {
                    Kind::Directory => Some(Node { dir: true, size: 0, mtime }),
                    Kind::File => Some(Node { dir: false, size: entry.size.unwrap_or(0), mtime }),
                    _ => None,
                })
            }).collect()),
            Err(FtpError::NotFound(_)) => Err(Unread::Missing),
            // Every server has words of its own for a folder that is not there.
            Err(error) if error.is_refusal() => match Folders::is_there(self, folder).await {
                Ok(true) => Err(Unread::Closed(words(error))),
                Ok(false) => Err(Unread::Missing),
                Err(error) => Err(Unread::Failed(error)),
            },
            Err(error) => Err(Unread::Failed(words(error))),
        }
    }

    async fn is_there(&self, path: &str) -> Result<bool, String> {
        match self.stat(path).await {
            Ok(_) => Ok(true),
            Err(FtpError::NotFound(_)) => Ok(false),
            Err(error) => Err(words(error)),
        }
    }
}

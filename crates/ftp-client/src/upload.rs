//! Uploads. One file goes over one connection, because no server puts the parts
//! of a file together; many files go over many connections.

use std::fs::File;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::connection::{Connection, Data};
use crate::download::Progress;
use crate::error::{FtpError, Result};
use crate::listing::Kind;
use crate::pool::{Class, Pool};

const BLOCK: usize = 256 * 1024;
/// So many blocks are read ahead, while the server still makes up its mind.
const AHEAD: usize = 4;
const TICK: Duration = Duration::from_millis(50);

/// Reads without a place of its own in the file, so that two readers of one
/// file do not disturb each other.
#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], at: u64) -> io::Result<usize> { std::os::windows::fs::FileExt::seek_read(file, buffer, at) }
#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], at: u64) -> io::Result<usize> { std::os::unix::fs::FileExt::read_at(file, buffer, at) }

/// The content of a file in order. An error ends it, and so does the end of the file.
pub type Stream = mpsc::Receiver<io::Result<Bytes>>;

/// What an upload sends.
#[derive(Clone)]
pub enum Content {
    File(Arc<File>),
    /// Gives the content from this byte on. It is asked again if the server wants another start.
    Stream(Arc<dyn Fn(u64) -> Stream + Send + Sync>),
}

impl From<File> for Content { fn from(file: File) -> Self { Self::File(Arc::new(file)) } }

fn too_short() -> io::Error { io::Error::new(io::ErrorKind::UnexpectedEof, "the file became shorter while it was read") }

fn read_block(file: &File, at: u64, wanted: usize) -> io::Result<Vec<u8>> {
    let mut block = vec![0; wanted];
    let mut have = 0;
    while have < wanted {
        match read_at(file, &mut block[have..], at + have as u64) {
            Ok(0) => return Err(too_short()),
            Ok(count) => have += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(block)
}

/// Reads the file from `from` to `size` in a thread of its own.
fn blocks(content: &Content, from: u64, size: u64) -> Stream {
    let file = match content {
        Content::File(file) => file.clone(),
        Content::Stream(start) => return start(from),
    };
    let (sender, receiver) = mpsc::channel(AHEAD);
    tokio::task::spawn_blocking(move || {
        let mut at = from;
        while at < size {
            let block = read_block(&file, at, usize::try_from(size - at).unwrap_or(BLOCK).min(BLOCK));
            at += BLOCK as u64;
            let failed = block.is_err();
            if sender.blocking_send(block.map(Bytes::from)).is_err() || failed { return; }
        }
    });
    receiver
}

pub(crate) struct Upload<'a> {
    content: Content,
    size: u64,
    path: &'a str,
    progress: Progress<'a>,
    /// It goes on here.
    pub from: u64,
    /// When the file was changed, for the server.
    pub modified: Option<i64>,
    /// Only if nothing has this name.
    pub new: bool,
    /// Up to here TCP has taken the file.
    at: u64,
    /// The server has begun to take it.
    begun: bool,
    /// The first try broke off before anything was sent.
    again: bool,
}

impl<'a> Upload<'a> {
    pub fn new(content: impl Into<Content>, size: u64, path: &'a str, progress: Progress<'a>) -> Self {
        Self { content: content.into(), size, path, progress, from: 0, modified: None, new: false, at: 0, begun: false, again: false }
    }

    pub async fn run(mut self, pool: &Arc<Pool>) -> Result<u64> {
        self.from = self.from.min(self.size);
        loop {
            let mut lease = pool.lease(Class::Transfer).await?;
            self.at = 0;
            match self.send(lease.connection()).await {
                // The connection had died while it was idle, or the server had no use for the data connection.
                Err(error) if !self.again && ((error.is_lost() && self.at == 0) || error.is_without_data()) => self.again = true,
                Err(error) => return Err(error),
                Ok(()) => {
                    if let Some(modified) = self.modified { lease.connection().set_modified_behind(self.path, modified).await; }
                    return Ok(self.size);
                }
            }
        }
    }

    /// Sends the file only if nothing has its name. FTP has no command for that, so the
    /// server is asked right before; what comes in between is a matter of a moment.
    async fn send_new(&mut self, connection: &mut Connection) -> Result<()> {
        let (features, store) = (connection.server().features(), format!("STOR {}", self.path));
        let question = if features.mlst { Some("MLST") } else if features.size { Some("SIZE") } else { None };
        if let Some(question) = question.filter(|_| !self.again) {
            // Together with what a transfer needs anyway, which costs no time.
            let mut before = vec![format!("{question} {}", self.path)];
            before.extend(connection.place(0));
            match self.copy(connection, before, &store, 0).await {
                Err(FtpError::Unsupported(_)) if !self.begun => {}
                result => return result,
            }
        }
        match connection.stat(self.path).await {
            // The first try may have come so far that there is an empty file.
            Ok(there) if self.again && there.kind == Kind::File && there.size == Some(0) => {}
            Ok(_) => return Err(FtpError::Exists(self.path.into())),
            Err(FtpError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
        let place = connection.place(0);
        self.copy(connection, place, &store, 0).await
    }

    async fn send(&mut self, connection: &mut Connection) -> Result<()> {
        if self.new { return self.send_new(connection).await; }
        let mut start = self.from;
        if start > 0 {
            // What was handed over before has not necessarily arrived.
            let there = match connection.stat(self.path).await {
                Ok(entry) => entry.size.unwrap_or(0),
                Err(FtpError::NotFound(_)) => 0,
                Err(error) => return Err(error),
            };
            if there == self.size && start == self.size { return Ok(()); }
            start = if there > self.size { 0 } else { start.min(there) };
            if start > 0 && self.go_on(connection, start, there).await? { return Ok(()); }
        }
        let place = connection.place(0);
        self.copy(connection, place, &format!("STOR {}", self.path), 0).await
    }

    /// Adds what is missing behind `start`. `false`: it has to be sent from the beginning.
    async fn go_on(&mut self, connection: &mut Connection, start: u64, there: u64) -> Result<bool> {
        let server = connection.server().clone();
        for command in ["STOR", "APPE"] {
            let append = command == "APPE";
            if if append { there != start } else { server.learned().no_rest_for_uploads } { continue; }
            let place = connection.place(if append { 0 } else { start });
            match self.copy(connection, place, &format!("{command} {}", self.path), start).await {
                // This server adds nothing to a file.
                Err(error) if !self.begun && error.is_refusal() => {}
                result => {
                    result?;
                    let whole = connection.size(self.path).await?.is_none_or(|size| size == self.size);
                    // Some servers say yes and begin at the front nevertheless. What was there
                    // is gone then, and there is nothing to add to.
                    if !whole && !append { server.learn(|learned| learned.no_rest_for_uploads = true); }
                    return Ok(whole);
                }
            }
            if !append { server.learn(|learned| learned.no_rest_for_uploads = true); }
        }
        Ok(false)
    }

    async fn copy(&mut self, connection: &mut Connection, before: Vec<String>, command: &str, start: u64) -> Result<()> {
        (self.at, self.begun) = (0, false);
        let blocks = blocks(&self.content, start, self.size);
        let mut data = connection.begin(before, command).await?;
        let result = self.push(connection, &mut data, blocks, start).await;
        self.begun = data.is_announced();
        result
    }

    /// Hands over everything from `start` on.
    async fn push(&mut self, connection: &mut Connection, data: &mut Data, mut blocks: Stream, start: u64) -> Result<()> {
        self.at = start;
        let mut told = Instant::now();
        if start != self.from { (self.progress)(start); }
        while let Some(block) = blocks.recv().await {
            let (at, progress) = (&mut self.at, self.progress);
            let mut block = block?;
            // A source that grows meanwhile must not make the copy longer than it should be.
            block.truncate(usize::try_from(self.size - *at).unwrap_or(usize::MAX));
            connection.send(data, &block, &mut |count| {
                *at += count as u64;
                if told.elapsed() >= TICK {
                    progress(*at);
                    told = Instant::now();
                }
            }).await?;
        }
        if self.at < self.size { return Err(too_short().into()); }
        (self.progress)(self.at);
        connection.finish_upload(data, self.at - start).await
    }
}

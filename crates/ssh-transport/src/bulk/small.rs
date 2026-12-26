//! Whole small files. Over a long line it is the number of round trips that counts, not
//! the bytes: two for a file that is fetched, two for one that is stored, and as many
//! files at once as the server lets be open.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use lftp_sftp_codec as codec;
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::Instant;

use super::{Lane, Lanes, PATIENCE};
use crate::error::{Result, SftpErrorKind, TransportError};
use crate::sftp::{modified_attrs, Mode, RemoteStat};
use crate::sftp_v6::Handle;

/// Files up to this size are copied in one go.
pub const SMALL: u64 = 1024 * 1024;
/// What a file takes of a channel's amount at least, however short it is.
const LEAST: usize = 16 * 1024;

/// The right to have one more file open on a channel.
pub struct Place {
    pub lane: Arc<Lane>,
    lanes: Lanes,
    permit: Option<OwnedSemaphorePermit>,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.permit = None;
        self.lanes.place_is_free();
    }
}

/// What to write.
#[derive(Debug, Clone, Copy)]
pub struct Store<'a> {
    pub path: &'a str,
    pub mode: Mode,
    /// For a new file: who may read it, from the first moment on.
    pub permissions: Option<u32>,
    pub modified: Option<u32>,
}

/// What became of a [`Store`].
#[derive(Debug)]
pub enum Stored {
    /// It is all there, and this is what it is like.
    Whole(RemoteStat),
    /// The server did not open it, so nothing was changed.
    Refused(TransportError),
}

impl Lanes {
    /// A channel for one small file. Waits while as many files are open as the server allows.
    pub async fn place(&self, up: bool) -> Result<Place> {
        // One has to be there first.
        self.lane(up).await?;
        loop {
            let freed = self.wait_for_place();
            tokio::pin!(freed);
            freed.as_mut().enable();
            let lanes = self.all();
            if lanes.is_empty() {
                self.lane(up).await?;
                continue;
            }
            let lane = lanes.into_iter().max_by_key(|lane| lane.places.available_permits());
            if let Some((lane, permit)) = lane.and_then(|lane| lane.places.clone().try_acquire_owned().ok().map(|permit| (lane, permit))) {
                return Ok(Place { lane, lanes: self.clone(), permit: Some(permit) });
            }
            // A channel may also be gone, or a new one be there.
            let _ = tokio::time::timeout(Duration::from_millis(500), freed).await;
        }
    }

    /// Wait until the server has worked through everything it was asked before now. What a
    /// copy that was broken off has sent goes on for a while: files still appear and grow.
    pub async fn worked_through(&self) {
        let open: Vec<_> = self.every().into_iter().map(|lane| (lane.requests().answered(), lane)).collect();
        for (answered, lane) in open { let _ = lane.patiently(answered).await; }
    }
}

impl Lane {
    /// Wait for answers, but not for ever when nothing at all comes.
    async fn patiently<T>(&self, answers: impl Future<Output = T>) -> std::result::Result<T, SftpErrorKind> {
        tokio::pin!(answers);
        let asked = Instant::now();
        loop {
            tokio::select! {
                biased;
                answer = &mut answers => return Ok(answer),
                () = tokio::time::sleep(Duration::from_secs(1)) => if self.requests().quiet_for().min(asked.elapsed()) >= PATIENCE {
                    self.give_up();
                    return Err(SftpErrorKind::Timeout);
                }
            }
        }
    }

    /// All of a file that is `size` bytes long, and what it is like. `None` if it has
    /// another length by now, or the server gives it only in smaller pieces.
    pub async fn fetch(&self, path: &str, size: u64) -> Result<Option<(Vec<Bytes>, RemoteStat)>> {
        let failed = |kind| TransportError::Sftp { op: "download", path: path.to_owned(), kind };
        let handle = self.sftp().open(path, Mode::Read).await.map_err(|error| error.during("download"))?;
        let requests = self.requests();
        let room = self.down.take((size as usize).max(LEAST)).await;
        let chunk = self.read_chunk();
        let stat = requests.fstat_at(&handle);
        // One more than needed shows that the file does not go on.
        let reads: Vec<_> = (0..=size).step_by(chunk as usize).map(|at| {
            let len = if at >= size { 1 } else { (size - at).min(u64::from(chunk)) as u32 };
            (len, requests.read_at(&handle, at, len))
        }).collect();
        let reads_end = (size % u64::from(chunk) != 0).then(|| requests.read_at(&handle, size, 1));
        drop(requests.close_at(handle));
        let answers = self.patiently(async {
            let stat = stat.await;
            let mut pieces = Vec::with_capacity(reads.len());
            for (len, read) in reads { pieces.push((len, read.await)); }
            let end = match reads_end { Some(read) => Some(read.await), None => None };
            (stat, pieces, end)
        }).await;
        let (stat, mut reads, end) = match answers {
            Ok(answers) => answers,
            Err(kind) => return Err(failed(kind)),
        };
        self.down.done(room, self.distance());
        // The last one is the look behind the end, if it was not a request of its own.
        let end = match end { Some(end) => end, None => reads.pop().map_or(Ok(None), |(_, end)| end) };
        // Without attributes of the open file nobody knows what was read.
        let stat = stat.ok().map(|stat| RemoteStat::from_attrs(&stat, requests.version()));
        let mut pieces = Vec::with_capacity(reads.len());
        let (mut whole, mut at) = (end.map_err(failed)?.is_none(), 0);
        for (len, read) in reads {
            match read.map_err(failed)? {
                Some(piece) if piece.len() == len as usize => pieces.push(piece),
                Some(piece) => {
                    let got = piece.len() as u32;
                    self.gives_less(got, stat.as_ref().is_some_and(|stat| at + u64::from(got) < stat.size));
                    whole = false;
                }
                None => whole = false,
            }
            at += u64::from(len);
        }
        Ok(stat.filter(|_| whole).map(|stat| (pieces, stat)))
    }

    /// Write a whole file, set its time and close it. `Whole` means that the server has
    /// confirmed everything. After an error the file may be there, but not all of it.
    pub async fn store(&self, file: Store<'_>, data: Bytes) -> Result<Stored> {
        let failed = |kind| TransportError::Sftp { op: "upload", path: file.path.to_owned(), kind };
        let size = data.len();
        let room = self.up.take(size.max(LEAST)).await;
        let handle = match self.sftp().open_with(file.path, file.mode, file.permissions).await {
            Ok(handle) => handle,
            Err(error) => {
                let error = error.during("upload");
                return if error.is_temporary() { Err(error) } else { Ok(Stored::Refused(error)) };
            }
        };
        let requests = self.requests();
        let chunk = self.write_chunk() as usize;
        let writes: Vec<_> = (0..size).step_by(chunk).map(|at| requests.write_at(&handle, at as u64, data.slice(at..(at + chunk).min(size)))).collect();
        // The mode in OPEN is cut down by the server's umask.
        let mut attrs = file.modified.map(modified_attrs).unwrap_or_default();
        if let Some(mode) = file.permissions {
            attrs.flags |= codec::ATTR_PERMISSIONS;
            attrs.permissions = mode;
        }
        let set = (attrs.flags != 0).then(|| requests.fsetstat_at(&handle, &attrs));
        let stat = requests.fstat_at(&handle);
        let closed = requests.close_at(handle);
        let answers = self.patiently(async {
            let mut written = Ok(());
            for write in writes { written = written.and(write.await); }
            // Not every server can set them, and the content is what matters.
            if let Some(set) = set { let _ = set.await; }
            (written, stat.await, closed.await)
        }).await;
        match answers {
            Ok((written, stat, closed)) => {
                self.up.done(room, self.distance());
                written.and(closed).map_err(failed)?;
                let stat = RemoteStat::from_attrs(&stat.map_err(failed)?, requests.version());
                if stat.size != size as u64 { return Err(failed(SftpErrorKind::Failure(format!("only {} of {size} bytes arrived", stat.size)))); }
                Ok(Stored::Whole(stat))
            }
            Err(kind) => Err(failed(kind)),
        }
    }

    /// Set the mode bits of an open file, if any are given, and tell what it is like then.
    pub async fn describe(&self, handle: &Handle, permissions: Option<u32>) -> Result<RemoteStat> {
        let requests = self.requests();
        let set = permissions.map(|permissions| {
            requests.fsetstat_at(handle, &codec::Attrs { flags: codec::ATTR_PERMISSIONS, permissions, ..Default::default() })
        });
        let stat = requests.fstat_at(handle);
        let stat = self.patiently(async {
            if let Some(set) = set { let _ = set.await; }
            stat.await
        }).await.and_then(|stat| stat).map_err(|kind| TransportError::Sftp { op: "stat", path: String::new(), kind })?;
        Ok(RemoteStat::from_attrs(&stat, requests.version()))
    }

    /// Set the time of a file that was written, and close it. The answer is what it is like
    /// then: some servers find out only now that the disk is full.
    pub async fn finish(&self, handle: Handle, modified: Option<u32>) -> Result<RemoteStat> {
        let requests = self.requests();
        let set = modified.map(|modified| requests.fsetstat_at(&handle, &modified_attrs(modified)));
        let stat = requests.fstat_at(&handle);
        let closed = requests.close_at(handle);
        let stat = self.patiently(async {
            if let Some(set) = set { let _ = set.await; }
            let stat = stat.await;
            closed.await.and(stat)
        }).await.and_then(|stat| stat).map_err(|kind| TransportError::Sftp { op: "upload", path: String::new(), kind })?;
        Ok(RemoteStat::from_attrs(&stat, requests.version()))
    }
}

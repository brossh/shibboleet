//! Copying a file of another server to one that speaks WebDAV or S3, or to a Windows share.
//! As everywhere the bytes go into a partial file first, except where the server itself
//! shows only whole files.

use std::sync::Arc;
use std::time::Duration;

use ssh_transport::sftp::{join_remote, parent_remote};
use ssh_transport::RemoteStat;

use super::copy::{part_name, there, Copied, NotePart, OneFile, Part, Progress, Stamp, CHANGED_THERE};
use super::way::Way;
use crate::remote_fs::{RemoteFilesystem, StoreError};

pub(super) struct NetCopy<'a> {
    pub fs: &'a Arc<RemoteFilesystem>,
    pub file: OneFile<'a>,
}

fn stamp_of(stat: &RemoteStat) -> Stamp { Stamp { size: stat.size, modified: stat.modified.map(u64::from) } }

impl NetCopy<'_> {
    pub async fn run(&self, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        let OneFile { remote: target, replace, .. } = self.file;
        let from = self.file.from.ok_or("files of this computer do not go through the queue here")?;
        let path = there(self.file.local);
        // What is there already is asked about before anything is fetched.
        let old = if part.is_none() && self.file.listed.is_some_and(|listed| listed.free) { None } else { self.fs.find(target).await? };
        if old.as_ref().is_some_and(RemoteStat::is_dir) { return Err("a folder with this name exists".into()); }
        if part.is_none() && old.is_some() && !replace && !self.file.unless_same { return Ok(Copied::Exists); }
        let stamp = from.look(path).await?;
        if self.file.unless_same && part.is_none() && old.as_ref().is_some_and(|old| stamp_of(old).is_like(stamp)) {
            progress(stamp.size, Some(stamp.size));
            return Ok(Copied::Done(stamp.size));
        }
        let mut offset = 0;
        if let Some(part) = part.as_ref().filter(|part| !part.direct) {
            if part.source == stamp {
                let there = self.fs.find(&part.path).await?;
                // An earlier try did its last step, but ended before that was noted.
                if there.is_none() && stamp.modified.is_some() && old.as_ref().is_some_and(|old| stamp_of(old) == stamp) {
                    note(None);
                    return Ok(Copied::Done(stamp.size));
                }
                if let Some(there) = there.filter(|_| self.fs.can_go_on()) {
                    offset = from.goes_on_at(path, &Way::Net(self.fs.clone()), &part.path, there.size.min(done)).await?;
                }
            }
            if offset == 0 { remove(self.fs, &part.path).await; }
        }
        if offset == 0 && old.is_some() && !replace {
            note(None);
            return Ok(Copied::Exists);
        }
        let part = match part {
            Some(part) if offset > 0 => part,
            _ if self.fs.is_atomic() => Part { path: target.to_owned(), source: stamp, direct: true, new: false },
            _ => Part { path: join_remote(&parent_remote(target), &part_name(target.rsplit('/').next().unwrap_or_default())?), source: stamp, direct: false, new: false },
        };
        // Known before it exists, so that a pause right now leaves nothing behind.
        note(Some(part.clone()));
        progress(offset, Some(stamp.size));
        let Some(start) = from.open(path, stamp).await? else {
            self.forget(&part, note).await;
            return Err(CHANGED_THERE.into());
        };
        match self.fs.store(&part.path, offset, stamp.size, start(offset), &mut |done| progress(done, Some(stamp.size))).await {
            Ok(()) => {}
            Err(StoreError::Source(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                self.forget(&part, note).await;
                return Err(CHANGED_THERE.into());
            }
            Err(StoreError::Source(error)) => return Err(self.broken(error.to_string(), &part, note).await),
            Err(StoreError::Target(error)) => return Err(self.broken(error, &part, note).await),
        }
        // A file that grew while it was read is copied as it was in the beginning.
        if from.look(path).await? != stamp {
            self.forget(&part, note).await;
            return Err(CHANGED_THERE.into());
        }
        self.fs.set_modified(&part.path, stamp.modified).await;
        let _ending = self.file.ending.read().await;
        if !part.direct {
            // Two steps on some servers: a pause must not come between them.
            let (fs, new, target) = (self.fs.clone(), part.path.clone(), target.to_owned());
            if !tokio::spawn(async move { fs.put_in_place(&new, &target, replace).await }).await.map_err(|e| e.to_string())?? {
                remove(self.fs, &part.path).await;
                note(None);
                return Ok(Copied::Exists);
            }
        }
        note(None);
        Ok(Copied::Done(stamp.size))
    }

    /// After such an error another try may go on with the part, or it is of no use any more.
    async fn broken(&self, error: String, part: &Part, note: NotePart<'_>) -> String {
        if !super::is_temporary(&error) { self.forget(part, note).await; }
        error
    }

    async fn forget(&self, part: &Part, note: NotePart<'_>) {
        discard(self.fs, part).await;
        note(None);
    }
}

pub(super) async fn discard(fs: &RemoteFilesystem, part: &Part) { if !part.direct { remove(fs, &part.path).await; } }

/// The server may still be busy with the end of what was broken off.
async fn remove(fs: &RemoteFilesystem, path: &str) {
    for pause in [100, 300, 1000, 3000, 0] {
        let removed = fs.remove_file(path).await.is_ok();
        if removed || pause == 0 || matches!(fs.find(path).await, Ok(None)) { return; }
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
}

//! Copying one file over FTP. As over SSH, the bytes go into a partial file next to the
//! target first, and a copy that broke off goes on where it stopped.
//!
//! FTP knows less than SFTP: it cannot create a file only if the name is free, it does not
//! say whose a file is, and some servers do not even tell what kind of a file it is and who
//! may read it. Where that matters the server is asked once more, or the file itself is
//! written.

use std::path::{Path, PathBuf};

use ftp_client::{Entry, FtpClient, FtpError, Kind};
use ssh_transport::sftp::{join_remote, parent_remote};

use super::copy::{look_here, on_disk, part_here, part_name, put_in_place, text, there, to_send, was_placed, Copied, Here, NotePart, OneFile, Part, Progress, Source, Stamp, AT_ONCE, CHANGED_HERE, CHANGED_THERE, COMPARED, STEP_BACK};
use super::origin::Start;
use super::*;

/// The copy of one file over FTP.
pub(super) struct FtpCopy<'a> {
    pub client: &'a FtpClient,
    pub file: OneFile<'a>,
}

/// An error in words by which the queue knows whether another try can help.
pub(super) fn words(error: FtpError) -> String {
    let text = error.to_string();
    if error.is_temporary() && !is_temporary(&text) { format!("connection problem: {text}") } else { text }
}

/// Whether others may not read a file with these mode bits.
fn is_private(mode: u32) -> bool { mode & 0o044 != 0o044 }

impl FtpCopy<'_> {
    /// `done` is how much of `part` was reported as copied before.
    pub async fn run(&self, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        match self.file.direction {
            Direction::Download => self.download(part, done, note, progress).await,
            Direction::Upload => {
                if let Some(way) = self.file.from { return self.send(Content::There(way, there(self.file.local)), part, done, note, progress).await; }
                let sent = to_send(&self.file).await?;
                let copied = self.send(Content::Here(sent.path()), part, done, note, progress).await?;
                Ok(copied.with(sent.was_corrected()))
            }
        }
    }

    /// What has this name on the server now.
    async fn look_at(&self, path: &str) -> Result<Option<Entry>, String> { self.client.find(path).await.map_err(words) }

    /// Some servers tell only in a list whether something is a link and who may read it.
    /// False if they do not say it there either.
    async fn learn(&self, old: &mut Entry) -> Result<bool, String> {
        if old.permissions.is_some() { return Ok(true); }
        match self.client.find_in_list(self.file.remote).await {
            Ok(Some(listed)) => (old.kind, old.permissions) = (listed.kind, listed.permissions),
            Err(error) if error.is_temporary() => return Err(words(error)),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The source of a download. Some servers do not tell the size.
    async fn source(&self) -> Result<(Option<u64>, Stamp), String> {
        let there = self.client.stat(self.file.remote).await.map_err(words)?;
        if there.kind == Kind::Directory { return Err("this is a folder now".into()); }
        Ok((there.size, Stamp { size: there.size.unwrap_or(0), modified: there.modified.and_then(|time| u64::try_from(time).ok()) }))
    }

    async fn download(&self, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        let OneFile { remote, replace, listed, .. } = self.file;
        let local = self.file.local.to_owned();
        let Here { target, exists } = on_disk(move || look_here(&local)).await?;
        let listed = listed.map(|listed| Stamp { size: listed.size, modified: listed.modified });
        // What a list said a moment ago saves a question. But it may have rounded the time: then
        // a copy that breaks off would not know its file again.
        let mut known = listed.filter(|listed| part.is_none() && listed.size <= STEP_BACK).map(|listed| (Some(listed.size), listed));
        if exists && part.is_none() {
            let old = tokio::fs::metadata(&target).await.ok().map(|old| Stamp::of(&old));
            if let Some(old) = old.filter(|old| self.file.unless_same && listed.is_none_or(|listed| listed.may_be(*old))) {
                let now = self.source().await?;
                if now.0.is_some() && now.1.is_like(old) {
                    progress(old.size, now.0);
                    return Ok(Copied::Done(old.size));
                }
                known = Some(now);
            }
            if !replace { return Ok(Copied::Exists); }
        }
        let (mut size, source) = match known { Some(known) => known, None => self.source().await? };
        if let Some(part) = part.as_ref().filter(|part| exists && part.source == source) {
            if was_placed(part, &target).await {
                note(None);
                return Ok(Copied::Done(source.size));
            }
        }
        let (mut part, mut offset) = match part {
            // After a crash of the computer the last bytes may never have reached the disk.
            Some(part) if part.source == source => {
                let there = tokio::fs::metadata(&part.path).await.map_or(0, |m| m.len());
                (part, there.min(done).saturating_sub(STEP_BACK))
            }
            old => {
                if let Some(old) = old { discard(self.client, Direction::Download, &old, None).await; }
                (Part { path: part_here(&target)?.display().to_string(), source, direct: false, new: false }, 0)
            }
        };
        // If nothing of an earlier try can be used, the question comes before the work.
        if offset == 0 && exists && !replace {
            discard(self.client, Direction::Download, &part, None).await;
            note(None);
            return Ok(Copied::Exists);
        }
        let (path, mut tries) = (PathBuf::from(&part.path), 0);
        let end = loop {
            note(Some(part.clone()));
            let file = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let told = Mutex::new(&mut *progress);
            match self.client.download(remote, size, offset, file, &|done| (*lock(&told))(done, size)).await {
                Ok(end) => break end,
                // It is another file by now, so what is here is of no use.
                Err(FtpError::Protocol(_)) if tries < 2 => tries += 1,
                Err(error) => return Err(words(error)),
            }
            (size, part.source) = self.source().await?;
            offset = 0;
            progress(0, size);
        };
        // The list may have been old, and the beginning may come from an older file.
        if offset > 0 || size != Some(end) {
            let (began, (size, now)) = (size, self.source().await?);
            if offset > 0 && now != part.source {
                discard(self.client, Direction::Download, &part, None).await;
                note(None);
                return Err(CHANGED_THERE.into());
            }
            // It may go on growing, as logs do: what was there when the copy began has to be here.
            if let Some(size) = size.filter(|size| end < *size && began.is_none_or(|began| end < began)) { return Err(format!("only {end} of {size} bytes arrived")); }
            part.source = now;
        }
        let modified = part.source.modified;
        let _ending = self.file.ending.read().await;
        if !on_disk(move || put_in_place(&path, &target, modified, replace)).await? { return Ok(Copied::Exists); }
        note(None);
        Ok(Copied::Done(end))
    }

    async fn send(&self, content: Content<'_>, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        let OneFile { remote, replace, listed, .. } = self.file;
        let stamp = self.look(content).await?;
        let new = Part { path: remote.to_owned(), source: stamp, direct: true, new: true };
        // A list knows nothing of links and of what has come since. The server says whether the
        // name is really free in the moment when it gets the file.
        if part.is_none() && stamp.size <= AT_ONCE && listed.is_some_and(|listed| listed.free) {
            let goal = Goal { part: new.clone(), offset: 0, begun: false, free: true, old: None };
            if let Some(copied) = self.write(goal, content, note, progress).await? { return Ok(copied); }
        }
        let mut old = self.look_at(remote).await?;
        if old.as_ref().is_some_and(|old| old.kind == Kind::Directory) { return Err("a folder with this name exists".into()); }
        if self.file.unless_same && part.is_none() && old.as_ref().and_then(stamp_of).is_some_and(|old| old.is_like(stamp)) {
            progress(stamp.size, Some(stamp.size));
            return Ok(Copied::Done(stamp.size));
        }
        let (mut usable, mut own, mut arrived) = (false, false, 0);
        match &part {
            // It may be what an earlier try of this copy has left.
            Some(part) if part.new => if let Some(there) = &old { own = begins_like(self.client, remote, there, content, stamp.size).await; },
            Some(part) if part.source == stamp => {
                let partial = if part.direct { old.clone() } else { self.look_at(&part.path).await? };
                usable = partial.is_some() && !part.direct;
                // The same as [`was_placed`]: that try did its last step.
                if !usable && !part.direct && stamp.modified.is_some() && old.as_ref().and_then(stamp_of) == Some(stamp) {
                    note(None);
                    return Ok(Copied::Done(stamp.size));
                }
                // In the file itself may still be what was there before.
                if done > 0 || !part.direct { arrived = self.agreed(part, partial, content).await?; }
            }
            _ => {}
        }
        if own {
            // Some servers let nobody write over a file, not even over the own half of one.
            let _ = self.client.remove_file(remote).await;
            old = None;
        }
        // If nothing of an earlier try can be used, the question comes before the work.
        if old.is_some() && !replace && !usable {
            if let Some(part) = part.filter(|part| !part.direct) { let _ = self.client.remove_file(&part.path).await; }
            note(None);
            return Ok(Copied::Exists);
        }
        let told = match &mut old { Some(old) if replace => self.learn(old).await?, _ => true };
        let (part, offset, begun) = match part {
            Some(part) if !part.new && part.source == stamp => (part, arrived, true),
            before => {
                if let Some(before) = before.filter(|before| !before.direct) { let _ = self.client.remove_file(&before.path).await; }
                // A link stays a link, the file it leads to is changed. Taking the place of a
                // file nobody may write to would get round that. And where the server does not
                // tell whether it is a link and who may read it, only the file itself keeps that.
                let into_it = old.as_ref().is_some_and(|old| !told || old.kind != Kind::File || old.permissions.is_some_and(|mode| mode & 0o222 == 0));
                // Two servers may be one and the same, and then writing into the target may empty the source.
                if into_it && self.file.from.is_some() && old.as_ref().and_then(stamp_of).is_some_and(|old| old.is_like(stamp)) {
                    note(None);
                    return Ok(Copied::Done(stamp.size));
                }
                let part = if old.is_none() && stamp.size <= AT_ONCE { new }
                    else if into_it { Part { new: false, ..new } }
                    else { Part { path: beside(remote)?, direct: false, new: false, ..new } };
                (part, 0, false)
            }
        };
        let goal = Goal { free: part.new && !own, part, offset, begun, old };
        // `None`: somebody was faster.
        Ok(self.write(goal, content, note, progress).await?.unwrap_or(Copied::Exists))
    }

    /// How much of `part` is on the server, if its last bytes are the same here. Otherwise
    /// it may be the file of somebody else by now, or a crash has cost the server its end.
    async fn agreed(&self, part: &Part, there: Option<Entry>, content: Content<'_>) -> Result<u64, String> {
        let Some(size) = there.and_then(|there| there.size).filter(|size| (1..=part.source.size).contains(size)) else { return Ok(0) };
        let from = size.saturating_sub(COMPARED);
        let local = match content {
            Content::Here(local) => local.to_owned(),
            Content::There(way, path) => return Ok(if way.agrees(path, &Way::Ftp(self.client.clone()), &part.path, size).await? { size } else { 0 }),
        };
        let here = on_disk(move || {
            use std::io::{Read, Seek};
            let mut file = std::fs::File::open(local).map_err(text)?;
            file.seek(std::io::SeekFrom::Start(from)).map_err(text)?;
            let mut bytes = vec![0; (size - from) as usize];
            file.read_exact(&mut bytes).map_err(text)?;
            Ok(bytes)
        }).await?;
        match self.client.read_from(&part.path, from, here.len()).await {
            Ok(there) => Ok(if there == here { size } else { 0 }),
            Err(error) if error.is_temporary() => Err(words(error)),
            // Some servers let nobody read what was sent. The name of a partial file is known to nobody else.
            Err(_) => Ok(if part.direct { 0 } else { size }),
        }
    }

    /// What the source of an upload looks like now.
    async fn look(&self, content: Content<'_>) -> Result<Stamp, String> {
        match content {
            Content::Here(local) => tokio::fs::metadata(local).await.map(|there| Stamp::of(&there)).map_err(|e| self.problem(&e)),
            Content::There(way, path) => way.look(path).await,
        }
    }

    fn problem(&self, error: &std::io::Error) -> String { format!("{}: {error}", self.file.local.display()) }

    /// Write the file and give it its name. `None` if that has to be a new one and is not.
    async fn write(&self, goal: Goal, content: Content<'_>, note: NotePart<'_>, progress: Progress<'_>) -> Result<Option<Copied>, String> {
        let OneFile { remote, replace, .. } = self.file;
        let Goal { mut part, mut offset, mut begun, free, old } = goal;
        let changed = if self.file.from.is_some() { CHANGED_THERE } else { CHANGED_HERE };
        let start = match content {
            Content::Here(_) => None,
            Content::There(way, path) => Some(way.open(path, part.source).await?.ok_or(changed)?),
        };
        // A file that is not going to be replaced has no say.
        let (stamp, mode) = (part.source, old.as_ref().filter(|_| replace).and_then(|old| old.permissions));
        loop {
            // Known before it exists, so that a pause right now leaves nothing behind.
            note(Some(part.clone()));
            match self.send_to(&part, free, mode, content, start.as_ref(), offset, progress).await {
                Ok(()) => break,
                Err(FtpError::Exists(_)) => {
                    note(None);
                    return Ok(None);
                }
                Err(error) if error.is_temporary() => return Err(words(error)),
                // The server does not go on with a file that is there, or lets nobody write over
                // one: this one begins anew.
                Err(error) if begun && error.is_refusal() => {
                    if !part.direct {
                        remove(self.client, &part.path).await;
                        if old.is_some() && !replace {
                            note(None);
                            return Ok(Some(Copied::Exists));
                        }
                    }
                    (begun, offset) = (false, 0);
                }
                // The folder may be closed while the file itself is open for writing, and a
                // private file stays one only there if the server cannot set mode bits.
                Err(FtpError::PermissionDenied(_) | FtpError::Unsupported(_)) if !part.direct && old.is_some() && replace => {
                    let _ = self.client.remove_file(&part.path).await;
                    part = Part { path: remote.to_owned(), direct: true, ..part };
                }
                Err(FtpError::Local(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    self.forget(&part, note).await;
                    return Err(changed.into());
                }
                Err(error) => {
                    // Such as a full disk: half a file must not look like a whole one. But
                    // what has the name may also be the file of somebody else.
                    if part.new {
                        discard(self.client, Direction::Upload, &part, Some(Source { path: self.file.local, on: self.file.from })).await;
                        note(None);
                    }
                    return Err(words(error));
                }
            }
        }
        let now = self.look(content).await?;
        if (offset > 0 && now != stamp) || now.size != stamp.size {
            self.forget(&part, note).await;
            return Err(changed.into());
        }
        // For a small file the word of the server is enough.
        if !part.new {
            let there = self.client.stat(&part.path).await.map_err(words)?;
            if let Some(size) = there.size.filter(|size| *size != stamp.size) { return Err(format!("only {size} of {} bytes arrived", stamp.size)); }
            if let Some(mode) = mode.filter(|mode| !part.direct && there.permissions != Some(*mode)) { let _ = self.client.set_permissions(&part.path, mode).await; }
        }
        let _ending = self.file.ending.read().await;
        if !part.direct && !self.name_it(&part.path).await? { return Ok(Some(Copied::Exists)); }
        note(None);
        Ok(Some(Copied::Done(stamp.size)))
    }

    /// The bytes of `local` from `offset` on, into the file that `part` names. `free`: only
    /// if nothing has that name.
    #[allow(clippy::too_many_arguments)]
    async fn send_to(&self, part: &Part, free: bool, mode: Option<u32>, content: Content<'_>, start: Option<&Start>, offset: u64, progress: Progress<'_>) -> ftp_client::Result<()> {
        let size = part.source.size;
        // Private from the first moment, if the file it replaces is.
        if let Some(mode) = mode.filter(|mode| !part.direct && offset == 0 && is_private(*mode)) {
            self.client.upload(tempfile::tempfile()?, 0, 0, &part.path, &|_| {}).await?;
            if !self.client.set_permissions(&part.path, mode).await? { return Err(FtpError::Unsupported("setting mode bits".into())); }
        }
        progress(offset, Some(size));
        let told = Mutex::new(progress);
        let sent: ftp_client::Content = match (content, start) {
            (Content::Here(local), _) => std::fs::File::open(local)?.into(),
            (Content::There(..), Some(start)) => ftp_client::Content::Stream(start.clone()),
            (Content::There(..), None) => return Err(FtpError::Protocol("the source is not open".into())),
        };
        let told = |done| (*lock(&told))(done, Some(size));
        match part.source.modified.and_then(|time| i64::try_from(time).ok()) {
            time if free => self.client.upload_new(sent, size, &part.path, time, &told).await,
            Some(time) => self.client.upload_dated(sent, offset, size, &part.path, time, &told).await,
            None => self.client.upload(sent, offset, size, &part.path, &told).await,
        }.map(|_| ())
    }

    async fn forget(&self, part: &Part, note: NotePart<'_>) {
        if !part.direct || part.new { let _ = self.client.remove_file(&part.path).await; }
        note(None);
    }

    /// Give a finished partial file its name. False if another file has it and may not be
    /// replaced.
    async fn name_it(&self, part: &str) -> Result<bool, String> {
        let target = self.file.remote;
        if !self.file.replace {
            // Servers replace a file that has come meanwhile without a word.
            if self.look_at(target).await?.is_some() { return Ok(false); }
            return self.client.rename(part, target).await.map(|()| true).map_err(words);
        }
        // Renames that belong together: a pause must not come between them.
        let (client, part, target) = (self.client.clone(), part.to_owned(), target.to_owned());
        tokio::spawn(async move { swap(&client, &part, &target).await.map(|()| true) }).await.map_err(text)?
    }
}

/// What an upload sends: a file of this computer, or one of another server.
#[derive(Clone, Copy)]
enum Content<'a> {
    Here(&'a Path),
    There(&'a Way, &'a str),
}

/// Where the bytes of an upload go.
struct Goal {
    part: Part,
    offset: u64,
    /// An earlier try has begun with `part`.
    begun: bool,
    /// Only if nothing has the name.
    free: bool,
    /// What the upload replaces.
    old: Option<Entry>,
}

/// Size and time of a file on the server, if it tells the size.
fn stamp_of(entry: &Entry) -> Option<Stamp> {
    let size = entry.size.filter(|_| entry.kind == Kind::File)?;
    Some(Stamp { size, modified: entry.modified.and_then(|time| u64::try_from(time).ok()) })
}

/// A name for a partial file next to `target`.
fn beside(target: &str) -> Result<String, String> {
    Ok(join_remote(&parent_remote(target), &part_name(target.rsplit('/').next().unwrap_or_default())?))
}

/// Put `new` in the place of `target`.
async fn swap(client: &FtpClient, new: &str, target: &str) -> Result<(), String> {
    let Err(error) = client.rename(new, target).await else { return Ok(()) };
    if error.is_temporary() && !error.is_in_use() { return Err(words(error)); }
    // Some servers do not rename onto a file that exists: move it aside first.
    let aside = beside(target)?;
    if client.rename(target, &aside).await.is_err() { return Err(words(error)); }
    if let Err(error) = client.rename(new, target).await {
        return Err(match client.rename(&aside, target).await {
            Ok(()) => words(error),
            Err(_) => format!("{error}; the file that was there is now {aside}"),
        });
    }
    let _ = client.remove_file(&aside).await;
    Ok(())
}

/// Whether a small file on the server is the beginning of `local`, as a copy that broke off
/// leaves it behind.
async fn begins_like(client: &FtpClient, path: &str, there: &Entry, content: Content<'_>, size: u64) -> bool {
    let content = match content {
        Content::Here(local) => tokio::fs::read(local).await.map_err(text),
        Content::There(way, path) => way.bytes(path, 0, size as usize).await,
    };
    let Ok(content) = content else { return false };
    // It may still grow, so what is read counts and not its size a moment ago.
    there.kind == Kind::File && client.read(path, content.len() + 1).await.is_ok_and(|begun| content.starts_with(&begun))
}

/// Delete a partial file nobody needs any more. `source` is the local file of an upload:
/// what a copy left under the final name is recognised by its content.
pub(super) async fn discard(client: &FtpClient, direction: Direction, part: &Part, source: Option<Source<'_>>) {
    if direction == Direction::Download { let _ = tokio::fs::remove_file(&part.path).await; return; }
    if !part.direct { remove(client, &part.path).await; return; }
    let (true, Some(source)) = (part.new, source) else { return };
    let sent = match source.on {
        Some(_) => None,
        None => match crate::line_endings::for_upload(source.path, &part.path, false).await { Ok(sent) => Some(sent), Err(_) => return },
    };
    let content = match (&sent, source.on) {
        (Some(sent), _) => Content::Here(sent.path()),
        (None, Some(way)) => Content::There(way, there(source.path)),
        (None, None) => return,
    };
    let Ok(Some(entry)) = client.find(&part.path).await else { return };
    // A whole one is what was wanted.
    if entry.size.is_some_and(|size| size < part.source.size) && begins_like(client, &part.path, &entry, content, part.source.size).await {
        remove(client, &part.path).await;
    }
}

/// A server that has not noticed yet that a copy was broken off still holds the file open.
async fn remove(client: &FtpClient, path: &str) {
    for pause in [300, 1000, 3000, 0] {
        if client.remove_file(path).await.is_ok() || matches!(client.find(path).await, Ok(None)) || pause == 0 { return; }
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
}

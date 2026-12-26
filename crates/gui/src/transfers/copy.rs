//! Copying one file: into a partial file next to the target first, so nobody
//! ever sees half a file under its final name, and an interrupted copy goes on
//! where it stopped if the source is still the same.
//!
//! Small files go in one piece and as few questions as possible, so that many of them
//! can be under way at once. Large ones go over all connections together.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use ssh_transport::bulk::{Lane, Lanes, Origin, Pulled, Seen, Store, Stored, SMALL};
use ssh_transport::sftp::{join_remote, parent_remote, Mode};
use ssh_transport::sftp_v6::Handle;
use ssh_transport::{EntryKind, RemoteStat, SftpClient, SftpErrorKind, TransportError};
use tokio_util::bytes::Bytes;

use super::way::Way;
use super::Direction;

/// Bytes at the end of a partial file that are copied again: after a crash of the
/// computer the last ones may never have reached the disk.
pub(super) const STEP_BACK: u64 = 1024 * 1024;
/// How much is compared before a copy goes on.
pub(super) const COMPARED: u64 = 64 * 1024;
/// A new file up to this size is written under its own name at once.
pub(super) const AT_ONCE: u64 = 100 * 1024;
pub(super) const CHANGED_HERE: &str = "the file changed while it was being copied; start it again";
pub(super) const CHANGED_THERE: &str = "the file on the server changed while it was being copied; start it again";
/// Small files that are written to the local disk at the same time. More of them only
/// get in each other's way there.
static DISK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(24);

/// Held for reading while a finished copy gets its place, until it is noted that it is
/// done. A pause waits for that: afterwards nobody would know whose file it is.
pub(super) type Ending = tokio::sync::RwLock<()>;

/// What the source looked like when the copy began.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub modified: Option<u64>,
}

impl Stamp {
    pub(super) fn of(source: &std::fs::Metadata) -> Self {
        Self { size: source.len(), modified: source.modified().ok().and_then(seconds) }
    }

    pub(super) fn seen(seen: Seen) -> Self { Self { size: seen.size, modified: seen.modified.map(u64::from) } }

    /// Whether two files are the same as far as size and time tell. Some file systems count
    /// in steps of two seconds.
    pub(super) fn is_like(self, other: Self) -> bool {
        self.size == other.size && self.apart(other).is_some_and(|seconds| seconds <= 1)
    }

    /// Whether they may be the same if one of the times comes from the list of an FTP server.
    /// Some tell only the day, on a clock nobody knows.
    pub(super) fn may_be(self, other: Self) -> bool {
        self.size == other.size && self.apart(other).is_none_or(|seconds| seconds <= 2 * 24 * 3600)
    }

    fn apart(self, other: Self) -> Option<u64> { self.modified.zip(other.modified).map(|(a, b)| a.abs_diff(b)) }
}

/// Where the bytes that are already copied are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub path: String,
    pub source: Stamp,
    /// It is the target itself and not a file next to it.
    #[serde(default)]
    pub direct: bool,
    /// There was no file with this name before.
    #[serde(default)]
    pub new: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Copied {
    Done(u64),
    /// Done, and the line endings of a script were corrected on the way.
    Corrected(u64),
    /// Something with this name is there, and nobody said to replace it.
    Exists,
}

impl Copied {
    pub fn with(self, corrected: bool) -> Self { match self { Self::Done(size) if corrected => Self::Corrected(size), copied => copied } }
}

/// What a list of both folders said a moment ago. It saves questions; everything that
/// matters is still checked.
#[derive(Debug, Clone, Copy)]
pub(super) struct Listed {
    pub size: u64,
    pub modified: Option<u64>,
    /// Nothing has the name of the target.
    pub free: bool,
}

/// The file an upload reads.
#[derive(Clone, Copy)]
pub(super) struct Source<'a> {
    pub path: &'a Path,
    /// The server it is on, if it is not on this computer.
    pub on: Option<&'a Way>,
}

/// The path of a file on a server, where only paths of this computer have a place. It is
/// never taken apart or put together as such.
pub(super) fn there(path: &Path) -> &str { path.to_str().unwrap_or_default() }

/// What is copied, and whether that may replace something.
#[derive(Clone, Copy)]
pub(super) struct OneFile<'a> {
    pub direction: Direction,
    /// For a copy from one server to another, which is an upload: the server `local` is on.
    pub from: Option<&'a Way>,
    pub local: &'a Path,
    pub remote: &'a str,
    pub replace: bool,
    /// Leave a file that is the same already as it is, without a question.
    pub unless_same: bool,
    pub listed: Option<Listed>,
    pub ending: &'a Ending,
}

/// The copy of one file over SSH.
pub(super) struct FileCopy<'a> {
    pub lanes: &'a Lanes,
    pub file: OneFile<'a>,
}

pub(super) type Progress<'a> = &'a mut (dyn FnMut(u64, Option<u64>) + Send);
/// Told about a new partial file before the first byte is written to it.
pub(super) type NotePart<'a> = &'a (dyn Fn(Option<Part>) + Send + Sync);

pub(super) fn text(error: impl std::fmt::Display) -> String { error.to_string() }

fn not_found(error: &TransportError) -> bool {
    matches!(error, TransportError::Sftp { kind: SftpErrorKind::NotFound, .. })
}

/// Taking the place of the old file would give it to somebody else.
fn same_owner(old: &RemoteStat, new: &RemoteStat) -> bool {
    (old.uid, old.gid, &old.owner, &old.group) == (new.uid, new.gid, &new.owner, &new.group)
}

fn nobody_may_write(old: &RemoteStat) -> bool { old.permissions.is_some_and(|mode| mode & 0o222 == 0) }

fn seconds(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// Work with the local disk, away from the threads that serve the connections.
pub(super) async fn on_disk<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(text)?
}

/// A name for the partial file of `name` that nothing else uses.
pub(super) fn part_name(name: &str) -> Result<String, String> {
    let mut random = [0u8; 5];
    platform::random(&mut random).map_err(text)?;
    let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
    // File systems allow 255 bytes; the ending needs some of them.
    Ok(format!("{}.{hex}.brossh-part", &name[..name.floor_char_boundary(180)]))
}

/// The partial file of a download, next to its target.
pub(super) fn part_here(target: &Path) -> Result<PathBuf, String> {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(target.with_file_name(part_name(&name)?))
}

/// What is really sent: the file itself, or a script with the line endings of Linux.
pub(super) async fn to_send(file: &OneFile<'_>) -> Result<crate::line_endings::Source, String> {
    let original = tokio::fs::metadata(file.local).await.map_err(|e| format!("{}: {e}", file.local.display()))?;
    if original.is_dir() { return Err("this is a folder now".into()); }
    crate::line_endings::for_upload(file.local, file.remote, false).await
}

/// Where a download goes. A link stays a link; the file it leads to is changed.
pub(crate) struct Here {
    pub target: PathBuf,
    pub exists: bool,
}

pub(crate) fn look_here(local: &Path) -> Result<Here, String> {
    let there = std::fs::symlink_metadata(local).ok();
    let target = match &there {
        Some(m) if m.is_symlink() => std::fs::canonicalize(local).map_err(|e| format!("{}: {e}", local.display()))?,
        _ => local.to_owned(),
    };
    let there = if there.is_some_and(|m| m.is_symlink()) { std::fs::symlink_metadata(&target).ok() } else { std::fs::symlink_metadata(local).ok() };
    if there.as_ref().is_some_and(std::fs::Metadata::is_dir) { return Err("a folder with this name exists".into()); }
    Ok(Here { target, exists: there.is_some() })
}

/// Give a finished download its time and its name. False if the name was taken meanwhile.
pub(super) fn put_in_place(part: &Path, target: &Path, modified: Option<u64>, replace: bool) -> Result<bool, String> {
    if let Some(modified) = modified {
        let file = std::fs::File::options().write(true).open(part).map_err(|e| format!("{}: {e}", part.display()))?;
        let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(modified));
    }
    match if replace { std::fs::rename(part, target) } else { crate::ffi::rename_no_replace(part, target) } {
        Ok(()) => Ok(true),
        Err(e) if !replace && e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("{}: {e}", target.display())),
    }
}

/// Whether an earlier try of a download did its last step, but ended before that was noted:
/// then its partial file is gone, and the target is what was copied.
pub(super) async fn was_placed(part: &Part, target: &Path) -> bool {
    tokio::fs::metadata(target).await.is_ok_and(|there| Stamp::of(&there) == part.source)
        && tokio::fs::metadata(&part.path).await.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

impl FileCopy<'_> {
    /// `done` is how much of `part` was reported as copied before.
    pub async fn run(&self, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        match self.file.direction {
            Direction::Download => self.download(part, done, note, progress).await,
            Direction::Upload => self.upload(part, done, note, progress).await,
        }
    }

    async fn lane(&self) -> Result<Arc<Lane>, String> {
        self.lanes.lane(self.file.direction == Direction::Upload).await.map_err(text)
    }

    async fn download(&self, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        if let Some(listed) = self.file.listed.filter(|listed| part.is_none() && listed.size <= SMALL) {
            // What is here already is asked about before it is fetched.
            if !self.file.replace && !listed.free {
                let local = self.file.local.to_owned();
                if on_disk(move || look_here(&local)).await?.exists { return Ok(Copied::Exists); }
            }
            if let Some(copied) = self.fetch_small(progress).await? { return Ok(copied); }
        }
        let lane = self.lane().await?;
        let source = lane.sftp().stat(self.file.remote).await.map_err(text)?;
        if source.is_dir() { return Err("this is a folder now".into()); }
        let mut seen = Seen::of(&source);
        let local = self.file.local.to_owned();
        let Here { target, exists } = on_disk(move || look_here(&local)).await?;
        if let Some(part) = part.as_ref().filter(|part| exists && part.source == Stamp::seen(seen)) {
            if was_placed(part, &target).await {
                note(None);
                return Ok(Copied::Done(seen.size));
            }
        }
        let mut offset = match &part {
            Some(part) if part.source == Stamp::seen(seen) => {
                let there = tokio::fs::metadata(&part.path).await.map_or(0, |m| m.len());
                self.agreed(&lane, Path::new(&part.path), self.file.remote, there.min(done)).await
            }
            _ => 0,
        };
        // If nothing of an earlier try can be used, the question comes before the work.
        if offset == 0 && exists && !self.file.replace {
            if let Some(part) = &part {
                discard(None, self.file.direction, part, None).await;
                note(None);
            }
            return Ok(Copied::Exists);
        }
        let mut part = match part {
            Some(part) if offset > 0 => part,
            old => {
                if let Some(old) = old { discard(None, self.file.direction, &old, None).await; }
                Part { path: part_here(&target)?.display().to_string(), source: Stamp::seen(seen), direct: false, new: false }
            }
        };
        let (path, mut tries) = (PathBuf::from(&part.path), 0);
        let copied = loop {
            note(Some(part.clone()));
            let file = std::fs::File::options().write(true).create(true).truncate(false).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            match self.lanes.pull(self.file.remote, &path, file, offset, seen, progress).await.map_err(text)? {
                Pulled::Done { end, seen: now } => {
                    part.source = Stamp::seen(now);
                    break end;
                }
                // It is another file by now, so the beginning is of no use.
                Pulled::Changed => {
                    tries += 1;
                    if tries > 2 { return Err("the file on the server changes all the time; start it again".into()); }
                    seen = Seen::of(&self.lane().await?.sftp().stat(self.file.remote).await.map_err(text)?);
                    part.source = Stamp::seen(seen);
                    offset = 0;
                    progress(0, Some(seen.size));
                }
            }
        };
        if offset > 0 || copied < part.source.size {
            let now = Stamp::seen(Seen::of(&self.lane().await?.sftp().stat(self.file.remote).await.map_err(text)?));
            if offset > 0 && now != part.source {
                self.forget(&part, note).await;
                return Err(CHANGED_THERE.into());
            }
            if copied < now.size { return Err(format!("only {copied} of {} bytes arrived", now.size)); }
        }
        let (modified, replace) = (part.source.modified, self.file.replace);
        let _ending = self.file.ending.read().await;
        if !on_disk(move || put_in_place(&path, &target, modified, replace)).await? { return Ok(Copied::Exists); }
        note(None);
        Ok(Copied::Done(copied))
    }

    /// Fetch a small file into memory and write it at once. `None` if it is not what the
    /// list said, and has to be looked at more closely.
    async fn fetch_small(&self, progress: Progress<'_>) -> Result<Option<Copied>, String> {
        let Some(listed) = self.file.listed else { return Ok(None) };
        let place = self.lanes.place(false).await.map_err(text)?;
        let Some((pieces, stat)) = place.lane.fetch(self.file.remote, listed.size).await.map_err(text)? else { return Ok(None) };
        drop(place);
        if stat.is_dir() { return Err("this is a folder now".into()); }
        let (local, replace) = (self.file.local.to_owned(), self.file.replace);
        let _turn = DISK.acquire().await.map_err(text)?;
        let _ending = self.file.ending.read().await;
        let written = on_disk(move || {
            let Here { target, exists } = look_here(&local)?;
            if exists && !replace { return Ok(false); }
            let part = part_here(&target)?;
            let write = || -> Result<bool, String> {
                let failed = |e: std::io::Error| format!("{}: {e}", part.display());
                let mut file = std::fs::File::create_new(&part).map_err(failed)?;
                for piece in &pieces { std::io::Write::write_all(&mut file, piece).map_err(failed)?; }
                if let Some(modified) = stat.modified { let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(u64::from(modified))); }
                drop(file);
                put_in_place(&part, &target, None, replace)
            };
            // Nothing can stop this in the middle, so nobody has to remember the part.
            let result = write();
            if !matches!(result, Ok(true)) { let _ = std::fs::remove_file(&part); }
            result
        }).await?;
        if !written { return Ok(Some(Copied::Exists)); }
        progress(listed.size, Some(listed.size));
        Ok(Some(Copied::Done(listed.size)))
    }

    async fn upload(&self, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        // What an earlier try has sent may still arrive, and look like the file of somebody else.
        if part.is_some() { self.lanes.worked_through().await; }
        if let Some(from) = self.file.from { return self.send_on(from, part, done, note, progress).await; }
        let sent = to_send(&self.file).await?;
        let copied = self.send(sent.path(), part, done, note, progress).await?;
        Ok(copied.with(sent.was_corrected()))
    }

    async fn send(&self, local: &Path, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        let source = tokio::fs::metadata(local).await.map_err(|e| format!("{}: {e}", self.file.local.display()))?;
        let stamp = Stamp::of(&source);
        if stamp.size <= SMALL {
            if let Some(content) = self.read_small(local, stamp).await? { return self.send_small(content, stamp, part, note, progress).await; }
        }
        self.send_large(local, stamp, part, done, note, progress).await
    }

    /// The source is on another server.
    async fn send_on(&self, from: &Way, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        let path = there(self.file.local);
        let listed = self.file.listed.filter(|listed| listed.size <= SMALL);
        // What is there already is asked about before anything is fetched.
        if part.is_none() && !self.file.replace && self.file.listed.is_none_or(|listed| !listed.free) {
            let lane = self.lane().await?;
            if let Some(old) = self.look_there(lane.sftp()).await?.1 {
                // The list of an FTP server may tell the time only to the minute.
                if self.file.unless_same && !matches!(from, Way::Ssh(_)) {
                    let source = from.look(path).await?;
                    if source.is_like(Stamp::seen(Seen::of(&old))) {
                        progress(source.size, Some(source.size));
                        return Ok(Copied::Done(source.size));
                    }
                }
                return Ok(Copied::Exists);
            }
        }
        if let Some(listed) = listed {
            if let Some((content, stamp)) = from.fetch(path, listed.size, listed.modified).await? { return self.send_small(content, stamp, part, note, progress).await; }
        }
        let stamp = from.look(path).await?;
        if stamp.size > SMALL { return self.send_large(self.file.local, stamp, part, done, note, progress).await; }
        if stamp.size > 0 {
            if let Some((content, stamp)) = from.fetch(path, stamp.size, stamp.modified).await? { return self.send_small(content, stamp, part, note, progress).await; }
        }
        // It is changing right now, or it is one of those without a size, such as in /proc.
        let content = from.bytes(path, 0, SMALL as usize + 1).await?;
        if content.len() as u64 > SMALL { return Err(CHANGED_THERE.into()); }
        let stamp = Stamp { size: content.len() as u64, ..stamp };
        self.send_small(content.into(), stamp, part, note, progress).await
    }

    /// What the source looks like now.
    async fn source_now(&self, local: &Path) -> Result<Stamp, String> {
        let Some(from) = self.file.from else { return Ok(Stamp::of(&tokio::fs::metadata(local).await.map_err(text)?)) };
        from.look(there(local)).await
    }

    /// The content of a small file, if it is still as long as it was.
    async fn read_small(&self, local: &Path, stamp: Stamp) -> Result<Option<Bytes>, String> {
        let (local, name) = (local.to_owned(), self.file.local.display().to_string());
        let _turn = DISK.acquire().await.map_err(text)?;
        let content = on_disk(move || std::fs::read(&local).map_err(|e| format!("{name}: {e}"))).await?;
        Ok((content.len() as u64 == stamp.size).then(|| content.into()))
    }

    /// What has the name of the target now. A link stays a link; the file it leads to is
    /// changed.
    async fn look_there(&self, client: &SftpClient) -> Result<(String, Option<RemoteStat>), String> {
        let (target, old) = match client.lstat(self.file.remote).await {
            Ok(stat) if stat.kind == EntryKind::Symlink => {
                let real = client.canonicalize(self.file.remote).await.map_err(text)?;
                match client.stat(&real).await {
                    Ok(stat) => (real, Some(stat)),
                    Err(e) if not_found(&e) => (real, None),
                    Err(e) => return Err(text(e)),
                }
            }
            Ok(stat) => (self.file.remote.to_owned(), Some(stat)),
            Err(e) if not_found(&e) => (self.file.remote.to_owned(), None),
            Err(e) => return Err(text(e)),
        };
        if old.as_ref().is_some_and(RemoteStat::is_dir) { return Err("a folder with this name exists".into()); }
        Ok((target, old))
    }

    /// The same as [`was_placed`] for an upload.
    async fn was_named(&self, client: &SftpClient, part: &Part, stamp: Stamp, there: &RemoteStat) -> bool {
        !part.direct && part.source == stamp && stamp.modified.is_some()
            && (there.size, there.modified.map(u64::from)) == (stamp.size, stamp.modified)
            && client.lstat(&part.path).await.is_err_and(|error| not_found(&error))
    }

    /// The whole content is in memory, so a copy that broke off is made again from its
    /// beginning.
    async fn send_small(&self, content: Bytes, stamp: Stamp, before: Option<Part>, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        let place = self.lanes.place(true).await.map_err(text)?;
        let (lane, client) = (&place.lane, place.lane.sftp());
        let modified = stamp.modified.and_then(|m| u32::try_from(m).ok());
        let mut finish = || {
            note(None);
            progress(stamp.size, Some(stamp.size));
            Ok(Copied::Done(stamp.size))
        };
        let under_its_name = async |target: &str, mode: Mode| {
            // Should the line break now, the next try knows that this file is its own.
            note(Some(Part { path: target.to_owned(), source: stamp, direct: true, new: true }));
            match lane.store(Store { path: target, mode, permissions: None, modified }, content.clone()).await {
                Ok(stored) => Ok(stored),
                Err(error) if error.is_temporary() => Err(text(error)),
                // Such as a full disk: half a file must not look like a whole one.
                Err(error) => {
                    remove(client, target).await;
                    note(None);
                    Err(text(error))
                }
            }
        };
        let at_once = stamp.size <= AT_ONCE;
        // Whether the name is really free is checked by the server.
        if before.is_none() && at_once && self.file.listed.is_some_and(|listed| listed.free) {
            if let Stored::Whole(_) = under_its_name(self.file.remote, Mode::CreateNew).await? { return finish(); }
            note(None);
        }
        let (target, old) = self.look_there(client).await?;
        if let (Some(part), Some(old)) = (&before, &old) {
            if self.was_named(client, part, stamp, old).await { return finish(); }
        }
        let mut own = false;
        match (&before, &old) {
            (Some(part), Some(old)) if part.new => own = begins_like(client, &target, old, &content).await,
            (Some(part), _) => discard(Some(client), self.file.direction, part, None).await,
            _ => {}
        }
        if own {
            return match under_its_name(&target, Mode::Create).await? {
                Stored::Whole(_) => finish(),
                Stored::Refused(error) => Err(text(error)),
            };
        }
        let Some(old) = old else {
            if at_once {
                return match under_its_name(&target, Mode::CreateNew).await? {
                    Stored::Whole(_) => finish(),
                    Stored::Refused(error) => {
                        note(None);
                        // Somebody was faster.
                        if !self.file.replace && client.lstat(&target).await.is_ok() { Ok(Copied::Exists) } else { Err(text(error)) }
                    }
                };
            }
            return self.send_beside(lane, content, stamp, &target, None, note, progress).await;
        };
        if !self.file.replace { note(None); return Ok(Copied::Exists); }
        self.send_beside(lane, content, stamp, &target, Some(&old), note, progress).await
    }

    /// Write a small file next to the target and then put it there.
    #[allow(clippy::too_many_arguments)]
    async fn send_beside(&self, lane: &Lane, content: Bytes, stamp: Stamp, target: &str, old: Option<&RemoteStat>, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        let client = lane.sftp();
        let modified = stamp.modified.and_then(|m| u32::try_from(m).ok());
        // Only the content of the old file changes.
        let into_it = async || {
            note(Some(Part { path: target.to_owned(), source: stamp, direct: true, new: false }));
            match lane.store(Store { path: target, mode: Mode::Create, permissions: None, modified }, content.clone()).await.map_err(text)? {
                Stored::Whole(_) => Ok(()),
                Stored::Refused(error) => Err(text(error)),
            }
        };
        // Taking the place of a file nobody may write to would get round that.
        if old.is_some_and(nobody_may_write) {
            if self.is_this(old, stamp) { note(None); return Ok(Copied::Done(stamp.size)); }
            into_it().await?;
        } else {
            let path = join_remote(&parent_remote(target), &part_name(target.rsplit('/').next().unwrap_or_default())?);
            // Known before it exists, so that a pause right now leaves nothing behind.
            note(Some(Part { path: path.clone(), source: stamp, direct: false, new: false }));
            // What is not for everybody is for nobody else until it is clear that the new file
            // belongs to the same people. Some servers change no mode bits later on.
            let mode = old.and_then(|old| old.permissions);
            let first = mode.map(|mode| if mode & 0o044 == 0o044 { mode & 0o777 } else { 0o600 });
            let file = Store { path: &path, mode: Mode::CreateNew, permissions: first, modified };
            let refused = |error: &TransportError| matches!(error, TransportError::Sftp { kind: SftpErrorKind::PermissionDenied, .. });
            match lane.store(file, content.clone()).await {
                Ok(Stored::Whole(new)) if old.is_none_or(|old| same_owner(old, &new)) => {
                    let _ending = self.file.ending.read().await;
                    if let Some(copied) = self.name_it(client, &path, target, mode).await? {
                        let _ = client.remove_file(&path).await;
                        note(None);
                        return Ok(copied);
                    }
                }
                // Another owner would lose the file.
                Ok(Stored::Whole(_)) => {
                    let _ = client.remove_file(&path).await;
                    if self.is_this(old, stamp) { note(None); return Ok(Copied::Done(stamp.size)); }
                    into_it().await?;
                }
                // The folder may be closed while the file itself is open for writing.
                Ok(Stored::Refused(error)) if refused(&error) && old.is_some() => {
                    if self.is_this(old, stamp) { note(None); return Ok(Copied::Done(stamp.size)); }
                    into_it().await?;
                }
                Ok(Stored::Refused(error)) => { note(None); return Err(text(error)); }
                Err(error) => {
                    if !error.is_temporary() {
                        remove(client, &path).await;
                        note(None);
                    }
                    return Err(text(error));
                }
            }
        }
        note(None);
        progress(stamp.size, Some(stamp.size));
        Ok(Copied::Done(stamp.size))
    }

    /// Two servers may be one and the same, and then the target may be the source. Writing
    /// into it would empty it before it was read, so one that looks the same stays as it is.
    fn is_this(&self, old: Option<&RemoteStat>, source: Stamp) -> bool {
        self.file.from.is_some() && old.is_some_and(|old| Stamp::seen(Seen::of(old)) == source)
    }

    /// Give a finished partial file its mode bits and its name. `Some` if a file with that
    /// name is there and may not be replaced.
    async fn name_it(&self, client: &SftpClient, part: &str, target: &str, mode: Option<u32>) -> Result<Option<Copied>, String> {
        if !self.file.replace {
            if client.lstat(target).await.is_ok() { return Ok(Some(Copied::Exists)); }
            if let Err(error) = client.rename(part, target).await {
                return if client.lstat(target).await.is_ok() { Ok(Some(Copied::Exists)) } else { Err(text(error)) };
            }
            return Ok(None);
        }
        // Renames that belong together: a pause must not come between them.
        let (client, part, target) = (client.clone(), part.to_owned(), target.to_owned());
        tokio::spawn(async move {
            // Both are sent at once, in this order.
            let set = async { match mode { Some(mode) => client.set_permissions_of_new(&part, mode).await, None => Ok(()) } };
            let (set, swapped) = tokio::join!(biased; set, swap(&client, &part, &target));
            swapped?;
            if let (Err(_), Some(mode)) = (set, mode) { let _ = client.set_permissions_of_new(&target, mode).await; }
            Ok(None)
        }).await.map_err(text)?
    }

    async fn send_large(&self, local: &Path, stamp: Stamp, part: Option<Part>, done: u64, note: NotePart<'_>, progress: Progress<'_>) -> Result<Copied, String> {
        let lane = self.lane().await?;
        let client = lane.sftp();
        let (target, old) = self.look_there(client).await?;
        if let (Some(part), Some(old)) = (&part, &old) {
            if self.was_named(client, part, stamp, old).await {
                note(None);
                return Ok(Copied::Done(stamp.size));
            }
        }
        let offset = match &part {
            Some(part) if part.source == stamp => {
                let there = client.stat(&part.path).await.map_or(0, |s| s.size);
                self.agreed(&lane, local, &part.path, there.min(done)).await
            }
            _ => 0,
        };
        // If nothing of an earlier try can be used, the question comes before the work.
        if offset == 0 && old.is_some() && !self.file.replace {
            if let Some(part) = &part {
                discard(Some(client), self.file.direction, part, None).await;
                note(None);
            }
            return Ok(Copied::Exists);
        }
        let (part, lane, handle) = match part {
            Some(part) if offset > 0 => {
                let handle = client.open(&part.path, Mode::WriteExisting).await.map_err(text)?;
                (part, lane, handle)
            }
            before => {
                if let Some(before) = before { discard(Some(client), self.file.direction, &before, None).await; }
                let Some((part, handle)) = self.begin(&lane, &target, old.as_ref(), stamp, note).await? else {
                    note(None);
                    return Ok(Copied::Done(stamp.size));
                };
                (part, lane, handle)
            }
        };
        progress(offset, Some(stamp.size));
        let changed = if self.file.from.is_some() { CHANGED_THERE } else { CHANGED_HERE };
        let pushed = match self.file.from {
            None => {
                let file = std::fs::File::open(local).map_err(|e| format!("{}: {e}", self.file.local.display()))?;
                self.lanes.push(lane, handle, &part.path, local, file, offset, stamp.size, progress).await
            }
            Some(from) => match self.pass_on(from, there(local), stamp, lane, handle, &part.path, offset, progress).await {
                Ok(Some(open)) => Ok(open),
                Ok(None) => {
                    self.forget(&part, note).await;
                    return Err(changed.into());
                }
                Err(error) => Err(error),
            },
        };
        let (lane, handle) = match pushed {
            Ok(open) => open,
            // The part of a file that got shorter is of no use.
            Err(TransportError::LocalIo { source, .. }) if source.kind() == std::io::ErrorKind::UnexpectedEof => {
                self.forget(&part, note).await;
                return Err(changed.into());
            }
            Err(error) => return Err(text(error)),
        };
        let there = lane.finish(handle, stamp.modified.and_then(|m| u32::try_from(m).ok())).await.map_err(text)?;
        let now = self.source_now(local).await?;
        if (offset > 0 && now != stamp) || now.size != stamp.size {
            self.forget(&part, note).await;
            return Err(changed.into());
        }
        if there.size != stamp.size { return Err(format!("only {} of {} bytes arrived", there.size, stamp.size)); }
        let _ending = self.file.ending.read().await;
        if !part.direct {
            // It got its mode bits when it was made.
            if let Some(copied) = self.name_it(lane.sftp(), &part.path, &target, None).await? { return Ok(copied); }
        }
        note(None);
        Ok(Copied::Done(stamp.size))
    }

    /// Bring the bytes from one server to the other. `None` if the source is another file by
    /// now.
    #[allow(clippy::too_many_arguments)]
    async fn pass_on(&self, from: &Way, path: &str, stamp: Stamp, lane: Arc<Lane>, handle: Handle, part: &str, offset: u64, progress: Progress<'_>)
        -> Result<Option<(Arc<Lane>, Handle)>, TransportError> {
        let mut offset = offset;
        let Way::Ssh(from) = from else {
            let start = from.open(path, stamp).await.map_err(|error| TransportError::LocalIo { path: path.into(), source: std::io::Error::other(error) })?;
            let Some(start) = start else { return Ok(None) };
            return self.lanes.push_stream(start(offset), lane, handle, part, offset, stamp.size, progress).await.map(Some);
        };
        // Within one server nothing has to come here at all.
        if from.is_same(self.lanes) && lane.sftp().can_copy() {
            let source = lane.sftp().open(path, Mode::Read).await?;
            let copied = lane.sftp().copy_there(&source, &handle, offset, stamp.size, &mut |done, total| { offset = done; progress(done, total); }).await;
            match copied {
                Ok(()) => return Ok(Some((lane, handle))),
                Err(error) if error.is_temporary() => return Err(error),
                // Some can do it only within one file system. The bytes take the long way then.
                Err(error) => log::debug!("{path}: {error}"),
            }
        }
        let source = from.lane(false).await?;
        let seen = Seen::of(&source.sftp().stat(path).await?);
        if Stamp::seen(seen) != stamp { return Ok(None); }
        self.lanes.push_from(Origin { lanes: from, path, seen }, lane, handle, part, offset, progress).await
    }

    /// Choose where the bytes go and open the file there. `None` if the target is the source.
    async fn begin(&self, lane: &Lane, target: &str, old: Option<&RemoteStat>, source: Stamp, note: NotePart<'_>) -> Result<Option<(Part, Handle)>, String> {
        let client = lane.sftp();
        let direct = async || {
            if self.is_this(old, source) { return Ok(None); }
            let part = Part { path: target.to_owned(), source, direct: true, new: false };
            note(Some(part.clone()));
            client.open(target, Mode::Create).await.map(|handle| Some((part, handle))).map_err(text)
        };
        // Taking the place of a file nobody may write to would get round that.
        if old.is_some_and(nobody_may_write) { return direct().await; }
        let name = target.rsplit('/').next().unwrap_or_default();
        let path = join_remote(&parent_remote(target), &part_name(name)?);
        let part = Part { path: path.clone(), source, direct: false, new: false };
        // Known before it exists, so that a pause right now leaves nothing behind.
        note(Some(part.clone()));
        // Private from the first moment, if the file it replaces is.
        let mode = old.and_then(|old| old.permissions);
        let handle = match client.open_with(&path, Mode::CreateNew, mode.map(|mode| mode & 0o777)).await {
            Ok(handle) => handle,
            // The folder may be closed while the file itself is open for writing.
            Err(TransportError::Sftp { kind: SftpErrorKind::PermissionDenied, .. }) if old.is_some() => return direct().await,
            Err(error) => { note(None); return Err(text(error)); }
        };
        if let Some(old) = old {
            let new = lane.describe(&handle, mode).await.map_err(text)?;
            // Another owner would lose the file; only its content may change then.
            if !same_owner(old, &new) {
                drop(handle);
                let _ = client.remove_file(&path).await;
                return direct().await;
            }
        }
        Ok(Some((part, handle)))
    }

    /// From where to go on: only if the end of what is there matches the source.
    async fn agreed(&self, lane: &Lane, local: &Path, remote: &str, done: u64) -> u64 {
        let at = done.saturating_sub(STEP_BACK);
        if at < COMPARED { return 0; }
        let from = at - COMPARED;
        let on_server = async |client: &SftpClient, path: &str| {
            let mut file = client.open_read(path, from).await.map_err(text)?;
            let mut bytes = vec![0; COMPARED as usize];
            tokio::io::AsyncReadExt::read_exact(&mut file, &mut bytes).await.map_err(text)?;
            Ok::<_, String>(bytes)
        };
        let here = async {
            if let Some(other) = self.file.from {
                return other.bytes(there(local), from, COMPARED as usize).await;
            }
            let local = local.to_owned();
            on_disk(move || {
                use std::io::{Read, Seek};
                let mut file = std::fs::File::open(local).map_err(text)?;
                file.seek(std::io::SeekFrom::Start(from)).map_err(text)?;
                let mut bytes = vec![0; COMPARED as usize];
                file.read_exact(&mut bytes).map_err(text)?;
                Ok(bytes)
            }).await
        };
        match tokio::join!(here, on_server(lane.sftp(), remote)) {
            (Ok(here), Ok(there)) if here == there => at,
            _ => 0,
        }
    }

    async fn forget(&self, part: &Part, note: NotePart<'_>) {
        let lane = if self.file.direction == Direction::Upload { self.lane().await.ok() } else { None };
        discard(lane.as_ref().map(|lane| lane.sftp()), self.file.direction, part, None).await;
        note(None);
    }
}

/// A small file of another server in memory. `None` if it has not this size.
pub(super) async fn fetch_small(from: &Lanes, path: &str, size: u64) -> Result<Option<(Bytes, Stamp)>, String> {
    let place = from.place(false).await.map_err(text)?;
    let Some((mut pieces, stat)) = place.lane.fetch(path, size).await.map_err(text)? else { return Ok(None) };
    if stat.is_dir() { return Err("this is a folder now".into()); }
    let content = if pieces.len() == 1 { pieces.remove(0) } else { pieces.concat().into() };
    Ok(Some((content, Stamp::seen(Seen::of(&stat)))))
}

/// Give a text file on the server the line endings of Linux, whatever its name
/// is. False if there was nothing to change.
pub async fn correct_on_server(client: &Arc<SftpClient>, remote: &str) -> Result<bool, String> {
    const LARGEST: u64 = 16 * 1024 * 1024;
    let stat = client.stat(remote).await.map_err(text)?;
    if stat.is_dir() || stat.size > LARGEST { return Err("this is not a text file Shibboleet can convert".into()); }
    let bytes = client.read_file(remote).await.map_err(text)?;
    if bytes.contains(&0) { return Err("this is not a text file".into()); }
    let Some(fixed) = crate::line_endings::to_linux(&bytes) else { return Ok(false); };
    let mut file = tempfile::Builder::new().prefix("brossh-").tempfile().map_err(text)?;
    platform::fs::restrict(file.path()).map_err(text)?;
    std::io::Write::write_all(&mut file, &fixed).map_err(text)?;
    let path = file.into_temp_path();
    let (lanes, ending) = (Lanes::over(SftpClient::clone(client)), Ending::default());
    let file = OneFile { direction: Direction::Upload, from: None, local: &path, remote, replace: true, unless_same: false, listed: None, ending: &ending };
    FileCopy { lanes: &lanes, file }.run(None, 0, &|_| {}, &mut |_, _| {}).await?;
    Ok(true)
}

/// Whether a file on the server is the beginning of `content`, as a copy that broke off
/// leaves it behind.
async fn begins_like(client: &SftpClient, path: &str, there: &RemoteStat, content: &[u8]) -> bool {
    let most = content.len() as u64;
    // It may still grow, so what is read counts and not its size a moment ago.
    there.kind == EntryKind::File && there.size <= most
        && client.read_file_up_to(path, most).await.is_ok_and(|begun| content.starts_with(&begun))
}

/// Delete a partial file nobody needs any more. `source` is what an upload reads:
/// what a copy left under the final name is recognised by its content.
pub(super) async fn discard(client: Option<&SftpClient>, direction: Direction, part: &Part, source: Option<Source<'_>>) {
    if part.direct {
        let (Direction::Upload, true, Some(client), Some(source)) = (direction, part.new && part.source.size <= AT_ONCE, client, source) else { return };
        let content = match source.on {
            Some(from) => from.fetch(there(source.path), part.source.size, None).await.ok().flatten().map(|(content, _)| content.to_vec()),
            None => match crate::line_endings::for_upload(source.path, &part.path, false).await {
                Ok(sent) => tokio::fs::read(sent.path()).await.ok(),
                Err(_) => None,
            },
        };
        let Some(content) = content else { return };
        let Ok(there) = client.lstat(&part.path).await else { return };
        // A whole one is what was wanted.
        if there.size < content.len() as u64 && begins_like(client, &part.path, &there, &content).await { remove(client, &part.path).await; }
        return;
    }
    match (direction, client) {
        (Direction::Download, _) => { let _ = tokio::fs::remove_file(&part.path).await; }
        (Direction::Upload, Some(client)) => remove(client, &part.path).await,
        (Direction::Upload, None) => {}
    }
}

/// A copy that was broken off closes its files once the server has worked through what is
/// under way, and a server on Windows does not delete a file that is still open.
async fn remove(client: &SftpClient, path: &str) {
    for pause in [100, 200, 400, 800, 1600, 3200, 6400, 0] {
        match client.remove_file(path).await {
            Err(error) if !not_found(&error) && !error.is_temporary() && pause > 0 => tokio::time::sleep(Duration::from_millis(pause)).await,
            _ => return,
        }
    }
}

/// Put `new` in the place of `target`.
async fn swap(client: &SftpClient, new: &str, target: &str) -> Result<(), String> {
    // In one step, so that the name is never without a file.
    if client.can_replace() && client.replace(new, target).await.is_ok() { return Ok(()); }
    let Err(error) = client.rename(new, target).await else { return Ok(()); };
    // Most servers do not rename onto a file that exists: move it aside first.
    let Ok(old) = client.lstat(target).await else { return Err(text(error)); };
    if old.is_dir() { return Err("a folder with this name exists".into()); }
    let aside = join_remote(&parent_remote(target), &part_name(target.rsplit('/').next().unwrap_or_default())?);
    client.rename(target, &aside).await.map_err(text)?;
    if let Err(error) = client.rename(new, target).await {
        return Err(match client.rename(&aside, target).await {
            Ok(()) => text(error),
            Err(_) => format!("{error}; the file that was there is now {aside}"),
        });
    }
    let _ = client.remove_file(&aside).await;
    Ok(())
}

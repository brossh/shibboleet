//! The queue on disk, so that a restart does not lose what was not finished.
//! It holds names and sizes of files, no contents and no passwords.

use std::path::Path;

use super::copy::Part;
use super::folder::FolderWork;
use super::*;

/// Older entries belong to servers nobody connects to any more.
const KEPT: Duration = Duration::from_secs(60 * 24 * 3600);
/// A job that is new, paused or done must not be forgotten by a crash.
const STATE_WITHIN: Duration = Duration::from_secs(2);
/// An old offset costs no more than copying a little again.
const PROGRESS_WITHIN: Duration = Duration::from_secs(10);

/// What the file does not know yet, and since when.
#[derive(Debug, Default)]
pub(super) struct Unsaved { state: Option<Instant>, progress: Option<Instant> }

impl Unsaved {
    fn due(&self) -> Option<Instant> {
        let (state, progress) = (self.state.map(|since| since + STATE_WITHIN), self.progress.map(|since| since + PROGRESS_WITHIN));
        [state, progress].into_iter().flatten().min()
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    server: String,
    direction: Direction,
    local: PathBuf,
    /// The other server, if `local` is a path there and not on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    other_server: Option<String>,
    remote: String,
    if_exists: IfExists,
    #[serde(default)]
    folder: bool,
    #[serde(default)]
    state: StoredState,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    done: u64,
    #[serde(default)]
    part: Option<Part>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parts: Vec<(String, Part, u64)>,
    created: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredState {
    #[default]
    Waiting,
    Paused,
    TargetExists,
    Failed(String),
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    jobs: Vec<Stored>,
}

/// How the names of new lists begin that are not complete yet.
fn unfinished(path: &Path) -> String { format!("{}.new-", path.file_name().unwrap_or_default().to_string_lossy()) }

/// Write the new list next to the old one, which stays until this one is complete.
pub(super) fn prepare(path: &Path, bytes: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    let folder = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(folder)?;
    let mut file = tempfile::Builder::new().prefix(&unfinished(path)).tempfile_in(folder)?;
    platform::fs::restrict(file.path())?;
    std::io::Write::write_all(&mut file, bytes)?;
    // Otherwise a power cut may leave the name of the list on an empty file.
    file.as_file().sync_data()?;
    Ok(file)
}

fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = prepare(path, bytes)?;
    // On Windows a virus scanner may hold the old list for a moment, and at the
    // end of the program there is no later try.
    for wait in [20, 100, 300, 600] {
        match file.persist(path) {
            Ok(_) => return Ok(()),
            Err(e) => file = e.file,
        }
        std::thread::sleep(Duration::from_millis(wait));
    }
    file.persist(path).map(drop).map_err(|e| e.error)
}

/// Delete what a crash left of lists that were never complete.
fn clear_unfinished(path: &Path) {
    let (Some(folder), name) = (path.parent(), unfinished(path)) else { return };
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(&name) { let _ = std::fs::remove_file(entry.path()); }
    }
}

impl TransferQueue {
    /// Read what an earlier run left, and keep the queue in `path` from now on.
    /// Returns the servers with transfers that will go on once they are connected.
    pub fn restore(self: &Arc<Self>, path: PathBuf) -> Result<Vec<(String, usize)>, String> {
        clear_unfinished(&path);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            // It is there: writing a new one over it would lose what it holds.
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let file = bytes.map_or(Ok(File::default()), |bytes| serde_json::from_slice(&bytes));
        let file: File = match file {
            Ok(file) => file,
            Err(e) => {
                // Put aside, so that the next list can be kept again and nothing is lost for good.
                let aside = path.with_extension("broken.json");
                std::fs::rename(&path, &aside).map_err(|e| format!("{}: {e}", path.display()))?;
                *lock(&self.store) = Some(path);
                return Err(format!("{e}. The damaged list is kept as {}", aside.display()));
            }
        };
        *lock(&self.store) = Some(path);
        let mut waiting: Vec<(String, usize)> = Vec::new();
        let mut inner = lock(&self.inner);
        for stored in file.jobs {
            let created = SystemTime::UNIX_EPOCH + Duration::from_secs(stored.created);
            if created.elapsed().is_ok_and(|age| age > KEPT) { continue; }
            let state = match stored.state {
                StoredState::Waiting => {
                    match waiting.iter_mut().find(|(server, _)| *server == stored.server) {
                        Some((_, count)) => *count += 1,
                        None => waiting.push((stored.server.clone(), 1)),
                    }
                    JobState::Waiting
                }
                StoredState::Paused => JobState::Paused,
                StoredState::TargetExists if stored.folder => JobState::Waiting,
                StoredState::TargetExists => JobState::TargetExists,
                StoredState::Failed(e) => JobState::Failed(e),
            };
            let far = match stored.other_server {
                Some(server) => match stored.local.to_str() { Some(path) => Some(Far { session_id: 0, server, path: path.to_owned() }), None => continue },
                None => None,
            };
            let id = inner.jobs.add(Job {
                far,
                server: stored.server, state, if_exists: stored.if_exists, size: stored.size, done: stored.done, shown: stored.done, created,
                part: stored.part, folder: stored.folder.then(Default::default),
                earlier: true, ..Job::new(0, stored.direction, stored.local, stored.remote)
            });
            if stored.folder {
                let parts = stored.parts.into_iter().map(|(rel, part, done)| (rel, (part, done))).collect();
                inner.folders.insert(id, Arc::new(Mutex::new(FolderWork::with_parts(parts))));
            }
        }
        drop(inner);
        Ok(waiting)
    }

    /// Something happened that a restart must know about.
    pub(super) fn mark_dirty(&self) { self.note_unsaved(|unsaved| &mut unsaved.state); }

    /// Only the offsets have moved on.
    pub(super) fn progressed(&self) { self.note_unsaved(|unsaved| &mut unsaved.progress); }

    fn note_unsaved(&self, which: impl Fn(&mut Unsaved) -> &mut Option<Instant>) {
        let mut unsaved = lock(&self.unsaved);
        let since = which(&mut unsaved);
        if since.is_some() { return; }
        *since = Some(Instant::now());
        drop(unsaved);
        // The scheduler sleeps until the list is due, which it did not know yet.
        self.wake.notify_one();
    }

    /// Write the list down on a thread for that if it is time. Otherwise tell when.
    pub(super) fn save_when_due(self: &Arc<Self>) -> Option<Instant> {
        let due = lock(&self.unsaved).due()?;
        if lock(&self.store).is_none() { return None; }
        if Instant::now() < due { return Some(due); }
        if !self.save_planned.swap(true, Ordering::AcqRel) {
            let queue = self.clone();
            self.rt.spawn_blocking(move || {
                queue.save_planned.store(false, Ordering::Release);
                queue.save();
            });
        }
        None
    }

    /// Write the queue down now if something changed since the last time.
    pub fn save(&self) {
        let _turn = lock(&self.saving);
        let Some(path) = lock(&self.store).clone() else { return; };
        // Forgotten before the list is read: what changes from here on is noted again.
        if std::mem::take(&mut *lock(&self.unsaved)).due().is_none() { return; }
        let result = serde_json::to_vec(&self.stored()).map_err(|e| e.to_string())
            .and_then(|bytes| write(&path, &bytes).map_err(|e| e.to_string()));
        if let Err(e) = audit::observe(result, "gui", "save_transfers", file!(), line!()) {
            log::warn!("the transfer queue could not be saved: {e}");
            // A full disk is not free again within a moment: the next try has time.
            self.progressed();
        }
    }

    /// The part of the list that a restart needs. The copies go on meanwhile.
    fn stored(&self) -> File {
        let (jobs, folders) = {
            let mut inner = lock(&self.inner);
            (inner.jobs.snapshot(None), inner.folders.clone())
        };
        // What an agent asked for ends with its connection.
        let kept = jobs.iter().filter(|job| !job.server.is_empty() && job.origin.is_none() && job.far.as_ref().is_none_or(|far| !far.server.is_empty()))
            // JSON is text, and one odd name must not keep the others from being saved.
            .filter(|job| job.local.to_str().is_some());
        let jobs = kept.filter_map(|job| {
            let state = match &job.state {
                JobState::Done => return None,
                JobState::Paused => StoredState::Paused,
                JobState::TargetExists => StoredState::TargetExists,
                JobState::Failed(e) => StoredState::Failed(e.clone()),
                JobState::Queued | JobState::Running | JobState::Waiting => StoredState::Waiting,
            };
            Some(Stored {
                server: job.server.clone(), direction: job.direction, local: job.local.clone(), remote: job.remote.clone(),
                other_server: job.far.as_ref().map(|far| far.server.clone()),
                if_exists: job.if_exists, folder: job.folder.is_some(), state, size: job.size, done: job.done, part: job.part.clone(),
                parts: folders.get(&job.id).map(|work| lock(work).open_parts()).unwrap_or_default(),
                created: job.created.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            })
        }).collect();
        File { jobs }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_state_is_written_sooner_than_mere_progress() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let due = |state: Option<u64>, progress: Option<u64>| Unsaved { state: state.map(at), progress: progress.map(at) }.due();
        assert_eq!(due(None, None), None);
        assert_eq!(due(None, Some(0)), Some(at(10)));
        assert_eq!(due(Some(3), Some(0)), Some(at(5)));
        assert_eq!(due(Some(9), Some(0)), Some(at(10)), "it is written once for both");
    }

    #[cfg(windows)]
    #[test]
    fn a_list_that_somebody_reads_for_a_moment_is_replaced_all_the_same() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("transfers.json");
        write(&path, b"old").unwrap();
        // Shared for reading only, as some scanners open a file.
        let reader = std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        assert!(prepare(&path, b"new").unwrap().persist(&path).is_err(), "it cannot be replaced meanwhile");
        let moment = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(30)); drop(reader); });
        write(&path, b"new").unwrap();
        moment.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1, "nothing is left over");
    }
}

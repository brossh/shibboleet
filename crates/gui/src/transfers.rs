//! The transfer queue: several files at a time for every connection, folders as
//! one job, and unfinished work that goes on after a lost connection or a restart.

mod copy;
mod folder;
pub use folder::plain_name;
mod ftp;
mod list;
mod meter;
mod store;
mod net;
mod origin;
mod way;

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime};

use ftp_client::FtpClient;
use futures::{FutureExt, StreamExt};
use oxideterm_parts::retry::{calculate_backoff, error_is_connection_unavailable, error_is_not_found, error_is_permission_denied, RetryConfig};
use serde::{Deserialize, Serialize};
use ssh_transport::bulk::{Connect, Demand, Lanes, FILE_WEIGHT, SMALL};
use ssh_transport::SshSession;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub use copy::correct_on_server;
pub(crate) use copy::{look_here, Here};
use copy::{Copied, Ending, Listed, OneFile, Part, Source};
pub use folder::FolderInfo;
use folder::FolderWork;
use list::{Entry, Jobs, Lane};
use meter::{Dial, Flow, Meter, Rest};
pub use meter::Summary;
use crate::remote_fs::{Place, RemoteFilesystem};
use way::{Channel, Way};

/// How many files one connection copies at the same time.
pub const PARALLEL: std::ops::RangeInclusive<usize> = 1..=8;
pub const PARALLEL_DEFAULT: usize = 3;
/// How many connections of its own the copying may open to one server.
pub const CONNECTIONS: std::ops::RangeInclusive<usize> = 0..=8;
pub const CONNECTIONS_DEFAULT: usize = 4;
/// Small files that were chosen one by one: each of them mostly waits for the line, so many
/// go at once, as in a folder. But not more than a slow line carries in a few seconds.
const SMALL_AT_ONCE: usize = 64;
const SMALL_TOGETHER: u64 = 8 * SMALL;
/// So often a copy is tried again after errors of the connection that is still
/// there. Together the tries last longer than it takes to notice a dead one, and
/// then the job waits for the next connection instead of failing.
pub const TRIES: u32 = 5;
/// The clock that turns the numbers of all running copies into what a person reads.
const TICK: Duration = Duration::from_millis(100);
/// How long a pause waits for files that are complete and only need their name.
const LAST_STEP: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IfExists {
    #[default]
    Ask,
    Overwrite,
    Fail,
}

impl IfExists {
    pub const ALL: [IfExists; 3] = [IfExists::Ask, IfExists::Overwrite, IfExists::Fail];


    pub fn icon(self) -> &'static str {
        match self { Self::Ask => crate::icons::HELP, Self::Overwrite => crate::icons::SHIELD, Self::Fail => crate::icons::XMARK }
    }
}

#[cfg(feature = "smb")]
fn smb_outcome(result: Result<Option<JobState>, String>, cancelled: bool) -> Option<Result<Option<JobState>, String>> {
    if cancelled && !matches!(&result, Ok(None) | Ok(Some(JobState::Failed(_)))) {
        None
    } else {
        Some(result)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Paused,
    Running,
    /// Its connection is gone; it goes on when the server is connected again.
    Waiting,
    Done,
    Failed(String),
    TargetExists,
}

impl JobState {
    pub fn finished(&self) -> bool { matches!(self, JobState::Done | JobState::Failed(_)) }
}

/// The other server of a copy between two of them. It takes the place of this computer: an
/// upload comes from it and a download goes to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Far {
    pub session_id: u64,
    /// Its profile, as [`Job::server`].
    pub server: String,
    pub path: String,
}

impl Far {
    /// It is filed under the right name when the job is added.
    pub fn new(session_id: u64, path: String) -> Self { Self { session_id, server: String::new(), path } }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: u64,
    pub session_id: u64,
    /// The profile of the connection; empty if there is none to come back to.
    pub server: String,
    pub direction: Direction,
    /// With another server instead of this computer it only repeats the path there.
    pub local: PathBuf,
    pub far: Option<Far>,
    pub remote: String,
    pub state: JobState,
    pub if_exists: IfExists,
    pub size: Option<u64>,
    pub done: u64,
    pub created: SystemTime,
    pub elapsed: Duration,
    pub speed: f64,
    pub origin: Option<String>,
    pub unseen: bool,
    /// Set for a job that copies a whole folder.
    pub folder: Option<FolderInfo>,
    /// Windows line endings were taken out of a script on the way to the server.
    pub corrected: bool,
    /// It ended in an earlier run of the program.
    pub earlier: bool,
    /// Bytes for the bar. A copy that goes on repeats a little, and `done` is a
    /// bit lower for that time; the bar waits instead of jumping back.
    pub shown: u64,
    /// It is running, but nothing has moved for this long.
    pub stalled: Option<Duration>,
    /// The connection failed: which try comes next, of [`TRIES`], and how soon.
    pub retry: Option<(u32, Duration)>,
    /// What it is busy with while it is running but no bytes move, and why it
    /// has to be tried again.
    pub note: Option<Arc<str>>,
    left: Option<u64>,
    /// What was decided for all files that exist, before this one had its turn.
    later: Option<Decision>,
    part: Option<Part>,
    entry: Entry,
}

impl Job {
    fn new(session_id: u64, direction: Direction, local: PathBuf, remote: String) -> Self {
        Self {
            id: 0, session_id, server: String::new(), direction, local, far: None, remote,
            state: JobState::Queued, if_exists: IfExists::Ask, size: None, done: 0,
            created: SystemTime::now(), elapsed: Duration::ZERO, speed: 0.0,
            origin: None, unseen: false, folder: None, corrected: false, earlier: false,
            shown: 0, stalled: None, retry: None, note: None, left: None, later: None, part: None, entry: Entry::default(),
        }
    }

    /// The path on this computer, or on the other server with its name.
    /// Whether it fills this computer. With another server it goes to a server either way.
    pub fn lands_here(&self) -> bool { self.direction == Direction::Download && self.far.is_none() }

    pub fn other_side(&self) -> String {
        self.far.as_ref().map_or_else(|| self.local.display().to_string(), |far| {
            if far.server.is_empty() { far.path.clone() } else { format!("{}:{}", crate::core::sudo::server_title(&far.server), far.path) }
        })
    }

    /// Whether it needs this connection.
    pub fn uses(&self, session_id: u64) -> bool { self.session_id == session_id || self.far.as_ref().is_some_and(|far| far.session_id == session_id) }

    /// A copy between two servers is an upload to the one it goes to. The job as such, and
    /// the sessions of its source and its target.
    fn between(&self) -> Option<(Job, u64, u64)> {
        let far = self.far.as_ref()?;
        Some(match self.direction {
            Direction::Upload => (self.clone(), far.session_id, self.session_id),
            Direction::Download => (Self { direction: Direction::Upload, local: self.remote.clone().into(), remote: far.path.clone(), ..self.clone() }, self.session_id, far.session_id),
        })
    }

    pub fn destination_name(&self) -> String {
        if let (Direction::Download, Some(far)) = (self.direction, &self.far) { return far.path.rsplit('/').next().unwrap_or_default().to_owned(); }
        match self.direction {
            Direction::Upload => self.remote.rsplit('/').next().unwrap_or_default().to_owned(),
            Direction::Download => self.local.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }

    /// About how long it will take. This runs down like a clock and is set anew
    /// only when it was clearly wrong.
    pub fn seconds_left(&self) -> Option<u64> { self.left }

    /// The copy does not run any more, and what described it on its way is over.
    fn rest(&mut self) {
        self.speed = 0.0;
        (self.left, self.stalled, self.retry, self.note) = (None, None, None, None);
    }

    /// All that a person can tell apart. A tenth of a second more is nothing new.
    fn looks(&self) -> impl PartialEq {
        (self.done, self.size, self.shown, self.speed, self.elapsed.as_secs(), self.left, self.stalled, self.retry, self.note.clone())
    }

    fn same_destination(&self, other: &Job) -> bool {
        fn on_server(job: &Job) -> Option<(u64, &str)> {
            match (job.direction, &job.far) {
                (Direction::Upload, _) => Some((job.session_id, &job.remote)),
                (Direction::Download, Some(far)) => Some((far.session_id, &far.path)),
                (Direction::Download, None) => None,
            }
        }
        match (on_server(self), on_server(other)) {
            (None, None) => self.local == other.local,
            (one, two) => one == two,
        }
    }

    /// What becomes of an unfinished job when its connection ends.
    fn without_connection(&self) -> JobState {
        if self.server.is_empty() || self.origin.is_some() || self.far.as_ref().is_some_and(|far| far.server.is_empty()) { JobState::Failed(CLOSED.into()) } else { JobState::Waiting }
    }
}

const CLOSED: &str = "the session is closed";

/// One file or folder for [`TransferQueue::enqueue_many`].
#[derive(Debug, Clone)]
pub struct NewJob {
    pub session_id: u64,
    pub direction: Direction,
    pub local: PathBuf,
    /// Another server in the place of this computer; `local` is not used then.
    pub far: Option<Far>,
    pub remote: String,
    pub if_exists: IfExists,
    pub paused: bool,
    /// Copy a folder with everything in it as one job.
    pub folder: bool,
    /// The size of a file as a list shows it. Many small ones go at the same time.
    pub size: Option<u64>,
    /// The agent that asked for it; nobody if the person did.
    pub origin: Option<String>,
}

/// One answer for every file that exists at its destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Policy(IfExists),
    /// Copy it under a new name. A folder has no such answer and still asks.
    KeepBoth,
    /// Leave the file that is there alone and forget the transfer.
    Skip,
}

impl From<IfExists> for Decision {
    fn from(policy: IfExists) -> Self { Self::Policy(policy) }
}

/// A job that is in a new state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub id: u64,
    pub session_id: u64,
    pub direction: Direction,
    pub state: JobState,
    pub local: PathBuf,
    pub remote: String,
}

/// An answer to [`TransferQueue::changes_since`].
#[derive(Debug, Clone)]
pub struct Changes {
    /// Ask with this number the next time.
    pub revision: u64,
    pub jobs: Vec<Change>,
}

pub type SessionLookup = Arc<dyn Fn(u64) -> Option<SshSession> + Send + Sync>;
/// How to open further connections to the server of a session, if that needs nobody.
pub type Connector = Arc<dyn Fn(u64) -> Option<Connect> + Send + Sync>;
type OnChange = Arc<dyn Fn(bool) + Send + Sync>;

/// A copy on its way. It stays here until it has really ended, also if its job
/// was paused or removed meanwhile.
struct Running {
    job: Job,
    /// It goes together with other small files and takes the place of no large one.
    small: bool,
    token: CancellationToken,
    meter: Arc<Meter>,
    dial: Dial,
}

#[derive(Default)]
struct Inner {
    jobs: Jobs,
    running: Vec<Running>,
    /// Files being copied for each connection.
    busy: HashMap<u64, usize>,
    /// What each connection moves with all its jobs, while something runs.
    flows: HashMap<u64, Flow>,
    /// The clock is running.
    ticking: bool,
    /// The profile of each connection.
    servers: HashMap<u64, String>,
    folders: HashMap<u64, Arc<Mutex<FolderWork>>>,
    /// The channels that carry the files of a connection.
    lanes: HashMap<u64, Lanes>,
    /// What small files of a connection still need the channels for.
    demands: HashMap<(u64, Direction), Weak<Demand>>,
    /// Windows of FTP servers, which have no session.
    ftp: HashMap<u64, FtpClient>,
    /// Windows of all other servers without a session, for copies to and from other servers.
    net: HashMap<u64, Arc<RemoteFilesystem>>,
    /// How the servers without a session are called. The names stay for the list of transfers.
    titles: HashMap<u64, String>,
    /// How to connect to them once more, as long as their windows are open.
    places: HashMap<u64, Place>,
    #[cfg(feature = "smb")]
    smb_clients: HashMap<u64, std::sync::Weak<crate::smb_transfer::SmbTransfer>>,
}

/// What a job that is gone left behind.
struct Leftover {
    session_id: u64,
    direction: Direction,
    part: Option<Part>,
    work: Option<Arc<Mutex<FolderWork>>>,
    way: Option<Way>,
    /// The file or folder it comes from, or goes to on this computer.
    local: PathBuf,
    /// The session and the channels of the other server, if it comes from one.
    from: Option<(u64, Option<Way>)>,
}

impl Leftover {
    async fn clear(self) {
        // What the copy has sent may still arrive, even after its files were deleted.
        if let Some(Way::Ssh(lanes)) = &self.way { lanes.worked_through().await; }
        let channel = match &self.way { Some(way) => way.channel(true).await.ok(), None => None };
        let source = Source { path: &self.local, on: self.from.as_ref().and_then(|(_, way)| way.as_ref()) };
        if let Some(part) = &self.part { Channel::discard(channel.as_ref(), self.direction, part, Some(source)).await; }
        if let Some(work) = self.work { TransferQueue::discard_folder(work, channel.as_ref(), self.direction, source).await; }
    }
}

/// What follows from a change once the list is not locked any more.
#[derive(Default)]
struct After {
    leftovers: Vec<Leftover>,
    /// Folders whose numbers have to be shown again.
    folders: Vec<(u64, Arc<Mutex<FolderWork>>)>,
}

impl Inner {
    fn is_smb(&self, session_id: u64) -> bool {
        #[cfg(feature = "smb")]
        return self.smb_clients.contains_key(&session_id);
        #[cfg(not(feature = "smb"))]
        { let _ = session_id; false }
    }

    /// Copied by the client of the share itself, not as a stream.
    fn goes_to_share(&self, job: &Job) -> bool { job.far.is_none() && self.is_smb(job.session_id) }

    /// The way the files of this connection take, if it is open already.
    fn way(&self, session_id: u64) -> Option<Way> {
        let ftp = self.ftp.get(&session_id).cloned().map(Way::Ftp);
        ftp.or_else(|| self.net.get(&session_id).cloned().map(Way::Net)).or_else(|| self.lanes.get(&session_id).cloned().map(Way::Ssh))
    }

    /// The window of a server without a session is open and connected.
    fn has_window(&self, id: u64) -> bool { self.places.contains_key(&id) && (self.ftp.contains_key(&id) || self.net.contains_key(&id)) }

    fn job(&self, id: u64) -> Result<&Job, QueueError> { self.jobs.get(id).ok_or(QueueError::NoSuchJob) }

    fn ids(&self, wanted: impl Fn(&Job) -> bool) -> Vec<u64> {
        self.jobs.iter().filter(|job| wanted(job)).map(|job| job.id).collect()
    }

    fn cancel(&self, id: u64) -> bool {
        let running = self.running.iter().find(|r| r.job.id == id);
        if let Some(running) = running { running.token.cancel(); }
        running.is_some()
    }

    fn is_small(&self, job: &Job) -> bool {
        job.folder.is_none() && !self.goes_to_share(job) && job.size.is_some_and(|size| size <= SMALL)
    }

    fn has_room_for_small(&self, job: &Job) -> bool {
        let others = self.running.iter().filter(|run| run.small && run.job.session_id == job.session_id);
        let (files, bytes) = others.fold((0, 0), |(files, bytes), run| (files + 1, bytes + run.job.size.unwrap_or(0)));
        files < SMALL_AT_ONCE && bytes + job.size.unwrap_or(0) <= SMALL_TOGETHER
    }

    fn has_room(&self, lane: &Lane, limit: usize) -> bool {
        let mut others = self.running.iter().filter(|r| r.job.session_id == lane.session_id);
        if self.is_smb(lane.session_id) && !lane.far { return !others.any(|r| r.job.direction == lane.direction); }
        if lane.folder { return others.filter(|r| r.job.folder.is_some()).count() < limit; }
        self.busy.get(&lane.session_id).copied().unwrap_or(0) < limit
    }

    /// What has to be cleared up after a job that will not go on.
    fn leftover(&self, job: &Job, part: Option<Part>, work: Option<Arc<Mutex<FolderWork>>>) -> Leftover {
        match job.between() {
            None => Leftover { session_id: job.session_id, direction: job.direction, part, work, way: self.way(job.session_id), local: job.local.clone(), from: None },
            Some((job, from, to)) => Leftover {
                session_id: to, direction: job.direction, part, work, way: self.way(to), local: job.local, from: Some((from, self.way(from))),
            },
        }
    }

    fn add(&mut self, new: NewJob) -> u64 {
        let far = new.far.map(|far| Far { server: self.servers.get(&far.session_id).cloned().unwrap_or_default(), ..far });
        let local = far.as_ref().map_or(new.local, |far| far.path.clone().into());
        let id = self.jobs.add(Job {
            server: self.servers.get(&new.session_id).cloned().unwrap_or_default(),
            state: if new.paused { JobState::Paused } else { JobState::Queued },
            if_exists: new.if_exists, folder: new.folder.then(FolderInfo::default), size: new.size.filter(|_| !new.folder),
            unseen: new.origin.is_some(), origin: new.origin,
            far,
            ..Job::new(new.session_id, new.direction, local, new.remote)
        });
        if new.folder { self.folders.insert(id, Arc::default()); }
        id
    }

    fn pause(&mut self, id: u64) -> Result<(), QueueError> {
        if !matches!(self.job(id)?.state, JobState::Queued | JobState::Running | JobState::Waiting) {
            return Err(QueueError::NotApplicable("only a queued or running transfer can be paused"));
        }
        self.jobs.change(id, |job| job.state = JobState::Paused);
        self.cancel(id);
        Ok(())
    }

    fn start(&mut self, id: u64) -> Result<(), QueueError> {
        if !matches!(self.job(id)?.state, JobState::Paused | JobState::TargetExists | JobState::Failed(_)) {
            return Err(QueueError::NotApplicable("only a paused, failed or waiting transfer can be started"));
        }
        if let Some(work) = self.folders.get(&id) { lock(work).again(); }
        self.jobs.change(id, |job| {
            match job.state {
                JobState::TargetExists => job.if_exists = IfExists::Overwrite,
                // The partial file is kept: the copy goes on where it stopped.
                JobState::Failed(_) if job.part.is_none() && job.folder.is_none() => (job.done, job.shown) = (0, 0),
                _ => {}
            }
            job.earlier = false;
            job.state = JobState::Queued;
        });
        Ok(())
    }

    fn rename(&mut self, id: u64) -> Result<(), QueueError> {
        let job = self.job(id)?;
        if job.state != JobState::TargetExists || job.folder.is_some() {
            return Err(QueueError::NotApplicable("only a transfer waiting for its destination can be renamed"));
        }
        let original = job.destination_name();
        if original.is_empty() || matches!(original.as_str(), "." | "..") {
            return Err(QueueError::NotApplicable("the destination has no file name"));
        }
        let name = format!("{}_{}", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S-%3f"), original);
        self.jobs.change(id, |job| {
            match job.direction {
                Direction::Upload => {
                    job.remote = ssh_transport::sftp::join_remote(&ssh_transport::sftp::parent_remote(&job.remote), &name);
                }
                Direction::Download => match &mut job.far {
                    Some(far) => {
                        far.path = ssh_transport::sftp::join_remote(&ssh_transport::sftp::parent_remote(&far.path), &name);
                        job.local = far.path.clone().into();
                    }
                    None => job.local.set_file_name(name),
                },
            }
            // Renaming starts a fresh destination and must never confirm overwrite.
            job.if_exists = IfExists::Ask;
            if job.part.is_none() { (job.done, job.shown) = (0, 0); }
            job.size = None;
            job.elapsed = Duration::ZERO;
            job.state = JobState::Queued;
        });
        Ok(())
    }

    fn leave_existing(&mut self, id: u64, after: &mut After) -> Result<(), QueueError> {
        let work = self.folders.get(&id).cloned();
        let (JobState::TargetExists, Some(work)) = (&self.job(id)?.state, work) else {
            return Err(QueueError::NotApplicable("only a folder waiting for a decision can skip files"));
        };
        let state = lock(&work).leave_existing();
        self.jobs.change(id, |job| job.state = state);
        after.folders.push((id, work));
        Ok(())
    }

    fn remove(&mut self, id: u64, after: &mut After) -> Result<(), QueueError> {
        let job = self.jobs.remove(id).ok_or(QueueError::NoSuchJob)?;
        let work = self.folders.remove(&id);
        // A running copy clears up after itself.
        if !self.cancel(id) && (job.part.is_some() || work.is_some()) {
            after.leftovers.push(self.leftover(&job, job.part.clone(), work));
        }
        Ok(())
    }

    /// Do what was decided about a job that met something at its destination.
    fn settle(&mut self, id: u64, decision: Decision, after: &mut After) -> bool {
        let folder = match self.job(id) { Ok(job) if job.state == JobState::TargetExists => job.folder.is_some(), _ => return false };
        match decision {
            Decision::Policy(IfExists::Ask) => false,
            Decision::Policy(policy) => {
                let started = self.start(id).is_ok();
                self.jobs.change(id, |job| job.if_exists = policy);
                started
            }
            Decision::KeepBoth => self.rename(id).is_ok(),
            Decision::Skip if folder => self.leave_existing(id, after).is_ok(),
            Decision::Skip => self.remove(id, after).is_ok(),
        }
    }

    /// The files of this connection cannot go on. Returns how many jobs that stops.
    fn drop_files_of(&mut self, session_id: u64) -> usize {
        self.lanes.remove(&session_id);
        self.demands.retain(|(id, _), _| *id != session_id);
        #[cfg(feature = "smb")]
        self.smb_clients.remove(&session_id);
        let ids = self.ids(|job| job.uses(session_id) && matches!(job.state, JobState::Queued | JobState::Running));
        for id in &ids {
            self.jobs.change(*id, |job| job.state = job.without_connection());
            self.cancel(*id);
        }
        ids.len()
    }
}

pub struct TransferQueue {
    inner: Mutex<Inner>,
    rt: tokio::runtime::Handle,
    /// A job may be ready to run, or the list has to be written down later.
    wake: Arc<Notify>,
    /// A file is finished, so another one of a folder may start.
    freed: Notify,
    parallel: AtomicUsize,
    connections: AtomicUsize,
    sessions: SessionLookup,
    connector: Mutex<Option<Connector>>,
    on_change: Mutex<Option<OnChange>>,
    store: Mutex<Option<PathBuf>>,
    unsaved: Mutex<store::Unsaved>,
    /// One at a time writes the list down.
    saving: Mutex<()>,
    save_planned: AtomicBool,
    #[cfg(test)]
    pretend_free: Mutex<Option<u64>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// An error without the names of files in front of what happened to them.
fn without_paths(error: &str) -> String {
    let begins = |text: &str| text.char_indices().map(|(at, _)| at).find(|at| {
        let (before, rest) = text.split_at(*at);
        let mut rest = rest.chars();
        let drive = rest.next().is_some_and(|c| c.is_ascii_alphabetic()) && rest.next() == Some(':') && matches!(rest.next(), Some('\\' | '/'));
        !before.ends_with(char::is_alphanumeric) && (drive || text[*at..].starts_with(['/', '\\']))
    });
    let mut out = String::new();
    let mut parts = error.split(": ").peekable();
    while let Some(part) = parts.next() {
        let end = if parts.peek().is_some() { begins(part).unwrap_or(part.len()) } else { part.len() };
        out.push_str(&part[..end]);
        if parts.peek().is_some() { out.push_str(": "); }
    }
    out
}

/// Whether trying again can help, because only the connection failed.
fn is_temporary(error: &str) -> bool {
    // A file may be called "timeout.js".
    let error = without_paths(error);
    let error = error.as_str();
    if error_is_permission_denied(error) || error_is_not_found(error) { return false; }
    let lower = error.to_ascii_lowercase();
    error == CLOSED || error_is_connection_unavailable(error)
        || ["session closed", "timed out", "timeout", "early eof", "connection lost", "connection to the server was lost", "connection problem", "channel error"]
            .iter().any(|text| lower.contains(text))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueError {
    NoSuchJob,

    NotApplicable(&'static str),
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QueueError::NoSuchJob => f.write_str("no such transfer"),
            QueueError::NotApplicable(why) => f.write_str(why),
        }
    }
}

/// The right to copy one file; giving it back lets the next one start.
struct Slot<'a> {
    queue: &'a TransferQueue,
    session_id: u64,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if let Some(busy) = lock(&self.queue.inner).busy.get_mut(&self.session_id) { *busy = busy.saturating_sub(1); }
        self.queue.freed.notify_waiters();
        self.queue.wake.notify_one();
    }
}

impl Drop for TransferQueue {
    fn drop(&mut self) {
        self.save();
        // The scheduler sleeps until it is woken, and then sees that the queue is gone.
        self.wake.notify_one();
    }
}

impl TransferQueue {
    pub fn new(rt: &tokio::runtime::Handle, sessions: SessionLookup) -> Arc<Self> {
        let q = Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            rt: rt.clone(),
            wake: Arc::default(),
            freed: Notify::new(),
            parallel: AtomicUsize::new(PARALLEL_DEFAULT),
            connections: AtomicUsize::new(CONNECTIONS_DEFAULT),
            sessions,
            connector: Mutex::new(None),
            on_change: Mutex::new(None),
            store: Mutex::new(None),
            unsaved: Mutex::default(),
            saving: Mutex::new(()),
            save_planned: AtomicBool::new(false),
            #[cfg(test)]
            pretend_free: Mutex::new(None),
        });
        rt.spawn(Self::schedule(Arc::downgrade(&q), q.wake.clone()));
        q
    }

    /// Start what is ready and write the list down when it is due. Between two
    /// events this sleeps; a queue where nothing happens costs nothing.
    async fn schedule(queue: Weak<Self>, wake: Arc<Notify>) {
        loop {
            let due = {
                let Some(queue) = queue.upgrade() else { return };
                queue.start_ready();
                queue.save_when_due()
            };
            match due {
                Some(at) => { let _ = tokio::time::timeout_at(at.into(), wake.notified()).await; }
                None => wake.notified().await,
            }
        }
    }

    fn start_ready(self: &Arc<Self>) {
        let mut started = false;
        while let Some((job, small, token, meter)) = self.next_job() {
            let queue = self.clone();
            self.rt.spawn(async move { queue.run(job, small, token, &meter).await });
            started = true;
        }
        if started {
            self.start_clock();
            self.changed(true);
        }
    }

    fn start_clock(self: &Arc<Self>) {
        if std::mem::replace(&mut lock(&self.inner).ticking, true) { return; }
        let queue = Arc::downgrade(self);
        self.rt.spawn(async move {
            // The first looks come sooner: a person who starts a copy sees it move at once.
            let mut wait = TICK / 10;
            loop {
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(TICK);
                let Some(queue) = queue.upgrade() else { return };
                match queue.tick(Instant::now()) {
                    None => return,
                    Some(true) => { queue.progressed(); queue.tell(false); }
                    Some(false) => {}
                }
            }
        });
    }

    /// Turn what the copies counted into what a person reads, for all of them in
    /// one go. False if nobody could see a difference, `None` if nothing runs.
    fn tick(&self, now: Instant) -> Option<bool> {
        let mut guard = lock(&self.inner);
        let Inner { jobs, running, flows, ticking, .. } = &mut *guard;
        // Between two files there may be a moment when nothing runs.
        if running.is_empty() && jobs.ready().next().is_none() {
            *ticking = false;
            flows.clear();
            return None;
        }
        let mut seen = false;
        let mut rests: HashMap<u64, Rest> = HashMap::new();
        for run in running {
            let flow = flows.entry(run.job.session_id).or_insert_with(|| Flow::new(now));
            let rest = rests.entry(run.job.session_id).or_default();
            seen |= jobs.adjust(run.job.id, |job| {
                if job.state != JobState::Running { return false; }
                let before = job.looks();
                flow.add(run.dial.read(&run.meter, job, now));
                rest.add(job);
                job.looks() != before
            });
        }
        flows.retain(|session_id, _| rests.contains_key(session_id) || jobs.queued(*session_id) != (0, 0));
        for (session_id, flow) in flows {
            let (files, folders) = jobs.queued(*session_id);
            seen |= flow.tick(rests.remove(session_id).unwrap_or_default(), files, folders, now);
        }
        Some(seen)
    }

    /// Called with true for new states and with false for progress; that at most
    /// once per tick for all jobs together. The list is never locked meanwhile.
    pub fn set_on_change(&self, f: impl Fn(bool) + Send + Sync + 'static) {
        *lock(&self.on_change) = Some(Arc::new(f));
    }

    fn tell(&self, state: bool) {
        let f = lock(&self.on_change).clone();
        if let Some(f) = f { f(state); }
    }

    /// A new state is told at once. Progress is only noted: the clock tells it.
    fn changed(&self, state: bool) {
        if !state { return self.progressed(); }
        self.mark_dirty();
        self.tell(true);
    }

    /// Change jobs in one go: the list is locked once, the scheduler is woken once
    /// and one notice is given, however many they are.
    fn batch(&self, change: impl FnOnce(&mut Inner, &mut After) -> usize) -> usize {
        let mut after = After::default();
        let count = change(&mut lock(&self.inner), &mut after);
        self.carry_out(after);
        if count > 0 {
            self.wake.notify_one();
            self.changed(true);
        }
        count
    }

    fn one(&self, change: impl FnOnce(&mut Inner, &mut After) -> Result<(), QueueError>) -> Result<(), QueueError> {
        let mut result = Ok(());
        self.batch(|inner, after| { result = change(inner, after); usize::from(result.is_ok()) });
        result
    }

    fn carry_out(&self, mut after: After) {
        for (id, work) in after.folders { self.show_folder(id, &work); }
        if after.leftovers.is_empty() { return; }
        // Nothing may have been copied over this connection yet.
        for left in after.leftovers.iter_mut().filter(|left| left.way.is_none() && left.direction == Direction::Upload) {
            left.way = self.way(left.session_id).ok();
        }
        for (session_id, lanes) in after.leftovers.iter_mut().filter_map(|left| left.from.as_mut()).filter(|(_, lanes)| lanes.is_none()) {
            *lanes = self.way(*session_id).ok();
        }
        self.rt.spawn(futures::stream::iter(after.leftovers).for_each_concurrent(8, Leftover::clear));
    }

    fn parallel(&self) -> usize { self.parallel.load(Ordering::Relaxed) }

    /// How many files one connection may copy at the same time.
    pub fn set_parallel(&self, files: usize) {
        self.parallel.store(files.clamp(*PARALLEL.start(), *PARALLEL.end()), Ordering::Relaxed);
        self.freed.notify_waiters();
        self.wake.notify_one();
    }

    /// How many connections of its own the copying may open to one server. With none it
    /// uses only the one the person has opened.
    pub fn set_connections(&self, most: usize) {
        let most = most.clamp(*CONNECTIONS.start(), *CONNECTIONS.end());
        self.connections.store(most, Ordering::Relaxed);
        for lanes in lock(&self.inner).lanes.values() { lanes.set_most(most); }
    }

    /// Without this all files go over the connection of the session itself.
    pub fn set_connector(&self, connector: Connector) { *lock(&self.connector) = Some(connector); }

    /// Connections and channels that are open for the files of a session.
    pub fn open_for(&self, session_id: u64) -> (usize, usize) {
        let lanes = lock(&self.inner).lanes.get(&session_id).cloned();
        lanes.map_or((0, 0), |lanes| lanes.open_now())
    }

    /// A copy of the whole list. Whoever looks often takes [`Self::all`].
    pub fn jobs(&self) -> Vec<Job> { self.all().to_vec() }

    /// All jobs in their order. It is the same `Arc` as long as nothing changes,
    /// and only the jobs that changed are copied for a new one.
    pub fn all(&self) -> Arc<Vec<Job>> { lock(&self.inner).jobs.snapshot(None) }

    /// Like [`Self::all`], but the jobs of one connection only.
    pub fn snapshot(&self, session_id: u64) -> Arc<Vec<Job>> { lock(&self.inner).jobs.snapshot(Some(session_id)) }

    /// This grows with every change of any job.
    pub fn revision(&self) -> u64 { lock(&self.inner).jobs.revision() }

    /// Every job that got a new state after `revision`, once and with its state of
    /// now. Jobs that were removed are not listed.
    pub fn changes_since(&self, revision: u64) -> Changes {
        let inner = lock(&self.inner);
        Changes { revision: inner.jobs.revision(), jobs: inner.jobs.turned_since(revision) }
    }

    /// What all transfers of a connection do together. Its speed also counts
    /// files that were finished between two looks at the list.
    pub fn summary(&self, session_id: u64) -> Summary {
        let inner = lock(&self.inner);
        let (files, folders) = inner.jobs.queued(session_id);
        let running = inner.running.iter().filter(|run| run.job.session_id == session_id)
            .filter(|run| inner.jobs.get(run.job.id).is_some_and(|job| job.state == JobState::Running)).count();
        Summary { running, queued: files + folders, ..inner.flows.get(&session_id).map(|flow| flow.summary).unwrap_or_default() }
    }

    pub fn tag_origin(&self, id: u64, origin: String) {
        self.update(id, |job| { job.origin = Some(origin); job.unseen = true; });
    }

    pub fn mark_seen(&self, id: u64) { self.update(id, |job| job.unseen = false); }

    pub fn enqueue(&self, session_id: u64, direction: Direction, local: PathBuf, remote: String, if_exists: IfExists, paused: bool) -> u64 {
        self.add(NewJob { session_id, direction, local, far: None, remote, if_exists, paused, folder: false, size: None, origin: None })
    }

    /// Copy a folder with everything in it as one job.
    pub fn enqueue_folder(&self, session_id: u64, direction: Direction, local: PathBuf, remote: String, if_exists: IfExists, paused: bool) -> u64 {
        self.add(NewJob { session_id, direction, local, far: None, remote, if_exists, paused, folder: true, size: None, origin: None })
    }

    fn add(&self, job: NewJob) -> u64 { self.enqueue_many(vec![job]).pop().unwrap_or_default() }

    /// Add all of them at the end of the list. The ids are in the same order.
    pub fn enqueue_many(&self, jobs: Vec<NewJob>) -> Vec<u64> {
        let mut ids = Vec::with_capacity(jobs.len());
        self.batch(|inner, _| { ids.extend(jobs.into_iter().map(|job| inner.add(job))); ids.len() });
        ids
    }

    /// `server` is connected as `session_id`: what an earlier connection of it,
    /// or an earlier run of the program, left unfinished goes on here.
    pub fn adopt(&self, server: &str, session_id: u64) -> usize {
        let mut goes_on = 0;
        self.batch(|inner, _| {
            inner.servers.insert(session_id, server.to_owned());
            if server.is_empty() { return 0; }
            let windows: HashSet<u64> = inner.places.keys().copied().filter(|id| inner.has_window(*id)).collect();
            let is_there = |id: u64| windows.contains(&id) || (self.sessions)(id).is_some();
            let mut gone: HashMap<u64, bool> = HashMap::new();
            let mut is_gone = |session_id: u64| *gone.entry(session_id).or_insert_with(|| !is_there(session_id));
            let mut is_old = |of: &str, id: u64| of == server && id != session_id && is_gone(id);
            let mut ids = inner.ids(|job| job.origin.is_none());
            ids.retain(|id| inner.jobs.get(*id).is_some_and(|job| {
                is_old(&job.server, job.session_id) || job.far.as_ref().is_some_and(|far| is_old(&far.server, far.session_id))
            }));
            for id in &ids {
                inner.jobs.change(*id, |job| {
                    if is_old(&job.server, job.session_id) { job.session_id = session_id; }
                    if let Some(far) = job.far.as_mut().filter(|far| is_old(&far.server, far.session_id)) { far.session_id = session_id; }
                    // Between two servers both have to be there.
                    let other = job.far.as_ref().map(|far| if far.session_id == session_id { job.session_id } else { far.session_id });
                    if job.state == JobState::Waiting && other.is_none_or(|other| other == session_id || is_there(other)) {
                        job.state = JobState::Queued;
                        goes_on += 1;
                    }
                });
            }
            ids.len()
        });
        goes_on
    }

    /// A profile has a new name; its transfers belong to it still.
    pub fn rename_server(&self, old: &str, new: &str) {
        let mut inner = lock(&self.inner);
        let as_root = crate::core::sudo::root_server;
        for (old, new) in [(old.to_owned(), new.to_owned()), (as_root(old), as_root(new))] {
            for id in inner.ids(|job| job.server == old || job.far.as_ref().is_some_and(|far| far.server == old)) {
                inner.jobs.change(id, |job| {
                    if job.server == old { job.server = new.clone(); }
                    if let Some(far) = job.far.as_mut().filter(|far| far.server == old) { far.server = new.clone(); }
                });
            }
            for server in inner.servers.values_mut().filter(|server| **server == old) { *server = new.clone(); }
        }
        drop(inner);
        self.mark_dirty();
    }

    pub fn pause(&self, id: u64) -> Result<(), QueueError> { self.one(|inner, _| inner.pause(id)) }

    pub fn start(&self, id: u64) -> Result<(), QueueError> { self.one(|inner, _| inner.start(id)) }

    pub fn remove(&self, id: u64) -> Result<(), QueueError> { self.one(|inner, after| inner.remove(id, after)) }

    /// Pause those that are queued, running or waiting. Returns how many that were.
    pub fn pause_ids(&self, ids: &[u64]) -> usize {
        self.batch(|inner, _| ids.iter().filter(|id| inner.pause(**id).is_ok()).count())
    }

    /// Start those that are paused or failed, and replace the files of those that
    /// wait because their target exists. Returns how many that were.
    pub fn start_ids(&self, ids: &[u64]) -> usize {
        self.batch(|inner, _| ids.iter().filter(|id| inner.start(**id).is_ok()).count())
    }

    /// Take them out of the list, stop those that run and delete their partial files.
    pub fn remove_ids(&self, ids: &[u64]) -> usize {
        self.batch(|inner, after| ids.iter().filter(|id| inner.remove(**id, after).is_ok()).count())
    }

    /// Try everything of this connection that failed once more.
    pub fn retry_failed(&self, session_id: u64) {
        self.batch(|inner, _| {
            let ids = inner.ids(|job| job.session_id == session_id && matches!(job.state, JobState::Failed(_)));
            ids.into_iter().filter(|id| inner.start(*id).is_ok()).count()
        });
    }

    /// The same answer for all transfers of a connection in one direction: those
    /// that wait for it, and those that may still find a file at their destination
    /// and would ask then. Returns how many it was given to.
    pub fn decide_all(&self, session_id: u64, direction: Direction, decision: impl Into<Decision>) -> usize {
        let decision = decision.into();
        self.batch(|inner, after| {
            let mut ids = inner.ids(|job| job.session_id == session_id && job.direction == direction && !job.state.finished()
                && (job.state == JobState::TargetExists || job.if_exists == IfExists::Ask));
            ids.retain(|id| {
                if inner.settle(*id, decision, after) { return true; }
                inner.jobs.change(*id, |job| match decision {
                    _ if job.state == JobState::TargetExists => false,
                    Decision::Policy(policy) => { (job.if_exists, job.later) = (policy, None); true }
                    decision => { job.later = Some(decision); true }
                }).unwrap_or(false)
            });
            ids.len()
        })
    }

    /// Leave the files of a folder alone that exist at the destination.
    pub fn skip_existing(&self, id: u64) -> Result<(), QueueError> { self.one(|inner, after| inner.leave_existing(id, after)) }

    pub fn rename_with_timestamp(&self, id: u64) -> Result<(), QueueError> { self.one(|inner, _| inner.rename(id)) }

    pub fn pause_all(&self, direction: Direction) {
        self.batch(|inner, _| {
            let ids = inner.ids(|job| job.direction == direction && matches!(job.state, JobState::Queued | JobState::Running));
            ids.into_iter().filter(|id| inner.pause(*id).is_ok()).count()
        });
    }

    pub fn start_all(&self, direction: Direction) {
        self.batch(|inner, _| {
            let ids = inner.ids(|job| job.direction == direction && job.state == JobState::Paused);
            ids.into_iter().filter(|id| inner.start(*id).is_ok()).count()
        });
    }

    pub fn set_if_exists(&self, id: u64, policy: IfExists) -> Result<(), QueueError> {
        self.one(|inner, _| {
            if inner.job(id)?.state == JobState::Running { return Err(QueueError::NotApplicable("a running transfer keeps its policy")); }
            inner.jobs.change(id, |job| (job.if_exists, job.later) = (policy, None));
            Ok(())
        })
    }

    pub fn clear_finished(&self, direction: Direction) {
        self.batch(|inner, after| {
            let ids = inner.ids(|job| job.direction == direction && job.state.finished());
            ids.into_iter().filter(|id| inner.remove(*id, after).is_ok()).count()
        });
    }

    /// Move a job up or down among those of its connection and direction.
    pub fn shift(&self, id: u64, delta: i32) -> Result<(), QueueError> {
        let mut known = true;
        self.batch(|inner, _| inner.jobs.shift(id, delta).map(usize::from).unwrap_or_else(|| { known = false; 0 }));
        if known { Ok(()) } else { Err(QueueError::NoSuchJob) }
    }

    pub fn drop_session(&self, session_id: u64) {
        self.batch(|inner, _| inner.drop_files_of(session_id) + inner.drop_files_of(crate::core::sudo::root_id(session_id)));
    }

    #[cfg(feature = "smb")]
    pub(crate) fn register_smb(&self, session_id: u64, client: Arc<crate::smb_transfer::SmbTransfer>) {
        lock(&self.inner).smb_clients.insert(session_id, Arc::downgrade(&client));
    }

    /// The files of this window go over FTP. Several are copied at once, each over a
    /// connection of its own.
    pub(crate) fn register_ftp(&self, session_id: u64, client: FtpClient) {
        lock(&self.inner).ftp.insert(session_id, client);
        self.wake.notify_one();
    }

    /// Files can be copied between this window and other servers.
    pub(crate) fn register_net(&self, session_id: u64, fs: Arc<RemoteFilesystem>) {
        lock(&self.inner).net.insert(session_id, fs);
        self.wake.notify_one();
    }

    pub(crate) fn register_place(&self, session_id: u64, place: Place) {
        let mut inner = lock(&self.inner);
        inner.titles.insert(session_id, place.title.clone());
        inner.places.insert(session_id, place);
    }

    /// The open windows of servers without a session, each server once: number, name,
    /// account and the number it is saved under.
    pub(crate) fn places(&self) -> Vec<(u64, String, String, Option<String>)> {
        let inner = lock(&self.inner);
        let mut places: Vec<_> = inner.places.iter().filter(|(id, _)| inner.has_window(**id))
            .map(|(id, place)| (*id, place.title.clone(), place.backend.account().to_owned(), place.saved.clone())).collect();
        places.sort_by(|a, b| (&a.1, &a.2, &a.3, a.0).cmp(&(&b.1, &b.2, &b.3, b.0)));
        places.dedup_by(|a, b| (&a.1, &a.2, &a.3) == (&b.1, &b.2, &b.3));
        places
    }

    pub(crate) fn place(&self, session_id: u64) -> Option<Place> { lock(&self.inner).places.get(&session_id).cloned() }

    /// The names of both servers of a copy between two, from where and to where.
    pub(crate) fn both_servers(&self, job: &Job) -> Option<[String; 2]> {
        let far = job.far.as_ref()?;
        let inner = lock(&self.inner);
        let [left, right] = [(&far.server, far.session_id), (&job.server, job.session_id)].map(|(server, id)| match inner.titles.get(&id) {
            Some(title) if server.is_empty() => title.clone(),
            _ => crate::core::sudo::server_title(server).to_string(),
        });
        Some(if job.direction == Direction::Upload { [left, right] } else { [right, left] })
    }

    /// Whether something that needs this connection is not finished.
    pub(crate) fn needs(&self, session_id: u64) -> bool {
        lock(&self.inner).jobs.iter().any(|job| job.uses(session_id) && !job.state.finished())
    }

    /// How many logins an FTP server may see at the same time. One of them carries only one
    /// file, so it takes more of them than over SSH.
    pub(crate) fn ftp_connections(&self) -> usize { 1 + 2 * self.connections.load(Ordering::Relaxed) }

    /// The window of a server without a session is closed. What is not finished waits
    /// if the server is saved. Otherwise it goes with the window: nobody could connect again for
    /// it, not even to try once more what failed.
    pub(crate) fn close_network(self: &Arc<Self>, session_id: u64) {
        let mut ids = Vec::new();
        self.batch(|inner, _| {
            inner.places.remove(&session_id);
            #[cfg(feature = "smb")]
            inner.smb_clients.remove(&session_id);
            ids = inner.ids(|job| job.uses(session_id) && job.state != JobState::Done && (!job.state.finished() || job.part.is_some() || job.folder.is_some()));
            let count = ids.len();
            for id in &ids { inner.cancel(*id); }
            ids.retain(|id| inner.jobs.change(*id, |job| {
                let waits = job.without_connection() == JobState::Waiting;
                if waits {
                    if matches!(job.state, JobState::Queued | JobState::Running) { job.state = JobState::Waiting; }
                } else if !job.state.finished() {
                    job.state = JobState::Failed("the window of this server was closed".into());
                }
                !waits
            }).unwrap_or(false));
            count
        });
        let queue = self.clone();
        self.rt.spawn(async move {
            // The copies end at once, but until then they may still leave something behind.
            while lock(&queue.inner).running.iter().any(|run| run.job.uses(session_id)) { tokio::time::sleep(TICK / 10).await; }
            for id in ids { queue.clear_up(id).await; }
            let ftp = {
                let mut inner = lock(&queue.inner);
                inner.net.remove(&session_id);
                inner.ftp.remove(&session_id)
            };
            if let Some(client) = ftp { client.close().await; }
        });
    }

    /// Delete the partial files of a job that will not go on.
    async fn clear_up(&self, id: u64) {
        let left = {
            let inner = lock(&self.inner);
            let Some(job) = inner.jobs.get(id) else { return };
            inner.leftover(job, job.part.clone(), inner.folders.get(&id).cloned())
        };
        left.clear().await;
        self.update(id, |job| job.part = None);
    }

    /// Take the first job for which there is room, in the order of the list.
    fn next_job(&self) -> Option<(Job, bool, CancellationToken, Arc<Meter>)> {
        let limit = self.parallel();
        let mut g = lock(&self.inner);
        // A paused copy may still be ending, and two must not write one file.
        let taken = |job: &&Job| g.running.iter().any(|r| r.job.id == job.id || r.job.same_destination(job));
        let (id, small) = g.jobs.ready().filter_map(|(lane, mut jobs)| {
            let job = jobs.find(|job| !taken(job))?;
            // Whoever wants one file at a time has a reason, such as a weak server.
            let small = limit > 1 && g.is_small(job);
            let room = if small { g.has_room_for_small(job) } else { g.has_room(&lane, limit) };
            room.then_some((job, small))
        }).min_by_key(|(job, _)| job.entry.place).map(|(job, small)| (job.id, small))?;
        g.jobs.change(id, |job| job.state = JobState::Running);
        let job = g.jobs.get(id)?.clone();
        // The slot of a file is taken here, so that no other job gets it first.
        if job.folder.is_none() && !small { *g.busy.entry(job.session_id).or_default() += 1; }
        let (token, meter) = (CancellationToken::new(), Arc::new(Meter::new(job.done, job.size)));
        let mut dial = Dial::new(&job, Instant::now());
        dial.silent = g.goes_to_share(&job);
        g.running.push(Running { job: job.clone(), small, token: token.clone(), meter: meter.clone(), dial });
        Some((job, small, token, meter))
    }

    /// Small files of one connection ask for channels together. Each of them alone is not
    /// worth one, all that wait may be.
    fn demand(&self, job: &Job, session_id: u64, direction: Direction, way: &Way) -> Option<Arc<Demand>> {
        let mut inner = lock(&self.inner);
        let left = (inner.jobs.queued(job.session_id).0 + SMALL_AT_ONCE) as u64 * FILE_WEIGHT;
        let demand = inner.demands.entry((session_id, direction)).or_default();
        let shared = demand.upgrade().or_else(|| {
            let new = way.demand(direction == Direction::Upload, left, SMALL_AT_ONCE)?;
            *demand = Arc::downgrade(&new);
            Some(new)
        })?;
        shared.set(left);
        Some(shared)
    }

    /// Wait until another file of a folder may be copied.
    async fn slot(&self, session_id: u64) -> Slot<'_> {
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            {
                let limit = self.parallel();
                let mut g = lock(&self.inner);
                let busy = g.busy.entry(session_id).or_default();
                if *busy < limit {
                    *busy += 1;
                    return Slot { queue: self, session_id };
                }
            }
            freed.await;
        }
    }

    /// Change a job from the task that copies it. Speed and time are the business
    /// of the clock: two that measure would show two numbers by turns.
    fn update(&self, id: u64, f: impl FnOnce(&mut Job)) {
        let mut g = lock(&self.inner);
        let mut moved = None;
        g.jobs.change(id, |job| {
            let (before, clock) = ((job.done, job.size), (job.speed, job.elapsed));
            f(job);
            (job.speed, job.elapsed) = clock;
            moved = Some((job.done, job.size)).filter(|now| *now != before);
        });
        let Some((done, size)) = moved else { return };
        if let Some(run) = g.running.iter().find(|run| run.job.id == id) { run.meter.report(done, size); }
    }

    /// The channels for the files of a connection. They stay open for a while after the
    /// last copy, and one that breaks is replaced.
    fn lanes(&self, session_id: u64) -> Result<Lanes, String> {
        let session = (self.sessions)(session_id).ok_or(CLOSED)?;
        // The files of root may be reached with another password by now.
        let known = |inner: &Inner| inner.lanes.get(&session_id).filter(|lanes| lanes.are_for(&session)).cloned();
        if let Some(lanes) = known(&lock(&self.inner)) { return Ok(lanes); }
        let connector = lock(&self.connector).clone();
        let connect = connector.and_then(|connector| connector(session_id));
        let mut inner = lock(&self.inner);
        if let Some(lanes) = known(&inner) { return Ok(lanes); }
        let lanes = Lanes::new(session, connect, self.connections.load(Ordering::Relaxed));
        inner.lanes.insert(session_id, lanes.clone());
        Ok(lanes)
    }

    fn way(&self, session_id: u64) -> Result<Way, String> {
        let open = lock(&self.inner).way(session_id).filter(|way| !matches!(way, Way::Ssh(_)));
        match open {
            Some(way) => Ok(way),
            None => self.lanes(session_id).map(Way::Ssh),
        }
    }

    /// Whether another try over its connections makes sense.
    fn is_connected(&self, job: &Job) -> bool {
        let is_there = |session_id: u64| lock(&self.inner).way(session_id).is_some_and(|way| !matches!(way, Way::Ssh(_))) || (self.sessions)(session_id).is_some();
        is_there(job.session_id) && job.far.as_ref().is_none_or(|far| is_there(far.session_id))
    }

    async fn run(&self, job: Job, small: bool, token: CancellationToken, meter: &Meter) {
        let slot = (job.folder.is_none() && !small).then(|| Slot { queue: self, session_id: job.session_id });
        let part = Mutex::new(job.part.clone());
        let work = lock(&self.inner).folders.get(&job.id).cloned();
        // A mistake in the program must not leave a job that runs for ever.
        let outcome = AssertUnwindSafe(self.copy(&job, small, &part, &token, meter)).catch_unwind().await
            .unwrap_or_else(|_| Some(Err("the transfer ended because of an internal error".into())));
        let after = self.finish(&job, outcome).unwrap_or_else(|()| {
            let part = lock(&part).take();
            After { leftovers: vec![lock(&self.inner).leftover(&job, part, work)], ..After::default() }
        });
        drop(slot);
        self.wake.notify_one();
        self.carry_out(after);
        self.changed(true);
    }

    /// `None` if the person stopped it first.
    async fn copy(&self, job: &Job, small: bool, part: &Mutex<Option<Part>>, token: &CancellationToken, meter: &Meter) -> Option<Result<JobState, String>> {
        #[cfg(feature = "smb")]
        let smb = lock(&self.inner).smb_clients.get(&job.session_id).filter(|_| job.far.is_none()).and_then(std::sync::Weak::upgrade);
        #[cfg(feature = "smb")]
        if let Some(smb) = smb {
            let result = smb.transfer(job, token.clone()).await;
            if matches!(&result, Ok(None)) {
                if let Ok(metadata) = tokio::fs::metadata(&job.local).await {
                    self.update(job.id, |queued| { queued.size = Some(metadata.len()); queued.done = metadata.len(); });
                }
            }
            return smb_outcome(result, token.is_cancelled()).map(|r| r.map(|state| state.unwrap_or(JobState::Done)));
        }
        let ending = Ending::default();
        tokio::select! {
            r = self.persist_through_errors(job, small, part, meter, &ending) => Some(r),
            () = async {
                token.cancelled().await;
                // What is taking its last step may do so, but not for ever.
                let _ = tokio::time::timeout(LAST_STEP, ending.write()).await;
            } => None,
        }
    }

    /// Note how the run of a job ended. Its last numbers, its state and that its
    /// destination is free again are seen together. It is an error if the job was
    /// removed: then its partial file has to be deleted.
    fn finish(&self, job: &Job, outcome: Option<Result<JobState, String>>) -> Result<After, ()> {
        let lost = matches!(&outcome, Some(Err(e)) if is_temporary(e)) && !self.is_connected(job);
        let mut after = After::default();
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        let Some(at) = inner.running.iter().position(|run| run.job.id == job.id) else { return Ok(after); };
        let mut run = inner.running.swap_remove(at);
        // The error of a copy that was stopped on purpose is no news.
        let outcome = outcome.filter(|result| result.is_ok() || !run.token.is_cancelled());
        let decided = inner.jobs.change(job.id, |current| {
            let step = run.dial.take_down(&run.meter, current, Instant::now());
            if let Some(result) = outcome {
                // It may belong to a new connection already.
                let moved = current.session_id != job.session_id || current.far.as_ref().map(|far| far.session_id) != job.far.as_ref().map(|far| far.session_id);
                current.state = match audit::observe(result, "gui", "run", file!(), line!()) {
                    Ok(state) => state,
                    Err(e) if lost => match current.without_connection() {
                        JobState::Failed(_) => JobState::Failed(e),
                        _ if moved => JobState::Queued,
                        waiting => waiting,
                    },
                    Err(e) => JobState::Failed(e),
                };
            }
            if let Some(flow) = inner.flows.get_mut(&job.session_id) { flow.add(step); flow.file_done(current); }
            // It was decided for all while this one was on its way.
            let policy = Some(Decision::Policy(current.if_exists)).filter(|_| current.if_exists != job.if_exists);
            current.later.or(policy)
        });
        match decided {
            None => return Err(()),
            Some(Some(decision)) => { inner.settle(job.id, decision, &mut after); }
            Some(None) => {}
        }
        Ok(after)
    }

    /// Copy, and after an error of the connection go on where the copy stopped.
    async fn persist_through_errors(&self, job: &Job, small: bool, part: &Mutex<Option<Part>>, meter: &Meter, ending: &Ending) -> Result<JobState, String> {
        let config = RetryConfig { max_retries: TRIES as usize, ..RetryConfig::default() };
        let mut job = job.clone();
        let (mut tries, mut furthest) = (0, job.done);
        loop {
            let result = async {
                let between = job.between();
                let (job, from, to) = between.as_ref().map_or((&job, None, job.session_id), |(job, from, to)| (job, Some(*from), *to));
                let (way, from) = (self.way(to)?, from.map(|from| self.way(from).map(|way| (from, way))).transpose()?);
                meter.say(Some("Opening a channel for files"));
                let source = async { if let Some((_, from)) = &from { from.channel(false).await?; } Ok(()) };
                tokio::try_join!(way.channel(job.direction == Direction::Upload), source)?;
                meter.say(None);
                let _demands = small.then(|| (
                    self.demand(job, to, job.direction, &way),
                    from.as_ref().and_then(|(id, from)| self.demand(job, *id, Direction::Download, from)),
                ));
                let from = from.as_ref().map(|(_, from)| from);
                let state = self.transfer(job, &way, from, part, meter, ending).await;
                if small {
                    way.finished();
                    if let Some(from) = from { from.finished(); }
                }
                state
            }.await;
            let error = match result {
                Err(e) if is_temporary(&e) => e,
                other => return other,
            };
            if !self.is_connected(&job) { return Err(error); }
            // Only tries that bring nothing count.
            if meter.done() > furthest { (tries, furthest) = (0, meter.done()); }
            if tries >= TRIES { return Err(error); }
            let wait = calculate_backoff(tries as usize, &config);
            tries += 1;
            meter.wait_for_retry(tries, wait, &error);
            tokio::time::sleep(wait).await;
            meter.goes_on();
            // The person may have decided something meanwhile.
            let Some(now) = lock(&self.inner).jobs.get(job.id).cloned() else { return Err(error); };
            job = Job { done: meter.done(), ..now };
        }
    }

    async fn transfer(&self, job: &Job, way: &Way, from: Option<&Way>, part: &Mutex<Option<Part>>, meter: &Meter, ending: &Ending) -> Result<JobState, String> {
        if job.folder.is_some() { return self.copy_folder(job, way, from, meter, ending).await; }
        let mut progress = |done: u64, total: Option<u64>| meter.report(done, total);
        let note = |new: Option<Part>| {
            *lock(part) = new.clone();
            self.update(job.id, |j| j.part = new);
            self.mark_dirty();
        };
        // Over FTP the list may be old and its time rounded, so it is asked for once more.
        let listed = job.size.filter(|_| matches!(way, Way::Ssh(_))).map(|size| Listed { size, modified: None, free: false });
        let file = OneFile { direction: job.direction, from, local: &job.local, remote: &job.remote, replace: job.if_exists == IfExists::Overwrite, unless_same: false, listed, ending };
        let copied = way.copy(file, job.part.clone(), job.done, &note, &mut progress).await?;
        Ok(match copied {
            Copied::Done(size) | Copied::Corrected(size) => {
                meter.report(size, Some(size));
                self.update(job.id, |j| j.corrected = matches!(copied, Copied::Corrected(_)));
                JobState::Done
            }
            Copied::Exists if job.if_exists == IfExists::Fail => JobState::Failed("the target file exists".into()),
            Copied::Exists => JobState::TargetExists,
        })
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod between_tests;
#[cfg(test)]
mod kinds_tests;
#[cfg(test)]
mod ftp_tests;
#[cfg(test)]
mod speed;

//! A folder in the queue is one job. It copies several files at a time, shows
//! one progress for all of them, and tries only the failed ones again.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use futures::stream::FuturesUnordered;
use ssh_transport::bulk::{Demand, FILE_WEIGHT};
use tokio::sync::Semaphore;

use super::copy::{there, Copied, Ending, Listed, OneFile, Part, Source};
use super::way::Channel;
use super::*;
use crate::mirror::{local_names, remark, walk_local, Node, Tree};

/// What small files on their way may take in memory together, in KiB, and one of them at
/// most.
const IN_MEMORY: u64 = 64 * 1024;
const ONE_IN_MEMORY: u64 = 1024;
/// Folders that are created at the same time.
const FOLDERS_AT_ONCE: usize = 64;
/// How often a file is tried over other channels before the whole job waits for the
/// connection.
const TRIES_OF_A_FILE: u32 = 3;
/// How often the numbers of a folder are counted again for the window.
const SHOWN_EVERY: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq)]
enum ItemState { Todo, Done, Exists, Skipped, Failed(String) }

#[derive(Debug, Clone)]
struct Item {
    /// Below the folder, as the source calls it.
    rel: String,
    /// The same at the destination.
    place: String,
    /// The size of what is there now.
    there: Option<u64>,
    /// The person has seen that a file is in the way of a changed name.
    asked: bool,
    size: u64,
    modified: Option<u64>,
    done: u64,
    state: ItemState,
    part: Option<Part>,
    corrected: bool,
}

impl Item {
    fn may_replace(&self, policy: IfExists) -> bool { policy == IfExists::Overwrite && (self.place == self.rel || self.asked) }
}

#[derive(Debug, Default)]
pub(super) struct FolderWork {
    scanned: bool,
    dirs: Vec<String>,
    /// Those that were at the destination when the files were counted; "" is the folder
    /// itself.
    dirs_there: HashSet<String>,
    items: Vec<Item>,
    /// Names that cannot be copied, such as links.
    skipped: Vec<String>,
    /// Folders of the source nobody could look into, with the reason. They count like files
    /// that failed, so that nobody takes the copy for a whole one.
    lost: Vec<String>,
    /// Names Windows cannot store, and what they became.
    renamed: Vec<(String, String)>,
    free: Option<u64>,
    done: u64,
    /// Partial files from before a restart, by relative name.
    parts: HashMap<String, (Part, u64)>,
}

/// What the window shows about a folder job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderInfo {
    /// False until the files have been counted.
    pub counted: bool,
    pub files: usize,
    pub done: usize,
    pub exists: usize,
    pub failed: usize,
    pub skipped: usize,
    /// Scripts whose line endings were corrected.
    pub corrected: usize,
    /// Names that were changed because Windows cannot store them.
    pub renamed: usize,
    /// Bytes to copy, and what is free at the destination if that is known.
    pub needed: u64,
    pub free: Option<u64>,
    /// A few of the failures, with their reasons.
    pub examples: Vec<String>,
}

const EXAMPLES: usize = 8;

impl FolderWork {
    /// A folder from an earlier run: its files are counted again.
    pub(super) fn with_parts(parts: HashMap<String, (Part, u64)>) -> Self { Self { parts, ..Self::default() } }

    fn info(&self) -> FolderInfo {
        let mut info = FolderInfo { counted: self.scanned, files: self.items.len() + self.lost.len(), skipped: self.skipped.len(), failed: self.lost.len(),
            renamed: self.renamed.len(), needed: self.items.iter().filter(|i| i.state != ItemState::Skipped).map(|i| i.size).sum(), free: self.free,
            examples: self.lost.iter().take(EXAMPLES).cloned().collect(), ..Default::default() };
        for item in &self.items {
            info.corrected += usize::from(item.corrected);
            match &item.state {
                ItemState::Done | ItemState::Skipped => info.done += 1,
                ItemState::Exists => info.exists += 1,
                ItemState::Failed(e) => {
                    info.failed += 1;
                    if info.examples.len() < EXAMPLES { info.examples.push(format!("{}: {e}", item.rel)); }
                }
                ItemState::Todo => {}
            }
        }
        info
    }

    /// The state of the whole job once every file had its turn.
    fn end(&self, policy: IfExists) -> JobState {
        let info = self.info();
        if info.exists > 0 && policy != IfExists::Fail { return JobState::TargetExists; }
        if info.failed + info.exists > 0 {
            let first = info.examples.first().cloned()
                .or_else(|| self.items.iter().find(|i| i.state == ItemState::Exists).map(|i| format!("{}: the target file exists", i.rel)));
            return JobState::Failed(format!("{} of {} files were not copied. {}", info.failed + info.exists, info.files, first.unwrap_or_default()));
        }
        JobState::Done
    }

    /// Let the files that failed, or that exist, have another turn.
    pub(super) fn again(&mut self) {
        for item in &mut self.items {
            item.asked |= item.state == ItemState::Exists;
            if matches!(item.state, ItemState::Failed(_) | ItemState::Exists) { item.state = ItemState::Todo; }
        }
    }

    pub(super) fn leave_existing(&mut self) -> JobState {
        for item in &mut self.items {
            if item.state == ItemState::Exists { item.state = ItemState::Skipped; }
        }
        self.end(IfExists::Fail)
    }

    pub(super) fn open_parts(&self) -> Vec<(String, Part, u64)> {
        if !self.scanned { return self.parts.iter().map(|(rel, (part, done))| (rel.clone(), part.clone(), *done)).collect(); }
        self.items.iter().filter_map(|i| i.part.clone().map(|part| (i.rel.clone(), part, i.done))).collect()
    }

    /// What the copy adds to the disk.
    fn room(&self, replace: bool) -> u64 {
        self.items.iter().filter(|i| i.state == ItemState::Todo && (replace || i.there.is_none()))
            .map(|i| i.size.saturating_sub(i.done).saturating_sub(i.there.unwrap_or(0))).sum()
    }

    pub(super) fn renamed(&self) -> Vec<(String, String)> { self.renamed.clone() }

    /// So much of a file is copied. Returns the same for the whole folder.
    fn advance(&mut self, index: usize, done: u64) -> u64 {
        let before = std::mem::replace(&mut self.items[index].done, done);
        self.done = self.done.saturating_sub(before) + done;
        self.done
    }

    /// `local` is the folder on this computer, if there is one. `windows`: names at the
    /// destination have to be such that Windows can store them.
    fn fill(&mut self, direction: Direction, source: Tree, target: &Tree, mut skipped: Vec<String>, local: Option<&Path>, windows: bool) {
        self.dirs.clear();
        self.items.clear();
        self.done = 0;
        self.renamed.clear();
        self.dirs_there = target.iter().filter(|(_, node)| node.dir).map(|(rel, _)| rel.clone()).collect();
        if !target.is_empty() { self.dirs_there.insert(String::new()); }
        let windows = windows || direction == Direction::Download;
        let places = if windows { places(&source) } else { HashMap::new() };
        for (rel, node) in source {
            let place = match windows {
                false => rel.clone(),
                true => match places.get(&rel) {
                    Some(place) => place.clone(),
                    None => { skipped.push(rel); continue; }
                },
            };
            if place.rsplit('/').next() != rel.rsplit('/').next() { self.renamed.push((rel.clone(), place.clone())); }
            if node.dir { self.dirs.push(place); continue; }
            let there = target.get(&place).or_else(|| unseen(target, &place));
            let same_time = there.is_some_and(|there| there.mtime.zip(node.mtime).is_some_and(|(a, b)| a.abs_diff(b) <= 1));
            // A script that was corrected when it was copied is shorter there.
            let same_size = |there: &Node| there.size == node.size || direction == Direction::Upload && there.size < node.size
                && local.is_some_and(|local| crate::line_endings::fixed_size(&below(local, &rel), rel.rsplit('/').next().unwrap_or(&rel)) == Some(there.size));
            let state = match there {
                Some(there) if there.dir => ItemState::Failed("a folder with this name exists".into()),
                Some(there) if same_time && same_size(there) => ItemState::Done,
                _ => ItemState::Todo,
            };
            let (part, copied) = self.parts.remove(&rel).map_or((None, 0), |(part, done)| (Some(part), done));
            let done = if state == ItemState::Done { node.size } else { copied.min(node.size) };
            self.done += done;
            self.items.push(Item { place, there: there.map(|there| there.size), asked: false, rel, size: node.size, modified: node.mtime, done, state, part, corrected: false });
        }
        self.skipped = skipped;
        self.scanned = true;
    }
}

/// The name one server gives must not lead out of the folder on another one, also not if that runs Windows.
pub fn plain_name(name: &str) -> bool {
    !name.contains(['/', '\0']) && !["", "."].contains(&name) && name.split('\\').all(|part| part != "..")
}

/// Where each entry of a server goes on this computer. The server chooses the
/// names; every part of the result is one plain name, so it stays in the folder.
fn places(source: &Tree) -> HashMap<String, String> {
    let mut folders: HashMap<&str, Vec<String>> = HashMap::new();
    let split = |rel: &'_ str| rel.rfind('/').map_or(0, |at| at + 1);
    for rel in source.keys() {
        let at = split(rel);
        folders.entry(&rel[..at]).or_default().push(rel[at..].to_owned());
    }
    let folders: HashMap<&str, HashMap<String, String>> = folders.into_iter().map(|(folder, names)| (folder, local_names(names))).collect();
    let mut places: HashMap<String, String> = HashMap::new();
    // A folder comes before what is in it.
    for rel in source.keys() {
        let at = split(rel);
        let Some(name) = folders[&rel[..at]].get(&rel[at..]) else { continue; };
        let place = match rel[..at].strip_suffix('/') {
            None => name.clone(),
            Some(folder) => match places.get(folder) { Some(folder) => format!("{folder}/{name}"), None => continue },
        };
        places.insert(rel.clone(), place);
    }
    places
}

/// What is not a folder but has the place of one that this is in. It may be a link, and nobody
/// has looked behind it.
fn unseen<'a>(target: &'a Tree, place: &str) -> Option<&'a Node> {
    place.match_indices('/').find_map(|(at, _)| target.get(&place[..at]).filter(|node| !node.dir))
}

fn below(root: &Path, rel: &str) -> PathBuf { rel.split('/').fold(root.to_owned(), |path, part| path.join(part)) }

/// The same in a folder that may be on another server.
fn below_source(root: &Path, on: Option<&Way>, rel: &str) -> PathBuf {
    if on.is_some() { ssh_transport::sftp::join_remote(there(root), rel).into() } else { below(root, rel) }
}

/// How many `/` lead to a folder.
fn depth(dir: &str) -> usize { dir.matches('/').count() }

/// What the files of a folder share while they are copied.
struct Turn<'a> {
    queue: &'a TransferQueue,
    job: &'a Job,
    way: &'a Way,
    from: Option<&'a Way>,
    meter: &'a Meter,
    ending: &'a Ending,
    work: &'a Mutex<FolderWork>,
    demand: Option<Arc<Demand>>,
    /// The weight of the files that nobody has begun with.
    waiting: AtomicU64,
    /// KiB that small files may still take.
    memory: Semaphore,
    shown: Mutex<Instant>,
    /// Why the connection cannot be used any more.
    lost: Mutex<Option<String>>,
}

impl Turn<'_> {
    fn advance(&self, index: usize, done: u64) {
        let total = lock(self.work).advance(index, done);
        self.meter.report(total, None);
        self.show();
    }

    fn show(&self) {
        {
            let mut shown = lock(&self.shown);
            if shown.elapsed() < SHOWN_EVERY { return; }
            *shown = Instant::now();
        }
        self.queue.show_folder(self.job.id, self.work);
    }

    /// Copy these files, `most` at a time.
    async fn copy_all(&self, files: Vec<(usize, u64)>, most: usize) {
        let mut files = files.into_iter();
        let mut running = FuturesUnordered::new();
        loop {
            while running.len() < most {
                let Some((index, size)) = files.next() else { break };
                running.push(self.copy_one(index, size));
            }
            if running.next().await.is_none() { return; }
        }
    }

    async fn copy_one(&self, index: usize, size: u64) {
        if self.way.is_small(size) {
            let _room = self.memory.acquire_many((size / 1024).min(ONE_IN_MEMORY) as u32 + 4).await;
            self.copy(index).await;
        } else {
            let _slot = self.queue.slot(self.job.session_id).await;
            self.copy(index).await;
        }
    }

    async fn copy(&self, index: usize) {
        if lock(&self.lost).is_some() { return; }
        let (job, item) = (self.job, lock(self.work).items[index].clone());
        let weight = item.size + FILE_WEIGHT;
        let waiting = self.waiting.fetch_sub(weight, Ordering::Relaxed).saturating_sub(weight);
        if let Some(demand) = &self.demand { demand.set(waiting); }
        let (here, there) = match job.direction { Direction::Upload => (&item.rel, &item.place), Direction::Download => (&item.place, &item.rel) };
        let local = below_source(&job.local, self.from, here);
        let remote = ssh_transport::sftp::join_remote(&job.remote, there);
        let file = OneFile {
            direction: job.direction, from: self.from, local: &local, remote: &remote,
            // Behind a changed name may be quite another file: that is asked in any case.
            replace: item.may_replace(job.if_exists),
            // The list of an FTP server may tell the time only to the minute, or to the day.
            unless_same: true,
            listed: Some(Listed { size: item.size, modified: item.modified, free: item.there.is_none() }),
            ending: self.ending,
        };
        let note = |part| { lock(self.work).items[index].part = part; self.queue.mark_dirty(); };
        let mut tries = 0;
        let state = loop {
            let (part, done) = { let work = lock(self.work); (work.items[index].part.clone(), work.items[index].done) };
            match self.way.copy(file, part, done, &note, &mut |done, _| self.advance(index, done)).await {
                Ok(copied @ (Copied::Done(size) | Copied::Corrected(size))) => {
                    self.advance(index, size);
                    let mut work = lock(self.work);
                    work.items[index].size = size;
                    work.items[index].corrected = matches!(copied, Copied::Corrected(_));
                    break ItemState::Done;
                }
                Ok(Copied::Exists) => break ItemState::Exists,
                // Another channel may still work, or a new one can be opened.
                Err(e) if is_temporary(&e) => {
                    tries += 1;
                    if tries >= TRIES_OF_A_FILE { lock(&self.lost).get_or_insert(e); }
                    if lock(&self.lost).is_some() { return; }
                    tokio::time::sleep(Duration::from_millis(250) * tries).await;
                }
                Err(e) => break ItemState::Failed(e),
            }
        };
        lock(self.work).items[index].state = state;
        self.way.finished();
        if let Some(from) = self.from { from.finished(); }
        self.show();
    }
}

impl TransferQueue {
    pub(super) fn show_folder(&self, id: u64, work: &Mutex<FolderWork>) {
        let (info, done, size) = {
            let work = lock(work);
            (work.info(), work.done, work.scanned.then(|| work.items.iter().map(|i| i.size.max(i.done)).sum()))
        };
        self.update(id, |job| {
            job.folder = Some(info);
            job.done = done;
            job.size = size;
        });
        self.changed(false);
    }

    async fn free_space(&self, job: &Job, channel: &Channel) -> Option<u64> {
        #[cfg(test)]
        if let Some(free) = *lock(&self.pretend_free) { return Some(free); }
        match job.direction {
            Direction::Download => {
                let folder = job.local.clone();
                tokio::task::spawn_blocking(move || platform::fs::free_space(&folder)).await.ok()?
            }
            Direction::Upload => tokio::time::timeout(Duration::from_secs(10), channel.free_space(&job.remote)).await.ok()?,
        }
    }

    /// Names of this folder job that Windows cannot store, and what they became.
    pub fn renamed(&self, id: u64) -> Vec<(String, String)> {
        let work = lock(&self.inner).folders.get(&id).cloned();
        work.map(|work| lock(&work).renamed()).unwrap_or_default()
    }

    /// Look what there is to copy. Returns a state if nothing should be copied now.
    async fn count(&self, job: &Job, way: &Way, from: Option<&Way>, work: &Mutex<FolderWork>) -> Result<Option<JobState>, String> {
        let channel = way.channel(false).await?;
        let other = match from { Some(from) => Some(from.channel(false).await?), None => None };
        let local = job.local.clone();
        let on_disk = async {
            if let Some(other) = &other {
                let mut walk = other.walk(there(&job.local)).await?;
                let mut skipped: Vec<String> = walk.skipped.into_iter().map(|(name, _)| name).collect();
                walk.tree.retain(|rel, _| { let plain = rel.split('/').all(plain_name); if !plain { skipped.push(rel.clone()); } plain });
                return Ok((walk.tree, skipped, walk.lost));
            }
            tokio::task::spawn_blocking(move || {
                let mut skipped = Vec::new();
                if local.exists() && !local.is_dir() { return Err(format!("{} is not a folder", local.display())); }
                walk_local(&local, &mut skipped).map(|tree| (tree, skipped, Vec::new()))
            }).await.map_err(|e| e.to_string())?
        };
        let source = async {
            let is_folder = match job.direction {
                Direction::Upload => match &other { Some(other) => other.is_folder(there(&job.local)).await?, None => job.local.is_dir() },
                Direction::Download => channel.is_folder(&job.remote).await?,
            };
            if is_folder { Ok(()) } else { Err("the folder is not there any more".to_owned()) }
        };
        let free = async { Ok(self.free_space(job, &channel).await) };
        let ((), (disk, disk_skipped, disk_lost), server, free) = tokio::try_join!(source, on_disk, channel.walk(&job.remote), free)?;
        let room = {
            let mut work = lock(work);
            match job.direction {
                Direction::Upload => {
                    // Such a name is taken, but what is behind it is not known.
                    let mut there = server.tree;
                    let unknown = server.skipped.into_iter().chain(server.lost).map(|(name, _)| (name, Node { dir: false, size: 0, mtime: None }));
                    there.extend(unknown);
                    work.fill(job.direction, disk, &there, disk_skipped, other.is_none().then_some(&job.local), way.has_windows_names());
                    work.lost = disk_lost.into_iter().map(remark).collect();
                }
                Direction::Download => {
                    let skipped = server.skipped.into_iter().map(|(name, _)| name).collect();
                    work.fill(job.direction, server.tree, &disk, skipped, Some(&job.local), true);
                    work.lost = server.lost.into_iter().map(remark).collect();
                }
            }
            work.free = free;
            work.room(job.if_exists == IfExists::Overwrite)
        };
        // Asked once: the files are counted now, so another try copies.
        Ok(free.filter(|free| *free < room).map(|free| {
            let size = crate::widgets::human_size;
            let place = if job.lands_here() { "on this computer" } else { "on the server" };
            JobState::Failed(format!("Not enough space {place}: {} needed, {} free. Nothing was copied. Retry copies as much as fits.", size(room), size(free)))
        }))
    }

    /// Create the folders that are missing at the destination.
    async fn make_folders(&self, job: &Job, way: &Way, work: &Mutex<FolderWork>) -> Result<(), String> {
        let (mut dirs, there) = {
            let mut work = lock(work);
            // Only the first turn relies on what was seen then.
            (work.dirs.clone(), std::mem::take(&mut work.dirs_there))
        };
        dirs.push(String::new());
        dirs.retain(|dir| !there.contains(dir));
        if job.direction == Direction::Download {
            let root = job.local.clone();
            return tokio::task::spawn_blocking(move || {
                std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
                dirs.iter().filter(|dir| !dir.is_empty()).try_for_each(|dir| {
                    let path = below(&root, dir);
                    std::fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))
                })
            }).await.map_err(|e| e.to_string())?;
        }
        if dirs.is_empty() { return Ok(()); }
        let channel = way.channel(true).await?;
        let path = |dir: &str| if dir.is_empty() { job.remote.clone() } else { ssh_transport::sftp::join_remote(&job.remote, dir) };
        if let Some(at) = dirs.iter().position(String::is_empty) { channel.make_folder(path(&dirs.swap_remove(at))).await?; }
        // A folder has to be there before what is in it.
        dirs.sort_by_key(|dir| depth(dir));
        for level in dirs.chunk_by(|a, b| depth(a) == depth(b)) {
            let mut level = level.iter();
            let mut making = FuturesUnordered::new();
            loop {
                while making.len() < FOLDERS_AT_ONCE {
                    let Some(dir) = level.next() else { break };
                    making.push(channel.make_folder(path(dir)));
                }
                match making.next().await { Some(made) => made?, None => break }
            }
        }
        Ok(())
    }

    /// One turn for every file that is not copied yet.
    pub(super) async fn copy_folder(&self, job: &Job, way: &Way, from: Option<&Way>, meter: &Meter, ending: &Ending) -> Result<JobState, String> {
        let work = lock(&self.inner).folders.entry(job.id).or_default().clone();
        if !lock(&work).scanned {
            if let Some(state) = self.count(job, way, from, &work).await? {
                self.show_folder(job.id, &work);
                return Ok(state);
            }
        }
        self.show_folder(job.id, &work);
        meter.say(Some("Creating folders"));
        self.make_folders(job, way, &work).await?;
        meter.say(None);

        let (small, large): (Vec<_>, Vec<_>) = lock(&work).items.iter().enumerate().filter(|(_, item)| item.state == ItemState::Todo)
            .map(|(index, item)| (index, item.size)).partition(|(_, size)| way.is_small(*size));
        let waiting = small.iter().chain(&large).map(|(_, size)| size + FILE_WEIGHT).sum();
        let parallel = self.parallel();
        // Whoever wants one file at a time has a reason, such as a weak server.
        let small_at_once = if parallel == 1 { 1 } else { way.small_at_once().min(from.map_or(usize::MAX, Way::small_at_once)) };
        let at_once = small.len().min(small_at_once) + large.len().min(parallel);
        let _fetching = from.and_then(|from| from.demand(false, waiting, at_once.max(1)));
        let turn = Turn {
            queue: self, job, way, from, meter, ending, work: &work, waiting: AtomicU64::new(waiting),
            demand: way.demand(job.direction == Direction::Upload, waiting, at_once.max(1)), memory: Semaphore::new(IN_MEMORY as usize),
            shown: Mutex::new(Instant::now()), lost: Mutex::default(),
        };
        let (small, large) = (turn.copy_all(small, small_at_once), turn.copy_all(large, parallel));
        if parallel == 1 { small.await; large.await; } else { tokio::join!(large, small); }
        self.show_folder(job.id, &work);
        if let Some(error) = lock(&turn.lost).take() { return Err(error); }
        let state = lock(&work).end(job.if_exists);
        Ok(state)
    }

    /// The person took a folder out of the queue: its partial files go too.
    pub(super) async fn discard_folder(work: Arc<Mutex<FolderWork>>, channel: Option<&Channel>, direction: Direction, source: Source<'_>) {
        let parts: Vec<_> = lock(&work).open_parts().into_iter().map(|(rel, part, _)| (below_source(source.path, source.on, &rel), part)).collect();
        for some in parts.chunks(32) {
            let mut going: FuturesUnordered<_> = some.iter().map(|(local, part)| Channel::discard(channel, direction, part, Some(Source { path: local, ..source }))).collect();
            while going.next().await.is_some() {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(entries: &[(&str, Option<u64>)]) -> Tree {
        entries.iter().map(|(name, size)| (name.to_string(), Node { dir: size.is_none(), size: size.unwrap_or(0), mtime: Some(1) })).collect()
    }

    // The SFTP servers of Windows cannot hold such names, so no server takes part here.
    #[test]
    fn names_from_linux_find_a_place_and_replace_nothing_unasked() {
        let server = tree(&[("api:v1", None), ("api:v1/a?.txt", Some(10)), ("api:01.log", Some(20)), ("api_01.log", Some(30)), ("..", None), ("../evil", Some(1)), ("con", Some(5)), ("plain", Some(7))]);
        let here = tree(&[("con_", Some(4)), ("plain", Some(3))]);
        let mut work = FolderWork::default();
        work.fill(Direction::Download, server, &here, Vec::new(), Some(Path::new("C:/here")), false);
        let place = |rel: &str| work.items.iter().find(|i| i.rel == rel).map(|i| i.place.as_str());
        assert_eq!(work.dirs, ["api_v1"]);
        assert_eq!((place("api:v1/a?.txt"), place("api:01.log"), place("api_01.log"), place("con")), (Some("api_v1/a_.txt"), Some("api_01 (2).log"), Some("api_01.log"), Some("con_")));
        assert_eq!(work.skipped, ["..", "../evil"]);
        assert_eq!(work.renamed.len(), 4, "{:?}", work.renamed);
        // Three new files; the two that are there count only when they are replaced.
        assert_eq!((work.room(false), work.room(true)), (60, 60 + 1 + 4));
        let item = |work: &FolderWork, rel: &str| work.items.iter().find(|i| i.rel == rel).unwrap().clone();
        assert!(item(&work, "plain").may_replace(IfExists::Overwrite) && !item(&work, "con").may_replace(IfExists::Overwrite));
        for item in &mut work.items { item.state = ItemState::Exists; }
        work.again();
        assert!(item(&work, "con").may_replace(IfExists::Overwrite), "the person has seen the conflict");
        assert!(!item(&work, "con").may_replace(IfExists::Fail));
    }

    #[test]
    fn nobody_takes_a_name_behind_a_link_for_a_free_one() {
        let here = tree(&[("a", None), ("a/b", None), ("a/b/file", Some(1)), ("a/new", Some(1)), ("link", Some(1)), ("real", None), ("real/new", Some(1))]);
        let mut there = tree(&[("a", None), ("real", None)]);
        there.extend(["a/b", "link"].map(|name| (name.to_owned(), Node { dir: false, size: 0, mtime: None })));
        let mut work = FolderWork::default();
        work.fill(Direction::Upload, here, &there, Vec::new(), Some(Path::new("C:/here")), false);
        let free: Vec<&str> = work.items.iter().filter(|item| item.there.is_none()).map(|item| item.rel.as_str()).collect();
        assert_eq!(free, ["a/new", "real/new"]);
        assert!(work.items.iter().all(|item| item.state == ItemState::Todo));
        assert!(!work.dirs_there.contains("a/b"), "it is created if it is no folder");
    }

    #[test]
    fn a_copy_without_a_closed_folder_is_no_whole_copy() {
        let mut work = FolderWork::default();
        work.fill(Direction::Download, tree(&[("plain", Some(7))]), &Tree::new(), Vec::new(), Some(Path::new("C:/here")), false);
        work.lost = vec!["shut: permission denied".into()];
        work.items[0].state = ItemState::Done;
        assert_eq!(work.end(IfExists::Ask), JobState::Failed("1 of 2 files were not copied. shut: permission denied".into()));
        work.again();
        assert_eq!(work.info().failed, 1, "another try does not open the folder");
    }
}

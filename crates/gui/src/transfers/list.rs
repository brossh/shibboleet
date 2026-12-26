//! The jobs of the queue in the order the person sees, with an index for every
//! question that is asked often: ten thousand waiting jobs cost no more than ten.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Change, Direction, Job, JobState};

/// The snapshots of a window that is closed are dropped after this time.
const UNWANTED_AFTER: Duration = Duration::from_secs(60);

/// Jobs that wait in one line. Each connection has its own lines, and files,
/// folders and both directions start independently of each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Lane {
    pub session_id: u64,
    pub direction: Direction,
    pub folder: bool,
    /// Between two servers.
    pub far: bool,
}

impl Lane {
    fn of(job: &Job) -> Self { Self { session_id: job.session_id, direction: job.direction, folder: job.folder.is_some(), far: job.far.is_some() } }
}

/// Where a job is in the list and when it changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Entry {
    pub place: u64,
    /// The revision of the last change of any kind, and of the last new state.
    touched: u64,
    turned: u64,
}

#[derive(Default)]
pub(super) struct Jobs {
    /// By place: a higher number is further down.
    list: BTreeMap<u64, Job>,
    places: HashMap<u64, u64>,
    /// Places of the queued jobs.
    ready: HashMap<Lane, BTreeSet<u64>>,
    /// Every job once, by the revision of its last new state.
    turns: BTreeMap<u64, u64>,
    revision: u64,
    last_id: u64,
    stamps: HashMap<Option<u64>, Stamp>,
    snapshots: HashMap<Option<u64>, Snapshots>,
}

/// When the jobs of one connection, or all of them, changed last.
#[derive(Clone, Copy, Default)]
struct Stamp {
    touched: u64,
    /// A job came, went or moved.
    moved: u64,
}

impl Jobs {
    pub fn revision(&self) -> u64 { self.revision }

    pub fn get(&self, id: u64) -> Option<&Job> { self.list.get(self.places.get(&id)?) }

    pub fn iter(&self) -> impl Iterator<Item = &Job> { self.list.values() }

    /// Put a job at the end; it gets its id here.
    pub fn add(&mut self, mut job: Job) -> u64 {
        self.last_id += 1;
        self.revision += 1;
        let (id, place) = (self.last_id, self.last_id);
        job.id = id;
        job.entry = Entry { place, touched: self.revision, turned: self.revision };
        if job.state == JobState::Queued { self.ready.entry(Lane::of(&job)).or_default().insert(place); }
        self.stamp(job.session_id, true);
        self.turns.insert(self.revision, id);
        self.places.insert(id, place);
        self.list.insert(place, job);
        id
    }

    /// Change a job and all that follows from it. `change` says whether anybody
    /// can see the difference; a new state always counts.
    pub fn adjust(&mut self, id: u64, change: impl FnOnce(&mut Job) -> bool) -> bool {
        let Some(job) = self.places.get(&id).and_then(|place| self.list.get_mut(place)) else { return false; };
        let (lane, state) = (Lane::of(job), job.state.clone());
        let mut seen = change(job);
        let (new_lane, turned, place) = (Lane::of(job), job.state != state, job.entry.place);
        if turned && state == JobState::Running { job.rest(); }
        seen |= turned || new_lane != lane;
        if !seen { return false; }
        self.revision += 1;
        job.entry.touched = self.revision;
        if turned {
            self.turns.remove(&std::mem::replace(&mut job.entry.turned, self.revision));
            self.turns.insert(self.revision, id);
        }
        let queued = job.state == JobState::Queued;
        if (state == JobState::Queued, lane) != (queued, new_lane) {
            if state == JobState::Queued { self.leave(lane, place); }
            if queued { self.ready.entry(new_lane).or_default().insert(place); }
        }
        let other = lane.session_id != new_lane.session_id;
        if other { self.stamp(lane.session_id, true); }
        self.stamp(new_lane.session_id, other);
        true
    }

    pub fn change<R>(&mut self, id: u64, change: impl FnOnce(&mut Job) -> R) -> Option<R> {
        let mut result = None;
        self.adjust(id, |job| { result = Some(change(job)); true });
        result
    }

    pub fn remove(&mut self, id: u64) -> Option<Job> {
        let place = self.places.remove(&id)?;
        let job = self.list.remove(&place)?;
        self.turns.remove(&job.entry.turned);
        if job.state == JobState::Queued { self.leave(Lane::of(&job), place); }
        self.revision += 1;
        self.stamp(job.session_id, true);
        Some(job)
    }

    /// Change places with the job `delta` further down among those of the same
    /// connection and direction, which are the neighbours the person sees.
    pub fn shift(&mut self, id: u64, delta: i32) -> Option<bool> {
        let job = self.get(id)?;
        let place = job.entry.place;
        let neighbour = |(_, other): &(&u64, &Job)| (other.session_id, other.direction) == (job.session_id, job.direction);
        let Some(steps) = (delta.unsigned_abs() as usize).checked_sub(1) else { return Some(false); };
        let other = if delta > 0 { self.list.range((Excluded(place), Unbounded)).filter(neighbour).nth(steps) }
            else { self.list.range(..place).rev().filter(neighbour).nth(steps) };
        let Some(other) = other.map(|(place, _)| *place) else { return Some(false); };
        let pair = [self.list.remove(&place), self.list.remove(&other)];
        for job in pair.iter().flatten().filter(|job| job.state == JobState::Queued) { self.leave(Lane::of(job), job.entry.place); }
        for (mut job, place) in pair.into_iter().flatten().zip([other, place]) {
            self.revision += 1;
            job.entry = Entry { place, touched: self.revision, ..job.entry };
            if job.state == JobState::Queued { self.ready.entry(Lane::of(&job)).or_default().insert(place); }
            self.stamp(job.session_id, true);
            self.places.insert(job.id, place);
            self.list.insert(place, job);
        }
        Some(true)
    }

    fn leave(&mut self, lane: Lane, place: u64) {
        let Some(places) = self.ready.get_mut(&lane) else { return; };
        places.remove(&place);
        if places.is_empty() { self.ready.remove(&lane); }
    }

    fn stamp(&mut self, session_id: u64, moved: bool) {
        for key in [Some(session_id), None] {
            let stamp = self.stamps.entry(key).or_default();
            stamp.touched = self.revision;
            if moved { stamp.moved = self.revision; }
        }
    }

    /// The queued jobs of every lane, first ones first.
    pub fn ready(&self) -> impl Iterator<Item = (Lane, impl Iterator<Item = &Job>)> {
        self.ready.iter().map(|(lane, places)| (*lane, places.iter().filter_map(|place| self.list.get(place))))
    }

    /// How many files and folders of a connection wait for their turn.
    pub fn queued(&self, session_id: u64) -> (usize, usize) {
        let waiting = |folder| [(Direction::Upload, false), (Direction::Download, false), (Direction::Upload, true), (Direction::Download, true)].into_iter()
            .filter_map(|(direction, far)| self.ready.get(&Lane { session_id, direction, folder, far })).map(BTreeSet::len).sum();
        (waiting(false), waiting(true))
    }

    /// Every job with a new state since `revision`, once and with its state of now.
    pub fn turned_since(&self, revision: u64) -> Vec<Change> {
        self.turns.range((Excluded(revision), Unbounded)).filter_map(|(_, id)| self.get(*id)).map(|job| Change {
            id: job.id, session_id: job.session_id, direction: job.direction, state: job.state.clone(),
            local: job.local.clone(), remote: job.remote.clone(),
        }).collect()
    }

    /// The jobs of a connection, or all of them, in their order. The same copy
    /// as before if nothing changed; otherwise only what changed is copied again.
    pub fn snapshot(&mut self, session: Option<u64>) -> Arc<Vec<Job>> {
        let stamp = self.stamps.get(&session).copied().unwrap_or_default();
        if !self.snapshots.contains_key(&session) { self.snapshots.retain(|_, two| two.wanted.elapsed() < UNWANTED_AFTER); }
        let two = self.snapshots.entry(session).or_insert_with(|| Snapshots { now: Snapshot::default(), before: Snapshot::default(), wanted: Instant::now() });
        two.wanted = Instant::now();
        if two.now.revision < stamp.touched {
            // Somebody still reads the last one: the one before is free by now.
            if Arc::get_mut(&mut two.now.jobs).is_none() { std::mem::swap(&mut two.now, &mut two.before); }
            let jobs = self.list.values().filter(|job| session.is_none_or(|session| job.session_id == session));
            two.now.renew(jobs, stamp.moved);
            two.now.revision = self.revision;
        }
        two.now.jobs.clone()
    }
}

/// Two take turns, because the window holds one while it asks for the next.
struct Snapshots { now: Snapshot, before: Snapshot, wanted: Instant }

#[derive(Default)]
struct Snapshot { jobs: Arc<Vec<Job>>, revision: u64 }

impl Snapshot {
    fn renew<'a>(&mut self, live: impl Iterator<Item = &'a Job>, moved: u64) {
        let same_places = moved <= self.revision;
        match Arc::get_mut(&mut self.jobs) {
            Some(jobs) if same_places => for (old, job) in jobs.iter_mut().zip(live) {
                if old.entry != job.entry { *old = job.clone(); }
            },
            Some(jobs) => {
                let mut old = std::mem::take(jobs).into_iter().peekable();
                jobs.extend(live.map(|job| {
                    while old.next_if(|old| old.entry.place < job.entry.place).is_some() {}
                    old.next_if(|old| old.id == job.id && old.entry == job.entry).unwrap_or_else(|| job.clone())
                }));
            }
            None => self.jobs = Arc::new(live.cloned().collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::FolderInfo;
    use super::*;

    fn job(session_id: u64, direction: Direction, name: &str) -> Job {
        Job::new(session_id, direction, name.into(), format!("/{name}"))
    }

    fn names(jobs: &[Job]) -> Vec<&str> { jobs.iter().map(|job| job.remote.as_str()).collect() }

    /// What every index must say, worked out from the list itself.
    fn check(jobs: &Jobs) {
        let mut ready: HashMap<Lane, BTreeSet<u64>> = HashMap::new();
        for (place, job) in &jobs.list {
            assert_eq!((job.entry.place, jobs.places[&job.id]), (*place, *place));
            assert_eq!(jobs.turns[&job.entry.turned], job.id);
            if job.state == JobState::Queued { ready.entry(Lane::of(job)).or_default().insert(*place); }
        }
        assert_eq!(jobs.ready, ready);
        assert_eq!((jobs.places.len(), jobs.turns.len()), (jobs.list.len(), jobs.list.len()));
    }

    #[test]
    fn a_snapshot_stays_the_same_until_something_of_its_connection_changes() {
        let mut jobs = Jobs::default();
        let a = jobs.add(job(1, Direction::Upload, "a"));
        let b = jobs.add(job(2, Direction::Upload, "b"));
        let first = jobs.snapshot(Some(1));
        assert_eq!(names(&first), ["/a"]);
        jobs.change(b, |job| job.done = 5);
        assert!(Arc::ptr_eq(&first, &jobs.snapshot(Some(1))), "another connection");
        assert!(!jobs.adjust(a, |job| { job.elapsed = Duration::from_millis(1); false }));
        assert!(Arc::ptr_eq(&first, &jobs.snapshot(Some(1))), "nothing to see");
        jobs.change(a, |job| job.done = 7);
        let second = jobs.snapshot(Some(1));
        assert_eq!((first[0].done, second[0].done), (0, 7), "a snapshot somebody holds never changes");
        assert_eq!(jobs.snapshot(None).iter().map(|job| job.done).collect::<Vec<_>>(), [7, 5]);
        assert!(jobs.snapshot(Some(3)).is_empty());
    }

    #[test]
    fn a_window_that_keeps_its_last_snapshot_costs_no_full_copy_each_time() {
        let mut jobs = Jobs::default();
        let ids: Vec<u64> = (0..50).map(|n| jobs.add(job(1, Direction::Upload, &n.to_string()))).collect();
        let mut held = jobs.snapshot(Some(1));
        let mut seen = std::collections::HashSet::new();
        for n in 0..20 {
            jobs.change(ids[n], |job| job.done = 1 + n as u64);
            held = jobs.snapshot(Some(1));
            seen.insert(Arc::as_ptr(&held));
            assert_eq!(held.iter().filter(|job| job.done > 0).count(), n + 1);
        }
        assert_eq!(seen.len(), 2, "two snapshots take turns");
        assert_eq!(held.len(), 50);
    }

    /// Everything that can happen to a list, in an order no person would think of.
    #[test]
    fn snapshots_and_indexes_follow_whatever_happens_to_the_list() {
        let mut jobs = Jobs::default();
        let mut random = 7u64;
        let mut next = |below: u64| { random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407); (random >> 33) % below };
        let states = [JobState::Queued, JobState::Paused, JobState::Running, JobState::Waiting, JobState::Done, JobState::Failed("x".into())];
        let mut held = Vec::new();
        for round in 0..3_000 {
            let ids: Vec<u64> = jobs.iter().map(|job| job.id).collect();
            let some = |n: u64| ids.get(n as usize % ids.len().max(1)).copied().unwrap_or(0);
            match next(8) {
                0 | 1 => {
                    let direction = if next(2) == 0 { Direction::Upload } else { Direction::Download };
                    let folder = (next(4) == 0).then(FolderInfo::default);
                    jobs.add(Job { folder, ..job(next(3), direction, &round.to_string()) });
                }
                2 => { jobs.remove(some(next(1000))); }
                3 => { jobs.shift(some(next(1000)), next(7) as i32 - 3); }
                4 => { jobs.change(some(next(1000)), |job| job.session_id = round % 3); }
                _ => { jobs.change(some(next(1000)), |job| job.state = states[(round % 6) as usize].clone()); }
            }
            check(&jobs);
            for session in [None, Some(next(3))] {
                let copy = jobs.snapshot(session);
                let live: Vec<(u64, Entry, JobState)> = jobs.iter().filter(|job| session.is_none_or(|s| s == job.session_id)).map(|job| (job.id, job.entry, job.state.clone())).collect();
                assert_eq!(copy.iter().map(|job| (job.id, job.entry, job.state.clone())).collect::<Vec<_>>(), live, "round {round}");
                held.push(copy);
            }
            held.truncate(next(4) as usize);
        }
    }

    #[test]
    fn moving_a_job_passes_its_neighbours_of_the_same_connection_and_direction() {
        let mut jobs = Jobs::default();
        let a = jobs.add(job(1, Direction::Upload, "a"));
        jobs.add(job(2, Direction::Upload, "other"));
        jobs.add(job(1, Direction::Download, "down"));
        let b = jobs.add(job(1, Direction::Upload, "b"));
        let c = jobs.add(job(1, Direction::Upload, "c"));
        assert_eq!(jobs.shift(b, -1), Some(true));
        assert_eq!(names(&jobs.snapshot(Some(1))), ["/b", "/down", "/a", "/c"]);
        assert_eq!(jobs.shift(c, -2), Some(true));
        assert_eq!(names(&jobs.snapshot(Some(1))), ["/c", "/down", "/a", "/b"]);
        assert_eq!((jobs.shift(c, -1), jobs.shift(b, 1), jobs.shift(b, 0), jobs.shift(99, 1)), (Some(false), Some(false), Some(false), None));
        let uploads: Vec<u64> = jobs.ready().filter(|(lane, _)| *lane == Lane { session_id: 1, direction: Direction::Upload, folder: false, far: false })
            .flat_map(|(_, jobs)| jobs.map(|job| job.id)).collect();
        assert_eq!(uploads, [c, a, b], "they start in the order on the screen");
        check(&jobs);
    }

    #[test]
    fn every_new_state_is_told_once_with_its_latest_value() {
        let mut jobs = Jobs::default();
        let a = jobs.add(job(1, Direction::Upload, "a"));
        let b = jobs.add(job(1, Direction::Upload, "b"));
        let told = jobs.turned_since(0);
        assert_eq!(told.iter().map(|change| change.id).collect::<Vec<_>>(), [a, b]);
        let seen = jobs.revision();
        jobs.change(a, |job| job.done = 10);
        assert!(jobs.revision() > seen && jobs.turned_since(seen).is_empty(), "progress is no new state");
        jobs.change(a, |job| job.state = JobState::Running);
        jobs.change(a, |job| job.state = JobState::Done);
        let told = jobs.turned_since(seen);
        assert_eq!(told.iter().map(|change| (change.id, change.state.clone(), change.remote.as_str())).collect::<Vec<_>>(), [(a, JobState::Done, "/a")]);
        assert!(jobs.turned_since(jobs.revision()).is_empty() && jobs.turned_since(u64::MAX).is_empty());
        jobs.remove(a);
        assert!(jobs.turned_since(seen).is_empty());
        check(&jobs);
    }
}

//! What a running copy reports, and what the clock of the queue makes of it. The
//! copy only stores numbers in atomics. Everything a person reads is worked out a
//! few times per second, for all copies together, so it is calm and costs nothing.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{lock, Job, JobState};

/// The speed is what moved in this time: long enough for the bursts of parallel copies.
const SPEED_WINDOW: Duration = Duration::from_millis(2500);
/// The time left looks further back, so that it does not follow every hiccup.
const LEFT_WINDOW: Duration = Duration::from_secs(10);
/// A guess from less than this would only be corrected at once.
const LEFT_NEEDS: Duration = Duration::from_secs(2);
/// A number that changes more often than this cannot be read.
const SPEED_SHOWN_EVERY: Duration = Duration::from_millis(500);
/// Nothing moved for this long: the person should know.
const STALLED_AFTER: Duration = Duration::from_secs(5);
/// Finished files say something about the speed only if there are several of them.
const FILES_THAT_COUNT: u64 = 10;
/// A copy that goes on repeats the last 4 MiB of a file. The bar waits there and
/// does not jump back; only a copy that really starts again may shorten it.
const HELD: u64 = 8 * 1024 * 1024;
const HELD_FOLDER: u64 = 4 * HELD;

const UNKNOWN: u64 = u64::MAX;

/// The numbers of one running copy. Reporting progress takes no lock.
#[derive(Debug)]
pub(super) struct Meter {
    done: AtomicU64,
    total: AtomicU64,
    /// Bytes moved since this run began, also those that had to be moved again.
    moved: AtomicU64,
    words: Mutex<Words>,
}

#[derive(Debug, Clone, Default)]
struct Words {
    text: Option<Arc<str>>,
    retry: Option<(u32, Instant)>,
}

impl Meter {
    pub fn new(done: u64, total: Option<u64>) -> Self {
        Self { done: done.into(), total: total.unwrap_or(UNKNOWN).into(), moved: 0.into(), words: Mutex::default() }
    }

    /// `done` bytes are at the destination now, of `total` if that is known.
    pub fn report(&self, done: u64, total: Option<u64>) {
        let before = self.done.swap(done, Relaxed);
        if done > before { self.moved.fetch_add(done - before, Relaxed); }
        if let Some(total) = total { self.total.store(total, Relaxed); }
    }

    pub fn done(&self) -> u64 { self.done.load(Relaxed) }

    fn total(&self) -> Option<u64> { Some(self.total.load(Relaxed)).filter(|total| *total != UNKNOWN) }

    /// What the copy is busy with while no bytes move, or nothing once they do.
    pub fn say(&self, text: Option<&str>) { lock(&self.words).text = text.map(Arc::from); }

    /// The connection failed; try number `tries` begins after `wait`.
    pub fn wait_for_retry(&self, tries: u32, wait: Duration, why: &str) {
        *lock(&self.words) = Words { text: Some(why.into()), retry: Some((tries, Instant::now() + wait)) };
    }

    pub fn goes_on(&self) { *lock(&self.words) = Words::default(); }
}

/// How much had moved at some moment.
#[derive(Debug, Clone, Copy)]
struct Mark { at: Instant, bytes: u64, files: u64 }

/// The moments of the last ten seconds.
#[derive(Debug, Default)]
struct Pace { marks: VecDeque<Mark> }

impl Pace {
    fn from(at: Instant, files: u64) -> Self { Self { marks: [Mark { at, bytes: 0, files }].into() } }

    fn note(&mut self, at: Instant, bytes: u64, files: u64) {
        self.marks.push_back(Mark { at, bytes, files });
        while self.marks.get(1).is_some_and(|second| at.duration_since(second.at) >= LEFT_WINDOW) { self.marks.pop_front(); }
    }

    /// Bytes and files that moved in the last `window`, and how long that really was.
    fn within(&self, window: Duration) -> (u64, u64, Duration) {
        let Some(last) = self.marks.back() else { return (0, 0, Duration::ZERO); };
        let first = self.marks.iter().rev().find(|mark| last.at.duration_since(mark.at) >= window)
            .or(self.marks.front()).unwrap_or(last);
        (last.bytes.saturating_sub(first.bytes), last.files.saturating_sub(first.files), last.at.duration_since(first.at))
    }

    fn bytes_per_second(&self) -> f64 {
        let (bytes, _, time) = self.within(SPEED_WINDOW);
        // The first bytes go into buffers at once, which is no speed of the network.
        bytes as f64 / time.max(SPEED_SHOWN_EVERY).as_secs_f64()
    }

    fn files_per_second(&self) -> f64 {
        let (_, files, time) = self.within(LEFT_WINDOW);
        files as f64 / time.max(LEFT_NEEDS).as_secs_f64()
    }

    /// Seconds until this much more has moved. Many small files are limited by
    /// their number and not by their size, so the slower of the two counts.
    fn seconds_for(&self, bytes: u64, files: u64) -> Option<f64> {
        let (moved, finished, time) = self.within(LEFT_WINDOW);
        let (now, files_now, _) = self.within(SPEED_WINDOW);
        if time < LEFT_NEEDS || (now, files_now) == (0, 0) { return None; }
        let needs = |rest: u64, passed: u64| rest as f64 * time.as_secs_f64() / passed as f64;
        let by_size = (moved > 0).then(|| needs(bytes, moved));
        let by_number = (finished >= FILES_THAT_COUNT).then(|| needs(files, finished));
        match (by_size, by_number) {
            (Some(size), Some(number)) => Some(size.max(number)),
            (Some(size), None) => Some(size),
            (None, number) => number.filter(|_| bytes == 0),
        }
    }
}

/// A time left that runs down like a clock. A new guess replaces it only when it
/// is clearly wrong, so the text does not jump with every tick.
#[derive(Debug, Default)]
struct Countdown { ends: Option<(Instant, f64)> }

impl Countdown {
    fn show(&mut self, now: Instant, guess: Option<f64>) -> Option<u64> {
        let Some(guess) = guess else { self.ends = None; return None; };
        let running = self.ends.map(|(at, left)| (left - now.duration_since(at).as_secs_f64()).max(0.0));
        let left = match running {
            Some(left) if (left - guess).abs() <= (left.max(guess) * 0.2).max(3.0) => left,
            _ => { self.ends = Some((now, guess)); guess }
        };
        Some(rounded_up(left))
    }
}

/// The longer it takes, the less a person wants to know the seconds.
fn rounded_up(seconds: f64) -> u64 {
    let step = match seconds { s if s <= 60.0 => 5, s if s <= 600.0 => 15, s if s <= 3600.0 => 60, _ => 300 };
    (seconds.ceil().max(1.0) as u64).div_ceil(step) * step
}

/// What happened since the last look at a copy.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Step { bytes: u64, files: u64 }

/// The clock's memory of one running job.
#[derive(Debug)]
pub(super) struct Dial {
    looked: Instant,
    elapsed: Duration,
    moved: u64,
    files: u64,
    /// The files of a folder are still being counted.
    counting: bool,
    /// Bytes have moved in this run.
    begun: bool,
    pace: Pace,
    left: Countdown,
    speed_shown: Instant,
    /// The last sign of life.
    alive: Instant,
    /// Its way of copying does not report how far it is.
    pub silent: bool,
}

fn files_of(job: &Job) -> (u64, u64) {
    job.folder.as_ref().map_or((0, 0), |f| ((f.done + f.exists + f.failed) as u64, f.files as u64))
}

fn counting(job: &Job) -> bool { job.folder.as_ref().is_some_and(|f| !f.counted) }

impl Dial {
    pub fn new(job: &Job, now: Instant) -> Self {
        let files = files_of(job).0;
        Self {
            looked: now, elapsed: job.elapsed, moved: 0, files, counting: counting(job), begun: false,
            pace: Pace::from(now, files), left: Countdown::default(), speed_shown: now, alive: now, silent: false,
        }
    }

    /// Put how far the copy is into its job. This number is also where it goes on
    /// after a break, so it is taken down for jobs that were paused as well.
    pub fn take_down(&mut self, meter: &Meter, job: &mut Job, now: Instant) -> Step {
        let (done, moved, files) = (meter.done(), meter.moved.load(Relaxed), files_of(job).0);
        // What a folder finds at its destination was not moved now.
        let found = std::mem::replace(&mut self.counting, counting(job));
        let step = if found || self.silent { Step::default() } else {
            Step { bytes: moved.saturating_sub(self.moved), files: files.saturating_sub(self.files) }
        };
        (self.moved, self.files) = (moved, files);
        self.begun |= step.bytes > 0;
        if !self.counting && lock(&meter.words).retry.is_none() { self.elapsed += now.duration_since(self.looked); }
        self.looked = now;
        job.size = meter.total().or(job.size).map(|size| size.max(done));
        job.done = done;
        let held = if job.folder.is_some() { HELD_FOLDER } else { HELD };
        if done >= job.shown || job.shown - done > held { job.shown = done; }
        job.shown = job.shown.min(job.size.unwrap_or(u64::MAX));
        job.elapsed = self.elapsed;
        step
    }

    /// Everything the person reads about a running job.
    pub fn read(&mut self, meter: &Meter, job: &mut Job, now: Instant) -> Step {
        let found = self.counting;
        let step = self.take_down(meter, job, now);
        let words = lock(&meter.words).clone();
        let works = !self.counting && words.retry.is_none();
        // Neither a pause nor what was there already belongs to the speed.
        if !works || found || self.silent { self.pace = Pace::default(); }
        if !works || step != Step::default() { self.alive = now; }
        self.pace.note(now, self.moved, self.files);
        if !works || now.duration_since(self.speed_shown) >= SPEED_SHOWN_EVERY {
            self.speed_shown = now;
            job.speed = self.pace.bytes_per_second();
        }
        let rest = job.size.map(|size| size.saturating_sub(job.done));
        let guess = rest.and_then(|rest| self.pace.seconds_for(rest, files_of(job).1.saturating_sub(self.files)));
        job.left = self.left.show(now, guess);
        // A folder without news may be creating folders: only a copy that had begun can stop.
        let watched = !self.silent && (job.folder.is_none() || self.begun);
        job.stalled = Some(now.duration_since(self.alive)).filter(|time| watched && *time > STALLED_AFTER).map(|time| Duration::from_secs(time.as_secs()));
        job.retry = words.retry.map(|(tries, at)| (tries, Duration::from_secs(at.saturating_duration_since(now).as_secs_f64().ceil() as u64)));
        let finishing = job.folder.is_none() && job.done > 0 && job.size == Some(job.done);
        job.note = words.text.or_else(|| finishing.then(|| "Finishing".into()));
        step
    }
}

/// All transfers of one connection in one line. Thousands of small files each live
/// for a moment only; what they move together shows here.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Summary {
    /// Files and folders that are being copied.
    pub running: usize,
    /// Those that wait for their turn.
    pub queued: usize,
    pub bytes_per_sec: f64,
    pub files_per_sec: f64,
    /// About how long it takes until everything is done, once that can be said.
    pub seconds_left: Option<u64>,
}

/// What all jobs of one connection move together.
#[derive(Debug)]
pub(super) struct Flow {
    moved: u64,
    files: u64,
    /// Number and bytes of the files that are done, which tell what the waiting ones may be like.
    sizes: (u64, u64),
    pace: Pace,
    left: Countdown,
    shown: Instant,
    pub summary: Summary,
}

/// What is left of the running jobs of a connection.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Rest {
    bytes: u64,
    files: u64,
    /// Number and bytes of the running files whose size is known.
    sizes: (u64, u64),
    /// The files of a folder are still being counted.
    unknown: bool,
}

impl Rest {
    pub fn add(&mut self, job: &Job) {
        self.unknown |= counting(job);
        self.bytes += job.size.unwrap_or(0).saturating_sub(job.done);
        let (done, all) = files_of(job);
        self.files += if job.folder.is_some() { all.saturating_sub(done) } else { 1 };
        if let (None, Some(size)) = (&job.folder, job.size) { self.sizes = (self.sizes.0 + 1, self.sizes.1.saturating_add(size)); }
    }
}

impl Flow {
    pub fn new(now: Instant) -> Self {
        Self { moved: 0, files: 0, sizes: (0, 0), pace: Pace::from(now, 0), left: Countdown::default(), shown: now, summary: Summary::default() }
    }

    pub fn add(&mut self, step: Step) {
        self.moved += step.bytes;
        self.files += step.files;
    }

    /// A job for one file has come to its end.
    pub fn file_done(&mut self, job: &Job) {
        if job.folder.is_some() || job.state != JobState::Done { return; }
        self.files += 1;
        self.sizes = (self.sizes.0 + 1, self.sizes.1.saturating_add(job.done));
    }

    /// `files` and `folders` wait behind the running jobs. True if a person can
    /// see a difference.
    pub fn tick(&mut self, rest: Rest, files: usize, folders: usize, now: Instant) -> bool {
        let before = self.summary;
        self.pace.note(now, self.moved, self.files);
        if now.duration_since(self.shown) >= SPEED_SHOWN_EVERY {
            self.shown = now;
            (self.summary.bytes_per_sec, self.summary.files_per_sec) = (self.pace.bytes_per_second(), self.pace.files_per_second());
        }
        // The size of a waiting file is not known: it is taken for one like the others.
        let waiting = files as u64;
        let (known, bytes) = (self.sizes.0 + rest.sizes.0, self.sizes.1.saturating_add(rest.sizes.1));
        let behind = if waiting == 0 { Some(0) } else { bytes.checked_div(known).map(|usual| usual.saturating_mul(waiting)) };
        let guess = behind.filter(|_| !rest.unknown && folders == 0)
            .and_then(|behind| self.pace.seconds_for(rest.bytes.saturating_add(behind), rest.files + waiting));
        self.summary.seconds_left = self.left.show(now, guess);
        self.summary != before
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Direction, FolderInfo};
    use super::*;

    const TICK: Duration = Duration::from_millis(100);

    fn job(size: Option<u64>) -> Job {
        Job { size, state: JobState::Running, ..Job::new(1, Direction::Upload, "/a".into(), "/b".into()) }
    }

    /// Let the clock tick for `time` while the copy moves `per_tick` bytes each time.
    fn run(dial: &mut Dial, meter: &Meter, job: &mut Job, now: &mut Instant, time: Duration, per_tick: u64) -> Vec<Option<u64>> {
        (0..time.as_millis() / TICK.as_millis()).map(|_| {
            *now += TICK;
            if per_tick > 0 { meter.report(meter.done() + per_tick, None); }
            dial.read(meter, job, *now);
            job.left
        }).collect()
    }

    fn start(job: &Job) -> (Dial, Meter, Instant) {
        let now = Instant::now();
        (Dial::new(job, now), Meter::new(job.done, job.size), now)
    }

    #[test]
    fn the_speed_is_that_of_the_last_moments_and_falls_to_zero_when_nothing_moves() {
        let mut job = job(Some(1_000_000_000));
        let (mut dial, meter, mut now) = start(&job);
        run(&mut dial, &meter, &mut job, &mut now, Duration::from_secs(4), 1_000_000);
        assert!((job.speed - 10_000_000.0).abs() < 1_000.0, "{}", job.speed);
        assert_eq!((job.done, job.shown, job.elapsed), (40_000_000, 40_000_000, Duration::from_secs(4)));
        assert_eq!(job.stalled, None);
        run(&mut dial, &meter, &mut job, &mut now, Duration::from_secs(3), 0);
        assert_eq!((job.speed, job.left, job.stalled), (0.0, None, None));
        run(&mut dial, &meter, &mut job, &mut now, Duration::from_secs(9), 0);
        assert_eq!(job.stalled, Some(Duration::from_secs(12)));
        run(&mut dial, &meter, &mut job, &mut now, TICK, 1);
        assert_eq!(job.stalled, None);
    }

    #[test]
    fn the_first_buffered_bytes_are_no_record_speed() {
        let mut job = job(Some(1_000_000_000));
        let (mut dial, meter, mut now) = start(&job);
        meter.report(2_000_000, None);
        run(&mut dial, &meter, &mut job, &mut now, TICK, 0);
        assert_eq!(job.speed, 0.0, "too early to say");
        run(&mut dial, &meter, &mut job, &mut now, Duration::from_millis(400), 0);
        assert!(job.speed <= 4_000_000.0, "{}", job.speed);
    }

    #[test]
    fn the_time_left_runs_down_like_a_clock_although_the_speed_wavers() {
        let mut job = job(Some(100_000_000));
        let (mut dial, meter, mut now) = start(&job);
        assert!(run(&mut dial, &meter, &mut job, &mut now, Duration::from_millis(1900), 100_000).iter().all(Option::is_none), "too early to say");
        let mut shown = Vec::new();
        for n in 0..400 { shown.extend(run(&mut dial, &meter, &mut job, &mut now, TICK, if n / 7 % 2 == 0 { 60_000 } else { 140_000 })); }
        let shown: Vec<u64> = shown.into_iter().map(|left| left.expect("a time left")).collect();
        let changes = shown.windows(2).filter(|pair| pair[0] != pair[1]).count();
        let back = shown.windows(2).filter(|pair| pair[1] > pair[0]).count();
        assert!(changes <= 14, "{changes} changes in 40 seconds: {shown:?}");
        assert!(back <= 1, "{shown:?}");
        let (left, truth) = (*shown.last().unwrap(), (100_000_000 - job.done).div_ceil(1_000_000));
        assert!(left.abs_diff(truth) <= 20, "{left} for {truth}");
    }

    #[test]
    fn a_clearly_wrong_time_left_is_replaced() {
        let mut countdown = Countdown::default();
        let now = Instant::now();
        assert_eq!(countdown.show(now, Some(100.0)), Some(105));
        assert_eq!(countdown.show(now + Duration::from_secs(10), Some(104.0)), Some(90), "within the usual error");
        assert_eq!(countdown.show(now + Duration::from_secs(11), Some(300.0)), Some(300));
        assert_eq!(countdown.show(now + Duration::from_secs(12), None), None);
        assert_eq!([0.0, 4.2, 58.0, 61.0, 700.0, 4000.0].map(rounded_up), [5, 5, 60, 75, 720, 4200]);
    }

    #[test]
    fn a_copy_that_goes_on_does_not_pull_the_bar_back() {
        const MIB: u64 = 1024 * 1024;
        let mut job = Job { done: 100 * MIB, shown: 100 * MIB, ..job(Some(200 * MIB)) };
        let (mut dial, meter, now) = start(&job);
        meter.report(96 * MIB, None);
        dial.read(&meter, &mut job, now + TICK);
        assert_eq!((job.done, job.shown), (96 * MIB, 100 * MIB), "the end is copied again");
        meter.report(101 * MIB, None);
        dial.read(&meter, &mut job, now + 2 * TICK);
        assert_eq!((job.done, job.shown), (101 * MIB, 101 * MIB));
        meter.report(MIB, None);
        dial.read(&meter, &mut job, now + 3 * TICK);
        assert_eq!((job.done, job.shown), (MIB, MIB), "it really begins again");
    }

    #[test]
    fn a_folder_counts_what_is_copied_now_and_not_what_it_finds() {
        let info = |counted, done| Some(FolderInfo { counted, files: 5_000, done, ..FolderInfo::default() });
        let mut job = Job { folder: info(false, 0), ..job(None) };
        let (mut dial, meter, mut now) = start(&job);
        run(&mut dial, &meter, &mut job, &mut now, Duration::from_secs(20), 0);
        assert_eq!((job.elapsed, job.stalled), (Duration::ZERO, None), "counting files is neither copying nor a stall");
        job.folder = info(true, 4_000);
        meter.report(3_000_000_000, Some(3_000_050_000));
        for _ in 0..80 {
            run(&mut dial, &meter, &mut job, &mut now, TICK, 0);
            assert_eq!((job.speed, job.left, job.stalled), (0.0, None, None), "folders are created first");
        }
        for done in 4_001..=4_100 {
            job.folder = info(true, done);
            run(&mut dial, &meter, &mut job, &mut now, TICK, 400);
        }
        assert_eq!((job.speed, job.done), (4_000.0, 3_000_040_000));
        // The last 10 000 bytes are 900 files, and their number takes the time.
        assert!(job.left.is_some_and(|left| (80..=105).contains(&left)), "{:?}", job.left);
    }

    #[test]
    fn a_retry_says_which_one_it_is_and_counts_down() {
        let mut job = job(Some(1_000));
        let (mut dial, meter, now) = start(&job);
        meter.wait_for_retry(2, Duration::from_secs(4), "connection reset");
        dial.read(&meter, &mut job, now + Duration::from_millis(1500));
        assert_eq!(job.retry, Some((2, Duration::from_secs(3))));
        assert_eq!(job.note.as_deref(), Some("connection reset"));
        assert_eq!(job.elapsed, Duration::ZERO, "waiting is not copying");
        dial.read(&meter, &mut job, now + Duration::from_secs(30));
        assert_eq!((job.retry, job.stalled), (Some((2, Duration::ZERO)), None));
        meter.goes_on();
        dial.read(&meter, &mut job, now + Duration::from_secs(31));
        assert_eq!((job.retry, job.note), (None, None));
    }

    #[test]
    fn many_small_files_add_up_in_the_summary() {
        let mut now = Instant::now();
        let mut flow = Flow::new(now);
        for left in (0..3_000).rev().step_by(10) {
            now += TICK;
            for _ in 0..10 {
                flow.add(Step { bytes: 2_000, files: 0 });
                flow.file_done(&Job { state: JobState::Done, done: 2_000, ..job(Some(2_000)) });
            }
            flow.tick(Rest::default(), left, 0, now);
            if left == 1_999 {
                let Summary { bytes_per_sec, files_per_sec, seconds_left, .. } = flow.summary;
                assert_eq!((bytes_per_sec, files_per_sec), (200_000.0, 100.0));
                assert!(seconds_left.is_some_and(|left| (15..=30).contains(&left)), "{seconds_left:?}");
            }
        }
    }
}

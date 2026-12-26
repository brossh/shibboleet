//! Downloads.
//!
//! A large file comes over several connections at once, each reading another
//! part of it. The file on this computer is still written strictly from front to
//! back, so that whatever is there can be continued later. What comes too early
//! waits in memory, and therefore the parts are small and near each other.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::sync::Notify;
use tokio::time::{interval_at, Instant, MissedTickBehavior};

use crate::commands::Stamp;
use crate::connection::Connection;
use crate::error::{FtpError, Result};
use crate::pool::{Class, Lease, Pool};
use crate::ramp::Ramp;

const MIB: u64 = 1024 * 1024;
const BLOCK: usize = 256 * 1024;
/// So much may wait in memory, and this much of it only what comes next in the file.
const HELD: usize = 64 * MIB as usize;
const RESERVED: usize = 8 * MIB as usize;
/// When so much is left, a second connection may pay off.
const SPLIT_FROM: u64 = 16 * MIB;
const PART: (u64, u64) = (4 * MIB, 32 * MIB);
/// On a slow line smaller parts are worth it too, but no smaller ones than this.
const LEAST: u64 = MIB / 2;
/// Where two parts meet, and where a part goes on, so many bytes are read twice
/// and compared. Some servers promise to begin in the middle of a file and do
/// not do it, and a file may have been replaced meanwhile.
const OVERLAP: u64 = 1024;
/// A block is passed on after this time even if it is not full.
const FILLING: Duration = Duration::from_millis(100);
const TICK: Duration = Duration::from_millis(50);
/// A connection is kept at least so long before another takes its place.
const KEPT: Duration = Duration::from_secs(2);
const SECOND: Duration = Duration::from_secs(1);
/// So long a part should last to be worth a connection of its own.
const LASTING: Duration = Duration::from_millis(200);
const TRIES: usize = 2;

pub(crate) type Progress<'a> = &'a (dyn Fn(u64) + Send + Sync);

/// Where a download goes.
pub(crate) enum Output {
    File(File),
    Stream(tokio::sync::mpsc::Sender<io::Result<Bytes>>),
}

/// A stretch of the file that is not read completely.
struct Part {
    /// The next byte to come.
    at: u64,
    /// Where the next part begins. The last one goes on to the end of the file, wherever that is.
    end: u64,
    reader: Option<usize>,
    /// When its reader began.
    since: Instant,
    /// Its reader has got something.
    arrives: bool,
    /// Where it was a moment ago, to know how fast it is now.
    mark: (Instant, u64),
}

impl Part {
    fn new(at: u64, end: u64) -> Self {
        let now = Instant::now();
        Self { at, end, reader: None, since: now, arrives: false, mark: (now, at) }
    }
}

struct Plan {
    /// As the server or the caller told it.
    size: Option<u64>,
    /// In the order of the file. Everything before the first one is with the writer.
    parts: Vec<Part>,
    /// What came too early.
    early: BTreeMap<u64, Vec<u8>>,
    /// The last bytes in front of the first part.
    tail: Vec<u8>,
    writer: Option<mpsc::Sender<Vec<u8>>>,
    /// Bytes in memory, together with those that blocks are kept ready for.
    held: usize,
    free: Vec<Vec<u8>>,
    /// Everything before is in the file on this computer.
    written: u64,
    /// Bytes that have come from the server.
    received: u64,
    /// Bytes a second of one reader when it went well.
    usual: f64,
    /// Smaller parts are not worth a connection of their own.
    least: u64,
    workers: usize,
    /// How many there should be.
    wanted: usize,
    /// How many there can be: a server may not be able to begin in the middle of a file.
    most: usize,
    shared_at: Option<Instant>,
    /// The end came earlier than expected once.
    short: bool,
    /// The server went on at a wrong place: from now on it sends everything, and what is here already is thrown away.
    whole: bool,
    /// What the file looked like before several connections read it.
    stamp: Option<Stamp>,
    failed: Option<io::Error>,
}

/// What becomes of a reader after it has brought a block.
#[derive(Debug, PartialEq)]
enum After {
    Read,
    /// Its part is complete, or somebody else has it.
    Next,
}

enum Room {
    Block(Vec<u8>),
    Wait,
    Next,
}

impl Plan {
    fn new(size: Option<u64>, from: u64, tail: Vec<u8>, most: usize, writer: mpsc::Sender<Vec<u8>>) -> Self {
        Self {
            size, parts: vec![Part::new(from, u64::MAX)], early: BTreeMap::new(), tail, writer: Some(writer), held: 0, free: Vec::new(), written: from,
            received: 0, usual: 0.0, least: PART.0, workers: 0, wanted: 1, most, shared_at: None, short: false, whole: false, stamp: None, failed: None,
        }
    }

    fn of(&self, reader: usize) -> Option<usize> { self.parts.iter().position(|part| part.reader == Some(reader)) }

    fn left(&self, part: &Part) -> u64 { part.end.min(self.size.unwrap_or(0)).saturating_sub(part.at) }

    /// Where it is worth to begin a new part: in which one, and how far ahead of its reader.
    fn division(&self) -> Option<(usize, u64)> {
        if self.most < 2 { return None; }
        let all: u64 = self.parts.iter().map(|part| self.left(part)).sum();
        let others = self.wanted.max(2) as u64 - 1;
        // The parts end one after the other, so that on average half of each is waiting in memory.
        let step = (2 * (HELD - RESERVED) as u64 / others).min(all / (others + 1)).clamp(self.least, PART.1);
        let far = self.parts.iter().position(|part| self.left(part) >= step + self.least);
        far.map(|index| (index, step)).or_else(|| {
            let (index, left) = self.parts.iter().map(|part| self.left(part)).enumerate().max_by_key(|(_, left)| *left)?;
            (left >= 2 * self.least).then_some((index, left / 2))
        })
    }

    /// The place where this reader should begin, and the bytes in front of it as far as they are known.
    fn take(&mut self, reader: usize) -> Option<(u64, Vec<u8>)> {
        if self.workers > self.wanted { return None; }
        let index = match self.parts.iter().position(|part| part.reader.is_none()) {
            Some(index) => index,
            None => {
                let (index, ahead) = self.division()?;
                let part = &mut self.parts[index];
                let (at, end) = (part.at + ahead, part.end);
                part.end = at;
                self.parts.insert(index + 1, Part::new(at, end));
                index + 1
            }
        };
        let part = &mut self.parts[index];
        *part = Part { reader: Some(reader), ..Part::new(part.at, part.end) };
        let at = part.at;
        if index == 0 { return Some((at, self.tail.clone())); }
        let before = self.early.range(..at).next_back().filter(|(begin, block)| **begin + block.len() as u64 == at);
        Some((at, before.map(|(_, block)| last(block).to_vec()).unwrap_or_default()))
    }

    /// Somebody else may go on with it.
    fn leave(&mut self, reader: usize) {
        if let Some(index) = self.of(reader) { self.parts[index].reader = None; }
    }

    fn room(&mut self, reader: usize) -> Room {
        let Some(index) = self.of(reader) else { return Room::Next };
        if self.held + BLOCK <= if index == 0 { HELD } else { HELD - RESERVED } {
            self.held += BLOCK;
            return Room::Block(self.free.pop().unwrap_or_else(|| Vec::with_capacity(BLOCK)));
        }
        // What all are waiting for is brought by nobody.
        if index > 0 && self.parts[0].reader.is_none() { return Room::Next; }
        Room::Wait
    }

    /// How much this reader may add to a block with `have` bytes; nothing when its part is gone.
    fn missing(&self, reader: usize, have: usize) -> usize {
        let to_end = self.of(reader).map_or(0, |index| self.parts[index].end.saturating_add(OVERLAP) - self.parts[index].at);
        let whole = if to_end <= BLOCK as u64 + OVERLAP { to_end as usize } else { BLOCK };
        whole.saturating_sub(have)
    }

    /// Something has come for this reader.
    fn arrived(&mut self, reader: usize, count: usize) {
        self.received += count as u64;
        if let Some(index) = self.of(reader) { self.parts[index].arrives = true; }
    }

    fn give_back(&mut self, mut block: Vec<u8>) {
        if block.capacity() < BLOCK { return; }
        block.clear();
        self.free.push(block);
    }

    /// Takes a block from a reader.
    fn put(&mut self, reader: usize, mut block: Vec<u8>) -> After {
        self.held -= BLOCK;
        while let Some(index) = self.of(reader) {
            let (at, end) = (self.parts[index].at, self.parts[index].end);
            let within = block.len().min(usize::try_from(end - at).unwrap_or(usize::MAX));
            // A part is complete when at least one byte could be compared with the next one.
            let reached = at + block.len() as u64;
            if reached < end || (reached == end && self.early.contains_key(&end)) {
                self.parts[index].at = reached;
                self.keep(at, block);
                return After::Read;
            }
            match self.early.get(&end) {
                // Nothing of the next part is there yet: it is quicker to go on than to begin there anew.
                None => {
                    let end = if index + 1 < self.parts.len() { self.parts.remove(index + 1).end } else { u64::MAX };
                    self.parts[index].end = end;
                }
                Some(other) if block[within..].iter().zip(other).all(|(here, there)| here == there) => {
                    block.truncate(within);
                    self.parts.remove(index);
                    self.keep(at, block);
                    return After::Next;
                }
                Some(_) => self.only_first(),
            }
        }
        self.give_back(block);
        After::Next
    }

    /// The server does not begin where it is told to. What the first reader
    /// brings is right, everything after it is not.
    fn only_first(&mut self) {
        for (_, block) in std::mem::take(&mut self.early) {
            self.held -= block.len();
            self.give_back(block);
        }
        self.parts.truncate(1);
        self.parts[0].end = u64::MAX;
        self.alone();
    }

    /// One reader has to do from now on.
    fn alone(&mut self) { (self.most, self.wanted) = (1, 1); }

    fn keep(&mut self, at: u64, mut block: Vec<u8>) {
        if block.is_empty() { self.give_back(block); } else {
            // Short ones come on slow lines, where copying costs nothing in comparison.
            if block.len() < BLOCK / 2 {
                let short = block.as_slice().into();
                self.give_back(std::mem::replace(&mut block, short));
            }
            self.held += block.len();
            self.early.insert(at, block);
        }
        // Also without anything new: now that a part is complete, what waits behind it may be next.
        let first = self.parts.first().map_or(u64::MAX, |part| part.at);
        while let Some(entry) = self.early.first_entry().filter(|entry| *entry.key() < first) {
            let block = entry.remove();
            self.tail.extend_from_slice(last(&block));
            self.tail.drain(..self.tail.len().saturating_sub(OVERLAP as usize));
            // A writer that is gone has left its error.
            if let Some(writer) = &self.writer { let _ = writer.send(block); }
        }
    }

    /// This reader is at the end of the last part, and the file should be longer.
    fn is_short(&self, reader: usize) -> bool {
        self.of(reader).is_some_and(|index| self.parts[index].end == u64::MAX && self.size.is_some_and(|size| self.parts[index].at < size))
    }

    /// The data of this reader has ended. `Ok`: the server says that was all.
    fn ended(&mut self, reader: usize, result: Result<()>) -> Result<()> {
        let Some(index) = self.of(reader) else { return Ok(()) };
        // It began in the middle and has come to another end than the file has.
        if index > 0 && self.parts[index].end == u64::MAX && self.size.is_some_and(|size| self.parts[index].at > size) {
            self.only_first();
            return Ok(());
        }
        let part = &mut self.parts[index];
        if part.end != u64::MAX { return result.and(Err(FtpError::Protocol("the file ended too early".into()))); }
        match result {
            Err(error) if !error.is_lost() || self.size != Some(part.at) => return Err(error),
            // The server cannot say how long the file is. Once more from here on, to be sure.
            Ok(()) if self.size.is_some_and(|size| part.at < size) && !self.short => {
                self.short = true;
                part.reader = None;
            }
            _ => { self.parts.remove(index); }
        }
        Ok(())
    }

    /// Finds out how fast the readers are. When the first one got slow while all
    /// others wait for it or are done, a new data connection takes its place.
    fn watch(&mut self, round_trip: Duration) {
        let mut first = None;
        for (index, part) in self.parts.iter_mut().enumerate().filter(|(_, part)| part.reader.is_some()) {
            let time = part.mark.0.elapsed();
            if time < SECOND { continue; }
            let pace = (part.at - part.mark.1) as f64 / time.as_secs_f64();
            part.mark = (Instant::now(), part.at);
            self.usual = self.usual.max(pace);
            if index == 0 && part.since.elapsed() >= KEPT.max(round_trip * 16) { first = Some((pace, part.at)); }
        }
        if self.usual > 0.0 { self.least = ((self.usual * LASTING.max(round_trip * 8).as_secs_f64()) as u64).clamp(LEAST, PART.0); }
        let Some((pace, at)) = first.filter(|_| self.most > 1) else { return };
        let waited_for = self.held + BLOCK > HELD - RESERVED || self.workers == 1;
        let slow = pace * 4.0 < self.usual && self.left(&self.parts[0]) as f64 > pace * KEPT.as_secs_f64() * 2.0;
        // Unless the disk is the reason. And if it does not help, it is not tried for ever.
        if waited_for && slow && at < self.written + 4 * MIB { (self.parts[0].reader, self.usual) = (None, self.usual / 2.0); }
    }
}

/// The end of a block, long enough to recognise the place.
fn last(block: &[u8]) -> &[u8] { &block[block.len().saturating_sub(OVERLAP as usize)..] }

struct Shared {
    plan: Mutex<Plan>,
    /// Something was written, or read to its end.
    moved: Notify,
    stop: AtomicBool,
}

impl Shared {
    fn plan(&self) -> MutexGuard<'_, Plan> { self.plan.lock().unwrap_or_else(PoisonError::into_inner) }

    /// Runs in a thread of its own.
    fn write(&self, output: Output, from: u64, blocks: &mpsc::Receiver<Vec<u8>>) -> io::Result<()> {
        let mut file = match output {
            Output::File(file) => file,
            Output::Stream(give) => return self.hand_on(&give, blocks),
        };
        file.seek(SeekFrom::Start(from))?;
        while let Ok(block) = blocks.recv() {
            if self.stop.load(Relaxed) { return Ok(()); }
            file.write_all(&block)?;
            let mut plan = self.plan();
            plan.held -= block.len();
            plan.written += block.len() as u64;
            plan.give_back(block);
            drop(plan);
            self.moved.notify_waiters();
        }
        // Something longer may have been there before.
        let end = file.stream_position()?;
        if !self.stop.load(Relaxed) && file.metadata()?.len() > end { file.set_len(end)?; }
        Ok(())
    }

    fn hand_on(&self, give: &tokio::sync::mpsc::Sender<io::Result<Bytes>>, blocks: &mpsc::Receiver<Vec<u8>>) -> io::Result<()> {
        while let Ok(block) = blocks.recv() {
            if self.stop.load(Relaxed) { return Ok(()); }
            let count = block.len();
            give.blocking_send(Ok(block.into())).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            let mut plan = self.plan();
            plan.held -= count;
            plan.written += count as u64;
            drop(plan);
            self.moved.notify_waiters();
        }
        Ok(())
    }
}

/// Lets the thread that writes come to its end when the download is broken off.
struct Stop(Arc<Shared>);
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
        self.0.plan().writer = None;
    }
}

/// Counts a worker as long as it is there.
struct Present<'a>(&'a Shared);
impl Drop for Present<'_> { fn drop(&mut self) { self.0.plan().workers -= 1; } }

/// A block that is being filled; its place in memory is kept.
struct Filling<'a> {
    shared: &'a Shared,
    bytes: Vec<u8>,
    since: Instant,
}

impl Filling<'_> {
    fn put(mut self, reader: usize) -> After {
        let after = self.shared.plan().put(reader, std::mem::take(&mut self.bytes));
        std::mem::forget(self);
        after
    }
}

impl Drop for Filling<'_> {
    fn drop(&mut self) {
        let mut plan = self.shared.plan();
        plan.held -= BLOCK;
        plan.give_back(std::mem::take(&mut self.bytes));
        drop(plan);
        self.shared.moved.notify_waiters();
    }
}

struct Download<'a> {
    pool: &'a Arc<Pool>,
    path: &'a str,
    from: u64,
    shared: Arc<Shared>,
}

/// The last bytes in front of `from`, if the file may be read.
fn tail(file: &mut File, from: u64) -> Vec<u8> {
    let count = from.min(OVERLAP);
    let mut tail = vec![0; count as usize];
    let read = file.seek(SeekFrom::Start(from - count)).and_then(|_| file.read_exact(&mut tail));
    if read.is_ok() { tail } else { Vec::new() }
}

/// Copies the file from the byte `from` on, and returns where it ends. `progress`
/// hears how much of it is on the disk.
pub(crate) async fn download(pool: &Arc<Pool>, path: &str, size: Option<u64>, from: u64, mut output: Output, progress: Progress<'_>) -> Result<u64> {
    if from > 0 && size == Some(from) { return Ok(from); }
    if size.is_some_and(|size| size < from) { return Err(another()); }
    let mut before = Vec::new();
    if from > 0 {
        (before, output) = tokio::task::spawn_blocking(move || {
            let before = if let Output::File(file) = &mut output { tail(file, from) } else { Vec::new() };
            (before, output)
        }).await.map_err(|_| stopped())?;
    }
    let connections = pool.server.options.connections.max(1);
    let most = if size.is_some_and(|size| size.saturating_sub(from) >= SPLIT_FROM) && pool.server.learned().rest != Some(false) { connections } else { 1 };
    let (writer, blocks) = mpsc::channel();
    let shared = Arc::new(Shared { plan: Mutex::new(Plan::new(size, from, before, most, writer)), moved: Notify::new(), stop: AtomicBool::new(false) });
    let _stop = Stop(shared.clone());
    let all = shared.clone();
    let mut writer = tokio::task::spawn_blocking(move || {
        let result = all.write(output, from, &blocks);
        if let Err(error) = result {
            all.plan().failed = Some(error);
            all.moved.notify_waiters();
        }
    });
    let result = Download { pool, path, from, shared: shared.clone() }.run(progress).await;
    if result.is_err() { shared.stop.store(true, Relaxed); }
    // Then the writer comes to its end.
    shared.plan().writer = None;
    let mut tick = interval_at(Instant::now() + TICK, TICK);
    loop {
        tokio::select! {
            ended = &mut writer => break ended.map_err(|_| stopped())?,
            _ = tick.tick() => progress(shared.plan().written),
        }
    }
    let mut plan = shared.plan();
    progress(plan.written);
    if let Some(error) = plan.failed.take() { return Err(error.into()); }
    result.map(|()| plan.written)
}

impl Download<'_> {
    fn plan(&self) -> MutexGuard<'_, Plan> { self.shared.plan() }

    fn hire(&self) -> Present<'_> {
        self.plan().workers += 1;
        Present(&self.shared)
    }

    async fn run(&self, progress: Progress<'_>) -> Result<()> {
        let first = self.pool.lease(Class::Transfer).await?;
        let (mut workers, mut number) = (FuturesUnordered::new(), 0);
        workers.push(self.work(self.hire(), number, Some(first)));
        let mut ramp = Ramp::default();
        // As many as were good for the last large file.
        if let Some(worth) = self.pool.server.learned().worth {
            let mut plan = self.plan();
            if plan.most > 1 { plan.wanted = worth.min(plan.most); }
        }
        let mut tick = interval_at(Instant::now() + TICK, TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let (mut failures, mut received, mut reported) = (0, 0, self.from);
        loop {
            tokio::select! {
                biased;
                Some(ended) = workers.next() => {
                    let mut plan = self.plan();
                    if plan.parts.is_empty() { break; }
                    if let Err(error) = ended {
                        if plan.received > received { failures = 0; }
                        received = plan.received;
                        if plan.workers == 0 {
                            failures += 1;
                            if failures > TRIES || !(error.is_temporary() || error.is_lost()) { return Err(error); }
                        }
                    }
                    // Those who are left are enough for now.
                    plan.wanted = plan.wanted.min(plan.workers).max(1);
                    ramp.interrupt(Instant::now());
                }
                _ = tick.tick() => {
                    let written = self.plan().written;
                    if written > reported { progress(written); }
                    reported = written;
                    self.adjust(&mut ramp);
                }
            }
            let missing = {
                let plan = self.plan();
                // The writer has given up; its error is told at the end.
                if plan.failed.is_some() { return Ok(()); }
                plan.wanted.saturating_sub(plan.workers)
            };
            for _ in 0..missing {
                number += 1;
                workers.push(self.work(self.hire(), number, None));
            }
        }
        drop(workers);
        self.check().await
    }

    /// Decides how many connections there should be.
    fn adjust(&self, ramp: &mut Ramp) {
        let round_trip = self.pool.server.learned().round_trip.unwrap_or_default();
        let mut plan = self.plan();
        plan.watch(round_trip);
        let reading = plan.parts.iter().filter(|part| part.reader.is_some() && part.arrives).count();
        if plan.most < 2 || reading < plan.wanted || plan.workers != plan.wanted { return; }
        let Some(wanted) = ramp.measure(plan.wanted, plan.received, round_trip, Instant::now()) else { return };
        let Some((best, rate)) = ramp.best() else { return };
        self.pool.server.learn(|learned| learned.worth = Some(best));
        let wanted = wanted.min(plan.most);
        // A new connection needs time before it is of any use.
        let left: u64 = plan.parts.iter().map(|part| plan.left(part)).sum();
        let soon = (left as f64) < rate * (Duration::from_millis(500) + round_trip * 10).as_secs_f64();
        if wanted < plan.wanted || (!soon && plan.division().is_some()) { plan.wanted = wanted; }
    }

    /// Reads parts with one connection as long as there are any.
    async fn work(&self, _present: Present<'_>, number: usize, mut lease: Option<Lease>) -> Result<()> {
        while !self.plan().parts.is_empty() {
            let mut held = match lease.take() {
                Some(lease) => lease,
                None if self.plan().workers == 1 => self.pool.lease(Class::Transfer).await?,
                None => match self.pool.extra().await {
                    Some(lease) => lease,
                    None => break,
                },
            };
            let Some((at, before)) = self.plan().take(number) else { break };
            let result = self.read(held.connection(), number, at, &before).await;
            self.plan().leave(number);
            self.shared.moved.notify_waiters();
            // Only a connection that is at rest can go on.
            if result? && (held.connection().is_quiet() || held.connection().settle().await) { lease = Some(held); }
        }
        Ok(())
    }

    /// When the file was read in several goes, it must have been the same all
    /// the time. A log may grow: its beginning is still the same, as was seen
    /// wherever two parts met.
    async fn check(&self) -> Result<()> {
        let Some(before) = self.plan().stamp else { return Ok(()) };
        let mut lease = self.pool.lease(Class::Command).await?;
        match lease.connection().stamp(self.path).await {
            Ok(after) if after != before && after.size.is_none_or(|size| before.size.is_none_or(|before| size <= before)) => Err(changed()),
            _ => Ok(()),
        }
    }

    /// Reads one part. `false`: the connection is needed more by somebody else.
    async fn read(&self, connection: &mut Connection, number: usize, at: u64, known: &[u8]) -> Result<bool> {
        let server = self.pool.server.clone();
        if number > 0 && self.plan().stamp.is_none() {
            let stamp = connection.stamp(self.path).await?;
            let mut plan = self.plan();
            if stamp.size.is_some_and(|now| plan.size.is_some_and(|size| now < size)) {
                // The first reader has the file open and may go on.
                if plan.workers == 1 { return Err(changed()); }
                plan.alone();
                return Ok(true);
            }
            plan.size = stamp.size.or(plan.size);
            plan.stamp = Some(stamp);
        }
        let command = format!("RETR {}", self.path);
        // What comes first is compared with the bytes that are here already.
        let whole = server.learned().rest == Some(false) || self.plan().whole;
        let mut skip = if whole { at } else { known.len() as u64 };
        let mut data = match connection.begin(connection.place(at - skip), &command).await {
            Err(FtpError::Unsupported(_)) if at > skip => {
                server.learn(|learned| learned.rest = Some(false));
                self.plan().alone();
                if self.plan().workers > 1 { return Ok(true); }
                // Then from the beginning, and what is here already is thrown away.
                if !connection.settle().await { return Err(FtpError::ConnectionLost("the server does not answer any more".into())); }
                skip = at;
                connection.begin(connection.place(0), &command).await?
            }
            other => other?,
        };
        let limit = server.limits.data;
        let mut before = Vec::new();
        while skip > 0 {
            let compared = skip.min(known.len() as u64);
            let rest = if skip > compared { skip - compared } else { skip };
            let count = connection.read(&mut data, &mut before, usize::try_from(rest).unwrap_or(BLOCK).min(BLOCK), limit).await?;
            if count == 0 {
                // Unless the server says that it only broke off.
                connection.finish(data).await?;
                return Err(if at == self.from { another() } else { changed() });
            }
            skip -= count as u64;
            if skip >= known.len() as u64 { before.clear(); }
        }
        if before != known {
            if at == self.from { return Err(another()); }
            if whole { return Err(changed()); }
            let mut plan = self.plan();
            plan.whole = true;
            plan.alone();
            return Err(FtpError::ConnectionLost("the server went on at the wrong place".into()));
        }
        loop {
            let Some(mut block) = self.block(number).await else { break };
            let mut end = None;
            while end.is_none() {
                let (most, patience) = {
                    let plan = self.plan();
                    (plan.missing(number, block.bytes.len()), if plan.workers > 1 { limit / 8 } else { limit })
                };
                if most == 0 || (!block.bytes.is_empty() && block.since.elapsed() >= FILLING) { break; }
                match connection.read(&mut data, &mut block.bytes, most, patience).await {
                    Ok(0) => end = Some(Ok(())),
                    Ok(count) => self.plan().arrived(number, count),
                    Err(error) => end = Some(Err(error)),
                }
            }
            let after = block.put(number);
            self.shared.moved.notify_waiters();
            if let Some(end) = end {
                let mut result = match end {
                    Ok(()) => connection.finish(data).await,
                    error => error,
                };
                if result.is_ok() && self.plan().is_short(number) {
                    // The folder was perhaps read long ago. What the server says now tells whether something is missing.
                    if let Some(size) = connection.size(self.path).await? {
                        let mut plan = self.plan();
                        plan.size = Some(size);
                        if plan.is_short(number) { result = Err(FtpError::ConnectionLost("the file ended too early".into())); }
                    }
                }
                return self.plan().ended(number, result).map(|()| true);
            }
            if after == After::Next { break; }
            if self.step_aside() { return Ok(false); }
        }
        // The server has more to say, but others read that.
        drop(data);
        connection.ask_ahead();
        Ok(true)
    }

    /// Whether this connection should go to somebody who waits for one.
    fn step_aside(&self) -> bool {
        let mut plan = self.plan();
        if plan.shared_at.is_some_and(|since| since.elapsed() < KEPT) || !self.pool.server.restarts() || !self.pool.others_wait(plan.workers) { return false; }
        plan.shared_at = Some(Instant::now());
        true
    }

    /// A place in memory for the next bytes; `None`: this reader is needed elsewhere.
    async fn block(&self, number: usize) -> Option<Filling<'_>> {
        loop {
            let moved = self.shared.moved.notified();
            let room = self.plan().room(number);
            match room {
                Room::Block(bytes) => return Some(Filling { shared: &self.shared, bytes, since: Instant::now() }),
                Room::Next => return None,
                Room::Wait => moved.await,
            }
        }
    }
}

fn stopped() -> FtpError { FtpError::Local(io::Error::other("the file could not be written")) }

fn another() -> FtpError { FtpError::Protocol("what is here already is not the beginning of this file".into()) }

fn changed() -> FtpError { FtpError::Protocol("the file was changed while it was copied".into()) }

#[cfg(test)]
mod tests {
    use super::*;

    /// Always the same numbers for the same seed, so that a failure can be repeated.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, count: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % count
        }
        fn once_in(&mut self, count: u64) -> bool { self.below(count) == 0 }
    }

    /// Repeats itself only after a length that has nothing to do with blocks and parts.
    struct Content(Vec<u8>);

    impl Content {
        const PERIOD: usize = 1_048_583;
        fn new() -> Self { Self((0..2 * Self::PERIOD as u32).map(|n| (n % Self::PERIOD as u32).wrapping_mul(0x9E37_79B9).to_le_bytes()[3]).collect()) }
        fn at(&self, at: u64, count: usize) -> &[u8] {
            let begin = (at % Self::PERIOD as u64) as usize;
            &self.0[begin..begin + count.min(Self::PERIOD)]
        }
    }

    /// A reader with what it has in its hands: where its stream is, and the block it fills.
    type Reader = Option<(u64, Option<Vec<u8>>)>;

    #[test]
    fn what_waited_is_written_when_the_part_in_front_ends_exactly_at_a_block() {
        let (sender, blocks) = mpsc::channel();
        let bytes: Vec<u8> = (0..3000).map(|n| (n % 251) as u8).collect();
        let mut plan = Plan::new(Some(3000), 0, Vec::new(), 2, sender);
        plan.parts = vec![Part { reader: Some(0), ..Part::new(0, 1000) }, Part { reader: Some(1), ..Part::new(1000, u64::MAX) }];
        let put = |plan: &mut Plan, reader, range: std::ops::Range<usize>| {
            plan.held += BLOCK;
            plan.put(reader, bytes[range].to_vec())
        };
        put(&mut plan, 1, 1000..3000);
        plan.ended(1, Ok(())).expect("its end");
        assert_eq!(put(&mut plan, 0, 0..1000), After::Read, "one byte is still to be compared");
        assert_eq!(put(&mut plan, 0, 1000..1024), After::Next);
        assert!(plan.parts.is_empty() && plan.early.is_empty());
        assert!(blocks.try_iter().flatten().eq(bytes.iter().copied()), "all of it goes to the disk");
    }

    /// Lets readers bring the file in any order, fail, and be overtaken, and
    /// checks what is written. `lies`: the server always begins at the front.
    fn play(content: &Content, seed: u64, mut lies: bool) {
        let mut dice = Dice(seed * 7919 + 1);
        let size = 20 * MIB + dice.below(40 * MIB);
        let from = if lies { 0 } else { dice.below(3 * MIB) };
        let (sender, blocks) = mpsc::channel();
        let mut plan = Plan::new(Some(size), from, Vec::new(), 8, sender);
        plan.least = LEAST;
        let mut readers: Vec<Reader> = Vec::new();
        let mut written = from;
        let mut steps = 0;
        while !plan.parts.is_empty() || plan.held > 0 {
            steps += 1;
            assert!(steps < 200_000, "seed {seed}: it does not come to an end");
            if dice.once_in(300) { plan.wanted = (1 + dice.below(8) as usize).min(plan.most); }
            while readers.len() < plan.wanted { readers.push(None); }
            if plan.most == 1 && lies { (lies, plan.wanted) = (false, 1); }
            plan.workers = readers.len();
            if dice.once_in(3) {
                if let Ok(block) = blocks.try_recv() {
                    for (index, piece) in block.chunks(4096).enumerate() {
                        assert!(piece == content.at(written + 4096 * index as u64, piece.len()), "seed {seed}: wrong content at {written}");
                    }
                    written += block.len() as u64;
                    plan.held -= block.len();
                    plan.written = written;
                    plan.give_back(block);
                }
            }
            if plan.parts.is_empty() { continue; }
            let who = dice.below(readers.len() as u64) as usize;
            let Some((at, block)) = readers[who].take() else {
                match plan.take(who) {
                    // As the real reader does it: from now on everything is read from the front, and that is right.
                    Some((_, known)) if lies && content.at(0, known.len()) != known => {
                        lies = false;
                        plan.alone();
                        plan.leave(who);
                    }
                    Some((at, known)) => {
                        assert!(content.at(at - known.len() as u64, known.len()) == known, "seed {seed}: something wrong was kept in front of {at}");
                        readers[who] = Some((if lies { 0 } else { at }, None));
                    }
                    None if who + 1 == readers.len() && who > 0 => { readers.pop(); }
                    None => {}
                }
                continue;
            };
            let mut block = match block {
                Some(block) => block,
                None => match plan.room(who) {
                    Room::Block(block) => block,
                    Room::Wait => { readers[who] = Some((at, None)); continue; }
                    Room::Next => { plan.leave(who); continue; }
                },
            };
            let count = plan.missing(who, block.len()).min(1 + dice.below(200_000) as usize).min(size.saturating_sub(at) as usize);
            block.extend_from_slice(content.at(at, count));
            plan.arrived(who, count);
            assert!(plan.held <= HELD, "seed {seed}: {} bytes in memory", plan.held);
            let (at, ended, broken) = (at + count as u64, at + count as u64 == size && count == 0, dice.once_in(400));
            if !ended && !broken && plan.missing(who, block.len()) > 0 && !dice.once_in(8) {
                readers[who] = Some((at, Some(block)));
                continue;
            }
            let after = plan.put(who, block);
            if ended {
                // A part that did not end where it should is somebody else's to repeat.
                let _ = plan.ended(who, Ok(()));
            }
            if ended || broken || after == After::Next { plan.leave(who); } else { readers[who] = Some((at, None)); }
        }
        assert_eq!(written, size, "seed {seed}");
        assert!(plan.early.is_empty() && plan.held == 0, "seed {seed}: {} bytes are left", plan.held);
    }

    #[test]
    fn the_parts_come_together_in_whatever_order_they_are_read() {
        let content = Content::new();
        for seed in 0..60 { play(&content, seed, false); }
    }

    #[test]
    fn the_file_is_right_even_if_the_server_begins_at_the_front_every_time() {
        let content = Content::new();
        for seed in 0..30 { play(&content, seed, true); }
    }

    #[test]
    fn parts_are_near_each_other_and_not_too_small() {
        let (sender, _blocks) = mpsc::channel();
        let mut plan = Plan::new(Some(1000 * MIB), 0, Vec::new(), 8, sender);
        plan.wanted = 8;
        let begins: Vec<u64> = (0..8).map(|reader| plan.take(reader).expect("a part").0 / MIB).collect();
        assert_eq!(begins, [0, 16, 32, 48, 64, 80, 96, 112]);
        let (sender, _blocks) = mpsc::channel();
        let mut plan = Plan::new(Some(17 * MIB), 0, Vec::new(), 8, sender);
        plan.wanted = 8;
        let begins: Vec<u64> = (0..8).map_while(|reader| plan.take(reader)).map(|(at, _)| at).collect();
        assert!(begins.len() >= 3 && begins[1..].iter().all(|begin| *begin >= 4 * MIB), "{begins:?}");
        assert_eq!(plan.parts.last().map(|part| part.end), Some(u64::MAX));
    }
}

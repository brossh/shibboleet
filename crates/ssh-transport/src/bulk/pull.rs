//! One file from the server over every channel there is. The channels take the next piece
//! whenever they have room, the pieces are put back in order, and the local file only ever
//! grows at its end: whatever happens, it is a whole beginning of the file.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs::File;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use tokio::time::{Instant, Interval};

use super::disk::Writer;
use super::flow::{Room, Turn};
use super::{keep, Lane, Lanes, Pulse, Seen, Told, LIVELY, PATIENCE, PATIENCE_AMONG_OTHERS, TICK, WORTH_SHARING};
use crate::error::{Result, SftpErrorKind, TransportError};
use crate::sftp::Mode;
use crate::sftp_v6::{Handle, Reading, Statting};

/// A piece that is this late is asked for on a second channel as well.
const LATE: Duration = Duration::from_millis(500);

/// How a download ended.
#[derive(Debug)]
pub enum Pulled {
    /// The local file is complete up to `end`; `seen` is the file it came from.
    Done { end: u64, seen: Seen },
    /// It is not the file any more that the first `from` bytes came from.
    Changed,
}

struct Piece {
    at: u64,
    len: u32,
    since: Instant,
    room: Room,
    answer: Reading,
}

/// The file open on one channel.
struct Run {
    lane: Arc<Lane>,
    handle: Handle,
    out: VecDeque<Piece>,
    pulse: Pulse,
    turn: Turn,
}

impl Run {
    fn new(lane: Arc<Lane>, handle: Handle) -> Self {
        let turn = lane.down.turn();
        Self { lane, handle, out: VecDeque::new(), pulse: Pulse::new(), turn }
    }

    fn is_lively(&self) -> bool { self.out.is_empty() || self.lane.requests().quiet_for() < LIVELY }
}

type Opening<'a> = Pin<Box<dyn Future<Output = Result<Handle>> + Send + 'a>>;

pub(super) struct Pull<'a> {
    lanes: &'a Lanes,
    path: &'a str,
    local: &'a std::path::Path,
    from: u64,
    seen: Seen,
    /// Whoever takes the bytes counts on this size.
    fixed: bool,
    /// The first byte nobody asked for yet.
    next: u64,
    /// Where the file ends, as far as is known.
    end: u64,
    /// The server told no size: ask for one piece after the other until the end shows.
    open_end: bool,
    /// Pieces that have to be asked for once more.
    again: BTreeMap<u64, u32>,
    /// Pieces that arrived before their turn.
    held: BTreeMap<u64, Bytes>,
    /// The next byte the disk needs.
    due: u64,
    /// Pieces that were asked for on a second channel, or will be.
    doubled: HashSet<u64>,
    writer: Writer,
    shown: u64,
    checking: Option<Statting>,
    runs: Vec<Run>,
    opening: Vec<(Arc<Lane>, Opening<'a>)>,
    tried: Vec<u64>,
    error: Option<TransportError>,
    tick: Interval,
}

impl<'a> Pull<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(lanes: &'a Lanes, lane: Arc<Lane>, handle: Handle, path: &'a str, local: &'a std::path::Path, file: File, from: u64, seen: Seen) -> Self {
        Self::into(lanes, lane, handle, path, local, Writer::start(file, from), from, seen, false)
    }

    /// The same for somebody who takes the bytes from memory.
    pub fn piped(lanes: &'a Lanes, lane: Arc<Lane>, handle: Handle, path: &'a str, writer: Writer, from: u64, seen: Seen) -> Self {
        Self::into(lanes, lane, handle, path, std::path::Path::new(path), writer, from, seen, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn into(lanes: &'a Lanes, lane: Arc<Lane>, handle: Handle, path: &'a str, local: &'a std::path::Path, writer: Writer, from: u64, seen: Seen, fixed: bool) -> Self {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let open_end = seen.size == 0;
        Self {
            lanes, path, local, from, seen, fixed, next: from, end: if open_end { u64::MAX } else { seen.size }, open_end,
            again: BTreeMap::new(), held: BTreeMap::new(), due: from, doubled: HashSet::new(),
            writer, shown: from,
            // The size may be from a listing; it comes again with the first bytes.
            checking: Some(lane.requests().fstat_at(&handle)),
            tried: vec![lane.id],
            runs: vec![Run::new(lane, handle)],
            opening: Vec::new(), error: None, tick,
        }
    }

    pub fn poll(&mut self, cx: &mut Context<'_>, progress: Told<'_>) -> Poll<Result<Pulled>> {
        let local = |local: &std::path::Path, source| TransportError::LocalIo { path: local.display().to_string(), source };
        while self.tick.poll_tick(cx).is_ready() { self.look_around(); }
        if let Some(checking) = &mut self.checking {
            if let Poll::Ready(now) = Pin::new(checking).poll(cx) {
                self.checking = None;
                if let Some(now) = now.ok().map(|attrs| self.runs.first().map_or(self.seen, |run| run.lane.seen_in(&attrs))) {
                    if now != self.seen && !self.adopt(now) { return Poll::Ready(Ok(Pulled::Changed)); }
                }
            }
        }
        self.poll_opening(cx);
        let mut written;
        loop {
            written = match self.writer.poll_written(cx) {
                Ok(written) => written,
                Err(error) => return Poll::Ready(Err(local(self.local, error))),
            };
            let answered = self.poll_answers(cx);
            let asked = self.hand_out(cx, written);
            if !answered && !asked { break; }
        }
        if written != self.shown {
            self.shown = written;
            progress(written, (!self.open_end).then_some(self.end));
        }
        if self.due >= self.end && self.checking.is_none() {
            return match self.writer.poll_finish(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Err(error)) => Poll::Ready(Err(local(self.local, error))),
                Poll::Ready(Ok(end)) => {
                    progress(end, Some(end));
                    Poll::Ready(Ok(Pulled::Done { end, seen: self.seen }))
                }
            };
        }
        if self.runs.is_empty() && self.opening.is_empty() {
            return Poll::Ready(Err(self.error.take().unwrap_or(TransportError::ConnectionLost("no channel is left".into()))));
        }
        Poll::Pending
    }

    /// The file is not what the listing said. That is fine as long as nothing is there
    /// yet that came from the older one.
    fn adopt(&mut self, now: Seen) -> bool {
        if self.from > 0 || self.fixed && now.size != self.seen.size { return false; }
        self.seen = now;
        if now.size > 0 {
            self.open_end = false;
            self.end = now.size;
        }
        true
    }

    fn poll_opening(&mut self, cx: &mut Context<'_>) {
        let mut at = 0;
        while at < self.opening.len() {
            let Poll::Ready(opened) = self.opening[at].1.as_mut().poll(cx) else { at += 1; continue };
            let (lane, _) = self.opening.swap_remove(at);
            match opened {
                Ok(handle) => self.runs.push(Run::new(lane, handle)),
                // It says nothing about the copy, which goes on elsewhere or is tried again.
                Err(error) => log::debug!("{lane:?} does not help with {}: {error}", self.path),
            }
        }
    }

    /// Ten times a second: use channels that came since, and leave silent ones.
    fn look_around(&mut self) {
        for at in 0..self.runs.len() {
            let others = self.runs.iter().enumerate().any(|(other, run)| other != at && run.is_lively());
            let run = &mut self.runs[at];
            let Some(front) = run.out.front() else { continue };
            let quiet = run.lane.requests().quiet_for().min(front.since.elapsed());
            if quiet >= if others { PATIENCE_AMONG_OTHERS } else { PATIENCE } {
                run.lane.give_up();
                keep(&mut self.error, TransportError::Sftp { op: "download", path: self.path.to_owned(), kind: SftpErrorKind::Timeout });
            } else if others && !run.pulse.silent && run.pulse.is_overdue(quiet, run.lane.distance()) {
                run.pulse.silent = true;
                for piece in &run.out {
                    if piece.at >= self.due && !self.held.contains_key(&piece.at) && self.doubled.insert(piece.at) { self.again.insert(piece.at, piece.len); }
                }
            }
        }
        self.leave_dead_lanes();
        if self.open_end || self.end.saturating_sub(self.next) < WORTH_SHARING { return; }
        for lane in self.lanes.all() {
            if self.tried.contains(&lane.id) { continue; }
            self.tried.push(lane.id);
            let (path, seen, theirs) = (self.path, self.seen, lane.clone());
            self.opening.push((lane, Box::pin(async move {
                let handle = theirs.sftp().open(path, Mode::Read).await?;
                // Behind one name there may be several machines, and files are replaced.
                let now = theirs.requests().fstat(&handle).await?;
                if theirs.seen_in(&now) != seen { return Err(TransportError::Protocol("this connection shows another file".into())); }
                Ok(handle)
            })));
        }
    }

    fn leave_dead_lanes(&mut self) {
        let mut at = 0;
        while at < self.runs.len() {
            if self.runs[at].lane.is_dead() { self.leave(at); } else { at += 1; }
        }
    }

    /// What one channel still owes goes to the others.
    fn leave(&mut self, at: usize) {
        let run = self.runs.swap_remove(at);
        for piece in run.out {
            if piece.at < self.due || self.held.contains_key(&piece.at) || self.runs.iter().any(|run| run.out.iter().any(|other| other.at == piece.at)) { continue; }
            self.again.insert(piece.at, piece.len);
            self.doubled.remove(&piece.at);
        }
    }

    fn poll_answers(&mut self, cx: &mut Context<'_>) -> bool {
        let mut any = false;
        let mut at = 0;
        'runs: while at < self.runs.len() {
            while let Some(front) = self.runs[at].out.front_mut() {
                let Poll::Ready(answer) = Pin::new(&mut front.answer).poll(cx) else { break };
                any = true;
                let run = &mut self.runs[at];
                let Some(piece) = run.out.pop_front() else { break };
                run.pulse.answered();
                match answer {
                    Ok(Some(data)) => {
                        run.lane.down.done(piece.room, run.lane.distance());
                        let got = data.len().min(piece.len as usize);
                        if got < piece.len as usize {
                            run.lane.gives_less(got as u32, piece.at + (got as u64) < self.end);
                            self.again.insert(piece.at + got as u64, piece.len - got as u32);
                        }
                        self.arrived(piece.at, data.slice(..got));
                    }
                    Ok(None) => self.ends_at(piece.at),
                    Err(kind) => {
                        if matches!(kind, SftpErrorKind::Connection(_)) { run.lane.give_up(); }
                        keep(&mut self.error, TransportError::Sftp { op: "download", path: self.path.to_owned(), kind });
                        if piece.at >= self.due { self.again.insert(piece.at, piece.len); }
                        self.leave(at);
                        continue 'runs;
                    }
                }
            }
            at += 1;
        }
        any
    }

    fn arrived(&mut self, at: u64, data: Bytes) {
        if at < self.due || data.is_empty() { return; }
        self.held.entry(at).or_insert(data);
        while let Some(piece) = self.held.remove(&self.due) {
            self.doubled.remove(&self.due);
            self.due += piece.len() as u64;
            self.writer.push(piece);
        }
    }

    /// The file has no byte at `at`.
    fn ends_at(&mut self, at: u64) {
        self.end = self.end.min(at.max(self.due));
        self.open_end = false;
        let end = self.end;
        self.again.retain(|at, _| *at < end);
        self.next = self.next.min(end).max(self.due);
    }

    /// Ask for more wherever there is room.
    fn hand_out(&mut self, cx: &mut Context<'_>, written: u64) -> bool {
        let mut any = false;
        // The channel beside the terminal is free as soon as another one can do it.
        let best = self.runs.iter().filter(|run| !run.pulse.silent).map(|run| run.lane.kind()).min();
        for at in 0..self.runs.len() {
            if self.runs[at].pulse.silent || Some(self.runs[at].lane.kind()) != best {
                self.runs[at].turn.leave();
                continue;
            }
            loop {
                let Some((from, len, again)) = self.choose(at, written) else {
                    self.runs[at].turn.leave();
                    break;
                };
                let run = &mut self.runs[at];
                let Poll::Ready(room) = run.lane.down.poll_take(&mut run.turn, len as usize, run.out.is_empty(), cx) else { break };
                if let Some(whole) = again {
                    self.again.remove(&from);
                    if whole > len { self.again.insert(from + u64::from(len), whole - len); }
                } else if from == self.next {
                    self.next += u64::from(len);
                } else {
                    self.doubled.insert(from);
                }
                let run = &mut self.runs[at];
                if run.out.is_empty() { run.pulse.starts(); }
                let answer = run.lane.requests().read_at(&run.handle, from, len);
                run.out.push_back(Piece { at: from, len, since: Instant::now(), room, answer });
                any = true;
            }
        }
        any
    }

    /// What to ask this channel for: where, how much, and how long the piece is that has to
    /// be asked for once more.
    fn choose(&mut self, at: usize, written: u64) -> Option<(u64, u32, Option<u32>)> {
        // It came after all, from the channel that was silent.
        while self.again.first_key_value().is_some_and(|(at, len)| at + u64::from(*len) <= self.due || self.held.get(at).is_some_and(|piece| piece.len() >= *len as usize)) {
            self.again.pop_first();
        }
        if self.open_end && self.runs.iter().any(|run| !run.out.is_empty()) { return None; }
        let chunk = self.runs[at].lane.read_chunk();
        if let Some((from, len)) = self.again.first_key_value() { return Some((*from, (*len).min(chunk), Some(*len))); }
        if self.next < self.end && self.next < written + self.writer.ahead() { return Some((self.next, (self.end - self.next).min(u64::from(chunk)) as u32, None)); }
        self.late_piece(at).map(|(from, len)| (from, len, None))
    }

    /// The oldest piece another channel is late with, when nothing else is left to do.
    fn late_piece(&self, mine: usize) -> Option<(u64, u32)> {
        self.runs.iter().enumerate().filter(|(at, _)| *at != mine)
            .filter_map(|(_, run)| run.out.iter().find(|piece| piece.at >= self.due && !self.held.contains_key(&piece.at) && !self.doubled.contains(&piece.at)))
            .filter(|piece| piece.since.elapsed() > LATE)
            .min_by_key(|piece| piece.at)
            .map(|piece| (piece.at, piece.len))
    }
}

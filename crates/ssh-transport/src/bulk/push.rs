//! One file to the server over every channel there is. A server takes only a fixed amount
//! per channel before it answers, so on a long line several channels are several times as
//! fast. Each writes its pieces at their own places in the same file.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use tokio::time::{Instant, Interval};

use super::disk::Reader;
use super::flow::{Room, Turn};
use super::{keep, Lane, Lanes, Pulse, Told, LIVELY, PATIENCE, PATIENCE_AMONG_OTHERS, TICK, WORTH_SHARING};
use crate::error::{Result, SftpErrorKind, TransportError};
use crate::sftp::Mode;
use crate::sftp_v6::{Handle, Writing};

/// How much of the local file is read early.
const AHEAD: usize = 16 * 1024 * 1024;

struct Piece {
    at: u64,
    data: Bytes,
    since: Instant,
    room: Room,
    answer: Writing,
}

struct Run {
    lane: Arc<Lane>,
    handle: Handle,
    out: VecDeque<Piece>,
    pulse: Pulse,
    turn: Turn,
}

impl Run {
    fn new(lane: Arc<Lane>, handle: Handle) -> Self {
        let turn = lane.up.turn();
        Self { lane, handle, out: VecDeque::new(), pulse: Pulse::new(), turn }
    }

    fn is_lively(&self) -> bool { self.out.is_empty() || self.lane.requests().quiet_for() < LIVELY }
}

type Opening<'a> = Pin<Box<dyn Future<Output = Result<Handle>> + Send + 'a>>;

pub(super) struct Push<'a> {
    lanes: &'a Lanes,
    path: &'a str,
    local: &'a std::path::Path,
    size: u64,
    reader: Reader,
    /// A piece that was read but has no room yet.
    ready: Option<(u64, Bytes)>,
    /// Pieces that have to be sent once more.
    again: BTreeMap<u64, Bytes>,
    /// Everything before this offset is on the server.
    low: u64,
    /// What is there beyond it: start and end.
    islands: BTreeMap<u64, u64>,
    shown: u64,
    runs: Vec<Run>,
    opening: Vec<(Arc<Lane>, Opening<'a>)>,
    closing: Vec<(Arc<Lane>, Writing, Instant)>,
    /// The file as the caller opened it; it is given back at the end.
    first: u64,
    tried: Vec<u64>,
    error: Option<TransportError>,
    tick: Interval,
}

impl<'a> Push<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(lanes: &'a Lanes, lane: Arc<Lane>, handle: Handle, path: &'a str, local: &'a std::path::Path, file: File, from: u64, size: u64) -> Self {
        let reader = Reader::start(file, from, size, lane.write_chunk() as usize, AHEAD);
        Self::out_of(lanes, lane, handle, path, local, reader, from, size)
    }

    /// `local` is only what the source is called.
    #[allow(clippy::too_many_arguments)]
    pub fn out_of(lanes: &'a Lanes, lane: Arc<Lane>, handle: Handle, path: &'a str, local: &'a std::path::Path, reader: Reader, from: u64, size: u64) -> Self {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Self {
            lanes, path, local, size,
            reader,
            ready: None, again: BTreeMap::new(), low: from, islands: BTreeMap::new(), shown: from,
            first: lane.id, tried: vec![lane.id],
            runs: vec![Run::new(lane, handle)],
            opening: Vec::new(), closing: Vec::new(), error: None, tick,
        }
    }

    /// Ready when every byte is confirmed; the handle the caller gave comes back open.
    pub fn poll(&mut self, cx: &mut Context<'_>, progress: Told<'_>) -> Poll<Result<(Arc<Lane>, Handle)>> {
        while self.tick.poll_tick(cx).is_ready() { self.look_around(); }
        self.poll_opening(cx);
        loop {
            let answered = self.poll_answers(cx);
            let sent = match self.hand_out(cx) {
                Ok(sent) => sent,
                Err(source) => return Poll::Ready(Err(TransportError::LocalIo { path: self.local.display().to_string(), source })),
            };
            if !answered && !sent { break; }
        }
        if self.low != self.shown {
            self.shown = self.low;
            progress(self.low, Some(self.size));
        }
        if self.low >= self.size {
            // The other channels close the file before anything else is done to it. One that
            // still owes an answer is not waited for: others have done its work, and nothing
            // of it may arrive later.
            self.opening.clear();
            if let Some(ready) = self.runs.iter().find(|run| run.lane.id == self.first && run.out.is_empty()).or(self.runs.iter().find(|run| run.out.is_empty())) {
                self.first = ready.lane.id;
            }
            while let Some(at) = self.runs.iter().position(|run| run.lane.id != self.first) {
                if !self.runs[at].out.is_empty() {
                    self.runs[at].lane.give_up();
                    self.leave(at);
                    continue;
                }
                let run = self.runs.swap_remove(at);
                let closing = run.lane.requests().close_at(run.handle);
                self.closing.push((run.lane, closing, Instant::now()));
            }
            let mut failed = None;
            self.closing.retain_mut(|(_, closing, _)| match Pin::new(closing).poll(cx) {
                Poll::Pending => true,
                // All was confirmed before the line broke, and the server closes it then.
                Poll::Ready(Ok(()) | Err(SftpErrorKind::Connection(_))) => false,
                Poll::Ready(Err(kind)) => { failed = Some(kind); false }
            });
            if let Some(kind) = failed { return Poll::Ready(Err(self.error_of(kind))); }
            if !self.closing.is_empty() { return Poll::Pending; }
            if let Some(run) = self.runs.pop() { return Poll::Ready(Ok((run.lane, run.handle))); }
        }
        if self.runs.is_empty() && self.opening.is_empty() {
            return Poll::Ready(Err(self.error.take().unwrap_or(TransportError::ConnectionLost("no channel is left".into()))));
        }
        Poll::Pending
    }

    fn error_of(&self, kind: SftpErrorKind) -> TransportError {
        TransportError::Sftp { op: "upload", path: self.path.to_owned(), kind }
    }

    fn poll_opening(&mut self, cx: &mut Context<'_>) {
        let mut at = 0;
        while at < self.opening.len() {
            let Poll::Ready(opened) = self.opening[at].1.as_mut().poll(cx) else { at += 1; continue };
            let (lane, _) = self.opening.swap_remove(at);
            // A server that does not let the file be opened twice gets it over one channel.
            if let Ok(handle) = opened { self.runs.push(Run::new(lane, handle)); }
        }
    }

    fn look_around(&mut self) {
        for at in 0..self.runs.len() {
            let others = self.runs.iter().enumerate().any(|(other, run)| other != at && run.is_lively());
            let run = &mut self.runs[at];
            let Some(front) = run.out.front() else { continue };
            let quiet = run.lane.requests().quiet_for().min(front.since.elapsed());
            if quiet >= if others { PATIENCE_AMONG_OTHERS } else { PATIENCE } {
                run.lane.give_up();
                keep(&mut self.error, TransportError::Sftp { op: "upload", path: self.path.to_owned(), kind: SftpErrorKind::Timeout });
            } else if others && !run.pulse.silent && run.pulse.is_overdue(quiet, run.lane.distance()) {
                // Should the first copy arrive too, it puts the same bytes in the same place.
                run.pulse.silent = true;
                for piece in &run.out { self.again.insert(piece.at, piece.data.clone()); }
            }
        }
        for (lane, _, since) in &self.closing {
            if since.elapsed() >= PATIENCE { lane.give_up(); }
        }
        let mut at = 0;
        while at < self.runs.len() {
            if self.runs[at].lane.is_dead() { self.leave(at); } else { at += 1; }
        }
        // Only the server program that is known to take pieces in any order gets them so.
        if self.size.saturating_sub(self.reader.next()) < WORTH_SHARING || !self.lanes.takes_any_order() { return; }
        for lane in self.lanes.all() {
            if self.tried.contains(&lane.id) { continue; }
            self.tried.push(lane.id);
            let (path, theirs) = (self.path, lane.clone());
            // Without creating it: on another machine behind the same name it is not there.
            self.opening.push((lane, Box::pin(async move { theirs.sftp().open(path, Mode::WriteExisting).await })));
        }
    }

    fn leave(&mut self, at: usize) {
        let run = self.runs.swap_remove(at);
        // The caller's own handle is gone with its channel: another one takes its place.
        if run.lane.id == self.first {
            if let Some(other) = self.runs.first() { self.first = other.lane.id; }
        }
        for piece in run.out {
            if self.is_there(piece.at) || self.runs.iter().any(|run| run.out.iter().any(|other| other.at == piece.at)) { continue; }
            self.again.insert(piece.at, piece.data);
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
                    Ok(()) => {
                        run.lane.up.done(piece.room, run.lane.distance());
                        self.confirmed(piece.at, piece.data.len() as u64);
                    }
                    Err(kind) => {
                        let lost = matches!(kind, SftpErrorKind::Connection(_));
                        if lost { run.lane.give_up(); }
                        keep(&mut self.error, TransportError::Sftp { op: "upload", path: self.path.to_owned(), kind });
                        self.again.insert(piece.at, piece.data);
                        self.leave(at);
                        continue 'runs;
                    }
                }
            }
            at += 1;
        }
        any
    }

    fn is_there(&self, at: u64) -> bool { at < self.low || self.islands.contains_key(&at) }

    fn confirmed(&mut self, at: u64, len: u64) {
        self.again.remove(&at);
        if self.is_there(at) { return; }
        self.islands.insert(at, at + len);
        while let Some(end) = self.islands.remove(&self.low) { self.low = end; }
    }

    fn hand_out(&mut self, cx: &mut Context<'_>) -> std::io::Result<bool> {
        let mut any = false;
        let best = self.runs.iter().filter(|run| !run.pulse.silent).map(|run| run.lane.kind()).min();
        for at in 0..self.runs.len() {
            if self.runs[at].pulse.silent || Some(self.runs[at].lane.kind()) != best {
                self.runs[at].turn.leave();
                continue;
            }
            loop {
                if self.again.is_empty() && self.ready.is_none() {
                    match self.reader.poll_next(cx) {
                        Poll::Ready(Some(piece)) => self.ready = Some(piece?),
                        Poll::Ready(None) | Poll::Pending => {
                            self.runs[at].turn.leave();
                            break;
                        }
                    }
                }
                let len = self.again.first_key_value().map(|(_, data)| data.len()).or(self.ready.as_ref().map(|(_, data)| data.len())).unwrap_or(0);
                let run = &mut self.runs[at];
                let Poll::Ready(room) = run.lane.up.poll_take(&mut run.turn, len, run.out.is_empty(), cx) else { break };
                let Some((from, data)) = self.again.pop_first().or_else(|| self.ready.take()) else { break };
                if run.out.is_empty() { run.pulse.starts(); }
                let answer = run.lane.requests().write_at(&run.handle, from, data.clone());
                run.out.push_back(Piece { at: from, data, since: Instant::now(), room, answer });
                any = true;
            }
        }
        Ok(any)
    }
}

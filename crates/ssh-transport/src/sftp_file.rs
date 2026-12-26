//! A file on the server that reads ahead and writes behind, so that a caller who takes
//! one piece after another does not wait a round trip for each.

use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use tokio::io::{AsyncRead, AsyncSeek, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::time::{Instant, Sleep};

use crate::error::SftpErrorKind;
use crate::sftp_v6::{Handle, Reading, Statting, V6Client, Writing, SAFE_CHUNK};

/// Read ahead at first, when nobody knows yet whether the caller goes on.
const FIRST_AHEAD: usize = 2 * SAFE_CHUNK as usize;
/// So much stays under way also if the line is slow.
const LEAST: usize = 128 * 1024;
/// Data under way for one file, unless the profile sets another limit.
const MOST_AHEAD: usize = 4 * 1024 * 1024;
/// Written ahead at first. More follows if the line takes it quickly.
const FIRST_BEHIND: usize = 1024 * 1024;
/// Others use the same channel, and the server answers in order: nobody shall wait much
/// longer than this behind the data of one file.
const IN_LINE: Duration = Duration::from_millis(300);
/// How long nothing may move before a file counts as stuck.
const PATIENCE: Duration = Duration::from_secs(60);

/// An error of the server as an I/O error; `sftp_error` gets it back unchanged.
pub(crate) fn io_error(kind: SftpErrorKind) -> io::Error {
    let io = match &kind {
        SftpErrorKind::NotFound => io::ErrorKind::NotFound,
        SftpErrorKind::PermissionDenied => io::ErrorKind::PermissionDenied,
        SftpErrorKind::Unsupported => io::ErrorKind::Unsupported,
        SftpErrorKind::Timeout => io::ErrorKind::TimedOut,
        SftpErrorKind::Connection(_) => io::ErrorKind::ConnectionAborted,
        SftpErrorKind::Failure(_) | SftpErrorKind::Protocol(_) => io::ErrorKind::Other,
    };
    io::Error::new(io, kind)
}

/// How much of one file may be under way.
struct Window {
    now: usize,
    most: usize,
    /// When it became smaller the last time.
    cut: Option<Instant>,
}

impl Window {
    fn new(first: usize, most: usize) -> Self { Self { now: first.min(most), most, cut: None } }

    /// An answer about `len` bytes came. `took` is known only if the caller waited for it,
    /// and `alone` is what the server takes for a request with nothing before it.
    fn answered(&mut self, len: usize, took: Option<Duration>, alone: Option<Duration>) {
        // What was asked before the last cut says nothing about it.
        if self.cut.is_some_and(|cut| took.is_some_and(|took| took >= cut.elapsed())) { return; }
        let alone = alone.unwrap_or(IN_LINE);
        // Copies on the same line let a request take two round trips.
        match took.filter(|took| *took > 2 * alone + IN_LINE) {
            Some(took) => {
                let fits = (alone + IN_LINE / 2).as_secs_f64() / took.as_secs_f64();
                self.now = ((self.now as f64 * fits.max(0.25)) as usize).max(LEAST.min(self.now));
                self.cut = Some(Instant::now());
            }
            // Once it was too much, it is known about how much fits.
            None => self.now = (self.now + if self.cut.is_some() { len / 8 } else { len }).min(self.most),
        }
    }
}

struct Ahead {
    offset: u64,
    len: u32,
    answer: Reading,
    since: Instant,
}

pub struct RemoteFile {
    client: Arc<V6Client>,
    handle: Option<Handle>,
    /// Where the caller reads or writes next.
    pos: u64,
    /// The size told when the file was opened. The file may be longer by now.
    size: Option<u64>,
    /// The caller waits for the answer that comes next.
    waiting: bool,

    /// Bytes at `pos` that the caller has not taken yet.
    ready: Bytes,
    ahead: VecDeque<Ahead>,
    asked: usize,
    window: Window,
    chunk: u32,

    /// Bytes before `pos` that are not sent yet.
    batch: BytesMut,
    behind: VecDeque<(Writing, usize, Instant)>,
    unconfirmed: usize,
    may_wait: Window,
    written: u64,
    failed: Option<SftpErrorKind>,

    seeking: Option<(Statting, i64)>,
    closing: Option<Writing>,
    watch: Watch,
}

/// Notices that the server fell silent while the caller waited.
#[derive(Default)]
struct Watch {
    timer: Option<Pin<Box<Sleep>>>,
    since: Option<Instant>,
}

impl Watch {
    fn calm(&mut self) { self.since = None; }

    fn is_silent(&mut self, client: &V6Client, cx: &mut Context<'_>) -> bool {
        let since = *self.since.get_or_insert_with(Instant::now);
        loop {
            let timer = self.timer.get_or_insert_with(|| Box::pin(tokio::time::sleep(PATIENCE)));
            if timer.as_mut().poll(cx).is_pending() { return false; }
            let quiet = client.quiet_for().min(since.elapsed());
            if quiet >= PATIENCE { return true; }
            timer.as_mut().reset(Instant::now() + (PATIENCE - quiet));
        }
    }
}

impl std::fmt::Debug for RemoteFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("RemoteFile") }
}

impl RemoteFile {
    /// `pipeline_kb` limits the data under way, `None` leaves it to the client.
    pub(crate) fn new(client: Arc<V6Client>, handle: Handle, size: Option<u64>, pipeline_kb: Option<u32>) -> Self {
        let most = pipeline_kb.filter(|kb| *kb > 0)
            .map_or(MOST_AHEAD, |kb| (kb as usize * 1024).clamp(SAFE_CHUNK as usize, 64 * 1024 * 1024));
        Self {
            client, handle: Some(handle), pos: 0, size, waiting: false,
            ready: Bytes::new(), ahead: VecDeque::new(), asked: 0, window: Window::new(FIRST_AHEAD, most), chunk: u32::MAX,
            batch: BytesMut::new(), behind: VecDeque::new(), unconfirmed: 0, may_wait: Window::new(FIRST_BEHIND, most), written: 0, failed: None,
            seeking: None, closing: None, watch: Watch::default(),
        }
    }

    /// The caller reads everything up to the end: ask for as much as possible at once.
    pub(crate) fn whole(mut self) -> Self {
        self.window.now = self.window.most;
        self
    }

    /// Go to `offset` without asking the server.
    pub(crate) fn at(mut self, offset: u64) -> Self {
        self.forget_ahead();
        self.pos = offset;
        self
    }

    pub async fn finish(mut self) -> io::Result<()> { self.shutdown().await }

    fn forget_ahead(&mut self) {
        self.ready = Bytes::new();
        self.ahead.clear();
        self.asked = 0;
        self.waiting = false;
        self.window.now = self.window.now.min(FIRST_AHEAD);
    }

    fn ask_ahead(&mut self) {
        let Some(handle) = &self.handle else { return };
        let limit = self.client.limits().read.min(self.chunk);
        let mut next = self.ahead.back().map_or(self.pos, |last| last.offset + u64::from(last.len));
        while self.ahead.is_empty() || self.asked < self.window.now {
            let chunk = ((self.window.now / 4) as u32).clamp(SAFE_CHUNK, limit.max(SAFE_CHUNK)).min(limit);
            let len = match self.size.map(|size| size.saturating_sub(next)) {
                // Where the file should end, one question tells whether it does.
                Some(0) if !self.ahead.is_empty() && self.ahead.back().is_some_and(|last| Some(last.offset) >= self.size) => return,
                Some(0) | None => chunk,
                Some(left) => left.min(u64::from(chunk)) as u32,
            };
            self.ahead.push_back(Ahead { offset: next, len, answer: self.client.read_at(handle, next, len), since: Instant::now() });
            self.asked += len as usize;
            next += u64::from(len);
        }
    }

    fn poll_fill(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.handle.is_none() { return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())); }
        self.ask_ahead();
        let Some(front) = self.ahead.front_mut() else { return Poll::Ready(Ok(())) };
        let Poll::Ready(answer) = Pin::new(&mut front.answer).poll(cx) else {
            self.waiting = true;
            if !self.watch.is_silent(&self.client, cx) { return Poll::Pending; }
            self.forget_ahead();
            return Poll::Ready(Err(io_error(SftpErrorKind::Timeout)));
        };
        self.watch.calm();
        let (offset, len, since) = (front.offset, front.len, front.since);
        let took = std::mem::take(&mut self.waiting).then(|| since.elapsed());
        match answer {
            Ok(Some(data)) => {
                self.ahead.pop_front();
                self.asked -= len as usize;
                let got = (data.len() as u32).min(len);
                if got < len {
                    // The file ends here, or the server gives less at a time.
                    let at = offset + u64::from(got);
                    if self.size.is_none_or(|size| at < size) { self.chunk = self.chunk.min(got.max(4096)); }
                    if let Some(handle) = &self.handle {
                        let rest = Ahead { offset: at, len: len - got, answer: self.client.read_at(handle, at, len - got), since: Instant::now() };
                        self.asked += rest.len as usize;
                        self.ahead.push_front(rest);
                    }
                }
                self.window.answered(got as usize, took, self.client.round_trip());
                self.ready = data.slice(..got as usize);
                Poll::Ready(Ok(()))
            }
            Ok(None) => {
                self.forget_ahead();
                Poll::Ready(Ok(()))
            }
            Err(kind) => {
                self.forget_ahead();
                Poll::Ready(Err(io_error(kind)))
            }
        }
    }

    fn send_batch(&mut self) {
        if self.batch.is_empty() { return; }
        let data = self.batch.split().freeze();
        let (offset, len) = (self.pos - data.len() as u64, data.len());
        if let Some(handle) = &self.handle {
            self.behind.push_back((self.client.write_at(handle, offset, data), len, Instant::now()));
            self.unconfirmed += len;
        }
    }

    /// Wait until no more than `rest` bytes are unconfirmed.
    fn poll_confirm(&mut self, cx: &mut Context<'_>, rest: usize) -> Poll<io::Result<()>> {
        if let Some(kind) = &self.failed { return Poll::Ready(Err(io_error(kind.clone()))); }
        while let Some((answer, len, since)) = self.behind.front_mut() {
            match Pin::new(answer).poll(cx) {
                Poll::Ready(Ok(())) => {
                    let took = std::mem::take(&mut self.waiting).then(|| since.elapsed());
                    self.may_wait.answered(*len, took, self.client.round_trip());
                    self.unconfirmed -= *len;
                    self.written += *len as u64;
                    self.behind.pop_front();
                    self.watch.calm();
                }
                Poll::Ready(Err(kind)) => return Poll::Ready(Err(self.fail(kind))),
                Poll::Pending if self.unconfirmed <= rest => break,
                Poll::Pending if self.watch.is_silent(&self.client, cx) => return Poll::Ready(Err(self.fail(SftpErrorKind::Timeout))),
                Poll::Pending => { self.waiting = true; return Poll::Pending; }
            }
        }
        Poll::Ready(Ok(()))
    }

    fn fail(&mut self, kind: SftpErrorKind) -> io::Error {
        self.behind.clear();
        self.batch.clear();
        self.unconfirmed = 0;
        self.failed = Some(kind.clone());
        io_error(kind)
    }

    /// Everything written so far is on the server.
    fn poll_settle(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.send_batch();
        self.poll_confirm(cx, 0)
    }
}

impl AsyncRead for RemoteFile {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if buf.remaining() == 0 { return Poll::Ready(Ok(())); }
        if !this.batch.is_empty() || !this.behind.is_empty() || this.failed.is_some() { ready!(this.poll_settle(cx))?; }
        if this.ready.is_empty() { ready!(this.poll_fill(cx))?; }
        let taken = this.ready.split_to(this.ready.len().min(buf.remaining()));
        buf.put_slice(&taken);
        this.pos += taken.len() as u64;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for RemoteFile {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if this.handle.is_none() { return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())); }
        if !this.ahead.is_empty() || !this.ready.is_empty() { this.forget_ahead(); }
        // Large packets only where many follow: a small one is confirmed sooner.
        let chunk = ((this.written / 8) as usize).clamp(SAFE_CHUNK as usize, this.client.limits().write.max(SAFE_CHUNK) as usize)
            .min((this.may_wait.now / 4).max(SAFE_CHUNK as usize)).min(this.may_wait.now);
        ready!(this.poll_confirm(cx, this.may_wait.now.saturating_sub(chunk)))?;
        if this.batch.is_empty() { this.batch.reserve(chunk); }
        let taken = buf.len().min(chunk.saturating_sub(this.batch.len()).max(1));
        this.batch.extend_from_slice(&buf[..taken]);
        this.pos += taken as u64;
        if this.batch.len() >= chunk { this.send_batch(); }
        Poll::Ready(Ok(taken))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_settle(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.closing.is_none() {
            let settled = ready!(this.poll_settle(cx));
            let handle = this.handle.take();
            settled?;
            let Some(handle) = handle else { return Poll::Ready(Ok(())) };
            this.closing = Some(this.client.close_at(handle));
        }
        let Some(closing) = &mut this.closing else { return Poll::Ready(Ok(())) };
        let answer = match Pin::new(closing).poll(cx) {
            Poll::Ready(answer) => answer,
            Poll::Pending if this.watch.is_silent(&this.client, cx) => Err(SftpErrorKind::Timeout),
            Poll::Pending => return Poll::Pending,
        };
        this.closing = None;
        Poll::Ready(answer.map_err(io_error))
    }
}

impl AsyncSeek for RemoteFile {
    fn start_seek(mut self: Pin<&mut Self>, position: io::SeekFrom) -> io::Result<()> {
        let this = &mut *self;
        this.send_batch();
        let to = match position {
            io::SeekFrom::Start(to) => to,
            io::SeekFrom::Current(by) => this.pos.checked_add_signed(by).ok_or(io::ErrorKind::InvalidInput)?,
            io::SeekFrom::End(by) => {
                let handle = this.handle.as_ref().ok_or(io::ErrorKind::BrokenPipe)?;
                this.seeking = Some((this.client.fstat_at(handle), by));
                return Ok(());
            }
        };
        this.move_to(to);
        Ok(())
    }

    fn poll_complete(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<u64>> {
        let this = &mut *self;
        if let Some((asked, by)) = &mut this.seeking {
            let answer = match Pin::new(asked).poll(cx) {
                Poll::Ready(answer) => answer,
                Poll::Pending if this.watch.is_silent(&this.client, cx) => Err(SftpErrorKind::Timeout),
                Poll::Pending => return Poll::Pending,
            };
            this.watch.calm();
            let by = *by;
            this.seeking = None;
            let size = answer.map_err(io_error)?.size.unwrap_or(0);
            let to = size.checked_add_signed(by).ok_or(io::ErrorKind::InvalidInput)?;
            this.move_to(to);
        }
        Poll::Ready(Ok(this.pos))
    }
}

impl RemoteFile {
    fn move_to(&mut self, to: u64) {
        match to.checked_sub(self.pos) {
            // Bytes that are here already stay useful.
            Some(skip) if skip <= self.ready.len() as u64 => { let _ = self.ready.split_to(skip as usize); }
            _ => self.forget_ahead(),
        }
        self.pos = to;
    }
}

impl Drop for RemoteFile {
    /// What the caller wrote is sent even if nobody waits for the result.
    fn drop(&mut self) {
        if self.failed.is_none() { self.send_batch(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn as_much_is_under_way_as_makes_nobody_wait() {
        let ms = Duration::from_millis;
        let mut window = Window::new(FIRST_AHEAD, MOST_AHEAD);
        // While answers come at once it doubles with every round.
        for _ in 0..200 { window.answered(32 * 1024, Some(ms(60)), Some(ms(50))); }
        assert_eq!(window.now, MOST_AHEAD);
        // A slow line: what is under way takes four seconds.
        window.answered(256 * 1024, Some(ms(4000)), Some(ms(50)));
        assert_eq!(window.now, MOST_AHEAD / 4);
        // The rest of it was asked before the cut and is late for the same reason.
        tokio::time::advance(ms(500)).await;
        window.answered(256 * 1024, Some(ms(4000)), Some(ms(50)));
        assert_eq!(window.now, MOST_AHEAD / 4);
        tokio::time::advance(ms(1000)).await;
        window.answered(256 * 1024, Some(ms(1000)), Some(ms(50)));
        assert_eq!(window.now, MOST_AHEAD / 16);
        // An answer that lay here until the caller came says nothing about the line.
        window.answered(64 * 1024, None, Some(ms(50)));
        assert_eq!(window.now, MOST_AHEAD / 16 + 8 * 1024);
        for _ in 0..20 { tokio::time::advance(ms(2000)).await; window.answered(1024, Some(ms(1900)), None); }
        assert_eq!(window.now, LEAST);
    }
}

const _: fn() = || {
    fn storage_stream<T: AsyncRead + AsyncWrite + Send + Sync + Unpin + 'static>() {}
    storage_stream::<RemoteFile>();
};

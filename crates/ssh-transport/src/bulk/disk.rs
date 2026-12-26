//! The local side of a copy: a thread of its own reads or writes the file in order, so
//! that a slow disk never stops the network and the network never waits for a small write.
//! Between two servers [`pipe`] takes the place of the file, and nothing touches the disk.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;

use crate::client::lock;

/// One read from the disk; it is handed on in pieces without copying.
const BLOCK: usize = 1024 * 1024;

/// The content of a file in order. An error ends it, and so does the end of the file.
pub type Stream = mpsc::Receiver<io::Result<Bytes>>;

struct Shared {
    /// Everything before this offset is in the file.
    written: AtomicU64,
    stop: AtomicBool,
    failed: Mutex<Option<io::Error>>,
    waiting: Mutex<Option<Waker>>,
    finished: AtomicBool,
}

impl Shared {
    fn new(from: u64) -> Arc<Self> {
        Arc::new(Self {
            written: AtomicU64::new(from), stop: AtomicBool::new(false), failed: Mutex::default(),
            waiting: Mutex::default(), finished: AtomicBool::new(false),
        })
    }

    fn wake(&self) {
        if let Some(waker) = lock(&self.waiting).take() { waker.wake(); }
    }
}

/// Writes what it gets to the end of the file, in order.
pub(super) struct Writer {
    pieces: Option<mpsc::UnboundedSender<Bytes>>,
    shared: Arc<Shared>,
    /// Where what was pushed ends, if it goes to a [`Reader`] and not into a file.
    piped: Option<u64>,
}

/// How much may wait in memory for the slower one of two servers.
const PIPED: u64 = 48 * 1024 * 1024;
/// How far the network may run ahead of the disk.
const AHEAD: u64 = 96 * 1024 * 1024;

/// What is written from `from` on can be read at the other end, up to `end` and in pieces of
/// at most `piece` bytes. Nothing is copied, not even in memory.
pub(super) fn pipe(from: u64, end: u64, piece: usize) -> (Writer, Reader) {
    let (pieces, taken) = mpsc::unbounded_channel();
    let shared = Shared::new(from);
    let reader = Reader { pieces: Pieces::Piped { taken, rest: Bytes::new(), shared: shared.clone(), end, piece }, next: from };
    (Writer { pieces: Some(pieces), shared, piped: Some(from) }, reader)
}

impl Writer {
    /// `file` keeps its first `from` bytes and loses the rest.
    pub fn start(mut file: File, from: u64) -> Self {
        let (pieces, mut taken) = mpsc::unbounded_channel::<Bytes>();
        let shared = Shared::new(from);
        let theirs = shared.clone();
        tokio::task::spawn_blocking(move || {
            let result = (|| {
                file.set_len(from)?;
                file.seek(SeekFrom::Start(from))?;
                while let Some(piece) = taken.blocking_recv() {
                    if theirs.stop.load(Ordering::Relaxed) { break; }
                    file.write_all(&piece)?;
                    theirs.written.fetch_add(piece.len() as u64, Ordering::Release);
                    theirs.wake();
                }
                Ok(())
            })();
            drop(file);
            if let Err(error) = result { *lock(&theirs.failed) = Some(error); }
            theirs.finished.store(true, Ordering::Release);
            theirs.wake();
        });
        Self { pieces: Some(pieces), shared, piped: None }
    }

    /// How much may be on its way beyond what is written.
    pub fn ahead(&self) -> u64 { if self.piped.is_some() { PIPED } else { AHEAD } }

    pub fn push(&mut self, piece: Bytes) {
        if let Some(end) = &mut self.piped { *end += piece.len() as u64; }
        if let Some(pieces) = &self.pieces { let _ = pieces.send(piece); }
    }

    /// The offset up to which the file is complete; the task is woken when it changes.
    pub fn poll_written(&self, cx: &mut Context<'_>) -> Result<u64, io::Error> {
        *lock(&self.shared.waiting) = Some(cx.waker().clone());
        match lock(&self.shared.failed).take() {
            Some(error) => Err(error),
            None => Ok(self.shared.written.load(Ordering::Acquire)),
        }
    }

    /// Nothing more comes: ready when the file is closed.
    pub fn poll_finish(&mut self, cx: &mut Context<'_>) -> Poll<Result<u64, io::Error>> {
        self.pieces = None;
        let written = self.poll_written(cx)?;
        if let Some(end) = self.piped { return if written >= end { Poll::Ready(Ok(written)) } else { Poll::Pending }; }
        if !self.shared.finished.load(Ordering::Acquire) { return Poll::Pending; }
        // It may have failed between the two looks.
        match lock(&self.shared.failed).take() {
            Some(error) => Poll::Ready(Err(error)),
            None => Poll::Ready(Ok(written.max(self.shared.written.load(Ordering::Acquire)))),
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) { if self.pieces.is_some() { self.shared.stop.store(true, Ordering::Relaxed); } }
}

/// Reads a file ahead, piece by piece.
pub(super) struct Reader {
    pieces: Pieces,
    next: u64,
}

enum Pieces {
    Disk(mpsc::Receiver<io::Result<Bytes>>),
    Piped { taken: mpsc::UnboundedReceiver<Bytes>, rest: Bytes, shared: Arc<Shared>, end: u64, piece: usize },
}

fn too_short() -> io::Error { io::Error::new(io::ErrorKind::UnexpectedEof, "the file became shorter while it was copied") }

impl Reader {
    /// Read from `from` up to `end` in pieces of `piece` bytes, at most `ahead` bytes early.
    /// A file that is shorter by now gives an error, because the copy would have a hole.
    pub fn start(mut file: File, from: u64, end: u64, piece: usize, ahead: usize) -> Self {
        let (give, pieces) = mpsc::channel((ahead / piece).max(2));
        tokio::task::spawn_blocking(move || {
            let mut left = end.saturating_sub(from);
            let block = BLOCK / piece * piece;
            let block = if block == 0 { piece } else { block };
            let result = (|| {
                file.seek(SeekFrom::Start(from))?;
                while left > 0 {
                    let want = (block as u64).min(left) as usize;
                    let mut buffer = BytesMut::zeroed(want);
                    file.read_exact(&mut buffer).map_err(|error| match error.kind() {
                        io::ErrorKind::UnexpectedEof => too_short(),
                        _ => error,
                    })?;
                    let mut buffer = buffer.freeze();
                    while !buffer.is_empty() {
                        // Nobody takes the pieces any more: the copy was stopped.
                        if give.blocking_send(Ok(buffer.split_to(piece.min(buffer.len())))).is_err() { return Ok(()); }
                    }
                    left -= want as u64;
                }
                Ok(())
            })();
            if let Err(error) = result { let _ = give.blocking_send(Err(error)); }
        });
        Self { pieces: Pieces::Disk(pieces), next: from }
    }

    /// The same out of a stream from elsewhere, whose pieces may be of any size.
    pub fn of_stream(mut stream: Stream, from: u64, end: u64, piece: usize) -> Self {
        let (give, pieces) = mpsc::channel(4);
        tokio::spawn(async move {
            let mut left = end.saturating_sub(from);
            while left > 0 {
                let next = tokio::select! { next = stream.recv() => next, () = give.closed() => return };
                let mut bytes = match next {
                    Some(Ok(bytes)) => bytes,
                    Some(Err(error)) => { let _ = give.send(Err(error)).await; return; }
                    None => { let _ = give.send(Err(too_short())).await; return; }
                };
                bytes.truncate(usize::try_from(left).unwrap_or(usize::MAX));
                left -= bytes.len() as u64;
                while !bytes.is_empty() {
                    if give.send(Ok(bytes.split_to(piece.min(bytes.len())))).await.is_err() { return; }
                }
            }
        });
        Self { pieces: Pieces::Disk(pieces), next: from }
    }

    /// The next piece with its offset, or `None` after the last one.
    pub fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<io::Result<(u64, Bytes)>>> {
        let ended = self.next >= self.end();
        let piece = match &mut self.pieces {
            Pieces::Disk(pieces) => std::task::ready!(pieces.poll_recv(cx)),
            Pieces::Piped { .. } if ended => None,
            Pieces::Piped { taken, rest, shared, end, piece } => {
                if rest.is_empty() {
                    match std::task::ready!(taken.poll_recv(cx)) {
                        Some(new) => *rest = new,
                        None => return Poll::Ready(Some(Err(too_short()))),
                    }
                }
                let most = (*piece).min(usize::try_from(*end - self.next).unwrap_or(usize::MAX));
                let piece = rest.split_to(most.min(rest.len()));
                shared.written.fetch_add(piece.len() as u64, Ordering::Release);
                shared.wake();
                Some(Ok(piece))
            }
        };
        Poll::Ready(piece.map(|piece| piece.map(|piece| {
            let at = self.next;
            self.next += piece.len() as u64;
            (at, piece)
        })))
    }

    fn end(&self) -> u64 { match &self.pieces { Pieces::Disk(_) => u64::MAX, Pieces::Piped { end, .. } => *end } }

    /// Everything before this offset was taken.
    pub fn next(&self) -> u64 { self.next }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;

    fn pattern(len: usize) -> Vec<u8> { (0..len).map(|i| (i * 31 % 251) as u8).collect() }

    #[tokio::test]
    async fn pieces_reach_the_file_in_order_after_what_was_there() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("part");
        let data = pattern(3_000_000);
        std::fs::write(&path, [&data[..1_000_000], b"old rest"].concat()).expect("start");
        let file = std::fs::OpenOptions::new().write(true).open(&path).expect("open");
        let mut writer = Writer::start(file, 1_000_000);
        for piece in data[1_000_000..].chunks(70_000) { writer.push(Bytes::copy_from_slice(piece)); }
        assert_eq!(poll_fn(|cx| writer.poll_finish(cx)).await.expect("written"), 3_000_000);
        assert_eq!(std::fs::read(&path).expect("read"), data);
    }

    #[tokio::test]
    async fn a_pipe_hands_on_every_byte_and_tells_when_it_is_cut_short() {
        let data = Bytes::from(pattern(1_000_000));
        let (mut writer, mut reader) = pipe(300, 1_000_000, 70_000);
        for at in (300..1_000_000).step_by(99_970) { writer.push(data.slice(at..(at + 99_970).min(1_000_000))); }
        assert_eq!(poll_fn(|cx| Poll::Ready(writer.poll_written(cx))).await.expect("written"), 300, "nobody took anything yet");
        let mut got = Vec::new();
        while let Some(piece) = poll_fn(|cx| reader.poll_next(cx)).await {
            let (at, piece) = piece.expect("piece");
            assert!(at == 300 + got.len() as u64 && piece.len() <= 70_000);
            got.extend_from_slice(&piece);
        }
        assert!(got == data[300..]);
        assert_eq!(poll_fn(|cx| writer.poll_finish(cx)).await.expect("end"), 1_000_000);

        let (mut writer, mut reader) = pipe(0, 100, 70);
        writer.push(data.slice(..60));
        assert_eq!(poll_fn(|cx| reader.poll_next(cx)).await.expect("piece").expect("fine").1.len(), 60);
        assert_eq!(poll_fn(|cx| writer.poll_finish(cx)).await.expect("end"), 60);
        assert_eq!(poll_fn(|cx| reader.poll_next(cx)).await.expect("an end").expect_err("too short").kind(), io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn a_file_is_read_in_pieces_and_a_shorter_one_is_an_error() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("source");
        let data = pattern(2_500_000);
        std::fs::write(&path, &data).expect("source");
        let mut reader = Reader::start(File::open(&path).expect("open"), 100, 2_500_000, 261_120, 1 << 20);
        let mut got = Vec::new();
        while let Some(piece) = poll_fn(|cx| reader.poll_next(cx)).await {
            let (at, piece) = piece.expect("piece");
            assert_eq!(at, 100 + got.len() as u64);
            got.extend_from_slice(&piece);
        }
        assert_eq!(got, data[100..]);

        let mut reader = Reader::start(File::open(&path).expect("open"), 0, 2_500_001, 32 * 1024, 1 << 20);
        let mut last = None;
        while let Some(piece) = poll_fn(|cx| reader.poll_next(cx)).await { last = Some(piece); }
        assert!(last.expect("an end").expect_err("too short").to_string().contains("shorter"));
    }
}

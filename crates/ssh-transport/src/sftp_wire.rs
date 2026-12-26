//! One SFTP channel that carries many requests at the same time.
//!
//! A request is queued whole and sent by a task of its own; another task hands every
//! answer to whoever waits for it. So the next request need not wait for the last answer,
//! and a caller that gives up leaves neither half a packet on the channel nor an open
//! file on the server.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::{Buf, Bytes, BytesMut};
use russh::client::Msg;
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::time::Instant;

use crate::client::lock;

/// The longest packet accepted from a server.
const MAX_PACKET: usize = 4 * 1024 * 1024;
/// How much goes into one SSH packet: what every server takes.
const SSH_PACKET: usize = 32 * 1024;
/// How long a closed client may still send what was queued.
const LINGER: Duration = Duration::from_secs(5);

const CLOSE: u8 = 4;
const HANDLE: u8 = 102;

pub trait Duplex: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Duplex for T {}

/// What the packets travel through.
pub enum Pipe {
    Channel(Channel<Msg>),
    Stream(Box<dyn Duplex>),
}

impl From<Channel<Msg>> for Pipe {
    fn from(channel: Channel<Msg>) -> Self {
        Pipe::Channel(channel)
    }
}

impl From<russh::ChannelStream<Msg>> for Pipe {
    fn from(stream: russh::ChannelStream<Msg>) -> Self {
        Pipe::Stream(Box::new(stream))
    }
}

/// Closes the channel when it goes, also if somebody gives up while SFTP is starting on it.
struct Closing(Option<ChannelWriteHalf<Msg>>);

impl Drop for Closing {
    fn drop(&mut self) {
        let (Some(half), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current()) else { return };
        runtime.spawn(async move { let _ = half.close().await; });
    }
}

enum Outgoing {
    Channel(Closing),
    Stream(WriteHalf<Box<dyn Duplex>>),
}

impl Outgoing {
    async fn send(&mut self, data: Bytes) -> io::Result<()> {
        match self {
            Outgoing::Channel(Closing(Some(half))) => half.data_bytes(data).await.map_err(io::Error::other),
            Outgoing::Channel(_) => Err(io::ErrorKind::BrokenPipe.into()),
            Outgoing::Stream(half) => half.write_all(&data).await,
        }
    }

    async fn flush(&mut self) -> io::Result<()> {
        match self {
            Outgoing::Channel(_) => Ok(()),
            Outgoing::Stream(half) => half.flush().await,
        }
    }

    async fn close(&mut self) {
        match self {
            Outgoing::Channel(half) => if let Some(half) = half.0.take() { let _ = half.close().await; },
            Outgoing::Stream(half) => { let _ = half.shutdown().await; }
        }
    }
}

enum Incoming {
    Channel(ChannelReadHalf),
    Stream(ReadHalf<Box<dyn Duplex>>, BytesMut),
}

impl Incoming {
    /// The next bytes, or `None` at the end.
    async fn next(&mut self) -> io::Result<Option<Bytes>> {
        match self {
            Incoming::Channel(half) => loop {
                match half.wait().await {
                    Some(ChannelMsg::Data { data }) => return Ok(Some(data)),
                    Some(ChannelMsg::Eof | ChannelMsg::Close) | None => return Ok(None),
                    Some(_) => {}
                }
            },
            Incoming::Stream(half, buffer) => {
                buffer.reserve(2 * SSH_PACKET);
                let read = half.read_buf(buffer).await?;
                Ok((read > 0).then(|| buffer.split().freeze()))
            }
        }
    }
}

/// Cuts the stream into SFTP packets, each with its length in front. A packet that
/// arrived in one piece is not copied.
#[derive(Default)]
struct Cutter {
    chunk: Bytes,
    begun: BytesMut,
}

impl Cutter {
    fn length(four: &[u8]) -> io::Result<usize> {
        let length = u32::from_be_bytes([four[0], four[1], four[2], four[3]]) as usize;
        if length == 0 || length > MAX_PACKET {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("sftp packet length {length}")));
        }
        Ok(length)
    }

    fn feed(&mut self, chunk: Bytes) {
        debug_assert!(self.chunk.is_empty());
        self.chunk = chunk;
    }

    fn next(&mut self) -> io::Result<Option<Bytes>> {
        if self.begun.is_empty() && self.chunk.len() >= 4 {
            let whole = 4 + Self::length(&self.chunk)?;
            if self.chunk.len() >= whole {
                return Ok(Some(self.chunk.split_to(whole)));
            }
            self.begun.reserve(whole);
        }
        if self.begun.len() < 4 {
            let more = (4 - self.begun.len()).min(self.chunk.len());
            self.begun.extend_from_slice(&self.chunk.split_to(more));
            if self.begun.len() < 4 {
                return Ok(None);
            }
        }
        let missing = 4 + Self::length(&self.begun)? - self.begun.len();
        self.begun.reserve(missing);
        let more = missing.min(self.chunk.len());
        self.begun.extend_from_slice(&self.chunk.split_to(more));
        Ok((more == missing).then(|| std::mem::take(&mut self.begun).freeze()))
    }
}

struct Frame {
    head: Bytes,
    body: Bytes,
}

type Then = Box<dyn FnOnce(&Bytes) + Send>;

enum Waiter {
    /// Somebody waits, since then.
    Caller(oneshot::Sender<Answer>, Instant),
    /// Runs before any later answer is handed out.
    Then(Then),
}

#[derive(Default)]
struct Waiting {
    callers: HashMap<u32, Waiter>,
    closed: Option<Arc<str>>,
}

struct Shared {
    next_id: AtomicU32,
    waiting: Mutex<Waiting>,
    start: Instant,
    /// Milliseconds after `start` when the channel last moved.
    moved: AtomicU64,
    /// The shortest time a request took, in microseconds.
    round_trip: AtomicU32,
    /// Nobody uses the client any more, or the server closed the channel.
    end: Notify,
}

impl Shared {
    fn touch(&self) {
        self.moved.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    fn close(&self, why: &str) {
        let left = {
            let mut waiting = lock(&self.waiting);
            waiting.closed.get_or_insert_with(|| why.into());
            std::mem::take(&mut waiting.callers)
        };
        drop(left);
        self.end.notify_waiters();
        self.end.notify_one();
    }

    fn deliver(&self, frame: Bytes, queue: &mpsc::WeakUnboundedSender<Frame>, weak: &std::sync::Weak<Shared>) {
        if frame.len() < 9 { return; }
        let id = u32::from_be_bytes([frame[5], frame[6], frame[7], frame[8]]);
        let waiter = lock(&self.waiting).callers.remove(&id);
        match waiter {
            Some(Waiter::Caller(caller, since)) => {
                // Behind others a request takes longer than alone, never shorter. So each one may
                // correct the time. While a file is copied no request is alone, and a first one
                // that was held up would make a slow line look like a long one until the end.
                let took = since.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
                self.round_trip.fetch_min(took.max(1), Ordering::Relaxed);
                let opened = (frame[4] == HANDLE).then(|| (queue.clone(), weak.clone()));
                let _ = caller.send(Answer { frame, opened });
            }
            Some(Waiter::Then(then)) => then(&frame),
            None => {}
        }
    }
}

/// An answer on its way to the caller. If the caller is gone, a file that was opened
/// for it is closed again.
struct Answer {
    frame: Bytes,
    opened: Option<(mpsc::WeakUnboundedSender<Frame>, std::sync::Weak<Shared>)>,
}

impl Answer {
    fn take(mut self) -> Bytes {
        self.opened = None;
        std::mem::take(&mut self.frame)
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        let Some((queue, shared)) = self.opened.take() else { return };
        let (Some(queue), Some(shared), Some(handle)) = (queue.upgrade(), shared.upgrade(), handle_of(&self.frame)) else { return };
        let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = queue.send(Frame { head: close_packet(id, handle).into(), body: Bytes::new() });
    }
}

/// The handle in a HANDLE packet.
pub(crate) fn handle_of(frame: &[u8]) -> Option<&[u8]> {
    let length = u32::from_be_bytes(frame.get(9..13)?.try_into().ok()?) as usize;
    frame.get(13..13usize.checked_add(length)?)
}

fn close_packet(id: u32, handle: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(13 + handle.len());
    packet.extend_from_slice(&((9 + handle.len()) as u32).to_be_bytes());
    packet.push(CLOSE);
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&(handle.len() as u32).to_be_bytes());
    packet.extend_from_slice(handle);
    packet
}

/// Why no answer came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lost {
    Closed(Arc<str>),
    /// Nothing at all moved on the channel for this long.
    Silent(Duration),
}

/// A request that is on its way. It is sent even if this is dropped.
pub struct Asked {
    answer: oneshot::Receiver<Answer>,
    shared: Arc<Shared>,
}

impl Future for Asked {
    type Output = Result<Bytes, Lost>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.answer).poll(cx).map(|answer| match answer {
            Ok(answer) => Ok(answer.take()),
            Err(_) => Err(Lost::Closed(lock(&self.shared.waiting).closed.clone().unwrap_or_else(|| "the SFTP channel closed".into()))),
        })
    }
}

impl Asked {
    /// Wait for the answer, but give up when nothing moved on the channel for `patience`.
    pub async fn within(mut self, patience: Duration) -> Result<Bytes, Lost> {
        let asked = Instant::now();
        loop {
            let moved = self.shared.start + Duration::from_millis(self.shared.moved.load(Ordering::Relaxed));
            let until = asked.max(moved) + patience;
            if until <= Instant::now() { return Err(Lost::Silent(patience)); }
            tokio::select! {
                biased;
                answer = &mut self => return answer,
                () = tokio::time::sleep_until(until) => {}
            }
        }
    }
}

/// The client's end of an SFTP channel. The channel closes when the last clone is gone.
#[derive(Clone)]
pub struct Wire {
    end: Arc<End>,
}

struct End {
    shared: Arc<Shared>,
    queue: Option<mpsc::UnboundedSender<Frame>>,
    reader: tokio::task::AbortHandle,
}

impl Drop for End {
    fn drop(&mut self) {
        self.queue = None;
        self.reader.abort();
        // The writer sends what is queued, but not for ever.
        let shared = self.shared.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                tokio::time::sleep(LINGER).await;
                shared.end.notify_one();
            });
        } else {
            shared.end.notify_one();
        }
    }
}

impl Wire {
    /// Send `init` and return the first packet of the server with the wire.
    pub async fn open(pipe: Pipe, init: Vec<u8>) -> io::Result<(Self, Bytes)> {
        let (mut incoming, mut outgoing) = match pipe {
            Pipe::Channel(channel) => {
                let (read, write) = channel.split();
                (Incoming::Channel(read), Outgoing::Channel(Closing(Some(write))))
            }
            Pipe::Stream(stream) => {
                let (read, write) = tokio::io::split(stream);
                (Incoming::Stream(read, BytesMut::new()), Outgoing::Stream(write))
            }
        };
        let mut cutter = Cutter::default();
        let hello = async {
            outgoing.send(init.into()).await?;
            outgoing.flush().await?;
            loop {
                if let Some(frame) = cutter.next()? { return Ok(frame); }
                match incoming.next().await? {
                    Some(chunk) => cutter.feed(chunk),
                    None => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the server closed the channel")),
                }
            }
        }.await;
        let hello: Bytes = match hello {
            Ok(frame) => frame,
            Err(error) => {
                outgoing.close().await;
                return Err(error);
            }
        };

        let shared = Arc::new(Shared {
            next_id: AtomicU32::new(1),
            waiting: Mutex::default(),
            start: Instant::now(),
            moved: AtomicU64::new(0),
            round_trip: AtomicU32::new(u32::MAX),
            end: Notify::new(),
        });
        let (queue, frames) = mpsc::unbounded_channel();
        tokio::spawn(write_all(outgoing, frames, shared.clone()));
        let reader = tokio::spawn(read_all(incoming, cutter, shared.clone(), queue.downgrade())).abort_handle();
        Ok((Self { end: Arc::new(End { shared, queue: Some(queue), reader }) }, hello))
    }

    fn queue(&self, head: Vec<u8>, body: Bytes) -> bool {
        self.end.queue.as_ref().is_some_and(|queue| queue.send(Frame { head: head.into(), body }).is_ok())
    }

    fn next_id(&self) -> u32 {
        self.end.shared.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Queue a request. `head` makes the packet for a request number; `body` follows it.
    pub fn ask(&self, head: impl FnOnce(u32) -> Vec<u8>, body: Bytes) -> Asked {
        let id = self.next_id();
        let shared = &self.end.shared;
        let (caller, answer) = oneshot::channel();
        let open = {
            let mut waiting = lock(&shared.waiting);
            let open = waiting.closed.is_none();
            if open { waiting.callers.insert(id, Waiter::Caller(caller, Instant::now())); }
            open
        };
        if open && !self.queue(head(id), body) { lock(&shared.waiting).callers.remove(&id); }
        Asked { answer, shared: shared.clone() }
    }

    /// Queue a request whose answer goes to `then`, before any later answer arrives anywhere.
    pub fn ask_then(&self, head: impl FnOnce(u32) -> Vec<u8>, then: impl FnOnce(&Bytes) + Send + 'static) {
        let id = self.next_id();
        {
            let mut waiting = lock(&self.end.shared.waiting);
            if waiting.closed.is_some() { return; }
            waiting.callers.insert(id, Waiter::Then(Box::new(then)));
        }
        self.queue(head(id), Bytes::new());
    }

    /// Close a file without waiting for the answer.
    pub fn close_handle(&self, handle: &[u8]) {
        let id = self.next_id();
        self.queue(close_packet(id, handle), Bytes::new());
    }

    /// How long the server takes for a request when it has nothing else to do.
    pub fn round_trip(&self) -> Option<Duration> {
        let micros = self.end.shared.round_trip.load(Ordering::Relaxed);
        (micros != u32::MAX).then(|| Duration::from_micros(u64::from(micros)))
    }

    /// Since when nothing moved on the channel.
    pub fn quiet_for(&self) -> Duration {
        let shared = &self.end.shared;
        shared.start.elapsed().saturating_sub(Duration::from_millis(shared.moved.load(Ordering::Relaxed)))
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.end.shared.waiting).closed.is_some()
    }

    /// Wait until the server has answered everything it was asked before now, also what
    /// nobody waits for any more.
    pub fn answered(&self) -> impl Future<Output = ()> + Send + 'static {
        let shared = self.end.shared.clone();
        let mut asked: Vec<u32> = lock(&shared.waiting).callers.keys().copied().collect();
        async move {
            loop {
                {
                    let waiting = lock(&shared.waiting);
                    asked.retain(|id| waiting.callers.contains_key(id));
                }
                if asked.is_empty() { return; }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }

    /// End the channel now. Whoever still waits hears `why`.
    pub fn close(&self, why: &str) { self.end.shared.close(why); }
}

async fn read_all(mut incoming: Incoming, mut cutter: Cutter, shared: Arc<Shared>, queue: mpsc::WeakUnboundedSender<Frame>) {
    let weak = Arc::downgrade(&shared);
    let why = loop {
        match cutter.next() {
            Ok(Some(frame)) => shared.deliver(frame, &queue, &weak),
            Ok(None) => match incoming.next().await {
                Ok(Some(chunk)) => {
                    shared.touch();
                    cutter.feed(chunk);
                }
                Ok(None) => break "the SFTP channel closed".to_owned(),
                Err(error) => break error.to_string(),
            },
            Err(error) => break error.to_string(),
        }
    };
    shared.close(&why);
}

async fn write_all(mut outgoing: Outgoing, mut frames: mpsc::UnboundedReceiver<Frame>, shared: Arc<Shared>) {
    let sent = tokio::select! {
        sent = send_frames(&mut outgoing, &mut frames, &shared) => sent,
        () = shared.end.notified() => Ok(()),
    };
    if let Err(error) = sent { shared.close(&error.to_string()); }
    let _ = tokio::time::timeout(LINGER, outgoing.close()).await;
}

/// Fill SSH packets from one frame to the next, so that a long run of requests costs
/// as few packets as possible, and send a started packet as soon as nothing more waits.
async fn send_frames(outgoing: &mut Outgoing, frames: &mut mpsc::UnboundedReceiver<Frame>, shared: &Shared) -> io::Result<()> {
    let mut packet = BytesMut::new();
    while let Some(first) = frames.recv().await {
        let mut next = Some(first);
        while let Some(Frame { mut head, mut body }) = next {
            for part in [&mut head, &mut body] {
                while !part.is_empty() {
                    if packet.is_empty() && part.len() >= SSH_PACKET {
                        outgoing.send(part.split_to(SSH_PACKET)).await?;
                        shared.touch();
                        continue;
                    }
                    if packet.is_empty() { packet.reserve(SSH_PACKET); }
                    let more = (SSH_PACKET - packet.len()).min(part.len());
                    packet.extend_from_slice(&part[..more]);
                    part.advance(more);
                    if packet.len() == SSH_PACKET {
                        outgoing.send(std::mem::take(&mut packet).freeze()).await?;
                        shared.touch();
                    }
                }
            }
            next = frames.try_recv().ok();
        }
        if !packet.is_empty() {
            outgoing.send(std::mem::take(&mut packet).freeze()).await?;
            shared.touch();
        }
        outgoing.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(kind: u8, id: u32, rest: &[u8]) -> Vec<u8> {
        let mut out = ((5 + rest.len()) as u32).to_be_bytes().to_vec();
        out.push(kind);
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(rest);
        out
    }

    async fn read_packet(server: &mut (impl AsyncRead + Unpin)) -> Option<(u8, u32, Vec<u8>)> {
        let length = server.read_u32().await.ok()?;
        let mut body = vec![0; length as usize];
        server.read_exact(&mut body).await.ok()?;
        Some((body[0], u32::from_be_bytes(body[1..5].try_into().unwrap()), body[5..].to_vec()))
    }

    async fn pair(buffer: usize) -> (Wire, tokio::io::DuplexStream) {
        let (client, mut server) = tokio::io::duplex(buffer);
        let hello = tokio::spawn(async move {
            assert_eq!(read_packet(&mut server).await.expect("init").0, 1);
            server.write_all(&packet(2, 3, b"")).await.expect("version");
            server
        });
        let (wire, first) = Wire::open(Pipe::Stream(Box::new(client)), packet(1, 3, b"")).await.expect("open");
        assert_eq!(first[4], 2);
        (wire, hello.await.expect("server"))
    }

    #[test]
    fn packets_are_cut_out_of_any_pieces() {
        let long: Vec<u8> = (0..100_000u32).map(|n| n as u8).collect();
        let sent = [packet(103, 1, &long), packet(101, 2, b""), packet(104, 3, b"abc")];
        let all: Vec<u8> = sent.concat();
        for size in [1, 3, 4, 5, 7, 1000, 32 * 1024, all.len()] {
            let mut cutter = Cutter::default();
            let mut got = Vec::new();
            for piece in all.chunks(size) {
                cutter.feed(Bytes::copy_from_slice(piece));
                while let Some(frame) = cutter.next().expect("cut") { got.push(frame.to_vec()); }
            }
            assert_eq!(got, sent, "pieces of {size}");
        }
        let mut cutter = Cutter::default();
        cutter.feed(Bytes::from_static(&[0xff, 0, 0, 0, 1]));
        assert!(cutter.next().is_err(), "no server needs so long a packet");
    }

    #[tokio::test]
    async fn a_first_answer_that_was_held_up_does_not_count_for_ever() {
        let (wire, mut server) = pair(1 << 20).await;
        // From here on there is always another request under way.
        let first = wire.ask(|id| packet(200, id, b""), Bytes::new());
        let (_, id, _) = read_packet(&mut server).await.expect("request");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut before = first;
        let mut before_id = id;
        for _ in 0..5 {
            let next = wire.ask(|id| packet(200, id, b""), Bytes::from_static(b""));
            let (_, id, _) = read_packet(&mut server).await.expect("request");
            server.write_all(&packet(201, before_id, b"")).await.expect("answer");
            before.await.expect("answer");
            (before, before_id) = (next, id);
        }
        let known = wire.round_trip().expect("answers came");
        assert!(known < Duration::from_millis(200), "{known:?}");
    }

    #[tokio::test]
    async fn answers_find_their_callers_in_any_order() {
        let (wire, mut server) = pair(1 << 20).await;
        let asked: Vec<_> = (0..50u8).map(|n| wire.ask(|id| packet(200, id, &[n]), Bytes::new())).collect();
        let mut requests = Vec::new();
        for _ in 0..50 { requests.push(read_packet(&mut server).await.expect("request")); }
        for (_, id, rest) in requests.iter().rev() {
            server.write_all(&packet(201, *id, rest)).await.expect("answer");
        }
        for (n, asked) in asked.into_iter().enumerate() {
            assert_eq!(asked.await.expect("answer")[9..], [n as u8]);
        }
    }

    #[tokio::test]
    async fn a_dropped_caller_leaves_whole_packets_and_no_open_file() {
        // The pipe is so small that the packet cannot go out at once.
        let (wire, mut server) = pair(16).await;
        let body = Bytes::from(vec![7u8; 100_000]);
        let given_up = wire.ask(|id| packet(3, id, &[]), Bytes::new());
        drop(given_up);
        let mut head = packet(6, 0, &[]);
        head[..4].copy_from_slice(&(5 + body.len() as u32).to_be_bytes());
        drop(wire.ask(|_| head, body.clone()));
        let (kind, id, _) = read_packet(&mut server).await.expect("open");
        assert_eq!(kind, 3);
        assert_eq!(read_packet(&mut server).await.expect("write").2, body);
        server.write_all(&packet(HANDLE, id, &[0, 0, 0, 2, b'h', b'1'])).await.expect("handle");
        let (kind, _, rest) = read_packet(&mut server).await.expect("close");
        assert_eq!((kind, rest.as_slice()), (CLOSE, &[0, 0, 0, 2, b'h', b'1'][..]));
    }

    #[tokio::test]
    async fn what_a_dropped_caller_asked_can_be_waited_for() {
        let (wire, mut server) = pair(1 << 20).await;
        wire.answered().await;
        drop(wire.ask(|id| packet(200, id, &[]), Bytes::new()));
        let answered = tokio::spawn(wire.answered());
        // This one comes later, so it does not count.
        let later = wire.ask(|id| packet(200, id, &[]), Bytes::new());
        let (_, id, _) = read_packet(&mut server).await.expect("request");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!answered.is_finished());
        server.write_all(&packet(101, id, &[])).await.expect("answer");
        answered.await.expect("answered");
        let closed = tokio::spawn(wire.answered());
        drop(server);
        closed.await.expect("nothing more will come");
        assert!(later.await.is_err());
    }

    #[tokio::test]
    async fn the_end_of_the_channel_reaches_every_caller() {
        let (wire, server) = pair(1 << 20).await;
        let first = wire.ask(|id| packet(200, id, &[]), Bytes::new());
        drop(server);
        assert!(matches!(first.await, Err(Lost::Closed(_))));
        assert!(wire.is_closed());
        assert!(matches!(wire.ask(|id| packet(200, id, &[]), Bytes::new()).await, Err(Lost::Closed(_))));
    }

    #[tokio::test]
    async fn dropping_the_client_sends_what_was_queued_and_closes() {
        let (wire, mut server) = pair(64).await;
        let _ = wire.ask(|id| packet(200, id, &[1; 10_000]), Bytes::new());
        drop(wire);
        assert_eq!(read_packet(&mut server).await.expect("request").2, [1; 10_000]);
        assert!(read_packet(&mut server).await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn only_silence_ends_the_wait() {
        let (wire, mut server) = pair(1 << 20).await;
        let patience = Duration::from_secs(10);
        let slow = tokio::spawn(wire.ask(|id| packet(200, id, &[]), Bytes::new()).within(patience));
        let (_, id, _) = read_packet(&mut server).await.expect("request");
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_secs(4)).await;
            server.write_all(&packet(101, 9999, &[])).await.expect("another answer");
        }
        server.write_all(&packet(101, id, &[])).await.expect("answer");
        assert!(slow.await.expect("task").is_ok());

        let started = Instant::now();
        let silent = wire.ask(|id| packet(200, id, &[]), Bytes::new()).within(patience).await;
        assert_eq!(silent, Err(Lost::Silent(patience)));
        assert!((10..12).contains(&started.elapsed().as_secs()));
        assert!(!wire.is_closed());
    }
}

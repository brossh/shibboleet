//! Copying files with everything the line and the server give.
//!
//! [`Lanes`] keeps SFTP channels to one server, most of them over connections of their
//! own. A large file goes over all of them at once, small files are spread over them. The
//! first copy starts on the connection that is there; more are opened behind its back, and
//! only as long as each step makes the whole noticeably faster.

mod disk;
mod flow;
mod growth;
mod lanes;
mod pull;
mod push;
mod small;

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use tokio::time::Instant;

pub use disk::Stream;
pub use lanes::{Connect, Demand, Lane, Lanes};
pub use pull::Pulled;
pub use small::{Place, SMALL, Store, Stored};

use crate::error::{Result, SftpErrorKind, TransportError};
use crate::sftp::{Mode, RemoteStat};
use crate::sftp_v6::Handle;

/// How long a channel may stay silent while something is asked of it.
const PATIENCE: Duration = Duration::from_secs(60);
/// The same while others are at work, who can do it instead.
const PATIENCE_AMONG_OTHERS: Duration = Duration::from_secs(10);
/// A channel that is silent for longer than this, and longer than is usual for it, gets
/// nothing more to do, and what it owes is done over the others.
const SILENT: Duration = Duration::from_millis(1500);
/// A channel over which something came within this time is at work.
const LIVELY: Duration = Duration::from_millis(500);
/// How often a running copy looks around for new and dead channels.
const TICK: Duration = Duration::from_millis(100);
/// With less than this left, another channel would come too late.
const WORTH_SHARING: u64 = 4 * 1024 * 1024;
/// What one finished file counts besides its bytes: small files cost round trips.
pub const FILE_WEIGHT: u64 = 64 * 1024;

/// What tells two states of a file apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub size: u64,
    pub modified: Option<u32>,
    pub nanos: Option<u32>,
}

impl Seen {
    pub fn of(stat: &RemoteStat) -> Self {
        Self { size: stat.size, modified: stat.modified, nanos: stat.modified_nanos }
    }
}

/// How regularly the answers of a channel come, to notice when they stop.
struct Pulse {
    last: Instant,
    /// The usual time from one answer to the next.
    pace: Option<Duration>,
    silent: bool,
}

impl Pulse {
    fn new() -> Self { Self { last: Instant::now(), pace: None, silent: false } }

    /// It had nothing to do until now.
    fn starts(&mut self) { self.last = Instant::now(); }

    fn answered(&mut self) {
        let took = self.last.elapsed();
        self.pace = Some(self.pace.map_or(took, |pace| (pace * 7 + took) / 8));
        self.last = Instant::now();
        self.silent = false;
    }

    /// Whether `quiet` is so long that the channel must have a problem of its own.
    fn is_overdue(&self, quiet: Duration, trip: Option<Duration>) -> bool {
        let usual = self.pace.map_or(PATIENCE_AMONG_OTHERS, |pace| SILENT + 4 * (trip.unwrap_or_default() + pace));
        quiet >= usual.min(PATIENCE_AMONG_OTHERS)
    }
}

/// Of two reasons keep the one that tells more: what the server said, not that a line broke.
fn keep(kept: &mut Option<TransportError>, new: TransportError) {
    let vague = |error: &TransportError| !matches!(error, TransportError::Sftp { kind, .. }
        if !matches!(kind, SftpErrorKind::Connection(_) | SftpErrorKind::Timeout | SftpErrorKind::Protocol(_)));
    if kept.as_ref().is_none_or(vague) { *kept = Some(new); }
}

/// A file on one server that is copied to another.
#[derive(Clone, Copy)]
pub struct Origin<'a> {
    pub lanes: &'a Lanes,
    pub path: &'a str,
    /// What it looked like a moment ago.
    pub seen: Seen,
}

/// What a copy reports: how much is safely there, and how much it will be.
pub type Told<'a> = &'a mut (dyn FnMut(u64, Option<u64>) + Send);

impl Lanes {
    /// Bring `remote` into `file`, whose first `from` bytes are kept. `seen` is what the
    /// file on the server looked like. What is reported is on the disk without a gap, so
    /// a stopped copy can go on from there.
    pub async fn pull(&self, remote: &str, local: &Path, file: File, from: u64, seen: Seen, told: Told<'_>) -> Result<Pulled> {
        let lane = self.lane(false).await?;
        let handle = lane.sftp().open(remote, Mode::Read).await.map_err(|error| error.during("download"))?;
        let demand = self.demand(false, seen.size.saturating_sub(from), 0);
        let mut pull = pull::Pull::new(self, lane, handle, remote, local, file, from, seen);
        std::future::poll_fn(move |cx| {
            pull.poll(cx, &mut |done, total| {
                demand.set(total.unwrap_or(done).saturating_sub(done));
                told(done, total);
            })
        }).await
    }

    /// Send `file` from `from` up to `size` into the file that is open as `handle` on
    /// `lane`. Every byte that is reported was confirmed by the server, and so were all
    /// before it. The open file comes back, maybe on another channel.
    #[allow(clippy::too_many_arguments)]
    pub async fn push(&self, lane: std::sync::Arc<Lane>, handle: Handle, remote: &str, local: &Path, file: File, from: u64, size: u64, told: Told<'_>)
        -> Result<(std::sync::Arc<Lane>, Handle)> {
        let demand = self.demand(true, size.saturating_sub(from), 0);
        let mut push = push::Push::new(self, lane, handle, remote, local, file, from, size);
        std::future::poll_fn(move |cx| {
            push.poll(cx, &mut |done, total| {
                demand.set(size.saturating_sub(done));
                told(done, total);
            })
        }).await
    }

    /// Like [`Self::push`], but the bytes come from anywhere.
    #[allow(clippy::too_many_arguments)]
    pub async fn push_stream(&self, stream: Stream, lane: std::sync::Arc<Lane>, handle: Handle, remote: &str, from: u64, size: u64, told: Told<'_>)
        -> Result<(std::sync::Arc<Lane>, Handle)> {
        let demand = self.demand(true, size.saturating_sub(from), 0);
        let reader = disk::Reader::of_stream(stream, from, size, lane.write_chunk() as usize);
        let mut push = push::Push::out_of(self, lane, handle, remote, Path::new(remote), reader, from, size);
        std::future::poll_fn(move |cx| {
            push.poll(cx, &mut |done, total| {
                demand.set(size.saturating_sub(done));
                told(done, total);
            })
        }).await
    }

    /// The content of `remote` from `from` on, fetched over all channels. It ends with an
    /// error if it is not the file any more that `seen` describes.
    pub fn stream(&self, remote: String, from: u64, seen: Seen) -> Stream {
        let (give, stream) = tokio::sync::mpsc::channel(4);
        let lanes = self.clone();
        tokio::spawn(async move {
            let work = async {
                let lane = lanes.lane(false).await?;
                let handle = lane.sftp().open(&remote, Mode::Read).await.map_err(|error| error.during("download"))?;
                let demand = lanes.demand(false, seen.size.saturating_sub(from), 0);
                let (writer, mut reader) = disk::pipe(from, seen.size, 256 * 1024);
                let mut pull = pull::Pull::piped(&lanes, lane, handle, &remote, writer, from, seen);
                let fetch = std::future::poll_fn(|cx| pull.poll(cx, &mut |done, _| demand.set(seen.size.saturating_sub(done))));
                let hand_on = async {
                    while let Some(piece) = std::future::poll_fn(|cx| reader.poll_next(cx)).await {
                        if give.send(piece.map(|(_, piece)| piece)).await.is_err() { break; }
                    }
                };
                // What was fetched last is still to be handed on.
                let fetch = async { match fetch.await { Ok(Pulled::Done { .. }) => std::future::pending().await, other => other } };
                tokio::select! { biased; ended = fetch => ended, () = hand_on => Ok(Pulled::Done { end: seen.size, seen }) }
            };
            let ended: Result<Pulled> = tokio::select! { ended = work => ended, () = give.closed() => return };
            let error = match ended {
                Ok(Pulled::Done { .. }) => return,
                Ok(Pulled::Changed) => std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the file changed while it was copied"),
                Err(error) => std::io::Error::other(error.to_string()),
            };
            let _ = give.send(Err(error)).await;
        });
        stream
    }

    /// Like [`Self::push`], but the bytes come from another server and go on at once: both
    /// lines work at the same time, each with all its channels, and nothing is kept on this
    /// computer. `None` if it is not the file any more that `origin` describes.
    #[allow(clippy::too_many_arguments)]
    pub async fn push_from(&self, origin: Origin<'_>, lane: std::sync::Arc<Lane>, handle: Handle, remote: &str, from: u64, told: Told<'_>)
        -> Result<Option<(std::sync::Arc<Lane>, Handle)>> {
        use std::task::Poll;
        let Origin { lanes, path, seen } = origin;
        let source = lanes.lane(false).await?;
        let open = source.sftp().open(path, Mode::Read).await.map_err(|error| error.during("download"))?;
        let (size, left) = (seen.size, seen.size.saturating_sub(from));
        let (down, up) = (lanes.demand(false, left, 0), self.demand(true, left, 0));
        let (writer, reader) = disk::pipe(from, size, lane.write_chunk() as usize);
        let mut pull = Some(pull::Pull::piped(lanes, source, open, path, writer, from, seen));
        let mut push = push::Push::out_of(self, lane, handle, remote, Path::new(path), reader, from, size);
        std::future::poll_fn(move |cx| {
            if let Some(pulling) = &mut pull {
                match pulling.poll(cx, &mut |done, _| down.set(size.saturating_sub(done))) {
                    Poll::Ready(Ok(Pulled::Done { .. })) => pull = None,
                    Poll::Ready(Ok(Pulled::Changed)) => return Poll::Ready(Ok(None)),
                    Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                    Poll::Pending => {}
                }
            }
            push.poll(cx, &mut |done, total| {
                up.set(size.saturating_sub(done));
                told(done, total);
            }).map_ok(Some)
        }).await
    }
}

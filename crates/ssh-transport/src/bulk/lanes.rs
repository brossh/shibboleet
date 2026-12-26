//! The SFTP channels to one server, and the connections they go over.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use lftp_sftp_codec::Attrs;
use tokio::sync::{futures::Notified, Notify, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::flow::{Bounds, Flow};
use super::growth::{Facts, Growth, Logins, Seat, Step};
use super::{Seen, FILE_WEIGHT, TICK};
use crate::client::{lock, SshSession};
use crate::error::{Result, TransportError};
use crate::sftp::{RemoteStat, SftpClient};
use crate::sftp_v6::V6Client;

const KB: usize = 1024;
const MB: usize = 1024 * KB;
/// Connections that have nothing to do are closed after this time.
const IDLE: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(60) };

/// Logs in to the same server once more. It must not ask the person anything: if it
/// cannot do without, it fails, and is not called again.
pub type Connect = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<SshSession>> + Send>> + Send + Sync>;

/// A connection that channels go over. It stays open as long as one of them is used.
struct Link {
    /// 0 is the one that the terminal uses too.
    number: u64,
    session: Option<SshSession>,
    /// Its place among all connections to this address.
    _seat: Option<Seat>,
}

/// One SFTP channel for copies.
pub struct Lane {
    pub(super) id: u64,
    /// It goes over the connection that the terminal uses too.
    pub(super) shared: bool,
    link: Arc<Link>,
    sftp: SftpClient,
    pub(super) down: Flow,
    pub(super) up: Flow,
    /// How many more small files may be open on it.
    pub(super) places: Arc<Semaphore>,
    /// The most the server gave for one question, if that is less than it promised.
    gives: AtomicU32,
    short: AtomicU32,
    dead: AtomicBool,
    /// The step of the growth that opened it.
    step: AtomicU32,
    /// That step made everything slower.
    resting: AtomicBool,
}

impl std::fmt::Debug for Lane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "Lane({})", self.id) }
}

impl Lane {
    /// A new one starts with `first` bytes under way.
    fn new(id: u64, link: Arc<Link>, sftp: SftpClient, first: usize, step: u32) -> Self {
        let shared = link.number == 0;
        // Beside a terminal less may wait in line, so that it stays quick.
        let quick = Duration::from_millis(if shared { 40 } else { 100 });
        let limit = sftp.most_under_way().unwrap_or(usize::MAX).max(128 * KB);
        let bounds = |most: usize| Bounds { first: first.max(MB), least: 128 * KB, most: most.min(limit), quick };
        // Others may have files open there too. Old servers allow a hundred.
        let places = sftp.requests().limits().handles.map_or(48, |handles| (handles / 4).clamp(8, 128) as usize);
        // More than the window of the channel, which is 2 MB beside a terminal, cannot come.
        let most_down = if shared { 2 * MB } else { 16 * MB };
        Self {
            id, link, shared, sftp,
            down: Flow::new(bounds(most_down)),
            up: Flow::new(bounds(4 * MB)),
            places: Arc::new(Semaphore::new(places)),
            gives: AtomicU32::new(u32::MAX), short: AtomicU32::new(0), dead: AtomicBool::new(false),
            step: AtomicU32::new(step), resting: AtomicBool::new(false),
        }
    }

    pub fn sftp(&self) -> &SftpClient { &self.sftp }

    pub fn requests(&self) -> &Arc<V6Client> { self.sftp.requests() }

    pub(super) fn seen_in(&self, attrs: &Attrs) -> Seen {
        Seen::of(&RemoteStat::from_attrs(attrs, self.requests().version()))
    }

    /// How much to ask for at once.
    pub fn read_chunk(&self) -> u32 { self.requests().limits().read.min(self.gives.load(Ordering::Relaxed)) }

    pub fn write_chunk(&self) -> u32 { self.requests().limits().write }

    /// The server gave only `got` bytes although there were more. The second time that
    /// is what it always gives, and asking for more only costs another question.
    pub(super) fn gives_less(&self, got: u32, more: bool) {
        if more && got >= 4096 && self.short.swap(got, Ordering::Relaxed) == got { self.gives.fetch_min(got, Ordering::Relaxed); }
    }

    /// Only the best kind there is gets work: channels that were opened for copies, else
    /// those beside the terminal, and those that did harm only if nothing else is left.
    pub(super) fn kind(&self) -> u8 {
        if self.resting.load(Ordering::Relaxed) { 2 } else { u8::from(self.shared) }
    }

    /// How long a question and its answer are on their way, as far as is known.
    pub(super) fn distance(&self) -> Option<Duration> {
        let line = self.link.session.as_ref().and_then(SshSession::distance);
        self.requests().round_trip().into_iter().chain(line).min()
    }

    pub fn is_dead(&self) -> bool { self.dead.load(Ordering::Relaxed) || self.requests().is_closed() }

    /// Nobody uses this channel any more; whoever waits for it hears at once.
    pub(super) fn give_up(&self) {
        self.dead.store(true, Ordering::Relaxed);
        self.requests().give_up("the server does not answer");
    }

    fn busy(&self, up: bool) -> f64 {
        let flow = if up { &self.up } else { &self.down };
        flow.under_way() as f64 / flow.window().max(1) as f64
    }
}

/// Work somebody has for the channels. While it is there, more of them may be opened.
pub struct Demand {
    up: bool,
    left: AtomicU64,
    /// How many files can be copied at once.
    files: AtomicUsize,
}

impl Demand {
    /// How much is left: bytes, and [`FILE_WEIGHT`] for each file.
    pub fn set(&self, left: u64) { self.left.store(left, Ordering::Relaxed); }
}

struct Pool {
    home: Option<SshSession>,
    connect: Option<Connect>,
    most: AtomicUsize,
    state: Mutex<State>,
    /// Held while the first channel on the given connection is opened.
    first: tokio::sync::Mutex<()>,
    next: AtomicU64,
    /// Bytes of channels that are gone, and the weight of finished files.
    moved: AtomicU64,
    /// Another small file may be opened.
    freed: Notify,
    /// What a new channel starts with, from how fast the line was so far.
    first_amount: AtomicUsize,
    /// How many steps the growth has made.
    steps: AtomicU32,
    logins: Mutex<Logins>,
}

#[derive(Default)]
struct State {
    lanes: Vec<Arc<Lane>>,
    demands: Vec<Weak<Demand>>,
    keeping: bool,
}

/// The channels to one server. Clones share them; the last one closes them.
#[derive(Clone)]
pub struct Lanes {
    pool: Arc<Pool>,
}

impl std::fmt::Debug for Lanes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (connections, channels) = self.open_now();
        write!(f, "Lanes({connections} connections, {channels} channels)")
    }
}

impl Lanes {
    /// Channels over `home` and up to `most` more connections, which `connect` opens.
    pub fn new(home: SshSession, connect: Option<Connect>, most: usize) -> Self {
        Self::with(Some(home), connect, most)
    }

    /// Only this one channel, whatever it goes over.
    pub fn over(sftp: SftpClient) -> Self {
        let lanes = Self::with(None, None, 0);
        lock(&lanes.pool.state).lanes.push(Arc::new(Lane::new(0, Arc::new(Link { number: 0, session: None, _seat: None }), sftp, 0, 0)));
        lanes
    }

    fn with(home: Option<SshSession>, connect: Option<Connect>, most: usize) -> Self {
        let logins = home.as_ref().map_or_else(Logins::default, |home| Logins::to(home.socket_peer()));
        Self {
            pool: Arc::new(Pool {
                home, connect, most: AtomicUsize::new(most), state: Mutex::default(), first: tokio::sync::Mutex::new(()),
                next: AtomicU64::new(1), moved: AtomicU64::new(0), freed: Notify::new(), first_amount: AtomicUsize::new(0), steps: AtomicU32::new(0),
                logins: Mutex::new(logins),
            }),
        }
    }

    /// Whether they reach the same files as `session` does, over the same connection.
    pub fn are_for(&self, session: &SshSession) -> bool {
        self.pool.home.as_ref().is_some_and(|home| home.is_same(session))
    }

    /// Whether both are the channels of one connection, and so reach the same files.
    pub fn is_same(&self, other: &Self) -> bool { Arc::ptr_eq(&self.pool, &other.pool) }

    /// How many connections of its own it may have from now on.
    pub fn set_most(&self, most: usize) { self.pool.most.store(most, Ordering::Relaxed); }

    /// Connections and channels that are open for copies.
    pub fn open_now(&self) -> (usize, usize) {
        let open = self.every();
        (links(open.iter().filter(|lane| !lane.shared)).len(), open.len())
    }

    /// Whether one file may be written over several channels, in any order. Servers that
    /// keep files elsewhere take only one piece after the other, so it has to be known.
    pub(super) fn takes_any_order(&self) -> bool { self.pool.takes_any_order() }

    /// The channels to use now: those with a connection of their own if there are any.
    pub(super) fn all(&self) -> Vec<Arc<Lane>> { lock(&self.pool.state).useful() }

    /// All that are open, also those that get no work now.
    pub(super) fn every(&self) -> Vec<Arc<Lane>> {
        lock(&self.pool.state).lanes.iter().filter(|lane| !lane.is_dead()).cloned().collect()
    }

    /// The channel with the most room, for a small file or for single requests.
    pub async fn lane(&self, up: bool) -> Result<Arc<Lane>> {
        if let Some(lane) = self.best(up) { return Ok(lane); }
        let _one = self.pool.first.lock().await;
        if let Some(lane) = self.best(up) { return Ok(lane); }
        let Some(home) = &self.pool.home else { return Err(TransportError::ConnectionLost("the SFTP channel closed".into())) };
        let error = match self.pool.open_channel(Arc::new(Link { number: 0, session: Some(home.clone()), _seat: None })).await {
            Err(error) if !home.is_closed() => error,
            other => return other,
        };
        // A server may allow no more channels on this connection, but a new one.
        let Some(connect) = &self.pool.connect else { return Err(error) };
        let seat = lock(&self.pool.logins).begin(Instant::now(), 1, self.pool.most.load(Ordering::Relaxed)).pop();
        let Some(seat) = seat else { return Err(error) };
        let opened = async { self.pool.open_channel(self.pool.link(connect, seat).await?).await }.await;
        self.pool.logged_in(opened.as_ref().map(drop));
        // Why there is no channel over the first connection says more.
        opened.map_err(|_| error)
    }

    pub(super) fn wait_for_place(&self) -> Notified<'_> { self.pool.freed.notified() }

    pub(super) fn place_is_free(&self) { self.pool.freed.notify_one(); }

    fn best(&self, up: bool) -> Option<Arc<Lane>> {
        self.all().into_iter().min_by(|a, b| a.busy(up).total_cmp(&b.busy(up)))
    }

    /// Tell that there is work, so that more channels can be opened for it. `files` is how
    /// many files are copied at once; 0 for a part of a single one.
    pub fn demand(&self, up: bool, left: u64, files: usize) -> Arc<Demand> {
        let demand = Arc::new(Demand { up, left: AtomicU64::new(left), files: AtomicUsize::new(files) });
        let mut state = lock(&self.pool.state);
        state.demands.push(Arc::downgrade(&demand));
        if !std::mem::replace(&mut state.keeping, true) { tokio::spawn(look_after(Arc::downgrade(&self.pool))); }
        demand
    }

    /// A file was finished: that counts too, not only its bytes.
    pub fn finished(&self) { self.pool.moved.fetch_add(FILE_WEIGHT, Ordering::Relaxed); }
}

/// The numbers of the connections that these channels go over.
fn links<'a>(lanes: impl Iterator<Item = &'a Arc<Lane>>) -> Vec<u64> {
    let mut links: Vec<u64> = lanes.map(|lane| lane.link.number).collect();
    links.sort_unstable();
    links.dedup();
    links
}

impl State {
    fn useful(&self) -> Vec<Arc<Lane>> {
        let best = self.lanes.iter().filter(|lane| !lane.is_dead()).map(|lane| lane.kind()).min();
        self.lanes.iter().filter(|lane| !lane.is_dead() && Some(lane.kind()) == best).cloned().collect()
    }
}

impl Pool {
    fn takes_any_order(&self) -> bool { self.home.as_ref().is_some_and(|home| home.server_name().contains("OpenSSH")) }

    /// Log in once more.
    async fn link(&self, connect: &Connect, seat: Seat) -> Result<Arc<Link>> {
        let session = Some(connect().await?);
        Ok(Arc::new(Link { number: self.next.fetch_add(1, Ordering::Relaxed), session, _seat: Some(seat) }))
    }

    async fn open_channel(&self, link: Arc<Link>) -> Result<Arc<Lane>> {
        let Some(session) = &link.session else { return Err(TransportError::ConnectionLost("the SFTP channel closed".into())) };
        let sftp = session.sftp().await?;
        if link.number > 0 && !self.is_same_machine(link.number, &sftp).await {
            return Err(TransportError::Protocol("this connection reached another machine".into()));
        }
        let (first, step) = (self.first_amount.load(Ordering::Relaxed), self.steps.load(Ordering::Relaxed));
        let lane = {
            let mut state = lock(&self.state);
            let lane = Arc::new(Lane::new(self.next.fetch_add(1, Ordering::Relaxed), link, sftp, first, step));
            state.lanes.push(lane.clone());
            lane
        };
        self.freed.notify_waiters();
        Ok(lane)
    }

    /// Behind one name, and even behind one address, there may be several machines, and each
    /// has files of its own. Where that cannot be seen the connection is taken as it is.
    async fn is_same_machine(&self, link: u64, sftp: &SftpClient) -> bool {
        let home = {
            let state = lock(&self.state);
            if state.lanes.iter().any(|lane| lane.link.number == link) { return true; }
            state.lanes.iter().find(|lane| lane.shared && !lane.is_dead()).map(|lane| lane.sftp.clone())
        };
        let Some(home) = home else { return true };
        let (here, there) = tokio::join!(machine(&home), machine(sftp));
        here.is_none() || there.is_none() || here == there
    }

    fn logged_in(&self, result: std::result::Result<(), &TransportError>) {
        match result {
            Ok(()) => lock(&self.logins).accepted(),
            Err(error) => {
                log::info!("no further connection for files: {error}");
                lock(&self.logins).refused(Instant::now(), needs_the_person(error));
            }
        }
    }

    async fn open_connection(self: Arc<Self>, connect: Connect, seat: Seat, channels: usize) -> Result<()> {
        let link = self.link(&connect, seat).await?;
        self.open_channels(link, channels).await
    }

    /// It is enough if one of them opens: a server may allow no more.
    async fn open_channels(self: Arc<Self>, link: Arc<Link>, channels: usize) -> Result<()> {
        let mut opening = JoinSet::new();
        for _ in 0..channels {
            let (pool, link) = (self.clone(), link.clone());
            opening.spawn(async move { pool.open_channel(link).await.map(drop) });
        }
        let mut result = Ok(());
        let mut opened = false;
        while let Some(done) = opening.join_next().await {
            match done {
                Ok(Ok(())) => opened = true,
                Ok(Err(error)) => result = Err(error),
                Err(_) => {}
            }
        }
        if opened { Ok(()) } else { result }
    }

    /// Drop dead channels and count what there is; `None` when nothing is to be copied.
    fn facts(&self) -> Option<Facts> {
        let mut state = lock(&self.state);
        state.lanes.retain(|lane| {
            let dead = lane.is_dead();
            if dead { self.moved.fetch_add(lane.down.moved() + lane.up.moved(), Ordering::Relaxed); }
            !dead
        });
        state.demands.retain(|demand| demand.strong_count() > 0);
        let (mut down, mut up, mut files, mut single) = (0u64, 0u64, 0, 0);
        for demand in state.demands.iter().filter_map(Weak::upgrade) {
            let left = demand.left.load(Ordering::Relaxed);
            if demand.up { up += left } else { down += left }
            match demand.files.load(Ordering::Relaxed) { 0 => single += 1, several => files += several }
        }
        if state.demands.is_empty() { return None; }
        let useful = state.useful();
        Some(Facts {
            now: Instant::now(),
            moved: self.moved.load(Ordering::Relaxed) + state.lanes.iter().map(|lane| lane.down.moved() + lane.up.moved()).sum::<u64>(),
            left: down + up,
            up: up > down,
            // A download is shared by all channels, an upload only if the server can take it.
            places: if self.home.is_none() { 1 } else if up <= down || self.takes_any_order() { usize::MAX } else { files + single },
            own: links(useful.iter().filter(|lane| !lane.shared)).len(),
            most: if self.connect.is_some() { self.most.load(Ordering::Relaxed) } else { 0 },
            resting: state.lanes.iter().any(|lane| lane.resting.load(Ordering::Relaxed)),
            channels: useful.len(),
            trip: useful.iter().filter_map(|lane| lane.distance()).min().unwrap_or_default(),
        })
    }

    /// Start what `step` asks for, with a place for each new connection.
    fn take(self: &Arc<Self>, step: Step, seats: Vec<Seat>, opening: &mut JoinSet<(bool, Result<()>)>) {
        let last = if step == Step::Back { self.steps.load(Ordering::Relaxed) } else { self.steps.fetch_add(1, Ordering::Relaxed) };
        match step {
            Step::Back => for lane in &lock(&self.state).lanes {
                if lane.step.load(Ordering::Relaxed) == last { lane.resting.store(true, Ordering::Relaxed); }
            },
            Step::Wake => {
                for lane in &lock(&self.state).lanes {
                    if lane.resting.swap(false, Ordering::Relaxed) { lane.step.store(last + 1, Ordering::Relaxed); }
                }
                self.freed.notify_waiters();
            }
            Step::Connect { channels, .. } => {
                let Some(connect) = &self.connect else { return };
                for seat in seats {
                    let opened = self.clone().open_connection(connect.clone(), seat, channels);
                    opening.spawn(async move { (true, opened.await) });
                }
            }
            Step::Widen(each) => {
                let state = lock(&self.state);
                let useful = state.useful();
                for number in links(useful.iter()) {
                    let here: Vec<_> = useful.iter().filter(|lane| lane.link.number == number).collect();
                    let (Some(lane), more @ 1..) = (here.first(), each.saturating_sub(here.len())) else { continue };
                    let opened = self.clone().open_channels(lane.link.clone(), more);
                    opening.spawn(async move { (false, opened.await) });
                }
            }
        }
    }
}

/// What tells a machine from others, also a container from another one beside it.
async fn machine(sftp: &SftpClient) -> Option<(Vec<u8>, Vec<u8>)> {
    const START: &str = if cfg!(test) { "start" } else { "/proc/sys/kernel/random/boot_id" };
    const NAME: &str = if cfg!(test) { "name" } else { "/proc/sys/kernel/hostname" };
    let (start, name) = tokio::join!(sftp.read_file_up_to(START, 256), sftp.read_file_up_to(NAME, 256));
    Some((start.ok()?, name.ok()?))
}

/// Trying once more would fail in the same way, and might lock the account.
fn needs_the_person(error: &TransportError) -> bool {
    error.is_auth_rejected() || error.is_host_key_problem()
        || matches!(error, TransportError::AuthCancelled { .. } | TransportError::AuthSetup(_) | TransportError::Key(_) | TransportError::Agent(_) | TransportError::Profile(_))
}

/// Runs while there is work, and a while longer.
async fn look_after(pool: Weak<Pool>) {
    let mut growth = Growth::default();
    let mut opening: JoinSet<(bool, Result<()>)> = JoinSet::new();
    let mut idle: Option<Instant> = None;
    let mut under_way = false;
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let Some(pool) = pool.upgrade() else { return };
        while let Some(done) = opening.try_join_next() {
            if let Ok((true, result)) = done { pool.logged_in(result.as_ref().map(drop)); }
        }
        if under_way && opening.is_empty() {
            under_way = false;
            growth.complete(Instant::now());
        }
        let Some(facts) = pool.facts() else {
            growth.rest();
            if idle.get_or_insert_with(Instant::now).elapsed() < IDLE { continue; }
            let mut state = lock(&pool.state);
            // Work may have come since it was counted.
            if state.demands.iter().any(|demand| demand.strong_count() > 0) { continue; }
            // A server allows only a few channels beside the terminal: one is enough to begin with.
            let mut first = true;
            state.lanes.retain(|lane| lane.shared && !lane.is_dead() && std::mem::take(&mut first));
            state.keeping = false;
            return;
        };
        idle = None;
        if under_way { continue; }
        let step = growth.next(&facts, &lock(&pool.logins));
        if let Some((step, seats)) = step {
            log::debug!("{:.1} MB/s over {} connections and {} channels, {} MB left: {step:?}", growth.speed() / 1e6, facts.own, facts.channels, facts.left / 1_000_000);
            let amount = growth.speed() * (facts.trip.as_secs_f64() + 0.1) / facts.channels.max(1) as f64;
            pool.first_amount.store(amount as usize, Ordering::Relaxed);
            pool.take(step, seats, &mut opening);
            under_way = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    /// A connection to a machine of its own with these files on it.
    async fn machine_with(files: &[(&str, &str)]) -> (tempfile::TempDir, SshSession) {
        let home = tempfile::tempdir().expect("folder");
        for (name, text) in files { std::fs::write(home.path().join(name), text).expect("file"); }
        let options = crate::ConnectOptions::new("127.0.0.1", testing::spawn_openssh(home.path()).await, "u");
        let known = Arc::new(Mutex::new(crate::KnownHosts::in_memory()));
        (home, SshSession::connect(options, &crate::Credentials::password(testing::PASSWORD), known).await.expect("connect"))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_to_another_machine_copies_nothing() {
        if !testing::sftp_server_available() { return; }
        let (_one, home) = machine_with(&[("start", "1"), ("name", "a")]).await;
        for (files, helps) in [
            (&[("start", "1"), ("name", "a")][..], true), (&[("start", "2"), ("name", "a")], false),
            (&[("start", "1"), ("name", "b")], false), (&[], true),
        ] {
            let (_other, session) = machine_with(files).await;
            let connect: Connect = Arc::new(move || { let session = session.clone(); Box::pin(async move { Ok(session) }) });
            let lanes = Lanes::new(home.clone(), Some(connect.clone()), 1);
            lanes.lane(false).await.expect("channel");
            let place = || lock(&lanes.pool.logins).free(Instant::now(), 1);
            let seat = lock(&lanes.pool.logins).begin(Instant::now(), 1, 1).pop().expect("a place");
            assert_eq!(place(), 0);
            assert_eq!(lanes.pool.clone().open_connection(connect, seat, 2).await.is_ok(), helps, "{files:?}");
            assert_eq!((lanes.open_now(), place()), if helps { ((1, 3), 0) } else { ((0, 1), 1) }, "{files:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn after_a_copy_one_channel_stays_beside_the_terminal() {
        if !testing::sftp_server_available() { return; }
        let (_folder, session) = machine_with(&[]).await;
        let lanes = Lanes::new(session, None, 0);
        let work = lanes.demand(false, 1, 0);
        lanes.lane(false).await.expect("channel");
        let mut opening = JoinSet::new();
        lanes.pool.take(Step::Widen(4), Vec::new(), &mut opening);
        while opening.join_next().await.is_some() {}
        assert_eq!(lanes.open_now(), (0, 4));
        assert!(lanes.every().iter().all(|lane| lane.down.widest() <= 2 * MB), "more than fits into the window of a channel");
        drop(work);
        let end = Instant::now() + Duration::from_secs(10);
        while lanes.open_now() != (0, 1) { assert!(Instant::now() < end, "{lanes:?}"); tokio::time::sleep(TICK).await; }
        // And it still does its work.
        lanes.lane(false).await.expect("channel").sftp().canonicalize(".").await.expect("answer");
    }

    /// All channels beside the terminal have a full window on its way when new keys are due.
    #[tokio::test(flavor = "multi_thread")]
    async fn new_keys_do_not_end_a_connection_on_which_much_arrives() {
        if !testing::sftp_server_available() { return; }
        const PIECE: u32 = 128 * 1024;
        let folder = testing::Folder::new();
        let content: Vec<u8> = (0..2 * MB as u32 / 4).flat_map(u32::to_le_bytes).collect();
        std::fs::write(folder.path().join("f"), &content).expect("file");
        let line = testing::Line { window: 32 * MB, ..testing::Line::of(400) };
        let relay = testing::relay(testing::spawn_openssh(folder.path()).await, line);
        let options = crate::ConnectOptions::new("127.0.0.1", relay.port, "u");
        let known = Arc::new(Mutex::new(crate::KnownHosts::in_memory()));
        let session = SshSession::connect(options, &crate::Credentials::password(testing::PASSWORD), known).await.expect("connect");
        let path = testing::remote_path(&folder.path().join("f"));
        let mut open = Vec::new();
        for _ in 0..4 {
            let sftp = session.sftp().await.expect("channel");
            let handle = sftp.open(&path, crate::sftp::Mode::Read).await.expect("open");
            open.push((sftp, handle));
        }
        let asked: Vec<_> = open.iter().flat_map(|(sftp, handle)| {
            (0..content.len() as u64).step_by(PIECE as usize).map(move |at| (at, sftp.requests().read_at(handle, at, PIECE)))
        }).collect();
        // The questions are half way there. The server answers them before it hears of new keys.
        tokio::time::sleep(Duration::from_millis(100)).await;
        session.handle().rekey_soon().await.expect("new keys");
        for (at, reading) in asked {
            let got = reading.await.expect("answer").expect("data");
            assert!(!got.is_empty() && got[..] == content[at as usize..][..got.len()], "at {at}");
        }
        assert!(!session.is_closed());
        open[0].0.canonicalize(".").await.expect("the new keys work");
    }
}

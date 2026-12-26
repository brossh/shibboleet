//! When one more connection is worth its cost.
//!
//! The first ones come as soon as there is enough to do. After that each step has to
//! prove itself: it is followed by another one only if everything together got clearly
//! faster. Servers are not flooded with logins, and a refusal is taken seriously.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

use crate::client::lock;

/// The speed is measured over this time.
const SPAN: Duration = Duration::from_millis(1000);
/// Below this much work the connection that is there will do.
const ENOUGH_WORK: u64 = 4 * 1024 * 1024;
/// With this much, the first step is a larger one.
const MUCH_WORK: u64 = 64 * 1024 * 1024;
/// A step has to be paid back: at least this much work has to be left after it.
const LONG_ENOUGH: f64 = 3.0;
/// A step was good if the speed grew by this factor.
const BETTER: f64 = 1.1;
/// It did harm if this is all that is left of the speed.
const WORSE: f64 = 0.85;
/// Firewalls commonly block an address at the sixth connection within half a minute.
const LOGINS: usize = 4;
const LOGINS_WITHIN: Duration = Duration::from_secs(30);
/// Over a longer line than this, a server's fixed window per channel is what limits uploads.
const FAR: Duration = Duration::from_millis(10);
/// Most channels on one connection. Servers usually allow ten, and the terminal, the
/// file window and others need some of those.
const CHANNELS: usize = 4;
/// On a line this long one channel more is needed for each of these times.
const REACH: Duration = Duration::from_millis(16);

/// How things stand.
#[derive(Debug, Clone, Copy)]
pub(super) struct Facts {
    pub now: Instant,
    /// Everything copied so far.
    pub moved: u64,
    /// Everything still to copy.
    pub left: u64,
    /// Most of it goes to the server.
    pub up: bool,
    /// More channels than this have nothing to do.
    pub places: usize,
    /// Connections opened for copying that are used now.
    pub own: usize,
    /// How many of them there may be to this address, whoever opened them.
    pub most: usize,
    /// Some channels do nothing since they made an earlier copy slower.
    pub resting: bool,
    /// Channels in use on those, or on the given connection if there are none.
    pub channels: usize,
    pub trip: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// Open this many more connections, each with that many channels.
    Connect { connections: usize, channels: usize },
    /// Have this many channels on each connection.
    Widen(usize),
    /// Try once more what did no good to an earlier copy.
    Wake,
    /// The last step made it slower: do without what it opened.
    Back,
}

#[derive(Default)]
pub(super) struct Growth {
    totals: VecDeque<(Instant, u64)>,
    /// The speed before the last step, until that step has been judged.
    before: Option<f64>,
    /// When the last step was complete.
    since: Option<Instant>,
    /// The last step brought nothing.
    enough: bool,
}

/// What all copies to one address share: a firewall counts every login, and the person has
/// said how many connections there may be, whoever asks for them.
#[derive(Default)]
struct Door {
    tried: VecDeque<Instant>,
    /// Connections that are open or on their way.
    open: usize,
}

/// The place of one connection. It is free again as soon as nobody holds this any more.
pub(super) struct Seat(Arc<Mutex<Door>>);

impl Drop for Seat {
    fn drop(&mut self) { lock(&self.0).open -= 1; }
}

/// When the next login may be tried. A refusal must not be forgotten between two copies:
/// a server may lock the account of somebody who comes again and again.
#[derive(Default)]
pub(super) struct Logins {
    door: Arc<Mutex<Door>>,
    refusals: u32,
    not_before: Option<Instant>,
}

impl Logins {
    pub fn to(address: SocketAddr) -> Self {
        static DOORS: Mutex<BTreeMap<SocketAddr, Arc<Mutex<Door>>>> = Mutex::new(BTreeMap::new());
        Self { door: lock(&DOORS).entry(address).or_default().clone(), ..Self::default() }
    }

    fn free_at(&self, door: &mut Door, now: Instant, most: usize) -> usize {
        while door.tried.front().is_some_and(|first| now.saturating_duration_since(*first) > LOGINS_WITHIN) { door.tried.pop_front(); }
        if self.not_before.is_some_and(|until| now < until) { return 0; }
        LOGINS.saturating_sub(door.tried.len()).min(most.saturating_sub(door.open))
    }

    /// How many may be tried now, if there may be `most` connections.
    pub fn free(&self, now: Instant, most: usize) -> usize { self.free_at(&mut lock(&self.door), now, most) }

    /// Places for up to `count` logins, which have to be tried now.
    pub fn begin(&self, now: Instant, count: usize, most: usize) -> Vec<Seat> {
        let mut door = lock(&self.door);
        let count = count.min(self.free_at(&mut door, now, most));
        door.open += count;
        door.tried.extend(std::iter::repeat_n(now, count));
        (0..count).map(|_| Seat(self.door.clone())).collect()
    }

    pub fn accepted(&mut self) { self.refusals = 0; }

    /// The server did not let us in once more. `for_good`: it never will without the person.
    pub fn refused(&mut self, now: Instant, for_good: bool) {
        // Those that were tried together count as one.
        if !for_good && self.not_before.is_some_and(|until| now < until) { return; }
        self.refusals += 1;
        let minutes = if for_good { 24 * 60 } else { [1, 5].get(self.refusals as usize - 1).copied().unwrap_or(30) };
        self.not_before = Some(now + Duration::from_secs(minutes * 60));
    }
}

impl Growth {
    /// Nothing is left to copy: the next work is judged anew.
    pub fn rest(&mut self) {
        self.totals.clear();
        self.before = None;
        self.since = None;
        self.enough = false;
    }

    /// Everything the last step asked for is there, or did not come.
    pub fn complete(&mut self, now: Instant) { self.since = Some(now); }

    /// Bytes per second over the last moment.
    pub fn speed(&self) -> f64 {
        match (self.totals.front(), self.totals.back()) {
            (Some(first), Some(last)) if last.0 > first.0 => last.1.saturating_sub(first.1) as f64 / (last.0 - first.0).as_secs_f64(),
            _ => 0.0,
        }
    }

    /// Look at `facts` and say what to open, with the places for new connections. Not asked
    /// while a step is under way.
    pub fn next(&mut self, facts: &Facts, logins: &Logins) -> Option<(Step, Vec<Seat>)> {
        self.totals.push_back((facts.now, facts.moved));
        while self.totals.len() > 2 && facts.now - self.totals[1].0 >= SPAN { self.totals.pop_front(); }
        let free = logins.free(facts.now, facts.most);
        let first = facts.own == 0 && free > 0;
        // A line needs a moment to get up to speed, a longer one more of it.
        let settled = SPAN + (facts.trip * 10).min(Duration::from_secs(3));
        if self.since.is_some_and(|since| facts.now - since < settled) && !first { return None; }
        let speed = self.speed();
        let before = self.before.take();
        self.enough |= before.is_some_and(|before| speed < before * BETTER);
        if facts.left < ENOUGH_WORK { return None; }
        if before.is_some_and(|before| speed < before * WORSE) { return Some((Step::Back, Vec::new())); }
        let step = if first {
            let connections = if facts.left >= MUCH_WORK && facts.places > 1 { 2 } else { 1 };
            let channels = if facts.up { (facts.trip.as_secs_f64() / REACH.as_secs_f64()).ceil().clamp(1.0, CHANNELS as f64) as usize } else { 1 };
            Step::Connect { connections: connections.min(free), channels: channels.min(facts.places.div_ceil(connections)) }
        } else {
            // Without a measurement there is nothing to judge a step by.
            if self.since.is_none() { self.since = Some(facts.now); return None; }
            if self.enough || facts.channels >= facts.places || (facts.left as f64) < speed * LONG_ENOUGH { return None; }
            let each = facts.channels / facts.own.max(1);
            // Another channel costs no login. It helps where the server's window is the limit.
            let widen = if facts.own == 0 { each < CHANNELS } else { facts.up && facts.trip >= FAR && each < CHANNELS && (facts.own >= LOGINS.min(facts.most) || free == 0) };
            if facts.resting {
                Step::Wake
            } else if widen {
                Step::Widen((each * 2).clamp(1, CHANNELS))
            } else if free > 0 {
                Step::Connect { connections: facts.own.max(1).min(free), channels: each.max(1) }
            } else {
                return None;
            }
        };
        let seats = if let Step::Connect { connections, .. } = step { logins.begin(facts.now, connections, facts.most) } else { Vec::new() };
        // Somebody else was faster.
        if matches!(step, Step::Connect { .. }) && seats.is_empty() { return None; }
        self.before = (!first).then_some(speed);
        Some((step, seats))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    /// Copies `left` bytes over a line where `speed` tells what the open channels bring
    /// together. Returns the connections and channels that were opened, and the logins.
    struct Run {
        up: bool,
        trip: Duration,
        most: usize,
        places: usize,
        refuse: bool,
    }

    impl Default for Run {
        fn default() -> Self { Self { up: false, trip: Duration::from_millis(50), most: 8, places: usize::MAX, refuse: false } }
    }

    impl Run {
        fn copy(&self, left: u64, speed: impl Fn(usize, usize) -> f64) -> (usize, usize, Vec<Duration>) {
            let (mut growth, mut allowed) = (Growth::default(), Logins::default());
            let start = Instant::now();
            let (mut own, mut channels, mut moved, mut now) = (0, 1, 0u64, start);
            let mut before = (0, 1);
            let (mut logins, mut seats) = (Vec::new(), Vec::new());
            let mut pending: Option<(Instant, Step)> = None;
            while moved < left && now - start < Duration::from_secs(600) {
                now += Duration::from_millis(100);
                moved = (moved + (speed(own, channels) / 10.0) as u64).min(left);
                if let Some((at, step)) = pending {
                    if now < at { continue; }
                    let last = std::mem::replace(&mut before, (own, channels));
                    match step {
                        Step::Back | Step::Wake => (own, channels) = last,
                        Step::Connect { .. } if self.refuse => {
                            allowed.refused(now, false);
                            seats.clear();
                        }
                        Step::Connect { connections, channels: each } => {
                            channels = if own == 0 { 0 } else { channels } + connections * each;
                            own += connections;
                        }
                        Step::Widen(each) => channels = own.max(1) * each,
                    }
                    growth.complete(now);
                    pending = None;
                }
                let facts = Facts { now, moved, left: left - moved, up: self.up, places: self.places, own, most: self.most, resting: false, channels, trip: self.trip };
                if let Some((step, new)) = growth.next(&facts, &allowed) {
                    logins.extend(std::iter::repeat_n(now - start, new.len()));
                    if let Step::Connect { connections, .. } = step { assert_eq!(new.len(), connections, "nobody else is here"); }
                    seats.extend(new);
                    pending = Some((now + self.trip * 10, step));
                }
            }
            assert!(moved == left, "the copy does not end");
            for (at, login) in logins.iter().enumerate() {
                let within = logins[at..].iter().filter(|other| **other - *login <= LOGINS_WITHIN).count();
                assert!(within <= LOGINS, "{within} logins within half a minute");
            }
            (own, channels, logins)
        }
    }

    #[test]
    fn small_work_opens_nothing_and_large_work_starts_at_once() {
        let (own, _, _) = Run::default().copy(3 * MB, |_, _| 1e6);
        assert_eq!(own, 0);
        let (own, _, logins) = Run::default().copy(20 * MB, |_, _| 30e6);
        assert_eq!(own, 1);
        assert!(logins[0] <= Duration::from_millis(100), "{logins:?}");
    }

    #[test]
    fn connections_are_added_while_each_step_makes_it_faster() {
        // Every connection brings 10 MB/s, up to 100 MB/s together.
        let (own, _, _) = Run::default().copy(8000 * MB, |own, _| (own.max(1) as f64 * 10e6).min(100e6));
        assert_eq!(own, 8);
        // One connection already fills the line.
        let (own, _, _) = Run::default().copy(8000 * MB, |_, _| 100e6);
        assert!(own <= 4, "{own}");
    }

    #[test]
    fn a_far_server_with_a_fixed_window_gets_several_channels_for_uploads() {
        let run = Run { up: true, trip: Duration::from_millis(150), most: 4, ..Run::default() };
        let (own, channels, _) = run.copy(8000 * MB, |own, channels| (channels.max(own) as f64 * 14e6).min(220e6));
        assert_eq!((own, channels), (4, 16));
        // Nearby the window is no limit, so there is nothing to gain.
        let run = Run { up: true, trip: Duration::from_millis(1), most: 4, ..Run::default() };
        let (own, channels, _) = run.copy(8000 * MB, |_, _| 110e6);
        assert!(own <= 4 && channels <= own, "{own} connections, {channels} channels");
    }

    #[test]
    fn what_makes_it_slower_is_taken_back() {
        // The disk of the server cannot stand more than two at once.
        let (own, channels, logins) = Run::default().copy(4000 * MB, |own, _| if own > 2 { 6e6 } else { 40e6 });
        assert_eq!((own, channels, logins.len()), (2, 2, 4));
        let run = Run { up: true, trip: Duration::from_millis(12), most: 2, ..Run::default() };
        let (own, channels, _) = run.copy(4000 * MB, |_, channels| if channels > 2 { 6e6 } else { 40e6 });
        assert_eq!((own, channels), (2, 2));
    }

    #[test]
    fn one_file_that_cannot_be_shared_gets_one_channel() {
        let run = Run { up: true, places: 1, ..Run::default() };
        let (own, channels, _) = run.copy(8000 * MB, |_, _| 40e6);
        assert_eq!((own, channels), (1, 1));
    }

    #[test]
    fn a_server_that_refuses_is_asked_three_times_at_most_and_gets_more_channels_instead() {
        let run = Run { refuse: true, ..Run::default() };
        let (own, channels, logins) = run.copy(8000 * MB, |_, channels| channels as f64 * 15e6);
        assert_eq!((own, channels), (0, CHANNELS));
        assert!(logins.len() <= 6, "{logins:?}");
    }

    #[test]
    fn a_refusal_is_not_forgotten_and_each_pause_is_longer() {
        let (mut logins, start) = (Logins::default(), Instant::now());
        let after = |minutes: u64| start + Duration::from_secs(minutes * 60);
        // Two that were tried together are refused.
        logins.refused(start, false);
        logins.refused(start, false);
        assert_eq!((logins.free(start, 8), logins.free(after(1), 8)), (0, LOGINS));
        logins.refused(after(1), false);
        assert_eq!((logins.free(after(5), 8), logins.free(after(6), 8)), (0, LOGINS));
        logins.refused(after(6), false);
        assert_eq!((logins.free(after(35), 8), logins.free(after(36), 8)), (0, LOGINS));
        logins.accepted();
        logins.refused(after(40), false);
        assert_eq!(logins.free(after(41), 8), LOGINS);
        // A wrong password does not become right by itself.
        logins.refused(after(41), true);
        assert_eq!(logins.free(after(12 * 60), 8), 0);
    }

    #[test]
    fn all_copies_to_one_address_count_together() {
        let (address, other) = ("192.0.2.1:22".parse().unwrap(), "192.0.2.1:2222".parse().unwrap());
        let (one, two, now) = (Logins::to(address), Logins::to(address), Instant::now());
        let first = one.begin(now, 2, 3);
        let second = two.begin(now, 2, 3);
        assert_eq!((first.len(), second.len(), one.free(now, 3)), (2, 1, 0));
        assert_eq!((two.free(now, 8), Logins::to(other).free(now, 8)), (1, LOGINS), "a firewall lets only so many in");
        // A connection that is closed makes room for another one, but not at once.
        drop(first);
        assert_eq!((two.free(now, 3), two.free(now + LOGINS_WITHIN * 2, 3)), (1, 2));
        drop(second);
        assert_eq!(one.begin(now + LOGINS_WITHIN * 2, 9, 9).len(), LOGINS);
    }

    #[test]
    fn what_rests_is_tried_again_before_anything_new_is_opened() {
        let (mut growth, logins, start) = (Growth::default(), Logins::default(), Instant::now());
        let facts = |tenths: u64| Facts {
            now: start + Duration::from_millis(100 * tenths), moved: tenths * MB, left: 900 * MB, up: false,
            places: usize::MAX, own: 1, most: 4, resting: true, channels: 1, trip: Duration::from_millis(1),
        };
        let step = (0..100).find_map(|tenths| growth.next(&facts(tenths), &logins));
        assert!(matches!(&step, Some((Step::Wake, seats)) if seats.is_empty()));
    }

    #[test]
    fn without_a_way_to_log_in_again_the_given_connection_gets_more_channels() {
        let run = Run { most: 0, ..Run::default() };
        let (own, channels, logins) = run.copy(2000 * MB, |_, channels| channels as f64 * 15e6);
        assert_eq!((own, channels, logins.len()), (0, CHANNELS, 0));
    }
}

//! How much data one channel keeps under way in one direction.
//!
//! Too little leaves a long line half empty, too much only makes the data wait in line.
//! So the amount follows how long a request takes: it grows while requests come back
//! almost as fast as the distance allows, and shrinks when they take seconds.
//!
//! Whoever finds no room waits in line and then gets it for one request, so that a small
//! file does not wait for the end of a large one.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use tokio::time::Instant;

use crate::client::lock;

/// A request that takes this much longer than two round trips makes the amount shrink.
const SLOW: Duration = Duration::from_millis(1000);

#[derive(Debug, Clone, Copy)]
pub(super) struct Bounds {
    pub first: usize,
    pub least: usize,
    pub most: usize,
    /// What a request may take beyond two round trips before the amount stops growing.
    pub quick: Duration,
}

struct State {
    window: usize,
    under_way: usize,
    /// How often there was no room for one more request.
    used_up: u64,
    /// All bytes that arrived so far.
    moved: u64,
    /// The quickest answers of this and the last quarter of a minute.
    quickest: [Option<Duration>; 2],
    since: Instant,
    /// Those that wait for room, in the order they came.
    line: VecDeque<Waiter>,
    tickets: u64,
}

struct Waiter {
    ticket: u64,
    len: usize,
    waker: Waker,
}

impl State {
    fn fits(&self, len: usize) -> bool { self.under_way == 0 || self.under_way + len <= self.window }

    /// The first in line, if there is room for it.
    fn next(&self) -> Option<Waker> { self.line.front().filter(|first| self.fits(first.len)).map(|first| first.waker.clone()) }
}

pub(super) struct Flow {
    bounds: Bounds,
    state: Arc<Mutex<State>>,
}

/// Room for one request. It is given back when this is dropped, also by a copy that was
/// broken off.
pub(super) struct Room {
    state: Arc<Mutex<State>>,
    len: usize,
    since: Instant,
    /// How often the amount had been used up before.
    used_up: u64,
    /// What had arrived before.
    moved: u64,
}

impl Drop for Room {
    fn drop(&mut self) {
        let next = {
            let mut state = lock(&self.state);
            state.under_way = state.under_way.saturating_sub(self.len);
            state.next()
        };
        if let Some(waker) = next { waker.wake(); }
    }
}

/// The place of one copy in the line, as long as it waits.
pub(super) struct Turn {
    state: Arc<Mutex<State>>,
    ticket: Option<u64>,
    /// Only the first request of a copy may go past the line. On a slow one, where a large
    /// copy often has nothing under way for a moment, the others would never have a turn.
    begun: bool,
}

impl Turn {
    /// It has nothing to ask for now, so the others need not wait for it.
    pub fn leave(&mut self) {
        let Some(ticket) = self.ticket.take() else { return };
        let next = {
            let mut state = lock(&self.state);
            state.line.retain(|waiter| waiter.ticket != ticket);
            state.next()
        };
        if let Some(waker) = next { waker.wake(); }
    }
}

impl Drop for Turn {
    fn drop(&mut self) { self.leave(); }
}

impl Flow {
    /// The most that can be under way.
    #[cfg(test)]
    pub fn widest(&self) -> usize { self.bounds.most }

    pub fn new(bounds: Bounds) -> Self {
        Self {
            bounds,
            state: Arc::new(Mutex::new(State {
                window: bounds.first.clamp(bounds.least, bounds.most),
                under_way: 0,
                used_up: 0,
                moved: 0,
                quickest: [None; 2],
                since: Instant::now(),
                line: VecDeque::new(),
                tickets: 0,
            })),
        }
    }

    pub fn turn(&self) -> Turn { Turn { state: self.state.clone(), ticket: None, begun: false } }

    /// Room for `len` bytes. A copy that begins with `nothing_yet` under way gets it without waiting.
    pub fn poll_take(&self, turn: &mut Turn, len: usize, nothing_yet: bool, cx: &mut Context<'_>) -> Poll<Room> {
        let mut state = lock(&self.state);
        let first = state.line.front().is_none_or(|first| turn.ticket == Some(first.ticket));
        if !(nothing_yet && !turn.begun || first && state.fits(len)) {
            let waker = cx.waker().clone();
            match state.line.iter_mut().find(|waiter| turn.ticket == Some(waiter.ticket)) {
                Some(waiter) => (waiter.len, waiter.waker) = (len, waker),
                None => {
                    state.tickets += 1;
                    let ticket = state.tickets;
                    state.line.push_back(Waiter { ticket, len, waker });
                    turn.ticket = Some(ticket);
                }
            }
            return Poll::Pending;
        }
        if let Some(ticket) = turn.ticket.take() { state.line.retain(|waiter| waiter.ticket != ticket); }
        turn.begun = true;
        state.under_way += len;
        let used_up = state.used_up;
        if state.under_way + len > state.window || !state.line.is_empty() { state.used_up += 1; }
        let (moved, next) = (state.moved, state.next());
        drop(state);
        if let Some(waker) = next { waker.wake(); }
        Poll::Ready(Room { state: self.state.clone(), len, since: Instant::now(), used_up, moved })
    }

    pub async fn take(&self, len: usize) -> Room {
        let mut turn = self.turn();
        std::future::poll_fn(|cx| self.poll_take(&mut turn, len, false, cx)).await
    }

    /// The request brought its bytes. `round_trip` is the shortest one known.
    pub fn done(&self, room: Room, round_trip: Option<Duration>) {
        let mut state = lock(&self.state);
        state.moved += room.len as u64;
        let took = room.since.elapsed();
        if state.since.elapsed() > Duration::from_secs(15) {
            state.quickest = [None, state.quickest[0]];
            state.since = Instant::now();
        }
        state.quickest[0] = Some(state.quickest[0].map_or(took, |quickest| quickest.min(took)));
        let quickest = state.quickest.iter().flatten().min().copied().unwrap_or(took);
        let distance = 2 * round_trip.map_or(quickest, |trip| trip.min(quickest));
        // One request's worth more or less for each: a whole round trip doubles the amount.
        // If the amount was used up since this one was asked for, its size decided the speed.
        // Answers come in bunches, and only the last request after a bunch uses it up.
        if state.used_up > room.used_up && took < distance + self.bounds.quick {
            state.window = (state.window + room.len).min(self.bounds.most);
        } else if took > distance + SLOW {
            // The answers that tell of it were asked for long ago, so there are many of them. The
            // amount that keeps the line busy stays: what arrived meanwhile shows how fast it is.
            let speed = (state.moved - room.moved) as f64 / took.as_secs_f64();
            let busy = (speed * (distance + self.bounds.quick).as_secs_f64()) as usize;
            state.window = state.window.min(state.window.saturating_sub(room.len).max(busy).max(self.bounds.least));
        }
        // The room takes the lock itself when it goes.
        drop(state);
    }

    pub fn window(&self) -> usize { lock(&self.state).window }
    pub fn under_way(&self) -> usize { lock(&self.state).under_way }
    pub fn moved(&self) -> u64 { lock(&self.state).moved }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: usize = 1024 * 1024;
    const BOUNDS: Bounds = Bounds { first: MB, least: 128 * 1024, most: 16 * MB, quick: Duration::from_millis(100) };

    /// A line that needs `trip` for a question and its answer and carries `rate` bytes per second.
    async fn run_line(flow: &Arc<Flow>, trip: Duration, rate: f64, chunk: usize, for_long: Duration) -> f64 {
        let started = Instant::now();
        let mut free_at = Instant::now();
        let (mut out, mut turn) = (VecDeque::new(), flow.turn());
        let before = flow.moved();
        while started.elapsed() < for_long {
            while let Poll::Ready(room) = std::future::poll_fn(|cx| Poll::Ready(flow.poll_take(&mut turn, chunk, false, cx))).await {
                free_at = free_at.max(Instant::now()) + Duration::from_secs_f64(chunk as f64 / rate);
                out.push_back((room, free_at + trip));
            }
            let (room, at) = out.pop_front().expect("something is under way");
            tokio::time::sleep_until(at).await;
            flow.done(room, Some(trip));
        }
        drop(out);
        (flow.moved() - before) as f64 / started.elapsed().as_secs_f64()
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_line_is_filled_and_a_slow_one_is_not_flooded() {
        for (trip_ms, rate, chunk) in [(50, 100e6, 255 * 1024), (150, 60e6, 255 * 1024), (1, 110e6, 255 * 1024), (300, 1e6, 32 * 1024)] {
            let flow = Arc::new(Flow::new(BOUNDS));
            run_line(&flow, Duration::from_millis(trip_ms), rate, chunk, Duration::from_secs(5)).await;
            let speed = run_line(&flow, Duration::from_millis(trip_ms), rate, chunk, Duration::from_secs(5)).await;
            assert!(speed > 0.9 * rate, "{trip_ms} ms, {rate}: only {speed}");
            let waits = flow.window() as f64 / rate;
            assert!(waits < 1.2 + 2.0 * trip_ms as f64 / 1000.0, "{trip_ms} ms, {rate}: {waits} s in line");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn answers_that_come_together_double_the_amount_too() {
        let flow = Flow::new(BOUNDS);
        let trip = Duration::from_millis(50);
        let mut turn = flow.turn();
        for round in 1..=4 {
            let mut out = Vec::new();
            while let Poll::Ready(room) = std::future::poll_fn(|cx| Poll::Ready(flow.poll_take(&mut turn, 32 * 1024, false, cx))).await { out.push(room); }
            tokio::time::sleep(trip).await;
            for room in out { flow.done(room, Some(trip)); }
            // The last request has nothing after it that could not go out.
            assert!(flow.window() >= (MB << round) * 9 / 10, "round {round}: {}", flow.window());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_amount_follows_when_the_line_gets_slow() {
        let flow = Arc::new(Flow::new(BOUNDS));
        run_line(&flow, Duration::from_millis(20), 100e6, 255 * 1024, Duration::from_secs(5)).await;
        assert!(flow.window() > 4 * MB);
        run_line(&flow, Duration::from_millis(20), 0.5e6, 32 * 1024, Duration::from_secs(60)).await;
        assert!(flow.window() < MB, "{}", flow.window());
    }

    #[tokio::test]
    async fn a_new_file_starts_although_a_large_one_uses_everything() {
        let flow = Flow::new(Bounds { first: MB, least: MB, most: MB, quick: Duration::ZERO });
        let all = flow.take(MB).await;
        let (large, small) = std::future::poll_fn(|cx| {
            let (mut one, mut other) = (flow.turn(), flow.turn());
            Poll::Ready((flow.poll_take(&mut one, 1000, false, cx).is_ready(), flow.poll_take(&mut other, 1000, true, cx)))
        }).await;
        assert!(!large);
        let Poll::Ready(small) = small else { panic!("the small file has to wait") };
        drop((small, all));
        assert_eq!(flow.under_way(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn everybody_has_a_turn_beside_a_copy_that_takes_all_it_can_get() {
        const CHUNK: usize = 255 * 1024;
        let flow = Arc::new(Flow::new(BOUNDS));
        let greedy = flow.clone();
        let large = tokio::spawn(async move { run_line(&greedy, Duration::from_millis(50), 20e6, CHUNK, Duration::from_secs(20)).await });
        tokio::time::sleep(Duration::from_secs(5)).await;
        // One gives up while it waits; that must not stop the others.
        let given_up = tokio::time::timeout(Duration::from_micros(1), flow.take(MB)).await;
        assert!(given_up.is_err());
        let begun = Instant::now();
        let mut small: Vec<_> = (0..20).map(|_| { let flow = flow.clone(); tokio::spawn(async move { drop(flow.take(100_000).await); }) }).collect();
        for one in small.drain(..) { one.await.expect("room"); }
        assert!(begun.elapsed() < Duration::from_secs(2), "{:?}", begun.elapsed());
        let speed = large.await.expect("the large one");
        assert!(speed > 0.85 * 20e6, "it goes on: {speed}");
        assert!(lock(&flow.state).line.is_empty());
    }

    #[tokio::test]
    async fn a_large_copy_passes_the_line_only_once() {
        // On a slow line little fits at a time.
        let flow = Flow::new(Bounds { first: MB / 2, least: MB / 2, most: MB / 2, quick: Duration::ZERO });
        let mut large = flow.turn();
        let room = std::future::poll_fn(|cx| flow.poll_take(&mut large, MB / 4, true, cx)).await;
        let small = flow.take(MB * 2 / 5);
        tokio::pin!(small);
        assert!(std::future::poll_fn(|cx| Poll::Ready(std::future::Future::poll(small.as_mut(), cx).is_pending())).await);
        // Its only request was answered, and it is the first to ask again.
        drop(room);
        assert!(std::future::poll_fn(|cx| Poll::Ready(flow.poll_take(&mut large, MB / 4, true, cx).is_pending())).await);
        tokio::time::timeout(Duration::from_secs(5), small).await.expect("its turn");
    }

    #[tokio::test]
    async fn a_copy_that_is_broken_off_leaves_no_room_taken() {
        let flow = Flow::new(Bounds { first: MB, least: MB, most: MB, quick: Duration::ZERO });
        for _ in 0..10 {
            let copy = async {
                let _room = flow.take(MB).await;
                std::future::pending::<()>().await;
            };
            assert!(tokio::time::timeout(Duration::from_millis(1), copy).await.is_err());
        }
        assert_eq!(flow.under_way(), 0);
        // Whoever waits hears of it.
        let first = flow.take(MB).await;
        let second = flow.take(MB);
        tokio::pin!(second);
        assert!(std::future::poll_fn(|cx| Poll::Ready(std::future::Future::poll(second.as_mut(), cx).is_pending())).await);
        drop(first);
        tokio::time::timeout(Duration::from_secs(5), second).await.expect("room for the next one");
    }
}

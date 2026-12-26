//! The logins to one server: who may use which, how many there may be, and what
//! idle ones do to stay alive.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::connection::Connection;
use crate::error::{FtpError, Result};
use crate::server::{FtpOptions, Limits, Server};

/// A connection that was silent for longer is asked whether it still works
/// before something depends on it.
const RESTED: Duration = Duration::from_secs(15);
const RESTED_ANSWER: Duration = Duration::from_secs(5);
/// After so many short commands in a row it is the turn of a waiting transfer.
const COMMANDS_IN_A_ROW: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Listings and other short things that somebody looks at right now.
    Command = 0,
    Transfer = 1,
    /// One more connection for a file that is on its way already.
    Extra = 2,
}

type Waiting = VecDeque<oneshot::Sender<Result<Lease>>>;

struct State {
    /// The one that was used last is at the end.
    idle: Vec<Connection>,
    /// All logins that work, idle or not.
    open: usize,
    /// Logins on their way.
    opening: usize,
    /// How many are used for files.
    transfers: usize,
    /// So many are wanted at most.
    most: usize,
    /// So many the server allows, as far as we know.
    limit: usize,
    /// When it refused one more.
    crowded: Option<Instant>,
    /// The password is not accepted any more. It is not tried again: some
    /// servers lock an account after a few wrong ones.
    refused: Option<FtpError>,
    /// When it was accepted the last time.
    accepted: Instant,
    waiting: [Waiting; 3],
    commands_in_a_row: usize,
    closed: bool,
}

pub(crate) struct Pool {
    pub server: Arc<Server>,
    state: Mutex<State>,
    runtime: Handle,
}

/// The right to use one connection. It goes back when this is dropped, wherever
/// the work on it was at that moment.
pub(crate) struct Lease {
    pool: Arc<Pool>,
    connection: Option<Connection>,
    class: Class,
}

/// One connection is kept for commands, so that folders open while files are copied.
fn transfer_limit(limit: usize) -> usize { if limit > 2 { limit - 1 } else { limit } }

fn closed() -> FtpError { FtpError::ConnectionLost("it was closed on this side".into()) }

impl State {
    fn transfer_limit(&self) -> usize { transfer_limit(self.limit) }

    /// How many logins there could be if one more is tried; `None`: that is of no use.
    fn may_open(&self, pause: Duration) -> Option<usize> {
        let there = self.open + self.opening;
        if self.refused.is_some() || there >= self.most { return None; }
        if there < self.limit { return Some(self.limit); }
        // Perhaps somebody else has left. If one gets in, others may too.
        (self.opening == 0 && self.crowded.is_none_or(|since| since.elapsed() >= pause)).then_some(self.most)
    }

    /// An idle connection for the next one who waits.
    fn next(&mut self, server: &Server) -> Option<(oneshot::Sender<Result<Lease>>, Connection, Class)> {
        for queue in &mut self.waiting { queue.retain(|answer| !answer.is_closed()); }
        let patient = self.commands_in_a_row >= COMMANDS_IN_A_ROW && !self.waiting[Class::Transfer as usize].is_empty();
        let order = if patient { [Class::Transfer, Class::Command, Class::Extra] } else { [Class::Command, Class::Transfer, Class::Extra] };
        for class in order {
            let allowed = class == Class::Command || self.transfers < self.transfer_limit();
            if self.waiting[class as usize].is_empty() || !allowed { continue; }
            let connection = self.idle_connection(server)?;
            let answer = self.waiting[class as usize].pop_front()?;
            if class == Class::Command { self.commands_in_a_row += 1; } else {
                self.commands_in_a_row = 0;
                self.transfers += 1;
            }
            return Some((answer, connection, class));
        }
        None
    }

    fn idle_connection(&mut self, server: &Server) -> Option<Connection> {
        while let Some(mut connection) = self.idle.pop() {
            let outdated = server.learned().old_tls && connection.is_tls13();
            if !outdated && connection.is_alive() { return Some(connection); }
            self.open -= 1;
        }
        None
    }

    /// How many more connections would be of use at the moment, if so many are possible.
    fn missing(&self, limit: usize) -> usize {
        let room = transfer_limit(limit).saturating_sub(self.transfers);
        let [commands, transfers, extra] = &self.waiting;
        commands.len() + (transfers.len() + extra.len()).min(room)
    }

    fn fail_all(&mut self, error: &FtpError) {
        for answer in self.waiting.iter_mut().flat_map(|queue| queue.drain(..)) { let _ = answer.send(Err(error.again())); }
    }
}

impl Pool {
    pub async fn connect(options: FtpOptions, limits: Limits) -> Result<Arc<Self>> {
        let server = Arc::new(Server::new(options, limits)?);
        let first = match Connection::open(&server, true).await {
            // It lost some of the commands that came together. Now it gets one after the other.
            Err(FtpError::Timeout(_)) if server.learned().single => Connection::open(&server, true).await?,
            first => first?,
        };
        let most = server.options.connections.max(1);
        let state = State {
            idle: vec![first], open: 1, opening: 0, transfers: 0, most, limit: most, crowded: None, refused: None, accepted: Instant::now(),
            waiting: Default::default(), commands_in_a_row: 0, closed: false,
        };
        let pool = Arc::new(Self { server, state: Mutex::new(state), runtime: Handle::current() });
        pool.runtime.spawn(look_after(Arc::downgrade(&pool)));
        Ok(pool)
    }

    fn lock(&self) -> MutexGuard<'_, State> { self.state.lock().unwrap_or_else(PoisonError::into_inner) }

    fn may_open(&self, state: &State) -> Option<usize> { state.may_open(self.server.limits.crowded) }

    /// Waits for a connection, however long others need theirs.
    pub async fn lease(self: &Arc<Self>, class: Class) -> Result<Lease> {
        loop {
            let (answer, lease) = oneshot::channel();
            {
                let mut state = self.lock();
                if state.closed { return Err(closed()); }
                state.waiting[class as usize].push_back(answer);
            }
            self.serve();
            let mut lease = lease.await.unwrap_or_else(|_| Err(closed()))?;
            if lease.connection().heard.elapsed() < RESTED || lease.connection().noop(RESTED_ANSWER).await { return Ok(lease); }
            // A dead line without a sign of it: the others that were silent as long are probably dead too.
            drop(lease);
            let mut state = self.lock();
            let before = state.idle.len();
            state.idle.retain(|connection| connection.heard.elapsed() < RESTED);
            state.open -= before - state.idle.len();
        }
    }

    /// One more connection for a transfer, if there is one nobody else waits for.
    pub async fn extra(self: &Arc<Self>) -> Option<Lease> {
        {
            let state = self.lock();
            let [commands, transfers, extra] = &state.waiting;
            let full = state.transfers + extra.len() >= state.transfer_limit();
            let nothing = state.idle.len() <= extra.len() && self.may_open(&state).is_none();
            if full || nothing || !commands.is_empty() || !transfers.is_empty() { return None; }
        }
        self.lease(Class::Extra).await.ok()
    }

    /// Somebody waits for a connection, and a transfer that has `mine` of them could help out.
    pub fn others_wait(&self, mine: usize) -> bool {
        let state = self.lock();
        let nothing = state.idle.is_empty() && state.opening == 0 && self.may_open(&state).is_none();
        let [commands, transfers, _] = &state.waiting;
        let waits = |queue: &Waiting| queue.iter().any(|answer| !answer.is_closed());
        (nothing && waits(commands)) || (mine > 1 && (nothing || state.transfers >= state.transfer_limit()) && waits(transfers))
    }

    /// Gives idle connections to those who wait and opens more if they are not enough.
    fn serve(self: &Arc<Self>) {
        loop {
            let (answer, lease) = {
                let mut state = self.lock();
                let Some((answer, connection, class)) = state.next(&self.server) else { return self.open_more(&mut state) };
                (answer, Lease { pool: self.clone(), connection: Some(connection), class })
            };
            // Whoever does not wait any more lets go of the lease here, and the connection comes back.
            let _ = answer.send(Ok(lease));
        }
    }

    fn open_more(self: &Arc<Self>, state: &mut State) {
        if let (Some(refused), 0) = (state.refused.as_ref().map(FtpError::again), state.open + state.opening) { return state.fail_all(&refused); }
        // The password may have been changed meanwhile. One login shows that; several wrong
        // ones at the same moment could lock the account or shut out this address.
        let together = if state.accepted.elapsed() < self.server.limits.spare { usize::MAX } else { 1 };
        while self.may_open(state).is_some_and(|limit| state.opening < state.missing(limit).min(together)) {
            state.opening += 1;
            let (server, pool, alone) = (self.server.clone(), Arc::downgrade(self), state.open == 0);
            self.runtime.spawn(async move {
                let result = Connection::open(&server, alone).await;
                if let Some(pool) = pool.upgrade() { pool.opened(result); }
            });
        }
    }

    fn opened(self: &Arc<Self>, result: Result<Connection>) {
        {
            let mut state = self.lock();
            state.opening -= 1;
            match result {
                Ok(connection) if !state.closed => {
                    state.open += 1;
                    state.accepted = Instant::now();
                    // More than was possible before: perhaps others are let in too.
                    if state.open > state.limit { (state.limit, state.crowded) = (state.most, None); }
                    state.idle.push(connection);
                }
                Ok(mut connection) => connection.close_now(),
                Err(error) => {
                    if matches!(error, FtpError::LoginRefused(_)) { state.refused = Some(error.again()); }
                    let others = state.open + state.opening;
                    if others > 0 {
                        // The work goes on with these.
                        (state.limit, state.crowded) = (state.limit.min(others), Some(Instant::now()));
                        state.waiting[Class::Extra as usize].clear();
                    } else {
                        (state.limit, state.crowded) = (state.most, None);
                        state.fail_all(&error);
                    }
                }
            }
        }
        self.serve();
    }

    /// A lease has ended; `None`: its connection does not exist any more.
    fn back(self: &Arc<Self>, connection: Option<Connection>, class: Class) {
        {
            let mut state = self.lock();
            if class != Class::Command { state.transfers -= 1; }
            match connection {
                Some(mut connection) if !state.closed => {
                    connection.used = Instant::now();
                    // After one file often comes another.
                    if class != Class::Command { connection.ask_ahead(); }
                    state.idle.push(connection);
                }
                other => {
                    state.open -= 1;
                    if let Some(mut connection) = other { connection.close_now(); }
                }
            }
        }
        self.serve();
    }

    /// Lets idle connections say something, and closes the ones that are not needed any more.
    fn look_around(self: &Arc<Self>) {
        let limits = self.server.limits;
        let (mut quiet, mut spare) = (Vec::new(), Vec::new());
        {
            let mut state = self.lock();
            let mut at = 0;
            while at < state.idle.len() {
                let several = state.idle.len() > 1;
                let connection = &mut state.idle[at];
                if !connection.is_alive() {
                    state.idle.remove(at);
                    state.open -= 1;
                } else if several && connection.used.elapsed() >= limits.spare {
                    spare.push(state.idle.remove(at));
                    state.open -= 1;
                } else if connection.heard.elapsed() >= limits.keep_alive {
                    quiet.push(state.idle.remove(at));
                } else {
                    at += 1;
                }
            }
        }
        for connection in spare { self.runtime.spawn(connection.close(limits.settle)); }
        for mut connection in quiet {
            let pool = Arc::downgrade(self);
            self.runtime.spawn(async move {
                let answered = connection.noop(limits.reply / 3).await;
                if let Some(pool) = pool.upgrade() { pool.answered(connection, answered); }
            });
        }
        // A server that was full may let more in by now.
        self.serve();
    }

    fn answered(self: &Arc<Self>, connection: Connection, answered: bool) {
        {
            let mut state = self.lock();
            if answered && !state.closed {
                state.idle.push(connection);
                state.idle.sort_by_key(|connection| connection.used);
            } else {
                state.open -= 1;
            }
        }
        self.serve();
    }

    /// Takes leave of the server. Nothing new begins after this.
    pub async fn close(&self) {
        let idle = {
            let mut state = self.lock();
            state.closed = true;
            for queue in &mut state.waiting { queue.clear(); }
            state.open -= state.idle.len();
            std::mem::take(&mut state.idle)
        };
        let limit = self.server.limits.settle;
        futures_util::future::join_all(idle.into_iter().map(|connection| connection.close(limit))).await;
    }

    #[cfg(test)]
    pub fn counts(&self) -> (usize, usize) {
        let state = self.lock();
        (state.open, state.idle.len())
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        for connection in &mut self.state.get_mut().unwrap_or_else(PoisonError::into_inner).idle { connection.close_now(); }
    }
}

/// Lives as long as the pool does.
async fn look_after(pool: Weak<Pool>) {
    while let Some(pause) = pool.upgrade().map(|pool| pool.server.limits.keep_alive / 9) {
        tokio::time::sleep(pause).await;
        if let Some(pool) = pool.upgrade() { pool.look_around(); }
    }
}

impl Lease {
    pub fn connection(&mut self) -> &mut Connection { self.connection.as_mut().expect("only the end of the lease takes it") }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else { return };
        if connection.is_quiet() { return self.pool.back(Some(connection), self.class); }
        if connection.is_broken() { return self.pool.back(None, self.class); }
        // Something was broken off in the middle.
        let settling = Settling { pool: self.pool.clone(), connection: Some(connection), class: self.class };
        self.pool.runtime.spawn(settling.run());
    }
}

/// A connection that comes to rest before it goes back. Also when this is
/// dropped, the pool knows what became of it.
struct Settling {
    pool: Arc<Pool>,
    connection: Option<Connection>,
    class: Class,
}

impl Settling {
    async fn run(mut self) {
        if let Some(connection) = &mut self.connection { connection.settle().await; }
    }
}

impl Drop for Settling {
    fn drop(&mut self) {
        self.pool.back(self.connection.take().filter(|connection| connection.is_quiet()), self.class);
    }
}

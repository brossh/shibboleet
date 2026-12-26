//! Going from folder to folder. Every listing of the server has a number, so a
//! slow one never replaces a newer one. What changes in the folder on screen is
//! read again quietly: the person keeps the selection, the place in the list,
//! and the folder that is just being opened.

use crate::i18n::tr;
use super::background::Progress;
use super::cache::{concerns, FRESH};
use super::*;
use futures::StreamExt;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// The shortest time between two quiet looks at one folder.
const PAUSE: Duration = Duration::from_secs(1);

/// When a folder was read last, and how long that took.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Look {
    ended: Option<Instant>,
    took: Duration,
}

impl Look {
    fn since(began: Instant) -> Self { Self { ended: Some(Instant::now()), took: began.elapsed() } }

    /// How long the next quiet one has to wait. A slow folder is not read all the time.
    fn rest(self) -> Duration {
        let pause = (self.took * 2).clamp(PAUSE, PAUSE * 30);
        self.ended.map_or(Duration::ZERO, |ended| pause.saturating_sub(ended.elapsed()))
    }
}

#[derive(Default)]
pub(super) struct Travel {
    /// While a folder of the server is being opened: what "Back" and "Forward" led to before.
    before: Option<(Vec<String>, Vec<String>)>,
    /// The folder the local list belongs to; the pane may be on the way to another one.
    pub local_from: Option<PathBuf>,
    /// Counts the readings of local folders. Only the last one is wanted.
    reading: u64,
    reading_since: Option<Instant>,
    /// The error under the local folder goes away with the next good reading.
    error_passes: bool,
}

impl Shared {
    /// Nobody waits for the listing under way any more.
    fn leave_listing(&mut self) {
        if let Some(token) = self.stop.take() { token.cancel(); }
        if let Some(token) = self.quiet.take() {
            token.cancel();
            // It was to find out what has changed in the folder on screen, which may stay there.
            self.stale = true;
        }
        self.listing += 1;
        self.loading = false;
    }

    fn begin_listing(&mut self) -> (u64, CancellationToken) {
        self.leave_listing();
        let stop = CancellationToken::new();
        self.stop = Some(stop.clone());
        self.loading = true;
        (self.listing, stop)
    }

    /// A folder is being opened, not only read again.
    fn opens(&self) -> bool { self.loading && self.client.is_some() && self.opening == Some(self.listing) }

    /// The list on screen is up to date as far as is known here.
    pub(super) fn settled(&self) -> bool { self.client.is_some() && !self.loading && !self.stale && self.quiet.is_none() }

    /// Something is different at `path` now, so lists from before are out of date.
    pub(super) fn touch(&mut self, path: &str) {
        self.cache.forget(path);
        self.stale |= concerns(path, &self.remote_dir);
        // The server may have been asked for a list before this change.
        if self.loading || self.quiet.is_some() { self.changes.push((Instant::now(), path.to_owned())); }
    }

    /// The person waits to see a change that was just made: no pause before the next look.
    pub(super) fn look_now(&mut self) { (self.look, self.local_look) = Default::default(); }

    /// The person has changed something in the folder of this computer.
    pub(super) fn changed_here(&mut self) {
        self.local_stale = true;
        self.look_now();
    }

    /// Put a list on screen that the server was asked for at `began`. Lists
    /// nobody needs any more are handed back, to be dropped without the lock.
    pub(super) fn show(&mut self, dir: String, list: Arc<Vec<RemoteEntry>>, began: Instant, keep: bool) -> Vec<Arc<Vec<RemoteEntry>>> {
        let late = self.changes.iter().any(|(at, path)| *at >= began && concerns(path, &dir));
        let mut old = if keep && !late { self.cache.keep(&dir, list.clone()) } else { Vec::new() };
        self.changes.clear();
        self.stale = late;
        self.look = Look::since(began);
        if self.opening == Some(self.listing) { self.opening = None; }
        old.push(std::mem::replace(&mut self.remote, list));
        self.remote_dir = dir;
        old
    }
}

type Listed = Result<(String, Arc<Vec<RemoteEntry>>), String>;

/// Ask the server for a folder, or for the home folder if none is named. None
/// if nobody waits for the answer any more.
async fn look(client: &RemoteFilesystem, dir: Option<String>, shared: &Mutex<Shared>, stop: &CancellationToken) -> Option<Listed> {
    let ask = async {
        #[cfg(test)]
        {
            let slowness = { let mut s = lock(shared); s.looks += 1; s.slowness };
            tokio::time::sleep(slowness).await;
        }
        let dir = match dir {
            Some(dir) => dir,
            None => client.canonicalize(".").await.map_err(|e| e.to_string())?,
        };
        let list = client.list_dir(&dir).await.map_err(|e| e.to_string())?;
        // Nothing has to be worked out again for a folder that is as it was.
        let now = { let s = lock(shared); (s.remote_dir == dir).then(|| s.remote.clone()) };
        let list = now.filter(|now| **now == list).unwrap_or_else(|| Arc::new(list));
        Ok((dir, list))
    };
    tokio::select! { biased; _ = stop.cancelled() => None, listed = ask => Some(listed) }
}

/// What a command changes on the server.
fn changed_paths(command: &Command) -> Vec<String> {
    match command {
        Command::SftpRename { from_path, to_path, .. } => vec![from_path.clone(), to_path.clone()],
        Command::SftpCopy { to_path, .. } => vec![to_path.clone()],
        Command::SftpCreateLink { link_path, .. } => vec![link_path.clone()],
        Command::SftpRemoveFile { path, .. } | Command::SftpRemoveDir { path, .. } => vec![path.clone()],
        // Anything may have changed.
        _ => vec!["/".into()],
    }
}

/// Whether something new at `path` belongs into the list of the local folder `dir`.
fn concerns_local(path: &Path, dir: &Path) -> bool {
    let parts = |path: &Path| -> Vec<String> {
        path.components().map(|part| { let part = part.as_os_str().to_string_lossy(); if cfg!(windows) { part.to_lowercase() } else { part.into_owned() } }).collect()
    };
    let (path, dir) = (parts(path), parts(dir));
    dir.starts_with(&path) || path.split_last().is_some_and(|(_, parent)| parent == dir)
}

impl SftpTab {
    /// Do `op`, which changes `paths`, then list a folder and show it. `opens`
    /// tells that the person goes there.
    fn list<F, Fut>(&self, dir: Option<String>, opens: bool, paths: Vec<String>, op: F)
    where
        F: FnOnce(Arc<RemoteFilesystem>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send,
    {
        let (shared, ctx, core, keep) = (self.shared.clone(), self.ctx.clone(), self.core.clone(), self.cache_folders);
        let (client, number, stop) = {
            let mut s = lock(&shared);
            let Some(client) = s.client.clone() else { return; };
            for path in &paths { s.cache.forget(path); }
            let (number, stop) = s.begin_listing();
            if opens { s.opening = Some(number); }
            (client, number, stop)
        };
        self.rt.spawn(async move {
            let done = audit::observe(op(client.clone()).await, "sftp", "remote_op", file!(), line!());
            { let mut s = lock(&shared); for path in &paths { s.touch(path); } }
            let began = Instant::now();
            let listed = look(&client, dir, &shared, &stop).await.map(|listed| audit::observe(listed, "sftp", "remote_op", file!(), line!()));
            let mut old = Vec::new();
            {
                let mut s = lock(&shared);
                // A listing that was overtaken has nothing to say any more.
                if let Some(listed) = listed.filter(|_| s.listing == number) {
                    s.loading = false;
                    s.stop = None;
                    s.error = None;
                    match listed {
                        Ok((dir, list)) => old = s.show(dir, list, began, keep),
                        Err(error) => {
                            // Another folder that does not open says nothing about the one on screen.
                            if !opens { (s.stale, s.look) = (false, Look::since(began)); }
                            s.error = Some(error);
                        }
                    }
                }
                // A change that failed has to be known in any case. The next folder that opens
                // takes this line away, perhaps unread.
                if let Err(error) = done {
                    if s.listing != number { core.error(error.clone()); }
                    s.error = Some(error);
                }
            }
            drop(old);
            ctx.request_repaint();
        });
    }

    pub(super) fn remote_op<F, Fut>(&self, dir: Option<String>, op: F)
    where
        F: FnOnce(Arc<RemoteFilesystem>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send,
    {
        let dir = dir.unwrap_or_else(|| self.folder_of(Side::Remote));
        self.list(Some(dir), false, Vec::new(), op);
    }

    /// Change something on the server; `paths` are the files and folders it is
    /// about. The folder on screen is listed again, unless another one is being
    /// opened: that goes on, and the change is seen afterwards.
    pub(super) fn remote_change<F, Fut>(&self, paths: Vec<String>, op: F)
    where
        F: FnOnce(Arc<RemoteFilesystem>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send,
    {
        if lock(&self.shared).opens() { self.remote_work(paths, op); } else { self.list(Some(self.folder_of(Side::Remote)), false, paths, op); }
    }

    /// Change many things on the server beside everything else. The person can
    /// go on meanwhile, and the folder on screen is read again quietly.
    pub(super) fn remote_work<F, Fut>(&self, paths: Vec<String>, op: F)
    where
        F: FnOnce(Arc<RemoteFilesystem>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send,
    {
        let (shared, ctx, core) = (self.shared.clone(), self.ctx.clone(), self.core.clone());
        let client = {
            let mut s = lock(&shared);
            let Some(client) = s.client.clone() else { return; };
            s.error = None;
            client
        };
        self.rt.spawn(async move {
            let done = audit::observe(op(client).await, "sftp", "remote_op", file!(), line!());
            // The line under the list goes away with the next folder, and with the window.
            if let Err(error) = &done { core.error(error.clone()); }
            let mut s = lock(&shared);
            for path in &paths { s.touch(path); }
            s.look_now();
            if let Err(error) = done { s.error = Some(error); }
            drop(s);
            ctx.request_repaint();
        });
    }

    pub(super) fn core_remote_op(&self, command: Command) {
        // The core works with the ordinary login, so an administrator window acts through its own connection.
        let own = self.webdav || self.is_root();
        let core = self.core.clone();
        self.remote_change(changed_paths(&command), move |fs| async move {
            if own { return super::actions::direct(&fs, command).await; }
            let reply = audit::observe(core.execute(command).await, "sftp", "core_remote_op", file!(), line!())?;
            if let Some(detail) = reply.detail { core.info(detail); }
            Ok(())
        });
    }

    /// Move or copy what was cut or copied: many things at the same time, over the connection of this window.
    pub(super) fn paste_many(&mut self, clip: Clip, commands: Vec<Command>) {
        let (all, cut) = (commands.len(), clip.cut);
        // The disk of the server is what limits copies.
        let at_once = if cut { self.changes_at_once() } else { self.changes_at_once().min(8) };
        self.note(format!("{} {}…", if cut { tr("Moving") } else { tr("Copying") }, plural(all, "item")));
        let progress = self.show_work(Progress::new(if cut { tr("Moving") } else { tr("Copying") }, all as u64));
        let shared = self.shared.clone();
        self.remote_work(commands.iter().flat_map(changed_paths).collect(), move |fs| async move {
            let left: Mutex<Vec<(usize, Option<String>)>> = Mutex::default();
            let (fs, rest, progress) = (&fs, &left, &progress);
            futures::stream::iter(commands.into_iter().enumerate()).for_each_concurrent(at_once, |(at, command)| async move {
                let done = if progress.stopped() { Err(None) } else { super::actions::direct(fs, command).await.map_err(Some) };
                match done { Ok(()) => progress.add(1), Err(why) => lock(rest).push((at, why)) }
            }).await;
            let mut left = left.into_inner().unwrap_or_else(|e| e.into_inner());
            if left.is_empty() { return Ok(()); }
            left.sort_unstable();
            let why = left.iter().find_map(|(_, why)| why.clone()).unwrap_or_else(|| tr("It was stopped.").into());
            let text = tr!("{} of {} were not {}. {why}", group_digits(left.len() as u64), plural(all, "item"), if cut { tr("moved") } else { tr("copied") }, why);
            if cut {
                // What is still there can be pasted elsewhere, unless something else was cut meanwhile.
                let items = left.iter().map(|(at, _)| clip.items[*at].clone()).collect();
                lock(&shared).answers.push(Box::new(move |tab: &mut SftpTab| if tab.clip.is_none() { tab.clip = Some(Clip { items, ..clip }); }));
            }
            Err(text)
        });
    }

    /// Read the folder on screen again without a sign of it.
    fn refresh_quietly(&self) {
        let (shared, ctx, keep) = (self.shared.clone(), self.ctx.clone(), self.cache_folders);
        let stop = CancellationToken::new();
        let (client, dir, number) = {
            let mut s = lock(&shared);
            let Some(client) = s.client.clone() else { return; };
            s.quiet = Some(stop.clone());
            s.stale = false;
            (client, s.remote_dir.clone(), s.listing)
        };
        self.rt.spawn(async move {
            let began = Instant::now();
            let listed = look(&client, Some(dir), &shared, &stop).await;
            let mut old = Vec::new();
            {
                let mut s = lock(&shared);
                // Another folder was opened meanwhile.
                if s.listing != number { return; }
                s.quiet = None;
                match listed {
                    Some(Ok((dir, list))) => old = s.show(dir, list, began, keep),
                    Some(Err(error)) => (s.look, s.error) = (Look::since(began), Some(error)),
                    None => {}
                }
            }
            drop(old);
            ctx.request_repaint();
        });
    }

    /// Read again what has changed: soon, but not for every one of many files.
    pub(super) fn watch_folders(&mut self, ctx: &egui::Context) {
        self.arrive();
        let (remote, local) = {
            let s = lock(&self.shared);
            // The change is in the list that is under way, or it is noticed when that one is there.
            let remote = s.stale && !s.loading && s.quiet.is_none() && s.client.is_some();
            let local = s.local_stale && self.travel.reading_since.is_none();
            (remote.then(|| s.look.rest()), local.then(|| s.local_look.rest()))
        };
        match remote {
            Some(Duration::ZERO) => self.refresh_quietly(),
            Some(rest) => ctx.request_repaint_after(rest),
            None => {}
        }
        match local {
            Some(Duration::ZERO) => self.read_local(),
            Some(rest) => ctx.request_repaint_after(rest),
            None => {}
        }
    }

    /// The transfer of a file or folder to `path` on the server has ended.
    pub(super) fn uploaded(&mut self, path: &str) {
        let mut s = lock(&self.shared);
        if self.auto_refresh { s.touch(path); } else { s.cache.forget(path); }
    }

    pub(super) fn downloaded(&mut self, path: &Path) {
        if self.auto_refresh && concerns_local(path, &self.local_dir) { lock(&self.shared).local_stale = true; }
    }

    /// See whether the folder that was being opened is there. If it did not open, the history is as it was before.
    fn arrive(&mut self) {
        let opened = {
            let mut s = lock(&self.shared);
            if s.opens() { return; }
            s.opening.take().is_none()
        };
        let before = self.travel.before.take().filter(|_| !opened);
        if let Some(before) = before { (self.panes[1].back, self.panes[1].forward) = before; }
    }

    /// Give up the folder that is being opened. False if there is none.
    fn turn_back(&mut self) -> bool {
        let opens = {
            let mut s = lock(&self.shared);
            let opens = s.opens();
            if opens { s.leave_listing(); }
            opens
        };
        self.arrive();
        opens
    }

    /// Open a folder of the server, or the home folder. `step` writes the way into the history.
    fn travel_to(&mut self, dir: Option<String>, step: impl FnOnce(&mut Pane, String)) {
        self.turn_back();
        if !self.connected() { return; }
        let here = self.folder_of(Side::Remote);
        let pane = &mut self.panes[1];
        let before = (pane.back.clone(), pane.forward.clone());
        step(pane, here);
        pane.selected = None;
        if let Some(dir) = dir.as_ref().filter(|_| self.cache_folders) {
            let mut s = lock(&self.shared);
            if let Some((list, age)) = s.cache.get(dir) {
                s.leave_listing();
                s.changes.clear();
                (s.remote, s.remote_dir, s.error) = (list, dir.clone(), None);
                // It is shown at once, and looked at again behind that if it is not quite new.
                (s.stale, s.look) = (age > FRESH, Look::default());
                return;
            }
        }
        self.travel.before = Some(before);
        self.list(dir, true, Vec::new(), |_| async { Ok(()) });
    }

    pub(super) fn go_remote(&mut self, dir: String, history: bool) {
        self.travel_to(Some(dir), |pane, here| if history { pane.back.push(here); pane.forward.clear(); });
    }

    pub(super) fn go_local(&mut self, dir: PathBuf, history: bool) {
        if history {
            let here = self.folder_of(Side::Local);
            self.panes[0].back.push(here);
            self.panes[0].forward.clear();
        }
        self.local_dir = dir;
        self.panes[0].selected = None;
        self.refresh_local();
        self.display_changed();
    }

    pub(super) fn set_cache_folders(&mut self, on: bool) {
        self.cache_folders = on;
        if !on { lock(&self.shared).cache.clear(); }
    }

    pub(super) fn back(&mut self, side: Side) {
        // Whoever goes back while a folder is being opened wants to stay.
        if side == Side::Remote && self.turn_back() { return; }
        let Some(dir) = self.panes[side.index()].back.last().cloned() else { return; };
        let step = |pane: &mut Pane, here| { pane.back.pop(); pane.forward.push(here); };
        self.step(side, dir, step);
    }

    pub(super) fn forward(&mut self, side: Side) {
        if side == Side::Remote { self.turn_back(); }
        let Some(dir) = self.panes[side.index()].forward.last().cloned() else { return; };
        let step = |pane: &mut Pane, here| { pane.forward.pop(); pane.back.push(here); };
        self.step(side, dir, step);
    }

    fn step(&mut self, side: Side, dir: String, step: impl FnOnce(&mut Pane, String)) {
        match side {
            Side::Local => {
                let here = self.folder_of(Side::Local);
                step(&mut self.panes[0], here);
                self.go_local(PathBuf::from(dir), false);
            }
            Side::Remote => self.travel_to(Some(dir), step),
        }
    }

    pub(super) fn up(&mut self, side: Side) {
        match side {
            Side::Local => {
                if let Some(parent) = self.local_dir.parent().map(Path::to_path_buf) { self.go_local(parent, true); }
            }
            Side::Remote => {
                let dir = self.folder_of(Side::Remote);
                self.go_remote(parent_remote(&dir), true);
            }
        }
    }

    pub(super) fn home(&mut self, side: Side) {
        match side {
            Side::Local => self.go_local(platform::dirs::home().unwrap_or_else(|| PathBuf::from("/")), true),
            Side::Remote => self.travel_to(None, |pane, here| { pane.back.push(here); pane.forward.clear(); }),
        }
    }

    pub(super) fn refresh(&mut self, side: Side) {
        match side {
            Side::Local => self.refresh_local(),
            // The folder that is being opened comes fresh from the server anyway.
            Side::Remote => {
                let opens = lock(&self.shared).opens();
                if !opens { self.remote_op(None, |_| async { Ok(()) }); }
            }
        }
    }

    pub(super) fn stop_listing(&mut self) {
        {
            let mut s = lock(&self.shared);
            if !s.loading || s.client.is_none() { return; }
            s.leave_listing();
            s.error = Some(tr!("Listing stopped. Still showing {}.", s.remote_dir));
        }
        self.arrive();
        self.ctx.request_repaint();
    }

    pub(super) fn listing_stoppable(&self) -> bool {
        let s = lock(&self.shared);
        s.loading && s.client.is_some() && s.stop.is_some()
    }

    /// Read the folder of this computer again, because the person wants to see it.
    pub(super) fn refresh_local(&mut self) {
        let dir = self.folder_of(Side::Local);
        self.panes[0].path_input = dir.clone();
        self.panes[0].remember(&dir);
        self.travel.error_passes = true;
        self.read_local();
    }

    /// Change something on this computer, then read the folder again.
    pub(super) fn local_change(&mut self, op: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.elsewhere(op, |tab, done| {
            tab.travel.error_passes = done.is_ok();
            if let Err(error) = done { tab.local_error = Some(error); }
            tab.read_local();
        });
    }

    /// The old list stays on screen until the new one is there, however slow the drive is.
    pub(super) fn read_local(&mut self) {
        self.travel.reading += 1;
        self.travel.reading_since = Some(Instant::now());
        lock(&self.shared).local_stale = false;
        let (number, dir) = (self.travel.reading, self.local_dir.clone());
        let before = self.local.clone();
        let folder = dir.clone();
        self.elsewhere(
            move || {
                let began = Instant::now();
                let list = audit::observe(list_local(&folder), "sftp", "refresh_local", file!(), line!());
                (list.map(|list| if *before == list { before } else { Arc::new(list) }), began)
            },
            move |tab, (list, began)| {
                // The person went on to another folder meanwhile.
                if number != tab.travel.reading { return; }
                tab.travel.reading_since = None;
                lock(&tab.shared).local_look = Look::since(began);
                match list {
                    Ok(list) => {
                        tab.local = list;
                        if tab.travel.error_passes { tab.local_error = None; }
                    }
                    Err(error) => {
                        // The rows of the folder before must not pass for those of this one.
                        if tab.travel.local_from.as_ref() != Some(&dir) { tab.local = Arc::default(); }
                        tab.travel.error_passes = true;
                        tab.local_error = Some(error);
                    }
                }
                tab.travel.local_from = Some(dir);
            },
        );
    }

    /// Reading the local folder takes long enough to say so.
    pub(super) fn local_is_slow(&self, ctx: &egui::Context) -> bool {
        const PATIENCE: Duration = Duration::from_millis(400);
        let Some(since) = self.travel.reading_since else { return false; };
        let rest = PATIENCE.saturating_sub(since.elapsed());
        if !rest.is_zero() { ctx.request_repaint_after(rest); }
        rest.is_zero()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_on_this_computer_is_seen_in_its_folder_and_below_it() {
        let dir = Path::new("/home/u/site");
        for path in ["/home/u/site/a.txt", "/home/u/site", "/home/u"] { assert!(concerns_local(Path::new(path), dir), "{path}"); }
        for path in ["/home/u/site2", "/home/u/site/img/a.png", "/home/u/other/a.txt"] { assert!(!concerns_local(Path::new(path), dir), "{path}"); }
        assert_eq!(concerns_local(Path::new("/HOME/U/Site/a.txt"), dir), cfg!(windows));
    }

    #[test]
    fn quiet_looks_leave_a_slow_folder_time_to_breathe() {
        let look = |ago: u64, took: u64| Look { ended: Some(Instant::now() - Duration::from_millis(ago)), took: Duration::from_millis(took) }.rest();
        assert_eq!(Look::default().rest(), Duration::ZERO);
        assert_eq!(look(1100, 10), Duration::ZERO);
        assert!(look(200, 10) > Duration::from_millis(700) && look(200, 10) <= Duration::from_millis(800));
        assert!(look(1100, 3000) > Duration::from_secs(4), "a list that took 3 s is asked for again after 6 s");
    }
}

//! Work that would hold up the window goes to another thread, and what comes of
//! it is taken in with the next frame.

use crate::i18n::tr;
use super::*;
use futures::stream::FuturesUnordered;
use futures::StreamExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// What the window does with the result of such work.
pub(super) type Answer = Box<dyn FnOnce(&mut SftpTab) + Send>;

/// A sign that something is going on. `ui.spinner()` would draw the window as
/// often as the screen can show it, for as long as a transfer runs.
pub(super) fn busy(ui: &mut Ui) {
    let size = ui.spacing().interact_size.y;
    let (id, rect) = ui.allocate_space(egui::vec2(size, size));
    beat(ui, rect, id);
}

/// The same in a text field. The text ends before it.
pub(super) fn busy_in(ui: &mut Ui, rect: egui::Rect) {
    let id = ui.next_auto_id().with("busy");
    ui.painter().rect_filled(rect.shrink(2.0), 0.0, ui.visuals().text_edit_bg_color());
    beat(ui, rect, id);
}

fn beat(ui: &mut Ui, rect: egui::Rect, id: egui::Id) {
    let response = ui.interact(rect, id, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::new(egui::Role::ProgressIndicator));
    if ui.is_rect_visible(rect) {
        crate::classic::hourglass(ui, rect);
    }
}

/// How far long work with many files is, and the wish to stop it. The window
/// shows it for as long as somebody holds on to it.
pub(super) struct Progress {
    what: String,
    /// The numbers are bytes, not files.
    bytes: bool,
    since: Instant,
    done: AtomicU64,
    /// Zero until it is known.
    all: AtomicU64,
    stop: CancellationToken,
    /// Some work of Windows cannot be stopped from here.
    stoppable: bool,
}

impl Progress {
    pub fn new(what: impl Into<String>, all: u64) -> Self {
        Self { what: what.into(), bytes: false, since: Instant::now(), done: AtomicU64::new(0), all: AtomicU64::new(all), stop: CancellationToken::new(), stoppable: true }
    }

    pub fn in_bytes(self) -> Self { Self { bytes: true, ..self } }

    pub fn unstoppable(self) -> Self { Self { stoppable: false, ..self } }

    pub fn add(&self, done: u64) { self.done.fetch_add(done, Ordering::Relaxed); }

    pub fn expect(&self, all: u64) { self.all.store(all, Ordering::Relaxed); }

    pub fn done(&self) -> u64 { self.done.load(Ordering::Relaxed) }

    pub fn stop(&self) { self.stop.cancel(); }

    pub fn stopped(&self) -> bool { self.stop.is_cancelled() }

    /// "Deleting: 1 240 of 10 000"
    pub fn line(&self) -> String {
        let number = |number| if self.bytes { crate::widgets::human_size(number) } else { group_digits(number) };
        let (done, all) = (self.done(), self.all.load(Ordering::Relaxed));
        if self.stopped() { return tr!("{}: stopping…", self.what); }
        if all == 0 { return if done == 0 { format!("{}…", self.what) } else { format!("{}: {}", self.what, number(done)) }; }
        tr!("{}: {} of {}", self.what, number(done.min(all)), number(all))
    }
}

/// Look into folders of the server, several at once, and hand over what is in
/// them. Links are not followed. Stopped, it lets the open questions end: a
/// server keeps the folder open otherwise.
pub(super) async fn walk(
    fs: &RemoteFilesystem, roots: Vec<String>, at_once: usize, progress: &Progress,
    mut take: impl FnMut(Vec<RemoteEntry>) -> Result<(), String>,
) -> Result<(), String> {
    let mut open = roots;
    let mut asked = FuturesUnordered::new();
    let mut problem = None;
    loop {
        while asked.len() < at_once && problem.is_none() && !progress.stopped() {
            let Some(path) = open.pop() else { break; };
            asked.push(async move {
                // What is behind a junction does not belong to the folder.
                let elsewhere = async { if let RemoteFilesystem::Sftp(client, _) = fs { client.is_junction(&path).await } else { false } };
                let (elsewhere, list) = futures::join!(elsewhere, fs.list_dir(&path));
                if elsewhere { Ok(Vec::new()) } else { list.map_err(|e| format!("{path}: {e}")) }
            });
        }
        let Some(list) = asked.next().await else { break; };
        if problem.is_some() { continue; }
        match list {
            Ok(list) => {
                open.extend(list.iter().filter(|entry| entry.stat.kind == EntryKind::Directory).map(|entry| entry.path.clone()));
                problem = take(list).err();
            }
            Err(error) => problem = Some(error),
        }
    }
    match problem {
        Some(problem) => Err(problem),
        None if progress.stopped() => Err(tr("Stopped.").into()),
        None => Ok(()),
    }
}

/// Folders in groups, the deepest ones first: what is in a folder comes before it.
pub(super) fn deepest_first<T>(items: Vec<T>, path: impl Fn(&T) -> &str) -> Vec<Vec<T>> {
    let mut levels: std::collections::BTreeMap<usize, Vec<T>> = Default::default();
    for item in items {
        let depth = path(&item).trim_end_matches('/').matches('/').count();
        levels.entry(depth).or_default().push(item);
    }
    levels.into_values().rev().collect()
}

impl SftpTab {
    /// Do `work` on another thread and hand the result to `then` in the window.
    pub(super) fn elsewhere<T: Send + 'static>(&mut self, work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut SftpTab, T) + Send + 'static) {
        let (shared, ctx) = (Arc::downgrade(&self.shared), self.ctx.clone());
        #[cfg(test)]
        let gate = self.gate.clone();
        #[cfg(test)]
        let (ready, answered) = std::sync::mpsc::channel();
        self.rt.spawn_blocking(move || {
            #[cfg(test)]
            let _open = gate.as_ref().map(|gate| lock(gate));
            let result = work();
            // The window may be closed by now.
            if let Some(shared) = shared.upgrade() {
                lock(&shared).answers.push(Box::new(move |tab| then(tab, result)));
                ctx.request_repaint();
            }
            #[cfg(test)]
            let _ = ready.send(());
        });
        // Tests look at the result right away, unless they are about the time in between.
        #[cfg(test)]
        if self.gate.is_none() {
            answered.recv_timeout(Duration::from_secs(20)).expect("the work ends");
            self.take_answers();
        }
    }

    /// Tell the window about long work. It is shown until the last owner of it is gone.
    pub(super) fn show_work(&self, progress: Progress) -> Arc<Progress> {
        let progress = Arc::new(progress);
        lock(&self.shared).works.push(Arc::downgrade(&progress));
        progress
    }

    /// Long work under way, each with a button to stop it.
    pub(super) fn works_ui(&mut self, ui: &mut Ui) {
        /// What ends sooner would only move the panes up and down.
        const PATIENCE: Duration = Duration::from_millis(500);
        let works: Vec<Arc<Progress>> = {
            let mut s = lock(&self.shared);
            s.works.retain(|work| work.strong_count() > 0);
            s.works.iter().filter_map(std::sync::Weak::upgrade).collect()
        };
        let (long, short): (Vec<_>, Vec<_>) = works.into_iter().partition(|work| work.since.elapsed() >= PATIENCE);
        if !short.is_empty() { ui.ctx().request_repaint_after(PATIENCE); }
        if long.is_empty() { return; }
        egui::Panel::top("sftp-works").show(ui, |ui| {
            for (index, work) in long.into_iter().enumerate() {
                ui.horizontal(|ui| {
                    busy(ui);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if work.stoppable && crate::automation::named(ui.add_enabled(!work.stopped(), crate::buttons::Button::new(crate::icons::STOP, tr("Stop"))), &format!("works.{}.stop", index + 1)).clicked() { work.stop(); }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| crate::automation::text(&ui.add(egui::Label::new(work.line()).truncate()), &format!("works.{}.text", index + 1)));
                    });
                });
            }
        });
    }

    /// Take in what other threads have finished.
    pub(super) fn take_answers(&mut self) {
        loop {
            let answers = std::mem::take(&mut lock(&self.shared).answers);
            if answers.is_empty() { return; }
            for answer in answers { answer(self); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_work_tells_how_far_it_is() {
        let deleting = Progress::new("Deleting", 0);
        assert_eq!(deleting.line(), "Deleting…");
        deleting.expect(10_000);
        deleting.add(1240);
        assert_eq!(deleting.line(), "Deleting: 1 240 of 10 000");
        deleting.stop();
        assert_eq!(deleting.line(), "Deleting: stopping…");
        let copying = Progress::new("Downloading the last 1 MB of app.log", 1 << 20).in_bytes();
        copying.add(300 << 10);
        assert_eq!(copying.line(), "Downloading the last 1 MB of app.log: 300.0 KiB of 1.0 MiB");
        // What was counted later than it was done never looks like more than all.
        copying.add(1 << 20);
        assert_eq!(copying.line(), "Downloading the last 1 MB of app.log: 1.0 MiB of 1.0 MiB");
    }

    #[test]
    fn a_folder_comes_after_everything_in_it() {
        let folders = ["/a", "/a/b", "/b/", "/a/b/c", "/b/x"];
        assert_eq!(deepest_first(folders.to_vec(), |path| path), [vec!["/a/b/c"], vec!["/a/b", "/b/x"], vec!["/a", "/b/"]]);
    }
}

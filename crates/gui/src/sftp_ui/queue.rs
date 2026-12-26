//! The transfers of this window: the list below the panes, how fast it goes and
//! how long it still takes, and the question about files that exist already.

use crate::automation::Area as _;
use crate::i18n::{mark, tr};
use super::background::busy;
use super::*;
use crate::buttons::Button;
use crate::icons;
use crate::transfers::{Decision, FolderInfo, Job, TRIES};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Opening and closing a file takes about as long as this many of its bytes.
const PER_FILE: u64 = 64 * 1024;
const COLUMNS: [&str; 6] = [mark("Direction"), mark("File"), mark("Progress"), mark("Status"), mark("Speed"), mark("Left")];

/// What the window knows about its transfers.
#[derive(Default)]
pub(super) struct Transfers {
    /// As the queue showed them last. The same list is not looked through again.
    pub jobs: Arc<Vec<Job>>,
    sum: Sum,
    pace: Pace,
    /// The transfer the list was scrolled to last, its row, and the height there was for the list.
    followed: Option<(u64, usize, u32)>,
    /// How far down the list is.
    pub offset: f32,
    /// "Do the same for the others" is chosen.
    for_all: bool,
    /// The transfer the question on screen is about.
    asking: Option<u64>,
    compared: Option<(u64, Sides)>,
}

/// All transfers of the window in figures.
#[derive(Debug, Default, Clone, PartialEq)]
struct Sum {
    /// From one server to another.
    copies: usize,
    uploads: usize,
    downloads: usize,
    running: usize,
    can_pause: bool,
    paused: bool,
    failed: bool,
    finished: bool,
    folders: bool,
    /// Bytes that are copied, and those still to come; both with something for every file.
    done: u64,
    left: Option<u64>,
    /// How many are not done yet, and the seconds one of them expects to need.
    open: usize,
    own: Option<u64>,
}

impl Sum {
    fn of(jobs: &[Job]) -> Self {
        let mut sum = Self { left: Some(0), ..Self::default() };
        for job in jobs {
            if job.far.is_some() { sum.copies += 1; } else if job.direction == Direction::Upload { sum.uploads += 1; } else { sum.downloads += 1; }
            let (files, files_done) = match &job.folder {
                Some(folder) => (folder.files as u64, folder.done as u64),
                None => (1, u64::from(job.state == JobState::Done)),
            };
            sum.folders |= job.folder.is_some();
            sum.done += job.done + files_done * PER_FILE;
            match job.state {
                JobState::Running => { sum.running += 1; sum.can_pause = true; }
                JobState::Queued => sum.can_pause = true,
                JobState::Paused => sum.paused = true,
                JobState::Failed(_) => { sum.failed = true; sum.finished = true; }
                JobState::Done => sum.finished = true,
                JobState::Waiting | JobState::TargetExists => {}
            }
            if matches!(job.state, JobState::Running | JobState::Queued) {
                sum.open += 1;
                sum.own = job.seconds_left();
                let size = job.size.filter(|_| job.folder.as_ref().is_none_or(|folder| folder.counted));
                let rest = size.map(|size| size.saturating_sub(job.done) + files.saturating_sub(files_done) * PER_FILE);
                sum.left = sum.left.zip(rest).map(|(left, rest)| left + rest);
            }
        }
        sum
    }
}

/// How fast all transfers together get on, over the last seconds.
#[derive(Default)]
struct Pace {
    seen: VecDeque<(Instant, u64)>,
    /// The time left as it is shown. It changes once a second at most.
    shown: Option<(Instant, Option<u64>)>,
}

impl Pace {
    fn left(&mut self, now: Instant, sum: &Sum) -> Option<u64> {
        // A cleared list starts anew.
        if self.seen.back().is_some_and(|(_, done)| *done > sum.done) { self.seen.clear(); }
        if self.seen.back().is_none_or(|(at, _)| now - *at >= Duration::from_millis(500)) { self.seen.push_back((now, sum.done)); }
        while self.seen.len() > 20 { self.seen.pop_front(); }
        if let Some((at, left)) = self.shown { if now - at < Duration::from_secs(1) { return left; } }
        let (first, last) = (self.seen.front()?, self.seen.back()?);
        let time = (last.0 - first.0).as_secs_f64();
        let left = sum.left.filter(|_| time >= 1.0 && last.1 > first.1).map(|left| (left as f64 * time / (last.1 - first.1) as f64) as u64);
        self.shown = Some((now, left));
        left
    }
}

/// "35 s", "2 min": in steps, so that the text can be read.
fn time_left(seconds: u64) -> String {
    match seconds {
        0..60 => tr!("{} s", (seconds.max(1)).next_multiple_of(5)),
        60..3600 => tr!("{} min", (seconds + 30) / 60),
        3600..86_400 => tr!("{} h {} min", seconds / 3600, format_args!("{:02}", seconds / 60 % 60)),
        _ => tr!("{} d {} h", seconds / 86_400, seconds / 3600 % 24),
    }
}

/// How much is there, in percent. 100 is only for what is really done.
fn percent(job: &Job) -> Option<u64> {
    if job.state == JobState::Done { return Some(100); }
    job.size.filter(|size| *size > 0).map(|size| (u128::from(job.shown) * 100 / u128::from(size)).min(99) as u64)
}

/// Size and date of a file, as far as they are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Facts {
    size: u64,
    modified: Option<u64>,
}

impl Facts {
    /// One line for each file. The number of lines never changes, so no button moves away from the pointer.
    fn lines([source, target]: [Option<Self>; 2]) -> [String; 2] {
        let date = |facts: Option<Self>| facts.and_then(|facts| facts.modified);
        let line = |this: Option<Self>, other: Option<Self>| {
            let Some(facts) = this else { return tr("Size and date are not known.").into(); };
            let mut text = crate::widgets::human_size(facts.size);
            if facts.modified.is_some() { text += &format!(" · {}", date_label(facts.modified)); }
            if date(this).zip(date(other)).is_some_and(|(this, other)| this > other) { text += tr(" · newer"); }
            text
        };
        let mut lines = [line(source, target), line(target, source)];
        if source == target && date(source).is_some() { lines[1] += tr(" · the same as the source"); }
        lines
    }
}

/// The file that is copied and the one that is there already.
type Sides = Arc<Mutex<Option<[Option<Facts>; 2]>>>;

/// The other transfers in the direction of `job` that wait for an answer or may
/// come to ask for one: "the other 3 files and 1 folder".
fn others(jobs: &[Job], job: &Job, decision: Option<Decision>) -> Option<String> {
    let count = |folders: bool| jobs.iter().filter(|other| {
        other.id != job.id && other.direction == job.direction && other.folder.is_some() == folders
            && (other.state == JobState::TargetExists || other.if_exists == IfExists::Ask && !other.state.finished())
    }).count();
    // A folder cannot be there twice, so it still asks.
    let folders = if decision == Some(Decision::KeepBoth) { 0 } else { count(true) };
    match (count(false), folders) {
        (0, 0) => None,
        (1, 0) => Some(tr("the other file").into()),
        (0, 1) => Some(tr("the other folder").into()),
        (files, folders) => Some(tr!("the other {}", amount(files, folders))),
    }
}

impl SftpTab {
    pub(super) fn queue_jobs(&self) -> Arc<Vec<Job>> { self.queue.snapshot(self.session_id) }

    /// See what the queue has done since the last frame.
    pub(super) fn watch_queue(&mut self) {
        let jobs = self.queue_jobs();
        if Arc::ptr_eq(&jobs, &self.transfers.jobs) { return; }
        let mut folders = HashSet::new();
        let mut lines = Vec::new();
        for job in jobs.iter() {
            if !job.state.finished() { self.seen_finished.remove(&job.id); continue; }
            let failed = matches!(job.state, JobState::Failed(_));
            // The next try may have succeeded between two frames.
            if self.seen_finished.insert(job.id, failed) == Some(failed) || job.earlier { continue; }
            let name = job.destination_name();
            let upload = job.direction == Direction::Upload;
            let between = self.queue.both_servers(job);
            if let JobState::Failed(error) = &job.state {
                lines.push(tr!("{} of {name} failed: {error}", match between { Some(_) => tr("Copy"), None if upload => tr("Upload"), None => tr("Download") }, name, error = crate::i18n::shown(error)));
                continue;
            }
            lines.push(match &between { Some([_, to]) => tr!("Copied {name} to {to}.", name, to), None => format!("{} {name}.", if upload { tr("Uploaded") } else { tr("Downloaded") }) });
            // A thousand files in one folder change its list once.
            let place = if upload { job.remote.rsplit_once('/').map(|(folder, _)| folder.to_owned()) } else { Path::new(job.far.as_ref().map_or(job.local.as_path(), |far| Path::new(&far.path))).parent().map(|folder| folder.display().to_string()) };
            if job.folder.is_none() && !folders.insert((upload, place)) { continue; }
            match &job.far {
                Some(far) if !upload => self.arrived(far.session_id, &far.path),
                Some(_) => self.arrived(job.session_id, &job.remote),
                None if upload => self.uploaded(&job.remote),
                None => self.downloaded(&job.local),
            }
        }
        for line in lines { self.note(line); }
        if self.seen_finished.len() > 2 * jobs.len() + 100 {
            let there: HashSet<u64> = jobs.iter().map(|job| job.id).collect();
            self.seen_finished.retain(|id, _| there.contains(id));
        }
        if !self.deferred_transfer_conflicts.is_empty() {
            let asked: HashSet<u64> = jobs.iter().filter(|job| job.state == JobState::TargetExists).map(|job| job.id).collect();
            self.deferred_transfer_conflicts.retain(|id| asked.contains(id));
        }
        if self.follow {
            if let Some(job) = jobs.iter().find(|job| job.state == JobState::Running) { self.queue_sel = Some(job.id); }
        }
        self.transfers.sum = Sum::of(&jobs);
        self.transfers.jobs = jobs;
    }

    fn decide(&mut self, id: u64, decision: Decision) {
        let decided = match decision {
            Decision::Policy(_) => self.queue.start(id),
            Decision::Skip => self.queue.remove(id),
            Decision::KeepBoth => self.queue.rename_with_timestamp(id),
        };
        if let Err(error) = decided { self.note(tr!("Could not resolve transfer conflict: {error}", error = crate::i18n::shown(error.to_string()))); }
    }

    /// The transfer whose question is to be answered next.
    pub(super) fn open_conflict(&self) -> Option<Job> {
        let mut open = self.transfers.jobs.iter().filter(|job| job.state == JobState::TargetExists && !self.deferred_transfer_conflicts.contains(&job.id)).peekable();
        let first = *open.peek()?;
        // The question on screen stays until it is answered: another file must not take
        // its place under the pointer. Next is the one the person has chosen, if any.
        let chosen = self.queue_sel.filter(|_| !self.follow);
        open.filter(|job| [self.transfers.asking, chosen].contains(&Some(job.id)))
            .max_by_key(|job| Some(job.id) == self.transfers.asking).or(Some(first)).cloned()
    }

    fn ids(&self, wanted: impl Fn(&JobState) -> bool) -> Vec<u64> {
        self.queue_jobs().iter().filter(|job| wanted(&job.state)).map(|job| job.id).collect()
    }

    fn pause_queue(&self) { self.queue.pause_ids(&self.ids(|state| matches!(state, JobState::Queued | JobState::Running))); }

    fn resume_queue(&self) { self.queue.start_ids(&self.ids(|state| *state == JobState::Paused)); }

    fn retry_queue(&self) { self.queue.start_ids(&self.ids(|state| matches!(state, JobState::Failed(_)))); }

    fn clear_finished_queue(&self) { self.queue.remove_ids(&self.ids(JobState::finished)); }

    pub(super) fn queue_menu(&mut self, ui: &mut Ui) {
        let jobs = self.transfers.jobs.clone();
        let sum = self.transfers.sum.clone();
        let selected = jobs.iter().find(|j| Some(j.id) == self.queue_sel);
        if crate::automation::named(ui.add(Button::new(icons::LIST, tr("Show transfers"))), "sftp_ui.queue.queue_menu.show_transfers").clicked() {
            self.view = View::Browse;
            ui.close();
        }
        Button::new(icons::TRASH, tr("Remove")).anchor("menu.queue_menu.remove").menu(ui, |ui| {
            if crate::automation::named(ui.add_enabled(selected.is_some(), Button::new(icons::CHECK, tr("Selected"))), "sftp_ui.queue.queue_menu.selected").clicked() {
                if let Some(job) = selected { self.queue.remove_ids(&[job.id]); }
                ui.close();
            }
            if crate::automation::named(ui.add_enabled(sum.finished, Button::new(icons::TRASH, tr("Finished"))), "sftp_ui.queue.queue_menu.finished").clicked() {
                self.clear_finished_queue();
                ui.close();
            }
        });
        if crate::automation::named(ui.add_enabled(sum.can_pause, Button::new(icons::PAUSE, tr("Pause all transfers"))), "sftp_ui.queue.queue_menu.pause_all_transfers").clicked() {
            self.pause_queue();
            ui.close();
        }
        if crate::automation::named(ui.add_enabled(sum.paused, Button::new(icons::PLAY, tr("Resume all paused"))), "sftp_ui.queue.queue_menu.resume_all_paused").clicked() {
            self.resume_queue();
            ui.close();
        }
        Button::new(icons::ARROWS, tr("Move selected")).anchor("menu.queue_menu.move_selected").menu(ui, |ui| {
            for (text, delta) in [(tr("Up"), -1), (tr("Down"), 1)] {
                if ui.add_enabled(selected.is_some(), Button::new(if delta < 0 { icons::ARROW_UP } else { icons::ARROW_DOWN }, text).anchor(if delta < 0 { "queue.up" } else { "queue.down" })).clicked() {
                    if let Some(job) = selected { let _ = self.queue.shift(job.id, delta); }
                    ui.close();
                }
            }
        }).response.on_hover_text(tr("Change order within the selected transfer's direction."));
        Button::new(icons::FILE_SHIELD, tr("If the file of a selected transfer exists")).anchor("menu.queue_menu.if_the_file_of_a_selected_transfer_exists").menu(ui, |ui| {
            for policy in IfExists::ALL {
                if ui.add_enabled(selected.is_some_and(|j| j.state != JobState::Running), Button::new(policy.icon(), policy.label()).anchor(format!("queue.policy.{}", policy.anchor()))).clicked() {
                    if let Some(job) = selected { let _ = self.queue.set_if_exists(job.id, policy); }
                    ui.close();
                }
            }
        });
        crate::automation::named(crate::widgets::menu_checkbox(ui, &mut self.follow, tr("Follow active transfer")), "queue.follow");
    }

    fn transfer_action(&mut self, ui: &mut Ui, job: &Job) {
        let (icon, label) = match job.state {
            JobState::Running | JobState::Queued | JobState::Waiting => (icons::PAUSE, tr("Pause")),
            JobState::TargetExists => (icons::TRIANGLE_EXCLAMATION, tr("Resolve conflict")),
            JobState::Paused => (icons::PLAY, tr("Resume")),
            JobState::Failed(_) => (icons::PLAY, tr("Retry")),
            JobState::Done => return,
        };
        if ui.add(Button::new(icon, label).anchor(format!("transfers.item.{}.action", job.id))).clicked() {
            match job.state {
                JobState::Running | JobState::Queued | JobState::Waiting => { self.queue.pause_ids(&[job.id]); }
                JobState::TargetExists => { self.deferred_transfer_conflicts.remove(&job.id); }
                _ => { self.queue.start_ids(&[job.id]); }
            }
        }
    }

    /// How much a folder is, and what room there is for it, before and while it is copied.
    fn folder_line(&mut self, ui: &mut Ui, t: &Tokens, jobs: &[Job]) {
        let counted = |job: &&Job| job.folder.as_ref().is_some_and(|f| f.counted);
        let job = jobs.iter().filter(counted).find(|j| Some(j.id) == self.queue_sel)
            .or_else(|| jobs.iter().filter(counted).find(|j| j.state == JobState::Running))
            // Changed names have to be noticed, however quick the copying was.
            .or_else(|| jobs.iter().rev().find(|j| j.folder.as_ref().is_some_and(|f| f.renamed > 0)));
        let Some((job, folder)) = job.and_then(|job| Some((job, job.folder.as_ref()?))) else { return; };
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(t.text_dim, room_line(job, folder));
            if folder.renamed > 0 && crate::automation::named(ui.link(tr!("{n} name changed for Windows" | "{n} names changed for Windows" % folder.renamed)), "transfers.changed_names").clicked() {
                self.dialog = Some(Dialog::ChangedNames { folder: job.destination_name(), names: self.queue.renamed(job.id) });
            }
        });
    }

    /// "118.0 MiB/s · 2 min left", while something is copied.
    fn pace_line(&mut self) -> Option<String> {
        let sum = &self.transfers.sum;
        if sum.running == 0 { self.transfers.pace = Pace::default(); return None; }
        // Small files are gone before anybody can read how fast each of them was.
        let summary = self.queue.summary(self.session_id);
        let mut speed = format!("{}/s", crate::widgets::human_size(summary.bytes_per_sec as u64));
        if summary.files_per_sec >= 2.0 { speed += &tr!(" · {} files/s", format_args!("{:.0}", summary.files_per_sec)); }
        let all = self.transfers.pace.left(Instant::now(), sum);
        // The row of a single transfer tells the time too, and both have to agree.
        let left = if sum.open == 1 { sum.own } else { all };
        Some(match left { Some(left) => tr!("{speed} · {} left", time_left(left), speed), None => speed })
    }

    pub(super) fn queue_ui(&mut self, ui: &mut Ui, t: &Tokens) {
        let jobs = self.transfers.jobs.clone();
        let sum = self.transfers.sum.clone();
        let selected = self.queue_sel.and_then(|id| jobs.iter().position(|j| j.id == id));
        self.queue_sel = selected.map(|row| jobs[row].id);
        let pace = self.pace_line();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Transfers")).font(crate::theme::semibold(15.0)).color(t.accent));
            if sum.running > 0 { busy(ui); }
            let between = if sum.copies > 0 { tr!("{} between servers · ", sum.copies) } else { String::new() };
            ui.label(tr!("{between}{} uploads · {} downloads · {} active", sum.uploads, sum.downloads, sum.running, between));
            if sum.can_pause && crate::automation::named(ui.add(Button::icon(icons::PAUSE, tr("Pause all"))), "sftp_ui.queue.queue_ui.pause_all").clicked() { self.pause_queue(); }
            if sum.paused && crate::automation::named(ui.add(Button::icon(icons::PLAY, tr("Resume all"))), "sftp_ui.queue.queue_ui.resume_all").clicked() { self.resume_queue(); }
            if sum.failed && crate::automation::named(ui.add(Button::icon(icons::ROTATE, tr("Retry failed"))), "sftp_ui.queue.queue_ui.retry_failed").clicked() { self.retry_queue(); }
            if sum.finished && crate::automation::named(ui.add(Button::icon(icons::TRASH, tr("Clear finished"))), "sftp_ui.queue.queue_ui.clear_finished").clicked() { self.clear_finished_queue(); }
            if let Some(row) = selected {
                ui.separator();
                self.transfer_action(ui, &jobs[row]);
            }
            if sum.running > 0 && !self.follow && ui.add(Button::icon(icons::EYE, tr("Follow")).anchor("queue.follow_active").hint(tr("Keep the running transfer in view"))).clicked() {
                self.follow = true;
                self.transfers.followed = None;
            }
            // These figures change all the time. At the end of the line, and only in
            // the room that is left there, they move neither a button nor the list.
            let room = ui.available_size_before_wrap().x - 1.0;
            if let Some(pace) = pace.filter(|_| room > 50.0) {
                ui.allocate_ui_with_layout(egui::vec2(room, ui.spacing().interact_size.y), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(pace).truncate());
                });
            }
        });
        if sum.folders { self.folder_line(ui, t, &jobs); }
        // The list moves to a transfer once, and then the person may look elsewhere.
        // In a list that became lower it could be out of sight again.
        let room = ui.available_height().max(0.0) as u32;
        let followed = selected.filter(|_| self.follow).map(|row| (jobs[row].id, row, room));
        let goal = followed.filter(|_| followed != self.transfers.followed).map(|(_, row, _)| row);
        self.transfers.followed = followed;
        // The list takes the wheel for itself, so it is looked at before.
        let by_hand = ui.input(|i| i.smooth_scroll_delta().y != 0.0 || i.pointer.any_down());
        let mut clicked = None;
        let shown = egui::ScrollArea::horizontal().id_salt("transfer-columns").auto_shrink([false, false]).show(ui, |ui| {
            ui.set_min_width(620.0);
            let height = (ui.available_height() - 20.0).max(0.0);
            let area = ui.available_rect_before_wrap();
            ui.painter().rect_filled(area, 0.0, t.field);
            crate::classic::bevel(ui, area, true);
            ui.add_space(2.0);
            ui.style_mut().interaction.selectable_labels = false;
            crate::classic::list_selection(ui, t);
            crate::automation::columns(ui, "transfer-table", "transfers.column", &["direction", "file", "progress", "status", "speed", "left"]);
            let mut table = TableBuilder::new(ui)
                .id_salt("transfer-table")
                .striped(false)
                .resizable(true)
                .sense(Sense::click())
                .min_scrolled_height(0.0)
                .max_scroll_height(height)
                .animate_scrolling(false)
                .column(Column::initial(72.0).clip(true))
                .column(Column::remainder().at_least(120.0).clip(true))
                .column(Column::initial(121.0).at_least(90.0).clip(true))
                .column(Column::initial(112.0).clip(true))
                .column(Column::initial(76.0).clip(true))
                .column(Column::initial(76.0).clip(true));
            if let Some(row) = goal { table = table.scroll_to_row(row, None); }
            table.header(20.0, |mut header| {
                for text in COLUMNS { header.col(|ui| {
                    let r = ui.max_rect();
                    ui.painter().rect_filled(r, 0.0, t.chrome);
                    crate::classic::bevel(ui, r, false);
                    ui.painter().with_clip_rect(r).text(r.center(), egui::Align2::CENTER_CENTER, tr(text), egui::FontId::proportional(12.0), t.text);
                    // Painted text says nothing to a screen reader.
                    ui.allocate_rect(r, Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tr(text)));
                }); }
            }).body(|body| {
                body.rows(24.0, jobs.len(), |mut row| {
                    let job = &jobs[row.index()];
                    row.set_selected(self.queue_sel == Some(job.id));
                    let name = transfer_cells(&mut row, t, job, self.queue.both_servers(job), self.queue_sel == Some(job.id));
                    let response = row.response();
                    name.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem,
                        true, self.queue_sel == Some(job.id), job.destination_name()));
                    crate::automation::mark(&name, &format!("transfers.item.{}", job.id));
                    crate::automation::value(&name, match job.state {
                        JobState::Queued => "queued", JobState::Paused => "paused", JobState::Running => "running", JobState::Waiting => "waiting",
                        JobState::Done => "done", JobState::Failed(_) => "failed", JobState::TargetExists => "target_exists",
                    });
                    if response.clicked() || response.secondary_clicked() { clicked = Some(job.id); }
                    egui::Popup::context_menu(&response).id(response.id.with(job.id)).show(|ui| self.transfer_menu(ui, job));
                });
            })
        }).anchor(ui, "transfers.list").inner;
        crate::classic::scrollbars(ui, &shown);
        let offset = shown.state.clamped_offset().y;
        if goal.is_none() && by_hand && (offset - self.transfers.offset).abs() > 0.5 { self.follow = false; }
        self.transfers.offset = offset;
        if let Some(id) = clicked {
            self.queue_sel = Some(id);
            self.follow = false;
            self.queue.mark_seen(id);
        }
    }

    fn transfer_menu(&mut self, ui: &mut Ui, job: &Job) {
        ui.strong(job.destination_name());
        ui.separator();
        self.transfer_action(ui, job);
        for (icon, label, delta) in [(icons::ARROW_UP, tr("Move up"), -1), (icons::ARROW_DOWN, tr("Move down"), 1)] {
            if ui.add(Button::new(icon, label).anchor(if delta < 0 { "transfer.up" } else { "transfer.down" })).clicked() {
                let _ = self.queue.shift(job.id, delta);
                ui.close();
            }
        }
        if job.state != JobState::Running {
            Button::new(icons::FILE_SHIELD, tr("If target exists")).anchor("menu.transfer_menu.if_target_exists").menu(ui, |ui| {
                for policy in IfExists::ALL {
                    if ui.add(Button::new(policy.icon(), policy.label()).anchor(format!("transfer.policy.{}", policy.anchor()))).clicked() {
                        let _ = self.queue.set_if_exists(job.id, policy);
                        ui.close();
                    }
                }
            });
        }
        ui.separator();
        if crate::automation::named(ui.add(Button::new(icons::TRASH, tr("Remove"))), "sftp_ui.queue.transfer_menu.remove")
            .on_hover_text(tr("Cancel and remove this transfer. Files that are complete stay; the started part of a file is deleted.")).clicked() {
            self.queue.remove_ids(&[job.id]);
            ui.close();
        }
    }

    /// Look up size and date of both files, so that the person can tell them apart.
    fn compare_sides(&mut self, job: &Job) -> Sides {
        if let Some((_, sides)) = self.transfers.compared.as_ref().filter(|(id, _)| *id == job.id) { return sides.clone(); }
        let sides = Sides::default();
        self.transfers.compared = Some((job.id, sides.clone()));
        let (slot, ctx, fs) = (sides.clone(), self.ctx.clone(), lock(&self.shared).client.clone());
        let (local, remote, upload) = (job.local.clone(), job.remote.clone(), job.direction == Direction::Upload);
        let far = job.far.as_ref().map(|far| (self.files_of(far.session_id), far.path.clone()));
        self.rt.spawn(async move {
            let ask = async |fs: Option<Arc<RemoteFilesystem>>, path: &str| {
                let stat = fs?.stat(path).await.ok()?;
                Some(Facts { size: stat.size, modified: stat.modified.map(u64::from) })
            };
            let here = async {
                if let Some((fs, path)) = far { return ask(fs, &path).await; }
                let meta = tokio::fs::metadata(&local).await.ok()?;
                let modified = meta.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
                Some(Facts { size: meta.len(), modified: modified.map(|at| at.as_secs()) })
            };
            let (here, there) = tokio::join!(here, ask(fs, &remote));
            *lock(&slot) = Some(if upload { [here, there] } else { [there, here] });
            ctx.request_repaint();
        });
        sides
    }

    pub(super) fn transfer_conflict_ui(&mut self, ctx: &egui::Context, t: &Tokens, job: &Job) {
        self.transfers.asking = Some(job.id);
        if job.folder.is_some() { return self.folder_conflict_ui(ctx, t, job); }
        self.queue_sel = Some(job.id);
        let id = egui::Id::unique(("sftp-transfer-conflict", self.session_id));
        let first_show = ctx.data_mut(|data| {
            let first = data.get_temp::<u64>(id.with("focused-job")) != Some(job.id);
            data.insert_temp(id.with("focused-job"), job.id);
            first
        });
        let facts = lock(&self.compare_sides(job)).map_or_else(|| ["…".into(), "…".into()], Facts::lines);
        let the_others = others(&self.transfers.jobs, job, None);
        let (source, destination) = match job.direction {
            Direction::Upload => (job.other_side(), job.remote.clone()),
            Direction::Download => (job.remote.clone(), job.other_side()),
        };
        let direction = match (self.queue.both_servers(job), job.direction) {
            (Some([from, to]), _) => format!("{from} → {to}"),
            (None, Direction::Upload) => tr("Upload · Local → Remote").into(),
            (None, Direction::Download) => tr("Download · Remote → Local").into(),
        };
        let mut choice = None;
        let mut later = false;
        let modal = crate::dialogs::Dialog::new(tr("File already exists")).id(id).modal().default_width(500.0)
            .show(ctx, |ui| {
                let width = (ctx.content_rect().width() - 64.0).clamp(240.0, 500.0);
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(egui::Label::new(RichText::new(job.destination_name()).strong()).wrap());
                ui.colored_label(t.text_dim, direction);
                egui::Frame::new().fill(t.field).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt(("conflict-paths", job.id))
                        .max_height(170.0).auto_shrink([false, true]).show(ui, |ui| {
                            for (label, path, facts) in [(tr("Source"), &source, &facts[0]), (tr("Destination"), &destination, &facts[1])] {
                                ui.small(RichText::new(label).color(t.text_dim));
                                ui.add(egui::Label::new(RichText::new(path).monospace()).selectable(true).wrap());
                                ui.label(facts);
                            }
                        }).anchor(ui, "transfer.conflict.paths");
                });
                ui.add_space(6.0);
                let wide = [width, crate::dialogs::CONTROL_HEIGHT];
                let keep = crate::automation::named(ui.add_sized(wide, Button::new(icons::COPY, RichText::new(tr("Keep both")).color(t.primary_text)).fill(t.primary_bg)), "sftp_ui.queue.transfer_conflict_ui.keep_both");
                if first_show || ctx.memory(|memory| memory.focused().is_none()) { keep.request_focus(); }
                if keep.clicked() { choice = Some(Decision::KeepBoth); }
                ui.small(RichText::new(tr("Save a copy with date and time added automatically.")).color(t.text_dim));
                ui.add_space(4.0);
                if crate::automation::named(ui.add_sized(wide, Button::new(icons::SHIELD, RichText::new(tr("Replace file")).color(t.danger))), "sftp_ui.queue.transfer_conflict_ui.replace_file").clicked() {
                    choice = Some(Decision::Policy(IfExists::Overwrite));
                }
                ui.small(RichText::new(tr("Overwrite the existing destination file.")).color(t.text_dim));
                ui.add_space(4.0);
                if crate::automation::named(ui.add_sized(wide, Button::new(icons::XMARK, tr("Skip file"))), "sftp_ui.queue.transfer_conflict_ui.skip_file").clicked() { choice = Some(Decision::Skip); }
                ui.small(RichText::new(tr("Leave the existing file unchanged and skip this transfer.")).color(t.text_dim));
                ui.add_space(6.0);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    later = crate::automation::named(ui.add(Button::new(icons::CLOCK, tr("Decide later"))), "sftp_ui.queue.transfer_conflict_ui.decide_later").on_hover_text(tr("Leave transfers waiting; reopen this dialog from the queue.")).clicked();
                    if let Some(others) = &the_others {
                        crate::automation::check(crate::classic::checkbox(ui, &mut self.transfers.for_all, tr!("Do the same for {others}", others)), "sftp_ui.queue.transfer_conflict_ui.for_all")
                            .on_hover_text(tr("For everything else that is copied in this direction now, as far as it exists already."));
                    } else {
                        ui.small(RichText::new(tr("This choice applies to this file only.")).color(t.text_dim));
                    }
                });
            });
        // Asked again later, both files are looked at again.
        if choice.is_some() || later || modal.should_close() { self.transfers.compared = None; }
        if let Some(decision) = choice {
            if std::mem::take(&mut self.transfers.for_all) && the_others.is_some() { self.decide_for_all(job, decision); }
            else { self.decide(job.id, decision); }
        } else if later || modal.should_close() {
            // Defer this batch only; new transfers must still offer a choice.
            self.transfers.for_all = false;
            self.deferred_transfer_conflicts.extend(self.transfers.jobs.iter().filter(|job| job.state == JobState::TargetExists).map(|job| job.id));
        }
    }

    /// One answer for everything in this direction. Files that are still on
    /// their way get it when they meet an existing one.
    fn decide_for_all(&mut self, job: &Job, decision: Decision) {
        let others = others(&self.transfers.jobs, job, Some(decision));
        self.queue.decide_all(self.session_id, job.direction, decision);
        let what = match decision { Decision::KeepBoth => tr("Both files are kept"), Decision::Policy(_) => tr("Existing files are replaced"), Decision::Skip => tr("Existing files are skipped") };
        self.note(match others { Some(others) => tr!("{what}, also for {others}.", what, others), None => format!("{what}.") });
    }

    /// A folder met files that are there already.
    fn folder_conflict_ui(&mut self, ctx: &egui::Context, t: &Tokens, job: &Job) {
        self.queue_sel = Some(job.id);
        let folder = job.folder.clone().unwrap_or_default();
        let (mut result, mut later) = (None, false);
        let modal = crate::dialogs::Dialog::new(tr("Files already exist")).id(egui::Id::unique(("sftp-folder-conflict", self.session_id))).modal().default_width(500.0)
            .show(ctx, |ui| {
                crate::dialogs::form_width(ui);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(egui::Label::new(RichText::new(job.destination_name()).strong()).wrap());
                ui.add(egui::Label::new(tr!("{} of {} files exist at the destination with another size or date. All other files are copied.", folder.exists, folder.files)).wrap());
                ui.add_space(6.0);
                let skip = crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Keep the existing files"))), "sftp_ui.queue.folder_conflict_ui.keep_the_existing_files");
                if ctx.memory(|memory| memory.focused().is_none()) { skip.request_focus(); }
                if skip.clicked() { result = Some(self.queue.skip_existing(job.id)); }
                if crate::automation::named(ui.add(Button::new(icons::SHIELD, RichText::new(tr("Replace them")).color(t.danger))), "sftp_ui.queue.folder_conflict_ui.replace_them").clicked() {
                    self.queue.start_ids(&[job.id]);
                }
                ui.separator();
                later = crate::automation::named(ui.add(Button::new(icons::CLOCK, tr("Decide later"))), "sftp_ui.queue.folder_conflict_ui.decide_later").on_hover_text(tr("Reopen this dialog from the queue.")).clicked();
            });
        if later || modal.should_close() { self.deferred_transfer_conflicts.insert(job.id); }
        if let Some(Err(error)) = result { self.note(tr!("Could not resolve transfer conflict: {error}", error = crate::i18n::shown(error.to_string()))); }
    }
}

/// What becomes of a transfer right now, in a few words.
fn state_text(job: &Job) -> String {
    if job.corrected { return tr("Done, line endings fixed").into(); }
    match (&job.retry, &job.note, job.stalled) {
        _ if job.state != JobState::Running => job.state.label(),
        (Some((tries, wait)), ..) if wait.is_zero() => tr!("Trying again, {tries} of {TRIES}", tries, TRIES),
        (Some((tries, wait)), ..) => tr!("Next try in {} s, {tries} of {TRIES}", wait.as_secs(), tries, TRIES),
        (None, Some(note), _) => format!("{note}…"),
        (None, None, Some(time)) => tr!("No data for {} s", time.as_secs()),
        _ => job.state.label(),
    }
}

/// One transfer in the list.
fn transfer_cells(row: &mut egui_extras::TableRow<'_, '_>, t: &Tokens, job: &Job, way: Option<[String; 2]>, selected: bool) -> egui::Response {
    let mut shown = None;
    let size = crate::widgets::human_size;
    let running = job.state == JobState::Running;
    row.col(|ui| {
        let (label, hint) = match (way, job.direction) {
            // The arrow points to the panel it goes to.
            (Some([from, to]), direction) => (if direction == Direction::Upload { tr("Copy →") } else { tr("← Copy") }, format!("{from} → {to}")),
            (None, Direction::Upload) => (tr("Upload"), tr("Local → Remote").into()),
            (None, Direction::Download) => (tr("Download"), tr("Remote → Local").into()),
        };
        ui.label(label).on_hover_text(hint);
    });
    row.col(|ui| {
        let name = job.destination_name();
        let secs = job.elapsed.as_secs();
        let name = if job.folder.is_some() { format!("{name}/") } else { name };
        shown = Some(ui.add(egui::Label::new(name).truncate()).on_hover_text(tr!("{}: {}\nRemote: {}\nElapsed: {}:{}:{}", if job.far.is_some() { tr("Left panel") } else { tr("Local") }, job.other_side(), job.remote, format_args!("{:02}", secs / 3600), format_args!("{:02}", (secs / 60) % 60), format_args!("{:02}", secs % 60))));
    });
    row.col(|ui| {
        let percent = percent(job);
        let done = size(job.done);
        let detail = job.size.map_or(done.clone(), |all| format!("{done} / {}", size(all)));
        let text = match (&job.folder, percent) {
            (Some(folder), _) if folder.counted => tr!("{}% · {} / {} files", percent.unwrap_or(0), folder.done, folder.files),
            (Some(_), _) if running => tr("Counting files…").into(),
            (_, Some(percent)) => format!("{percent}% · {done}"),
            _ => done,
        };
        let detail = match &job.folder {
            Some(folder) if folder.counted => folder_detail(folder, detail),
            _ => detail,
        };
        let part = job.size.filter(|size| *size > 0 && job.state != JobState::Done).map_or(percent.unwrap_or(0) as f32 / 100.0, |size| job.shown as f32 / size as f32);
        let (r, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 0.0, t.chrome);
        crate::classic::bevel(ui, r, true);
        let inside = r.shrink(2.0);
        let mut done = inside;
        done.set_width(inside.width() * part.clamp(0.0, 1.0));
        let mut left = inside;
        left.min.x = done.right();
        ui.painter().rect_filled(done, 0.0, t.accent);
        for (clip, color) in [(done, t.accent_text), (left, t.text)] {
            ui.painter().with_clip_rect(ui.clip_rect().intersect(clip)).text(r.center(), egui::Align2::CENTER_CENTER, &text, egui::FontId::proportional(12.0), color);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, &text));
        crate::automation::mark(&response, &format!("transfers.item.{}.progress", job.id));
        response.on_hover_text(detail);
    });
    row.col(|ui| {
        let state = state_text(job);
        let status = match (&job.origin, job.unseen) {
            (Some(origin), true) => format!("• {state} · {origin}"),
            (Some(origin), false) => format!("{state} · {origin}"),
            (None, _) => state,
        };
        let color = match job.state {
            _ if selected => t.accent_text,
            JobState::Failed(_) => t.danger,
            JobState::TargetExists | JobState::Waiting => t.warning,
            _ if job.retry.is_some() || job.stalled.is_some() => t.warning,
            _ => t.text,
        };
        // The reason for another try has no room in the table.
        let hint = match (&job.retry, &job.note) { (Some(_), Some(why)) => format!("{status}\n{why}"), _ => status.clone() };
        ui.add(egui::Label::new(RichText::new(status).color(color)).truncate()).on_hover_text(hint);
    });
    row.col(|ui| {
        if running { ui.add(egui::Label::new(format!("{}/s", size(job.speed as u64))).truncate()); }
    });
    row.col(|ui| {
        if let Some(left) = job.seconds_left().filter(|_| running) { ui.add(egui::Label::new(time_left(left)).truncate()).on_hover_text(tr("About this long until it is done")); }
    });
    shown.expect("the column with the name is always drawn")
}

fn room_line(job: &Job, folder: &FolderInfo) -> String {
    let size = crate::widgets::human_size;
    let place = if job.lands_here() { tr("on this computer") } else { tr("on the server") };
    let free = match folder.free { Some(free) => format!("{} free {place}", size(free)), None => tr!("free space {place} is not known", place) };
    format!("{}/: {}, {} · {free}", job.destination_name(), tr!("{n} file" | "{n} files" % folder.files), size(folder.needed))
}

fn folder_detail(folder: &FolderInfo, size: String) -> String {
    let mut text = tr!("{size}\n{} of {} files", folder.done, folder.files, size);
    for (count, what) in [(folder.exists, tr("exist already")), (folder.failed, tr("failed")), (folder.corrected, tr("scripts got Linux line endings")), (folder.skipped, tr("left out (links and special files)")), (folder.renamed, tr("names changed because Windows cannot store them"))] {
        if count > 0 { text += &format!("\n{count} {what}"); }
    }
    for example in &folder.examples { text += &format!("\n{example}"); }
    text
}

// Here and not with the types: what the queue itself says is read by agents too.
impl IfExists {
    pub(super) fn anchor(self) -> &'static str {
        match self { Self::Ask => "ask", Self::Overwrite => "overwrite", Self::Fail => "fail" }
    }
    pub fn label(self) -> &'static str {
        match self {
            IfExists::Ask => tr("Ask if file exists"),
            IfExists::Overwrite => tr("Overwrite if file exists"),
            IfExists::Fail => tr("Fail if file exists"),
        }
    }
}

impl JobState {
    pub fn label(&self) -> String {
        match self {
            JobState::Queued => tr("Queued").into(),
            JobState::Paused => tr("Paused").into(),
            JobState::Running => tr("Transferring").into(),
            JobState::Waiting => tr("Waits for the connection").into(),
            JobState::Done => tr("Done").into(),
            JobState::Failed(e) => tr!("Failed: {e}", e = crate::i18n::shown(e)),
            JobState::TargetExists => tr("Target exists").into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_left_is_told_in_steps_one_can_read() {
        for (seconds, text) in [(0, "5 s"), (4, "5 s"), (31, "35 s"), (59, "60 s"), (60, "1 min"), (100, "2 min"), (3599, "60 min"), (3600 + 125, "1 h 02 min"), (90_000, "1 d 1 h")] {
            assert_eq!(time_left(seconds), text, "{seconds}");
        }
    }

    #[test]
    fn small_files_count_with_the_time_they_take_and_not_only_with_their_bytes() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        // Empty files, 100 of 1000 done each second.
        let sum = |done: u64| Sum { running: 3, done: done * PER_FILE, left: Some((1000 - done) * PER_FILE), ..Sum::default() };
        let mut pace = Pace::default();
        assert_eq!(pace.left(at(0), &sum(0)), None, "nothing is known at the start");
        assert_eq!(pace.left(at(2), &sum(200)), Some(8));
        assert_eq!(pace.left(at(2) + Duration::from_millis(900), &sum(290)), Some(8), "the text stands still for a second");
        assert_eq!(pace.left(at(5), &sum(500)), Some(5));
        let unknown = Sum { left: None, ..sum(700) };
        assert_eq!(pace.left(at(7), &unknown), None);
        // The finished ones were cleared from the list.
        assert_eq!(pace.left(at(9), &sum(0)), None);
        assert_eq!(pace.left(at(11), &sum(100)), Some(18));
    }

    #[test]
    fn a_newer_file_is_named_and_an_unknown_one_admitted() {
        let facts = |size, modified| Some(Facts { size, modified });
        let (old, new) = (facts(2048, Some(1_700_000_000)), facts(10, Some(1_700_000_060)));
        let (then, now) = (date_label(Some(1_700_000_000)), date_label(Some(1_700_000_060)));
        assert_eq!(Facts::lines([new, old]), [format!("10 B · {now} · newer"), format!("2.0 KiB · {then}")]);
        assert_eq!(Facts::lines([old, new]), [format!("2.0 KiB · {then}"), format!("10 B · {now} · newer")]);
        assert_eq!(Facts::lines([old, old]), [format!("2.0 KiB · {then}"), format!("2.0 KiB · {then} · the same as the source")]);
        assert_eq!(Facts::lines([None, facts(10, None)]), ["Size and date are not known.", "10 B"]);
    }
}

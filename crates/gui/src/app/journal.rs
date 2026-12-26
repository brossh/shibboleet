//! The window with the work journal of AI agents: look, search, report.

use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::{shown, tr};
use super::*;
use crate::buttons::Button;
use crate::core::journal::{self, Entry};
use crate::{dialogs, icons};
use chrono::{Days, Local, NaiveDate};
use std::sync::mpsc;

/// The files are read again at most this often while agents work.
const AGAIN: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Period { Today, Week, Month, All }

impl Period {
    const ALL: [Self; 4] = [Self::Today, Self::Week, Self::Month, Self::All];

    fn label(self) -> &'static str {
        match self { Self::Today => tr("Today"), Self::Week => tr("7 days"), Self::Month => tr("30 days"), Self::All => tr("Everything") }
    }

    fn from(self) -> NaiveDate {
        let today = Local::now().date_naive();
        match self {
            Self::Today => today,
            Self::Week => today - Days::new(6),
            Self::Month => today - Days::new(29),
            Self::All => NaiveDate::MIN,
        }
    }
}

pub(super) struct JournalWindow {
    pub open: bool,
    period: Period,
    entries: Vec<Entry>,
    servers: Vec<String>,
    cut: bool,
    /// What the entries were read for: the period and the state of the activity list.
    read: Option<(Period, u64)>,
    /// The period of the entries that are shown.
    shown: Option<Period>,
    reading: Option<(Period, u64, mpsc::Receiver<(Vec<Entry>, bool)>)>,
    read_at: Option<Instant>,
    /// What the filter lets through, until the filter or the entries change.
    filtered: Option<(Filter, std::sync::Arc<Vec<Entry>>)>,
    words: String,
    server: String,
    problems: bool,
    selected: Option<String>,
    note: String,
    save: crate::file_pick::Picker,
    save_csv: bool,
    delete: bool,
    error: Option<String>,
}

/// The words, the server, and whether only problems count.
type Filter = (String, String, bool);

impl Default for JournalWindow {
    fn default() -> Self {
        Self {
            open: false, period: Period::Today, entries: Vec::new(), servers: Vec::new(), cut: false, read: None, shown: None, reading: None, read_at: None, filtered: None, words: String::new(), server: String::new(),
            problems: false, selected: None, note: String::new(), save: Default::default(), save_csv: false, delete: false, error: None,
        }
    }
}

impl JournalWindow {
    fn visible(&mut self) -> std::sync::Arc<Vec<Entry>> {
        let filter = (self.words.clone(), self.server.clone(), self.problems);
        if let Some((_, entries)) = self.filtered.as_ref().filter(|(old, _)| *old == filter) { return entries.clone(); }
        let entries = std::sync::Arc::new(self.entries.iter().filter(|e| (!self.problems || e.failed())
            && (self.server.is_empty() || e.server == self.server) && e.matches(&self.words)).cloned().collect::<Vec<_>>());
        self.filtered = Some((filter, entries.clone()));
        entries
    }

    /// Read the files in the background when there is something new in them.
    fn refresh(&mut self, ctx: &egui::Context, core: &std::sync::Arc<crate::core::Core>, revision: u64) {
        if let Some((period, revision, answer)) = &self.reading {
            match answer.try_recv() {
                Ok((entries, cut)) => {
                    let servers: std::collections::BTreeSet<&str> = entries.iter().map(|e| e.server.as_str()).filter(|s| !s.is_empty()).collect();
                    self.servers = servers.into_iter().map(str::to_owned).collect();
                    (self.shown, self.read, self.cut) = (Some(*period), Some((*period, *revision)), cut);
                    (self.entries, self.filtered, self.reading) = (entries, None, None);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.reading = None,
            }
        }
        let wanted = (self.period, revision);
        // What the person asks for comes at once, the steps of an agent can wait.
        let asked = self.read.is_none_or(|(period, _)| period != self.period);
        if self.read == Some(wanted) || self.reading.as_ref().is_some_and(|(period, ..)| *period == self.period) { return; }
        if let Some(left) = self.read_at.and_then(|at| AGAIN.checked_sub(at.elapsed())).filter(|_| !asked) { ctx.request_repaint_after(left); return; }
        let (send, receive) = mpsc::channel();
        self.read_at = Some(Instant::now());
        self.reading = Some((self.period, revision, receive));
        let (dir, from, ctx) = (core.journal_dir(), self.period.from(), ctx.clone());
        core.runtime().spawn_blocking(move || {
            let _ = send.send(journal::read(&dir, from, NaiveDate::MAX));
            ctx.request_repaint();
        });
    }

    /// After a change by the person: what is being read now may be too old.
    fn read_again(&mut self) { (self.read, self.reading) = (None, None); }

    fn period_text(&self) -> String {
        let today = Local::now().date_naive();
        let from = match self.period {
            Period::All => self.entries.first().and_then(Entry::when).map_or(today, |t| t.date_naive()),
            period => period.from(),
        };
        if from == today { today.to_string() } else { format!("{from} to {today}") }
    }
}

impl BrosshApp {
    pub(super) fn open_journal(&mut self) {
        self.journal.open = true;
        self.journal.read_again();
    }

    pub(super) fn journal_window(&mut self, ctx: &egui::Context) {
        if let Some(Some(path)) = self.journal.save.take() {
            let entries = self.journal.visible();
            let bytes = if self.journal.save_csv { journal::csv(&entries) } else { Ok(journal::markdown(&entries, &self.journal.period_text()).into_bytes()) };
            match bytes.and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string())) {
                Ok(()) => { self.journal.error = None; self.log(LogLevel::Info, tr!("Saved the report to {}.", path.display())); }
                Err(e) => self.journal.error = Some(tr!("Could not save {}: {e}", path.display(), e)),
            }
        }
        if !self.journal.open { return; }
        let revision = self.core.agent_activity_revision();
        self.journal.refresh(ctx, &self.core, revision);
        let mut open = true;
        dialogs::Dialog::new(tr("Work journal")).id(egui::Id::unique("work-journal")).open(&mut open)
            .default_size([860.0, 560.0]).show(ctx, |ui| self.journal_contents(ui));
        self.journal.open = open;
        if self.journal.delete { self.journal_delete(ctx); }
    }

    fn journal_contents(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let (on, broken) = self.core.journal_state();
        if !on {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("The journal is off: new work of agents is not recorded.")).color(t.warning));
                if crate::automation::named(ui.add(Button::new(icons::CHECK, tr("Turn on"))), "app.journal.journal_contents.turn_on").clicked() { self.set_journal(true); }
            });
        }
        for error in [broken, self.journal.error.clone()].into_iter().flatten() {
            crate::automation::problem(&ui.colored_label(t.danger, shown(error)));
        }
        let j = &mut self.journal;
        ui.horizontal_wrapped(|ui| {
            for period in Period::ALL { crate::automation::named(ui.selectable_value(&mut j.period, period, period.label()), &format!("journal.period.{period:?}").to_ascii_lowercase()); }
            ui.separator();
            if !j.server.is_empty() && !j.servers.contains(&j.server) { j.server.clear(); }
            let mut server = j.server.clone();
            crate::automation::combo(egui::ComboBox::from_id_salt("journal-server").width(170.0)
                .selected_text(if server.is_empty() { tr("All servers") } else { &server }).show_styled(ui, |ui| {
                    crate::automation::named(ui.selectable_value(&mut server, String::new(), tr("All servers")), "journal.servers.all");
                    for name in &j.servers { crate::automation::named(ui.selectable_value(&mut server, name.clone(), name), &format!("journal.server.{:x}", crate::automation::key(name))); }
                }), "journal.server");
            j.server = server;
            crate::automation::check(crate::classic::checkbox(ui, &mut j.problems, tr("Only problems")), "app.journal.journal_contents.problems");
            crate::automation::field(ui.add(egui::TextEdit::singleline(&mut j.words).hint_text(tr("Search")).desired_width(ui.available_width().clamp(90.0, 220.0))), "app.journal.journal_contents.words");
        });
        let visible = j.visible();
        let current = j.shown == Some(j.period);
        let failed = visible.iter().filter(|e| e.failed()).count();
        ui.horizontal(|ui| {
            let count = visible.iter().filter(|e| !e.is_note()).count();
            ui.label(RichText::new(tr!("{n} action" | "{n} actions" % count)).color(t.text_dim));
            if failed > 0 { ui.label(RichText::new(tr!("{failed} failed", failed)).color(t.danger)); }
            if j.cut { ui.label(RichText::new(tr("Older entries are not shown; choose a shorter period.")).color(t.warning)); }
        });
        let below = if j.selected.is_some() { 230.0 } else { 84.0 };
        let height = (ui.available_height() - below).max(120.0);
        let row = ui.text_style_height(&egui::TextStyle::Monospace) + 8.0;
        let list = Frame::new().fill(t.field).inner_margin(Margin::same(4)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if visible.is_empty() {
                ui.set_min_height(height);
                dialogs::description(ui, if !current { tr("Reading the journal…") } else if j.entries.is_empty() { tr("Nothing was recorded in this period.") } else { tr("Nothing matches the filter.") });
                return;
            }
            egui::ScrollArea::vertical().id_salt("journal-rows").auto_shrink([false, false]).max_height(height).stick_to_bottom(true)
                .show_rows(ui, row, visible.len(), |ui, range| {
                    for e in &visible[range] { journal_row(ui, &t, e, row, j.period == Period::Today, &mut j.selected); }
                }).anchor(ui, "journal.list");
        });
        crate::classic::bevel(ui, list.response.rect, true);
        if let Some(e) = j.selected.as_ref().and_then(|id| visible.iter().find(|e| &e.id == id)) {
            journal_details(ui, &t, e);
        } else {
            j.selected = None;
        }
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 110.0).max(80.0);
            let note = crate::automation::field(ui.add_enabled(on, egui::TextEdit::singleline(&mut j.note).hint_text(tr("Add your own note to the journal")).desired_width(width)), "app.journal.journal_contents.note");
            let enter = note.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (crate::automation::named(ui.add_enabled(on && !j.note.trim().is_empty(), Button::new(icons::PLUS, tr("Add note"))), "app.journal.journal_contents.add_note").clicked() || enter) && !j.note.trim().is_empty() {
                match self.core.journal_note(&j.note) {
                    Ok(()) => { j.note.clear(); j.error = None; }
                    Err(e) => j.error = Some(e),
                }
                j.read_again();
            }
        });
        dialogs::footer(ui, |ui| {
            let ready = current && !visible.is_empty() && !j.save.busy();
            let day = Local::now().format("%Y-%m-%d");
            if crate::automation::named(ui.add_enabled(ready, dialogs::primary(ui, icons::EXPORT, tr("Save report…"))), "app.journal.journal_contents.save_report").on_hover_text(tr("What is listed above, as a readable document")).clicked() {
                j.save_csv = false;
                j.save.start(ui.ctx(), crate::file_pick::PickKind::Save, tr("Save the report"), (tr("Markdown"), &["md"]), &format!("agent-report-{day}.md"));
            }
            if crate::automation::named(ui.add_enabled(ready, Button::new(icons::TABLE_COLUMNS, tr("Save table…"))), "app.journal.journal_contents.save_table").on_hover_text(tr("The same as CSV for a spreadsheet")).clicked() {
                j.save_csv = true;
                j.save.start(ui.ctx(), crate::file_pick::PickKind::Save, tr("Save the table"), ("CSV", &["csv"]), &format!("agent-report-{day}.csv"));
            }
            if crate::automation::named(ui.add(Button::new(icons::TRASH, tr("Delete journal…"))), "app.journal.journal_contents.delete_journal").clicked() { j.delete = true; }
        });
    }

    fn set_journal(&mut self, on: bool) {
        let mut settings = self.core.app_settings();
        settings.agent_journal = on;
        match self.core.update_app_settings(settings) {
            Ok(saved) => self.settings = saved,
            Err(e) => self.journal.error = Some(e),
        }
    }

    fn journal_delete(&mut self, ctx: &egui::Context) {
        let (mut yes, mut no, mut open) = (false, false, true);
        dialogs::Dialog::new(tr("Delete journal")).id(egui::Id::unique("journal-delete")).open(&mut open).resizable(false).show(ctx, |ui| {
            ui.label(tr("Delete every entry of the work journal from this computer, for all days? This cannot be undone. Saved reports stay."));
            let (action, cancel) = dialogs::confirm(ui, dialogs::danger(ui, icons::TRASH, tr("Delete")), true);
            (yes, no) = (action.clicked(), cancel.clicked());
        });
        if yes {
            self.journal.error = journal::delete(&self.core.journal_dir()).err();
            self.journal.read_again();
        }
        self.journal.delete = open && !yes && !no;
    }
}

/// What a person or an agent wrote; everything else is a sentence of Shibboleet.
fn own_words(e: &Entry) -> bool { e.is_note() || matches!(e.kind.as_str(), "Command" | "Terminal" | "Message") }

fn outcome(e: &Entry) -> String { shown(e.outcome()) }

fn journal_row(ui: &mut Ui, t: &Tokens, e: &Entry, height: f32, today: bool, selected: &mut Option<String>) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height - ui.spacing().item_spacing.y), Sense::click());
    let on = selected.as_deref() == Some(&e.id);
    let line = crate::core::command_risk::display_safe(e.action.lines().next().unwrap_or_default());
    let line = if own_words(e) { line } else { super::agents::change(&line) };
    let outcome = outcome(e);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, format!("{line}, {outcome}")));
    crate::automation::mark(&response, &format!("journal.item.{:x}", crate::automation::key(&e.id)));
    if on || response.hovered() { ui.painter().rect_filled(rect, 0.0, if on { t.accent_soft } else { t.card }); }
    let ink = |color| if on { t.accent_text } else { color };
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(4.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    let time = e.when().map(|at| at.format(if today { "%H:%M:%S" } else { "%m-%d %H:%M" }).to_string()).unwrap_or_default();
    ui.add(egui::Label::new(RichText::new(time).monospace().color(ink(t.text_dim))).selectable(false));
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let color = if e.failed() { t.danger } else if e.unfinished() { t.warning } else { t.text_dim };
        ui.add(egui::Label::new(RichText::new(outcome).small().color(ink(color))).selectable(false));
        if !e.server.is_empty() { ui.add(egui::Label::new(RichText::new(&e.server).small().color(ink(t.text_dim))).selectable(false)); }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let mut text = RichText::new(line).color(ink(if e.is_note() { t.accent } else { t.text }));
            if e.kind == "Command" { text = text.monospace(); }
            ui.add(egui::Label::new(text).selectable(false).truncate());
        });
    });
    if response.clicked() { *selected = (!on).then(|| e.id.clone()); }
}

fn journal_details(ui: &mut Ui, t: &Tokens, e: &Entry) {
    use crate::core::command_risk::display_all;
    egui::ScrollArea::vertical().id_salt("journal-details").max_height(138.0).auto_shrink([false, true]).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(if own_words(e) { display_all(&e.action) } else { super::agents::change(&display_all(&e.action)) }).monospace()).wrap());
        let mut facts = vec![e.when().map(|at| at.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default(), tr!("by {}", display_all(&e.agent))];
        if !e.server.is_empty() { facts.push(e.server.clone()); }
        if !e.is_note() { facts.push(outcome(e)); }
        if !journal::duration(e.took_ms).is_empty() { facts.push(agents::duration(Duration::from_millis(e.took_ms))); }
        if e.allowed { facts.push(tr("you allowed it").into()); }
        ui.label(RichText::new(facts.join(" · ")).small().color(t.text_dim));
        if !e.reason.is_empty() { ui.label(RichText::new(tr!("Reason: {}", agents::reason_text(&e.reason))).color(t.text_dim)); }
        if !e.note.is_empty() { ui.add(egui::Label::new(RichText::new(if e.failed() { shown(display_all(&e.note)) } else { display_all(&e.note) }).monospace().color(if e.failed() { t.danger } else { t.text })).wrap()); }
    }).anchor(ui, "journal.details");
}

//! One command on several servers: the person picks connected servers, equal answers are
//! shown once, and whatever failed or differs stands first.

use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;
use crate::buttons::Button;
use crate::core::command_risk::{classify, display_all, Risk};
use crate::{dialogs, icons};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// What is kept of one answer; the rest is counted and left out.
const OUTPUT_LIMIT: usize = 256 * 1024;
const AT_ONCE: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Running,
    Done { exit: Option<u32>, text: String },
    Failed(String),
}

impl Outcome {
    fn failed(&self) -> bool {
        !matches!(self, Self::Running | Self::Done { exit: Some(0), .. })
    }

    fn title(&self) -> String {
        match self {
            Self::Running => tr("waiting for the answer").into(),
            Self::Done { exit: Some(0), text } if text.trim().is_empty() => tr("done, nothing printed").into(),
            Self::Done { exit: Some(0), .. } => "done".into(),
            Self::Done { exit: Some(code), .. } => tr!("exit status {code}", code),
            Self::Done { exit: None, .. } => tr("ended without an exit status").into(),
            Self::Failed(why) => why.clone(),
        }
    }

    fn text(&self) -> &str {
        match self { Self::Done { text, .. } => text, _ => "" }
    }
}

struct Run {
    command: String,
    started: Instant,
    stop: CancellationToken,
    results: Arc<std::sync::Mutex<BTreeMap<String, Outcome>>>,
}

impl Run {
    fn results(&self) -> BTreeMap<String, Outcome> {
        self.results.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

pub(super) struct RunMany {
    pub open: bool,
    /// Typing belongs to the command, not to the terminal behind this window.
    focus: bool,
    command: String,
    seconds: u64,
    picked: BTreeSet<String>,
    confirm: Option<String>,
    run: Option<Run>,
}

impl Default for RunMany {
    fn default() -> Self {
        Self { open: false, focus: false, command: String::new(), seconds: 60, picked: BTreeSet::new(), confirm: None, run: None }
    }
}

/// What a server printed, line by line, with its errors last.
fn answer(stdout: &[u8], stderr: &[u8]) -> String {
    let (mut text, errors) = (crate::shell_cwd::plain_lines(stdout), crate::shell_cwd::plain_lines(stderr));
    if !errors.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') { text.push('\n'); }
        text.push_str(&errors);
    }
    text
}

struct Group { names: Vec<String>, outcome: Outcome }

/// Equal answers together; failures first, then the answers fewer servers gave.
fn groups(results: &BTreeMap<String, Outcome>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for (name, outcome) in results {
        match groups.iter_mut().find(|g| g.outcome == *outcome) {
            Some(group) => group.names.push(name.clone()),
            None => groups.push(Group { names: vec![name.clone()], outcome: outcome.clone() }),
        }
    }
    groups.sort_by_key(|g| (!g.outcome.failed(), g.outcome == Outcome::Running, g.names.len()));
    groups
}

/// Lines that only some of the servers printed, with the servers that did. This finds the
/// one that differs in `key=value` answers without knowing anything about the command.
fn differences(results: &BTreeMap<String, Outcome>) -> Vec<(String, Vec<String>)> {
    let mut lines: Vec<(String, Vec<String>)> = Vec::new();
    let mut place = std::collections::HashMap::new();
    let answers: Vec<_> = results.iter().filter(|(_, o)| matches!(o, Outcome::Done { exit: Some(0), .. })).collect();
    if answers.len() < 2 { return Vec::new(); }
    for (name, outcome) in &answers {
        for line in outcome.text().lines().take(500).map(str::trim).filter(|line| !line.is_empty()) {
            let at = *place.entry(line.to_owned()).or_insert_with(|| { lines.push((line.to_owned(), Vec::new())); lines.len() - 1 });
            if lines[at].1.last() != Some(*name) { lines[at].1.push((*name).clone()); }
        }
    }
    lines.retain(|(_, names)| names.len() < answers.len());
    // Lines of one server only, such as its address, say little when every server has its own.
    if lines.iter().any(|(_, names)| names.len() > 1) { lines.sort_by_key(|(_, names)| std::cmp::Reverse(names.len())); }
    lines.truncate(200);
    lines
}

fn report(command: &str, results: &BTreeMap<String, Outcome>) -> String {
    let mut text = format!("$ {command}\n");
    for group in groups(results) {
        text.push_str(&format!("\n== {} ({}) ==\n", group.names.join(", "), group.outcome.title()));
        if !group.outcome.text().is_empty() {
            text.push_str(group.outcome.text().trim_end());
            text.push('\n');
        }
    }
    text
}

fn servers(count: usize) -> String {
    tr!("{n} server" | "{n} servers" % count)
}

impl BrosshApp {
    pub(super) fn open_run_many(&mut self, picked: Vec<String>) {
        self.run_many.open = true;
        self.run_many.focus = true;
        if !picked.is_empty() { self.run_many.picked = picked.into_iter().collect(); }
    }

    #[cfg(test)]
    pub(super) fn run_many_command(&mut self, command: &str) {
        self.run_many.command = command.into();
    }

    fn run_on_many(&mut self, ctx: &egui::Context) {
        let command = self.run_many.command.trim().to_owned();
        let sessions: Vec<_> = self.run_many.picked.iter()
            .filter_map(|name| self.live_session_for(name).map(|live| (name.clone(), live.session.clone()))).collect();
        if command.is_empty() || sessions.is_empty() { return; }
        if let Some(run) = self.run_many.run.take() { run.stop.cancel(); }
        let results: Arc<std::sync::Mutex<BTreeMap<_, _>>> = Arc::new(std::sync::Mutex::new(
            sessions.iter().map(|(name, _)| (name.clone(), Outcome::Running)).collect()));
        let stop = CancellationToken::new();
        let limit = Duration::from_secs(self.run_many.seconds.max(1));
        let queue = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        for (name, session) in sessions {
            let (command, results, stop, ctx, queue) = (command.clone(), results.clone(), stop.clone(), ctx.clone(), queue.clone());
            self.core.runtime().spawn(async move {
                let turn = tokio::select! { turn = queue.acquire() => turn.is_ok(), _ = stop.cancelled() => false };
                let outcome = if !turn { Outcome::Failed(tr("stopped before it started").into()) } else {
                    let late = std::sync::atomic::AtomicBool::new(false);
                    let end = async { tokio::select! { _ = tokio::time::sleep(limit) => late.store(true, std::sync::atomic::Ordering::Release), _ = stop.cancelled() => {} } };
                    match session.exec_until(&command, OUTPUT_LIMIT, end).await {
                        Ok(_) if late.load(std::sync::atomic::Ordering::Acquire) => Outcome::Failed(tr!("no answer in {} s, stopped", limit.as_secs())),
                        Ok(_) if stop.is_cancelled() => Outcome::Failed("stopped".into()),
                        Ok((out, dropped)) => {
                            let mut text = answer(&out.stdout, &out.stderr);
                            if dropped > 0 { text.push_str(&tr!("\n[{} more left out]", crate::widgets::human_size(dropped as u64))); }
                            Outcome::Done { exit: out.exit_status, text }
                        }
                        Err(e) => Outcome::Failed(e.to_string()),
                    }
                };
                results.lock().unwrap_or_else(|p| p.into_inner()).insert(name, outcome);
                ctx.request_repaint();
            });
        }
        self.run_many.run = Some(Run { command, started: Instant::now(), stop, results });
    }

    pub(super) fn run_many_window(&mut self, ctx: &egui::Context) {
        if !self.run_many.open { return; }
        let t = Tokens::get(ctx);
        let mut names: Vec<(String, bool)> = self.park_rows.iter().filter(|row| !row.unsaved)
            .map(|row| (row.profile_name.clone(), self.live_session_for(&row.profile_name).is_some())).collect();
        names.sort_by(|a, b| (!a.1, a.0.to_lowercase()).cmp(&(!b.1, b.0.to_lowercase())));
        self.run_many.picked.retain(|name| names.iter().any(|(n, _)| n == name));
        let ready: Vec<String> = names.iter().filter(|(n, live)| *live && self.run_many.picked.contains(n)).map(|(n, _)| n.clone()).collect();
        let away: Vec<String> = names.iter().filter(|(n, live)| !*live && self.run_many.picked.contains(n)).map(|(n, _)| n.clone()).collect();
        let results = self.run_many.run.as_ref().map(Run::results).unwrap_or_default();
        let running = results.values().any(|o| *o == Outcome::Running);
        if running { ctx.request_repaint_after(Duration::from_millis(500)); }
        let (mut open, mut start, mut stop, mut connect) = (true, false, false, false);
        dialogs::Dialog::new(tr("Run on several servers")).id(egui::Id::unique("run-many")).open(&mut open)
            .default_width(780.0).resizable(true).show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(220.0);
                        ui.strong(tr("Servers"));
                        ui.horizontal(|ui| {
                            if crate::automation::named(ui.add(Button::new(icons::CHECK, tr("All connected"))), "app.run_many.run_many_window.all_connected").clicked() {
                                self.run_many.picked = names.iter().filter(|(_, live)| *live).map(|(n, _)| n.clone()).collect();
                            }
                            if crate::automation::named(ui.add_enabled(!self.run_many.picked.is_empty(), Button::new(icons::XMARK, tr!("choose" => "None"))), "run_many.clear").clicked() { self.run_many.picked.clear(); }
                        });
                        egui::ScrollArea::vertical().id_salt("run-many-servers").max_height(330.0).auto_shrink([false, true]).show(ui, |ui| {
                            if names.is_empty() { ui.weak(tr("No profiles yet.")); }
                            for (name, live) in &names {
                                let mut on = self.run_many.picked.contains(name);
                                let mut text = RichText::new(name);
                                if self.protected.contains(name) { text = text.color(t.danger); } else if !live { text = text.color(t.text_dim); }
                                let row = crate::automation::check(crate::classic::checkbox(ui, &mut on, text), &format!("run_many.target.{:x}", crate::automation::key(name)));
                                crate::automation::value(&row, name);
                                let state = if *live { tr("Connected") } else { tr("Not connected") };
                                let row = row.on_hover_text(if self.protected.contains(name) { tr!("{state}\nProtected server", state) } else { state.to_owned() });
                                if row.changed() {
                                    if on { self.run_many.picked.insert(name.clone()); } else { self.run_many.picked.remove(name); }
                                }
                            }
                        }).anchor(ui, "run_many.targets");
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        let label = ui.strong(tr("Command")).id;
                        let command = crate::automation::field(ui.add(egui::TextEdit::multiline(&mut self.run_many.command).font(egui::TextStyle::Monospace)
                            .desired_rows(2).desired_width(f32::INFINITY).hint_text("uptime")), "app.run_many.run_many_window.command").labelled_by(label);
                        if std::mem::take(&mut self.run_many.focus) { command.request_focus(); }
                        ui.weak(tr("Runs once on each chosen server, outside the open terminals. It cannot answer questions, so use options such as -y or sudo -n."));
                        if !away.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                crate::automation::problem(&ui.colored_label(t.warning, tr!("Not connected, will be left out: {}", away.join(", "))));
                                connect = crate::automation::named(ui.add(Button::new(icons::SIGN_IN, tr("Connect them"))), "app.run_many.run_many_window.connect_them").clicked();
                            });
                        }
                        ui.horizontal(|ui| {
                            let text = if ready.is_empty() { tr("Run").into() } else { tr!("Run on {}", servers(ready.len())) };
                            let can = !running && !ready.is_empty() && !self.run_many.command.trim().is_empty();
                            start = crate::automation::named(ui.add_enabled(can, dialogs::primary(ui, icons::TERMINAL, &text)), "run_many.submit").clicked();
                            if running { stop = crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Stop"))), "app.run_many.run_many_window.stop").clicked(); }
                            let id = ui.label(tr("Give up after")).id;
                            crate::automation::field(ui.add(egui::DragValue::new(&mut self.run_many.seconds).range(1..=3600).suffix(tr(" s"))), "app.run_many.run_many_window.seconds").labelled_by(id);
                        });
                        ui.separator();
                        match &self.run_many.run {
                            None => { ui.weak(tr("The answers appear here. Servers that answer the same are shown together, failures first.")); }
                            Some(run) => if let Some(names) = answers(ui, &t, run, &results) { self.run_many.picked = names.into_iter().collect(); self.run_many.focus = true; },
                        }
                    });
                });
            });
        self.run_many.open = open;
        if connect { for name in away { self.connect(&name, None); } }
        if stop { if let Some(run) = &self.run_many.run { run.stop.cancel(); } }
        if start {
            match classify(self.run_many.command.trim()) {
                Risk::Safe => self.run_on_many(ctx),
                Risk::Dangerous(reason) => self.run_many.confirm = Some(reason),
            }
        }
        self.confirm_run_many(ctx, &ready);
    }

    fn confirm_run_many(&mut self, ctx: &egui::Context, ready: &[String]) {
        let Some(reason) = self.run_many.confirm.clone() else { return; };
        let (mut yes, mut no, mut open) = (false, false, true);
        dialogs::Dialog::new(tr!("Run this on {}?", servers(ready.len()))).id(egui::Id::unique("run-many-confirm"))
            .open(&mut open).default_width(560.0).show(ctx, |ui| {
                ui.add(egui::Label::new(RichText::new(display_all(self.run_many.command.trim())).monospace()).wrap());
                ui.label(tr!("Why Shibboleet asks: {reason}", reason = crate::i18n::shown(reason)));
                ui.strong(tr("Servers:"));
                egui::ScrollArea::vertical().id_salt("run-many-list").max_height(180.0).show(ui, |ui| {
                    for name in ready {
                        if self.protected.contains(name) { crate::widgets::protected_line(ui, name); } else { ui.label(name); }
                    }
                }).anchor(ui, "run_many.confirm");
                let (action, cancel) = dialogs::footer(ui, |ui| {
                    let action = crate::automation::named(ui.add_enabled(!ready.is_empty(), dialogs::danger(ui, icons::TERMINAL, tr("Run everywhere"))), "app.run_many.confirm_run_many.run_everywhere");
                    (action, crate::automation::named(ui.add(dialogs::secondary(tr("Do not run"))), "app.run_many.confirm_run_many.do_not_run"))
                }).inner;
                (yes, no) = (action.clicked(), cancel.clicked());
            });
        if yes || no || !open { self.run_many.confirm = None; }
        if yes { self.run_on_many(ctx); }
    }
}

fn answers(ui: &mut Ui, t: &Tokens, run: &Run, results: &BTreeMap<String, Outcome>) -> Option<Vec<String>> {
    let mut choose = None;
    let waiting = results.values().filter(|o| **o == Outcome::Running).count();
    let failed = results.values().filter(|o| o.failed()).count();
    ui.horizontal(|ui| {
        let state = match (waiting, failed) {
            (0, 0) => tr!("Done on {}", servers(results.len())),
            (0, failed) => tr!("{failed} of {} failed", results.len(), failed),
            (waiting, 0) => tr!("Waiting for {waiting} of {} · {} s", results.len(), run.started.elapsed().as_secs(), waiting),
            (waiting, failed) => tr!("Waiting for {waiting} of {} · {failed} failed", results.len(), waiting, failed),
        };
        crate::automation::text(&ui.label(RichText::new(state).strong().color(if failed > 0 { t.danger } else { t.text })), "run_many.state");
        if crate::automation::named(ui.add(Button::new(icons::COPY, tr("Copy all answers"))), "app.run_many.answers.copy_all_answers").clicked() { ui.ctx().copy_text(report(&run.command, results)); }
    });
    egui::ScrollArea::vertical().id_salt("run-many-answers").max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
        for group in groups(results) {
            let color = if group.outcome.failed() { t.danger } else { t.text };
            let key = crate::automation::key(&group.names);
            ui.horizontal_wrapped(|ui| {
                if results.len() > 1 && group.names.len() < results.len()
                    && crate::automation::named(ui.add(Button::icon(icons::CHECK, tr("Choose only these servers"))), &format!("run_many.answer.{key:x}.choose")).on_hover_text(tr("Choose only these servers for the next command")).clicked() {
                    choose = Some(group.names.clone());
                }
                let state = if group.outcome == Outcome::Running { "running" } else if group.outcome.failed() { "failed" } else { "done" };
                crate::automation::text(&ui.label(RichText::new(group.names.join(", ")).strong().color(color)), &format!("run_many.answer.{key:x}.servers.{state}"));
                ui.weak(match group.names.len() {
                    1 => group.outcome.title(),
                    count => tr!("{} · {count} servers, the same answer", group.outcome.title(), count),
                });
            });
            let text = group.outcome.text().trim_end();
            if !text.is_empty() {
                crate::widgets::command_well(ui, &t, |ui| {
                    ui.set_min_width(ui.available_width());
                    // The window shows a part; everything is in the copied report.
                    let mut shown: String = text.lines().take(200).collect::<Vec<_>>().join("\n");
                    if text.lines().count() > 200 { shown.push_str(tr("\n… (the rest is in the copied answers)")); }
                    crate::automation::text(&ui.add(egui::Label::new(RichText::new(shown).monospace()).wrap()), &format!("run_many.answer.{key:x}.text"));
                });
            }
            ui.add_space(4.0);
        }
        let differ = if waiting == 0 { differences(results) } else { Vec::new() };
        if !differ.is_empty() {
            let lines = egui::CollapsingHeader::new(tr("Lines that differ between servers")).id_salt("run-many-differences").show(ui, |ui| {
                for (line, names) in &differ {
                    ui.horizontal(|ui| {
                        if crate::automation::named(ui.add(Button::icon(icons::CHECK, tr("Choose servers with this line"))), &format!("run_many.line.{:x}.choose", crate::automation::key((line, names)))).on_hover_text(tr("Choose only the servers that printed this line")).clicked() {
                            choose = Some(names.clone());
                        }
                        ui.label(RichText::new(names.join(", ")).strong());
                        ui.add(egui::Label::new(RichText::new(line).monospace()).truncate()).on_hover_text(line);
                    });
                }
            });
            crate::automation::mark(&lines.header_response, "run_many.differences");
        }
    }).anchor(ui, "run_many.answers");
    choose
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_can_be_chosen_by_a_line_they_printed() {
        let done = |text: &str| Outcome::Done { exit: Some(0), text: text.into() };
        let results = BTreeMap::from([
            ("a".to_owned(), done("os=debian\nversion=12\n")), ("b".to_owned(), done("os=debian\nversion=11\n")), ("c".to_owned(), done("os=debian\nversion=12")),
            ("d".to_owned(), Outcome::Failed("no answer".into())),
        ]);
        assert_eq!(differences(&results), [("version=12".to_owned(), vec!["a".to_owned(), "c".into()]), ("version=11".to_owned(), vec!["b".into()])]);
    }

    #[test]
    fn an_answer_keeps_its_lines() {
        assert_eq!(answer(b"Filesystem\tUse%\n/dev/vda1\t8%", b"df: /mnt: denied\n"), "Filesystem\tUse%\n/dev/vda1\t8%\ndf: /mnt: denied\n");
        let results = BTreeMap::from(["a", "b"].map(|name| (name.to_owned(), Outcome::Done { exit: Some(0), text: answer(format!("same\n{name}\n").as_bytes(), b"") })));
        assert_eq!(differences(&results), [("a".to_owned(), vec!["a".to_owned()]), ("b".to_owned(), vec!["b".to_owned()])]);
    }

    #[test]
    fn equal_answers_are_shown_once_and_failures_first() {
        let done = |text: &str| Outcome::Done { exit: Some(0), text: text.into() };
        let results = BTreeMap::from([
            ("web1".to_owned(), done("6.1.0\n")), ("web2".to_owned(), done("6.1.0\n")), ("web3".to_owned(), done("5.15.0\n")),
            ("db1".to_owned(), Outcome::Done { exit: Some(127), text: "uname: not found".into() }),
        ]);
        let order: Vec<_> = groups(&results).into_iter().map(|g| g.names.join("+")).collect();
        assert_eq!(order, ["db1", "web3", "web1+web2"]);
        assert_eq!(report("uname -r", &results),
            "$ uname -r\n\n== db1 (exit status 127) ==\nuname: not found\n\n== web3 (done) ==\n5.15.0\n\n== web1, web2 (done) ==\n6.1.0\n");
    }
}

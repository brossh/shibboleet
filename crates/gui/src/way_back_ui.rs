//! What the person sees of a way back: the question before a command that can close the
//! way to the server, and the strip with the clock above the terminal.

use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::tr;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use egui::{RichText, Ui};
use zeroize::Zeroizing;

use crate::buttons::Button;
use crate::core::command_risk::CutOff;
use crate::core::way_back::{Check, Phase, Refusal, View};
use crate::core::Core;
use crate::theme::Tokens;
use crate::{dialogs, icons};

const TIMES: [u64; 4] = [2, 5, 10, 30];

/// Asks for a way back and opens it.
pub struct Ask {
    minutes: u64,
    password: Zeroizing<String>,
    asks_password: bool,
    problem: Option<String>,
    work: Option<mpsc::Receiver<Result<Vec<String>, Refusal>>>,
    /// The way back is open, but the person should read this first.
    notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Waiting,
    /// The way back is open.
    Open,
    /// Go on without one.
    Without,
    No,
}

impl Ask {
    pub fn new(slow: bool) -> Self {
        Self { minutes: if slow { 10 } else { 2 }, password: Zeroizing::default(), asks_password: false, problem: None, work: None, notes: Vec::new() }
    }

    /// The way back is being opened now, so there is nothing to refuse any more.
    pub fn busy(&self) -> bool { self.work.is_some() }

    /// The person does not want to run the command: a way back that is open already is not
    /// needed, because nothing was changed.
    pub fn refuse(&self, core: &Arc<Core>, profile: &str) -> Answer {
        if !self.notes.is_empty() {
            let (core, profile) = (core.clone(), profile.to_owned());
            core.runtime().clone().spawn(async move { core.keep_way_back(&profile, true).await; });
        }
        Answer::No
    }

    /// The part of the question that is about the way back, with the buttons.
    /// `command` is the one that waits; `None` opens a way back for what comes next.
    pub fn ui(&mut self, ui: &mut Ui, core: &Arc<Core>, session_id: u64, profile: &str, command: Option<CutOff>) -> Answer {
        let t = Tokens::get(ui.ctx());
        let mut answer = Answer::Waiting;
        if let Some(result) = self.work.as_ref().and_then(|work| work.try_recv().ok()) {
            self.work = None;
            match result {
                Ok(notes) if notes.is_empty() => return Answer::Open,
                Ok(notes) => self.notes = notes,
                Err(Refusal::Password(why)) => { self.asks_password = true; self.password = Zeroizing::default(); self.problem = why; }
                Err(Refusal::Other(why)) => self.problem = Some(tr!("No way back was opened: {why}.", why = crate::i18n::shown(why))),
            }
        }
        if !self.notes.is_empty() {
            ui.label(tr("The way back is open. Read this first:"));
            for note in &self.notes { crate::automation::problem(&ui.colored_label(t.warning, crate::i18n::shown(note))); }
            dialogs::footer(ui, |ui| {
                let go = if command.is_some() { tr("Run it") } else { tr("Go on") };
                if crate::automation::named(ui.add(dialogs::primary(ui, icons::TERMINAL, go)), "safety.run").clicked() { answer = Answer::Open; }
                if command.is_some() && crate::automation::named(ui.add(dialogs::secondary(tr("Do not run"))), "way_back_ui.do_not_run").clicked() { answer = self.refuse(core, profile); }
            });
            return answer;
        }
        match command {
            Some(cut_off) => ui.label(tr!("This changes {}. A mistake here can lock you out of the server.", cut_off.what)),
            None => ui.label(tr("Use it before you change the firewall, the network or SSH on this server.")),
        };
        let busy = self.work.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = ui.label(tr("Unless you confirm the changes, the server undoes them after"));
                let shown = |minutes: u64| tr!("{n} minute" | "{n} minutes" % minutes);
                crate::automation::combo(egui::ComboBox::from_id_salt("way-back-time").selected_text(shown(self.minutes)).show_styled(ui, |ui| {
                    for minutes in TIMES { crate::automation::named(ui.selectable_value(&mut self.minutes, minutes, shown(minutes)), &format!("safety.minutes.{minutes}")); }
                }), "way_back.duration").response.labelled_by(label.id);
            });
            dialogs::description(ui, tr("It does so by itself, even if nobody can connect any more. A restart of the server ends the way back."));
            if self.asks_password {
                dialogs::field(ui, tr("sudo password (used once, not saved)"), |ui, label| {
                    let field = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut *self.password).password(true)), "safety.password").labelled_by(label);
                    if self.problem.is_none() && self.password.is_empty() { field.request_focus(); }
                });
            }
        });
        if let Some(problem) = &self.problem { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(problem))); }
        if busy {
            ui.horizontal(|ui| { crate::classic::busy(ui); ui.label(tr("Saving the settings on the server…")); });
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        dialogs::footer(ui, |ui| {
            let (open, no) = if command.is_some() { (tr("Run with a way back"), tr("Do not run")) } else { (tr("Open a way back"), tr("Cancel")) };
            let ready = !busy && !(self.asks_password && self.password.is_empty());
            if crate::automation::named(ui.add_enabled(ready, dialogs::primary(ui, icons::UNDO, open)), "safety.open").clicked() {
                self.problem = None;
                let (send, receive) = mpsc::channel();
                self.work = Some(receive);
                let (core, ctx, time) = (core.clone(), ui.ctx().clone(), Duration::from_secs(self.minutes * 60));
                let password = (!self.password.is_empty()).then(|| std::mem::take(&mut self.password));
                core.runtime().clone().spawn(async move {
                    let _ = send.send(core.open_way_back(session_id, time, password).await);
                    ctx.request_repaint();
                });
            }
            if command.is_some() && crate::automation::named(ui.add_enabled(!busy, Button::new(icons::TERMINAL, tr("Run without")).hint(tr("Shibboleet does not offer a way back again until you connect again"))), "safety.without").clicked() { answer = Answer::Without; }
            if crate::automation::named(ui.add_enabled(!busy, dialogs::secondary(no)), "safety.cancel").clicked() { answer = Answer::No; }
        });
        answer
    }
}

fn clock(left: Duration) -> String {
    let seconds = left.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn say_check(ui: &mut Ui, t: &Tokens, check: &Check) {
    match check {
        Check::Running => ui.label(RichText::new(tr("Trying a new connection…")).color(t.text_dim)),
        Check::Works => ui.label(RichText::new(tr("A new connection works.")).color(t.accent)),
        Check::NeedsPerson => ui.label(RichText::new(tr("Shibboleet cannot sign in without you: open a second connection yourself to be sure.")).color(t.warning)),
        Check::Fails(why) => ui.label(RichText::new(tr("A new connection does NOT work.")).strong().color(t.danger)).on_hover_text(crate::i18n::shown(why)),
    };
}

/// Whether the person has clicked on Keep, and then whether without a new connection.
fn keep_button(ui: &mut Ui, view: &View) -> Option<bool> {
    let sure = matches!(view.check, Check::Works | Check::Running);
    let keep = if sure { dialogs::primary(ui, icons::CHECK, tr("Keep changes")) } else { dialogs::danger(ui, icons::CHECK, tr("Keep changes anyway")) };
    let keep = keep.hint(if sure { tr("Shibboleet tries a new connection once more and then tells the server to leave everything as it is now") } else { tr("The server leaves everything as it is now, even if nobody can connect") });
    crate::automation::named(ui.add_enabled(!view.busy, keep), "way_back.keep").clicked().then_some(!sure)
}

/// What the person does with Shibboleet while a way back is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    App,
    Tab(egui::ViewportId),
    Session(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    Waiting,
    Leave,
    Stay,
}

/// Asks before the person loses sight of the clock. `kept` has the servers where the person
/// clicked on Keep: when the changes stay there, nothing holds the person any more.
pub fn ask_before_leaving(ctx: &egui::Context, core: &Arc<Core>, leaving: Leaving, open: &[(String, View)], kept: &mut Vec<String>) -> Left {
    if open.is_empty() { return if !kept.is_empty() && kept.iter().all(|name| core.way_back(name).is_none()) { Left::Leave } else { Left::Stay }; }
    let mut left = Left::Waiting;
    let dialog = dialogs::Dialog::new(tr("A way back is open")).id(egui::Id::unique("way-back-leaving")).modal().show(ctx, |ui| {
        let t = Tokens::get(ui.ctx());
        let doing = match leaving { Leaving::App => tr("close Shibboleet"), Leaving::Tab(_) => tr("close this tab"), Leaving::Session(_) => "disconnect" };
        let mut anyway = None;
        for (name, view) in open {
            ui.label(tr!("A way back is open on {name}. If you {doing} now, the server undoes your changes in {}.", clock(view.left), name, doing));
            say_check(ui, &t, &view.check);
            if let Some(problem) = &view.problem { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(problem))); }
            if view.busy { crate::classic::busy(ui); }
        }
        dialogs::footer(ui, |ui| {
            // One word for all of them: the worst one decides how the button looks.
            let worst = open.iter().map(|(_, view)| view).find(|view| view.busy)
                .or_else(|| open.iter().map(|(_, view)| view).find(|view| !matches!(view.check, Check::Works | Check::Running))).unwrap_or(&open[0].1);
            anyway = keep_button(ui, worst);
            let label = if matches!(leaving, Leaving::Session(_)) { tr("Disconnect anyway") } else { tr("Close anyway") };
            if crate::automation::named(ui.add(dialogs::danger(ui, icons::XMARK, label)), "safety.leave").clicked() { left = Left::Leave; }
            if crate::automation::named(ui.add(dialogs::secondary(tr("Cancel"))), "way_back_ui.ask_before_leaving.cancel").clicked() { left = Left::Stay; }
        });
        if let Some(anyway) = anyway {
            *kept = open.iter().map(|(name, _)| name.clone()).collect();
            for (name, _) in open {
                let (core, name) = (core.clone(), name.clone());
                core.runtime().clone().spawn(async move { core.keep_way_back(&name, anyway).await; });
            }
        }
    });
    if dialog.should_close() { left = Left::Stay; }
    ctx.request_repaint_after(Duration::from_millis(250));
    left
}

/// The strip above the terminal.
pub fn bar(ui: &mut Ui, core: &Arc<Core>, profile: &str, view: &View) {
    let t = Tokens::get(ui.ctx());
    enum Act { Keep { anyway: bool }, Undo, More }
    let act = |act: Act| {
        let (core, name) = (core.clone(), profile.to_owned());
        core.runtime().clone().spawn(async move {
            match act {
                Act::Keep { anyway } => core.keep_way_back(&name, anyway).await,
                Act::Undo => core.undo_way_back(&name).await,
                Act::More => core.extend_way_back(&name).await,
            }
        });
    };
    let failed = matches!(&view.phase, Phase::Restored(done) if done.iter().any(|line| line.starts_with("NOT")));
    let alarming = failed || !matches!(view.phase, Phase::Restored(_)) && !matches!((&view.phase, &view.check), (Phase::Open, Check::Works | Check::Running));
    let edge = if alarming { t.danger } else { t.accent };
    egui::Frame::new().fill(t.card).stroke(egui::Stroke::new(1.0, edge)).corner_radius(0.0).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| match &view.phase {
            Phase::Open => {
                ui.label(RichText::new(tr!("The server undoes your changes in {}", clock(view.left))).strong());
                say_check(ui, &t, &view.check);
                if let Some(anyway) = keep_button(ui, view) { act(Act::Keep { anyway }); }
                if crate::automation::named(ui.add_enabled(!view.busy, Button::new(icons::UNDO, tr("Undo now")).hint(tr("The server puts the old settings back at once"))), "safety.undo").clicked() { act(Act::Undo); }
                if crate::automation::named(ui.add_enabled(!view.busy, Button::new(icons::CLOCK, tr("5 more minutes"))), "way_back_ui.bar.5_more_minutes").clicked() { act(Act::More); }
                if view.busy { crate::classic::busy(ui); }
            }
            Phase::Restoring => {
                crate::classic::busy(ui);
                ui.label(RichText::new(tr("The server is putting the old settings back…")).strong());
                if let Check::Fails(why) = &view.check { ui.label(RichText::new(tr("It cannot be reached yet.")).color(t.text_dim)).on_hover_text(crate::i18n::shown(why)); }
            }
            Phase::Restored(done) => {
                let text = RichText::new(if failed { tr("The server could not put everything back. Look at the red lines.") } else if done.is_empty() { tr("The way back is over. Nothing had been changed.") } else { tr("The server put the old settings back.") }).strong();
                ui.label(if failed { text.color(t.danger) } else { text });
                if crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Close"))), "safety.close").clicked() { core.close_way_back(profile); }
            }
            Phase::Lost(why) => {
                ui.label(RichText::new(crate::i18n::shown(why)).strong().color(t.danger));
                if crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Close"))), "safety.close").clicked() { core.close_way_back(profile); }
            }
        });
        if let Some(problem) = &view.problem { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(problem))); }
        if let Phase::Restored(done) = &view.phase {
            if !done.is_empty() { egui::ScrollArea::vertical().id_salt("way-back-done").max_height(72.0).show(ui, |ui| {
                for line in done { ui.label(RichText::new(crate::i18n::shown(line)).color(if line.starts_with("NOT") { t.danger } else { t.text_dim })); }
            }).anchor(ui, "way_back.done"); }
        }
    });
    let next = if matches!(view.phase, Phase::Open | Phase::Restoring) { Duration::from_millis(250) } else { Duration::from_secs(5) };
    ui.ctx().request_repaint_after(next);
}

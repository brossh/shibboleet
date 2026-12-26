//! What AI agents do, for the person at the window: the activity panel, the
//! decision dialog and the entry in the status bar.

use crate::automation::Area as _;
use crate::i18n::{shown, tr};
use super::*;
use crate::buttons::Button;
use crate::core::command_risk::{self, display_safe};
use crate::core::{Activity, ActivityKind, ActivityState};
use crate::{dialogs, icons};
use brossh_control::api::{AgentAction, AgentActionInfo};
use std::collections::HashSet;

const PAGE: usize = 200;
/// A dialog that has just appeared ignores clicks meant for what was there before.
const SETTLE: f64 = 0.6;
const CHECK: &str = "Shibboleet safety check: ";

pub(super) struct AgentPanel {
    pub open: bool,
    /// The person closed it; it does not open by itself again.
    dismissed: bool,
    steps: Arc<Vec<Activity>>,
    revision: u64,
    expanded: HashSet<u64>,
    hide_reading: bool,
    shown: usize,
    save: crate::file_pick::Picker,
    /// Actions the person wants to decide later.
    later: HashSet<String>,
    current: Option<String>,
    since: f64,
    pub answer: String,
    allow_folder: bool,
    allow_program: bool,
    error: Option<String>,
    /// Sessions whose file tab was opened for the agent already.
    pub(super) file_tabs: HashSet<u64>,
}

impl Default for AgentPanel {
    fn default() -> Self {
        Self {
            open: false, dismissed: false, steps: Arc::default(), revision: 0, expanded: HashSet::new(),
            hide_reading: false, shown: PAGE, save: Default::default(), later: HashSet::new(), current: None,
            since: 0.0, answer: String::new(), allow_folder: false, allow_program: false, error: None, file_tabs: HashSet::new(),
        }
    }
}

enum Act {
    Review(String),
    Stop(String),
    Undo(u64),
    Show(u64, ActivityKind),
}

fn first_line(text: &str) -> String {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let more = if lines.next().is_some() { " …" } else { "" };
    display_safe(&format!("{first}{more}"))
}

/// What an agent changes, as "Edit /etc/hosts (+1 −1 lines)".
pub(super) fn change(summary: &str) -> String {
    let counted = summary.strip_suffix(" lines)").and_then(|s| s.rsplit_once(" (+")).and_then(|(what, counts)| Some((what, counts.split_once(" \u{2212}")?)));
    match counted {
        Some((what, (added, removed))) => {
            let what = if let Some(path) = what.strip_prefix("Replace the contents of ") { tr!("Replace the contents of {}", path) }
                else if let Some(path) = what.strip_prefix("Create ") { tr!("Create {}", path) }
                else { shown(what) };
            tr!("{} (+{added} −{removed} lines)", what, added, removed)
        }
        None => shown(summary),
    }
}

/// One line for the list: of a long path only its end, which tells files apart.
fn short(step: &Activity) -> String {
    let line = first_line(&step.text);
    if matches!(step.kind, ActivityKind::Command | ActivityKind::Terminal) {
        return line;
    }
    let line = if step.kind == ActivityKind::Message { line } else { change(&line) };
    line.split(' ').map(|word| {
        let parts: Vec<&str> = word.split(['/', '\\']).collect();
        if word.len() > 32 && parts.len() > 3 { format!("…/{}", parts[parts.len() - 2..].join("/")) } else { word.to_owned() }
    }).collect::<Vec<_>>().join(" ")
}

pub(super) fn duration(time: Duration) -> String {
    match time.as_secs() {
        0..=9 => tr!("{} s", format!("{:.1}", time.as_secs_f32())),
        s @ 10..=119 => tr!("{} s", s),
        s if s % 60 == 0 => tr!("{} min", s / 60),
        s => tr!("{} min {} s", s / 60, s % 60),
    }
}

/// The name the person gave an assistant with a token of its own: `Name (mcp:program)`. What a program calls
/// itself never counts as one: it begins with `mcp:` or stands in brackets.
fn given_name(agent: &str) -> Option<&str> {
    let (name, _) = agent.strip_suffix(')')?.rsplit_once(" (mcp:")?;
    (!name.starts_with("mcp:") && !name.contains('(')).then_some(name)
}

fn agent_name(agent: &str) -> &str {
    given_name(agent).or_else(|| agent.strip_prefix("mcp:").filter(|n| !n.is_empty())).unwrap_or(tr("AI agent"))
}

/// The agent's own words stay as they are, what Shibboleet found is translated.
pub(super) fn reason_text(reason: &str) -> String {
    match reason.rsplit_once(CHECK) {
        Some((said, check)) => display_safe(&format!("{said}{}{}", tr("Shibboleet safety check: "), shown(check))),
        None => display_safe(reason),
    }
}

impl BrosshApp {
    /// An agent has done something: bring the panel up the first time.
    pub(super) fn agent_was_active(&mut self) {
        if self.settings.show_agent_panel && !self.agents.dismissed {
            self.agents.open = true;
        }
    }

    pub(super) fn agent_status(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let pending = self.core.pending_count();
        let running = self.core.agent_now();
        let mut button = if pending > 0 {
            let text = tr!("{n} needs your decision" | "{n} need your decision" % pending);
            Button::new(icons::BELL, RichText::new(text).color(t.warning).strong())
        } else if let Some(step) = &running {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            let text: String = short(step).chars().take(32).collect();
            Button::new(icons::ROBOT, format!("{text} · {}", duration(step.elapsed())))
        } else {
            Button::new(icons::ROBOT, tr("Agents"))
        };
        button = button.selected(self.agents.open).hint(tr("Show or hide what AI agents do"));
        let response = ui.add(button);
        crate::automation::mark(&response, "agents.panel");
        if response.clicked() {
            if pending > 0 {
                self.agents.later.clear();
                self.agents.open = true;
            } else {
                self.agents.open = !self.agents.open;
                self.agents.dismissed = !self.agents.open;
            }
        }
    }

    pub(super) fn agent_panel(&mut self, ui: &mut Ui, t: &Tokens) {
        if !self.agents.open {
            return;
        }
        let max = (ui.available_width() - 470.0).clamp(250.0, 700.0);
        egui::Panel::right("agent-panel")
            .default_size(340.0)
            .min_size(250.0)
            .max_size(max)
            .resizable(true)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.chrome).inner_margin(Margin { left: 0, right: 14, top: 0, bottom: 0 }))
            .show(ui, |ui| {
                Frame::new().fill(t.dock).corner_radius(CornerRadius::same(t.radius_sm as u8)).inner_margin(Margin::same(8)).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.agent_panel_body(ui, t);
                });
            });
        crate::automation::resize(ui, "agent-panel", "agents.resize");
        if let Some(Some(path)) = self.agents.save.take() {
            match std::fs::write(&path, self.core.agent_activity_report()) {
                Ok(()) => self.log(LogLevel::Info, tr!("Saved what agents did to {}.", path.display())),
                Err(e) => self.log(LogLevel::Error, tr!("Could not save {}: {e}", path.display(), e)),
            }
        }
    }

    fn agent_panel_body(&mut self, ui: &mut Ui, t: &Tokens) {
        let revision = self.core.agent_activity_revision();
        if self.agents.revision != revision {
            self.agents.steps = Arc::new(self.core.agent_activity());
            self.agents.revision = revision;
        }
        let steps = self.agents.steps.clone();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Agent activity")).font(theme::semibold(14.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if crate::automation::named(ui.add(Button::icon(icons::XMARK, tr("Close the agent panel"))), "app.agents.agent_panel_body.close_the_agent_panel").clicked() {
                    self.agents.open = false;
                    self.agents.dismissed = true;
                }
                self.agent_menu(ui, &steps);
            });
        });
        self.agent_state(ui, t, &steps);
        self.agent_folders(ui, t);
        self.agent_programs(ui, t);
        if let (true, Some(error)) = self.core.journal_state() { ui.colored_label(t.danger, shown(error)); }
        ui.separator();
        if steps.is_empty() {
            dialogs::description(ui, tr("Nothing yet. Every command, file change and message of an AI agent appears here while it happens."));
            return;
        }
        let visible: Vec<&Activity> = steps.iter()
            .filter(|s| !(self.agents.hide_reading && s.kind == ActivityKind::Look)).collect();
        let hidden = visible.len().saturating_sub(self.agents.shown);
        let mut act = None;
        egui::ScrollArea::vertical().id_salt("agent-steps").auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            if hidden > 0 && crate::automation::named(ui.button(tr!("Show {} earlier", hidden.min(PAGE))), "agents.earlier").clicked() {
                self.agents.shown += PAGE;
            }
            for step in &visible[hidden..] {
                ui.push_id(step.id, |ui| agent_step(ui, t, step, &mut self.agents.expanded, &mut act));
            }
        }).anchor(ui, "agents.list");
        match act {
            Some(Act::Review(id)) => {
                self.agents.later.clear();
                self.agents.current = Some(id);
            }
            Some(Act::Stop(id)) => self.core.stop_action(&id),
            Some(Act::Undo(id)) => self.core.undo_agent_change(id),
            Some(Act::Show(session, kind)) => self.show_agent_place(&ui.ctx().clone(), session, kind),
            None => {}
        }
    }

    fn agent_menu(&mut self, ui: &mut Ui, steps: &[Activity]) {
        Button::icon(icons::MORE, tr("More about agent activity")).anchor("menu.agent_menu.more_about_agent_activity").menu(ui, |ui| {
            crate::automation::check(crate::classic::checkbox(ui, &mut self.agents.hide_reading, tr("Hide reading")), "app.agents.agent_menu.hide_reading");
            if crate::automation::named(ui.add(Button::new(icons::LIST, tr("Work journal…")).hint(tr("What agents did on earlier days, for reports"))), "agents.journal").clicked() {
                self.open_journal();
                ui.close();
            }
            ui.separator();
            if crate::automation::named(ui.add_enabled(!steps.is_empty() && !self.agents.save.busy(), Button::new(icons::EXPORT, tr("Save to a file…"))), "app.agents.agent_menu.save_to_a_file").clicked() {
                self.agents.save.start(ui.ctx(), crate::file_pick::PickKind::Save, tr("Save what agents did"), (tr("Text"), &["txt"]), "agent-activity.txt");
                ui.close();
            }
            if crate::automation::named(ui.add_enabled(steps.iter().any(|s| !s.state.open()), Button::new(icons::TRASH, tr("Clear finished"))
                .hint(tr("Empty this list. Changes can then no longer be undone from here."))), "agents.clear").clicked() {
                self.core.clear_agent_activity();
                ui.close();
            }
            if crate::automation::named(ui.add(Button::new(icons::FOLDER_OPEN, tr("Open the download folder")).hint(tr("Where agents put downloaded files"))), "agents.downloads").clicked() {
                let folder = self.core.agent_download_folder();
                let opened = std::fs::create_dir_all(&folder).map_err(|e| e.to_string())
                    .and_then(|()| self.core.open_local_path(&folder.to_string_lossy()).map(|_| ()).map_err(|e| e.to_string()));
                if let Err(e) = opened { self.log(LogLevel::Error, tr!("Could not open {}: {e}", folder.display(), e)); }
                ui.close();
            }
            if crate::automation::named(ui.add(Button::new(icons::SLIDERS, tr("Settings…"))), "app.agents.agent_menu.settings").clicked() {
                self.open_preferences(settings_dialogs::Page::Assistant);
                ui.close();
            }
        });
    }

    /// One line that answers "what is it doing right now?".
    fn agent_state(&mut self, ui: &mut Ui, t: &Tokens, steps: &[Activity]) {
        let waiting = steps.iter().filter(|s| s.state == ActivityState::Waiting).count();
        let running = steps.iter().filter(|s| s.state == ActivityState::Running).count();
        let (color, text) = if self.core.agents_paused() {
            (t.warning, tr("Paused. Agents can do nothing until you resume.").to_owned())
        } else if waiting > 0 {
            (t.warning, tr!("Waiting for you: {waiting}", waiting))
        } else if running > 0 {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            (t.accent, if running == 1 { tr("Working").to_owned() } else { tr!("Working on {running} things", running) })
        } else {
            (t.text_faint, if self.core.mcp_status().address.is_some() { tr("Idle") } else { tr("Agents cannot connect: MCP is off") }.to_owned())
        };
        crate::widgets::status_dot(ui, color, text);
    }

    fn agent_programs(&mut self, ui: &mut Ui, t: &Tokens) {
        let programs = self.core.agent_programs();
        if programs.is_empty() { return; }
        Frame::new().fill(t.field).corner_radius(CornerRadius::same(t.radius_sm as u8)).inner_margin(Margin::same(6)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.small(RichText::new(tr("Agents may run these without asking")).color(t.text_dim));
            for (session, program) in programs {
                let host = self.core.session(session).map_or_else(|| tr!("session {session}", session), |s| s.profile.name.clone());
                let shown = if program.starts_with("script:") { tr("a script you allowed").to_owned() } else { display_safe(&program) };
                ui.horizontal(|ui| {
                    if crate::automation::named(ui.add(Button::cell(icons::XMARK, tr!("Ask again about {shown}", shown))), &format!("agents.program.{:x}", crate::automation::key((session,&program)))).clicked() { self.core.forbid_agent_program(session, &program); }
                    ui.add(egui::Label::new(RichText::new(format!("{host}: {shown}")).monospace()).truncate());
                });
            }
        });
    }

    fn agent_folders(&mut self, ui: &mut Ui, t: &Tokens) {
        let folders = self.core.agent_folders();
        if folders.is_empty() {
            return;
        }
        Frame::new().fill(t.field).corner_radius(CornerRadius::same(t.radius_sm as u8)).inner_margin(Margin::same(6)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.small(RichText::new(tr("Agents may change files here without asking")).color(t.text_dim));
            for (session, folder) in folders {
                let host = self.core.session(session).map(|s| s.profile.host.clone()).unwrap_or_default();
                ui.horizontal(|ui| {
                    if crate::automation::named(ui.add(Button::cell(icons::XMARK, tr!("Close {folder} for agents", folder))), &format!("agents.folder.{:x}", crate::automation::key((session,&folder)))).clicked() {
                        self.core.close_agent_folder(session, &folder);
                    }
                    ui.add(egui::Label::new(RichText::new(format!("{host}: {}", display_safe(&folder))).monospace()).truncate());
                });
            }
        });
    }

    /// Bring the terminal or file tab where the agent works to the front.
    fn show_agent_place(&mut self, ctx: &egui::Context, session_id: u64, kind: ActivityKind) {
        let files = matches!(kind, ActivityKind::Files | ActivityKind::Transfer | ActivityKind::Look);
        let found = self.windows.iter().find(|w| w.session_id() == session_id
            && if files { matches!(w.view, SessionView::Sftp(_)) } else { matches!(w.view, SessionView::Terminal(_)) });
        match found.map(|w| (w.viewport, w.detached)) {
            Some((viewport, true)) => ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus),
            Some((viewport, false)) => self.activate_workspace(ctx, Some(viewport)),
            None if files => self.open_sftp(ctx, session_id),
            None => self.open_terminal(ctx, session_id),
        }
    }

    /// The agent looked at or changed files: show the place in the file tab,
    /// which opens behind the current tab the first time.
    pub(super) fn agent_files_changed(&mut self, ctx: &egui::Context, session_id: u64, folder: &str, item: Option<&str>, changed: bool) {
        let open = self.windows.iter().any(|w| w.session_id() == session_id && matches!(w.view, SessionView::Sftp(_)));
        if !open && self.settings.show_agent_files && self.agents.file_tabs.insert(session_id) {
            let before = self.workspace_active;
            self.open_sftp_in(ctx, session_id, Some((String::new(), folder.to_owned())));
            if before.is_some() {
                self.activate_workspace(ctx, before);
            }
        }
        for window in self.windows.iter_mut().filter(|w| w.session_id() == session_id) {
            if let SessionView::Sftp(tab) = &mut window.view {
                tab.agent_worked(folder, item, changed);
            }
        }
    }

    pub(super) fn agent_approval_window(&mut self, ctx: &egui::Context) {
        let mut pending = self.core.pending_agent_actions();
        self.agents.later.retain(|id| pending.iter().any(|a| &a.action_id == id));
        pending.retain(|a| !self.agents.later.contains(&a.action_id));
        if pending.is_empty() {
            self.agents.current = None;
            self.agents.answer.clear();
            self.agents.error = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        let at = self.agents.current.as_ref().and_then(|id| pending.iter().position(|a| &a.action_id == id));
        let at = at.unwrap_or(0);
        let action = &pending[at];
        let last_shown = egui::Id::unique("agent-decision-shown");
        if ctx.data(|d| d.get_temp::<String>(last_shown)).as_ref() != Some(&action.action_id) {
            ctx.data_mut(|d| d.insert_temp(last_shown, action.action_id.clone()));
            self.agents.current = Some(action.action_id.clone());
            self.agents.since = now;
            self.agents.answer.clear();
            self.agents.allow_folder = false;
            self.agents.allow_program = false;
            self.agents.error = None;
        }
        let settled = now - self.agents.since >= SETTLE;
        if !settled {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let t = Tokens::get(ctx);
        let folder = self.core.action_folder(&action.action_id);
        let program = self.core.action_program(&action.action_id);
        let mut decision = None;
        let mut open = true;
        let mut turn = None;
        dialogs::Dialog::new(tr("An agent needs your decision"))
            .id(egui::Id::unique("agent-decision"))
            .open(&mut open)
            .dismissible(false)
            .default_width(640.0)
            .show(ctx, |ui| {
                if pending.len() > 1 {
                    ui.horizontal(|ui| {
                        if crate::automation::named(ui.add_enabled(at > 0, Button::icon(icons::CHEVRON_LEFT, tr("Previous request"))), "review.previous").clicked() { turn = Some(at - 1); }
                        ui.label(tr!("{} of {}", at + 1, pending.len()));
                        if crate::automation::named(ui.add_enabled(at + 1 < pending.len(), Button::icon(icons::CHEVRON_RIGHT, tr("Next request"))), "review.next").clicked() { turn = Some(at + 1); }
                    });
                }
                if self.protected.contains(&action.profile) { crate::widgets::protected_line(ui, &action.profile); }
                decision_text(ui, &t, action);
                if let Some(folder) = folder.as_ref().filter(|_| !self.protected.contains(&action.profile)) {
                    crate::automation::check(crate::classic::checkbox(ui, &mut self.agents.allow_folder, tr!("Also allow further changes in {} without asking", display_safe(folder))), "review.folder")
                        .on_hover_text(tr("Until this session ends or you take it back in the agent panel. Deleting, permissions and uploads still need your decision."));
                }
                if let Some(program) = program.as_ref().filter(|_| !self.protected.contains(&action.profile)) {
                    let text = if program.starts_with("script:") { tr("Also run this script without asking while its contents stay the same").to_owned() } else { tr!("Also run {} without asking", display_safe(program)) };
                    crate::automation::check(crate::classic::checkbox(ui, &mut self.agents.allow_program, text), "review.program")
                        .on_hover_text(tr("Until this session ends or you take it back in the agent panel. Commands Shibboleet knows to be dangerous still need your decision."));
                }
                dialogs::field(ui, tr("Answer to the agent (optional)"), |ui, label| {
                    crate::automation::field(ui.add(egui::TextEdit::singleline(&mut self.agents.answer).hint_text(tr("Sent when you reject, for example what to do instead")).desired_width(f32::INFINITY)), "review.answer").labelled_by(label)
                });
                if let Some(error) = &self.agents.error { ui.colored_label(t.danger, shown(error)); }
                dialogs::footer(ui, |ui| {
                    ui.add_enabled_ui(settled, |ui| {
                        if crate::automation::named(ui.add(dialogs::primary(ui, icons::CHECK, tr("Allow"))), "review.allow").clicked() { decision = Some(true); }
                    });
                    ui.add_enabled_ui(settled, |ui| {
                        if crate::automation::named(ui.add(dialogs::danger(ui, icons::XMARK, tr("Reject"))), "review.reject").clicked() { decision = Some(false); }
                    });
                    if crate::automation::named(ui.add(Button::new(icons::CLOCK, tr("Decide later")).hint(tr("Nothing runs until you decide. The request stays in the agent panel."))), "review.later").clicked() {
                        ui.close_kind(egui::UiKind::Window);
                    }
                });
            });
        if let Some(allow) = decision {
            let result = if allow {
                self.core.approve_agent_action(&action.action_id)
            } else {
                self.core.reject_agent_action(&action.action_id, self.agents.answer.clone())
            };
            match result {
                Ok(()) => {
                    if let Some(folder) = folder.filter(|_| allow && self.agents.allow_folder) {
                        self.core.allow_agent_folder(action.session_id, &folder);
                    }
                    if let Some(program) = program.filter(|_| allow && self.agents.allow_program) {
                        self.core.allow_agent_program(action.session_id, &program);
                    }
                    self.agents.current = None;
                }
                Err(error) => self.agents.error = Some(error),
            }
        } else if let Some(turn) = turn {
            self.agents.current = Some(pending[turn].action_id.clone());
        } else if !open {
            self.agents.later.extend(pending.iter().map(|a| a.action_id.clone()));
            self.agents.open = true;
        }
    }
}

/// Everything the person needs to decide: what, where, why, and what to watch for.
fn decision_text(ui: &mut Ui, t: &Tokens, action: &AgentActionInfo) {
    let terminal = matches!(&action.action, AgentAction::Command { .. } | AgentAction::TerminalInput { .. });
    let title = match &action.action {
        AgentAction::Command { .. } => tr("Run a command").to_owned(),
        AgentAction::TerminalInput { .. } => tr("Type into the terminal").to_owned(),
        _ => change(&display_safe(&action.summary)),
    };
    ui.add(egui::Label::new(RichText::new(title).font(theme::semibold(15.0))).wrap());
    ui.label(tr!("on {}@{}:{} (profile {})", action.user, action.host, action.port, action.profile));
    if let AgentAction::Command { .. } = &action.action {
        ui.add(egui::Label::new(match &action.folder { Some(folder) => tr!("in the folder {}", display_safe(folder)), None => tr("in a folder Shibboleet does not know").into() }).wrap());
    }
    let (said, check) = match action.reason.rsplit_once(CHECK) {
        Some((said, check)) => (said.trim(), Some(check)),
        None => (action.reason.trim(), None),
    };
    if !said.is_empty() {
        ui.add(egui::Label::new(tr!("The agent says: {}", display_safe(said))).wrap());
    }
    let notes = action.preview.as_ref().map(|p| p.notes.as_slice()).unwrap_or_default();
    if check.is_some() || !notes.is_empty() {
        Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            for note in check.into_iter().chain(notes.iter().map(String::as_str)) {
                ui.add(egui::Label::new(RichText::new(shown(display_safe(note))).color(t.warning).strong()).wrap());
            }
        });
    }
    let code = match &action.action {
        AgentAction::Command { command } => Some(command.clone()),
        AgentAction::TerminalInput { text } => Some(text.replace('\r', "\n")),
        _ => None,
    };
    let frame = Frame::new().fill(t.field).corner_radius(CornerRadius::same(t.radius_sm as u8)).inner_margin(Margin::same(8));
    let preview = action.preview.as_ref();
    let diff = preview.and_then(|p| p.diff.as_deref()).filter(|d| !d.is_empty());
    let items = preview.map(|p| p.items.as_slice()).unwrap_or_default();
    if code.is_some() || diff.is_some() || !items.is_empty() {
        frame.show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("agent-action-text").max_height(280.0).auto_shrink([false, true]).show(ui, |ui| {
                if let Some(text) = code.as_deref().or(diff) { crate::widgets::difference(ui, text); }
                for item in items { ui.monospace(shown(display_safe(item))); }
            }).anchor(ui, "review.text");
        });
    }
    if let Some(code) = &code {
        for (n, item) in command_risk::hidden_code(code).iter().enumerate() {
            ui.label(RichText::new(tr!("This will actually run: {}", shown(&item.label))).strong());
            match &item.text {
                Some(text) => {
                    egui::ScrollArea::vertical().id_salt(("agent-hidden", n)).max_height(120.0).show(ui, |ui| ui.monospace(text)).anchor(ui, &format!("review.hidden.{}", n));
                }
                None => { ui.colored_label(t.danger, tr("Its contents cannot be shown. Allow it only if you trust it.")); }
            }
        }
    }
    if let Some(rollback) = &action.rollback {
        ui.add(egui::Label::new(tr!("How the agent would undo it: {}", display_safe(rollback))).wrap());
    }
    let name = display_safe(agent_name(&action.agent));
    let mut small = if given_name(&action.agent).is_some() { tr!("Asked by {}.", name) } else { tr!("Asked by {} (the name it gave itself).", name) };
    if let Some(seconds) = action.timeout_seconds.filter(|_| terminal) {
        small.push_str(&tr!(" It is stopped after {}.", duration(Duration::from_secs(seconds))));
    }
    ui.add(egui::Label::new(RichText::new(small).small().color(t.text_dim)).wrap());
}

fn agent_step(ui: &mut Ui, t: &Tokens, step: &Activity, expanded: &mut HashSet<u64>, act: &mut Option<Act>) {
    let icon = match step.state {
        ActivityState::Running => icons::HOURGLASS_HALF,
        ActivityState::Waiting => icons::BELL,
        ActivityState::Done if step.kind == ActivityKind::Message => icons::ROBOT,
        ActivityState::Done if step.exit.is_some_and(|code| code != 0) => icons::TRIANGLE_EXCLAMATION,
        ActivityState::Done => icons::CHECK,
        ActivityState::Failed => icons::TRIANGLE_EXCLAMATION,
        ActivityState::Rejected => icons::XMARK,
        ActivityState::Cancelled => icons::STOP,
    };
    let message = step.kind == ActivityKind::Message;
    let fill = if message { t.field } else if step.state.open() { t.card } else { Color32::TRANSPARENT };
    let stroke = if step.state == ActivityState::Waiting { Stroke::new(1.0, t.warning) } else { Stroke::NONE };
    Frame::new().fill(fill).stroke(stroke).corner_radius(CornerRadius::same(t.radius_sm as u8)).inner_margin(Margin::symmetric(6, 4)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        if message {
            ui.add(egui::Label::new(display_safe(&step.text)).wrap());
        } else {
            let open = expanded.contains(&step.id);
            ui.horizontal(|ui| {
                ui.add(crate::classic::picture(ui, icon)).on_hover_text(shown(step.state.label()));
                let mut text = RichText::new(short(step)).color(t.text);
                if matches!(step.kind, ActivityKind::Command | ActivityKind::Terminal) { text = text.monospace(); }
                ui.spacing_mut().item_spacing.x = 6.0;
                let line = crate::automation::named(ui.add(egui::Label::new(text).truncate().sense(Sense::click())), &format!("agents.step.{}.expand", step.id));
                // The rest of the row opens the details too.
                let rest = crate::automation::named(ui.allocate_response(Vec2::new(ui.available_width(), ui.spacing().interact_size.y * 0.8), Sense::click()), &format!("agents.step.{}.row", step.id));
                let line = line.union(rest);
                let line = line.on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(if open { tr("Hide the details") } else { tr("Show the details") });
                if line.clicked() && !expanded.remove(&step.id) {
                    expanded.insert(step.id);
                }
            });
        }
        let mut parts = vec![step.time.format("%H:%M:%S").to_string()];
        if message { parts.push(agent_name(&step.agent).to_owned()); }
        if !step.host.is_empty() { parts.push(step.host.clone()); }
        if step.allowed { parts.push(tr("you allowed it").to_owned()); }
        if let Some(code) = step.exit.filter(|code| *code != 0) { parts.push(tr!("exit status {code}", code)); }
        if step.state != ActivityState::Done { parts.push(shown(step.state.label())); }
        if step.state == ActivityState::Running || step.elapsed() >= Duration::from_millis(100) { parts.push(duration(step.elapsed())); }
        if step.times > 1 { parts.push(tr!("{} times", step.times)); }
        ui.add(egui::Label::new(RichText::new(display_safe(&parts.join(" · "))).small().color(t.text_dim)).truncate());
        if let Some(id) = &step.action_id {
            match step.state {
                ActivityState::Waiting => if crate::automation::named(ui.add(dialogs::primary(ui, icons::EYE, tr("Review"))), &format!("agents.step.{}.review", step.id)).clicked() { *act = Some(Act::Review(id.clone())); },
                ActivityState::Running => if crate::automation::named(ui.add(Button::new(icons::STOP, tr("Stop")).hint(tr("Stop only this action"))), &format!("agents.step.{}.stop", step.id)).clicked() { *act = Some(Act::Stop(id.clone())); },
                _ => {}
            }
        }
        if !expanded.contains(&step.id) || message {
            return;
        }
        ui.add_space(2.0);
        if step.text.contains('\n') || step.text.len() > 40 { crate::widgets::difference(ui, &step.text); }
        if !step.reason.trim().is_empty() {
            ui.add(egui::Label::new(RichText::new(tr!("Reason: {}", reason_text(&step.reason))).color(t.text_dim)).wrap());
        }
        if !step.detail.trim().is_empty() {
            Frame::new().fill(t.field).inner_margin(Margin::same(6)).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("detail").max_height(240.0).auto_shrink([false, true]).show(ui, |ui| crate::widgets::difference(ui, &if step.state == ActivityState::Done { step.detail.clone() } else { shown(&step.detail) })).anchor(ui, "review.detail");
            });
        }
        ui.small(RichText::new(tr!("{} by {}", shown(step.kind.label()), display_safe(agent_name(&step.agent)))).color(t.text_dim));
        ui.horizontal_wrapped(|ui| {
            if step.undo.is_some() && crate::automation::named(ui.add(Button::new(icons::UNDO, tr("Undo")).hint(tr("Take this change back, if the file was not changed since"))), &format!("agents.step.{}.undo", step.id)).clicked() {
                *act = Some(Act::Undo(step.id));
            }
            if let Some(session) = step.session_id.filter(|_| !matches!(step.kind, ActivityKind::Tunnel | ActivityKind::Login)) {
                if crate::automation::named(ui.add(Button::new(icons::EXTERNAL, tr("Show")).hint(tr("Go to the terminal or the file tab"))), &format!("agents.step.{}.show", step.id)).clicked() {
                    *act = Some(Act::Show(session, step.kind));
                }
            }
            if crate::automation::named(ui.add(Button::new(icons::COPY, tr("Copy"))), &format!("agents.step.{}.copy", step.id)).clicked() {
                ui.ctx().copy_text(format!("{}\n{}", step.text, step.detail).trim_end().to_owned());
            }
        });
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_person_names_an_assistant() {
        assert_eq!(super::given_name("MapleAI (mcp:rmcp)"), Some("MapleAI"));
        for claimed in ["mcp:MapleAI", "mcp:MapleAI (mcp:rmcp)", "cli (MapleAI (mcp:rmcp))", "unknown", ""] { assert_eq!(super::given_name(claimed), None, "{claimed}"); }
        assert_eq!(super::agent_name("mcp:claude-code"), "claude-code");
    }
}

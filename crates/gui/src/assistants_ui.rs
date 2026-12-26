//! The part of the MCP window that says which assistant may do what.

use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::{mark, tr};
use crate::{
    core::{
        agent_access::{AgentAccess, Limits},
        Core,
    },
    icons,
    theme::Tokens,
};
use egui::{RichText, Ui};
use std::sync::Arc;

const HOUR: u64 = 3600;
/// How long a new permission may last.
const TERMS: [(&str, Option<u64>); 6] = [
    (mark("Until I remove it"), None),
    (mark("1 hour"), Some(HOUR)),
    (mark("4 hours"), Some(4 * HOUR)),
    (mark("1 day"), Some(24 * HOUR)),
    (mark("7 days"), Some(7 * 24 * HOUR)),
    (mark("30 days"), Some(30 * 24 * HOUR)),
];

pub fn title(level: AgentAccess) -> &'static str {
    match level {
        AgentAccess::Hidden => tr("No access"),
        AgentAccess::Watch => tr("Watch only"),
        AgentAccess::Read => tr("Read and diagnose"),
        AgentAccess::Confirm => tr("Confirm every change"),
        AgentAccess::Work => tr("Work, ask about dangerous steps"),
    }
}

pub fn explanation(level: AgentAccess) -> &'static str {
    match level {
        AgentAccess::Hidden => tr("Agents are not told that this server exists."),
        AgentAccess::Watch => tr("Agents see open sessions, their terminals, tunnels and transfers. They cannot connect, run or change anything."),
        AgentAccess::Read => tr("Agents also connect, read and download files, and run commands that Shibboleet knows to be read-only. Everything else is refused."),
        AgentAccess::Confirm => tr("Agents also ask for changes. Each command that is not known to be read-only, each file change and all typing waits for you."),
        AgentAccess::Work => tr("Commands that only look, or write only to temporary folders and to folders you opened, run at once. Programs and scripts Shibboleet does not know, other writes, dangerous commands, deletions, uploads, tunnels and changes with root rights wait for you."),
    }
}

pub fn access_box(ui: &mut Ui, id: &str, path: &str, level: &mut AgentAccess, labelled_by: Option<egui::Id>) -> egui::Response {
    let response = egui::ComboBox::from_id_salt(id).selected_text(title(*level)).width(ui.available_width().min(260.0)).show_styled(ui, |ui| {
        for choice in AgentAccess::ALL {
            crate::automation::named(ui.selectable_value(level, choice, title(choice)), &format!("{path}.{choice:?}").to_ascii_lowercase()).on_hover_text(explanation(choice));
        }
    }).response;
    let response = crate::automation::field(response, path);
    match labelled_by {
        Some(label) => response.labelled_by(label),
        None => response,
    }
}

/// What is being entered for one assistant, or for the common token.
struct Form {
    /// `None` for a new assistant.
    id: Option<String>,
    common: bool,
    name: String,
    level: AgentAccess,
    all_servers: bool,
    /// Profile ID, name, and whether it is chosen.
    servers: Vec<(String, String, bool)>,
    folders: String,
    term: usize,
    /// The end that is set now, kept when `term` is `usize::MAX`.
    expires_at: Option<u64>,
    error: Option<String>,
}

#[derive(Default)]
pub struct AssistantsPanel {
    form: Option<Form>,
    /// A token that was just made; it cannot be shown again.
    token: Option<(String, zeroize::Zeroizing<String>)>,
    removing: Option<String>,
    error: Option<String>,
}

/// A short label for the eye, and the whole meaning for a screen reader.
fn named_button(ui: &mut Ui, icon: &str, label: &str, name: String, path: &str) -> bool {
    let response = ui.add(crate::buttons::Button::new(icon, label)).on_hover_text(name.as_str());
    crate::automation::mark(&response, path);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
    response.clicked()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn left(end: u64) -> String {
    match end.saturating_sub(now()) {
        0 => tr("ended").into(),
        s if s < 2 * HOUR => tr!("ends in {} min", s.div_ceil(60)),
        s if s < 48 * HOUR => tr!("ends in {n} hour" | "ends in {n} hours" % s.div_ceil(HOUR) as usize),
        s => tr!("ends in {n} day" | "ends in {n} days" % s.div_ceil(24 * HOUR) as usize),
    }
}

fn summary(limits: &Limits) -> String {
    let mut parts = vec![title(limits.level).to_owned()];
    parts.push(match &limits.servers {
        None => tr("all servers").into(),
        Some(chosen) => tr!("{n} server" | "{n} servers" % chosen.len()),
    });
    if !limits.folders.is_empty() {
        parts.push(tr!("folders: {}", limits.folders.join(", ")));
    }
    if let Some(end) = limits.expires_at {
        parts.push(left(end));
    }
    parts.join(" \u{b7} ")
}

impl Form {
    fn new(core: &Core, id: Option<String>, common: bool, name: String, limits: &Limits) -> Self {
        let chosen = limits.servers.clone().unwrap_or_default();
        let mut servers: Vec<_> = core.profile_infos().unwrap_or_default().into_iter()
            .map(|p| (chosen.contains(&p.id), p.id, p.name)).map(|(on, id, name)| (id, name, on)).collect();
        for id in chosen {
            if !servers.iter().any(|(known, ..)| *known == id) {
                servers.push((id, tr("Deleted profile").into(), true));
            }
        }
        Self {
            term: if id.is_some() { usize::MAX } else { 0 }, id, common, name, level: limits.level,
            all_servers: limits.servers.is_none(), servers, folders: limits.folders.join("\n"), expires_at: limits.expires_at, error: None,
        }
    }

    fn limits(&self) -> Limits {
        Limits {
            level: self.level,
            servers: (!self.all_servers).then(|| self.servers.iter().filter(|(.., on)| *on).map(|(id, ..)| id.clone()).collect()),
            folders: self.folders.lines().map(str::to_owned).collect(),
            expires_at: TERMS.get(self.term).map_or(self.expires_at, |(_, seconds)| seconds.map(|s| now() + s)),
        }
    }

    fn show(&mut self, ui: &mut Ui, t: &Tokens, unlocked: bool) -> (bool, bool) {
        if !self.common {
            crate::dialogs::field(ui, tr("Name"), |ui, label| {
                crate::automation::field(ui.add_enabled(self.id.is_none(), egui::TextEdit::singleline(&mut self.name).hint_text(tr("For example: Claude, web project"))), "assistants_ui.name").labelled_by(label)
            });
        }
        crate::dialogs::field(ui, tr("What it may do at most"), |ui, label| access_box(ui, "assistant-access", "assistant.access", &mut self.level, Some(label)));
        crate::dialogs::description(ui, explanation(self.level));
        ui.add_space(6.0);
        ui.strong(tr("Servers"));
        crate::automation::named(crate::classic::radio_value(ui, &mut self.all_servers, true, tr("All saved servers")), "assistant.servers.all");
        crate::automation::named(crate::classic::radio_value(ui, &mut self.all_servers, false, tr("Only these")), "assistant.servers.only");
        if !self.all_servers {
            if self.servers.is_empty() {
                ui.colored_label(t.warning, if unlocked { tr("There are no saved servers yet.") } else { tr("Unlock the vault to see your servers.") });
            }
            egui::ScrollArea::vertical().id_salt("assistant-servers").max_height(140.0).show(ui, |ui| {
                for (id, name, on) in &mut self.servers {
                    crate::automation::check(crate::classic::checkbox(ui, on, name.as_str()), &format!("assistant.server.{:x}", crate::automation::key(&*id)));
                }
            }).anchor(ui, "assistant.servers.list");
        }
        ui.add_space(6.0);
        crate::dialogs::field(ui, tr("Only these folders (one per line, empty means all)"), |ui, label| {
            crate::automation::field(ui.add(egui::TextEdit::multiline(&mut self.folders).desired_rows(2).hint_text("/srv/www")), "assistants_ui.folders").labelled_by(label)
        });
        if !self.folders.trim().is_empty() {
            crate::dialogs::description(ui, tr("File tools stay inside these folders. A command can reach any folder, so every command waits for you."));
        }
        if !self.common {
            crate::dialogs::field(ui, tr("How long"), |ui, label| {
                let kept = self.expires_at.map_or_else(|| tr(TERMS[0].0).to_owned(), |end| tr!("As now: {}", left(end)));
                let shown = TERMS.get(self.term).map_or(kept.as_str(), |(text, _)| tr(text)).to_owned();
                crate::automation::combo(egui::ComboBox::from_id_salt("assistant-term").selected_text(shown).width(260.0).show_styled(ui, |ui| {
                    if self.id.is_some() { crate::automation::named(ui.selectable_value(&mut self.term, usize::MAX, kept.as_str()), "assistant.duration.keep"); }
                    for (index, (text, _)) in TERMS.iter().enumerate() {
                        crate::automation::named(ui.selectable_value(&mut self.term, index, tr(text)), &format!("assistant.duration.{}", text.to_ascii_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_")));
                    }
                }), "assistant.duration").response.labelled_by(label)
            });
            crate::dialogs::description(ui, tr("When the time is over the token stops working, and what the assistant still does is stopped."));
        }
        if let Some(error) = &self.error {
            crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error)));
        }
        let mut done = (false, false);
        crate::dialogs::footer(ui, |ui| {
            let label = if self.id.is_none() && !self.common { tr("Create and show token") } else { tr("Save limits") };
            done.0 = crate::automation::named(ui.add(crate::dialogs::primary(ui, icons::SHIELD, label)), "assistant.submit").clicked();
            done.1 = crate::automation::named(ui.add(crate::dialogs::secondary(tr("Discard"))), "assistants_ui.discard").clicked();
        });
        done
    }
}

impl AssistantsPanel {
    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, core: &Arc<Core>, endpoint: Option<&str>) {
        crate::widgets::group_box(ui, tr("Limits for assistants"), t.card, |ui| {
            crate::dialogs::description(ui, tr("Give each assistant its own token, and it gets only what you choose here. The limit of a server (server settings, Options) applies as well: the smaller one counts."));
            if let Some((name, token)) = &self.token {
                let mut hide = false;
                crate::widgets::group_box(ui, "", t.card, |ui| {
                    ui.strong(tr!("Token for {name}", name));
                    ui.label(tr("Copy it now. Shibboleet does not keep it and cannot show it again."));
                    ui.add(egui::Label::new(RichText::new(token.as_str()).monospace()).wrap());
                    ui.horizontal_wrapped(|ui| {
                        if crate::automation::named(ui.add(crate::buttons::Button::new(icons::COPY, tr("Copy this token"))), "assistant.token.copy").clicked() {
                            ui.ctx().copy_text(token.to_string());
                        }
                        if crate::automation::named(ui.add(crate::buttons::Button::new(icons::COPY, tr("Copy configuration"))), "assistants_ui.copy_configuration").clicked() {
                            let url = endpoint.unwrap_or("http://127.0.0.1:8765/mcp");
                            let config = serde_json::json!({"mcpServers": {"shibboleet": {"url": url, "headers": {"Authorization": format!("Bearer {}", token.as_str())}}}});
                            ui.ctx().copy_text(serde_json::to_string_pretty(&config).unwrap_or_default());
                        }
                        hide = crate::automation::named(ui.add(crate::buttons::Button::new(icons::CHECK, tr("I have copied it"))), "assistants_ui.i_have_copied_it").clicked();
                    });
                });
                if hide { self.token = None; }
            }
            if let Some(error) = &self.error {
                crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error)));
            }
            let all = core.assistants();
            let row = |ui: &mut Ui, name: &str, limits: &Limits, buttons: &mut dyn FnMut(&mut Ui)| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.strong(name);
                        ui.add(egui::Label::new(RichText::new(summary(limits)).weak()).wrap());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| buttons(ui));
                });
                ui.separator();
            };
            let mut edit = None;
            row(ui, tr("Common token and programs on this computer"), &all.common, &mut |ui| {
                if named_button(ui, icons::PEN_TO_SQUARE, tr("Change"), tr("Change the limits of the common token").to_owned(), "assistants.common.edit") {
                    edit = Some(Form::new(core, None, true, String::new(), &all.common));
                }
            });
            for one in &all.named {
                row(ui, &one.name, &one.limits, &mut |ui| {
                    let key = crate::automation::key(&one.id);
                    if named_button(ui, icons::TRASH, tr("Remove"), tr!("Remove {}", one.name), &format!("assistants.item.{key:x}.remove")) {
                        self.removing = Some(one.id.clone());
                    }
                    if named_button(ui, icons::PEN_TO_SQUARE, tr("Change"), tr!("Change the limits of {}", one.name), &format!("assistants.item.{key:x}.edit")) {
                        edit = Some(Form::new(core, Some(one.id.clone()), false, one.name.clone(), &one.limits));
                    }
                });
                if self.removing.as_deref() == Some(one.id.as_str()) {
                    ui.label(tr!("Remove {}? Its token stops working at once.", one.name));
                    crate::dialogs::footer(ui, |ui| {
                        if crate::automation::named(ui.add(crate::dialogs::danger(ui, icons::TRASH, tr("Remove assistant"))), "assistants_ui.remove_assistant").clicked() {
                            self.error = core.remove_assistant(&one.id).err();
                            self.removing = None;
                        }
                        if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Keep assistant"))), "assistants_ui.keep_assistant").clicked() { self.removing = None; }
                    });
                }
            }
            if edit.is_some() {
                self.form = edit;
                self.error = None;
            }
            match &mut self.form {
                None => {
                    if crate::automation::named(ui.add(crate::buttons::Button::new(icons::PLUS, tr("Add assistant"))), "assistants_ui.add_assistant").clicked() {
                        self.form = Some(Form::new(core, None, false, String::new(), &Limits::default()));
                    }
                }
                Some(form) => {
                    let title = match (&form.id, form.common) {
                        (_, true) => tr("Common token").to_owned(),
                        (Some(_), _) => form.name.clone(),
                        _ => tr("New assistant").to_owned(),
                    };
                    let (save, cancel) = crate::widgets::group_box(ui, &title, t.card, |ui| form.show(ui, t, core.is_unlocked()));
                    if save {
                        let result = match (&form.id, form.common) {
                            (None, false) => core.add_assistant(&form.name, form.limits()).map(Some),
                            (id, _) => core.limit_assistant(id.as_deref(), form.limits()).map(|()| None),
                        };
                        match result {
                            Ok(token) => {
                                if let Some(token) = token { self.token = Some((form.name.trim().to_owned(), token)); }
                                self.form = None;
                            }
                            Err(error) => form.error = Some(error),
                        }
                    } else if cancel {
                        self.form = None;
                    }
                }
            }
        });
    }
}

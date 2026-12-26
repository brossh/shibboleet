//! Opening tabs again: after a start, and from a set that was saved by name.

use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;
use crate::buttons::Button;
use crate::workplace::{NamedWorkplace, SavedLayout, SavedTab, SavedView, Workplace};
use crate::{dialogs, icons};

/// A tab whose server is not connected yet.
pub(super) struct WaitingTab {
    /// Its place among the tabs of its set.
    place: usize,
    /// It was the one on the screen.
    active: bool,
    tab: SavedTab,
}

#[cfg(test)]
impl WaitingTab {
    pub fn missed(&self) -> u8 { self.tab.missed }
}

/// A server that stays away is not called for ever at each start.
const MOST_MISSED: u8 = 5;
/// How often the open tabs are written down, so a crash does not lose them.
const NOTE_EVERY: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct WorkplaceWindow {
    pub open: bool,
    name: String,
    error: Option<String>,
    removing: Option<usize>,
}

impl BrosshApp {
    /// The tabs as they are now, together with those that still wait for their server.
    pub(super) fn current_workplace(&self) -> Workplace {
        let mut place = Workplace { profiles_hidden: self.workspace_focus, ..Default::default() };
        for window in &self.windows {
            let Some(live) = self.core.session(window.session_id()) else { continue; };
            // Only what can be opened again by the name of a saved profile.
            if !self.profiles.iter().any(|p| p.name == live.profile.name) { continue; }
            let Some(view) = window.saved_view() else { continue; };
            if self.workspace_active == Some(window.viewport) { place.active = Some(place.tabs.len()); }
            place.tabs.push(SavedTab { profile: live.profile.name.clone(), view, detached: window.detached, missed: 0 });
        }
        for waiting in &self.waiting_tabs {
            let at = waiting.place.min(place.tabs.len());
            place.tabs.insert(at, waiting.tab.clone());
            match &mut place.active {
                Some(active) if *active >= at => *active += 1,
                None if waiting.active => place.active = Some(at),
                _ => {}
            }
        }
        place
    }

    /// Open the tabs of `place`, connecting where that is needed.
    pub(super) fn open_workplace(&mut self, ctx: &egui::Context, place: Workplace) {
        let offset = self.windows.len() + self.waiting_tabs.len();
        let mut missing: Vec<String> = Vec::new();
        for (index, tab) in place.tabs.iter().enumerate() {
            if !self.profiles.iter().any(|p| p.name == tab.profile) {
                if !missing.contains(&tab.profile) { missing.push(tab.profile.clone()); }
                continue;
            }
            self.waiting_tabs.push(WaitingTab { place: offset + index, active: place.active == Some(index), tab: tab.clone() });
        }
        for name in missing { self.log(LogLevel::Warning, format!("{name}: this profile is no longer saved, its tabs were left out.")); }
        if place.profiles_hidden { self.workspace_focus = true; }
        for name in place.profiles() {
            let live = self.core.sessions().into_iter().find(|s| s.profile.name == name && !s.session.is_closed());
            match live {
                Some(live) => self.open_waiting_tabs(ctx, live.id),
                None if self.profiles.iter().any(|p| p.name == name) => self.connect(name, None),
                None => {}
            }
        }
    }

    /// While tabs of a server wait, they decide what opens after login, not its profile.
    pub(super) fn tabs_wait_for(&self, session_id: u64) -> bool {
        !self.waiting_tabs.is_empty() && self.core.session(session_id)
            .is_some_and(|live| self.waiting_tabs.iter().any(|w| w.tab.profile == live.profile.name))
    }

    /// The server of these tabs answers: put them where they were.
    pub(super) fn open_waiting_tabs(&mut self, ctx: &egui::Context, session_id: u64) {
        let Some(live) = self.core.session(session_id) else { return; };
        let (mut ready, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting_tabs).into_iter()
            .partition(|w| w.tab.profile == live.profile.name);
        self.waiting_tabs = rest;
        ready.sort_by_key(|w| w.place);
        for WaitingTab { place, active, tab } in ready {
            let before = self.workspace_active;
            // A person who already works in a tab of their own is not taken away from it.
            let free = before.is_none_or(|id| self.windows.iter().any(|w| w.viewport == id && w.place.is_some()));
            let count = self.windows.len();
            match tab.view {
                SavedView::Terminal { layout, folders, active } => self.open_saved_terminal(ctx, session_id, &layout, &folders, active),
                SavedView::Files { local, remote } => self.open_sftp_in(ctx, session_id, Some((local, remote))),
                SavedView::System => self.open_system(ctx, session_id),
            }
            if self.windows.len() == count { continue; }
            let mut window = self.windows.pop().expect("just opened");
            window.place = Some(place);
            window.detached = tab.detached;
            let viewport = window.viewport;
            let at = self.windows.iter().position(|w| w.place.is_some_and(|other| other > place)).unwrap_or(self.windows.len());
            self.windows.insert(at, window);
            self.activate_workspace(ctx, if active && free && !tab.detached { Some(viewport) } else { before });
        }
    }

    fn open_saved_terminal(&mut self, ctx: &egui::Context, session_id: u64, layout: &SavedLayout, folders: &[Option<String>], active: usize) {
        if !layout.fits() { return self.open_terminal(ctx, session_id); }
        // A command of the profile may be a program that would get the "cd" as input.
        let own_command = self.core.session(session_id).and_then(|live| self.core.get_profile_preferences(&live.profile.name).ok())
            .is_some_and(|(_, preferences)| preferences.terminal.execute_remote_command);
        let go = |index: usize| folders.get(index).cloned().flatten()
            .filter(|folder| !own_command && folder.starts_with('/') && !folder.chars().any(char::is_control)).map(|folder| cd_command(&folder));
        let count = self.windows.len();
        self.open_terminal_with_command(ctx, session_id, go(0));
        if self.windows.len() == count { return; }
        let mut others = Vec::new();
        for index in 1..layout.count() {
            let Some((_, tab)) = self.make_terminal(ctx, session_id, go(index)) else { return; };
            others.push(tab);
        }
        if let Some(window) = self.windows.last_mut() { window.set_panes(layout.numbered(), others, active as u64); }
    }

    /// Tabs whose server could not be reached stay in the notes for a later start.
    pub(super) fn server_was_missed(&mut self, profile: &str) {
        let mut count = 0;
        for waiting in self.waiting_tabs.iter_mut().filter(|w| w.tab.profile == profile) {
            waiting.tab.missed = waiting.tab.missed.saturating_add(1);
            count += 1;
        }
        self.waiting_tabs.retain(|w| w.tab.missed < MOST_MISSED);
        if count > 0 {
            self.log(LogLevel::Warning, format!("{profile} could not be reached. Its tabs open again as soon as you connect to it."));
        }
    }

    /// Saved sets follow a server that got another name.
    pub(super) fn profile_renamed(&mut self, old: &str, new: &str) {
        self.core.transfers().rename_server(old, new);
        self.core.rename_file_services(old, new);
        for waiting in self.waiting_tabs.iter_mut().filter(|w| w.tab.profile == old) { waiting.tab.profile = new.to_owned(); }
        let before = self.settings.workplaces.clone();
        for saved in &mut self.settings.workplaces { saved.place.rename_profile(old, new); }
        if self.settings.workplaces != before { self.save_settings(); }
    }

    /// Write down what is open, if that has changed.
    pub(super) fn note_workplace(&mut self, now: bool) {
        // Before the vault is open nothing has been restored yet, and there is nothing to note.
        if !self.autoconnect_done || !(now || self.workplace_noted.elapsed() >= NOTE_EVERY) { return; }
        self.workplace_noted = Instant::now();
        let place = self.current_workplace();
        let mut sessions: Vec<String> = self.core.sessions().iter().filter(|s| !s.session.is_closed())
            .map(|s| s.profile.name.clone()).collect();
        for waiting in &self.waiting_tabs {
            if !sessions.contains(&waiting.tab.profile) { sessions.push(waiting.tab.profile.clone()); }
        }
        if self.settings.last_workplace != place || self.settings.last_sessions != sessions {
            self.settings.last_workplace = place;
            self.settings.last_sessions = sessions;
            self.save_settings();
        }
    }

    pub(super) fn workplaces_window(&mut self, ctx: &egui::Context) {
        if !self.workplaces.open { return; }
        let t = Tokens::get(ctx);
        let current = self.current_workplace();
        let all = self.settings.workplaces.clone();
        let window = &mut self.workplaces;
        let (mut open, mut close, mut chosen) = (true, false, None);
        let mut changed = None;
        dialogs::Dialog::new(tr("Workspaces")).id(egui::Id::unique("workplaces")).open(&mut open).default_width(560.0).show(ctx, |ui| {
            dialogs::description(ui, tr("Save the open tabs under a name and open them all again with one click: servers, panes and their sizes, and folders."));
            if all.is_empty() { ui.weak(tr("Nothing is saved yet.")); }
            egui::ScrollArea::vertical().id_salt("workplace-list").max_height(320.0).show(ui, |ui| {
                for (index, saved) in all.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - 270.0).max(120.0));
                            crate::automation::text(&ui.add(egui::Label::new(RichText::new(&saved.name).strong()).truncate()), &format!("workspaces.name.{:x}", crate::automation::key(&saved.name)));
                            ui.add(egui::Label::new(RichText::new(saved.place.summary()).weak()).truncate());
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if crate::automation::named(ui.add(Button::icon(icons::TRASH, tr!("Delete {}", saved.name))), &format!("workspaces.delete.{:x}", crate::automation::key(&saved.name))).on_hover_text(tr("Delete")).clicked() { window.removing = Some(index); }
                            if crate::automation::named(ui.add_enabled(!current.tabs.is_empty(), Button::new(icons::SAVE, tr("Update"))), &format!("workspaces.update.{:x}", crate::automation::key(&saved.name)))
                                .on_hover_text(tr("Replace it with the tabs that are open now")).clicked() {
                                let mut list = all.clone();
                                list[index].place = current.clone();
                                changed = Some(list);
                            }
                            if crate::automation::named(ui.add(Button::new(icons::PLAY, tr("Open"))), &format!("workspaces.open.{:x}", crate::automation::key(&saved.name))).on_hover_text(tr!("Open {}", saved.name)).clicked() { chosen = Some(saved.place.clone()); }
                        });
                    });
                    if window.removing == Some(index) {
                        dialogs::footer(ui, |ui| {
                            if crate::automation::named(ui.add(dialogs::danger(ui, icons::TRASH, tr("Delete workspace"))), "app.workplaces.workplaces_window.delete_workspace").clicked() {
                                let mut list = all.clone();
                                list.remove(index);
                                changed = Some(list);
                                window.removing = None;
                            }
                            if crate::automation::named(ui.add(dialogs::secondary(tr("Keep"))), "app.workplaces.workplaces_window.keep").clicked() { window.removing = None; }
                        });
                    }
                    ui.separator();
                }
            }).anchor(ui, "workspaces.list");
            ui.add_space(6.0);
            let saves = !current.tabs.is_empty();
            dialogs::field(ui, tr("Save the open tabs as"), |ui, label| {
                crate::automation::field(ui.add_enabled(saves, egui::TextEdit::singleline(&mut window.name).hint_text(tr("For example: Shop"))), "app.workplaces.workplaces_window.name").labelled_by(label)
            });
            if saves { dialogs::description(ui, current.summary()); }
            else { dialogs::description(ui, tr("Open a terminal or files of a saved server first.")); }
            if let Some(error) = &window.error { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error))); }
            dialogs::footer(ui, |ui| {
                if crate::automation::named(ui.add_enabled(saves, dialogs::primary(ui, icons::SAVE, tr("Save workspace"))), "app.workplaces.workplaces_window.save_workspace").clicked() {
                    let name = window.name.trim();
                    window.error = if name.is_empty() { Some(tr("Enter a name.").into()) }
                        else if all.iter().any(|w| w.name.eq_ignore_ascii_case(name)) { Some(tr("This name is taken. Press Update in its row to replace it.").into()) }
                        else {
                            let mut list = all.clone();
                            list.push(NamedWorkplace { name: name.to_owned(), place: current.clone() });
                            changed = Some(list);
                            None
                        };
                    if window.error.is_none() { window.name.clear(); }
                }
                close = crate::automation::named(ui.add(dialogs::secondary(tr("Close"))), "app.workplaces.workplaces_window.close").clicked();
            });
        });
        if let Some(list) = changed {
            self.settings.workplaces = list;
            self.save_settings();
        }
        if let Some(place) = chosen {
            self.open_workplace(ctx, place);
            close = true;
        }
        if !open || close { self.workplaces = WorkplaceWindow::default(); }
    }
}

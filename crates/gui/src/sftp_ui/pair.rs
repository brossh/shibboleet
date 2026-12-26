//! Another server in the left panel instead of this computer. It is a file
//! manager of its own that shows only its remote pane, so everything one can do
//! with files works there too. What goes from one panel to the other becomes a
//! copy between the two servers.

use crate::automation::Area as _;
use crate::i18n::tr;
use super::background::busy;
use super::rows::Chosen;
use super::*;
use crate::buttons::Button;
use crate::core::{LiveSession, SessionHold};
use crate::icons;
use crate::remote_dialog::{host_first, Answer, RemoteDialog};
use crate::remote_fs::Place;

/// More profiles than this get a search field.
const SEARCH_FROM: usize = 6;

/// The other server a panel copies to.
#[derive(Clone)]
pub(super) struct Toward {
    pub name: String,
    pub ready: bool,
}

/// What a panel knows about the one beside it.
#[derive(Default)]
pub(super) struct Pair {
    /// What is in the left panel, if it is not this computer.
    left: Option<Left>,
    /// This file manager is itself the left panel of another one.
    pub is_left: bool,
    pub toward: Option<Toward>,
    left_was_active: bool,
    /// Rows of the left panel that are to be copied, and the folder they go to.
    out: Vec<(Chosen, Option<String>)>,
    /// Rows of the other panel are being dragged: they may be dropped here.
    pub incoming: Option<String>,
    pub dropped: Option<(String, Option<String>)>,
    /// What was copied to the clipboard here, for the other panel.
    clipped: Vec<Row>,
    clipped_now: bool,
    /// The clipboard holds rows of the other panel.
    pub across: bool,
    pub paste: bool,
    pub differences: Option<Arc<DirComparison>>,
    choices: Option<Choices>,
    pick: Option<Pick>,
    /// Asks for the address of a server that has no profile.
    other: Option<RemoteDialog>,
    /// Servers that were in the left panel and still have something to copy.
    parked: Vec<Box<SftpTab>>,
}

enum Left {
    Connecting(Attempt),
    Failed { profile: String, folder: Option<String>, error: String },
    Open { tab: Box<SftpTab>, _hold: Option<SessionHold> },
}

/// A login that the left panel waits for. It ends with the panel.
struct Attempt {
    profile: String,
    folder: Option<String>,
    core: Arc<Core>,
    task: tokio::task::JoinHandle<()>,
    result: Arc<Mutex<Option<Result<Arc<LiveSession>, String>>>>,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if self.task.is_finished() { return; }
        if let Some(attempt) = self.core.attempt_for(&self.profile) { self.core.cancel_attempt(attempt); }
        self.task.abort();
    }
}

#[derive(Clone)]
enum Pick {
    ThisComputer,
    Server(String),
    /// A server without a profile that has a window.
    Network(u64),
    /// A saved server without SSH.
    Saved(String),
    /// A server that is not in the list.
    Other,
}

/// The servers to choose from, as they were when the menu was opened.
struct Choices {
    filter: String,
    servers: Vec<Server>,
    /// Why the saved servers are missing.
    error: Option<String>,
}

struct Server {
    pick: Pick,
    profile: String,
    account: String,
    connected: bool,
}

impl Choices {
    fn new(core: &Core) -> Self {
        let live = core.sessions();
        let connected = |name: &str| live.iter().any(|s| s.profile.name == name && !s.session.is_closed());
        let places = core.transfers().places();
        // A saved server that has a window is listed as that.
        let has_window = |id: &str| places.iter().any(|place| place.3.as_deref() == Some(id));
        let servers = core.profiles().and_then(|profiles| {
            let mut saved = core.saved_servers()?;
            saved.extend(core.file_services()?);
            Ok((profiles, saved))
        }).map(|(profiles, saved)| {
            // Without SSH there is no SFTP; the other files of that server are in the list.
            let mut servers: Vec<Server> = profiles.into_iter().filter(|p| core.uses_ssh(&p.name))
                .map(|p| Server { pick: Pick::Server(p.name.clone()), connected: connected(&p.name), account: format!("{}@{}", p.user, p.host), profile: p.name }).collect();
            servers.extend(saved.into_iter().filter(|server| !has_window(&server.id))
                .map(|server| Server { pick: Pick::Saved(server.id), profile: server.name, account: server.account, connected: false }));
            servers.sort_by_cached_key(|server| (!server.connected, server.profile.to_lowercase()));
            servers
        });
        let open = places.iter().cloned().map(|(id, title, account, _)| Server { pick: Pick::Network(id), profile: host_first(&title), account, connected: true });
        let (mut all, error) = match servers { Ok(servers) => (servers, None), Err(error) => (Vec::new(), Some(error)) };
        let at = all.iter().take_while(|server| server.connected).count();
        all.splice(at..at, open);
        Self { filter: String::new(), servers: all, error }
    }

    fn ui(&mut self, ui: &mut Ui, current: Option<&str>) -> Option<Pick> {
        let mut pick = None;
        ui.set_width(330.0);
        if crate::automation::named(ui.add(Button::selectable(current.is_none(), icons::DISPLAY, tr("This computer"))), "place.computer").clicked() { pick = Some(Pick::ThisComputer); }
        if crate::automation::named(ui.add(Button::new(icons::FOLDER_TREE, tr("Other server…")).hint(if cfg!(feature = "s3") { tr("FTPS, WebDAV, a Windows share or S3") } else { tr("FTPS, WebDAV or a Windows share") })), "place.other").clicked() { pick = Some(Pick::Other); }
        ui.separator();
        if let Some(error) = &self.error { ui.weak(crate::i18n::shown(error)); }
        let servers = &self.servers;
        if servers.is_empty() {
            if self.error.is_none() { ui.weak(tr("No saved servers yet.")); }
            return pick;
        }
        let mut enter = false;
        if servers.len() > SEARCH_FROM {
            let field = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Find a server")).desired_width(f32::INFINITY).align(egui::Align2::LEFT_CENTER)), "sftp_ui.pair.filter");
            if ui.memory(|m| m.focused().is_none()) { field.request_focus(); }
            enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        }
        let wanted = self.filter.trim().to_lowercase();
        let mut found = servers.iter().filter(|s| s.profile.to_lowercase().contains(&wanted) || s.account.to_lowercase().contains(&wanted)).peekable();
        if found.peek().is_none() { ui.weak(tr("No server with this name.")); }
        else if let Some(first) = found.peek().filter(|_| enter && !wanted.is_empty()) { pick = Some(first.pick.clone()); }
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            let mut above = None;
            for server in found {
                if above != Some(server.connected) {
                    ui.weak(if server.connected { tr("Connected") } else { tr("Saved servers") });
                    above = Some(server.connected);
                }
                let button = Button::selectable(current == Some(server.profile.as_str()), if server.connected { icons::PLUG_CIRCLE_CHECK } else { icons::HARD_DRIVE }, short(&server.profile, 26))
                    .shortcut_text(short(&server.account, 24)).hint(if server.account.is_empty() { server.profile.clone() } else { format!("{} · {}", server.profile, server.account) });
                let row = crate::automation::named(ui.add(button), &format!("place.server.{:x}", crate::automation::key((&server.profile, &server.account, server.connected))));
                crate::automation::value(&row, &server.profile);
                if row.clicked() { pick = Some(server.pick.clone()); }
            }
        }).anchor(ui, "place.list");
        pick
    }
}

/// A name that leaves room for what is beside it.
pub(crate) fn short(name: &str, most: usize) -> String {
    if name.chars().count() <= most { return name.to_owned(); }
    name.chars().take(most - 1).chain(['…']).collect()
}

impl Toward {
    /// "Copy to backup"
    pub fn verb(&self) -> String { tr!("Copy to {}", short(&self.name, 20)) }
}

impl SftpTab {
    /// The server as the person knows it.
    pub(super) fn server_name(&self) -> String {
        if self.profile_name.is_empty() { host_first(&self.title) } else { self.profile_name.clone() }
    }

    pub(super) fn left_tab(&self) -> Option<&SftpTab> {
        match &self.pair.left { Some(Left::Open { tab, .. }) => Some(tab), _ => None }
    }

    pub(super) fn left_tab_mut(&mut self) -> Option<&mut SftpTab> {
        match &mut self.pair.left { Some(Left::Open { tab, .. }) => Some(tab), _ => None }
    }

    /// Something else than this computer is in the left panel.
    pub(super) fn has_left(&self) -> bool { self.pair.left.is_some() }

    /// The connection the left panel needs.
    pub fn left_session(&self) -> Option<u64> { self.left_tab().map(|tab| tab.session_id) }

    /// Take over the left panel of the window this one replaces.
    pub fn take_left_from(&mut self, before: &mut SftpTab) {
        self.pair.left = before.pair.left.take();
        self.pair.parked.append(&mut before.pair.parked);
        self.split = before.split;
    }

    /// `previous` was connected again as `session_id`. True if the left panel needed it.
    pub fn left_reconnected(&mut self, previous: u64, session_id: u64) -> bool {
        let Some(folder) = self.left_tab().filter(|tab| tab.session_id == previous).map(|tab| tab.folder_of(Side::Remote)) else { return false; };
        if let Some(live) = self.core.session(session_id) { self.show_left(&live, Some(folder)); }
        true
    }

    /// The heading of the left panel: a menu to choose what is in it.
    pub(super) fn place_menu(&mut self, ui: &mut Ui, color: egui::Color32) -> egui::Id {
        let (name, icon) = if self.pair.is_left { (self.server_name(), icons::HARD_DRIVE) } else { (tr("Local files").to_owned(), icons::DISPLAY) };
        let current = self.pair.is_left.then_some(name.as_str());
        let (pick, id) = place_menu(ui, &self.core, &mut self.pair.choices, &name, icon, color, current);
        self.pair.pick = pick.or(self.pair.pick.take());
        id
    }

    /// Connect a server in the left panel, or show it if it is connected.
    pub fn open_left(&mut self, profile: &str, folder: Option<String>) {
        let live = self.core.sessions().into_iter().find(|s| s.profile.name == profile && !s.session.is_closed());
        if let Some(live) = live { return self.show_left(&live, folder); }
        self.note(tr!("Connecting to {profile} for the left panel.", profile));
        let result: Arc<Mutex<Option<_>>> = Arc::default();
        let (slot, core, ctx, name) = (result.clone(), self.core.clone(), self.ctx.clone(), profile.to_owned());
        let task = self.rt.spawn(async move {
            let done = core.login_quietly(&name).await;
            if let Err(error) = &done { core.error(format!("{name}: {error}")); }
            core.notify(UiEvent::ConnectFinished { profile: name, success: done.is_ok() });
            *lock(&slot) = Some(done);
            ctx.request_repaint();
        });
        self.set_left(Some(Left::Connecting(Attempt { profile: profile.to_owned(), folder, core: self.core.clone(), task, result })));
    }

    fn show_left(&mut self, live: &Arc<LiveSession>, folder: Option<String>) {
        let preferences = self.core.get_profile_preferences(&live.profile.name).map(|(_, preferences)| preferences).unwrap_or_default();
        let mut tab = SftpTab::open_for_profile(
            self.core.clone(), &self.rt, self.ctx.clone(), live.session.clone(), live.id, live.profile.name.clone(), live.label(),
            folder.unwrap_or(preferences.services.sftp_start_directory), preferences.sftp.local_directory, preferences.sftp.file_column_widths,
            self.queue.clone(), Box::new(|_| {}),
        );
        tab.pair.is_left = true;
        tab.protected = preferences.park.protected;
        self.set_left(Some(Left::Open { tab: Box::new(tab), _hold: self.core.hold_session(live.id) }));
        self.active = Side::Local;
        self.dialog = None;
    }

    /// Open a saved server without SSH in the left panel.
    pub fn open_left_saved(&mut self, id: &str) {
        match self.core.saved_place(id) {
            Ok(place) => self.open_left_network(place),
            Err(error) => self.core.error(error),
        }
    }

    /// Open a server without a profile in the left panel.
    pub fn open_left_network(&mut self, place: Place) {
        let title = &place.title;
        self.note(tr!("Connecting to {title} for the left panel.", title));
        let (core, name) = (self.core.clone(), title.clone());
        let mut tab = SftpTab::open_network(self.core.clone(), &self.rt, self.ctx.clone(), place, Box::new(move |opened| {
            if let Err(error) = opened { core.error(format!("{name}: {error}")); }
        }));
        tab.pair.is_left = true;
        self.set_left(Some(Left::Open { tab: Box::new(tab), _hold: None }));
        self.active = Side::Local;
        self.dialog = None;
    }

    /// Something else is in the left panel now. A server without a session lives in its
    /// panel, so it waits in the background until its copies have ended.
    fn set_left(&mut self, left: Option<Left>) {
        if let Some(Left::Open { tab, .. }) = std::mem::replace(&mut self.pair.left, left) {
            if tab.webdav && self.queue.needs(tab.session_id) { self.pair.parked.push(tab); }
        }
    }

    /// Put this computer back into the left panel.
    pub fn close_left(&mut self) {
        self.set_left(None);
        self.pair.toward = None;
        self.pair.across = false;
        self.read_local();
    }

    /// Whatever has happened to the left panel since the last frame. This comes before the panels are drawn.
    pub(super) fn watch_left(&mut self, ctx: &egui::Context) {
        let queue = &self.queue;
        self.pair.parked.retain(|tab| queue.needs(tab.session_id));
        let done = match &self.pair.left {
            Some(Left::Connecting(attempt)) => lock(&attempt.result).take().map(|done| (done, attempt.profile.clone(), attempt.folder.clone())),
            _ => None,
        };
        match done {
            Some((Ok(live), _, folder)) => self.show_left(&live, folder),
            Some((Err(error), profile, folder)) => self.pair.left = Some(Left::Failed { profile, folder, error }),
            None => {}
        }
        let me = Toward { name: self.server_name(), ready: self.connected() };
        let dragged = egui::DragAndDrop::payload::<String>(ctx).map(|id| id.as_str().to_owned());
        let mine = dragged.clone().filter(|id| self.drag_rows.get(id).is_some_and(|(side, _)| *side == Side::Remote));
        let differences = if self.left_tab().is_some() { self.comparison() } else { None };
        let (hidden, cache, refresh, exists, paused, right) = (self.show_hidden, self.cache_folders, self.auto_refresh, self.if_exists[0], self.enqueue_paused[0], self.active == Side::Remote);
        self.pair.left_was_active = !right;
        let Some(tab) = self.left_tab_mut() else {
            self.pair.toward = match &self.pair.left {
                Some(Left::Connecting(Attempt { profile, .. }) | Left::Failed { profile, .. }) => Some(Toward { name: profile.clone(), ready: false }),
                _ => None,
            };
            self.pair.incoming = None;
            return;
        };
        tab.take_answers();
        tab.watch_folders(ctx);
        tab.save_display_soon(ctx);
        if tab.cache_folders != cache { tab.set_cache_folders(cache); }
        (tab.show_hidden, tab.auto_refresh, tab.if_exists[1], tab.enqueue_paused[1]) = (hidden, refresh, exists, paused);
        tab.active = if right { Side::Local } else { Side::Remote };
        tab.pair.toward = Some(me);
        tab.pair.incoming = mine;
        tab.pair.differences = differences;
        let theirs = dragged.filter(|id| tab.drag_rows.contains_key(id));
        let toward = Toward { name: tab.server_name(), ready: tab.connected() };
        (self.pair.incoming, self.pair.toward) = (theirs, Some(toward));
    }

    /// Ctrl+C and Ctrl+V belong to the panel the person worked in last.
    pub(super) fn panel_keys(&mut self, ui: &mut Ui) {
        if self.active == Side::Local {
            if let Some(tab) = self.left_tab_mut() { return tab.clipboard_keys(ui); }
        }
        self.clipboard_keys(ui);
    }

    /// The left panel, whatever is in it.
    pub(super) fn left_ui(&mut self, ui: &mut Ui, t: &Tokens) {
        enum Next { Nothing, Pick(Pick), Open(String, Option<String>), Again(u64), Edit(String) }
        let mut next = Next::Nothing;
        match &mut self.pair.left {
            None => {
                self.pane_ui(ui, t, Side::Local);
                if let Some(pick) = self.pair.pick.take() { next = Next::Pick(pick); }
            }
            Some(Left::Open { tab, .. }) => {
                tab.works_ui(ui);
                if tab.webdav {
                    let failed = { let shared = lock(&tab.shared); shared.client.is_none() && !shared.loading };
                    if failed {
                        ui.horizontal(|ui| {
                            ui.colored_label(t.danger, "●");
                            ui.label(tr("This server could not be connected."));
                            if crate::automation::named(ui.add(Button::new(icons::ROTATE, tr("Try again"))), "place.retry").clicked() { next = Next::Again(tab.session_id); }
                            if let Some(id) = self.queue.place(tab.session_id).and_then(|place| place.saved) {
                                if crate::automation::named(ui.add(Button::new(icons::PEN_TO_SQUARE, tr("Edit server…"))), "sftp_ui.pair.left_ui.edit_server").clicked() { next = Next::Edit(id); }
                            }
                        });
                    }
                } else if self.core.session(tab.session_id).is_none_or(|live| live.session.is_closed()) {
                    ui.horizontal(|ui| {
                        ui.colored_label(t.danger, "●");
                        ui.label(tr("The connection is lost."));
                        if crate::automation::named(ui.add(Button::new(icons::ROTATE, tr("Reconnect"))), "sftp_ui.pair.left_ui.reconnect").clicked() { next = Next::Open(tab.server_name(), Some(tab.folder_of(Side::Remote))); }
                    });
                }
                tab.pane_ui(ui, t, Side::Remote);
                if let Some(pick) = tab.pair.pick.take() { next = Next::Pick(pick); }
            }
            Some(waiting) => {
                let (profile, folder, error) = match waiting {
                    Left::Failed { profile, folder, error } => (profile.clone(), folder.clone(), Some(error.clone())),
                    Left::Connecting(attempt) => (attempt.profile.clone(), attempt.folder.clone(), None),
                    Left::Open { .. } => return,
                };
                let (pick, _) = place_menu(ui, &self.core, &mut self.pair.choices, &profile, icons::HARD_DRIVE, t.text, Some(&profile));
                if let Some(pick) = pick { next = Next::Pick(pick); }
                ui.add_space((ui.available_height() * 0.3).min(120.0));
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let Some(error) = error else {
                        busy(ui);
                        ui.label(tr!("Connecting to {profile}…", profile));
                        if self.core.challenges().iter().any(|asked| asked.profile == profile) { ui.weak(tr("The server has a question for you in the main window.")); }
                        if crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Cancel"))), "sftp_ui.pair.left_ui.cancel").clicked() { next = Next::Pick(Pick::ThisComputer); }
                        return;
                    };
                    ui.label(tr!("{profile} could not be connected.", profile));
                    ui.add(egui::Label::new(RichText::new(crate::i18n::shown(error)).color(t.danger)).wrap());
                    if crate::automation::named(ui.add(Button::new(icons::ROTATE, tr("Try again"))), "place.retry").clicked() { next = Next::Open(profile.clone(), folder.clone()); }
                    if crate::automation::named(ui.add(Button::new(icons::DISPLAY, tr("Show this computer"))), "sftp_ui.pair.left_ui.show_this_computer").clicked() { next = Next::Pick(Pick::ThisComputer); }
                });
            }
        }
        match next {
            Next::Pick(Pick::ThisComputer) => if self.has_left() { self.close_left(); },
            Next::Pick(Pick::Server(profile)) => if self.left_tab().is_none_or(|tab| tab.webdav || tab.server_name() != profile) { self.open_left(&profile, None); },
            Next::Pick(Pick::Other) => self.pair.other = Some(RemoteDialog::default()),
            Next::Pick(Pick::Saved(id)) => self.open_left_saved(&id),
            Next::Edit(id) if self.core.service_of(&id).is_some() => if let Some((profile, service)) = self.core.service_of(&id) { self.core.notify(crate::core::UiEvent::EditService { profile, service }); },
            Next::Edit(id) => match self.core.saved_server(&id) {
                Ok(server) => self.pair.other = Some(RemoteDialog::edit(server)),
                Err(error) => self.core.error(error),
            },
            Next::Pick(Pick::Network(id)) | Next::Again(id) => match self.queue.place(id) {
                // It may have been changed since.
                Some(place) => { let now = place.saved.as_deref().and_then(|id| self.core.saved_place(id).ok()); self.open_left_network(now.unwrap_or(place)); }
                None => self.note(tr("The window of this server was closed.")),
            },
            Next::Open(profile, folder) => self.open_left(&profile, folder),
            Next::Nothing => {}
        }
    }

    /// What the person did in the panels that concerns both. This comes after they were drawn.
    pub(super) fn settle_panels(&mut self, ctx: &egui::Context, t: &Tokens) {
        if let Some(dialog) = &mut self.pair.other {
            let answer = dialog.show(ctx, &self.core);
            if !matches!(answer, Answer::Waiting) { self.pair.other = None; }
            match answer {
                Answer::Waiting | Answer::Cancelled => {}
                Answer::Open(place) => self.open_left_network(place),
                Answer::Saved(id) => self.open_left_saved(&id),
            }
        }
        let ask = self.dialog.is_none();
        let Some(mut left) = self.pair.left.take() else { return; };
        let Left::Open { tab, .. } = &mut left else { self.pair.left = Some(left); return; };
        if ask { tab.dialog_ui(ctx, t); }
        self.log.append(&mut tab.log);
        (self.if_exists[0], self.enqueue_paused[0]) = (tab.if_exists[1], tab.enqueue_paused[1]);
        // A click in the left panel makes it the active one.
        if !self.pair.left_was_active && tab.active == Side::Remote { self.active = Side::Local; }
        let (here, there) = (&mut self.pair, &mut tab.pair);
        // There is one clipboard: what was copied last counts.
        if std::mem::take(&mut there.clipped_now) { (self.clip, here.clipped, here.across, there.across) = (None, Vec::new(), !there.clipped.is_empty(), false); }
        if std::mem::take(&mut here.clipped_now) { (tab.clip, there.clipped, there.across, here.across) = (None, Vec::new(), !here.clipped.is_empty(), false); }
        let mut wanted: Vec<(Side, Chosen, Option<String>)> = there.out.drain(..).map(|(rows, folder)| (Side::Local, rows, folder)).collect();
        if std::mem::take(&mut here.paste) { wanted.push((Side::Local, there.clipped.clone().into(), None)); }
        if std::mem::take(&mut there.paste) { wanted.push((Side::Remote, here.clipped.clone().into(), None)); }
        if let Some((id, folder)) = here.dropped.take() {
            if let Some((_, rows)) = tab.drag_rows.remove(&id) { wanted.push((Side::Local, rows, folder)); }
        }
        if let Some((id, folder)) = there.dropped.take() {
            if let Some((_, rows)) = self.drag_rows.remove(&id) { wanted.push((Side::Remote, rows, folder)); }
        }
        self.pair.left = Some(left);
        for (from, rows, folder) in wanted { self.transfer_between(from, rows, folder); }
    }

    /// Remember what was copied to the clipboard, for the other panel.
    pub(super) fn clip_for_other(&mut self, rows: Vec<Row>) {
        if self.pair.toward.is_none() { return; }
        self.pair.clipped = rows;
        self.pair.clipped_now = true;
    }

    /// The left panel hands over what is to be copied; the window it belongs to does it.
    pub(super) fn hand_over(&mut self, rows: Chosen, folder: Option<String>) { self.pair.out.push((rows, folder)); }

    /// Something new is at `path` of a server.
    pub(super) fn arrived(&mut self, session_id: u64, path: &str) {
        if session_id == self.session_id { self.uploaded(path); }
        if let Some(tab) = self.left_tab_mut().filter(|tab| tab.session_id == session_id) { tab.uploaded(path); }
    }

    /// The connection to files of this session, if a panel has it.
    pub(super) fn files_of(&self, session_id: u64) -> Option<Arc<RemoteFilesystem>> {
        [Some(self), self.left_tab()].into_iter().flatten().find(|tab| tab.session_id == session_id).and_then(|tab| lock(&tab.shared).client.clone())
    }
}

fn place_menu(ui: &mut Ui, core: &Core, choices: &mut Option<Choices>, name: &str, icon: &str, color: egui::Color32, current: Option<&str>) -> (Option<Pick>, egui::Id) {
    let heading = RichText::new(short(name, 28)).font(crate::theme::semibold(15.0)).color(color);
    let menu = Button::new(icon, heading).shortcut_text("▼").stays_open().hint(tr("Choose what this panel shows: this computer or another server")).anchor("menu.place").menu(ui, |ui| {
        let pick = choices.get_or_insert_with(|| Choices::new(core)).ui(ui, current);
        if pick.is_some() { ui.close(); }
        pick
    });
    // The next look at the menu finds what is connected then.
    if menu.inner.is_none() { *choices = None; }
    (menu.inner.flatten(), menu.response.id)
}









use crate::i18n::tr;
use egui::{Frame, Margin, ViewportBuilder, ViewportClass, ViewportId};

use crate::rdp_view::RdpTab;
use crate::vnc_view::VncTab;
use crate::pane_layout::{drop_target, PaneLayout, GAP};
pub use crate::pane_layout::SplitAxis;
use crate::sftp_ui::{SftpTab, WindowAction};
use crate::terminal::{PaneCommand, PaneHost, TerminalTab};
use crate::theme::Tokens;

pub enum SessionView {
    Discovery(Box<crate::netscan_tab::NetscanTab>),
    Terminal(Box<TerminalTab>),
    Sftp(Box<SftpTab>),
    System(Box<crate::system_view::SystemTab>),
    Rdp(Box<RdpTab>),
    Vnc(Box<VncTab>),
}

pub struct SessionWindow {
    pub(crate) automation_key: u64,
    pub viewport: ViewportId,

    pub endpoint: String,
    pub view: SessionView,
    layout: Option<PaneLayout>,
    panes: std::collections::HashMap<u64, Box<TerminalTab>>,
    next_pane: u64,
    active_pane: u64,
    moving_pane: Option<u64>,
    pub split_request: Option<(u64, SplitAxis)>,
    /// The session whose terminal asked to be connected again.
    pub reconnect_request: Option<u64>,
    /// Panes that connect again by themselves, without a session.
    pub link_requests: Vec<u64>,

    pub position: Option<egui::Pos2>,


    pub hold: Option<crate::core::SessionHold>,



    pub agent_mark: Option<String>,
    pub detached: bool,
    pub return_to_workspace: bool,
    /// Its place in the set of tabs it was restored from.
    pub place: Option<usize>,
    protected: bool,
}

impl SessionWindow {
    pub fn new(serial: u64, endpoint: String, view: SessionView) -> Self {
        Self {
            viewport: ViewportId::from_hash_of(("session-window", serial)),
            automation_key: serial,
            endpoint,
            layout: matches!(view, SessionView::Terminal(_)).then_some(PaneLayout::Pane(0)),
            view,
            panes: Default::default(),
            next_pane: 1,
            active_pane: 0,
            moving_pane: None,
            split_request: None,
            reconnect_request: None,
            link_requests: Vec::new(),
            position: None,
            hold: None,
            agent_mark: None,
            detached: false,
            return_to_workspace: false,
            place: None,
            protected: false,
        }
    }

    /// The window belongs to a server where mistakes are costly.
    pub fn is_protected(&self) -> bool { self.protected }

    pub fn set_protected(&mut self, on: bool) {
        self.protected = on;
        self.for_each_terminal(|t| t.set_protected(on));
        if let SessionView::Sftp(tab) = &mut self.view { tab.protected = on; }
    }

    pub fn icon(&self) -> &'static str {
        match &self.view {
            SessionView::Discovery(_) => crate::icons::MAGNIFYING_GLASS,
            SessionView::Terminal(tab) => tab.link().map_or(crate::icons::TERMINAL, crate::link::LinkSource::icon),
            SessionView::Sftp(_) => crate::icons::FOLDER_TREE,
            SessionView::System(_) => crate::icons::LAYER_GROUP,
            SessionView::Rdp(_) | SessionView::Vnc(_) => crate::icons::DISPLAY,
        }
    }

    pub fn tab_label(&self) -> String {
        let kind = match &self.view {
            SessionView::Discovery(tab) if tab.is_smb_discovery() => tr("SMB shares").to_owned(),
            SessionView::Discovery(_) => return if self.agent_mark.is_some() { tr("• Network Scanner").into() } else { tr("Network Scanner").into() },
            SessionView::Terminal(tab) => tab.link().map_or("SSH", crate::link::LinkSource::label).to_owned(),
            SessionView::Sftp(tab) if tab.is_root() => tr("SFTP (administrator)").to_owned(),
            SessionView::Sftp(tab) => tab.protocol().to_string(),
            SessionView::System(_) => tr("System").to_owned(),
            SessionView::Rdp(_) => "RDP".to_owned(),
            SessionView::Vnc(_) => "VNC".to_owned(),
        };
        let mark = if self.agent_mark.is_some() { "• " } else { "" };
        format!("{mark}{} · {kind}", self.endpoint)
    }

    pub fn background(&mut self, ctx: &egui::Context) {
        if let SessionView::Discovery(tab) = &mut self.view { tab.background(ctx); }
    }

    pub fn split(&mut self, target: u64, axis: SplitAxis, tab: TerminalTab) {
        let id = self.next_pane;
        if self.layout.as_mut().is_some_and(|layout| layout.split(target, id, axis)) {
            self.next_pane += 1;
            self.panes.insert(id, Box::new(tab));
            self.active_pane = id;
        }
    }

    /// What to write down to open this tab again.
    pub fn saved_view(&self) -> Option<crate::workplace::SavedView> {
        use crate::workplace::{SavedLayout, SavedView};
        match &self.view {
            SessionView::Terminal(first) if first.link().is_none() => {
                let (layout, ids) = SavedLayout::of(self.layout.as_ref()?);
                let folder = |id: &u64| if *id == 0 { Some(&**first) } else { self.panes.get(id).map(|tab| &**tab) }
                    .and_then(|tab| tab.shell_directory()).map(|(path, _)| path.to_owned());
                let active = ids.iter().position(|id| *id == self.active_pane).unwrap_or(0);
                Some(SavedView::Terminal { layout, folders: ids.iter().map(folder).collect(), active })
            }
            SessionView::Sftp(tab) if tab.protocol() == "SFTP" && !tab.is_root() => {
                let (local, remote) = tab.folders();
                Some(SavedView::Files { local, remote })
            }
            SessionView::System(_) => Some(SavedView::System),
            _ => None,
        }
    }

    /// Several panes at once: `others` are the panes after the first, in the order of the tree.
    pub(crate) fn set_panes(&mut self, layout: PaneLayout, others: Vec<TerminalTab>, active: u64) {
        self.next_pane = others.len() as u64 + 1;
        self.panes = (1..).zip(others.into_iter().map(Box::new)).collect();
        self.active_pane = active;
        self.layout = Some(layout);
    }

    /// The profile of a terminal that is not over SSH.
    pub fn link_profile(&self) -> Option<&str> {
        match &self.view { SessionView::Terminal(tab) if tab.link().is_some() => Some(tab.profile()), _ => None }
    }

    pub(crate) fn pane_mut(&mut self, id: u64) -> Option<&mut TerminalTab> {
        match &mut self.view {
            SessionView::Terminal(tab) if id == 0 => Some(tab),
            _ => self.panes.get_mut(&id).map(|tab| &mut **tab),
        }
    }

    /// Panes that should continue on a session that has just been connected again:
    /// the ones that asked for it and, after a lost connection, all that died with it.
    pub fn panes_to_reconnect(&mut self, previous: u64, session_id: u64) -> Vec<u64> {
        let ids: Vec<u64> = std::iter::once(0).chain(self.panes.keys().copied()).collect();
        let mut asked = Vec::new();
        let mut ended = Vec::new();
        let mut lost = false;
        for id in ids {
            let Some(tab) = self.pane_mut(id).filter(|tab| tab.session_id == previous) else { continue; };
            if tab.reconnecting { asked.push(id); }
            if tab.ended().is_some() { ended.push(id); }
            lost |= tab.reconnecting || tab.lost_connection();
        }
        if previous == session_id { asked } else if lost { ended.extend(asked.iter().filter(|id| !ended.contains(id)).copied().collect::<Vec<_>>()); ended } else { Vec::new() }
    }

    /// Put a new terminal in the place of an old one, keeping its output and position.
    /// Returns the id of the terminal that was replaced.
    pub fn continue_pane(&mut self, id: u64, mut tab: TerminalTab) -> Option<String> {
        let active = self.active_pane == id;
        let old = self.pane_mut(id)?;
        tab.continue_from(old, active);
        Some(std::mem::replace(old, tab).terminal_id().to_owned())
    }

    pub fn for_each_terminal(&mut self, mut f: impl FnMut(&mut TerminalTab)) {
        if let SessionView::Terminal(tab) = &mut self.view { f(tab); }
        for tab in self.panes.values_mut() { f(tab); }
    }

    pub fn has_terminal(&mut self, terminal: &str) -> bool {
        let mut found = false;
        self.for_each_terminal(|tab| found |= tab.terminal_id() == terminal);
        found
    }

    /// Make this terminal the active pane.
    pub fn focus_terminal(&mut self, terminal: &str) -> Option<&mut TerminalTab> {
        let id = match &self.view {
            SessionView::Terminal(tab) if tab.terminal_id() == terminal => 0,
            _ => *self.panes.iter().find(|(_, tab)| tab.terminal_id() == terminal)?.0,
        };
        self.active_pane = id;
        self.pane_mut(id)
    }

    fn close_pane(&mut self, id: u64) -> bool {
        let Some(layout) = self.layout.take().and_then(|layout| layout.remove(id)) else { return false; };
        self.layout = Some(layout);
        if id == 0 {
            if let Some((&replacement, _)) = self.panes.iter().next() {
                self.view = SessionView::Terminal(self.panes.remove(&replacement).unwrap());
                self.layout.as_mut().unwrap().rename(&|pane| if pane == replacement { 0 } else { pane });
            }
        } else { self.panes.remove(&id); }
        self.active_pane = 0;
        true
    }

    /// Terminals in which the shell says that a command runs.
    pub fn busy_terminals(&self) -> usize {
        let SessionView::Terminal(first) = &self.view else { return 0; };
        std::iter::once(first.as_ref()).chain(self.panes.values().map(Box::as_ref)).filter(|tab| tab.is_busy()).count()
    }

    pub fn pane_count(&self) -> u16 {
        self.layout.as_ref().map(PaneLayout::count).unwrap_or(1)
    }

    pub fn session_id(&self) -> u64 {
        match &self.view {
            SessionView::Discovery(_) => 0,
            SessionView::Terminal(t) => t.session_id,
            SessionView::Sftp(s) => crate::core::sudo::connection_of(s.session_id),
            SessionView::System(s) => s.session_id,
            SessionView::Rdp(r) => r.session_id,
            SessionView::Vnc(v) => v.session_id,
        }
    }


    pub fn title(&self) -> String {
        let base = self.base_title();
        if self.agent_mark.is_some() {
            format!("• {base}")
        } else {
            base
        }
    }

    fn base_title(&self) -> String {
        match &self.view {

            SessionView::Discovery(_) => tr("Network Scanner - Shibboleet").to_owned(),
            SessionView::Terminal(t) => {
                let kind = t.link().map_or("terminal", crate::link::LinkSource::label);
                match t.remote_title() {
                    Some(remote) => tr!("{} - Shibboleet {kind} - {remote}", self.endpoint, kind, remote),
                    None => tr!("{} - Shibboleet {kind}", self.endpoint, kind),
                }
            }
            SessionView::Sftp(tab) => {
                tr!("{} - Shibboleet {}", self.endpoint, tab.protocol())
            }
            SessionView::System(_) => tr!("{} - Shibboleet System Monitor", self.endpoint),
            SessionView::Rdp(_) => {
                tr!("{} - Shibboleet Remote Desktop", self.endpoint)
            }
            SessionView::Vnc(_) => {
                tr!("{} - Shibboleet VNC", self.endpoint)
            }
        }
    }


    pub fn size(&self) -> egui::Vec2 {
        match self.view {
            SessionView::Discovery(_) => egui::vec2(1000.0, 650.0),
            SessionView::Terminal(_) => egui::vec2(820.0, 520.0),
            SessionView::Sftp(_) => egui::vec2(1100.0, 680.0),
            SessionView::System(_) => egui::vec2(820.0, 620.0),
            SessionView::Rdp(_) => egui::vec2(1024.0, 720.0),
            SessionView::Vnc(_) => egui::vec2(1024.0, 720.0),
        }
    }

    fn builder(&self) -> ViewportBuilder {
        let size = self.size();
        let builder = ViewportBuilder::default();
        let builder = match self.position {
            Some(p) => builder.with_position(p),
            None => builder,
        };
        builder
            .with_title(self.title())
            .with_app_id(crate::app::APP_ID)
            .with_icon(crate::app::window_icon())
            .with_inner_size(size)
            .with_min_inner_size([360.0, 220.0])
    }



    pub fn body(&mut self, ui: &mut egui::Ui, font: &egui::FontId) -> WindowAction {
        if self.protected {
            let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 3.0), egui::Sense::hover());
            ui.painter().rect_filled(line, 0.0, Tokens::get(ui.ctx()).danger);
        }
        match &mut self.view {
            SessionView::Terminal(_) => self.panes_ui(ui, font),
            SessionView::Discovery(tab) => { tab.ui(ui); WindowAction::None },
            SessionView::Sftp(sftp) => sftp.ui(ui),
            SessionView::System(system) => { system.ui(ui); WindowAction::None },
            SessionView::Rdp(rdp) => {
                rdp.ui(ui);
                if rdp.wants_close() {
                    WindowAction::Close
                } else {
                    WindowAction::None
                }
            }
            SessionView::Vnc(vnc) => {
                vnc.ui(ui);
                if vnc.wants_close() {
                    WindowAction::Close
                } else {
                    WindowAction::None
                }
            }
        }
    }

    fn panes_ui(&mut self, ui: &mut egui::Ui, font: &egui::FontId) -> WindowAction {
        let t = Tokens::get(ui.ctx());
        let all = ui.available_rect_before_wrap();
        ui.advance_cursor_after_rect(all);
        let base = egui::Id::unique(("panes", self.viewport));
        let (panes, dividers) = self.layout.as_ref().expect("terminal layout").place(all);
        let several = panes.len() > 1;
        if !panes.iter().any(|(id, _)| *id == self.active_pane) { self.active_pane = 0; }
        if let Some(pos) = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten()) {
            // Menus and dialogs float above the panes; a click there selects nothing.
            if ui.ctx().layer_id_at(pos).is_none_or(|layer| layer == ui.layer_id()) {
                if let Some(&(id, _)) = panes.iter().find(|(_, rect)| rect.contains(pos)) {
                    if std::mem::replace(&mut self.active_pane, id) != id {
                        if let Some(tab) = self.pane_mut(id) { tab.take_keyboard(); }
                    }
                }
            }
        }

        let menu_open = egui::Popup::is_any_open(ui.ctx());
        let mut command = None;
        let mut released = None;
        for &(id, rect) in &panes {
            let active = self.active_pane == id;
            let inner = if several { rect.shrink(2.0) } else { rect };
            let mut child = ui.new_child(egui::UiBuilder::new().scope_id(base.with(id)).max_rect(inner));
            child.set_clip_rect(ui.clip_rect().intersect(inner));
            let Some(tab) = self.pane_mut(id) else { continue; };
            let output = tab.ui_with_panes(&mut child, font, PaneHost { tools: true, several, active, menu_open });
            if let Some(chosen) = output.command { command = Some((id, chosen)); }
            if tab.take_reconnect_request() {
                if tab.link().is_some() { self.link_requests.push(id); } else { self.reconnect_request = Some(tab.session_id); }
            } else if tab.wants_close() {
                command = Some((id, PaneCommand::Close));
            }
            if several {
                crate::classic::bevel(ui, rect, true);
            } else if several {
                let stroke = if active { egui::Stroke::new(2.0, t.accent) } else { egui::Stroke::new(1.0, t.card_border) };
                ui.painter().rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
            }
            if let Some(handle) = output.handle.filter(|_| several) {
                if handle.drag_started_by(egui::PointerButton::Primary) { self.moving_pane = Some(id); }
                if self.moving_pane == Some(id) && !handle.dragged() {
                    self.moving_pane = None;
                    // Escape also ends a drag; only letting the button go moves the pane.
                    if handle.drag_stopped() && ui.input(|i| i.pointer.any_released()) { released = Some(id); }
                }
            }
        }

        for divider in &dividers {
            let across = if divider.axis == SplitAxis::Right { egui::vec2(1.0, 0.0) } else { egui::vec2(0.0, 1.0) };
            let response = ui.interact(divider.rect.expand2(across), divider.id(base), egui::Sense::click_and_drag());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Splitter, true, tr("Resize panes")));
            crate::automation::mark(&response, &format!("workspace.divider.{:x}", crate::automation::key(divider.id(base))));
            let hot = response.hovered() || response.dragged();
            if hot {
                ui.ctx().set_cursor_icon(if divider.axis == SplitAxis::Right { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
                let line = if divider.axis == SplitAxis::Right { egui::vec2(2.0, 0.0) } else { egui::vec2(0.0, 2.0) };
                ui.painter().rect_filled(divider.rect.shrink2(line), 0.0, t.accent);
            } else {
                crate::classic::bevel(ui, divider.rect, false);
            }
            let ratio = if response.double_clicked() { Some(0.5) } else if response.dragged() {
                response.interact_pointer_pos().map(|pos| divider.ratio_at(pos))
            } else { None };
            if let (Some(ratio), Some(layout)) = (ratio, &mut self.layout) {
                layout.set_ratio(divider, ratio);
                ui.ctx().request_repaint();
            }
        }

        if let Some(id) = self.moving_pane.or(released) {
            let target = ui.input(|i| i.pointer.interact_pos()).and_then(|pos| drop_target(all, &panes, id, pos).map(|t| (t, pos)));
            if released.is_some() {
                if let (Some(((drop, _), _)), Some(layout)) = (target, self.layout.take()) {
                    self.layout = Some(layout.relocate(id, drop));
                    ui.ctx().request_repaint();
                }
            } else {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, base.with("snap"))).with_clip_rect(all);
                if let Some((_, rect)) = panes.iter().find(|(pane, _)| *pane == id) {
                    painter.rect_filled(*rect, 0.0, t.canvas.gamma_multiply(0.5));
                }
                if let Some(((_, preview), _)) = target {
                    let preview = preview.shrink(GAP / 2.0);
                    painter.rect_filled(preview, 0.0, t.accent.gamma_multiply(0.28));
                    painter.rect_stroke(preview, 4.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                }
            }
        }

        match command {
            Some((id, PaneCommand::Split(axis))) => { self.split_request = Some((id, axis)); WindowAction::None }
            Some((id, PaneCommand::Close)) => if self.close_pane(id) { WindowAction::None } else { WindowAction::Close },
            None => WindowAction::None,
        }
    }

    #[cfg(test)]
    pub fn show(&mut self, ctx: &egui::Context, font: &egui::FontId) -> WindowAction {
        let mut clipboard = crate::clipboard_history::ClipboardHistory::default();
        self.show_detached(ctx, font, &mut clipboard, None)
    }

    pub fn show_detached(&mut self, ctx: &egui::Context, font: &egui::FontId, clipboard: &mut crate::clipboard_history::ClipboardHistory, core: Option<&crate::core::Core>) -> WindowAction {
        let builder = self.builder();
        ctx.show_viewport_immediate(self.viewport, builder, |ui, class| {
            #[cfg(windows)]
            if class != ViewportClass::EmbeddedWindow { crate::automation::native::begin(ui.ctx()); }
            let t = Tokens::get(ui.ctx());
            if self.agent_mark.is_some() && human_touched(ui.ctx()) {
                self.agent_mark = None;
            }
            let action = egui::CentralPanel::default()
                .frame(Frame::new().fill(t.canvas).inner_margin(Margin::same(4)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.add(crate::buttons::Button::new(crate::icons::TABLE_COLUMNS, tr("Return to tab")).anchor("workspace.attach").hint(tr("Move this session back to the main window"))).clicked() {
                            self.return_to_workspace = true;
                        }
                        if let Some(core) = core {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| agents_pause(ui, core));
                        }
                    });
                    self.body(ui, font)
                })
                .inner;

            crate::file_pick::render(ui.ctx());
            #[cfg(windows)]
            if class != ViewportClass::EmbeddedWindow { crate::automation::native::publish_detached(ui.ctx()); }
            let copied: Vec<String> = ui.ctx().output(|o| {
                o.commands
                    .iter()
                    .filter_map(|c| match c {
                        egui::OutputCommand::CopyText(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect()
            });
            for text in copied {
                clipboard.record(&text);
            }

            if class != ViewportClass::EmbeddedWindow
                && ui.ctx().input(|i| i.viewport().close_requested())
            {
                WindowAction::Close
            } else {
                action
            }
        })
    }
}


/// The one switch for all agent commands; it is shown in the title row of every window.
pub(crate) fn agents_pause(ui: &mut egui::Ui, core: &crate::core::Core) {
    let paused = core.agents_paused();
    let (icon, label) = if paused { (crate::icons::PLAY, tr("Resume agents")) } else { (crate::icons::PAUSE, tr("Pause agents")) };
    let button = crate::buttons::Button::new(icon, label)
        .hint(tr("Stop agent commands and pause new agent actions. Completed changes are not undone."));
    let response = ui.add(button);
    crate::automation::mark(&response, "agents.pause");
    if response.clicked() {
        if paused { core.resume_agents(); } else { core.pause_agents(); }
    }
}

pub(crate) fn human_touched(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.pointer.any_pressed()
            || i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { pressed: true, .. } | egui::Event::Text(_)
                )
            })
    })
}

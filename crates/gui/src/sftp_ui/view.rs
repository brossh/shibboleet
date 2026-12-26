use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::tr;
use super::background::{busy, busy_in};
use super::*;

/// What the person did with the rows of a pane in this frame.
#[derive(Default)]
struct Picked {
    clicked: Option<String>,
    double: Option<Row>,
    /// The row a menu is open on, if it is not one of several chosen ones.
    opened: Option<String>,
    action: Option<(&'static str, Row)>,
    /// Download only the end of this file.
    end: Option<(Row, usize)>,
    sort: Option<SortKey>,
}

/// The cells of one file or folder.
fn file_cells(row: &mut egui_extras::TableRow<'_, '_>, t: &Tokens, item: &rows::Item<'_>, difference: Option<DiffStatus>, chosen: bool) -> egui::Response {
    // The name itself stands for the row: a second node on the cell would announce it twice.
    let mut shown = None;
    row.col(|ui| {
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        let (name, hint) = match difference {
            Some(DiffStatus::OnlyHere) => (RichText::new(format!("+ {}", item.name)).color(t.accent), tr("Only in this folder")),
            Some(DiffStatus::Differs) => (RichText::new(format!("* {}", item.name)).color(t.warning), tr("Size differs from the other side")),
            None => (RichText::new(item.name), ""),
        };
        ui.add_space(3.0);
        let icon = if item.is_dir { crate::icons::FOLDER_OPEN } else { crate::icons::FILE_LINES };
        if let Some(image) = crate::classic::icon(ui, icon) { ui.add(image); }
        let name = if chosen { name.color(t.accent_text) } else { name };
        let label = ui.add(egui::Label::new(name).truncate());
        shown = Some(if hint.is_empty() { label } else { label.on_hover_text(hint) });
        });
    });
    row.col(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(5.0);
            // The size a server reports for a folder says nothing about its contents.
            ui.label(if item.is_dir { String::new() } else { group_digits(item.size) });
        });
    });
    for text in [type_label(item.name, item.is_dir), date_label(item.modified)] {
        row.col(|ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(4.0);
                ui.add(egui::Label::new(text).truncate());
            });
        });
    }
    shown.expect("the first column is always drawn")
}

/// Beside the pointer: the folder that gets what is dropped now.
fn drop_hint(ui: &Ui, t: &Tokens, row: Option<&str>, folder: &str) {
    let Some(at) = ui.input(|i| i.pointer.latest_pos()) else { return; };
    let name = row.unwrap_or(folder).trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|name| !name.is_empty()).unwrap_or(folder);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, ui.scope_id().with("drop-hint")));
    let text = painter.layout_no_wrap(tr!("Copy to {name}", name), egui::FontId::proportional(13.0), t.text);
    let place = egui::Rect::from_min_size(at + egui::vec2(14.0, 14.0), text.size()).expand2(egui::vec2(6.0, 3.0));
    painter.rect(place, 0.0, t.canvas, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
    painter.galley(place.min + egui::vec2(6.0, 3.0), text, t.text);
}

impl SftpTab {
    pub fn ui(&mut self, ui: &mut Ui) -> WindowAction {
        let _scope = crate::automation::pane(format!("session.{}.files.{}", self.session_id, self.panes[Side::Remote.index()].automation_key));
        // Keep workspace chrome compact; dialog controls use the shared 32 px shell.
        let t = Tokens::get(ui.ctx());
        ui.spacing_mut().interact_size.y = 20.0;
        ui.spacing_mut().button_padding.y = 2.0;
        ui.spacing_mut().item_spacing.y = 2.0;
        self.take_answers();
        self.watch_queue();
        self.watch_folders(ui.ctx());
        self.watch_left(ui.ctx());
        self.watch_agent();
        self.watch_terminal();
        self.take_dropped(ui.ctx());
        self.save_display_soon(ui.ctx());
        if let Some(job) = self.open_conflict() {
            self.transfer_conflict_ui(ui.ctx(), &t, &job);
        } else {
            self.panel_keys(ui);
        }
        egui::Panel::top("sftp-menu").show(ui, |ui| self.menu_bar(ui));
        if self.is_root() {
            egui::Panel::top("sftp-root").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(t.warning, crate::icons::SHIELD);
                    ui.label(tr("You work as administrator (root) here. New files belong to root."));
                });
            });
        }
        let drives: Vec<_> = self.core.drives().into_iter().filter(|d| d.session_id == self.session_id).collect();
        if !drives.is_empty() {
            egui::Panel::top("sftp-drives").show(ui, |ui| {
                for drive in &drives { crate::sftp_tab::drive_row(ui, &t, &self.core, drive); }
            });
        }
        if self.agent.is_some() {
            egui::Panel::top("sftp-agent").show(ui, |ui| self.agent_strip(ui, &t));
        }
        if self.sync.is_some() {
            egui::Panel::top("sftp-sync").show(ui, |ui| self.sync_strip(ui, &t));
        }
        self.works_ui(ui);
        if self.connection_lost() {
            egui::Panel::top("sftp-lost").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(t.danger, "●");
                    ui.label(if self.reconnecting { tr("Reconnecting…") } else { tr("The connection is lost. The remote list may be out of date.") });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if crate::automation::named(ui.add_enabled(!self.reconnecting, crate::buttons::Button::new(crate::icons::ROTATE, tr("Reconnect"))), "reconnect").clicked() {
                            self.reconnecting = true;
                            self.action = WindowAction::Reconnect;
                        }
                    });
                });
            });
        }
        if self.protocol == "SMB" {
            egui::Panel::top("smb-toolbar").show(ui, |ui| self.smb_toolbar(ui));
        }
        if self.protocol == "SMB" && self.view == View::Browse {
            egui::Panel::bottom("sftp-status").show(ui, |ui| self.status_bar(ui, &t));
        }
        if self.transfers.jobs.is_empty() {
            egui::Panel::bottom("sftp-empty").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(tr("Transfers"));
                    ui.add(egui::Label::new(RichText::new(tr("No transfers. Uploads and downloads will appear here.")).color(t.text_dim)).truncate());
                });
            });
            self.queue_sel = None;
        } else {
            // Keep navigation, file rows and transfer controls usable in a small workspace.
            let queue_max = (ui.available_height() - 220.0)
                .min(ui.available_height() * 0.55)
                .max(96.0);
            egui::Panel::bottom("sftp-transfers")
                .resizable(true)
                .default_size(140.0)
                .min_size(96.0)
                .max_size(queue_max)
                .show(ui, |ui| self.queue_ui(ui, &t));
            crate::automation::resize(ui, "sftp-transfers", "transfers.resize");
        }
        egui::CentralPanel::default().show(ui, |ui| match self.view {
            View::Browse => {
                let rect = ui.available_rect_before_wrap();
                let x = rect.left() + rect.width() * self.split;
                let divider = egui::Rect::from_min_max(
                    egui::pos2(x - 3.0, rect.top()),
                    egui::pos2(x + 3.0, rect.bottom()),
                );
                let response = ui.interact(divider, ui.scope_id().with("splitter"), Sense::drag());
                if response.dragged() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        self.set_split((pos.x - rect.left()) / rect.width());
                    }
                }
                let hot = response.hovered() || response.dragged();
                crate::automation::mark(&response, "resize_panes");
                response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                ui.painter().rect_filled(divider.shrink2(egui::vec2(2.0, 0.0)), 0.0, if hot { t.accent } else { t.text_dim.gamma_multiply(0.35) });
                for (side, pane) in [
                    (
                        Side::Local,
                        egui::Rect::from_min_max(rect.min, egui::pos2(x - 4.0, rect.bottom())),
                    ),
                    (
                        Side::Remote,
                        egui::Rect::from_min_max(egui::pos2(x + 4.0, rect.top()), rect.max),
                    ),
                ] {
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .id_salt(("pane", if side == Side::Local && self.has_left() { 2 } else { side.index() }))
                            .max_rect(pane),
                        |ui| if side == Side::Local { self.left_ui(ui, &t) } else { self.pane_ui(ui, &t, side) },
                    );
                }
            }
            View::Log => self.log_ui(ui, &t),
        });
        let ctx = ui.ctx().clone();
        self.dialog_ui(&ctx, &t);
        self.settle_panels(&ctx, &t);
        std::mem::replace(&mut self.action, WindowAction::None)
    }

    /// Ctrl+C and Ctrl+V copy and paste files. The windowing layer turns those
    /// keys into `Copy` and `Paste` events; a focused text field keeps them.
    pub(super) fn clipboard_keys(&mut self, ui: &mut Ui) {
        if ui.memory(|m| m.focused().is_some()) || self.active != Side::Remote {
            return;
        }
        use egui::{Key, KeyboardShortcut, Modifiers};
        let (mut copy, mut paste) = (false, false);
        ui.input_mut(|i| {
            i.events.retain(|e| match e {
                egui::Event::Copy => !std::mem::replace(&mut copy, true),
                egui::Event::Paste(_) => !std::mem::replace(&mut paste, true),
                _ => true,
            });
            copy |= i.consume_shortcut(&KeyboardShortcut::new(Modifiers::CTRL, Key::C));
            paste |= i.consume_shortcut(&KeyboardShortcut::new(Modifiers::CTRL, Key::V));
        });
        if copy {
            self.clip_selected(self.active, false);
        }
        if paste {
            self.paste(self.active);
        }
    }

    pub(super) fn menu_bar(&mut self, ui: &mut Ui) {
        let scope = format!("session.{}.files.{}", self.session_id, self.panes[Side::Remote.index()].automation_key);
        let has_client = lock(&self.shared).client.is_some();
        let local_sel = self.selected_row(Side::Local);
        let remote_sel = self.selected_row(Side::Remote);
        egui::MenuBar::new().ui(ui, |ui| {
            crate::buttons::Button::new(crate::icons::TABLE_COLUMNS, tr("Window")).anchor(format!("{scope}.menu.window")).menu(ui,|ui| {
                let item = |ui: &mut Ui, icon: &str, text: &str| {
                    ui.add(crate::buttons::Button::new(icon, text).anchor(match icon { crate::icons::TERMINAL => "menu.window.terminal", crate::icons::SHIELD => "menu.window.root", crate::icons::DISPLAY => "menu.window.desktop", _ => "menu.window.files" })).clicked()
                };
                if item(ui, crate::icons::FOLDER_OPEN, tr("New SFTP window")) {
                    self.action = WindowAction::NewSftp;
                    ui.close();
                }
                if self.protocol == "SFTP" && !self.is_root() && item(ui, crate::icons::SHIELD, tr("New SFTP window as administrator")) {
                    self.action = WindowAction::NewRootSftp;
                    ui.close();
                }
                if item(ui, crate::icons::TERMINAL, tr("New terminal window")) {
                    self.action = WindowAction::NewTerminal;
                    ui.close();
                }
                if item(ui, crate::icons::DISPLAY, tr("New Remote Desktop")) {
                    self.action = WindowAction::NewRemoteDesktop;
                    ui.close();
                }
                ui.separator();
                for (v, text) in [
                    (View::Browse, tr("Browse")),
                    (View::Log, tr("Log")),
                ] {
                    if ui
                        .add(crate::buttons::Button::new(if v == View::Browse { crate::icons::FOLDER_OPEN } else { crate::icons::FILE_LINES }, text).anchor(if v == View::Browse { "menu.window.browse" } else { "menu.window.log" }).selected(self.view == v))
                        .clicked()
                    {
                        self.view = v;
                        ui.close();
                    }
                }
                ui.separator();
                if ui.add(crate::dialogs::secondary(tr("Close")).anchor("menu.window.close")).clicked() {
                    self.action = WindowAction::Close;
                    ui.close();
                }
            });

            // Another server in the left panel has all of this in the menus of its rows.
            if !self.has_left() { crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Local")).anchor(format!("{scope}.menu.local")).menu(ui,|ui| {
                let sel = local_sel.is_some();
                if ui
                    .add_enabled(sel, crate::buttons::Button::new(crate::icons::TRASH, tr("Delete")).anchor("menu.local.delete"))
                    .clicked()
                {
                    self.erase_dialog(Side::Local);
                    ui.close();
                }
                if ui
                    .add_enabled(sel, crate::buttons::Button::new(crate::icons::PEN_TO_SQUARE, tr("Rename")).anchor("menu.local.rename"))
                    .clicked()
                {
                    self.rename_dialog(Side::Local);
                    ui.close();
                }
                if ui
                    .add_enabled(has_client, crate::buttons::Button::new(crate::icons::ARROWS, tr("Mirror to remote...")).anchor("menu.local.mirror"))
                    .clicked()
                {
                    self.mirror_dialog(TransferDirection::Upload);
                    ui.close();
                }
                if !self.webdav && ui
                    .add_enabled(has_client, crate::buttons::Button::new(crate::icons::ROTATE, tr("Upload changes automatically...")).anchor("menu.local.sync")
                        .hint(tr("Keep a folder on the server up to date while you edit files here")))
                    .clicked()
                {
                    self.sync_dialog();
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        local_sel.as_ref().is_some_and(|r| !r.is_dir),
                        crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Open with...")).anchor("menu.local.open_with"),
                    )
                    .clicked()
                {
                    self.open_local_with();
                    ui.close();
                }
                if ui
                    .add(crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Open folder in file manager")).anchor("menu.local.explorer"))
                    .clicked()
                {
                    let path = self.local_dir.clone();
                    self.open_local_path(&path);
                    ui.close();
                }
                ui.separator();
                let clip_ok = self.clip.is_some();
                for (icon, text, sc, on) in [
                    (crate::icons::CUT, tr("Cut"), "", sel),
                    (crate::icons::COPY, tr("Copy"), "", sel),
                    (crate::icons::PASTE, tr("Paste"), "", clip_ok),
                ] {
                    if ui
                        .add_enabled(on, crate::buttons::Button::new(icon, text).anchor(match icon { crate::icons::CUT => "menu.local.cut", crate::icons::COPY => "menu.local.copy", _ => "menu.local.paste" }).shortcut_text(sc))
                        .clicked()
                    {
                        match icon {
                            crate::icons::CUT => self.clip_selected(Side::Local, true),
                            crate::icons::COPY => self.clip_selected(Side::Local, false),
                            _ => self.paste(Side::Local),
                        }
                        ui.close();
                    }
                }
                ui.separator();
                if ui.add(crate::buttons::Button::new(crate::icons::FOLDER_PLUS, tr("Create folder")).anchor("menu.local.new_folder")).clicked() {
                    self.dialog = Some(Dialog::NewFolder {
                        side: Side::Local,
                        name: String::new(),
                    });
                    ui.close();
                }
                if ui.add(crate::buttons::Button::new(crate::icons::FILE_PLUS, tr("Create file")).anchor("menu.local.new_file")).clicked() {
                    self.dialog = Some(Dialog::NewFile {
                        side: Side::Local,
                        name: String::new(),
                    });
                    ui.close();
                }
                if ui.add(crate::buttons::Button::new(crate::icons::LINK, tr("Create link...")).anchor("menu.local.new_link")).clicked() {
                    self.create_link_dialog(Side::Local, local_sel.as_ref());
                    ui.close();
                }
            }); }
            crate::buttons::Button::new(crate::icons::HARD_DRIVE, tr("Remote")).anchor(format!("{scope}.menu.remote")).menu(ui,|ui| {


                let max_h = (ui.ctx().content_rect().height() - 40.0).max(120.0);
                egui::ScrollArea::vertical()
                    .max_height(max_h)
                    .show(ui, |ui| {
                        let sel = remote_sel.is_some();
                        let file_sel = remote_sel.as_ref().is_some_and(|r| !r.is_dir);
                        if ui
                            .add_enabled(
                                has_client,
                                crate::buttons::Button::new(crate::icons::ARROW_UP, tr("Up")).anchor("menu.remote.up"),
                            )
                            .clicked()
                        {
                            self.up(Side::Remote);
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                self.listing_stoppable(),
                                crate::buttons::Button::new(crate::icons::STOP, tr("Stop")).anchor("menu.remote.stop"),
                            )
                            .on_disabled_hover_text(tr("Nothing is being listed."))
                            .clicked()
                        {
                            self.stop_listing();
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                has_client,
                                crate::buttons::Button::new(crate::icons::ROTATE, tr("Refresh")).anchor("menu.remote.refresh"),
                            )
                            .clicked()
                        {
                            self.refresh(Side::Remote);
                            ui.close();
                        }
                        if ui
                            .add_enabled(has_client, crate::buttons::Button::new(crate::icons::HOUSE, tr("Home")).anchor("menu.remote.home"))
                            .clicked()
                        {
                            self.home(Side::Remote);
                            ui.close();
                        }
                        ui.separator();
                        crate::automation::named(crate::widgets::menu_checkbox(ui, &mut self.auto_refresh, tr("Auto refresh")), "menu.remote.auto_refresh");
                        let mut cache = self.cache_folders;
                        if crate::automation::named(crate::widgets::menu_checkbox(ui, &mut cache, tr("Cache folders")), "menu.remote.cache").changed() {
                            self.set_cache_folders(cache);
                        }
                        let cached = !lock(&self.shared).cache.is_empty();
                        if ui
                            .add_enabled(cached, crate::buttons::Button::new(crate::icons::TRASH, tr("Clear folders cache")).anchor("menu.remote.clear_cache"))
                            .clicked()
                        {
                            lock(&self.shared).cache.clear();
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                !self.panes[1].recent.is_empty(),
                                crate::buttons::Button::new(crate::icons::TRASH, tr("Clear recent folder history")).anchor("menu.remote.clear_history"),
                            )
                            .clicked()
                        {
                            self.panes[1].recent.clear();
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                has_client && self.pair.toward.as_ref().map_or(file_sel, |other| other.ready && sel),
                                crate::buttons::Button::new(if self.has_left() { crate::icons::COPY } else { crate::icons::DOWNLOAD }, self.pair.toward.as_ref().map_or(tr("Download").into(), |other| other.verb())).anchor("menu.remote.download"),
                            )
                            .clicked()
                        {
                            self.transfer_selected(Side::Remote);
                            ui.close();
                        }
                        if ui
                            .add(crate::buttons::Button::new(crate::icons::PAUSE, tr("Toggle Enqueue paused")).anchor("menu.remote.pause_new"))
                            .clicked()
                        {
                            self.enqueue_paused[1] = !self.enqueue_paused[1];
                            ui.close();
                        }
                        crate::buttons::Button::new(crate::icons::FILE_SHIELD, if self.has_left() { tr("If the file exists on the other server") } else { tr("If new download target file exists") }).anchor("menu.menu_bar.if_the_file_exists_on_the_other_server").menu(ui,|ui| {
                            for p in IfExists::ALL {
                                if ui
                                    .add(crate::buttons::Button::selectable(
                                        self.if_exists[1] == p, p.icon(),
                                        p.label(),
                                    ).anchor(format!("menu.remote.policy.{}", p.anchor())))
                                    .clicked()
                                {
                                    self.if_exists[1] = p;
                                    ui.close();
                                }
                            }
                        });
                        ui.separator();
                        for (text, edit) in [(tr("Open"), false), (tr("Edit"), true)] {
                            if ui
                                .add_enabled(
                                    file_sel && has_client,
                                    crate::buttons::Button::new(if edit { crate::icons::PEN_TO_SQUARE } else { crate::icons::FOLDER_OPEN }, text).anchor(if edit { "menu.remote.edit" } else { "menu.remote.open" }),
                                )
                                .clicked()
                            {
                                self.open_remote(edit, false);
                                ui.close();
                            }
                        }
                        if ui
                            .add_enabled(file_sel && has_client, crate::buttons::Button::new(crate::icons::PEN_TO_SQUARE, tr("Edit with...")).anchor("menu.remote.edit_with"))
                            .on_hover_text(tr("Choose the application (desktop portal)."))
                            .clicked()
                        {
                            self.open_remote(true, true);
                            ui.close();
                        }
                        if ui
                            .add_enabled(sel && has_client, crate::buttons::Button::new(crate::icons::ARROWS, tr("Move to...")).anchor("menu.remote.move"))
                            .clicked()
                        {
                            self.move_dialog();
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                sel && has_client,
                                crate::buttons::Button::new(crate::icons::TRASH, tr("Delete")).anchor("menu.remote.delete"),
                            )
                            .clicked()
                        {
                            self.erase_dialog(Side::Remote);
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                sel && has_client,
                                crate::buttons::Button::new(crate::icons::PEN_TO_SQUARE, tr("Rename")).anchor("menu.remote.rename"),
                            )
                            .clicked()
                        {
                            self.rename_dialog(Side::Remote);
                            ui.close();
                        }
                        if ui
                            .add_enabled(has_client && !self.has_left(), crate::buttons::Button::new(crate::icons::ARROWS, tr("Mirror to local...")).anchor("menu.remote.mirror"))
                            .clicked()
                        {
                            self.mirror_dialog(TransferDirection::Download);
                            ui.close();
                        }
                        if ui
                            .add_enabled(file_sel && has_client, crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Open with...")).anchor("menu.remote.open_with"))
                            .on_hover_text(tr("Choose the application (desktop portal)."))
                            .clicked()
                        {
                            self.open_remote(false, true);
                            ui.close();
                        }
                        ui.separator();
                        let clip_ok = has_client && (self.clip.is_some() || self.pair.across);
                        for (icon, text, sc, on) in [
                            (crate::icons::CUT, tr("Cut"), "", sel && has_client),
                            (crate::icons::COPY, tr("Copy"), "Ctrl+C", (file_sel || sel && self.has_left()) && has_client),
                            (crate::icons::PASTE, tr("Paste"), "Ctrl+V", clip_ok),
                        ] {
                            if ui
                                .add_enabled(on, crate::buttons::Button::new(icon, text).anchor(match icon { crate::icons::CUT => "menu.remote.cut", crate::icons::COPY => "menu.remote.copy", _ => "menu.remote.paste" }).shortcut_text(sc))
                                .clicked()
                            {
                                match icon {
                                    crate::icons::CUT => self.clip_selected(Side::Remote, true),
                                    crate::icons::COPY => self.clip_selected(Side::Remote, false),
                                    _ => self.paste(Side::Remote),
                                }
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui
                            .add_enabled(has_client, crate::buttons::Button::new(crate::icons::FOLDER_PLUS, tr("Create folder")).anchor("menu.remote.new_folder"))
                            .clicked()
                        {
                            self.dialog = Some(Dialog::NewFolder {
                                side: Side::Remote,
                                name: String::new(),
                            });
                            ui.close();
                        }
                        if ui
                            .add_enabled(has_client, crate::buttons::Button::new(crate::icons::FILE_PLUS, tr("Create file")).anchor("menu.remote.new_file"))
                            .clicked()
                        {
                            self.dialog = Some(Dialog::NewFile {
                                side: Side::Remote,
                                name: String::new(),
                            });
                            ui.close();
                        }
                        if ui
                            .add_enabled(has_client, crate::buttons::Button::new(crate::icons::LINK, tr("Create link...")).anchor("menu.remote.new_link"))
                            .clicked()
                        {
                            self.create_link_dialog(Side::Remote, remote_sel.as_ref());
                            ui.close();
                        }
                    }).anchor(ui, "menu.remote.list");
            });

            crate::buttons::Button::new(crate::icons::LIST, tr("Queue")).anchor(format!("{scope}.menu.queue")).menu(ui,|ui| self.queue_menu(ui));

            crate::buttons::Button::new(crate::icons::FILE_LINES, tr("Log")).anchor(format!("{scope}.menu.log")).menu(ui,|ui| {
                if ui.add(crate::buttons::Button::new(crate::icons::FILE_LINES, tr("Show log")).anchor("menu.log.show")).clicked() {
                    self.view = View::Log;
                    ui.close();
                }
                if ui
                    .add_enabled(!self.log.is_empty(), crate::buttons::Button::new(crate::icons::TRASH, tr("Clear log")).anchor("menu.log.clear"))
                    .clicked()
                {
                    self.log.clear();
                    ui.close();
                }
            });
            ui.separator();
            if self.view == View::Log {
                if ui.add(crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Browse")).anchor("toolbar.browse")).clicked() {
                    self.view = View::Browse;
                }
            } else {
                let eye = if self.show_hidden { crate::icons::EYE } else { crate::icons::EYE_SLASH };
                if ui.add(crate::buttons::Button::icon(eye, tr("Show hidden files")).anchor("toolbar.hidden").selected(self.show_hidden)
                    .hint(if self.show_hidden { tr("Hide dot-files") } else { tr("Show dot-files") }))
                    .clicked()
                {
                    self.show_hidden = !self.show_hidden;
                }
                if self.protocol == "SFTP" && ui.add(crate::buttons::Button::icon(crate::icons::TERMINAL, tr("Follow the terminal")).anchor("toolbar.follow_terminal").selected(self.follow_terminal)
                    .hint(if self.follow_terminal { tr("Stop going where the terminal goes") } else { tr("Open the folder the terminal is in, and go along when it changes") })).clicked()
                {
                    self.follow_terminal = !self.follow_terminal;
                    self.terminal_folder = None;
                    if self.follow_terminal && self.core.terminal_folder(crate::core::sudo::connection_of(self.session_id)).is_none() {
                        self.note(tr("The folder of the terminal is not known yet. Open a terminal of this server; its shell has to tell where it is."));
                    }
                }
                if ui.add_enabled(has_client, crate::buttons::Button::icon(crate::icons::LAYER_GROUP, tr("Compare directories")).anchor("toolbar.compare").selected(self.compare)
                    .hint(if self.compare { tr("Stop comparing directories") } else { tr("Show how the folders in both panels differ") }))
                    .clicked()
                {
                    self.compare = !self.compare;
                }
            }
        });
        if self.view == View::Browse && self.compare {
            let summary = self.comparison().map_or(tr("Comparing…").into(), |found| found.summary(if self.has_left() { [tr("left"), tr("right")] } else { [tr("local"), tr("remote")] }));
            ui.colored_label(ui.visuals().warn_fg_color, summary);
        }
    }

    fn smb_toolbar(&mut self, ui: &mut Ui) {
        let ready = lock(&self.shared).client.is_some();
        ui.horizontal(|ui| {
            let button = |ui: &mut Ui, icon, hint, enabled| {
                crate::theme::icon_button(ui, icon, hint, hint, enabled).clicked()
            };
            if button(ui, crate::icons::ROTATE, tr("Refresh"), ready) { self.refresh(Side::Remote); }
            if button(ui, crate::icons::ARROW_UP, tr("Up one folder"), ready) { self.up(Side::Remote); }
            if button(ui, crate::icons::FOLDER_PLUS, tr("New folder"), ready) {
                self.dialog = Some(Dialog::NewFolder { side: Side::Remote, name: String::new() });
            }
            if button(ui, crate::icons::DOWNLOAD, tr("Download selected file or folder"), ready && self.selected_row(Side::Remote).is_some()) {
                self.transfer_selected(Side::Remote);
            }
            if !self.has_left() && button(ui, crate::icons::UPLOAD, tr("Upload selected file"), ready && self.selected_row(Side::Local).is_some_and(|row| !row.is_dir || self.folders_can_move(Side::Local))) {
                self.transfer_selected(Side::Local);
            }
            if button(ui, crate::icons::PLUG, tr("Map share"), self.smb_discovery.is_some()) {
                #[cfg(all(feature = "smb", target_os = "linux"))]
                if let (Some((server, share)), Some(crate::core::UiEvent::OpenSmbDiscovery { username, password, workgroup, .. })) =
                    (self.title.strip_prefix("smb://").and_then(|title| title.split_once('/')), &self.smb_discovery)
                {
                    let (server, share, username, password, workgroup) = (server.to_owned(), share.to_owned(), username.clone(), password.clone(), workgroup.clone());
                    let core = self.core.clone();
                    self.rt.spawn(async move {
                        let result = crate::smb_fuse::mount(server, share, username, password, workgroup).await;
                        let (text, error) = match result {
                            Ok(path) => (tr!("Mounted share at {}", path.display()), false),
                            Err(error) => (tr!("Could not mount share: {error}", error), true),
                        };
                        core.notify(crate::core::UiEvent::Notice { text, error });
                    });
                }
                #[cfg(not(all(feature = "smb", target_os = "linux")))]
                self.core.notify(crate::core::UiEvent::Notice { text: tr("SMB mounting is unavailable on this platform").into(), error: true });
            }
            if button(ui, crate::icons::MAGNIFYING_GLASS, tr("Find shares on network…"), self.smb_discovery.is_some()) {
                if let Some(event) = &self.smb_discovery { self.core.notify(event.clone()); }
            }
        });
    }

    pub(super) fn status_bar(&mut self, ui: &mut Ui, t: &Tokens) {

        if self.view != View::Browse {
            ui.label("");
            return;
        }
        let side = self.active;
        let sum = self.counted(side);
        let what = match (sum.files, sum.folders) {
            (0, 0) => String::new(),
            (0, _) => amount(0, sum.folders),
            (files, 0) => tr!("{} ({} bytes)", amount(files, 0), group_digits(sum.bytes)),
            (files, folders) => tr!("{} ({} bytes in the files)", amount(files, folders), group_digits(sum.bytes)),
        };
        let text = if what.is_empty() { what } else { if side == Side::Local { tr!("Local selection: {what}", what) } else { tr!("Remote selection: {what}", what) } };
        ui.horizontal(|ui| {
            if self.protocol == "SMB" {
                let shared = lock(&self.shared);
                let state = if shared.loading { tr("Connecting…") } else if shared.client.is_some() { tr("Connected") } else { tr("Disconnected") };
                ui.label(RichText::new(state).color(t.text_dim));
                ui.separator();
            }
            ui.label(RichText::new(text).color(t.text_dim));
        });
    }

    pub(super) fn pane_ui(&mut self, ui: &mut Ui, t: &Tokens, side: Side) {


        let column = ui.max_rect();
        ui.set_clip_rect(column.intersect(ui.clip_rect()));
        let i = side.index();
        let scope = format!("session.{}.files.{}", self.session_id, self.panes[i].automation_key);
        let _scope = crate::automation::pane(scope.clone());
        let (loading, error, has_client, remote_dir) = {
            let s = lock(&self.shared);
            (
                s.loading,
                s.error.clone(),
                s.client.is_some(),
                s.remote_dir.clone(),
            )
        };
        let ready = side == Side::Local || has_client;

        let heading_id = ui
            .horizontal(|ui| {
                let color = if self.active == side { t.accent } else { t.text };
                let heading_id = if self.pair.is_left || side == Side::Local {
                    self.place_menu(ui, color)
                } else {
                    let heading = match side { Side::Local => tr("Local files").into(), Side::Remote if self.has_left() => self.server_name(), Side::Remote => tr("Remote files").into() };
                    ui.label(RichText::new(heading).font(crate::theme::semibold(15.0)).color(color)).id
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // A narrow pane has no room for the caption next to the heading.
                    let narrow = ui.available_width() < 150.0;
                    let w = if narrow { (ui.available_width() - 12.0).max(30.0) } else { (ui.available_width() * 0.45).clamp(80.0, 200.0) };
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.panes[i].filter).desired_width(w)
                            .hint_text(if narrow { tr("Filter") } else { "" }),
                    );
                    crate::automation::mark(&r, &format!("{scope}.filter"));
                    crate::classic::bevel(ui, r.rect, true);
                    if !narrow {
                        let label = ui.label(tr("Filter:"));
                        r.labelled_by(label.id);
                    }
                });
                heading_id
            })
            .inner;

        let mut nav: Option<&str> = None;
        let mut go_path: Option<String> = None;
        let stoppable = side == Side::Remote && self.listing_stoppable();
        let slow = if side == Side::Local { self.local_is_slow(ui.ctx()) } else { loading };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let b = |ui: &mut Ui, icon: &str, enabled: bool, hint: &str| {
                let response = crate::theme::icon_button(ui, icon, hint, hint, enabled);
                let action = match icon {
                    crate::icons::CHEVRON_LEFT => "back",
                    crate::icons::ARROW_UP => "up",
                    crate::icons::STOP => "stop",
                    crate::icons::ROTATE => "refresh",
                    _ => return response.clicked(),
                };
                crate::automation::mark(&response, &format!("{scope}.{action}"));
                response.clicked()
            };
            if b(ui, crate::icons::CHEVRON_LEFT, ready && !self.panes[i].back.is_empty(), tr("Back")) {
                nav = Some("back");
            }
            if b(ui, crate::icons::ARROW_UP, ready, tr("Up one folder")) {
                nav = Some("up");
            }
            if stoppable {
                if b(ui, crate::icons::STOP, true, tr("Stop listing")) { nav = Some("stop"); }
            } else if b(ui, crate::icons::ROTATE, ready, tr("Refresh")) {
                nav = Some("refresh");
            }
            let pane = &mut self.panes[i];
            let recent = pane.recent.clone();
            let button_w = 26.0;
            if side == Side::Remote && self.protocol == "SMB" {
                ui.label(&self.title).on_hover_text(tr("SMB share"));
            }
            let path_w = (ui.available_width() - button_w - ui.spacing().item_spacing.x).max(60.0);
            let r = ui
                .add_sized(
                    [path_w, ui.spacing().interact_size.y],
                    egui::TextEdit::singleline(&mut pane.path_input),
                )
                .labelled_by(heading_id);
            crate::automation::mark(&r, &format!("{scope}.path"));
            crate::classic::bevel(ui, r.rect, true);
            // At the end of the field, so that nothing moves when it comes and goes.
            if slow { busy_in(ui, egui::Rect::from_min_max(egui::pos2(r.rect.right() - r.rect.height(), r.rect.top()), r.rect.max)); }
            if r.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter)) {
                go_path = Some(pane.path_input.trim().to_string());
            }
            crate::buttons::Button::icon(crate::icons::CHEVRON_DOWN, tr("Recent folders")).anchor(format!("{scope}.recent")).menu(ui, |ui| {
                for (icon, label, action, enabled) in [
                    (crate::icons::CHEVRON_RIGHT, tr("Forward"), "forward", !pane.forward.is_empty()),
                    (crate::icons::HOUSE, tr("Home folder"), "home", true),
                    (crate::icons::FOLDER_PLUS, tr("Create folder"), "mkdir", true),
                ] {
                    if crate::automation::named(ui.add_enabled(ready && enabled, crate::buttons::Button::new(icon, label)), &format!("recent.{action}")).clicked() {
                        nav = Some(action);
                        ui.close();
                    }
                }
                ui.separator();
                if recent.is_empty() {
                    ui.label(tr("No recent folders"));
                }
                for d in recent {
                    if crate::automation::named(ui.selectable_label(false, &d), &format!("recent.folder.{:x}", crate::automation::key(&d))).clicked() {
                        go_path = Some(d);
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text(tr("Forward, home, create folder and recent folders"));
        });
        if side == Side::Remote
            && !self.panes[1].path_input.is_empty()
            && ui.memory(|m| m.focused().is_none())
            && self.panes[1].path_input != remote_dir
        {
            self.panes[1].path_input = remote_dir.clone();
        }
        if side == Side::Remote && self.panes[1].path_input.is_empty() {
            self.panes[1].path_input = remote_dir.clone();
        }
        if side == Side::Remote
            && !remote_dir.is_empty()
            && self.panes[1].recent.first() != Some(&remote_dir)
        {
            self.panes[1].remember(&remote_dir);
        }
        let err = match side {
            Side::Local => self.local_error.clone(),
            Side::Remote => error,
        };
        if let Some(e) = err {
            crate::automation::text(&ui.colored_label(t.danger, crate::i18n::shown(e)), &format!("{scope}.error"));
        }
        if side == Side::Remote { self.recovered_edits_ui(ui, t); }

        let picked = self.files_ui(ui, t, side, has_client);
        self.transfer_buttons(ui, side, has_client);

        if let Some(key) = picked.sort {
            let s = &mut self.panes[i].sort;
            *s = if s.0 == key { (key, !s.1) } else { (key, true) };
        }
        if picked.clicked.is_some() || picked.double.is_some() || picked.action.is_some() {
            self.active = side;
        }
        if let Some(name) = picked.clicked {
            let keys = ui.input(|i| i.modifiers);
            self.click_row(side, name, keys);
        }
        if let Some((row, index)) = picked.end { self.download_end(&row, index); }
        if let Some(name) = picked.opened { self.click_row(side, name, egui::Modifiers::NONE); }
        if let Some(r) = picked.double {
            if r.is_dir {
                match side {
                    Side::Local => self.go_local(PathBuf::from(&r.path), true),
                    Side::Remote => self.go_remote(r.path.clone(), true),
                }
            } else {
                self.panes[i].selected = Some(r.name.clone());
                if side == Side::Remote && self.protocol == "SMB" {
                    self.open_remote(false, false);
                } else {
                    self.transfer_selected(side);
                }
            }
        }
        if let Some((action, r)) = picked.action { self.row_action(ui, side, action, r); }
        match nav {
            Some("back") => self.back(side),
            Some("forward") => self.forward(side),
            Some("up") => self.up(side),
            Some("refresh") => self.refresh(side),
            Some("stop") => self.stop_listing(),
            Some("home") => self.home(side),
            Some("mkdir") => {
                self.dialog = Some(Dialog::NewFolder {
                    side,
                    name: String::new(),
                })
            }
            _ => {}
        }
        if let Some(p) = go_path.filter(|p| !p.is_empty()) {
            match side {
                Side::Local => self.go_local(PathBuf::from(p), true),
                Side::Remote => self.go_remote(p, true),
            }
        }
    }

    /// Copies of files that were being edited when the program ended.
    fn recovered_edits_ui(&mut self, ui: &mut Ui, t: &Tokens) {
        for (remote, local, stale) in self.core.recovered_edits(self.session_id) {
            ui.label(tr!("Working copy: {remote} — {}", local.display(), remote));
            if stale {
                crate::automation::problem(&ui.colored_label(t.danger, tr("remote changed since the copy was taken")));
            }
            ui.horizontal(|ui| {
                if !stale && crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PEN_TO_SQUARE, tr("Reopen edit"))), &format!("recovery.{:x}.reopen", crate::automation::key(&remote))).clicked() {
                    let (core, session, local) =
                        (self.core.clone(), self.session_id, local.clone());
                    self.rt.spawn(async move {
                        if let Err(e) = audit::observe(
                            core.reopen_edit(session, &local).await,
                            "sftp",
                            "pane_ui",
                            file!(),
                            line!(),
                        ) {
                            core.error(e);
                        }
                    });
                }
                for (label, upload) in [(tr("Upload copy"), true), (tr("Discard copy"), false)] {
                    if crate::automation::named(ui.add(crate::buttons::Button::new(if upload { crate::icons::UPLOAD } else { crate::icons::TRASH }, label)), &format!("recovery.{:x}.{}", crate::automation::key(&remote), if upload { "upload" } else { "discard" })).clicked() {
                        let (core, local, session) =
                            (self.core.clone(), local.clone(), self.session_id);
                        self.rt.spawn(async move {
                            if let Err(e) = audit::observe(
                                core.resolve_edit(session, &local, upload).await,
                                "sftp",
                                "pane_ui",
                                file!(),
                                line!(),
                            ) {
                                core.error(e);
                            }
                        });
                    }
                }
            });
        }
    }

    /// The list of a pane. Only the rows on screen are built.
    fn files_ui(&mut self, ui: &mut Ui, t: &Tokens, side: Side, has_client: bool) -> Picked {
        const ROW: f32 = 18.0;
        let i = side.index();
        let column = ui.max_rect();
        let ready = side == Side::Local || has_client;
        let view = self.view(side);
        // The rows of the folder before stay on screen until the next one is there, but nobody can work with them.
        let here = view.folder() == self.folder_of(side);
        let choice = self.choice(side);
        let count = self.counted(side).all();
        let differences = self.comparison();
        let permissions = self.can_change_permissions(side);
        let folders = self.folders_can_move(side);
        let can_paste = self.clip.as_ref().is_some_and(|clip| clip.side == side) || side == Side::Remote && self.pair.across;
        let between = self.pair.toward.clone().filter(|_| side == Side::Remote);
        let compared_as = if self.pair.is_left { Side::Local } else { side };
        let start = self.shown.places[i].start(&view, ROW + ui.spacing().item_spacing.y);
        let sort = self.panes[i].sort;
        let mut picked = Picked::default();
        let mut drop_folder = None;
        let mut observed_widths = [0_u16; 4];
        let bottom_h = crate::buttons::HEIGHT + ui.spacing().item_spacing.y * 2.0;
        let table_h = (ui.available_height() - bottom_h).max(24.0);
        let list_rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), table_h));
        // Register behind the rows so a row's context menu keeps its own target.
        let background = ui.interact(list_rect, ui.make_persistent_id(("file-list-background", i)), Sense::click());
        let scope = format!("session.{}.files.{}", self.session_id, self.panes[i].automation_key);
        background.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListBox, here, tr("Files")));
        crate::automation::mark(&background, &format!("{scope}.list"));
        ui.painter().rect_filled(list_rect, 0.0, t.field);
        crate::classic::bevel(ui, list_rect, true);
        let menu = ui.make_persistent_id(("file-menu", i));
        let drag_ctx = ui.ctx().clone();
        // A child of its own: a table wider than the pane is clipped instead of widening the window.
        let table_rect = ui.allocate_space(egui::vec2(ui.available_width(), table_h)).1;
        let table_rect = table_rect.shrink(2.0);
        let offset = {
            let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(("table", i)).max_rect(table_rect));

            ui.style_mut().interaction.selectable_labels = false;
            crate::classic::list_selection(ui, t);
            if !here && self.local_is_slow(ui.ctx()) { ui.multiply_opacity(0.5); }
            crate::automation::columns(ui, ("files", i), &format!("{scope}.column"), &["name", "size", "type", "modified"]);
            let mut table = TableBuilder::new(ui)
                .id_salt(("files", i))
                .striped(false)
                .resizable(true)
                .sense(Sense::click_and_drag())
                .min_scrolled_height(0.0)
                .max_scroll_height(table_rect.height())
                .column(if self.file_column_widths[i * 4] == 0 {
                    Column::remainder().at_least(120.0).clip(true)
                } else {
                    Column::initial(self.file_column_widths[i * 4] as f32)
                        .at_least(120.0)
                        .clip(true)
                })
                .column(
                    Column::initial(self.file_column_widths[i * 4 + 1].max(40) as f32)
                        .at_least(40.0),
                )
                .column(
                    Column::initial(self.file_column_widths[i * 4 + 2].max(40) as f32)
                        .at_least(40.0)
                        .clip(true),
                )
                .column(
                    Column::initial(self.file_column_widths[i * 4 + 3].max(60) as f32)
                        .at_least(60.0)
                        .clip(true),
                );
            if let Some(offset) = start { table = table.vertical_scroll_offset(offset); }
            let shown = table
                .header(19.0, |mut h| {
                    for (key, text) in [
                        (SortKey::Name, tr("Name")),
                        (SortKey::Size, tr("Size")),
                        (SortKey::Type, tr("Type")),
                        (SortKey::Modified, tr("Date Modified")),
                    ] {
                        h.col(|ui| {
                            observed_widths[match key {
                                SortKey::Name => 0,
                                SortKey::Size => 1,
                                SortKey::Type => 2,
                                SortKey::Modified => 3,
                            }] = ui.max_rect().width().round().clamp(0.0, u16::MAX as f32) as u16;

                            let layout = if key == SortKey::Size {
                                Layout::right_to_left(Align::Center)
                            } else {
                                Layout::left_to_right(Align::Center)
                            };
                            ui.with_layout(layout, |ui| {
                                let mark = if sort.0 == key {
                                    if sort.1 {
                                        " ▲"
                                    } else {
                                        " ▼"
                                    }
                                } else {
                                    ""
                                };
                                let action = match key {
                                    SortKey::Name => "name", SortKey::Size => "size",
                                    SortKey::Type => "type", SortKey::Modified => "modified",
                                };
                                let header = {
                                    let size = ui.available_size();
                                    ui.add_sized(size, egui::Button::new(format!("{text}{mark}")).fill(t.chrome).truncate())
                                };
                                crate::automation::mark(&header, &format!("{scope}.sort.{action}"));
                                crate::classic::bevel(ui, header.rect, header.is_pointer_button_down_on());
                                if header.clicked() {
                                    picked.sort = Some(key);
                                }
                            });
                        });
                    }
                })
                .body(|body| {
                    body.rows(ROW, view.len(), |mut row| {
                        let at = row.index();
                        let item = view.item(at);
                        let chosen = choice.has(item.name);
                        row.set_selected(chosen);
                        let name_cell = file_cells(&mut row, t, &item, differences.as_ref().and_then(|found| found.status(compared_as, item.name)), chosen);
                        let resp = row.response();
                        if !here { return; }
                        // The centre of a whole row may land on a column resize grip.
                        name_cell.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, ready, chosen, item.name));
                        let key = crate::automation::key((view.folder(), item.name));
                        crate::automation::mark(&name_cell, &format!("{scope}.item.{key:x}"));
                        if resp.drag_started() {
                            let rows = if chosen { rows::Chosen::Places(view.clone(), choice.rows(&view)) } else { vec![view.row(at)].into() };
                            let id = self.begin_drag(side, rows);
                            egui::DragAndDrop::set_payload(&drag_ctx, id);
                        }
                        if item.is_dir && resp.contains_pointer() {
                            drop_folder = Some(view.row(at).path);
                        }

                        if resp.clicked() {
                            picked.clicked = Some(item.name.to_owned());
                        }
                        if resp.double_clicked() {
                            picked.double = Some(view.row(at));
                        }
                        // The menu belongs to the name: the list may be read again under it, and another file take this row.
                        egui::Popup::context_menu(&resp).id(menu.with(item.name)).show(|ui| {
                            self.active = side;
                            // A menu on one of several chosen rows is for all of them.
                            let several = count > 1 && chosen;
                            if !several { picked.opened = Some(item.name.to_owned()); }
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let r = view.row(at);
                            let action = if several {
                                several_context_menu(ui, side, count, between.as_ref(), has_client, permissions, &mut self.enqueue_paused[i], &mut self.if_exists[i])
                            } else { match side {
                                Side::Local => {
                                    local_context_menu(ui, &r, has_client, folders, can_paste, &mut self.enqueue_paused[0], &mut self.if_exists[0])
                                }
                                Side::Remote => remote_context_menu(
                                    ui,
                                    &r,
                                    between.as_ref(),
                                    if between.is_none() && self.has_end_menu(&r) { Some(&mut picked.end) } else { None },
                                    !self.file_versions(&r.path).is_empty(),
                                    has_client,
                                    self.protocol == "SMB",
                                    folders,
                                    permissions,
                                    self.protocol == "SFTP",
                                    can_paste,
                                    &mut self.enqueue_paused[1],
                                    &mut self.if_exists[1],
                                ),
                            } };
                            if let Some(action) = action { picked.action = Some((action, r)); }
                        });
                    });
                });
            crate::classic::scrollbars(ui, &shown);
            shown.state.clamped_offset().y
        };
        let before = self.shown.places[i].drawn(&view, offset);
        // Giving back the memory of a long list takes a while too.
        if let Some(before) = before.filter(|before| before.list().len() > 1_000) { self.rt.spawn_blocking(move || drop(before)); }
        let mut folder_action = None;
        if background.clicked() || background.secondary_clicked() {
            self.active = side;
            self.panes[i].selected = None;
        }
        background.context_menu(|ui| {
            folder_action = folder_context_menu(ui, side, ready, can_paste, permissions, self.protocol == "SFTP");
        });
        if let Some(action) = folder_action {
            self.folder_context_action(side, action, ui.ctx());
        }
        let old_widths = &mut self.file_column_widths[i * 4..i * 4 + 4];
        if observed_widths.iter().all(|width| *width > 0) && *old_widths != observed_widths {
            old_widths.copy_from_slice(&observed_widths);
            self.display_changed();
        }
        if let Some(id) = egui::DragAndDrop::payload::<String>(ui.ctx()) {
            let from_other = side == Side::Remote && self.pair.incoming.as_deref() == Some(id.as_str());
            // Rows of the right panel that go to another server are taken by the panel of that one.
            if has_client && (from_other || self.drag_rows.get(id.as_str()).is_some_and(|(source, _)| *source != side)) {
                ui.painter().rect_stroke(
                    column.shrink(2.0),
                    0.0,
                    egui::Stroke::new(2.0, t.accent),
                    egui::StrokeKind::Inside,
                );
                if ui.rect_contains_pointer(column) { drop_hint(ui, t, drop_folder.as_deref(), &self.folder_of(side)); }
                if ui.rect_contains_pointer(column) && ui.input(|i| i.pointer.any_released()) {
                    if from_other { self.pair.dropped = Some((id.as_str().to_owned(), drop_folder)); } else { self.drop_drag(&id, side, drop_folder); }
                    egui::DragAndDrop::clear_payload(ui.ctx());
                }
            }
        }
        picked
    }

    /// Upload or download what is chosen, and how.
    fn transfer_buttons(&mut self, ui: &mut Ui, side: Side, has_client: bool) {
        let d = side.index();
        let scope = format!("session.{}.files.{}", self.session_id, self.panes[d].automation_key);
        let folders = self.folders_can_move(side);
        let counted = self.counted(side);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let between = self.pair.toward.as_ref().filter(|_| side == Side::Remote);
            let has_client = has_client && between.is_none_or(|other| other.ready);
            let (icon, label) = match (side, between) {
                (_, Some(other)) => (if self.pair.is_left { crate::icons::CHEVRON_RIGHT } else { crate::icons::CHEVRON_LEFT }, other.verb()),
                (Side::Local, None) => (crate::icons::UPLOAD, tr("Upload").into()),
                (Side::Remote, None) => (crate::icons::DOWNLOAD, tr("Download").into()),
            };
            let transfer_label = ui
                .add_enabled((counted.files > 0 || folders && counted.folders > 0) && has_client, crate::buttons::Button::new(icon, label.as_str()))
                .on_disabled_hover_text(if folders { tr("Select a file or folder first.") } else { tr("Select a file first. Folders cannot be copied here.") });
            crate::automation::mark(&transfer_label, &format!("{scope}.transfer"));
            if counted.files > 0 {
                let what = if counted.all() == 1 { String::new() } else { format!("{} · ", amount(counted.files, counted.folders)) };
                transfer_label.clone().on_hover_text(tr!("{label} · {what}{} bytes", group_digits(counted.bytes), label, what));
            }
            if transfer_label.clicked() {
                self.transfer_selected(side);
            }
            crate::buttons::Button::icon(if self.enqueue_paused[d] { crate::icons::PAUSE } else { crate::icons::SLIDERS }, tr("Queue options"))
                .anchor(format!("{scope}.queue_options")).selected(self.enqueue_paused[d]).menu(ui, |ui| {
                    let paused = crate::widgets::menu_checkbox(ui, &mut self.enqueue_paused[d], tr("Enqueue paused"));
                    crate::automation::mark(&paused, &format!("{scope}.enqueue_paused"));
                            }).response.on_hover_text(if self.enqueue_paused[d] { tr("New transfers start paused") } else { tr("Queue options") });
            let exists = egui::ComboBox::from_id_salt(("exists", d))
                .selected_text(if ui.available_width() < 190.0 {
                    match self.if_exists[d] {
                        IfExists::Ask => tr("Ask"),
                        IfExists::Overwrite => tr("Overwrite"),
                        IfExists::Fail => tr("Fail"),
                    }
                } else { self.if_exists[d].label() })
                .width(ui.available_width())
                .truncate()
                .show_styled(ui, |ui| {
                    for p in IfExists::ALL {
                        let option = match p { IfExists::Ask => "ask", IfExists::Overwrite => "overwrite", IfExists::Fail => "fail" };
                        let choice = ui.selectable_value(&mut self.if_exists[d], p, p.label());
                        crate::automation::mark(&choice, &format!("{scope}.if_exists.{option}"));
                    }
                })
                .response
                .labelled_by(transfer_label.id)
                .on_hover_text(self.if_exists[d].label());
            crate::automation::field(exists, &format!("{scope}.if_exists"));
        });
    }

    /// Do what was chosen in the menu of a row.
    fn row_action(&mut self, ui: &Ui, side: Side, action: &'static str, r: Row) {
        self.panes[side.index()].selected = Some(r.name.clone());
        match (side, action) {
            (_, "permissions") => { let rows = self.selected_rows(side); self.permissions_dialog(side, rows); }
            (_, "refresh") => self.refresh(side),
            (Side::Remote, "new_folder") => self.dialog = Some(Dialog::NewFolder { side, name: String::new() }),
            (Side::Remote, "new_file") => self.dialog = Some(Dialog::NewFile { side, name: String::new() }),
            (Side::Remote, "paste") => self.paste(side),
            (Side::Local, "properties") => self.show_properties(r.clone()),
            (Side::Local, "copy_path") => { ui.ctx().copy_text(r.path.clone()); },
            (Side::Local, "upload") => self.transfer_selected(Side::Local),
            (Side::Local, "paused") => self.enqueue_paused[0] = !self.enqueue_paused[0],
            (Side::Local, "erase") => self.erase_dialog(Side::Local),
            (Side::Local, "rename") => self.rename_dialog(Side::Local),
            (Side::Local, "open") if r.is_dir => self.go_local(PathBuf::from(&r.path), true),
            (Side::Local, "open") => self.open_local_path(Path::new(&r.path)),
            (Side::Local, "local_copy_content") => {
                let path = r.path.clone();
                let ctx = self.ctx.clone();
                self.rt.spawn(async move {
                    let read = tokio::task::spawn_blocking(move || std::fs::read_to_string(&path))
                        .await;
                    match read {
                        Ok(Ok(text)) => ctx.copy_text(text),
                        Ok(Err(e)) => log::warn!("copy file content: {e}"),
                        Err(e) => log::warn!("copy file content join: {e}"),
                    }
                });
            }
            (Side::Local, "new_folder") => {
                self.dialog = Some(Dialog::NewFolder {
                    side: Side::Local,
                    name: String::new(),
                });
            }
            (Side::Local, "new_file") => {
                self.dialog = Some(Dialog::NewFile {
                    side: Side::Local,
                    name: String::new(),
                });
            }
            (Side::Local, "open_folder") => {
                let path = if r.is_dir {
                    PathBuf::from(&r.path)
                } else {
                    Path::new(&r.path)
                        .parent()
                        .unwrap_or(&self.local_dir)
                        .to_path_buf()
                };
                self.open_local_path(&path);
            }
            (Side::Local, "cut") => self.clip_selected(Side::Local, true),
            (Side::Local, "copy") => self.clip_selected(Side::Local, false),
            (Side::Local, "paste") => self.paste(Side::Local),
            (Side::Local, "open_with") => self.open_local_with(),
            (Side::Local, "current_folder_properties") => {
                self.current_folder_properties_dialog(Side::Local)
            }
            (Side::Remote, "download") => self.transfer_selected(Side::Remote),
            (Side::Remote, "open_terminal_here") => {
                let directory = if r.is_dir {
                    join_remote(&lock(&self.shared).remote_dir, &r.name)
                } else {
                    lock(&self.shared).remote_dir.clone()
                };
                self.core.notify(UiEvent::OpenTerminalAt {
                    session_id: crate::core::sudo::connection_of(self.session_id),
                    directory,
                });
            }
            (Side::Remote, "drive") => self.connect_as_drive(r.path.clone()),
            (Side::Remote, "erase") => self.erase_dialog(Side::Remote),
            (Side::Remote, "rename") => self.rename_dialog(Side::Remote),
            (Side::Remote, "move") => self.move_dialog(),
            (Side::Remote, "open") if r.is_dir => self.go_remote(r.path.clone(), true),
            (Side::Remote, "open") => self.open_remote(false, false),
            (Side::Remote, "mirror") => self.mirror_dialog(TransferDirection::Download),
            (Side::Remote, "versions") => self.dialog = Some(Dialog::Versions { path: r.path.clone(), picked: None, difference: String::new(), error: None }),
            (Side::Local, "mirror") => self.mirror_dialog(TransferDirection::Upload),
            (Side::Remote, "cut") => self.clip_selected(Side::Remote, true),
            (Side::Remote, "copy") => self.clip_selected(Side::Remote, false),
            (Side::Remote, "edit") => self.open_remote(true, false),
            (Side::Remote, "open_with") => self.open_remote(false, true),
            (Side::Remote, "edit_with") => self.open_remote(true, true),
            (Side::Remote, action) if HASH_ACTIONS.contains(&action) => {
                let i = HASH_ACTIONS.iter().position(|a| *a == action).unwrap_or(0);
                self.hash_dialog(r.path.clone(), SftpHashAlgorithm::ALL[i]);
            }
            (Side::Remote, "copy_path") => {
                let path = if self.protocol == "SMB" {
                    smb_full_uri(&self.title, &r.path).unwrap_or_else(|| r.path.clone())
                } else { r.path.clone() };
                ui.ctx().copy_text(path);
            }
            (Side::Remote, "line_endings") => self.correct_line_endings(&r.path),
            (Side::Remote, "copy_content") => {
                let remote = r.path.clone();
                let fs = lock(&self.shared).client.clone();
                if let Some(fs) = fs {
                    let ctx = self.ctx.clone();
                    self.rt.spawn(async move {
                        let result = audit::observe(
                            fs.read_file(&remote).await,
                            "gui",
                            "copy_file_content",
                            file!(),
                            line!(),
                        );
                        match result {
                            Ok(bytes) => {
                                ctx.copy_text(String::from_utf8_lossy(&bytes).into_owned())
                            }
                            Err(e) => log::warn!("copy file content: {e}"),
                        }
                    });
                } else {
                    self.note(tr("Not connected."));
                }
            }
            (Side::Remote, "properties") => self.properties_dialog(),
            (Side::Remote, "current_folder_properties") => {
                self.current_folder_properties_dialog(Side::Remote)
            }
            (Side::Local, "create_link") => self.create_link_dialog(Side::Local, Some(&r)),
            (Side::Remote, "create_link") => self.create_link_dialog(Side::Remote, Some(&r)),
            _ => {}
        }
    }

    pub(super) fn log_ui(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr("Log"))
                    .font(crate::theme::semibold(15.0))
                    .color(t.accent),
            );
            if !self.log.is_empty() && crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::COPY, tr("Copy the log"))), "log.copy").clicked() {
                ui.ctx().copy_text(self.log.join("\n"));
            }
        });
        let font = crate::theme::mono(12.0);
        let (height, digit) = ui.fonts_mut(|fonts| (fonts.row_height(&font), fonts.glyph_width(&font, '0')));
        // Only the lines on screen are drawn, but the bar below them is for the longest of all.
        let widest = self.log.iter().map(|line| line.chars().count()).max().unwrap_or(0) as f32 * digit;
        egui::ScrollArea::both()
            .id_salt("sftp-log")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show_rows(ui, height, self.log.len(), |ui, rows| {
                ui.set_min_width(widest);
                for line in &self.log[rows] {
                    ui.add(
                        egui::Label::new(
                            RichText::new(line)
                                .font(font.clone())
                                .color(t.text),
                        )
                        .selectable(true)
                        .wrap_mode(egui::TextWrapMode::Extend),
                    );
                }
            }).anchor(ui, "log.list");
    }

    pub(super) fn dialog_ui(&mut self, ctx: &egui::Context, t: &Tokens) {
        let versions = match &self.dialog {
            Some(Dialog::Versions { path, .. }) => self.file_versions(path),
            _ => Vec::new(),
        };
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let mut close = false;
        let mut action: Option<DialogAction> = None;
        let title = match dialog {
            Dialog::Permissions(_) => "Permissions",
            Dialog::CreateLink { .. } => "Create link",
            Dialog::Rename { .. } => "Rename",
            Dialog::MoveTo { .. } => "Move to",
            Dialog::Hash { .. } => "Calculate hashes",
            Dialog::Mirror {
                direction: TransferDirection::Upload,
                ..
            } => tr("Mirror to remote"),
            Dialog::Mirror { .. } => "Mirror to local",
            Dialog::Sync { .. } => "Upload changes automatically",
            Dialog::Versions { .. } => "Earlier versions",
            Dialog::Delete(_) => "Delete",
            Dialog::ChangedNames { .. } => "Names changed for Windows",
            Dialog::Properties { .. } => "Properties",
            Dialog::NewFolder { .. } => "Create folder",
            Dialog::NewFile { .. } => "Create file",
        };
        let mut delete = false;
        let mut has_footer = false;
        let dismiss = if matches!(
            dialog,
            Dialog::Hash { .. } | Dialog::Mirror { .. } | Dialog::Properties { .. } | Dialog::Versions { .. } | Dialog::ChangedNames { .. }
        ) {
            tr("Close")
        } else {
            tr("Cancel")
        };
        let dialog_response = crate::dialogs::Dialog::new(title)
            
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                crate::dialogs::form_width(ui);
                match dialog {
                    Dialog::Permissions(editor) => {
                        has_footer = true;
                        match editor.ui(ui) {
                            Some(false) => close = true,
                            Some(true) => {
                                let (side, text) = (editor.side, editor.summary());
                                action = Some(Box::new(move |tab| { tab.refresh(side); tab.note(text); }));
                            }
                            None => {}
                        }
                    }
                    Dialog::CreateLink {
                        side,
                        link_path,
                        target_path,
                    } => {
                        crate::dialogs::field(ui, tr("Link path:"), |ui, label| crate::automation::field(ui.text_edit_singleline(link_path).labelled_by(label), "dialog.link_path"));
                        let target = crate::dialogs::field(ui, tr("Target path:"), |ui, label| crate::automation::field(ui.text_edit_singleline(target_path).labelled_by(label), "dialog.target_path"));
                        has_footer = true;
                        let (commit, cancel) = crate::dialogs::confirm(ui, crate::dialogs::primary(ui, crate::icons::LINK, tr("Create link")), true);
                        close |= cancel.clicked();
                        let go = commit.clicked()
                            || (target.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if go {
                            let link_path = link_path.trim().to_string();
                            let target_path = target_path.trim().to_string();
                            if link_path.is_empty()
                                || target_path.is_empty()
                                || link_path.contains('\0')
                                || target_path.contains('\0')
                            {
                                ui.colored_label(
                                    t.danger,
                                    tr("Both paths must be non-empty and contain no NUL byte."),
                                );
                            } else {
                                let side = *side;
                                action = Some(Box::new(move |tab| {
                                    tab.submit_create_link(side, link_path, target_path);
                                }));
                            }
                        }
                    }
                    Dialog::Rename {
                        side,
                        from,
                        to,
                        focus,
                    } => {
                        crate::dialogs::description(ui, tr!("Rename {from}", from));
                        let r = crate::dialogs::field(ui, tr("New name"), |ui, label| {
                        let mut field = egui::TextEdit::singleline(to).show(ui);
                        if std::mem::take(focus) {


                            let stem = name_stem_chars(to);
                            field.state.cursor.set_char_range(Some(
                                egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(stem),
                                ),
                            ));
                            field.state.store(ui.ctx(), field.response.response.id);
                            field.response.response.request_focus();
                        }
                        crate::automation::field(field.response.response.labelled_by(label), "dialog.rename")
                        });
                        has_footer = true;
                        let (commit, cancel) = crate::dialogs::confirm(ui, crate::dialogs::primary(ui, crate::icons::PEN_TO_SQUARE, tr("Rename")), true);
                        close |= cancel.clicked();
                        let go = commit.clicked()
                            || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if go {
                            match audit::observe(valid_name(to), "sftp", "dialog_ui", file!(), line!()) {
                                Err(e) => {
                                    crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e)));
                                }
                                // The name it has already.
                                Ok(n) if Some(n) == from.rsplit(|c| c == '/' || *side == Side::Local && std::path::is_separator(c)).next() => close = true,
                                Ok(n) => {
                                    let (side, from, n) = (*side, from.clone(), n.to_string());
                                    action = Some(Box::new(move |tab: &mut SftpTab| match side {
                                        Side::Remote => {
                                            let to_path = join_remote(&parent_remote(&from), &n);
                                            tab.panes[1].selected = None;
                                            tab.core_remote_op(Command::SftpRename {
                                                profile: tab.profile_name.clone(),
                                                from_path: from,
                                                to_path,
                                            });
                                        }
                                        Side::Local => tab.local_change(move || {
                                            let src = PathBuf::from(&from);
                                            audit::observe(crate::ffi::rename_no_replace(&src, &src.with_file_name(&n)), "sftp", "dialog_ui", file!(), line!())
                                                .map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { tr!("{n} already exists.") } else { format!("{}: {e}", src.display()) })
                                        }),
                                    }));
                                }
                            }
                        }
                    }
                    Dialog::Mirror {
                        direction,
                        local,
                        remote,
                        delete_extra,
                        result,
                    } => {
                        let upload = *direction == TransferDirection::Upload;
                        let running = result.as_ref().is_some_and(|r| lock(r).is_none());
                        ui.add_enabled_ui(!running, |ui| {
                            let (src, dst) = if upload {
                                (&mut *local, &mut *remote)
                            } else {
                                (&mut *remote, &mut *local)
                            };
                            let l = ui.label(tr("Source folder:")).id;
                            crate::automation::field(ui.text_edit_singleline(src).labelled_by(l), "dialog.src");
                            let l = ui.label(tr("Destination folder:")).id;
                            crate::automation::field(ui.text_edit_singleline(dst).labelled_by(l), "dialog.dst");
                            crate::automation::check(crate::classic::checkbox(ui, delete_extra, tr("Delete files not in the source")), "dialog.delete_extra")
                                .on_hover_text(
                                    tr("Remove destination files and folders the source lacks."),
                                );
                            ui.horizontal(|ui| {
                                for (text, dry_run) in [(tr("Preview"), true), (tr("Mirror"), false)] {
                                    if ui.add(crate::buttons::Button::new(if dry_run { crate::icons::EYE } else { crate::icons::ARROWS }, text).anchor(if dry_run { "dialog.preview" } else { "dialog.mirror" })).clicked() {
                                        let (d, l, r, x) =
                                            (*direction, local.clone(), remote.clone(), *delete_extra);
                                        action = Some(Box::new(move |tab: &mut SftpTab| {
                                            tab.run_mirror(d, l, r, x, dry_run)
                                        }));
                                    }
                                }
                            });
                        });
                        let found = result.as_ref().map(|r| lock(r));
                        match found.as_deref() {
                            None => {}
                            Some(None) => {
                                ui.horizontal(|ui| {
                                    busy(ui);
                                    ui.label(tr("Mirroring..."));
                                });
                            }
                            Some(Some(Err(e))) => {
                                crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e)));
                            }
                            Some(Some(Ok(info))) => {
                                let verb = if info.dry_run { tr("Would copy") } else { tr("Copied") };
                                ui.label(tr!("{verb} {} file(s), {} {} folder(s), {} {}; {} unchanged.", info.copied.len(), if info.dry_run { tr("create") } else { tr("created") }, info.created_folders.len(), if info.dry_run { tr("delete") } else { tr("deleted") }, tr!("{n} entry" | "{n} entries" % info.deleted.len()), info.unchanged, verb));
                                let height = ui.text_style_height(&egui::TextStyle::Body);
                                let count = info.copied.len() + info.created_folders.len() + info.deleted.len() + info.skipped.len();
                                egui::ScrollArea::vertical().max_height(180.0).show_rows(ui, height, count, |ui, rows| {
                                    let copied = info.copied.iter().map(|item| (tr("Copy"), item));
                                    let created = info.created_folders.iter().map(|item| (tr("Create folder"), item));
                                    let deleted = info.deleted.iter().map(|item| (tr("Delete"), item));
                                    let skipped = info.skipped.iter().map(|item| (tr("Skipped"), item));
                                    for (head, item) in copied.chain(created).chain(deleted).chain(skipped).skip(rows.start).take(rows.len()) {
                                        ui.add(egui::Label::new(format!("{head}: {item}")).truncate());
                                    }
                                }).anchor(ui, "dialog.list");
                            }
                        }
                    }
                    Dialog::Versions { path, picked, difference, error } => {
                        crate::dialogs::description(ui, tr!("{path}\nKept on this computer until you log out of the server.", path));
                        let newest = versions.last().cloned();
                        egui::ScrollArea::vertical().id_salt("versions").max_height(170.0).show(ui, |ui| {
                            for (n, version) in versions.iter().enumerate().rev() {
                                let at: chrono::DateTime<chrono::Local> = version.at.into();
                                let origin = match version.origin {
                                    crate::remote_edit::VersionOrigin::Opened => tr("as it was when opened"),
                                    crate::remote_edit::VersionOrigin::Saved => tr("saved here"),
                                    crate::remote_edit::VersionOrigin::Foreign => tr("changed on the server by somebody else"),
                                };
                                let now = if n + 1 == versions.len() { tr(" · the newest") } else { "" };
                                let text = format!("{} · {} · {origin}{now}", at.format("%H:%M:%S"), crate::widgets::human_size(version.size));
                                if crate::automation::named(ui.selectable_label(picked.as_ref() == Some(&version.path), text), &format!("dialog.version.{:x}", crate::automation::key(&version.path))).clicked() {
                                    *picked = Some(version.path.clone());
                                    let read = |path: &Path| std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| String::from_utf8(b).map_err(|_| "not a text file, so the difference cannot be shown".to_owned()));
                                    let pair = newest.as_ref().map(|newest| read(&newest.path).and_then(|new| Ok((read(&version.path)?, new))));
                                    (*difference, *error) = match pair {
                                        Some(Ok((old, new))) => (crate::core::text_diff::unified(&old, &new), None),
                                        Some(Err(e)) => (String::new(), Some(e)),
                                        None => Default::default(),
                                    };
                                }
                            }
                        }).anchor(ui, "dialog.versions");
                        if let Some(version) = versions.iter().find(|v| picked.as_ref() == Some(&v.path)) {
                            ui.separator();
                            let latest = newest.as_ref() == Some(version);
                            if let Some(e) = error { crate::automation::problem(&ui.colored_label(t.warning, crate::i18n::shown(e.as_str()))); }
                            else if latest { ui.weak(tr("This is the newest version.")); }
                            else if difference.is_empty() { ui.weak(tr("The text is the same as in the newest version.")); }
                            else {
                                ui.label(tr("What was changed since this version:"));
                                egui::ScrollArea::vertical().id_salt("version-difference").max_height(260.0).show(ui, |ui| crate::widgets::difference(ui, difference)).anchor(ui, "dialog.difference");
                            }
                            if self.protected { crate::widgets::protected_line(ui, &self.profile_name); }
                            if crate::automation::named(ui.add_enabled(!latest, crate::dialogs::primary(ui, crate::icons::ROTATE, tr("Restore this version"))), "dialog.restore")
                                .on_hover_text(tr("It is uploaded to the server. The newest version stays in this list.")).clicked() {
                                let (path, version) = (path.clone(), version.clone());
                                action = Some(Box::new(move |tab: &mut SftpTab| tab.restore_version(&path, &version)));
                            }
                        }
                    }
                    Dialog::Sync { local, remote, skip } => {
                        crate::dialogs::description(ui, tr("From now on, files you save in the local folder are uploaded by themselves while this tab stays open. Nothing is deleted on the server, and a file changed there by somebody else is not replaced without asking."));
                        if self.protected { crate::widgets::protected_line(ui, &self.profile_name); }
                        crate::dialogs::field(ui, tr("Local folder"), |ui, label| crate::automation::field(ui.text_edit_singleline(local).labelled_by(label), "dialog.local"));
                        crate::dialogs::field(ui, tr("Folder on the server"), |ui, label| crate::automation::field(ui.text_edit_singleline(remote).labelled_by(label), "dialog.remote"));
                        crate::dialogs::field(ui, tr("Skip names"), |ui, label| crate::automation::field(ui.text_edit_singleline(skip).labelled_by(label), "dialog.skip"));
                        // Known a moment after the text has changed. The start looks at it once more.
                        let wanted = rows::WatchedFolder(PathBuf::from(local.as_str()));
                        let found = self.shown.watched.get(wanted.clone(), &self.rt, &self.ctx).filter(|_| self.shown.watched.fits(&wanted));
                        if let Some(why) = found.as_ref().and_then(|found| found.as_ref().err()) { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(why))); }
                        if self.sync.is_some() { ui.weak(tr("This replaces the folder that is watched now.")); }
                        has_footer = true;
                        let (start, cancel) = crate::dialogs::confirm(ui, crate::dialogs::primary(ui, crate::icons::ROTATE, tr("Start")), !found.is_some_and(|found| found.is_err()) && !remote.trim().is_empty());
                        close |= cancel.clicked();
                        if start.clicked() {
                            let (local, remote, skip) = (local.clone(), remote.trim().to_owned(), skip.clone());
                            action = Some(Box::new(move |tab: &mut SftpTab| tab.start_sync(&local, &remote, &skip)));
                        }
                    }
                    Dialog::ChangedNames { folder, names } => {
                        crate::dialogs::description(ui, tr("Windows cannot store these names, or tells them apart by upper and lower case only. The files on the server are as they were. Shibboleet does not turn the names back when you upload them."));
                        egui::ScrollArea::vertical().id_salt("changed-names").max_height(300.0).show_rows(ui, 20.0, names.len(), |ui, rows| {
                            for (old, new) in &names[rows] {
                                let line = format!("{old}  →  {new}");
                                ui.add(egui::Label::new(RichText::new(&line).monospace()).selectable(true).truncate()).on_hover_text(line);
                            }
                        }).anchor(ui, "dialog.changes");
                        if ui.add(crate::buttons::Button::new(crate::icons::COPY, tr("Copy the list")).anchor("dialog.copy_list")).clicked() {
                            let list: Vec<String> = names.iter().map(|(old, new)| format!("{folder}/{old}\t{folder}/{new}")).collect();
                            ui.ctx().copy_text(list.join("\n"));
                        }
                    }
                    Dialog::Hash {
                        path,
                        algorithm,
                        result,
                    } => {
                        ui.label(format!("{} of {path}:", algorithm.label()));
                        match &*lock(result) {
                            None => {
                                ui.horizontal(|ui| {
                                    busy(ui);
                                    ui.label(tr("Calculating..."));
                                });
                            }
                            Some(Ok(hex)) => {
                                let mut shown = hex.as_str();
                                crate::automation::field(ui.add(
                                    egui::TextEdit::singleline(&mut shown)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(f32::INFINITY),
                                ), "dialog.hash");
                                if ui.add(crate::buttons::Button::new(crate::icons::COPY, tr("Copy")).anchor("dialog.copy")).clicked() {
                                    ui.ctx().copy_text(hex.clone());
                                }
                            }
                            Some(Err(e)) => {
                                crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e.as_str())));
                            }
                        }
                    }
                    Dialog::MoveTo {
                        from,
                        folder,
                        error,
                    } => {
                        crate::dialogs::description(ui, tr!("Move {from}", from));
                        let r = crate::dialogs::field(ui, tr("Destination folder"), |ui, label| crate::automation::field(ui.text_edit_singleline(folder).labelled_by(label), "dialog.folder"));
                        has_footer = true;
                        let (commit, cancel) = crate::dialogs::confirm(ui, crate::dialogs::primary(ui, crate::icons::ARROWS, tr("Move")), true);
                        close |= cancel.clicked();
                        let go = commit.clicked()
                            || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if go {
                            match audit::observe(move_destination(from, folder), "sftp", "dialog_ui", file!(), line!()) {
                                Err(e) => *error = Some(e),
                                Ok(to_path) => {
                                    let from_path = from.clone();
                                    action = Some(Box::new(move |tab: &mut SftpTab| {
                                        tab.panes[1].selected = None;
                                        tab.core_remote_op(Command::SftpRename {
                                            profile: tab.profile_name.clone(),
                                            from_path,
                                            to_path,
                                        });
                                    }));
                                }
                            }
                        }
                        if let Some(e) = error {
                            crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e.as_str())));
                        }
                    }
                    Dialog::Delete(deletion) => {
                        has_footer = true;
                        match deletion.ui(ui, self.protected.then_some(self.profile_name.as_str())) {
                            Some(true) => delete = true,
                            Some(false) => close = true,
                            None => {}
                        }
                    }
                    Dialog::Properties { row, target } => properties_grid(ui, row, lock(target).as_deref()),
                    Dialog::NewFolder { side, name } | Dialog::NewFile { side, name } => {
                        let folder = title == tr("Create folder");
                        let r = crate::dialogs::field(ui, if folder { tr("Folder name:") } else { tr("File name:") }, |ui, label| {
                            crate::automation::field(ui.text_edit_singleline(name).labelled_by(label), "dialog.name")
                        });
                        has_footer = true;
                        let (commit, cancel) = crate::dialogs::confirm(ui, crate::dialogs::primary(ui, crate::icons::PLUS, tr("Create")), true);
                        close |= cancel.clicked();
                        let go = commit.clicked()
                            || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if go {
                            match audit::observe(valid_name(name), "sftp", "dialog_ui", file!(), line!()) {
                                Err(e) => {
                                    crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e)));
                                }
                                Ok(n) => {
                                    let (side, n) = (*side, n.to_string());
                                    action = Some(Box::new(move |tab: &mut SftpTab| match side {
                                        Side::Remote => {
                                            let path = join_remote(&tab.folder_of(Side::Remote), &n);
                                            tab.remote_change(vec![path.clone()], move |c| async move {
                                                let done = if folder { c.create_dir(&path).await } else { c.create_file(&path).await };
                                                audit::observe(done.map_err(|e| e.to_string()), "sftp", "dialog_ui", file!(), line!())
                                            });
                                        }
                                        Side::Local => {
                                            let p = tab.local_dir.join(&n);
                                            tab.local_change(move || {
                                                let done = if folder { std::fs::create_dir(&p) } else { std::fs::File::create_new(&p).map(|_| ()) };
                                                audit::observe(done, "sftp", "dialog_ui", file!(), line!()).map_err(|e| format!("{}: {e}", p.display()))
                                            });
                                        }
                                    }));
                                }
                            }
                        }
                    }
                }
                if !has_footer {
                    crate::dialogs::footer(ui, |ui| {
                        if ui.add(crate::dialogs::secondary(dismiss).anchor("dialog.dismiss")).clicked() { close = true; }
                    });
                }
            });
        if close || dialog_response.should_close() {
            self.dialog = None;
        } else if delete {
            if let Some(Dialog::Delete(deletion)) = self.dialog.take() { self.delete_now(&deletion); }
        } else if let Some(a) = action {
            self.dialog = None;
            a(self);
        }
    }
}

pub(super) fn name_stem_chars(name: &str) -> usize {
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].chars().count(),
        _ => name.chars().count(),
    }
}




pub(super) fn mode_string(mode: u32) -> String {
    let bit = |m: u32, c: char| if mode & m != 0 { c } else { '-' };
    let special = |x: u32, s: u32, lower: char, upper: char| match (mode & x != 0, mode & s != 0) {
        (true, true) => lower,
        (false, true) => upper,
        (true, false) => 'x',
        (false, false) => '-',
    };
    [
        bit(0o400, 'r'),
        bit(0o200, 'w'),
        special(0o100, 0o4000, 's', 'S'),
        bit(0o040, 'r'),
        bit(0o020, 'w'),
        special(0o010, 0o2000, 's', 'S'),
        bit(0o004, 'r'),
        bit(0o002, 'w'),
        special(0o001, 0o1000, 't', 'T'),
    ]
    .into_iter()
    .collect()
}


fn owner_label(name: Option<&String>, id: Option<u32>, what: &str) -> String {
    match (name, id) {
        (Some(n), _) => n.clone(),
        (None, Some(id)) => format!("{what} {id}"),
        (None, None) => "—".into(),
    }
}


fn properties_grid(ui: &mut Ui, row: &Row, target: Option<&str>) {
    let stat = row.stat.as_ref();
    egui::Grid::new("sftp-properties")
        .num_columns(2)
        .spacing([16.0, 6.0])
        .show(ui, |ui| {
            ui.label(tr("Path:"));
            ui.vertical(|ui| {
                ui.set_max_width(330.0);
                ui.add(egui::Label::new(&row.path).wrap());
            });
            ui.end_row();
            ui.label(tr("Type:"));
            ui.label(match stat.map(|s| s.kind) {
                Some(EntryKind::Symlink) => tr("Symbolic link").to_string(),
                Some(EntryKind::Other) => tr("Special file").to_string(),
                _ => type_label(&row.name, row.is_dir),
            });
            ui.end_row();
            if let Some(target) = target {
                ui.label(tr("Points to:"));
                ui.vertical(|ui| {
                    ui.set_max_width(330.0);
                    ui.add(egui::Label::new(target).wrap());
                });
                ui.end_row();
            }
            if row.is_dir {
                ui.label(tr("Items:"));
                ui.label("—")
                    .on_hover_text(tr("The folder listing does not count a folder's items."));
            } else {
                ui.label(tr("Size:"));
                ui.label(tr!("{} bytes ({})", group_digits(row.size), crate::widgets::human_size(row.size)));
            }
            ui.end_row();
            ui.label(tr("Permissions:"));
            match stat.and_then(|s| s.permissions) {
                Some(p) => ui.label(format!("{} ({p:04o})", mode_string(p))),
                None => ui
                    .label("—")
                    .on_hover_text(tr("The server did not report permissions.")),
            };
            ui.end_row();
            let ids_only = tr("SFTP v3 servers send numeric ids; names come with v4 and later.");
            ui.label(tr("Owner:"));
            let owner = ui.label(owner_label(
                stat.and_then(|s| s.owner.as_ref()),
                stat.and_then(|s| s.uid),
                "uid",
            ));
            if stat.is_some_and(|s| s.owner.is_none() && s.uid.is_some()) {
                owner.on_hover_text(ids_only);
            }
            ui.end_row();
            ui.label(tr("Group:"));
            let group = ui.label(owner_label(
                stat.and_then(|s| s.group.as_ref()),
                stat.and_then(|s| s.gid),
                "gid",
            ));
            if stat.is_some_and(|s| s.group.is_none() && s.gid.is_some()) {
                group.on_hover_text(ids_only);
            }
            ui.end_row();
            ui.label(tr("Modified:"));
            match row
                .modified
                .and_then(|s| chrono::DateTime::from_timestamp(s as i64, 0))
            {
                Some(d) => {
                    let nanos = stat.and_then(|s| s.modified_nanos);
                    let epoch = match nanos {
                        Some(n) => format!("{}.{n:09}", d.timestamp()),
                        None => d.timestamp().to_string(),
                    };
                    ui.label(
                        d.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M:%S (UTC%:z)")
                            .to_string(),
                    )
                    .on_hover_text(tr!("{epoch} seconds since the Unix epoch", epoch));
                }
                None => {
                    ui.label("—");
                }
            }
            ui.end_row();
        });
}




fn smb_full_uri(share: &str, path: &str) -> Option<String> {
    let mut uri = reqwest::Url::parse(share).ok()?;
    if uri.scheme() != "smb" { return None; }
    {
        let mut segments = uri.path_segments_mut().ok()?;
        segments.pop_if_empty().extend(path.trim_start_matches('/').split('/').filter(|part| !part.is_empty()));
    }
    Some(uri.to_string())
}

#[cfg(test)]
mod smb_path_tests {
    use super::smb_full_uri;

    #[test]
    fn full_path_escapes_each_file_component() {
        assert_eq!(smb_full_uri("smb://host/share%20name", "/dir/a #%.txt").as_deref(),
            Some("smb://host/share%20name/dir/a%20%23%25.txt"));
    }
}

fn creation_menu(ui: &mut Ui, ready: bool) -> Option<&'static str> {
    let mut chosen = None;
    for (icon, label, action) in [
        (crate::icons::FOLDER_PLUS, tr("Create folder"), "new_folder"),
        (crate::icons::FILE_PLUS, tr("Create file"), "new_file"),
    ] {
        if crate::automation::named(ui.add_enabled(ready, crate::buttons::Button::new(icon, label)), &format!("context.{action}")).clicked() {
            chosen = Some(action);
        }
    }
    if chosen.is_some() { ui.close(); }
    chosen
}

fn folder_context_menu(ui: &mut Ui, side: Side, ready: bool, paste: bool, permissions: bool, ssh: bool) -> Option<&'static str> {
    let mut chosen = creation_menu(ui, ready);
    if crate::automation::named(ui.add_enabled(ready, crate::buttons::Button::new(crate::icons::CHECK, tr("Select all"))), "context.select_all")
        .on_hover_text(tr("Or click with Ctrl or Shift to choose several.")).clicked() { chosen = Some("select_all"); }
    if crate::automation::named(ui.add_enabled(ready, crate::buttons::Button::new(crate::icons::LINK, tr("Create link…"))), "context.link").clicked() {
        chosen = Some("create_link");
    }
    ui.separator();
    if crate::automation::named(ui.add_enabled(ready && paste, crate::buttons::Button::new(crate::icons::PASTE, tr("Paste"))), "context.paste")
        .on_disabled_hover_text(tr("Copy or cut an item from this pane first; transfer between panes uses Upload/Download.")).clicked() { chosen = Some("paste"); }
    if crate::automation::named(ui.add_enabled(ready, crate::buttons::Button::new(crate::icons::ROTATE, tr("Refresh"))), "context.refresh").clicked() { chosen = Some("refresh"); }
    match side {
        Side::Remote if ssh => {
            if crate::automation::named(ui.add_enabled(ready, crate::buttons::Button::new(crate::icons::TERMINAL, tr("Open terminal here"))), "context.terminal").clicked() { chosen = Some("terminal"); }
            if cfg!(windows) && crate::automation::named(ui.add_enabled(ready, crate::buttons::Button::new(crate::icons::HARD_DRIVE, tr("Connect as a Windows drive"))), "context.drive")
                .on_hover_text(tr("This folder appears in Explorer as a drive while the server is connected.")).clicked() { chosen = Some("drive"); }
        }
        Side::Local => {
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Open folder in file manager"))), "context.explorer").clicked() { chosen = Some("open_folder"); }
        }
        _ => {}
    }
    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::COPY, tr("Copy folder path"))), "context.copy_path").clicked() { chosen = Some("copy_path"); }
    ui.separator();
    if crate::automation::named(ui.add_enabled(permissions, crate::buttons::Button::new(crate::icons::SHIELD, tr("Folder permissions…"))), "context.permissions")
        .on_disabled_hover_text(tr("Unix permissions require SFTP or a local Unix filesystem.")).clicked() { chosen = Some("permissions"); }
    if crate::automation::named(ui.add_enabled(ready, crate::buttons::Button::new(crate::icons::GEAR, tr("Current folder properties"))), "context.properties").clicked() { chosen = Some("properties"); }
    if chosen.is_some() { ui.close(); }
    chosen
}

fn context_action(ui: &mut Ui, icon: &str, label: &str, enabled: bool, action: &'static str, chosen: &mut Option<&'static str>) {
    if ui.add_enabled(enabled, crate::buttons::Button::new(icon, label).anchor(format!("context.{action}")))
        .on_disabled_hover_text(tr("Unavailable for this item or connection.")).clicked() { *chosen = Some(action); }
}

fn transfer_options(ui: &mut Ui, local: bool, paused: &mut bool, if_exists: &mut IfExists) {
    crate::buttons::Button::new(crate::icons::SLIDERS, tr("Transfer options")).anchor("menu.transfer_options.transfer_options").menu(ui, |ui| {
        if crate::automation::named(crate::widgets::menu_checkbox(ui, paused, if local { tr("Enqueue new uploads paused") } else { tr("Enqueue new downloads paused") }), "context.enqueue_paused").changed() { ui.close(); }
        let label = if local { tr("If the uploaded file already exists").into() } else { tr!("New downloads: {}", if_exists.label()) };
        crate::buttons::Button::new(crate::icons::FILE_SHIELD, label).anchor("context.policy").menu(ui, |ui| {
            for rule in IfExists::ALL {
                if crate::automation::named(ui.add(crate::buttons::Button::selectable(*if_exists == rule, rule.icon(), rule.label())), &format!("context.policy.{}", rule.anchor())).clicked() {
                    *if_exists = rule; ui.close();
                }
            }
        });
    });
}

fn remote_context_menu(ui: &mut Ui, r: &Row, between: Option<&super::pair::Toward>, end: Option<&mut Option<(Row, usize)>>, versions: bool, connected: bool, smb: bool, folders: bool, permissions: bool, ssh: bool, paste: bool, paused: &mut bool, if_exists: &mut IfExists) -> Option<&'static str> {
    use crate::icons as i;
    let mut chosen = None;
    let file = !r.is_dir;
    context_action(ui, i::FOLDER_OPEN, tr("Open"), connected, "open", &mut chosen);
    context_action(ui, i::PEN_TO_SQUARE, tr("Edit"), file && connected, "edit", &mut chosen);
    if versions { context_action(ui, i::CLOCK, tr("Earlier versions..."), true, "versions", &mut chosen); }
    crate::buttons::Button::new(i::EXTERNAL, tr("Applications")).anchor("menu.remote_context_menu.applications").menu(ui, |ui| {
        context_action(ui, i::FOLDER_OPEN, tr("Open with..."), file && connected, "open_with", &mut chosen);
        context_action(ui, i::PEN_TO_SQUARE, tr("Edit with..."), file && connected, "edit_with", &mut chosen);
    });
    context_action(ui, i::TERMINAL, tr("Open terminal here"), connected && ssh, "open_terminal_here", &mut chosen);
    if cfg!(windows) && r.is_dir && ssh { context_action(ui, i::HARD_DRIVE, tr("Connect as a Windows drive"), connected, "drive", &mut chosen); }
    ui.separator();
    match between {
        Some(other) => context_action(ui, i::COPY, &other.verb(), other.ready && connected, "download", &mut chosen),
        None => context_action(ui, i::DOWNLOAD, tr("Download"), (file || smb || folders) && connected, "download", &mut chosen),
    }
    if let Some(end) = end {
        if let Some(index) = SftpTab::end_menu(ui, r.size) { *end = Some((r.clone(), index)); ui.close(); }
    }
    transfer_options(ui, false, paused, if_exists);
    ui.separator();
    context_action(ui, i::PEN_TO_SQUARE, tr("Rename"), connected, "rename", &mut chosen);
    context_action(ui, i::ARROWS, tr("Move to..."), connected, "move", &mut chosen);
    context_action(ui, i::TRASH, tr("Delete"), connected, "erase", &mut chosen);
    ui.separator();
    context_action(ui, i::CUT, tr("Cut"), connected, "cut", &mut chosen);
    context_action(ui, i::COPY, tr("Copy"), (file || between.is_some()) && connected, "copy", &mut chosen);
    context_action(ui, i::PASTE, tr("Paste"), paste && connected, "paste", &mut chosen);
    context_action(ui, i::COPY, tr("Copy full path"), true, "copy_path", &mut chosen);
    context_action(ui, i::COPY, tr("Copy file content"), file && connected, "copy_content", &mut chosen);
    context_action(ui, i::ROTATE, tr("Convert to Linux line endings"), file && connected, "line_endings", &mut chosen);
    ui.separator();
    crate::buttons::Button::new(i::PLUS, tr("Create")).anchor("menu.remote_context_menu.create").menu(ui, |ui| {
        chosen = creation_menu(ui, connected).or(chosen);
        context_action(ui, i::LINK, tr("Create link..."), connected, "create_link", &mut chosen);
    });
    crate::buttons::Button::new(i::MORE, tr("Tools")).anchor("context.tools").menu(ui, |ui| {
        ui.add_enabled_ui(file && connected, |ui| {
            crate::buttons::Button::new(i::CODE, tr("Calculate hashes")).anchor("menu.remote_context_menu.calculate_hashes").menu(ui, |ui| {
                for (algorithm, action) in SftpHashAlgorithm::ALL.into_iter().zip(HASH_ACTIONS) {
                    context_action(ui, i::SHIELD, algorithm.label(), true, action, &mut chosen);
                }
            });
        });
        context_action(ui, i::ARROWS, tr("Mirror to local..."), r.is_dir && connected && between.is_none(), "mirror", &mut chosen);
        context_action(ui, i::ROTATE, tr("Refresh"), connected, "refresh", &mut chosen);
        context_action(ui, i::GEAR, tr("Current folder properties"), connected, "current_folder_properties", &mut chosen);
    });
    context_action(ui, i::SHIELD, tr("Permissions…"), connected && permissions && r.stat.as_ref().is_none_or(|s| s.kind != EntryKind::Symlink), "permissions", &mut chosen);
    context_action(ui, i::GEAR, tr("Properties"), connected, "properties", &mut chosen);
    if chosen.is_some() { ui.close(); }
    chosen
}

/// What can be done with several chosen rows at once.
fn several_context_menu(ui: &mut Ui, side: Side, count: usize, between: Option<&super::pair::Toward>, connected: bool, permissions: bool, paused: &mut bool, if_exists: &mut IfExists) -> Option<&'static str> {
    use crate::icons as i;
    let (local, mut chosen) = (side == Side::Local, None);
    let here = local || connected;
    ui.weak(tr!("{number} item" | "{number} items" % count, number = count));
    if local { context_action(ui, i::UPLOAD, tr("Upload"), connected, "upload", &mut chosen); }
    else if let Some(other) = between { context_action(ui, i::COPY, &other.verb(), other.ready && connected, "download", &mut chosen); }
    else { context_action(ui, i::DOWNLOAD, tr("Download"), connected, "download", &mut chosen); }
    transfer_options(ui, local, paused, if_exists);
    ui.separator();
    context_action(ui, i::CUT, tr("Cut"), here, "cut", &mut chosen);
    context_action(ui, i::COPY, tr("Copy"), here, "copy", &mut chosen);
    context_action(ui, i::TRASH, tr("Delete"), here, "erase", &mut chosen);
    if permissions { context_action(ui, i::SHIELD, tr("Permissions…"), here, "permissions", &mut chosen); }
    if chosen.is_some() { ui.close(); }
    chosen
}

fn local_context_menu(ui: &mut Ui, r: &Row, connected: bool, folders: bool, paste: bool, paused: &mut bool, if_exists: &mut IfExists) -> Option<&'static str> {
    use crate::icons as i;
    let file = !r.is_dir;
    let mut chosen = None;
    context_action(ui, i::FOLDER_OPEN, tr("Open"), true, "open", &mut chosen);
    context_action(ui, i::FOLDER_OPEN, tr("Open with..."), file, "open_with", &mut chosen);
    ui.separator();
    context_action(ui, i::UPLOAD, tr("Upload"), (file || folders) && connected, "upload", &mut chosen);
    transfer_options(ui, true, paused, if_exists);
    ui.separator();
    context_action(ui, i::PEN_TO_SQUARE, tr("Rename"), true, "rename", &mut chosen);
    context_action(ui, i::TRASH, tr("Delete"), true, "erase", &mut chosen);
    ui.separator();
    context_action(ui, i::CUT, tr("Cut"), true, "cut", &mut chosen);
    context_action(ui, i::COPY, tr("Copy"), file, "copy", &mut chosen);
    context_action(ui, i::PASTE, tr("Paste"), paste, "paste", &mut chosen);
    context_action(ui, i::COPY, tr("Copy full path"), true, "copy_path", &mut chosen);
    context_action(ui, i::COPY, tr("Copy file content"), file, "local_copy_content", &mut chosen);
    ui.separator();
    crate::buttons::Button::new(i::PLUS, tr("Create")).anchor("menu.local_context_menu.create").menu(ui, |ui| {
        chosen = creation_menu(ui, true).or(chosen);
        context_action(ui, i::LINK, tr("Create link..."), true, "create_link", &mut chosen);
    });
    crate::buttons::Button::new(i::MORE, tr("Tools")).anchor("context.tools").menu(ui, |ui| {
        context_action(ui, i::ARROWS, tr("Mirror to remote..."), r.is_dir && connected, "mirror", &mut chosen);
        context_action(ui, i::FOLDER_OPEN, tr("Open folder in file manager"), true, "open_folder", &mut chosen);
        context_action(ui, i::ROTATE, tr("Refresh"), true, "refresh", &mut chosen);
        context_action(ui, i::GEAR, tr("Current folder properties"), true, "current_folder_properties", &mut chosen);
    });
    if cfg!(unix) {
        context_action(ui, i::SHIELD, tr("Permissions…"), true, "permissions", &mut chosen);
    }
    context_action(ui, i::GEAR, tr("Properties"), true, "properties", &mut chosen);
    if chosen.is_some() { ui.close(); }
    chosen
}

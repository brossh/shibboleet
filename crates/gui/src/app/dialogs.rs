use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;

impl BrosshApp {
    pub(super) fn serial_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.serial_dialog.as_mut() else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut result: Option<(String, String)> = None;
        crate::dialogs::Dialog::new(tr("Open serial port"))
            .open(&mut open)
            
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                let mut notes = Vec::new();
                ui.input_mut(|input| {
                    let mut keep = Vec::with_capacity(input.events.len());
                    for event in std::mem::take(&mut input.events) {
                        match event {
                            egui::Event::Paste(text) => match split_serial_paste(&text) {
                                Some(note) => notes.push(note),
                                None => keep.push(egui::Event::Paste(text)),
                            },
                            other => keep.push(other),
                        }
                    }
                    input.events = keep;
                });
                for (device, config) in notes {
                    if dialog.path.trim().is_empty() {
                        dialog.path = device;
                    }
                    if matches!(dialog.config.trim(), "" | SERIAL_DEFAULT_CONFIG) {
                        dialog.config = config;
                    }
                }
                crate::dialogs::field(ui, tr("Port"), |ui, label| {
                    crate::automation::field(ui.add(egui::TextEdit::singleline(&mut dialog.path)
                        .hint_text(if cfg!(windows) { "COM3" } else { "/dev/ttyUSB0" })
                        .desired_width(ui.available_width() - 96.0)), "dialog.serial_dialog_ui.path")
                        .labelled_by(label);
                    crate::buttons::Button::new(crate::icons::PLUG, tr("Devices")).anchor("menu.serial_dialog_ui.devices").menu(ui, |ui| match brossh_serial::available_ports() {
                        Ok(ports) if ports.is_empty() => { ui.weak(tr("No serial devices found")); }
                        Ok(ports) => for port in ports {
                            if crate::automation::named(ui.button(&port.port_name), &format!("serial.port.{:x}", crate::automation::key(&port.port_name))).clicked() { dialog.path = port.port_name; ui.close(); }
                        },
                        Err(error) => { ui.weak(crate::i18n::shown(error.to_string())); }
                    });
                });
                crate::dialogs::field(ui, tr("Settings"), |ui, label| {
                    crate::automation::field(ui.add(egui::TextEdit::singleline(&mut dialog.config).hint_text("9600,8,N,1,none")), "dialog.serial_dialog_ui.config").labelled_by(label)
                        .on_hover_text(tr("baud,data-bits,parity,stop-bits,flow. Missing fields default to 8,N,1,none. A pasted screen, minicom, picocom or plink command fills both fields."))
                });
                crate::dialogs::footer(ui, |ui| {
                    if crate::automation::named(ui.add_enabled(!dialog.path.trim().is_empty(), crate::dialogs::primary(ui, crate::icons::SIGN_IN, tr("Connect"))), "dialog.serial_dialog_ui.connect")
                        .on_disabled_hover_text(tr("Choose or enter a port first.")).clicked() {
                        result = Some((dialog.path.trim().to_owned(), complete_serial_config(&dialog.config)));
                    }
                    if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "dialog.serial_dialog_ui.cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if !open || cancel || result.is_some() {
            self.serial_dialog = None;
        }
        if let Some((path, config)) = result {
            self.open_serial(ctx, "", &path, &config);
        }
    }

    pub(super) fn webdav_dialog_ui(&mut self, ctx: &egui::Context) {
        use crate::remote_dialog::Answer;
        let Some(dialog) = self.webdav_dialog.as_mut() else { return; };
        let answer = dialog.show(ctx, &self.core);
        if !matches!(answer, Answer::Waiting) { self.webdav_dialog = None; }
        if let Answer::Open(place) = answer { self.open_place(ctx, place); }
    }

    pub(super) fn open_place(&mut self, ctx: &egui::Context, place: crate::remote_fs::Place) {
        let (rt, title) = (self.core.runtime().clone(), place.title.clone());
        let tab = SftpTab::open_network(self.core.clone(), &rt, ctx.clone(), place, self.channel_log("Remote filesystem"));
        self.open_window(ctx, title, SessionView::Sftp(Box::new(tab)));
    }

    /// One saved server without SSH in the list of profiles.
    pub(super) fn saved_server_row(&mut self, ui: &mut Ui, server: &crate::core::saved_servers::ServerLine, connected: bool, height: f32) {
        use crate::buttons::Button;
        let button = Button::new(if connected { crate::icons::PLUG_CIRCLE_CHECK } else { crate::icons::HARD_DRIVE }, server.name.as_str())
            .shortcut_text(crate::sftp_ui::short(&server.account, 24)).hint(tr!("{} · {}\nClick to open its files.", server.name, server.account));
        let row = crate::automation::named(ui.add_sized([ui.available_width(), height], button), &format!("saved_server.{:x}", crate::automation::key(&server.name)));
        crate::automation::value(&row, &server.name);
        // The second half of a double click would open it once more.
        if row.clicked() && !row.double_clicked() { self.open_saved_server(ui.ctx(), server); }
        row.context_menu(|ui| {
            if crate::automation::named(ui.add(Button::new(crate::icons::FOLDER_OPEN, tr("Open files"))), "saved_server.open").clicked() { self.open_saved_server(ui.ctx(), server); ui.close(); }
            if crate::automation::named(ui.add(Button::new(crate::icons::PEN_TO_SQUARE, tr("Edit server…"))), "saved_server.edit").clicked() {
                match self.core.saved_server(&server.id) {
                    Ok(saved) => self.webdav_dialog = Some(crate::remote_dialog::RemoteDialog::edit(saved)),
                    Err(error) => self.log(LogLevel::Error, format!("{}: {error}", server.name)),
                }
                ui.close();
            }
            ui.separator();
            if crate::automation::named(ui.add(Button::new(crate::icons::TRASH, tr("Delete server…"))), "saved_server.delete").clicked() { self.saved_server_delete = Some(server.clone()); ui.close(); }
        });
    }

    fn open_saved_server(&mut self, ctx: &egui::Context, server: &crate::core::saved_servers::ServerLine) {
        match self.core.saved_place(&server.id) {
            Ok(place) => self.open_place(ctx, place),
            Err(error) => self.log(LogLevel::Error, format!("{}: {error}", server.name)),
        }
    }

    pub(super) fn saved_server_delete_ui(&mut self, ctx: &egui::Context) {
        let Some(server) = self.saved_server_delete.clone() else { return; };
        let (mut confirm, mut cancel) = (false, false);
        let dialog = crate::dialogs::Dialog::new(tr("Delete this server?")).id(egui::Id::unique("saved-server-delete")).modal().show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(tr("Its address and password are removed from the vault. The files on the server stay. This cannot be undone."));
            ui.strong(&server.name);
            crate::dialogs::footer(ui, |ui| {
                confirm = crate::automation::named(ui.add(crate::dialogs::danger(ui, crate::icons::TRASH, tr("Delete"))), "dialog.saved_server_delete_ui.delete").clicked();
                cancel = crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "dialog.saved_server_delete_ui.cancel").clicked();
            });
        });
        if confirm {
            match self.core.delete_saved_server(&server.id) {
                Ok(()) => self.log(LogLevel::Info, format!("Deleted the saved server '{}'.", server.name)),
                Err(error) => self.log(LogLevel::Error, format!("{}: {error}", server.name)),
            }
            self.reload_profiles();
        }
        if confirm || cancel || dialog.should_close() { self.saved_server_delete = None; }
    }

    pub(super) fn telnet_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.telnet_dialog.as_mut() else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut result: Option<(String, u16)> = None;
        crate::dialogs::Dialog::new(tr("Open Telnet session"))
            .open(&mut open)
            
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                let mut notes = Vec::new();
                ui.input_mut(|input| {
                    let mut keep = Vec::with_capacity(input.events.len());
                    for event in std::mem::take(&mut input.events) {
                        match event {
                            egui::Event::Paste(text) => {
                                let parsed = vault_core::paste_parser::parse_connection(&text);
                                if matches!(parsed.scheme, None | Some(vault_core::paste_parser::Scheme::Telnet))
                                    && (parsed.host.is_some() || parsed.port.is_some())
                                {
                                    notes.push((text, parsed));
                                } else {
                                    keep.push(egui::Event::Paste(text));
                                }
                            }
                            other => keep.push(other),
                        }
                    }
                    input.events = keep;
                });
                for (text, parsed) in notes {
                    if dialog.host.trim().is_empty() {
                        if let Some(host) = parsed.host {
                            dialog.host = host;
                        }
                    }
                    if let Some(port) = parsed.port {
                        let port = port.to_string();
                        let default = dialog.port.trim() == "23" && text.contains(&port);
                        if dialog.port.trim().is_empty() || default {
                            dialog.port = port;
                        }
                    }
                }
                crate::dialogs::field(ui, tr("Host"), |ui, label| crate::automation::field(ui.text_edit_singleline(&mut dialog.host), "dialog.telnet_dialog_ui.host").labelled_by(label));
                crate::dialogs::field(ui, tr("Port"), |ui, label| crate::automation::field(ui.text_edit_singleline(&mut dialog.port), "dialog.telnet_dialog_ui.port").labelled_by(label));
                crate::dialogs::footer(ui, |ui| {
                    let port = dialog.port.trim().parse::<u16>().ok().filter(|port| *port > 0);
                    let ready = !dialog.host.trim().is_empty() && port.is_some();
                    if crate::automation::named(ui.add_enabled(ready, crate::dialogs::primary(ui, crate::icons::SIGN_IN, tr("Connect"))), "dialog.telnet_dialog_ui.connect")
                        .on_disabled_hover_text(tr("Enter a host and a port from 1 to 65535.")).clicked() {
                        result = port.map(|port| (dialog.host.trim().to_owned(), port));
                    }
                    if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "dialog.telnet_dialog_ui.cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if !open || cancel || result.is_some() {
            self.telnet_dialog = None;
        }
        if let Some((host, port)) = result {
            self.open_telnet(ctx, "", &host, port);
        }
    }

    pub(super) fn profile_dialog(&mut self, ctx: &egui::Context, t: &Tokens) {
        use crate::profile_ui::FileDialogResult;
        let Some(dialog) = &mut self.profile_dialog else {
            return;
        };
        match dialog {
            ProfileDialog::Bundles {
                import,
                export,
                export_names,
            } => {
                let mut close = false;
                let mut imported = false;
                let dialog = crate::dialogs::Dialog::new(tr("Profile bundles")).id(egui::Id::unique("profile-bundles")).modal().show(ctx, |ui| {
                    crate::dialogs::form_width(ui);

                    ui.label(tr("All profiles and their settings, without passwords or private keys. Imported names must be new; a conflict leaves the vault unchanged."));
                    egui::ScrollArea::vertical().id_salt("bundle-fields")
                        .max_height((ctx.content_rect().height() - 190.0).max(100.0))
                        .show(ui, |ui| {
                    ui.push_id("import", |ui| {
                        if let Some(path) = import.ui(ui, t, "import", crate::file_pick::PickKind::Open, tr("Import"), tr("Import profile bundle"), BUNDLE_FILTER, "") {
                            match audit::observe(self.core.import_profile_bundle(&path), "profile", "profile_dialog", file!(), line!()) {
                                Ok(n) => { import.message = Some((tr!("Imported {n} profiles. Choose their credentials before login.", n), false)); imported = true; }
                                Err(e) => import.message = Some((e, true)),
                            }
                            ctx.request_repaint();
                        }
                    });
                    ui.separator();
                    ui.push_id("export", |ui| {
                        let label = if export_names.is_some() { tr("Export selected") } else { tr("Export all") };
                        let description = if export_names.is_some() { tr("Export selected saved profiles") } else { tr("Export all saved profiles") };
                        if let Some(path) = export.ui(ui, t, "export", crate::file_pick::PickKind::Save, label, description, BUNDLE_FILTER, "profiles.json") {
                            let result = match export_names.as_deref() {
                                Some(names) => self.core.export_profile_bundle_selected(&path, names),
                                None => self.core.export_profile_bundle(&path),
                            };
                            export.message = Some(match audit::observe(result, "profile", "profile_dialog", file!(), line!()) {
                                Ok(()) => (tr!("Exported profile bundle to {}.", path.display()), false),
                                Err(e) => (e, true),
                            });
                            ctx.request_repaint();
                        }
                    });
                    }).anchor(ui, "profile_bundle.body");
                    crate::dialogs::footer(ui, |ui| { close = crate::automation::named(ui.add(crate::dialogs::secondary(tr("Close"))), "dialog.profile_dialog.close").clicked(); });
                });
                close |= dialog.should_close();
                if imported {
                    self.reload_profiles();
                }
                if close {
                    self.profile_dialog = None;
                }
            }
            ProfileDialog::SaveAs(draft) => {
                let result = crate::profile_ui::save_as(ctx, t, draft);
                match result {
                    FileDialogResult::Cancel => self.profile_dialog = None,
                    FileDialogResult::Open => {}
                    FileDialogResult::Submit => {
                        let path = draft.submit.take().unwrap_or_default();
                        let password = std::mem::take(&mut draft.password);
                        draft.confirm.clear();
                        
                        
                        let exported = self.commit_form().and_then(|name| {
                            self.core.export_profile_file(
                                &name,
                                std::path::Path::new(&path),
                                &password,
                            )
                        });
                        match audit::observe(
                            exported,
                            "profile",
                            "profile_dialog",
                            file!(),
                            line!(),
                        ) {
                            Ok(report) => {
                                self.log(
                                    LogLevel::Info,
                                    format!(
                                        "Saving profile to {path}.\nProfile saved successfully. {}",
                                        report.lines().join(" · ")
                                    ),
                                );
                                self.link_profile_file(&report.profile, &path);
                                self.profile_dialog = None;
                            }
                            Err(e) => {
                                if let Some(ProfileDialog::SaveAs(draft)) =
                                    self.profile_dialog.as_mut()
                                {
                                    draft.error = Some(e);
                                }
                            }
                        }
                    }
                }
            }
            ProfileDialog::Load(draft) => {
                if draft.report.is_some() {
                    let mut import = false;
                    let mut cancel = false;
                    let dialog = crate::dialogs::Dialog::new(tr("Import this profile?")).id(egui::Id::unique("import-profile-file")).modal()
                        
                        .show(ctx, |ui| {
                            crate::dialogs::form_width(ui);

                            for line in draft.report.as_ref().map(|r| r.lines()).unwrap_or_default()
                            {
                                ui.label(RichText::new(line).color(t.text_dim));
                            }
                            ui.horizontal(|ui| {
                                let label = ui.label(tr("Import as"));
                                crate::automation::field(ui.text_edit_singleline(&mut draft.import_name), "dialog.profile_dialog.import_name")
                                    .labelled_by(label.id);
                            });
                            if let Some(error) = &draft.error {
                                crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error)));
                            }
                            crate::dialogs::footer(ui, |ui| {
                                if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::IMPORT, tr("Import"))), "dialog.profile_dialog.import").clicked() {
                                    import = true;
                                }
                                if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "dialog.profile_dialog.cancel").clicked() {
                                    cancel = true;
                                }
                            });
                        });
                    cancel |= dialog.should_close();
                    if cancel {
                        self.pending_profile_import = None;
                        self.profile_dialog = None;
                    } else if import {
                        if let Some((path, password)) = self.pending_profile_import.clone() {
                            let rename = (draft
                                .report
                                .as_ref()
                                .is_some_and(|r| r.profile != draft.import_name.trim()))
                            .then(|| draft.import_name.trim().to_string());
                            match audit::observe(
                                self.core
                                    .import_profile_file(&path, &password, rename.as_deref()),
                                "profile",
                                "profile_dialog",
                                file!(),
                                line!(),
                            ) {
                                Ok(report) => {
                                    self.log(
                                        LogLevel::Info,
                                        format!(
                                            "Imported {} from {}.",
                                            report.profile,
                                            path.display()
                                        ),
                                    );
                                    self.link_profile_file(
                                        &report.profile,
                                        &path.display().to_string(),
                                    );
                                    self.pending_profile_import = None;
                                    self.reload_profiles();
                                    self.load_profile(&report.profile);
                                    self.profile_dialog = None;
                                }
                                Err(e) => {
                                    if let Some(ProfileDialog::Load(draft)) =
                                        self.profile_dialog.as_mut()
                                    {
                                        draft.error = Some(e);
                                    }
                                }
                            }
                        }
                    }
                    return;
                }
                let result = crate::profile_ui::load(ctx, t, draft);
                match result {
                    FileDialogResult::Cancel => self.profile_dialog = None,
                    FileDialogResult::Open => {}
                    FileDialogResult::Submit => {
                        let path = draft.submit.take().unwrap_or_default();
                        let password = std::mem::take(&mut draft.password);
                        match audit::observe(
                            crate::core::Core::inspect_profile_file(
                                std::path::Path::new(&path),
                                &password,
                            ),
                            "profile",
                            "profile_dialog",
                            file!(),
                            line!(),
                        ) {
                            Ok(report) => {
                                draft.import_name = report.profile.clone();
                                draft.report = Some(report);
                                draft.error = None;
                                self.pending_profile_import = Some((
                                    std::path::PathBuf::from(&path),
                                    zeroize::Zeroizing::new(password),
                                ));
                                
                                
                                ctx.request_repaint();
                            }
                            Err(e) => draft.error = Some(e),
                        }
                    }
                }
            }
        }
    }

    
    pub(super) fn open_preferences(&mut self, page: settings_dialogs::Page) {
        let prefs = self.app_settings_draft.get_or_insert_with(|| settings_dialogs::Preferences::new(&self.settings));
        prefs.select(page);
    }

    pub(super) fn app_settings_window(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(prefs) = &mut self.app_settings_draft else { return };
        match prefs.show(ctx, t, &self.core) {
            DialogResult::Open => {}
            DialogResult::Cancel => self.app_settings_draft = None,
            DialogResult::Apply => {
                let mut next = self.settings.clone();
                if !prefs.apply(&mut next, &self.core) { return; }
                let scanner_changed = next.network_scanner != self.settings.network_scanner;
                let snippets_changed = next.snippets != self.settings.snippets;
                if next.update_feed_url != self.settings.update_feed_url {
                    let mut state = self.update_ui.lock().unwrap_or_else(|e| e.into_inner());
                    state.info = None;
                    state.error = None;
                }
                self.settings = next.sanitized();
                self.save_settings();
                for window in &mut self.windows {
                    if snippets_changed {
                        window.for_each_terminal(|tab| tab.snippets = self.settings.snippets.clone());
                    }
                    if scanner_changed {
                        if let SessionView::Discovery(tab) = &mut window.view {
                            if !tab.is_smb_discovery() { tab.apply_preferences(&self.settings.network_scanner); }
                        }
                    }
                }
                self.app_settings_draft = None;
            }
        }
    }

    pub(super) fn popups_ui(&mut self, ctx: &egui::Context, t: &Tokens) {
        let life = Duration::from_secs_f32(self.settings.popups.duration.seconds());
        self.popups.retain(|p| p.shown.elapsed() < life);
        if self.popups.is_empty() {
            return;
        }
        let mut dismiss = None;
        let mut close = None;
        egui::Area::new(egui::Id::unique("warning-popups"))
            
            .anchor(egui::Align2::RIGHT_BOTTOM, [-4.0, -52.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                for (i, p) in self.popups.iter().enumerate() {
                    let r = crate::dialogs::frame(ctx)
                        .show(ui, |ui| {
                            ui.set_width(300.0);
                            ui.horizontal(|ui| {
                                severity_icon(ui, t, p.level);
                                ui.label(
                                    RichText::new(match p.level {
                                        LogLevel::Info => tr("Information"),
                                        LogLevel::Warning => tr("Warning"),
                                        LogLevel::Error => tr("Error"),
                                    })
                                        .font(theme::semibold(12.0))
                                        .color(t.text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    
                                    if crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::XMARK, tr("Close notification"))), &format!("notification.{:x}.close", crate::automation::key((p.level as u8, p.shown)))).clicked() {
                                        close = Some(i);
                                    }
                                });
                            });
                            let text = ui.add(
                                egui::Label::new(RichText::new(p.text.as_str()).color(t.text))
                                    .wrap(),
                            );
                            crate::automation::text(&text, &format!("notification.{:x}.text", crate::automation::key((p.level as u8, p.shown))));
                        })
                        .response
                        .interact(Sense::click());
                    crate::classic::bevel(ui, r.rect, false);
                    crate::automation::mark(&r, &format!("notification.{:x}.dismiss", crate::automation::key((p.level as u8, p.shown))));
                    if r.clicked() {
                        dismiss = Some(i);
                    }
                    ui.add_space(4.0);
                }
            });
        if let Some(i) = close.or(dismiss) {
            self.popups.remove(i);
        }
        
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    pub(super) fn proxy_window(&mut self, ctx: &egui::Context) {
        use crate::proxy_ui::ProxyOutcome;
        let Some(dialog) = self.proxy.as_mut() else {
            return;
        };
        match dialog.show(ctx, &self.core) {
            ProxyOutcome::GlobalSettings => {
                self.proxy = None;
                self.open_preferences(settings_dialogs::Page::Proxy);
            }
            ProxyOutcome::Open => {}
            ProxyOutcome::Cancelled => self.proxy = None,
            ProxyOutcome::Saved(settings) => {
                self.settings.proxy = settings;
                self.save_settings();
                self.proxy = None;
            }
            ProxyOutcome::ProfileSaved {
                name,
                revision,
                preferences,
            } => {
                if self.form.name == name || self.form.original.as_deref() == Some(name.as_str()) {
                    self.form.preferences.proxy = preferences.proxy;
                    self.form.preferences_revision = revision;
                }
                self.proxy = None;
            }
            ProxyOutcome::ProfileEdited(proxy) => {
                self.form.preferences.proxy = proxy;
                self.proxy = None;
            }
        }
    }

    pub(super) fn clipboard_window(&mut self, ctx: &egui::Context) {
        if !self.clipboard_open { return; }
        let mut open = self.clipboard_open;
        crate::dialogs::Dialog::new(tr("Clipboard history"))
            .open(&mut open)
            .default_width(560.0)
            .show(ctx, |ui| {
                crate::clipboard_history::history_window(ui, &mut self.clipboard);
                crate::dialogs::footer(ui, |ui| { if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Close"))), "dialog.clipboard_window.close").clicked() { ui.close_kind(egui::UiKind::Window); } });
            });
        self.clipboard_open = open;
    }

    pub(super) fn record_copies(&mut self, ctx: &egui::Context) {
        let copied: Vec<String> = ctx.output(|o| {
            o.commands
                .iter()
                .filter_map(|c| match c {
                    egui::OutputCommand::CopyText(text) => Some(text.clone()),
                    _ => None,
                })
                .collect()
        });
        for text in copied {
            self.clipboard.record(&text);
        }
    }

    pub(super) fn host_keys_window(&mut self, ctx: &egui::Context) {
        if self.host_keys_open {
            self.host_keys
                .show(ctx, &self.core, &mut self.host_keys_open);
        }
    }

    
    pub(super) fn key_login_window(&mut self, ctx: &egui::Context) {
        let Some((id, password, error)) = &mut self.key_login else {
            return;
        };
        let mut cancel = false;
        let mut unlocked = false;
        let dialog = crate::dialogs::Dialog::new(tr("Unlock client key")).id(egui::Id::unique("login-key-passphrase")).modal().show(ctx, |ui| {

            ui.label(tr("This key travelled locked. Enter its own passphrase to log in."));
            crate::dialogs::field(ui, tr("Key passphrase"), |ui, label| {
                crate::automation::field(ui.add(egui::TextEdit::singleline(&mut **password).password(true)), "key_login.password").labelled_by(label)
            });
            if let Some(e) = error.as_ref() {
                ui.colored_label(ui.visuals().error_fg_color, crate::i18n::shown(e));
            }
            crate::dialogs::footer(ui, |ui| {
                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::KEY, tr("Unlock and log in"))), "key_login.unlock").clicked() {
                    match audit::observe(
                        self.core.unlock_key(id, password),
                        "keys",
                        "key_login_window",
                        file!(),
                        line!(),
                    ) {
                        Ok(()) => unlocked = true,
                        Err(e) => {
                            *error = Some(e);
                            password.clear();
                        }
                    }
                }
                if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "key_login.cancel").clicked() {
                    cancel = true;
                }
            });
        });
        cancel |= dialog.should_close();
        if cancel || unlocked {
            self.key_login = None;
        }
        if unlocked {
            self.log_in();
        }
    }

    pub(super) fn client_keys_window(&mut self, ctx: &egui::Context) {
        if self.keys_open {
            self.keys.show(ctx, &self.core, &mut self.keys_open);
        }
    }

    
    
    
    pub(super) fn host_key_verification(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some((challenge, facts)) =
            self.core
                .challenges()
                .into_iter()
                .find_map(|c| match &c.kind {
                    ChallengeKind::HostKey {
                        facts,
                        question: HostKeyQuestion::Unknown,
                    } => Some((c.clone(), facts.clone())),
                    _ => None,
                })
        else {
            return;
        };
        let mut answer = None;
        let mut open = true;
        crate::dialogs::Dialog::new(tr("Host key verification"))
            .id(egui::Id::unique(("host-key-verification", challenge.id)))
            .open(&mut open)
            
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                crate::dialogs::form_width(ui);
                Frame::new()
                    .fill(t.field)
                    .stroke(Stroke::new(1.0, t.card_border))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        let para = |ui: &mut Ui, text: &str| {
                            ui.add(egui::Label::new(RichText::new(text).color(t.text)).wrap());
                            ui.add_space(6.0);
                        };
                        ui.label(RichText::new(tr("New host key")).font(theme::semibold(13.0)).color(t.text));
                        ui.add_space(6.0);
                        para(ui, tr("Either the connection to this host is being established for the first time or the host key has been removed from, or never saved to the database."));
                        para(ui, tr("Please contact the server's administrator and verify the received key. Accepting the host key without verification is not recommended."));
                        para(ui, &tr!("Connecting to {}:{}", facts.host, facts.port));
                        para(ui, &tr!("Host key algorithm: {}.", key_size_text(&facts)));
                        for (label, value, name) in [(tr("SHA-256 Fingerprint:"), &facts.sha256, "sha256"), (tr("MD5 Fingerprint:"), &facts.md5, "md5"), (tr("Bubble-Babble:"), &facts.bubblebabble, "bubblebabble")] {
                            ui.label(RichText::new(label).color(t.text));
                            ui.horizontal(|ui| {
                                ui.add_space(12.0);
                                crate::automation::text(&ui.add(egui::Label::new(RichText::new(value.as_str()).font(theme::mono(11.5)).color(t.text)).selectable(true)), &format!("host_key.{name}"));
                            });
                            ui.add_space(6.0);
                        }
                    });
                ui.add_space(8.0);
                crate::dialogs::footer(ui, |ui| {
                    if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::SHIELD, tr("Accept and Save"))), "host_key.save").clicked() {
                        answer = Some(HostKeyAnswer::AcceptAndSave);
                    }
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SHIELD, tr("Accept for This Connection"))), "host_key.once").clicked() {
                        answer = Some(HostKeyAnswer::AcceptOnce);
                    }
                    if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "host_key.cancel").clicked() {
                        answer = Some(HostKeyAnswer::Cancel);
                    }
                });
            });
        
        let answer = answer.or((!open).then_some(HostKeyAnswer::Cancel));
        if let Some(answer) = answer {
            let reply = Answer::HostKey {
                sha256: facts.sha256.clone(),
                answer,
            };
            match audit::observe(
                self.core.answer_challenge(challenge.id, reply, Some("gui")),
                "connection",
                "host_key_verification",
                file!(),
                line!(),
            ) {
                
                Ok(()) | Err(AnswerError::Stale) => {}
                Err(e) => self.log(
                    LogLevel::Error,
                    format!("Host key answer not accepted: {e}."),
                ),
            }
        }
    }

    
    
    
    
    
    pub(super) fn user_authentication(&mut self, ctx: &egui::Context, t: &Tokens) {
        
        let challenges = self.core.challenges();
        if challenges
            .iter()
            .any(|c| matches!(c.kind, ChallengeKind::HostKey { .. }))
        {
            return;
        }
        let Some((challenge, question)) = challenges.into_iter().find_map(|c| match &c.kind {
            ChallengeKind::Auth(q) => Some((c.clone(), q.clone())),
            _ => None,
        }) else {
            if let Some((_, mut values)) = self.auth_input.take() {
                values.iter_mut().for_each(zeroize::Zeroize::zeroize);
            }
            return;
        };
        let fields = match &question {
            AuthQuestion::Password { .. } => 1,
            AuthQuestion::KeyboardInteractive { prompts, .. } => prompts.len(),
        };
        if self.auth_input.as_ref().map(|(id, _)| *id) != Some(challenge.id) {
            if let Some((_, mut values)) = self.auth_input.take() {
                values.iter_mut().for_each(zeroize::Zeroize::zeroize);
            }
            self.auth_input = Some((challenge.id, vec![String::new(); fields]));
        }
        let endpoint = self
            .profiles
            .iter()
            .find(|p| p.name == challenge.profile)
            .map(|p| format!("{}:{}", p.host, p.port))
            .unwrap_or_else(|| challenge.profile.clone());
        let user = self
            .profiles
            .iter()
            .find(|p| p.name == challenge.profile)
            .map(|p| p.user.clone())
            .unwrap_or_default();
        let Some((_, values)) = self.auth_input.as_mut() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let mut open = true;
        crate::dialogs::Dialog::new(tr("User authentication"))
            .id(egui::Id::unique(("user-authentication", challenge.id)))
            .open(&mut open)
            
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                crate::dialogs::form_width(ui);
                ui.label(RichText::new(tr!("Connecting to: {endpoint}", endpoint)).color(t.text));
                ui.add_space(10.0);
                let label_w = 90.0;
                let row = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui, egui::Id)| {
                    ui.horizontal(|ui| {
                        let h = ui.spacing().interact_size.y;
                        let id = ui
                            .allocate_ui_with_layout(
                                Vec2::new(label_w, h),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_min_width(label_w);
                                    ui.label(label).id
                                },
                            )
                            .inner;
                        add(ui, id);
                    });
                    ui.add_space(4.0);
                };
                match &question {
                    AuthQuestion::Password {
                        user: asked_user,
                        error,
                        ..
                    } => {
                        let mut shown_user = asked_user.clone();
                        row(ui, tr("Username"), &mut |ui, id| {
                            crate::automation::field(ui.add_enabled(
                                false,
                                egui::TextEdit::singleline(&mut shown_user)
                                    .desired_width(f32::INFINITY),
                            ), "auth.username")
                            .labelled_by(id)
                            .on_disabled_hover_text(tr("The user name is fixed for this connection."));
                        });
                        row(ui, tr("Method"), &mut |ui, id| {
                            ui.add_enabled_ui(false, |ui| {
                                crate::automation::combo(egui::ComboBox::from_id_salt("auth-method")
                                    .selected_text("password")
                                    .width(ui.available_width())
                                    .show_styled(ui, |_| {}), "dialog.auth.method")
                                    .response
                                    .labelled_by(id);
                            });
                        });
                        row(ui, tr("Password"), &mut |ui, id| {
                            let r = crate::automation::field(ui
                                .add(
                                    egui::TextEdit::singleline(&mut values[0])
                                        .password(true)
                                        .desired_width(f32::INFINITY),
                                ), "auth.password")
                                .labelled_by(id);
                            
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                submit = true;
                            } else if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                                r.request_focus();
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.add_space(label_w + ui.spacing().item_spacing.x);
                            let mut change = false;
                            crate::automation::named(ui.add_enabled(
                                false,
                                crate::classic::check_widget(&mut change, tr("Change password")),
                            ), "auth.change")
                            .on_disabled_hover_text(
                                tr("Changing the password at login is not supported yet."),
                            );
                        });
                        if let Some(e) = error {
                            ui.add_space(4.0);
                            crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e)));
                        }
                    }
                    AuthQuestion::KeyboardInteractive {
                        name,
                        instruction,
                        prompts,
                    } => {
                        row(ui, tr("Username"), &mut |ui, id| {
                            let mut shown_user = user.clone();
                            crate::automation::field(ui.add_enabled(
                                false,
                                egui::TextEdit::singleline(&mut shown_user)
                                    .desired_width(f32::INFINITY),
                            ), "auth.username")
                            .labelled_by(id);
                        });
                        row(ui, tr("Method"), &mut |ui, id| {
                            ui.add_enabled_ui(false, |ui| {
                                crate::automation::combo(egui::ComboBox::from_id_salt("auth-method")
                                    .selected_text("keyboard-interactive")
                                    .width(ui.available_width())
                                    .show_styled(ui, |_| {}), "dialog.auth.method")
                                    .response
                                    .labelled_by(id);
                            });
                        });
                        for text in [name, instruction]
                            .into_iter()
                            .filter(|x| !x.trim().is_empty())
                        {
                            ui.add(
                                egui::Label::new(RichText::new(text.as_str()).color(t.text)).wrap(),
                            );
                        }
                        for (i, (prompt, echo)) in prompts.iter().enumerate() {
                            row(ui, prompt.trim(), &mut |ui, id| {
                                let r = crate::automation::field(ui
                                    .add(
                                        egui::TextEdit::singleline(&mut values[i])
                                            .password(!echo)
                                            .desired_width(f32::INFINITY),
                                    ), &format!("auth.challenge.{i}"))
                                    .labelled_by(id);
                                let enter =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if enter && i + 1 == prompts.len() {
                                    submit = true;
                                } else if i == 0
                                    && !enter
                                    && !r.has_focus()
                                    && ui.memory(|m| m.focused().is_none())
                                {
                                    r.request_focus();
                                }
                            });
                        }
                    }
                }
                ui.add_space(8.0);
                    crate::dialogs::footer(ui, |ui| {
                    if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::CHECK, "OK")), "auth.submit").clicked() { submit = true; }
                    if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "auth.cancel").clicked() { cancel = true; }
                });
            });
        let answer = if submit {
            Some(match &question {
                AuthQuestion::Password { .. } => {
                    AuthAnswer::Password(zeroize::Zeroizing::new(std::mem::take(&mut values[0])))
                }
                AuthQuestion::KeyboardInteractive { .. } => AuthAnswer::Responses(
                    values
                        .iter_mut()
                        .map(|v| zeroize::Zeroizing::new(std::mem::take(v)))
                        .collect(),
                ),
            })
        } else if cancel || !open {
            Some(AuthAnswer::Cancel)
        } else {
            None
        };
        if let Some(answer) = answer {
            if let Some((_, mut values)) = self.auth_input.take() {
                values.iter_mut().for_each(zeroize::Zeroize::zeroize);
            }
            match audit::observe(
                self.core
                    .answer_challenge(challenge.id, Answer::Auth(answer), Some("gui")),
                "gui",
                "user_authentication",
                file!(),
                line!(),
            ) {
                Ok(()) | Err(AnswerError::Stale) => {}
                Err(e) => self.log(
                    LogLevel::Error,
                    format!("Authentication answer not accepted: {e}."),
                ),
            }
        }
    }

    pub(super) fn host_key_dialog(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(p) = &self.host_key else { return };
        let mut decision = None;
        let dialog = crate::dialogs::Dialog::new(tr("Host key changed"))
            
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                crate::automation::problem(&ui.colored_label(t.danger, tr!("The server at {} presented a different host key.", p.host)));
                ui.label(tr("This happens when the server was reinstalled — or when someone is intercepting the connection."));
                ui.add_space(6.0);
                egui::Grid::new("hk").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    ui.label(tr("Known"));
                    crate::automation::text(&ui.label(RichText::new(&p.expected).font(theme::mono(11.5))), "host_key.known");
                    ui.end_row();
                    ui.label(tr("Presented"));
                    crate::automation::text(&ui.label(RichText::new(&p.presented).font(theme::mono(11.5)).color(t.warning)), "host_key.presented");
                    ui.end_row();
                });
                ui.add_space(6.0);
                crate::dialogs::footer(ui, |ui| {
                    if crate::automation::named(ui.add(crate::dialogs::danger(ui, crate::icons::SHIELD, tr("Accept new key and connect"))), "dialog.host_key_dialog.accept_new_key_and_connect").clicked() {
                        decision = Some(true);
                    }
                    if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "dialog.host_key_dialog.cancel").clicked() {
                        decision = Some(false);
                    }
                });
            });
        if dialog.should_close() { decision = Some(false); }
        if let Some(accept) = decision {
            if let Some(p) = self.host_key.take() {
                if accept {
                    let policy = HostKeyPolicy::AcceptChanged {
                        fingerprint: p.presented.clone(),
                    };
                    self.connect(&p.profile, Some(policy));
                }
            }
        }
    }

    
    
    pub(super) fn banner_dialog(&mut self, ctx: &egui::Context) {
        let Some((profile, text)) = &self.banner else {
            return;
        };
        let mut close = false;
        let dialog = crate::dialogs::Dialog::new(tr!("{profile} - Authentication banner", profile))
            .id(egui::Id::unique("auth-banner"))
            
            .resizable(true)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        crate::automation::text(&ui.label(RichText::new(text.trim_end()).font(theme::mono(12.0))), "banner.text");
                    }).anchor(ui, "banner.body");
                ui.add_space(6.0);
                crate::dialogs::footer(ui, |ui| {
                    close = ui.add(crate::dialogs::primary(ui, crate::icons::CHECK, "OK").anchor("banner.ok")).clicked();
                });
            });
        if close || dialog.should_close() {
            self.banner = None;
        }
    }

    
}

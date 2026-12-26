use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;

impl BrosshApp {
    fn protected_toggle(&mut self, ui: &mut Ui, profile: &str) {
        let mut on = self.protected.contains(profile);
        let toggle = crate::automation::named(crate::widgets::menu_checkbox(ui, &mut on, tr("Protected server")), "profile.protected")
            .on_hover_text(tr("For servers where a mistake is costly: everything is marked in red, and a dangerous command waits until you confirm it."));
        if !toggle.changed() { return; }
        let result = self.core.get_profile_preferences(profile).and_then(|(revision, mut preferences)| {
            preferences.park.protected = on;
            self.core.save_profile_preferences(profile, revision, &preferences)
        });
        match result {
            Ok(_) => {
                if self.form.original.as_deref() == Some(profile) {
                    if let Ok((revision, _)) = self.core.get_profile_preferences(profile) {
                        for form in [&mut self.form, &mut self.baseline] {
                            form.preferences.park.protected = on;
                            form.preferences_revision = revision;
                        }
                    }
                }
                self.reload_profiles();
            }
            Err(error) => self.log(LogLevel::Error, format!("Could not save the profile: {error}")),
        }
        ui.close();
    }

    pub(super) fn park_header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let count = self.park_rows.len() + self.saved_servers.len();
            ui.label(RichText::new(tr("Profiles")).font(theme::semibold(13.0)));
            if ui.available_width() > 84.0 {
                ui.weak(count.to_string());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let new = ui.add(crate::buttons::Button::new(crate::icons::PLUS, tr("New")));
                crate::automation::mark(&new, "profiles.new");
                if new.clicked() {
                    self.activate_workspace(ui.ctx(), None);
                    self.start_new_profile();
                }
            });
        });
        ui.add_space(3.0);
    }

    pub(super) fn profile_view_menus(&mut self, ui: &mut Ui) {
        let profile = crate::buttons::Button::new(crate::icons::LAYER_GROUP, tr("Profile")).menu(ui,|ui| {
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PLUS, tr("New profile"))), "menu.new_profile").clicked() {
                self.activate_workspace(ui.ctx(), None);
                self.start_new_profile();
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::IMPORT, tr("Load profile…"))), "menu.load_profile").clicked() {
                self.reload_profiles();
                self.open_profile_picker(ui.ctx(), crate::file_pick::PickKind::Open);
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SAVE, tr("Save profile as…"))), "menu.save_profile_as").clicked() {
                self.open_profile_picker(ui.ctx(), crate::file_pick::PickKind::Save);
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::UNDO, tr("Reset profile"))), "menu.reset_profile").clicked() {
                self.reset_profile();
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::LAYER_GROUP, tr("Profile bundles…"))), "menu.profile_bundles").clicked() {
                self.show_bundle_dialog();
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::MAGNIFYING_GLASS, tr("Scan folder for profiles…"))), "menu.scan_folder_for_profiles").clicked() {
                self.open_profile_picker(ui.ctx(), crate::file_pick::PickKind::Folder);
                ui.close();
            }
            let recent = self.settings.server_park.recent_profile_files.clone();
            crate::buttons::Button::new(crate::icons::CLOCK, tr("Recent profile files")).anchor("menu.profile_view_menus.recent_profile_files").menu(ui,|ui| {
                if recent.is_empty() {
                    ui.label(tr("No profile files yet — save or load one."));
                }
                for path in &recent {
                    ui.horizontal(|ui| {
                        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::FILE_SHIELD, path.as_str())), &format!("profiles.recent.{:x}", crate::automation::key(&path))).clicked() {
                            let path = std::path::PathBuf::from(path.clone());
                            self.queue_profile_document(path);
                            ui.close();
                        }
                        if theme::icon_button(
                            ui,
                            crate::icons::XMARK,
                            tr("Forget path"),
                            tr("Forget this path"),
                            true,
                        )
                        .clicked()
                        {
                            self.forget_profile_file(path);
                        }
                    });
                }
            });
        });
        crate::automation::mark(&profile.response, "header.profile");
        let tools = crate::buttons::Button::new(crate::icons::BARS, tr("Tools")).menu(ui, |ui| {
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::FOLDER_TREE, tr("Open remote filesystem…"))), "menu.open_remote_filesystem").clicked() {
                self.webdav_dialog = Some(crate::remote_dialog::RemoteDialog::default());
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PLUG, tr("Serial connection…"))), "menu.serial_connection").clicked() {
                self.serial_dialog = Some(SerialDialog { path: String::new(), config: SERIAL_DEFAULT_CONFIG.into() });
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::TERMINAL, tr("Telnet connection…"))), "menu.telnet_connection").clicked() {
                self.telnet_dialog = Some(TelnetDialog { host: String::new(), port: "23".into() });
                ui.close();
            }
            ui.separator();
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::MAGNIFYING_GLASS, tr("Network scanner"))), "menu.network_scanner").clicked() {
                self.open_network_scanner(ui.ctx());
                ui.close();
            }
            if ui.add(crate::buttons::Button::new(crate::icons::IMPORT, tr("Import servers…")).anchor("menu.import_servers").hint(tr("From PuTTY, WinSCP, MobaXterm, Termius, Xshell and others"))).clicked() {
                self.open_server_import();
                ui.close();
            }
            if ui.add(crate::buttons::Button::new(crate::icons::ROTATE, tr("Hosts on several computers…")).anchor("menu.sync").hint(tr("Keep them the same through a shared folder, encrypted"))).clicked() {
                self.open_sync();
                ui.close();
            }
            if ui.add(crate::buttons::Button::new(crate::icons::TABLE_COLUMNS, tr("Workspaces…")).anchor("menu.workspaces").hint(tr("Sets of tabs to open together"))).clicked() {
                self.workplaces.open = true;
                ui.close();
            }
            if ui.add(crate::buttons::Button::new(crate::icons::TERMINAL, tr("Run on several servers…")).anchor("menu.run_many").hint(tr("One command, the answers side by side"))).clicked() {
                self.open_run_many(Vec::new());
                ui.close();
            }
            if ui.add(crate::buttons::Button::new(crate::icons::LIST, tr("Work journal…")).anchor("menu.journal").hint(tr("What AI agents did, for reports"))).clicked() {
                self.open_journal();
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::FILE_LINES, tr("Clipboard history…"))), "menu.clipboard_history").clicked() {
                self.clipboard_open = true;
                ui.close();
            }
            ui.separator();
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::HELP, tr("About Shibboleet"))), "menu.about_shibboleet").clicked() {
                self.activate_workspace(ui.ctx(), None);
                self.tab = EditorTab::About;
                ui.close();
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SIGN_OUT, tr("Exit Shibboleet"))), "menu.exit_shibboleet").clicked() { ui.close(); self.exit(ui.ctx()); }
        });
        crate::automation::mark(&tools.response, "header.tools");
    }

    pub(super) fn show_bundle_dialog(&mut self) {
        self.show_bundle_dialog_for(None);
    }

    pub(super) fn show_bundle_dialog_for(&mut self, export_names: Option<Vec<String>>) {
        self.profile_dialog = Some(ProfileDialog::Bundles {
            import: Default::default(),
            export: Default::default(),
            export_names,
        });
    }

    /// The saved servers without SSH that the search and the filters leave.
    pub(super) fn servers_in_list(&self) -> Vec<crate::core::saved_servers::ServerLine> {
        let filter = &self.park_filter;
        if self.saved_servers.is_empty() || filter.failed_only || filter.favourites_only { return Vec::new(); }
        let open = filter.connected_only.then(|| self.core.transfers().places());
        let wanted = filter.text.trim().to_lowercase();
        self.saved_servers.iter().filter(|server| {
            open.as_ref().is_none_or(|open| open.iter().any(|place| place.3.as_ref() == Some(&server.id)))
                && (server.name.to_lowercase().contains(&wanted) || server.account.to_lowercase().contains(&wanted))
        }).cloned().collect()
    }

    pub(super) fn park_list(&mut self, ui: &mut Ui, t: &Tokens, ctx: &egui::Context) {
        let previous_filter = self.park_filter.clone();
        let filtered = self.park_filter.failed_only || self.park_filter.connected_only || self.park_filter.favourites_only;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let search = ui.add(egui::TextEdit::singleline(&mut self.park_filter.text)
                .hint_text(tr("Search profiles"))
                .desired_width((ui.available_width() - 34.0).max(64.0)));
            search.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Search hosts, users, tags, profiles")));
            crate::automation::mark(&search, "profiles.search");
            crate::classic::bevel(ui, search.rect, true);
            let filter = crate::buttons::Button::icon(crate::icons::FILTER, tr("Filter profiles")).selected(filtered)
                .menu(ui, |ui| {
                    crate::automation::named(crate::widgets::menu_checkbox(ui, &mut self.park_filter.favourites_only, tr("Favourites")), "profiles.filter.favourites");
                    crate::automation::named(crate::widgets::menu_checkbox(ui, &mut self.park_filter.connected_only, tr("Connected")), "profiles.filter.connected");
                    crate::automation::named(crate::widgets::menu_checkbox(ui, &mut self.park_filter.failed_only, tr("Failed")), "profiles.filter.failed");
                    ui.separator();
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::CHECK, tr("Select all matching"))), "app.menus.park_list.select_all_matching").clicked() {
                        let ids = self.park_index.matching_ids(&self.park_rows, &self.park_filter);
                        self.park_selection.select_all_visible(&ids);
                        ui.close();
                    }
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::XMARK, tr("Clear filters"))), "app.menus.park_list.clear_filters").clicked() {
                        self.park_filter = Default::default();
                        ui.close();
                    }
                }).response.on_hover_text(tr("Filter profiles or select all matching"));
            crate::automation::mark(&filter, "profiles.filter");
        });
        if filtered {
            ui.horizontal_wrapped(|ui| {
                for (value, label, path) in [
                    (&mut self.park_filter.favourites_only, tr("Favourites"), "profiles.filter.clear_favourites"),
                    (&mut self.park_filter.connected_only, tr("Connected"), "profiles.filter.clear_connected"),
                    (&mut self.park_filter.failed_only, tr("Failed"), "profiles.filter.clear_failed"),
                ] {
                    if *value && crate::automation::named(ui.small_button(format!("{label} ×")), path).clicked() { *value = false; }
                }
            });
        }
        if previous_filter != self.park_filter {
            let ids = self
                .park_index
                .matching_ids(&self.park_rows, &self.park_filter);
            self.park_selection.retain_visible(&ids);
        }
        let mut ids: Vec<String> = self
            .park_index
            .matching_ids(&self.park_rows, &self.park_filter)
            .into_iter()
            .map(str::to_owned)
            .collect();
        
        if self.settings.server_park.grouping == crate::settings::ParkGrouping::Flat {
            let rows: HashMap<_, _> = self
                .park_rows
                .iter()
                .map(|row| (row.id.as_str(), row))
                .collect();
            ids.sort_by(|a, b| {
                let (a, b) = (rows[a.as_str()], rows[b.as_str()]);
                match self.settings.server_park.sort {
                    crate::settings::ParkSort::Manual => a
                        .order
                        .cmp(&b.order)
                        .then_with(|| a.profile_name.cmp(&b.profile_name)),
                    crate::settings::ParkSort::Recent => {
                        let a_ts = self
                            .settings
                            .server_park
                            .last_connected
                            .get(&a.profile_name)
                            .copied()
                            .unwrap_or(0);
                        let b_ts = self
                            .settings
                            .server_park
                            .last_connected
                            .get(&b.profile_name)
                            .copied()
                            .unwrap_or(0);
                        b_ts.cmp(&a_ts)
                            .then_with(|| a.profile_name.cmp(&b.profile_name))
                    }
                    crate::settings::ParkSort::Name => {
                        a.profile_name.cmp(&b.profile_name)
                    }
                }
            });
        }
        if self.settings.server_park.grouping != crate::settings::ParkGrouping::Flat {
            ui.label(
                RichText::new(tr!("Showing {} of {} hosts", ids.len(), self.park_rows.len()))
                .small()
                .color(t.text_dim),
            );
        }
        let selected_rows: Vec<crate::server_park::ParkRow> = self
            .park_rows
            .iter()
            .filter(|row| self.park_selection.selected.contains(&row.id))
            .cloned()
            .collect();
        if selected_rows.len() > 1 {
            let (mut connect, mut disconnect, mut run, mut export, mut delete) =
                (false, false, false, false, false);
            crate::buttons::Button::new(crate::icons::LAYER_GROUP, tr!("{} selected", selected_rows.len())).anchor("profiles.selected").menu(ui, |ui| {
                connect = crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SIGN_IN, tr("Connect selected"))), "app.menus.park_list.connect_selected").clicked();
                disconnect = crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SIGN_OUT, tr("Disconnect selected"))), "app.menus.park_list.disconnect_selected").clicked();
                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::TERMINAL, tr("Run a command…")).hint(tr("Run one command on all selected servers"))), "profiles.run_many").clicked() { run = true; }
                export = crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::EXPORT, tr("Export selected"))), "app.menus.park_list.export_selected").clicked();
                ui.separator();
                delete = crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::TRASH, tr("Delete selected"))), "app.menus.park_list.delete_selected").clicked();
                if connect || disconnect || run || export || delete { ui.close(); }
            });
            if run {
                self.open_run_many(selected_rows.iter().filter(|row| !row.unsaved).map(|row| row.profile_name.clone()).collect());
            }
            if connect {
                for row in &selected_rows {
                    if row.unsaved {
                        self.log_in();
                    } else {
                        self.connect(&row.profile_name, None);
                    }
                }
            }
            if disconnect {
                for row in &selected_rows {
                    if let Some(session) = self.core.sessions().into_iter().find(|session| {
                        session.profile.name == row.profile_name && !session.session.is_closed()
                    }) {
                        self.log_out_session(session.id, &row.profile_name);
                    }
                }
            }
            if export {
                let names = selected_rows
                    .iter()
                    .filter(|row| !row.unsaved)
                    .flat_map(|row| std::iter::once(row.profile_name.clone()).chain(row.logins.iter().cloned()))
                    .collect::<Vec<_>>();
                if names.is_empty() {
                    self.log(
                        LogLevel::Warning,
                        tr("Select at least one saved host to export."),
                    );
                } else {
                    self.show_bundle_dialog_for(Some(names));
                }
            }
            if delete {
                self.delete_request = selected_rows.iter().filter(|r| !r.unsaved).map(|r| r.profile_name.clone()).collect();
            }
        }
        {
            let list = ui.available_rect_before_wrap();
            ui.painter().rect_filled(list, 0.0, t.field);
            crate::classic::bevel(ui, list, true);
        }
        let servers = self.servers_in_list();
        if ids.is_empty() && servers.is_empty() {
            if self.park_rows.is_empty() && self.saved_servers.is_empty() {
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    ui.strong(tr("No profiles yet"));
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr("Use New to create a profile or import a saved collection.")).color(t.text_dim));
                    ui.add_space(6.0);
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::IMPORT, tr("Import servers…")).hint(tr("PuTTY, WinSCP, MobaXterm…"))), "profiles.import").clicked() {
                        self.open_server_import();
                    }
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::IMPORT, tr("Import profiles"))), "app.menus.park_list.import_profiles").clicked() {
                        self.show_bundle_dialog();
                    }
                });
            } else {
                ui.label(
                    RichText::new(tr("No hosts match the current search and filters."))
                        .color(t.text_dim),
                );
                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::XMARK, tr("Clear search and filters"))), "app.menus.park_list.clear_search_and_filters").clicked() {
                    self.park_filter = Default::default();
                }
            }
            return;
        }
        let rows_by_id: HashMap<String, crate::server_park::ParkRow> = self
            .park_rows
            .iter()
            .cloned()
            .map(|row| (row.id.clone(), row))
            .collect();
        let grouping = self.settings.server_park.grouping;
        let groups = crate::server_park::groups(
            &self.park_rows,
            &ids.iter().map(String::as_str).collect::<Vec<_>>(),
            grouping,
        );
        let mut entries = Vec::new();
        for group in groups {
            if grouping != crate::settings::ParkGrouping::Flat {
                let label = match &group.key {
                    crate::server_park::GroupKey::Tag(tag) if tag == "Untagged" => tr("Untagged").into(),
                    crate::server_park::GroupKey::Tag(tag) => tag.clone(),
                    crate::server_park::GroupKey::HostnamePrefix(prefix) => prefix.clone(),
                    crate::server_park::GroupKey::Flat => tr("Hosts").into(),
                };
                entries.push(ParkListEntry::Group {
                    key: group.key.clone(),
                    label,
                    count: group.row_ids.len(),
                    state: group.state,
                });
                if self.park_collapsed.contains(&group.key) {
                    continue;
                }
            }
            entries.extend(group.row_ids.into_iter().map(ParkListEntry::Host));
        }
        
        
        let displayed_ids: Vec<String> = entries
            .iter()
            .filter_map(|entry| match entry {
                ParkListEntry::Host(id) => Some(id.clone()),
                _ => None,
            })
            .collect();
        if !servers.is_empty() {
            if !entries.is_empty() { entries.push(ParkListEntry::Heading(tr("Files without SSH"))); }
            entries.extend(servers.into_iter().map(ParkListEntry::Server));
        }
        let open: std::collections::HashSet<String> = self.core.transfers().places().into_iter().filter_map(|place| place.3).collect();
        let stacked = ui.available_width() < 370.0;
        let comfortable = self.settings.server_park.density == crate::settings::ParkDensity::Comfortable;
        let row_height = match (stacked, comfortable) {
            (true, true) => 52.0, (true, false) => 42.0,
            (false, true) => 36.0, (false, false) => 26.0,
        };
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("server-park-virtual-list")
            .show_rows(ui, row_height, entries.len(), |ui, range| {
                for index in range {
                    let Some(entry) = entries.get(index).cloned() else { continue };
                    if let ParkListEntry::Group { key, label, count, state } = entry {
                        let (state_name, glyph) = match state {
                            crate::server_park::ParkState::Connected => (tr("Connected"), crate::icons::PLUG_CIRCLE_CHECK),
                            crate::server_park::ParkState::Connecting => (tr("Connecting"), crate::icons::HOURGLASS_HALF),
                            crate::server_park::ParkState::Failed => (tr("Failed"), crate::icons::TRIANGLE_EXCLAMATION),
                            crate::server_park::ParkState::Idle => (tr("Idle"), crate::icons::CIRCLE_MINUS),
                        };
                        let collapsed = self.park_collapsed.contains(&key);
                        let mut clicked = false;
                        ui.horizontal(|ui| {
                            let response = crate::automation::named(ui.add(crate::buttons::Button::cell(if collapsed { crate::icons::CHEVRON_RIGHT } else { crate::icons::CHEVRON_DOWN }, if collapsed { tr("Expand group") } else { tr("Collapse group") })), &format!("profiles.group.{:x}", crate::automation::key(&key)));
                            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr!("{} group {label}, {count} hosts, {state_name}", if collapsed { tr("Expand") } else { tr("Collapse") }, label, count, state_name)));
                            clicked = response.clicked();
                            ui.label(tr!("{label} · {n} hosts · {state_name}" | "{label} · {n} hosts · {state_name}" % count, label, state_name));
                            ui.add(crate::classic::picture(ui, glyph));
                        });
                        if clicked {
                            if collapsed { self.park_collapsed.remove(&key); } else { self.park_collapsed.insert(key); }
                        }
                        continue;
                    }
                    let id = match entry {
                        ParkListEntry::Host(id) => id,
                        ParkListEntry::Heading(text) => {
                            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), row_height), Layout::left_to_right(Align::Max), |ui| {
                                ui.set_min_height(row_height);
                                ui.weak(text);
                            });
                            continue;
                        }
                        ParkListEntry::Server(server) => {
                            self.saved_server_row(ui, &server, open.contains(&server.id), row_height);
                            continue;
                        }
                        ParkListEntry::Group { .. } => continue,
                    };
                    let Some(row) = rows_by_id.get(&id).cloned() else { continue };
                    let state_name = match row.state {
                        crate::server_park::ParkState::Connected => tr("Connected"),
                        crate::server_park::ParkState::Connecting => tr("Connecting"),
                        crate::server_park::ParkState::Failed => tr("Failed"),
                        crate::server_park::ParkState::Idle => tr("Idle"),
                    };
                    let color = match row.state {
                        crate::server_park::ParkState::Connected => Color32::from_rgb(40, 180, 90),
                        crate::server_park::ParkState::Connecting => t.accent,
                        crate::server_park::ParkState::Failed => t.danger,
                        crate::server_park::ParkState::Idle => t.text_faint,
                    };
                    let selected = self.park_selection.selected.contains(&row.id);
                    let title = row.profile_name.clone();
                    let mut identity = if row.user.is_empty() { row.host.clone() } else { format!("{}@{}:{}", row.user, row.host, row.port) };
                    if !row.services.is_empty() { identity += &format!(" · {}", row.service_names()); }
                    let outcome = row.outcome.map(profile_attempt_result_label).unwrap_or_else(|| tr("Not connected yet").into());
                    let mut fav_toggled = false;
                    let row_response = {
                        let (row_rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), row_height),
                            Sense::hover(),
                        );
                        let classic_selection = selected;
                        let fill = if classic_selection {
                            Some(t.accent)
                        } else if selected {
                            Some(ui.style().visuals.selection.bg_fill)
                        } else if ui.rect_contains_pointer(row_rect) {
                            Some(ui.style().visuals.widgets.hovered.bg_fill)
                        } else {
                            None
                        };
                        if let Some(fill) = fill {
                            ui.painter().rect_filled(row_rect.shrink(2.0), 0.0, fill);
                        }
                        let protected = if row.unsaved { self.form.preferences.park.protected } else { self.protected.contains(&row.profile_name) };
                        if protected {
                            ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(row_rect.left() + 4.0, row_rect.top() + 4.0),
                                egui::pos2(row_rect.left() + 6.5, row_rect.bottom() - 4.0)), 1.0, t.danger);
                        }
                        let content_rect = row_rect.shrink2(Vec2::new(8.0, 4.0));
                        let star_width = 18.0;
                        let has_file = self
                            .settings
                            .server_park
                            .profile_files
                            .contains_key(&row.profile_name);
                        let file_width = if has_file { 16.0 } else { 0.0 };
                        let star_rect = egui::Rect::from_min_size(
                            egui::pos2(content_rect.right() - star_width, content_rect.top()),
                            Vec2::new(star_width, content_rect.height()),
                        );
                        let file_rect = egui::Rect::from_min_size(
                            egui::pos2(
                                content_rect.right() - star_width - file_width,
                                content_rect.top(),
                            ),
                            Vec2::new(file_width, content_rect.height()),
                        );
                        ui.scope_builder(
                            egui::UiBuilder::new().max_rect(content_rect),
                            |ui| {
                                
                                let width = ui.available_width();
                                let dot_width = 16.0;
                                let text_width = (width - dot_width - star_width - file_width).max(0.0);
                                let host_port = format!("{}:{}", row.host, row.port);
                                let tag_tint = row.tag.as_deref().map(crate::server_park::tag_color);
                                let cells = [
                                    (title.as_str(), 0.34, true),
                                    (host_port.as_str(), 0.42, false),
                                    (row.user.as_str(), 0.24, false),
                                ];
                                let mut x = content_rect.left();
                                let dot = egui::Rect::from_min_size(
                                    egui::pos2(x, content_rect.top()),
                                    Vec2::new(dot_width, content_rect.height()),
                                );
                                let lamp = egui::Rect::from_center_size(dot.center(), Vec2::splat(10.0));
                                ui.painter().rect_filled(lamp, 0.0, color);
                                crate::classic::bevel(ui, lamp, true);
                                let state_marker = ui.allocate_rect(dot, Sense::hover());
                                state_marker.widget_info(|| egui::WidgetInfo::labeled(
                                    egui::Role::Image, true, tr!("{state_name} state", state_name),
                                ));
                                x += dot_width;
                                if stacked {
                                    let top = egui::Rect::from_min_size(egui::pos2(x, content_rect.top()),
                                        Vec2::new(text_width, content_rect.height() * 0.5));
                                    let bottom = top.translate(egui::vec2(0.0, top.height()));
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(top).layout(Layout::left_to_right(Align::Center)), |ui| {
                                        let name = RichText::new(&title).font(theme::semibold(13.0));
                                        ui.add(egui::Label::new(name.color(if classic_selection { t.accent_text } else { t.text })).truncate().selectable(false));
                                    });
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(bottom).layout(Layout::left_to_right(Align::Center)), |ui| {
                                        ui.add(egui::Label::new(RichText::new(&identity).small().color(if classic_selection { t.accent_text } else { t.text_dim })).truncate().selectable(false));
                                    });
                                    if let Some(tint) = tag_tint {
                                        ui.painter().rect_filled(egui::Rect::from_center_size(
                                            egui::pos2(dot.center().x, bottom.center().y + 3.0), Vec2::new(7.0, 2.0)), 1.0, tint);
                                    }
                                } else {
                                    for (value, proportion, name) in cells {
                                        let rect = egui::Rect::from_min_size(
                                            egui::pos2(x, content_rect.top()),
                                            Vec2::new(text_width * proportion, content_rect.height()),
                                        );
                                        let color = if classic_selection { t.accent_text } else if name { tag_tint.unwrap_or(t.text) } else { t.text_dim };
                                        let text = RichText::new(value).color(color);
                                        ui.put(rect, egui::Label::new(if name { text.strong() } else { text }).truncate().selectable(false));
                                        x += rect.width();
                                    }
                                }
                                if has_file {
                                    if let Some(image) = crate::classic::icon(ui, crate::icons::FILE) {
                                        image.paint_at(ui, egui::Rect::from_center_size(file_rect.center(), egui::Vec2::splat(12.0)));
                                    }
                                }
                            },
                        );
                        let star_resp = ui.push_id(("server-park-fav", row.id.as_str()), |ui| {
                            ui.put(star_rect, crate::buttons::Button::cell(crate::icons::STAR,
                                tr!("Toggle favorite for {}", row.profile_name))
                                .selected(row.favourite)
                                .hint(if row.favourite { tr("Remove from favourites") } else { tr("Add to favourites") })
                                // Only favourites keep a star; other rows offer it under the pointer.
                                .hidden_icon(!row.favourite && !ui.rect_contains_pointer(row_rect)))
                        }).inner;
                        crate::automation::mark(&star_resp, &format!("profiles.favourite.{:x}", crate::automation::key(&row.id)));
                        if star_resp.clicked() {
                            fav_toggled = true;
                        }
                        if has_file {
                            ui.interact(
                                file_rect,
                                ui.make_persistent_id(("server-park-file", row.id.as_str())),
                                Sense::hover(),
                            )
                            .on_hover_text(tr("Profile file on disk"));
                        }
                        ui.interact(
                            row_rect.with_max_x(star_rect.left()),
                            ui.make_persistent_id(("server-park-row", row.id.as_str())),
                            Sense::click(),
                        )
                    };
                    if fav_toggled {
                        self.toggle_favourite(&row.id);
                    }
                    let file_line = self
                        .settings
                        .server_park
                        .profile_files
                        .get(&row.profile_name)
                        .map(|f| tr!("\nProfile file: {f}", f))
                        .unwrap_or_default();
                    let last_line = self
                        .settings
                        .server_park
                        .last_connected
                        .get(&row.profile_name)
                        .map(|ts| {
                            tr!("\nLast connected {}", crate::settings::relative_time(*ts))
                        })
                        .unwrap_or_default();
                    let response = row_response.on_hover_text(tr!("{}\n{identity}\n{state_name} · {outcome}\n{}{}{file_line}{last_line}\nDouble-click to connect · Right-click for actions", row.profile_name, if self.protected.contains(&row.profile_name) { tr("Protected server\n") } else { "" }, row.tag.as_deref().unwrap_or(tr("Untagged")), identity, state_name, outcome, file_line, last_line));
                    let favorite_name = if row.favourite { tr("favorite") } else { tr("not favorite") };
                    let tag_name = row.tag.as_deref().unwrap_or(tr("untagged"));
                    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, true, selected, tr!("{state_name}: {} {identity}, profile {}, {outcome}, tag {tag_name}, {favorite_name}", row.host, row.profile_name, state_name, identity, outcome, tag_name, favorite_name)));
                    crate::automation::mark(&response, &format!("profiles.item.{:x}", crate::automation::key(&row.id)));
                    crate::automation::value(&response, &row.profile_name);
                    if response.clicked() {
                        let modifiers = ctx.input(|input| input.modifiers);
                        let visible: Vec<&str> = displayed_ids.iter().map(String::as_str).collect();
                        self.park_selection.click(&row.id, modifiers.ctrl || modifiers.command, modifiers.shift, &visible);
                        if !row.unsaved && !modifiers.ctrl && !modifiers.command && !modifiers.shift
                            && !self.form.differs_from(&self.baseline) && self.workspace_active.is_none()
                            && self.form.original.as_deref() != Some(&row.profile_name)
                        {
                            self.edit_stored(&row.profile_name);
                        } else if !row.unsaved && !modifiers.any() && self.workspace_active.is_none()
                            && self.form.differs_from(&self.baseline)
                            && self.form.original.as_deref() != Some(&row.profile_name)
                        {
                            self.log(LogLevel::Warning, "Save or reset the current changes before switching profiles.");
                        }
                    }
                    if response.double_clicked() {
                        if row.unsaved { self.log_in(); } else { self.connect(&row.profile_name, None); }
                    }
                    let menu_id = response.id.with("profile-menu");
                    if response.secondary_clicked() {
                        egui::Popup::open_id(ctx, menu_id);
                    }
                    egui::Popup::menu(&response).id(menu_id).open_memory(None).show(|ui| {
                        ui.set_min_width(182.0);
                        ui.add(egui::Label::new(RichText::new(&title).strong()).truncate());
                        ui.add(egui::Label::new(RichText::new(&identity).small().color(t.text_dim)).truncate());
                        ui.separator();
                        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SIGN_IN, if row.unsaved { tr("Save and connect") } else if row.state == crate::server_park::ParkState::Connected { tr("Reconnect") } else { tr("Connect") })), "profiles.context.connect").clicked() {
                            if row.unsaved { self.log_in(); } else { self.connect(&row.profile_name, None); }
                            ui.close();
                        }
                        if !row.unsaved {
                            if let Some(session) = self.live_session_for(&row.profile_name) {
                                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SIGN_OUT, tr("Disconnect"))), "app.menus.park_list.disconnect").clicked() { self.log_out(&session); ui.close(); }
                            }
                            for (icon, label, kind) in [
                                (crate::icons::TERMINAL, tr("Open terminal"), WindowKind::Terminal),
                                (crate::icons::FOLDER_OPEN, tr("Open SFTP"), WindowKind::Sftp),
                                (crate::icons::SHIELD, tr("Open SFTP as administrator"), WindowKind::RootSftp),
                            ] {
                                if !row.user.trim().is_empty() && crate::automation::named(ui.add(crate::buttons::Button::new(icon, label)), &format!("profiles.context.{kind:?}").to_ascii_lowercase()).clicked() {
                                    self.open_profile_window(ctx, &row.profile_name, kind);
                                    ui.close();
                                }
                            }
                            let own = self.core.get_profile_preferences(&row.profile_name).map(|(_, p)| p.services()).unwrap_or_default();
                            for login in &row.logins {
                                let service = self.core.get_profile_preferences(login).ok().and_then(|(_, p)| p.services().first().copied().filter(|_| p.login.without_ssh));
                                let icon = service.map_or(crate::icons::TERMINAL, crate::services_ui::icon);
                                // "box (root)": the server is known here.
                                let who = login.strip_prefix(row.profile_name.as_str()).unwrap_or(login).trim().trim_start_matches('(').trim_end_matches(')');
                                let label = if service.is_some() { tr!("Open {who}", who) } else { tr!("Open terminal as {who}", who) };
                                if crate::automation::named(ui.add(crate::buttons::Button::new(icon, label)), &format!("profiles.context.login.{:x}", crate::automation::key(login))).clicked() {
                                    match service {
                                        Some(kind) => self.open_service(ctx, login, kind),
                                        None => self.open_profile_window(ctx, login, WindowKind::Terminal),
                                    }
                                    ui.close();
                                }
                            }
                            for kind in own {
                                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::services_ui::icon(kind), tr!("Open saved {}", kind.label()))), &format!("profiles.context.service.{kind:?}").to_ascii_lowercase()).clicked() {
                                    self.open_service(ctx, &row.profile_name, kind);
                                    ui.close();
                                }
                            }
                            crate::buttons::Button::new(crate::icons::EXTERNAL, tr("Open with")).anchor("menu.park_list.open_with").menu(ui, |ui| {
                                let others = self.core.get_profile_preferences(&row.profile_name).map(|(_, p)| p.rdp.more).unwrap_or_default();
                                for other in others.into_iter().filter(|o| !o.computer.trim().is_empty()) {
                                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::DISPLAY, tr!("Remote desktop {}", other.label())).hint(other.computer.clone())), &format!("profiles.context.rdp.{:x}", crate::automation::key(&other.computer))).clicked() {
                                        self.open_remote_desktop(&row.profile_name, Some(other));
                                        ui.close();
                                    }
                                }
                                for (icon, label, kind) in [
                                    (crate::icons::DISPLAY, tr("Open RDP"), WindowKind::Rdp),
                                    (crate::icons::DISPLAY, tr("Open VNC"), WindowKind::Vnc),
                                    (crate::icons::TERMINAL, tr("Open Mosh"), WindowKind::Mosh),
                                    (crate::icons::TERMINAL, tr("Open WinRM"), WindowKind::Winrm),
                                    (crate::icons::TERMINAL, tr("Open Telnet"), WindowKind::Telnet),
                                    (crate::icons::FOLDER_OPEN, tr("Open SMB"), WindowKind::Smb),
                                    (crate::icons::PLUG, tr("Open Serial"), WindowKind::Serial),
                                    (crate::icons::DISPLAY, tr("Open System Monitor"), WindowKind::System),
                                ] {
                                    if crate::automation::named(ui.add(crate::buttons::Button::new(icon, label)), &format!("profiles.open.{kind:?}").to_ascii_lowercase()).clicked() {
                                        match kind {
                                            WindowKind::Rdp => self.open_service(ctx, &row.profile_name, ServiceKind::Rdp),
                                            WindowKind::Vnc => self.open_service(ctx, &row.profile_name, ServiceKind::Vnc),
                                            _ => self.open_profile_window(ctx, &row.profile_name, kind),
                                        }
                                        ui.close();
                                    }
                                }
                            });
                            ui.separator();
                        }
                        if row.unsaved {
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SAVE, tr("Save host as profile"))), "app.menus.park_list.save_host_as_profile").clicked() {
                                match audit::observe(self.commit_form(), "gui", "park_list", file!(), line!()) {
                                    Ok(name) => { self.log(LogLevel::Info, format!("Saved host as profile '{name}'.")); self.reload_profiles(); }
                                    Err(error) => self.log(LogLevel::Error, format!("Could not save host: {error}")),
                                }
                                ui.close();
                            }
                        } else if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PEN_TO_SQUARE, tr("Edit profile"))), "app.menus.park_list.edit_profile").clicked() {
                            self.activate_workspace(ctx, None);
                            if self.form.differs_from(&self.baseline) {
                                self.log(LogLevel::Warning, "Save or reset the current changes before switching profiles.");
                            } else {
                                self.load_profile(&row.profile_name);
                                self.tab = EditorTab::Login;
                            }
                            ui.close();
                        }
                        if !row.unsaved {
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PEN_TO_SQUARE, tr("Rename profile…"))), "app.menus.park_list.rename_profile").clicked() {
                                self.rename_request = Some((title.clone(), title.clone()));
                                ui.close();
                            }
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PLUS, tr("New host like this…")).hint(tr("Start a new host with the user, key and settings of this one"))), "profiles.context.new").clicked() {
                                self.new_host_like(ctx, &row.profile_name);
                                ui.close();
                            }
                            if let Some(line) = crate::app::shortcut_line(&row.profile_name) {
                                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::COPY, tr("Copy command for a shortcut")).hint(tr!("For a shortcut on the desktop or a script:\n{line}", line))), "app.menus.park_list.copy_command_for_a_shortcut").clicked() {
                                    ctx.copy_text(line);
                                    ui.close();
                                }
                            }
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::COPY, tr("Copy connection string"))), "app.menus.park_list.copy_connection_string").clicked() {
                                ctx.copy_text(row.connection_string());
                                ui.close();
                            }
                            crate::buttons::Button::new(crate::icons::LIST, tr("Organize")).anchor("menu.park_list.organize").menu(ui, |ui| {
                                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::ARROW_UP, tr("Move up"))), "app.menus.park_list.move_up").clicked() {
                                    self.move_profile(&row.id, true);
                                    ui.close();
                                }
                                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::ARROW_DOWN, tr("Move down"))), "app.menus.park_list.move_down").clicked() {
                                    self.move_profile(&row.id, false);
                                    ui.close();
                                }
                                if self.settings.server_park.profile_files.contains_key(&title) && crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Reveal profile file"))), "app.menus.park_list.reveal_profile_file").clicked() {
                                    self.reveal_profile_file(&row.profile_name);
                                    ui.close();
                                }
                                let startup = self
                                    .core
                                    .get_profile_preferences(&row.profile_name)
                                    .map(|(_, p)| p.park.connect_on_startup)
                                    .unwrap_or(false);
                                self.protected_toggle(ui, &row.profile_name);
                                let mut toggle = startup;
                                if crate::automation::named(crate::widgets::menu_checkbox(ui, &mut toggle, tr("Connect on startup")), "profile.connect_on_startup").changed() {
                                    let result = self
                                        .core
                                        .get_profile_preferences(&row.profile_name)
                                        .and_then(|(revision, mut preferences)| {
                                            preferences.park.connect_on_startup = toggle;
                                            self.core
                                                .save_profile_preferences(&row.profile_name, revision, &preferences)
                                                .map(|_| ())
                                        });
                                    match audit::observe(result, "gui", "park_list", file!(), line!()) {
                                        Ok(()) => self.reload_profiles(),
                                        Err(error) => self
                                            .log(LogLevel::Error, format!("Could not save startup flag: {error}")),
                                    }
                                    ui.close();
                                }
                            });
                        }
                        crate::buttons::Button::new(crate::icons::PALETTE, tr("Edit tag")).anchor("menu.park_list.edit_tag").stays_open().menu(ui, |ui| {
                            ui.label(tr("Host tag (travels with this profile)"));
                            let tag_text = self.park_tag_drafts.entry(row.id.clone()).or_insert_with(|| row.tag.clone().unwrap_or_default());
                            let tag_editor = ui.scope(|ui| {
                                // Menus drop every outline, which would hide the field.
                                let border = Stroke::new(1.0, t.field_border);
                                ui.visuals_mut().widgets.inactive.bg_stroke = border;
                                ui.visuals_mut().widgets.hovered.bg_stroke = border;
                                crate::automation::field(ui.text_edit_singleline(tag_text), "profiles.tag")
                            }).inner;
                            tag_editor.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr!("Host tag for {}", row.profile_name)));
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SAVE, tr("Save tag"))), "app.menus.park_list.save_tag").clicked() {
                                let tag = self.park_tag_drafts.get(&row.id).map(|value| value.trim().to_owned()).unwrap_or_default();
                                if row.unsaved {
                                    self.form.preferences.park.tag = (!tag.is_empty()).then_some(tag);
                                } else {
                                    let result = self.core.get_profile_preferences(&row.profile_name).and_then(|(revision, mut preferences)| {
                                        preferences.park.tag = (!tag.is_empty()).then_some(tag);
                                        self.core.save_profile_preferences(&row.profile_name, revision, &preferences).map(|_| ())
                                    });
                                    match audit::observe(result, "gui", "park_list", file!(), line!()) {
                                        Ok(()) => self.reload_profiles(),
                                        Err(error) => self.log(LogLevel::Error, format!("Could not save host tag: {error}")),
                                    }
                                }
                                ui.close();
                            }
                        });
                        if !row.unsaved {
                            ui.separator();
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::TRASH, tr("Delete profile…"))), "app.menus.park_list.delete_profile").clicked() {
                                self.delete_request = vec![title.clone()];
                                ui.close();
                            }
                        }
                    });
                }
            }).anchor(ui, "profiles.list");
    }

    
}

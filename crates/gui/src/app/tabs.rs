use crate::automation::Area as _;
use crate::i18n::{mark, tr};
use super::*;

impl BrosshApp {
    pub(super) fn editor(&mut self, ui: &mut Ui, t: &Tokens) {
        let body_fill = t.card;
        let border = Stroke::new(1.0, t.card_border);
        let selected = self.tab_strip(ui, t);
        let height = ui.available_height();
        let log_height = self.log_height.min((height - 150.0).max(LOG_CLOSED)).min(if height < 400.0 { 72.0 } else { height });
        let spacing = ui.spacing().item_spacing.y;
        let body_height = (height - log_height - 5.0 - 2.0 * spacing).max(120.0);
        let bar = self.has_actions();
        let margin = 8;
        let inner = body_height - 2.0 * (f32::from(margin) + 1.0);
        let content_height = (inner - if bar { 28.0 + spacing * 2.0 + 6.0 } else { 0.0 }).max(48.0);
        let body = Frame::new()
            .fill(body_fill)
            .stroke(border)
            .corner_radius(CornerRadius {
                nw: 0,
                ne: t.radius_sm as u8,
                sw: t.radius_sm as u8,
                se: t.radius_sm as u8,
            })
            .inner_margin(Margin::same(margin))
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(ui.available_width(), content_height));
                ui.set_max_height(inner);


                egui::ScrollArea::vertical()
                    .id_salt(("tab-body", self.tab as usize))
                    .auto_shrink([false, false])
                    .max_height(content_height)
                    .show(ui, |ui| {
                        self.tab_body(ui, t);
                    }).anchor(ui, "editor.body");
                if bar { ui.separator(); self.profile_actions(ui, t); }
            });

        let rect = body.response.rect;
        crate::classic::bevel(ui, rect, false);
        if let Some(tab) = selected.filter(|r| (r.bottom() - rect.top()).abs() <= 5.0) {
            ui.painter().rect_filled(egui::Rect::from_min_max(
                egui::pos2(tab.left()+2.0, tab.bottom()-2.0),
                egui::pos2(tab.right()-2.0, rect.top()+2.0)), 0.0, t.card);
        }
        let (_, grip) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 5.0), Sense::drag());
        crate::automation::mark(&grip, "status.log.resize");
        if grip.on_hover_cursor(egui::CursorIcon::ResizeVertical).dragged() {
            self.log_height = (log_height - ui.input(|i| i.pointer.delta().y)).clamp(32.0, (height - 150.0).max(32.0));
        }
        self.log_preview(ui, t, log_height);
    }

    pub(super) fn find_smb_shares_on_network(&mut self, at: Option<usize>) {
        let form = at.map_or(&self.form, |at| &self.form.logins[at]);
        let saved = form.original.clone().filter(|_| !self.form.differs_from(&self.baseline));
        let (username, password, workgroup) = match saved.map(|name| self.core.smb_credentials(&name)) {
            Some(Ok(credentials)) => credentials,
            Some(Err(error)) => {
                self.log(LogLevel::Error, format!("SMB credentials: {error}"));
                return;
            }
            None => {
                let smb = &form.preferences.smb;
                let username = if smb.use_profile_auth || smb.username.is_empty() {
                    form.user.clone()
                } else {
                    smb.username.clone()
                };
                let password = if smb.use_profile_auth { &form.password } else { &form.smb_password };
                (username, zeroize::Zeroizing::new(password.clone()), smb.workgroup.trim().to_owned())
            }
        };
        self.core.notify(UiEvent::OpenSmbDiscovery { address: String::new(), username, password, workgroup });
    }

    fn tab_strip(&mut self, ui: &mut Ui, t: &Tokens) -> Option<egui::Rect> {
        use EditorTab::*;
        let mut selected = None;
        const GROUPS: &[(&str, &[EditorTab])] = &[
            (mark("Login"), &[Login]), (mark("Options"), &[Options]), (mark("Terminal"), &[Terminal]), ("SSH", &[Ssh]),
            (mark("Tunnels"), &[C2s, S2c]), (mark("Files"), &[Sftp]),
            (mark("Unlock"), &[Unlock]), (mark("Notes"), &[Notes]),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            ui.set_row_height(25.0);
            ui.spacing_mut().button_padding.x = 7.0;
            for &(label, tabs) in GROUPS {
                let active = tabs.contains(&self.tab);
                let tab = {
                    let mut caption = RichText::new(tr(label)).color(t.text);
                    if active { caption = caption.font(theme::semibold(13.0)).color(t.accent); }
                    let height = if active { 25.0 } else { 22.0 };
                    ui.add(egui::Button::new(caption).selected(active).fill(t.chrome).min_size(egui::vec2(48.0, height)))
                };
                crate::automation::mark(&tab, &format!("tabs.{}", label.to_ascii_lowercase()));
                crate::classic::bevel(ui, tab.rect, false);
                if active {
                    selected = Some(tab.rect);
                    let r = tab.rect.shrink(2.0);
                    ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(r.width(), 2.0)), 0.0, egui::Color32::from_rgb(0,128,128));
                }
                if tab.clicked() && !active {
                    self.tab = tabs[0];
                }
            }
            crate::help::link(ui);
        });
        if let Some((_, tabs)) = GROUPS.iter().find(|(_, tabs)| tabs.contains(&self.tab) && tabs.len() > 1) {
            ui.horizontal_wrapped(|ui| {
                for &tab in *tabs {
                    let name = match tab {
                        C2s => tr("Local · client to server"),
                        S2c => tr("Remote · server to client"),
                        _ => tab.label(),
                    };
                    let direction = ui.selectable_value(&mut self.tab, tab, name);
                    crate::automation::mark(&direction, if tab == C2s { "tunnels.local" } else { "tunnels.remote" });
                }
            });
        }
        selected
    }

    pub(super) fn paste_into(&mut self, ctx: &egui::Context, target: login_tab::PasteTarget, text: String) {
        use login_tab::PasteTarget;
        match target {
            PasteTarget::Rdp | PasteTarget::Vnc => {
                let kind = if target == PasteTarget::Rdp { ServiceKind::Rdp } else { ServiceKind::Vnc };
                // Another one of a kind that is there already gets a line of its own.
                let form = crate::services_ui::add(&mut self.form, Some(kind));
                // The copied text says who logs in.
                if kind == ServiceKind::Rdp { form.preferences.rdp.username.clear(); }
                if kind == ServiceKind::Rdp {
                    crate::rdp_tab::paste(form, &text);
                    let rdp = &mut form.preferences.rdp;
                    if !rdp.username.trim().is_empty() { rdp.use_profile_auth = false; }
                    rdp.remember_login |= !form.rdp_password.is_empty();
                } else {
                    crate::vnc_tab::paste(form, &text);
                    form.preferences.vnc.remember_login |= !form.vnc_password.is_empty();
                }
                (form.open_service, form.scroll_to_service) = (Some(kind), true);
                let host = form.host.clone();
                if self.form.host.trim().is_empty() { self.form.host = host; }
                self.tab = EditorTab::Login;
                ctx.request_repaint();
            }
            PasteTarget::Telnet => {
                let parsed = vault_core::paste_parser::parse_connection(&text);
                self.telnet_dialog = Some(TelnetDialog {
                    host: parsed.host.unwrap_or_default(),
                    port: parsed.port.unwrap_or(23).to_string(),
                });
            }
        }
    }

    pub(super) fn login_link(&mut self, ctx: &egui::Context, link: LoginLink) {
        match link {
            LoginLink::ClientKeyManager => self.keys_open = true,
            LoginLink::ProxySettings => self.proxy = Some(crate::proxy_ui::ProxyDialog::open(&self.core, self.form.original.as_deref(), Some(&self.form.preferences))),
            LoginLink::HostKeyManager => self.host_keys_open = true,
            LoginLink::PasteInto(target, text) => self.paste_into(ctx, target, text),
        }
    }

    pub(super) fn tab_body(&mut self, ui: &mut Ui, t: &Tokens) {
        match self.tab {
            EditorTab::Login => {
                // Lines of a readable length: the buttons stay near what they belong to.
                ui.set_max_width(ui.available_width().min(860.0));
                let keys = self.core.keys();
                if self.form.auth == AuthMethod::PublicKey && self.form.preferences.uses_ssh(&self.form.user) {
                    match self
                        .form
                        .key_id
                        .as_deref()
                        .and_then(|id| keys.iter().find(|k| k.id == id))
                    {
                        None => {
                            crate::automation::problem(&ui.colored_label(t.danger, tr("Client key is missing on this machine. Choose a key in Client key manager before connecting.")));
                        }
                        Some(key)
                            if self.core.key_is_encrypted(&key.id).unwrap_or(false)
                                && !self.core.key_is_unlocked(&key.id) =>
                        {
                            ui.label(tr!("Client key '{}': locked. Connecting will ask for its passphrase.", key.name));
                        }
                        _ => {}
                    }
                }
                if let Some(link) = login_tab::ui(ui, t, &mut self.form, &self.profiles) { self.login_link(ui.ctx(), link); }
                ui.add_space(4.0);
                use crate::services_ui::Ssh;
                let (sessions, pending) = (self.core.sessions(), self.pending_connects.clone());
                let state = |name: Option<&str>| match name {
                    Some(name) if sessions.iter().any(|s| s.profile.name == name && !s.session.is_closed()) => Ssh::Connected,
                    Some(name) if pending.iter().any(|p| p == name) => Ssh::Connecting,
                    _ => Ssh::Idle,
                };
                if let Some((at, action)) = crate::services_ui::ui(ui, t, &mut self.form, &self.baseline, &keys, &self.profiles, &state) { self.service_action(ui.ctx(), at, action); }
            }
            EditorTab::C2s => forward_tabs::ui(
                ui,
                t,
                &self.core,
                &mut self.form,
                forward_tabs::Direction::C2s,
            ),
            EditorTab::S2c => forward_tabs::ui(
                ui,
                t,
                &self.core,
                &mut self.form,
                forward_tabs::Direction::S2c,
            ),
            EditorTab::Options => options_tab::ui(ui, t, &self.core, &mut self.form),
            EditorTab::Terminal => {
                terminal_tab::ui(ui, t, &mut self.form);
                if ui.data_mut(|d| d.remove_temp::<bool>(terminal_tab::open_recordings_id())).unwrap_or(false) {
                    let folder = crate::record::folder_of(&self.core.paths.recordings(), self.form.original.as_deref().unwrap_or(&self.form.name));
                    if folder.is_dir() {
                        if let Err(e) = self.core.open_local_path(&folder.to_string_lossy()) { self.log(LogLevel::Error, e); }
                    } else { self.log(LogLevel::Info, "No session of this server has been recorded yet."); }
                }
            }
            EditorTab::Ssh => crate::ssh_tab::ui(ui, t, &mut self.form),
            EditorTab::Notes => notes_tab::ui(ui, t, &mut self.form),
            EditorTab::About => {
                about_tab::ui_with_updates(
                    ui,
                    t,
                    &self.core,
                    &self.settings.update_feed_url,
                    &self.update_ui,
                );
            }
            EditorTab::Unlock => {
                if crate::unlock_tab::ui(ui, t, &mut self.form) {
                    self.open_remote_unlock_from_profile();
                }
            }
            EditorTab::Sftp => crate::sftp_tab::ui(ui, t, &self.core, &mut self.form),
        }
    }



}

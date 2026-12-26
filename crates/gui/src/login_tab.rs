







use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::tr;
use egui::{RichText, Ui};
use vault_core::AuthMethod;

use crate::app::ProfileForm;
use crate::key_index::KeyEntry;
use crate::theme::Tokens;
use crate::widgets::group_box;


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginLink {
    ProxySettings,
    HostKeyManager,
    ClientKeyManager,
    PasteInto(PasteTarget, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteTarget {
    Rdp,
    Vnc,
    Telnet,
}

impl PasteTarget {
    fn from_scheme(scheme: Option<vault_core::paste_parser::Scheme>) -> Option<Self> {
        use vault_core::paste_parser::Scheme;
        match scheme {
            Some(Scheme::Rdp) => Some(Self::Rdp),
            Some(Scheme::Vnc) => Some(Self::Vnc),
            Some(Scheme::Telnet) => Some(Self::Telnet),
            _ => None,
        }
    }

    fn from_prefix(text: &str) -> Option<Self> {
        let text = text.trim_start();
        [("rdp://", Self::Rdp), ("vnc://", Self::Vnc), ("telnet://", Self::Telnet)]
            .into_iter()
            .find(|(prefix, _)| text.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix)))
            .map(|(_, target)| target)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Telnet => "Telnet",
        }
    }

    fn prompt(self) -> String {
        match self {
            Self::Telnet => tr("That looks like Telnet — open it in a Telnet session?").into(),
            other => tr!("That looks like {0} — add {0} to this server?", other.name()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteField {
    Host,
    Port,
    User,
    Password,
    TotpSecret,
    PortKnock,
}

#[derive(Clone)]
struct FilledField {
    field: PasteField,
    before: String,
    after: String,
    source: String,
}

#[derive(Clone, Default)]
pub struct PasteFill {
    fields: Vec<FilledField>,
}

impl Drop for PasteFill {
    fn drop(&mut self) {
        for filled in &mut self.fields {
            zeroize::Zeroize::zeroize(&mut filled.before);
            zeroize::Zeroize::zeroize(&mut filled.after);
            zeroize::Zeroize::zeroize(&mut filled.source);
        }
    }
}

fn slot(form: &mut ProfileForm, field: PasteField) -> &mut String {
    match field {
        PasteField::Host => &mut form.host,
        PasteField::Port => &mut form.port,
        PasteField::User => &mut form.user,
        PasteField::Password => &mut form.password,
        PasteField::TotpSecret => &mut form.preferences.login.totp_secret,
        PasteField::PortKnock => &mut form.preferences.port_knock.ports,
    }
}

impl PasteFill {
    fn live(&self, form: &mut ProfileForm) -> bool {
        self.fields.iter().any(|f| *slot(form, f.field) == f.after)
    }

    fn undo(&self, form: &mut ProfileForm) {
        for filled in &self.fields {
            let value = slot(form, filled.field);
            if *value == filled.after {
                *value = filled.before.clone();
            }
        }
    }

    pub fn source(&self, field: PasteField, current: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|f| f.field == field && f.after == current)
            .map(|f| f.source.as_str())
    }
}

fn source_line(text: &str, value: &str, secret: bool) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| line.contains(value))
        .map(|line| if secret { line.replace(value, "••••••") } else { line.to_owned() });
    let Some(line) = line else {
        return tr("not in the pasted text (default)").into();
    };
    if line.chars().count() > 80 {
        line.chars().take(79).chain(['…']).collect()
    } else {
        line
    }
}

fn hover_source(form: &ProfileForm, field: PasteField, current: &str) -> Option<String> {
    form.paste_fill
        .as_ref()
        .and_then(|fill| fill.source(field, current))
        .map(|source| tr!("Filled from paste: {source}", source))
}

fn apply_paste(form: &mut ProfileForm, text: &str, parsed: vault_core::paste_parser::ParsedConnection) {
    let mut fill = PasteFill::default();
    let mut put = |form: &mut ProfileForm, field: PasteField, value: Option<String>| {
        let Some(value) = value else { return };
        let target = slot(form, field);
        let blank = match field {
            PasteField::Password => target.is_empty(),
            _ => target.trim().is_empty(),
        };
        if !blank {
            return;
        }
        fill.fields.push(FilledField {
            field,
            before: std::mem::replace(target, value.clone()),
            source: source_line(text, &value, field == PasteField::Password),
            after: value,
        });
    };
    put(form, PasteField::Host, parsed.host);
    put(form, PasteField::Port, parsed.port.map(|p| p.to_string()));
    put(form, PasteField::User, parsed.user);
    if !form.password_stored {
        put(form, PasteField::Password, parsed.password);
    }
    put(form, PasteField::TotpSecret, parsed.totp_secret);
    if !parsed.port_knock.is_empty() {
        let ports = parsed
            .port_knock
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(",");
        put(form, PasteField::PortKnock, Some(ports));
        form.preferences.port_knock.enabled = true;
    }
    if !fill.fields.is_empty() {
        form.paste_fill = Some(fill);
    }
}

fn paste_banner(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm) -> Option<LoginLink> {
    let mut link = None;
    if let Some((target, text)) = form.paste_switch.clone() {
        ui.horizontal(|ui| {
            ui.colored_label(t.text_dim, target.prompt());
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PLUS, if target == PasteTarget::Telnet { tr("Open Telnet…").to_owned() } else { tr!("Add {}", target.name()) })), "login.paste.open").clicked() {
                link = Some(LoginLink::PasteInto(target, text.to_string()));
                form.paste_switch = None;
            }
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::XMARK, tr("Dismiss"))), "login.paste.dismiss").clicked() {
                form.paste_switch = None;
            }
        });
    }
    if let Some(count) = form.paste_fill.as_ref().map(|f| f.fields.len()) {
        ui.horizontal(|ui| {
            ui.colored_label(t.text_dim, tr!("Filled {n} field from the pasted text." | "Filled {n} fields from the pasted text." % count));
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::UNDO, tr("Undo paste"))), "login.paste.undo").clicked() {
                if let Some(fill) = form.paste_fill.take() {
                    fill.undo(form);
                }
            }
        });
    }
    link
}




const METHODS: [AuthMethod; 5] = [
    AuthMethod::None,
    AuthMethod::Password,
    AuthMethod::PublicKey,
    AuthMethod::Agent,
    AuthMethod::KeyboardInteractive,
];

fn method_label(method: &AuthMethod) -> &'static str {
    match method {
        AuthMethod::None => tr("None"),
        AuthMethod::Password => tr("Password"),
        AuthMethod::PublicKey => tr("Key"),
        AuthMethod::Agent => tr("SSH agent"),
        AuthMethod::KeyboardInteractive => tr("Keyboard-interactive"),
    }
}

const ROW_GAP: f32 = 2.0;

/// Text that names a server goes to the login, unless the cursor is in the field of a service.
fn take_paste(ui: &mut Ui, form: &mut ProfileForm) {
    if form.in_service_field { return; }
    let mut notes = Vec::new();
    ui.input_mut(|input| {
        let mut keep = Vec::with_capacity(input.events.len());
        for event in std::mem::take(&mut input.events) {
            match event {
                egui::Event::Paste(text) => {
                    let parsed = vault_core::paste_parser::parse_connection(&text);
                    let target = PasteTarget::from_scheme(parsed.scheme).or_else(|| PasteTarget::from_prefix(&text))
                        .or_else(|| crate::rdp_tab::is_rdp(&text).then_some(PasteTarget::Rdp));
                    if let Some(target) = target {
                        form.paste_switch = Some((target, zeroize::Zeroizing::new(text)));
                    } else if parsed.host.is_some()
                        || parsed.port.is_some()
                        || parsed.user.is_some()
                        || parsed.password.is_some()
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
    if let Some(fill) = form.paste_fill.take() {
        if fill.live(form) {
            form.paste_fill = Some(fill);
        }
    }
    for (text, parsed) in notes {
        apply_paste(form, &text, parsed);
    }
}

/// `user@host:port` typed as the address goes to the fields it belongs to.
fn split_address(form: &mut ProfileForm) {
    let address = form.host.trim().to_owned();
    let address = address.strip_prefix("ssh://").unwrap_or(&address).trim_end_matches('/');
    let (user, rest) = match address.rsplit_once('@') { Some((user, rest)) => (Some(user), rest), None => (None, address) };
    // More than one colon without brackets is an IPv6 address.
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) if (host.starts_with('[') && host.ends_with(']') || !host.contains(':')) && port.parse::<u16>().is_ok_and(|p| p > 0) => (host, Some(port)),
        _ => (rest, None),
    };
    if host.is_empty() || user.is_some_and(str::is_empty) { return; }
    let host = if port.is_some() { host.trim_start_matches('[').trim_end_matches(']') } else { host };
    let (user, port, host) = (user.map(str::to_owned), port.map(str::to_owned), host.to_owned());
    if let Some(user) = user { form.user = user; }
    if let Some(port) = port { form.port = port; }
    form.host = host;
}

/// The address of the server and the name it has in the list.
pub fn ui(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm, profiles: &[vault_core::Profile]) -> Option<LoginLink> {
    take_paste(ui, form);
    let banner = paste_banner(ui, t, form);
    group_box(ui, "", t.card, |ui| {
        address(ui, form, profiles);
        row(ui, tr("Name"), |ui, id| {
            let name = ui.add(egui::TextEdit::singleline(&mut form.name).hint_text(tr("Same as the address")).desired_width(ui.available_width())).labelled_by(id);
            crate::automation::mark(&name, "login.name");
            crate::classic::bevel(ui, name.rect, true);
        });
    });
    banner
}

/// What else is set for SSH, in words.
pub fn ssh_extras(form: &ProfileForm) -> Vec<&'static str> {
    let p = &form.preferences;
    // Of the network one more login has nothing of its own.
    if form.is_login { return if p.login.totp_secret.trim().is_empty() { Vec::new() } else { vec![tr("two-factor code")] }; }
    [(p.proxy.is_some(), tr("own proxy")), (!p.login.totp_secret.trim().is_empty(), tr("two-factor code")),
        (p.port_knock.enabled, tr("port knocking")), (p.login.obfuscation_enabled, tr("obfuscation"))]
        .into_iter().filter_map(|(on, name)| on.then_some(name)).collect()
}

/// The settings of the SSH line.
pub fn ssh_fields(ui: &mut Ui, form: &mut ProfileForm) -> Option<LoginLink> {
    let mut link = None;
    row(ui, tr("Port"), |ui, id| {
        let trimmed = form.port.trim();
        let invalid = !trimmed.is_empty() && trimmed.parse::<u16>().map_or(true, |p| p == 0);
        let t = Tokens::get(ui.ctx());
        let response = ui.add(
            egui::TextEdit::singleline(&mut form.port)
                .hint_text("22")
                .desired_width(64.0)
                .text_color(if invalid { t.danger } else { ui.visuals().text_color() }),
        );
        crate::automation::mark(&response, "login.ssh.port");
        crate::classic::bevel(ui, response.rect, true);
        let source = hover_source(form, PasteField::Port, &form.port);
        response.labelled_by(id).on_hover_text(if invalid {
            tr("Port must be a number 1–65535.").to_owned()
        } else {
            source.unwrap_or_else(|| tr("Blank uses the standard SSH port, 22.").into())
        });
    });
    if form.auth == AuthMethod::Password {
        crate::automation::check(crate::classic::checkbox(ui, &mut form.preferences.login.kbdi_fallback, tr("Retry as keyboard-interactive")), "login.ssh.kbdi_fallback")
            .on_hover_text(tr("If password auth is rejected, retry as keyboard-interactive with the same password (for servers that gate password behind a kbdi 2FA prompt)."));
    }
    if matches!(form.auth, AuthMethod::Password | AuthMethod::KeyboardInteractive) {
        let store = crate::automation::check(crate::classic::checkbox(ui, &mut form.store_password, tr("Save the password in the vault")), "login.ssh.store_password")
            .on_hover_text(tr("Encrypted with the master password; never written in clear."));
        if store.changed() && !form.store_password { zeroize::Zeroize::zeroize(&mut form.password); }
    }
    if form.auth == AuthMethod::PublicKey {
        row(ui, tr("Certificate"), |ui, id| {
            crate::automation::field(ui.add(egui::TextEdit::singleline(&mut form.certificate).hint_text(tr("Optional OpenSSH certificate")).desired_width(ui.available_width())), "login.ssh.certificate").labelled_by(id);
        });
    }
    ui.horizontal_wrapped(|ui| {
        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::KEY, tr("Client key manager"))), "login.ssh.keys").clicked() { link = Some(LoginLink::ClientKeyManager); }
        if form.is_login { return; }
        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::GEAR, tr("Proxy settings"))), "login.ssh.proxy").clicked() { link = Some(LoginLink::ProxySettings); }
        if crate::automation::named(ui.add_enabled(crate::host_keys_ui::AVAILABLE, crate::buttons::Button::new(crate::icons::SHIELD, tr("Host key manager"))), "login.ssh.host_keys").clicked() { link = Some(LoginLink::HostKeyManager); }
    });
    let configured = !form.preferences.login.totp_secret.trim().is_empty();
    let totp = egui::CollapsingHeader::new(if configured { tr("Two-factor authentication · configured") } else { tr("Two-factor authentication") })
        .id_salt(("login-totp", &form.original))
        .show(ui, |ui| two_factor(ui, form));
    crate::automation::mark(&totp.header_response, "login.ssh.two_factor");
    if form.is_login {
        ui.weak(tr("Proxy, port knocking and the other pages are the same for all logins of this server."));
        return link;
    }
    let configured = form.preferences.port_knock.enabled || form.preferences.login.obfuscation_enabled;
    let network = egui::CollapsingHeader::new(if configured { tr("Network options · enabled") } else { tr("Network options") })
        .id_salt(("login-network", &form.original))
        .default_open(configured)
        .show(ui, |ui| network_options(ui, form));
    crate::automation::mark(&network.header_response, "login.ssh.network");
    link
}

#[derive(Clone, Default)]
struct AutocompleteState {
    selected: Option<usize>,
    closed: bool,
    popup_rect: Option<egui::Rect>,
}

fn matches_filter(value: &str, filter: &str) -> bool {
    value.to_lowercase().contains(&filter.to_lowercase())
}

fn host_suggestions<'a>(profiles: &'a [vault_core::Profile], filter: &str) -> Vec<(&'a str, &'a str)> {
    let mut hosts = std::collections::HashSet::new();
    profiles.iter().filter_map(|profile| {
        let host = profile.host.trim();
        if host.is_empty() || !matches_filter(host, filter) || !hosts.insert(host.to_lowercase()) {
            None
        } else {
            Some((host, profile.user.trim()))
        }
    }).collect()
}

fn user_suggestions<'a>(profiles: &'a [vault_core::Profile], filter: &str) -> Vec<(&'a str, &'a str)> {
    let mut users = std::collections::HashSet::new();
    profiles.iter().filter_map(|profile| {
        let user = profile.user.trim();
        if profile.host.trim().is_empty() || user.is_empty() || !matches_filter(user, filter) || !users.insert(user) {
            None
        } else {
            Some((user, ""))
        }
    }).collect()
}

fn autocomplete_keys(ui: &mut Ui, id: egui::Id, count: usize) -> Option<usize> {
    let state_id = id.with("autocomplete");
    let mut state = ui.data_mut(|data| data.get_temp::<AutocompleteState>(state_id).unwrap_or_default());
    let focused = ui.memory(|memory| memory.has_focus(id));
    let mut accepted = None;
    let over_popup = ui.ctx().pointer_interact_pos().is_some_and(|pos| state.popup_rect.is_some_and(|rect| rect.contains(pos)));
    if !focused && !over_popup {
        state = AutocompleteState::default();
    } else if focused {
        if state.selected.is_some_and(|index| index >= count) {
            state.selected = None;
        }
        ui.input_mut(|input| {
            if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                state.closed = true;
                state.selected = None;
            } else if count > 0 && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                state.closed = false;
                state.selected = Some(state.selected.map_or(0, |index| (index + 1) % count));
            } else if count > 0 && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                state.closed = false;
                state.selected = Some(state.selected.map_or(count - 1, |index| (index + count - 1) % count));
            } else if !state.closed && state.selected.is_some() && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                accepted = state.selected;
                state.closed = true;
                state.selected = None;
            }
        });
    }
    ui.data_mut(|data| data.insert_temp(state_id, state));
    accepted
}

fn autocomplete_popup(ui: &mut Ui, response: &egui::Response, suggestions: &[(&str, &str)], accepted: Option<usize>) -> Option<usize> {
    let state_id = response.id.with("autocomplete");
    let mut state = ui.data_mut(|data| data.get_temp::<AutocompleteState>(state_id).unwrap_or_default());
    if response.changed() {
        state.closed = false;
        state.selected = None;
    }
    let mut chosen = accepted;
    let over_popup = ui.ctx().pointer_interact_pos().is_some_and(|pos| state.popup_rect.is_some_and(|rect| rect.contains(pos)));
    if (response.has_focus() || over_popup) && !state.closed && !suggestions.is_empty() {
        let popup = egui::Area::new(response.id.with("suggestions"))
            .order(egui::Order::Foreground)
            .fixed_pos(response.rect.left_bottom())
            .show(ui.ctx(), |ui| {
                let t = crate::theme::Tokens::get(ui.ctx());
                let mut frame = crate::dialogs::frame(ui.ctx()).inner_margin(egui::Margin::same(8));
                frame = frame.inner_margin(1.0).fill(t.field).stroke(egui::Stroke::new(1.0, t.text));
                crate::classic::list_selection(ui, &t);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().interact_size.y = 18.0;
                frame.show(ui, |ui| {
                    ui.set_min_width((response.rect.width() - 4.0).max(0.0));
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        for (index, (value, user)) in suggestions.iter().enumerate() {
                            let label = if user.is_empty() { value.to_string() } else { format!("{value} — {user}") };
                            if crate::automation::named(ui.selectable_label(state.selected == Some(index), label), &format!("login.suggestion.{:x}", crate::automation::key((value,user)))).clicked() {
                                chosen = Some(index);
                            }
                        }
                    }).anchor(ui, "login.ssh.key.list");
                });
            });
        state.popup_rect = Some(popup.response.rect);
    }
    if chosen.is_some() {
        state.closed = true;
        state.selected = None;
    }
    ui.data_mut(|data| data.insert_temp(state_id, state));
    chosen
}

fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui, egui::Id)) {
    ui.horizontal(|ui| {
        let id = crate::widgets::form_label(ui, label);
        add(ui, id);
    });
    ui.add_space(ROW_GAP);
}

fn address(ui: &mut Ui, form: &mut ProfileForm, profiles: &[vault_core::Profile]) {
    row(ui, tr("Address"), |ui, id| {
        let t = Tokens::get(ui.ctx());
        let invalid = form.host.chars().any(char::is_whitespace);
        let suggestions = host_suggestions(profiles, &form.host);
        let field_id = ui.make_persistent_id("login-host");
        let selected = autocomplete_keys(ui, field_id, suggestions.len());
        let response = ui.add(
            egui::TextEdit::singleline(&mut form.host)
                .id(field_id)
                .hint_text(tr("Host name or IP; user@host:port works too"))
                .desired_width(ui.available_width())
                .text_color(if invalid { t.danger } else { ui.visuals().text_color() }),
        );
        crate::automation::mark(&response, "login.address");
        crate::classic::bevel(ui, response.rect, true);
        if form.focus_host {
            // The click that led here can still take the cursor away.
            if response.has_focus() { form.focus_host = false; } else { response.request_focus(); }
        }
        if let Some(index) = autocomplete_popup(ui, &response, &suggestions, selected) {
            form.host = suggestions[index].0.to_owned();
            if !suggestions[index].1.is_empty() {
                form.user = suggestions[index].1.to_owned();
            }
            let user = user_field(ui, form);
            ui.memory_mut(|memory| memory.request_focus(user));
        } else if response.lost_focus() {
            split_address(form);
        }
        let source = hover_source(form, PasteField::Host, &form.host);
        response.labelled_by(id).on_hover_text(if invalid {
            tr("The address must be a host name or IP without spaces.").to_owned()
        } else {
            source.unwrap_or_else(|| tr("Host name or IP address of the server.").into())
        });
    });
}

fn network_options(ui: &mut Ui, form: &mut ProfileForm) {
    crate::automation::check(crate::classic::checkbox(ui, 
            &mut form.preferences.login.obfuscation_enabled,
            tr("Enable obfuscation"),
        ), "login.ssh.obfuscation")
        .on_hover_text(tr("Compatible legacy stream obfuscation; the server must support it."));
    crate::automation::check(crate::classic::checkbox(ui, &mut form.preferences.port_knock.enabled, tr("Enable port knocking")), "login.ssh.knock");
    if form.preferences.port_knock.enabled {
        row(ui, tr("Knock ports"), |ui, id| {
            crate::automation::field(ui.add(egui::TextEdit::singleline(&mut form.preferences.port_knock.ports)
                .hint_text("7000, 8000, 9000")
                .desired_width(ui.available_width())), "login.ssh.knock.ports")
                .labelled_by(id);
        });
        row(ui, tr("Knock delay (ms)"), |ui, id| {
            crate::automation::named(ui.add(egui::DragValue::new(&mut form.preferences.port_knock.wait_ms)), "login.ssh.knock.delay")
                .labelled_by(id);
        });
    }
    if form.preferences.login.obfuscation_enabled {
        row(ui, tr("Transport"), |ui, id| {
            crate::automation::combo(egui::ComboBox::from_id_salt("obfuscation-kind")
                .selected_text(obfuscation_kind_label(
                    form.preferences.login.obfuscation_kind,
                ))
                .width(ui.available_width())
                .show_styled(ui, |ui| {
                    crate::automation::named(ui.selectable_value(
                        &mut form.preferences.login.obfuscation_kind,
                        vault_core::ObfuscationKind::None,
                        tr("None (plain)"),
                    ), "login.ssh.obfuscation.none");
                    crate::automation::named(ui.selectable_value(
                        &mut form.preferences.login.obfuscation_kind,
                        vault_core::ObfuscationKind::Legacy,
                        tr("Legacy (RC4)"),
                    ), "login.ssh.obfuscation.legacy");
                    crate::automation::named(ui.selectable_value(
                        &mut form.preferences.login.obfuscation_kind,
                        vault_core::ObfuscationKind::Obfs4,
                        tr("Obfs4 (XOR + padding)"),
                    ), "login.ssh.obfuscation.obfs4");
                }), "login.ssh.transport")
                .response
                .labelled_by(id);
        });
        row(ui, tr("Obfuscation keyword"), |ui, id| {
            crate::automation::field(ui.add(
                egui::TextEdit::singleline(&mut form.preferences.login.obfuscation_keyword)
                    .desired_width(ui.available_width()),
            ), "login.ssh.obfuscation.keyword")
            .labelled_by(id);
        });
    }
}

fn two_factor(ui: &mut Ui, form: &mut ProfileForm) {
    ui.separator();
    let id = ui.label(tr("TOTP secret (base32)")).id;
    ui.vertical(|ui| {
        crate::automation::field(ui.add(
            egui::TextEdit::singleline(&mut form.preferences.login.totp_secret)
                .password(!form.show_totp_secret)
                .desired_width(ui.available_width())
                .hint_text("e.g. JBSWY3DPEHPK3PXP"),
        ), "login.ssh.totp.secret")
        .labelled_by(id)
        .on_hover_text(
            tr("RFC 6238 base32 secret. When set, the current 6-digit code is shown inline."),
        );
        let secret = form.preferences.login.totp_secret.trim();
        if !secret.is_empty() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            match crate::totp::totp(secret, now) {
                Some(code) => {
                    ui.monospace(&code);
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::COPY, tr("Copy"))), "login.ssh.totp.copy").clicked() {
                        ui.ctx().copy_text(code);
                    }
                }
                None => {
                    let t = Tokens::get(ui.ctx());
                    crate::automation::problem(&ui.colored_label(t.danger, tr("This is not a valid base32 secret.")));
                }
            }
        }
    });
    crate::automation::check(crate::classic::checkbox(ui, &mut form.show_totp_secret, tr("Show TOTP secret")), "login.ssh.totp.visibility");
}

fn obfuscation_kind_label(kind: vault_core::ObfuscationKind) -> &'static str {
    match kind {
        vault_core::ObfuscationKind::None => tr("None (plain)"),
        vault_core::ObfuscationKind::Legacy => tr("Legacy (RC4)"),
        vault_core::ObfuscationKind::Obfs4 => tr("Obfs4 (XOR + padding)"),
    }
}

/// The field for the user of SSH; the address leads to it.
fn user_field(ui: &Ui, form: &ProfileForm) -> egui::Id { if form.is_login { ui.make_persistent_id("login-user") } else { egui::Id::unique("login-user") } }

/// User, method and password or key of an SSH login, in one row if there is room.
pub fn ssh_login(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm, keys: &[KeyEntry], profiles: &[vault_core::Profile], focus: bool) {
    let who = |ui: &mut Ui, form: &mut ProfileForm, width: f32| {
        let id = ui.label(tr("User")).id;
        let invalid = form.user.chars().any(char::is_whitespace);
        let suggestions = user_suggestions(profiles, &form.user);
        let field_id = user_field(ui, form);
        let selected = autocomplete_keys(ui, field_id, suggestions.len());
        let response = ui.add(egui::TextEdit::singleline(&mut form.user).id(field_id).desired_width(width)
            .text_color(if invalid { t.danger } else { ui.visuals().text_color() }));
        crate::automation::mark(&response, "login.ssh.user");
        crate::classic::bevel(ui, response.rect, true);
        if focus { response.request_focus(); }
        if let Some(index) = autocomplete_popup(ui, &response, &suggestions, selected) { form.user = suggestions[index].0.to_owned(); }
        let source = hover_source(form, PasteField::User, &form.user);
        response.labelled_by(id).on_hover_text(if invalid { tr("Username must not contain spaces.").to_owned() } else { source.unwrap_or_else(|| tr("Login user on the remote host.").into()) });
        let method = egui::ComboBox::from_id_salt("login-method").selected_text(method_label(&form.auth)).width(96.0).show_styled(ui, |ui| {
            for m in METHODS {
                let label = method_label(&m);
                let path = format!("login.ssh.auth.{m:?}").to_ascii_lowercase();
                crate::automation::named(ui.selectable_value(&mut form.auth, m, label), &path);
            }
        }).response;
        method.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, tr("Sign in with")));
        crate::automation::mark(&method, "login.ssh.auth");
        method.on_hover_text(tr("Sign in with"));
    };
    let secret = |ui: &mut Ui, form: &mut ProfileForm| match form.auth {
        AuthMethod::Password | AuthMethod::KeyboardInteractive => {
            let hint = if !form.store_password { tr("Not saved, asked at every login") } else if form.password_stored { tr("Saved in the vault") } else { tr("Asked when connecting if empty") };
            let source = hover_source(form, PasteField::Password, &form.password);
            let field = egui::TextEdit::singleline(&mut form.password).password(!form.show_password).hint_text(hint).desired_width((ui.available_width() - 36.0).max(60.0));
            let response = ui.add(field);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Password")));
            crate::automation::mark(&response, "login.ssh.password");
            crate::classic::bevel(ui, response.rect, true);
            // A password that is entered is one to keep.
            if response.changed() && !form.password.is_empty() { form.store_password = true; }
            if let Some(source) = source { response.on_hover_text(source); }
            let reveal = ui.add(crate::buttons::Button::icon(if form.show_password { crate::icons::EYE_SLASH } else { crate::icons::EYE }, tr("Show password")).selected(form.show_password));
            if crate::automation::named(reveal, "login.ssh.show_password").clicked() {
                form.show_password = !form.show_password;
            }
        }
        AuthMethod::PublicKey => {
            let current = form.key_id.as_ref().and_then(|id| keys.iter().find(|k| &k.id == id)).map_or(tr("Choose a key…").into(), |k| k.name.clone());
            let choice = egui::ComboBox::from_id_salt("login-key").selected_text(current).width(ui.available_width()).show_styled(ui, |ui| {
                if keys.is_empty() { ui.label(RichText::new(tr("No keys; create one in the Client key manager, in the settings of this line.")).color(t.text_faint)); }
                for k in keys { crate::automation::named(ui.selectable_value(&mut form.key_id, Some(k.id.clone()), format!("{} ({})", k.name, k.algorithm)), &format!("login.ssh.key.{:x}", crate::automation::key(&k.id))); }
            }).response;
            choice.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, tr("Client key")));
            crate::automation::mark(&choice, "login.ssh.key");
        }
        AuthMethod::None | AuthMethod::Agent => {}
    };
    if ui.available_width() >= 520.0 {
        ui.horizontal(|ui| { who(ui, form, 150.0); secret(ui, form); });
    } else {
        ui.horizontal(|ui| { let width = (ui.available_width() - 160.0).max(60.0); who(ui, form, width) });
        ui.horizontal(|ui| secret(ui, form));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn matching_is_case_insensitive_and_finds_substrings() {
        assert!(matches_filter("Prod.Example.com", "EXAMPLE"));
        assert!(matches_filter("Prod.Example.com", "prod"));
        assert!(matches_filter("Prod.Example.com", ""));
        assert!(!matches_filter("Prod.Example.com", "staging"));
    }

    #[test]
    fn autocomplete_accepts_host_with_keyboard_and_click() {
        for keyboard in [true, false] {
            let mut saved = ProfileForm::new(&crate::settings::Settings::default());
            saved.name = "saved".into();
            saved.host = "server.example".into();
            saved.user = "alice".into();
            let profiles = vec![saved.to_profile().unwrap().0];
            let mut form = ProfileForm::new(&crate::settings::Settings::default());
            let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
                let theme = Tokens::get(ui.ctx());
                super::ui(ui, &theme, &mut form, &profiles);
            });
            harness.run();
            harness.get_by_label("Address").click();
            harness.run();
            if keyboard {
                harness.key_press(egui::Key::ArrowDown);
                harness.run();
                harness.key_press(egui::Key::Enter);
            } else {
                harness.get_by_label("server.example — alice").click();
            }
            harness.run();
            drop(harness);
            assert_eq!(form.host, "server.example", "keyboard={keyboard}");
            assert_eq!(form.user, "alice");
        }
    }

    #[test]
    fn certificate_survives_form_round_trip() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.name = "server".into();
        form.host = "example.com".into();
        form.user = "alice".into();
        form.auth = AuthMethod::PublicKey;
        form.key_id = Some("key".into());
        form.certificate = "ssh-ed25519-cert-v01@openssh.com test".into();
        let (profile, _) = form.to_profile().unwrap();
        assert_eq!(ProfileForm::edit(&profile).certificate, form.certificate);
    }

    #[test]
    fn pasted_connection_note_fills_blank_fields_and_preserves_existing_values() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
            let theme = Tokens::get(ui.ctx());
            super::ui(ui, &theme, &mut form, &[]);
        });
        harness.run();
        harness.event(egui::Event::Paste(
            "ssh://root@box.example:2222 password: secret".into(),
        ));
        harness.run();
        drop(harness);
        assert_eq!(form.host, "box.example");
        assert_eq!(form.port, "2222");
        assert_eq!(form.user, "root");
        assert_eq!(form.password, "secret");
        form.password.clear();
        let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
            let theme = Tokens::get(ui.ctx());
            super::ui(ui, &theme, &mut form, &[]);
        });
        harness.run();
        harness.event(egui::Event::Paste(
            "ssh://other@other.example:2200 password: new-secret".into(),
        ));
        harness.run();
        drop(harness);
        assert_eq!(form.host, "box.example");
        assert_eq!(form.port, "2222");
        assert_eq!(form.user, "root");
        assert_eq!(form.password, "new-secret");
    }

    #[test]
    fn pasted_prose_does_not_fill_credentials() {
        for text in [
            "Host: node.example\nThe password is below; your login is in the attachment.",
            "Host: node.example\nPassword: is below\nLogin: see attachment",
            "Host: node.example\nThank you\nadmin\nS3cret!",
        ] {
            let mut form = ProfileForm::new(&crate::settings::Settings::default());
            let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
                let theme = Tokens::get(ui.ctx());
                super::ui(ui, &theme, &mut form, &[]);
            });
            harness.run();
            harness.event(egui::Event::Paste(text.into()));
            harness.run();
            drop(harness);
            assert_eq!(form.host, "node.example");
            assert_eq!(form.port, "22");
            assert!(form.user.is_empty());
            assert!(form.password.is_empty());
        }
    }

    #[test]
    fn non_connection_paste_is_left_for_the_focused_field() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
            let theme = Tokens::get(ui.ctx());
            super::ui(ui, &theme, &mut form, &[]);
        });
        harness.run();
        harness.event(egui::Event::Paste("just a password".into()));
        harness.run();
        drop(harness);
        assert!(form.host.is_empty());
        assert!(form.port.is_empty());
        assert!(form.user.is_empty());
        assert!(form.password.is_empty());
    }

    fn paste_harness(form: &mut ProfileForm) -> Harness<'_> {
        let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
            let theme = Tokens::get(ui.ctx());
            super::ui(ui, &theme, form, &[]);
        });
        harness.run();
        harness
    }

    #[test]
    fn undo_paste_reverts_a_paste_fill_in_one_step() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.user = "kept".into();
        let mut harness = paste_harness(&mut form);
        harness.event(egui::Event::Paste("ssh://root@box.example:2222 password: secret".into()));
        harness.run();
        harness.get_by_label("Undo paste").click();
        harness.run();
        drop(harness);
        assert!(form.host.is_empty());
        assert!(form.port.is_empty());
        assert_eq!(form.user, "kept");
        assert!(form.password.is_empty());
        assert!(form.paste_fill.is_none());
    }

    #[test]
    fn undo_paste_link_keeps_fields_edited_after_the_paste() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = paste_harness(&mut form);
        harness.event(egui::Event::Paste("ssh://root@box.example:2222".into()));
        harness.run();
        harness.get_by_label("Filled 3 fields from the pasted text.");
        harness.get_by_label("Address").click();
        harness.run();
        harness.key_combination_modifiers(egui::Modifiers::COMMAND, &[egui::Key::A]);
        harness.get_by_label("Address").type_text("other.example");
        harness.run();
        harness.get_by_label("Undo paste").click();
        harness.run();
        drop(harness);
        assert_eq!(form.host, "other.example");
        assert!(form.port.is_empty());
        assert!(form.user.is_empty());
    }

    #[test]
    fn paste_fill_is_dropped_once_every_filled_field_is_edited() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = paste_harness(&mut form);
        harness.event(egui::Event::Paste("ssh://box.example".into()));
        harness.run();
        drop(harness);
        let filled = form.paste_fill.as_ref().map(|f| f.fields.len());
        assert!(filled.is_some());
        form.host = "typed.example".into();
        form.port = "2200".into();
        let mut harness = paste_harness(&mut form);
        harness.run();
        assert!(harness.query_by_label("Undo paste").is_none());
        drop(harness);
        assert!(form.paste_fill.is_none());
        assert_eq!(form.host, "typed.example");
    }

    #[test]
    fn filled_fields_name_their_source_line_and_mask_passwords() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let note = "Hi team,\nHost: db1.example\nUser: admin\nPassword: S3cret!\n";
        apply_paste(&mut form, note, vault_core::paste_parser::parse_connection(note));
        let fill = form.paste_fill.as_ref().expect("fill");
        assert_eq!(fill.source(PasteField::Host, "db1.example"), Some("Host: db1.example"));
        assert_eq!(fill.source(PasteField::User, "admin"), Some("User: admin"));
        assert_eq!(fill.source(PasteField::Password, "S3cret!"), Some("Password: ••••••"));
        assert_eq!(fill.source(PasteField::Host, "edited"), None);
        assert_eq!(
            hover_source(&form, PasteField::Host, "db1.example").as_deref(),
            Some("Filled from paste: Host: db1.example")
        );
    }

    #[test]
    fn paste_fills_totp_and_port_knock() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let note = "Host: box.example\nTOTP: JBSWY3DP\nPort knock: 7000,8000,9000\n";
        apply_paste(&mut form, note, vault_core::paste_parser::parse_connection(note));
        assert_eq!(form.host, "box.example");
        assert_eq!(form.preferences.login.totp_secret, "JBSWY3DP");
        assert_eq!(form.preferences.port_knock.ports, "7000,8000,9000");
        assert!(form.preferences.port_knock.enabled);
    }

    #[test]
    fn foreign_scheme_paste_offers_a_protocol_switch() {
        for (text, target, button) in [
            ("rdp://desk.lan", PasteTarget::Rdp, "Add RDP"),
            ("vnc://kvm.lan:5901", PasteTarget::Vnc, "Add VNC"),
            ("telnet://switch.lan", PasteTarget::Telnet, "Open Telnet…"),
        ] {
            let mut form = ProfileForm::new(&crate::settings::Settings::default());
            let mut link = None;
            let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
                let theme = Tokens::get(ui.ctx());
                if let Some(l) = super::ui(ui, &theme, &mut form, &[]) {
                    link = Some(l);
                }
            });
            harness.run();
            harness.get_by_label("Address").click();
            harness.run();
            harness.event(egui::Event::Paste(text.into()));
            harness.run();
            harness.get_by_label(button).click();
            harness.run();
            drop(harness);
            assert!(form.host.is_empty(), "{text}");
            assert_eq!(link, Some(LoginLink::PasteInto(target, text.into())));
            assert!(form.paste_switch.is_none());
        }
    }

    #[test]
    fn protocol_switch_chip_can_be_dismissed() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = paste_harness(&mut form);
        harness.event(egui::Event::Paste("rdp://desk.lan".into()));
        harness.run();
        harness.get_by_label("Dismiss").click();
        harness.run();
        assert!(harness.query_by_label("Add RDP").is_none());
        drop(harness);
        assert!(form.paste_switch.is_none());
    }

    #[test]
    fn loaded_profile_name_is_editable_for_rename() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.name = "before".into();
        form.original = Some("before".into());
        let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
            let theme = Tokens::get(ui.ctx());
            super::ui(ui, &theme, &mut form, &[]);
        });
        harness.run();
        harness.get_by_label("Name").click();
        harness.run();
        harness.key_combination_modifiers(egui::Modifiers::COMMAND, &[egui::Key::A]);
        harness.get_by_label("Name").type_text("after");
        harness.run();
        drop(harness);
        assert_eq!(form.name, "after");
        assert_eq!(form.original.as_deref(), Some("before"));
    }

    #[test]
    fn fresh_profile_name_is_editable_to_resolve_a_conflict() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
            let theme = Tokens::get(ui.ctx());
            super::ui(ui, &theme, &mut form, &[]);
        });
        harness.run();
        harness.get_by_label("Name").click();
        harness.run();
        harness.get_by_label("Name").type_text("production");
        harness.run();
        drop(harness);
        assert_eq!(form.name, "production");
    }

    #[test]
    fn totp_secret_renders_code_and_copy_button() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.preferences.login.totp_secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into();
        let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
            super::ssh_fields(ui, &mut form);
        });
        harness.run();
        harness.get_by_label("Two-factor authentication · configured").click();
        harness.run_steps(15);
        harness.get_by_label("Copy").click();
        harness.run();
        drop(harness);
    }

    #[test]
    fn a_typed_address_is_split_into_its_parts() {
        for (typed, host, user, port) in [
            ("box.example", "box.example", "old", ""), ("root@box.example", "box.example", "root", ""),
            ("root@box.example:2222", "box.example", "root", "2222"), ("ssh://box.example:2222/", "box.example", "old", "2222"),
            ("[fe80::1]:2222", "fe80::1", "old", "2222"), ("fe80::1", "fe80::1", "old", ""), ("box:shell", "box:shell", "old", ""), ("@box", "@box", "old", ""),
        ] {
            let mut form = ProfileForm::new(&crate::settings::Settings::default());
            (form.host, form.user) = (typed.into(), "old".into());
            split_address(&mut form);
            assert_eq!((form.host.as_str(), form.user.as_str(), form.port.as_str()), (host, user, port), "{typed}");
        }
    }

    #[test]
    fn show_password_checkbox_reveals_the_password() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.store_password = true;
        form.password = "hunter2".into();
        assert!(!form.show_password);
        let mut harness = Harness::builder().with_size([760.0, 560.0]).build_ui(|ui| {
            crate::theme::install_fonts(ui.ctx());
            let theme = Tokens::get(ui.ctx());
            super::ssh_login(ui, &theme, &mut form, &[], &[], false);
        });
        harness.run();
        harness.get_by_label("Show password").click();
        harness.run();
        drop(harness);
        assert!(form.show_password);
    }

    #[test]
    fn obfuscation_keyword_is_editable_once_obfuscation_is_enabled() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 560.0])
            .build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                super::ssh_fields(ui, &mut form);
            });
        harness.run();
        harness.get_by_label("Network options").click();
        harness.run_steps(12);
        assert!(!harness
            .get_by_label("Enable obfuscation")
            .accesskit_node()
            .is_disabled());
        assert!(harness.query_by_label("Obfuscation keyword").is_none());
        harness.get_by_label("Enable obfuscation").click();
        harness.run();
        assert!(!harness
            .get_by_label("Obfuscation keyword")
            .accesskit_node()
            .is_disabled());
        harness.get_by_label("Obfuscation keyword").click();
        harness.run();
        harness.get_by_label("Obfuscation keyword").type_text("kw");
        harness.run();
        drop(harness);
        assert!(form.preferences.login.obfuscation_enabled);
        assert_eq!(form.preferences.login.obfuscation_keyword, "kw");
    }
}

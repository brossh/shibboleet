//! The connections of a server on the Login page. Each has a line with its own user and password,
//! and there can be several of a kind. The first of each kind belongs to the profile of the server,
//! every other one is a profile of its own that is tied to it.

use crate::i18n::tr;
use egui::{Align, Layout, RichText, Ui};
use vault_core::{AuthMethod, ServiceKind};

use crate::app::ProfileForm;
use crate::buttons::Button;
use crate::core::services::{check_service, rdp_through_ssh, service_address, service_user, vnc_through_ssh};
use crate::icons;
use crate::key_index::KeyEntry;
use crate::login_tab::{ssh_extras, ssh_fields, ssh_login, LoginLink};
use crate::theme::Tokens;
use crate::widgets::{card, form_label};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action { Open(ServiceKind), Terminal, Files, LogIn, LogOut, Abort, FindShares, Link(LoginLink) }

/// The state of the SSH connection to this server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ssh { Idle, Connecting, Connected }

/// The login of a service in the form.
struct Login<'a> {
    same: &'a mut bool,
    user: Option<&'a mut String>,
    password: &'a mut String,
    stored: &'a mut bool,
    remember: &'a mut bool,
}

fn login(form: &mut ProfileForm, kind: ServiceKind) -> Option<Login<'_>> {
    let p = &mut form.preferences;
    Some(match kind {
        ServiceKind::Rdp => Login { same: &mut p.rdp.use_profile_auth, user: Some(&mut p.rdp.username), password: &mut form.rdp_password, stored: &mut form.rdp_password_stored, remember: &mut p.rdp.remember_login },
        ServiceKind::Vnc => Login { same: &mut p.vnc.use_profile_auth, user: None, password: &mut form.vnc_password, stored: &mut form.vnc_password_stored, remember: &mut p.vnc.remember_login },
        ServiceKind::Ftps => Login { same: &mut p.ftps.use_profile_auth, user: Some(&mut p.ftps.username), password: &mut form.ftps_password, stored: &mut form.ftps_password_stored, remember: &mut p.ftps.remember_login },
        ServiceKind::Webdav => Login { same: &mut p.webdav.use_profile_auth, user: Some(&mut p.webdav.username), password: &mut form.webdav_password, stored: &mut form.webdav_password_stored, remember: &mut p.webdav.remember_login },
        ServiceKind::Smb => Login { same: &mut p.smb.use_profile_auth, user: Some(&mut p.smb.username), password: &mut form.smb_password, stored: &mut form.smb_password_stored, remember: &mut p.smb.remember_login },
        ServiceKind::Winrm => Login { same: &mut p.winrm.use_profile_auth, user: Some(&mut p.winrm.username), password: &mut form.winrm_password, stored: &mut form.winrm_password_stored, remember: &mut p.winrm.remember_login },
        ServiceKind::Telnet | ServiceKind::Serial => return None,
    })
}

pub fn icon(kind: ServiceKind) -> &'static str {
    match kind {
        ServiceKind::Rdp | ServiceKind::Vnc => icons::DISPLAY,
        ServiceKind::Ftps | ServiceKind::Webdav | ServiceKind::Smb => icons::FOLDER_OPEN,
        ServiceKind::Winrm | ServiceKind::Telnet => icons::TERMINAL,
        ServiceKind::Serial => icons::PLUG,
    }
}

fn about(kind: ServiceKind) -> &'static str {
    match kind {
        ServiceKind::Rdp => tr("Windows remote desktop"),
        ServiceKind::Vnc => tr("Remote screen"),
        ServiceKind::Ftps => tr("Files over FTP with encryption"),
        ServiceKind::Webdav => tr("Files over HTTP(S)"),
        ServiceKind::Smb => tr("Windows shares"),
        ServiceKind::Winrm => tr("PowerShell on Windows"),
        ServiceKind::Telnet => tr("Console without encryption"),
        ServiceKind::Serial => tr("Console over a serial port of this computer"),
    }
}

/// The form of one more login for this server. `None` is SSH.
fn login_of(server: &ProfileForm, kind: Option<ServiceKind>) -> ProfileForm {
    let mut form = ProfileForm {
        automation_key: crate::automation::instance(),
        original: None, name: String::new(), host: server.host.clone(), port: String::new(), user: String::new(),
        auth: if kind.is_none() { AuthMethod::Password } else { AuthMethod::None }, password: String::new(), password_stored: false, store_password: true,
        key_id: None, certificate: String::new(), forwarding: Vec::new(), error: None,
        rdp_password: String::new(), rdp_password_stored: false, vnc_password: String::new(), vnc_password_stored: false,
        smb_password: String::new(), smb_password_stored: false, ftps_password: String::new(), ftps_password_stored: false,
        webdav_password: String::new(), webdav_password_stored: false, winrm_password: String::new(), winrm_password_stored: false, sudo_password: String::new(), sudo_password_stored: false, forget_sudo_password: false,
        open_service: None, open_ssh: false, logins: Vec::new(), is_login: true, removed: false,
        preferences: Default::default(), preferences_revision: 0, paste_fill: None, paste_switch: None, ..server.clone()
    };
    form.preferences.login.without_ssh = kind.is_some();
    if let Some(kind) = kind { set_up(&mut form, kind); }
    form.focus_line = Some(kind);
    form
}

fn set_up(form: &mut ProfileForm, kind: ServiceKind) {
    form.preferences.remove_service(kind);
    form.preferences.add_service(kind);
    match kind {
        ServiceKind::Rdp => form.preferences.rdp.computer.clear(),
        ServiceKind::Vnc => form.preferences.vnc.computer.clear(),
        _ => {}
    }
    // The login of SSH is a good first guess, if it has a password.
    let user = form.user.trim().to_owned();
    let same = kind != ServiceKind::Vnc && !form.is_login && form.preferences.uses_ssh(&user)
        && matches!(form.auth, AuthMethod::Password | AuthMethod::KeyboardInteractive);
    if let Some(login) = login(form, kind) {
        *login.same = same;
        if let Some(own) = login.user.filter(|_| !same) { *own = user; }
    }
    form.focus_line = Some(Some(kind));
    // Here the address or the port is what one enters.
    if matches!(kind, ServiceKind::Webdav | ServiceKind::Smb | ServiceKind::Telnet | ServiceKind::Serial) { form.open_service = Some(kind); }
}

/// One more connection. The form that got it.
pub fn add(form: &mut ProfileForm, kind: Option<ServiceKind>) -> &mut ProfileForm {
    match kind {
        None if !shows_ssh(form) => {
            form.preferences.login.without_ssh = false;
            (form.open_ssh, form.focus_line) = (true, Some(None));
            form
        }
        Some(kind) if !form.preferences.has_service(kind) => { set_up(form, kind); form }
        kind => {
            let login = login_of(form, kind);
            form.logins.push(login);
            form.logins.last_mut().expect("just added")
        }
    }
}

fn remove(form: &mut ProfileForm, kind: ServiceKind) {
    if form.is_login { form.removed = true; return; }
    form.preferences.remove_service(kind);
    if let Some(login) = login(form, kind) {
        zeroize::Zeroize::zeroize(login.password);
        *login.stored = false;
    }
    if form.open_service == Some(kind) { form.open_service = None; }
}

fn remove_ssh(form: &mut ProfileForm) {
    if form.is_login { form.removed = true; return; }
    // The other services keep what they shared with it.
    if form.original.is_none() {
        for kind in form.preferences.services() {
            let (user, password) = (form.user.clone(), form.password.clone());
            let Some(login) = login(form, kind).filter(|login| *login.same) else { continue };
            if let Some(own) = login.user { *own = user; }
            *login.remember = !password.is_empty();
            *login.password = password;
            *login.same = false;
        }
        form.user.clear();
        zeroize::Zeroize::zeroize(&mut form.password);
    }
    form.preferences.login.without_ssh = true;
    form.open_ssh = false;
}

fn bring_back(form: &mut ProfileForm, saved: &ProfileForm, kind: ServiceKind) {
    if form.is_login { form.removed = false; return; }
    form.preferences.take_service(kind, &saved.preferences);
    let stored = login(&mut saved.clone(), kind).is_some_and(|login| *login.stored);
    if let Some(login) = login(form, kind) { *login.stored = stored; }
}

/// Whether the vault has this service just as it is in the form.
fn is_saved(form: &mut ProfileForm, saved: &ProfileForm, kind: ServiceKind) -> bool {
    let mut as_saved = form.preferences.clone();
    as_saved.take_service(kind, &saved.preferences);
    as_saved == form.preferences && login(form, kind).is_none_or(|login| login.password.is_empty())
}

fn text(ui: &mut Ui, path: &str, label: &str, value: &mut String, hint: &str) {
    ui.horizontal(|ui| {
        let id = form_label(ui, label);
        crate::automation::field(ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(ui.available_width())), &format!("services_ui.{path}")).labelled_by(id);
    });
}

fn through_ssh(ui: &mut Ui, now: bool, has_ssh: bool, untouched: &str, computer: &mut String, setting: &mut bool) {
    let mut through = now;
    let changed = crate::automation::check(ui.add_enabled(has_ssh || now, crate::classic::check_widget(&mut through, tr("Connect through SSH"))), "services_ui.through_ssh.through")
        .on_hover_text(tr("The server connects to this address, so the port need not be open to your computer. An empty address is the server itself."))
        .on_disabled_hover_text(tr("This needs SSH and a user name on this server.")).changed();
    if changed {
        *setting = through;
        if computer.trim() == untouched { computer.clear(); }
    }
}

/// User and password of a service. They show the login of SSH until something else is typed here.
fn login_fields(ui: &mut Ui, form: &mut ProfileForm, kind: ServiceKind, focus: bool) {
    let password_known = form.password_stored || !form.password.is_empty();
    let ssh_user = form.user.trim().to_owned();
    let has_ssh = form.preferences.uses_ssh(&ssh_user);
    let can_share = !form.is_login && has_ssh && matches!(form.auth, AuthMethod::Password | AuthMethod::KeyboardInteractive);
    let Some(mut login) = login(form, kind) else { return };
    let wide = ui.available_width() >= 430.0;
    let user_part = |ui: &mut Ui, login: &mut Login<'_>| {
        let Some(user) = login.user.as_deref_mut() else { return };
        let mut shown = if *login.same { ssh_user.clone() } else { user.clone() };
        let id = ui.label(tr("User")).id;
        let width = if wide { 150.0 } else { ui.available_width() };
        let field = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut shown).desired_width(width)), "services_ui.login_fields.user").labelled_by(id);
        if focus {
            field.request_focus();
            // The name from SSH is a guess: typing replaces it.
            let mut state = egui::TextEdit::load_state(ui.ctx(), field.id).unwrap_or_default();
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(shown.chars().count()));
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), field.id);
        }
        if field.changed() {
            *user = shown;
            *login.same = false;
        }
    };
    let password_part = |ui: &mut Ui, login: &mut Login<'_>| {
        let id = ui.label(tr("Password")).id;
        let forget = *login.stored && !*login.same;
        let back = can_share && !*login.same;
        let hint = if *login.same { if !password_known { tr("Not saved") } else if has_ssh { tr("Same as for SSH") } else { tr("Saved in the vault") } }
            else if *login.stored { tr("Saved in the vault") } else { tr("Not saved") };
        let buttons = 36.0 * (u8::from(forget) + u8::from(back)) as f32;
        let field = ui.add(egui::TextEdit::singleline(login.password).password(true).hint_text(hint)
            .desired_width((ui.available_width() - buttons).max(60.0))).labelled_by(id);
        crate::automation::mark(&field, "services_ui.password");
        if focus && login.user.is_none() { field.request_focus(); }
        if field.changed() {
            // A password alone goes with the user that is shown.
            if let Some(user) = login.user.as_deref_mut().filter(|_| *login.same) { *user = ssh_user.clone(); }
            *login.same = false;
            *login.remember = *login.stored || !login.password.is_empty();
        }
        if forget && crate::automation::named(ui.add(Button::icon(icons::XMARK, tr("Forget the password"))), "services_ui.forget_password").on_hover_text(tr("Remove the saved password with the next save")).clicked() {
            (*login.stored, *login.remember) = (false, !login.password.is_empty());
        }
        if back && crate::automation::named(ui.add(Button::icon(icons::UNDO, tr("Use the login of SSH"))), "services_ui.login_fields.use_the_login_of_ssh").on_hover_text(tr("Use the same user and password as for SSH")).clicked() {
            zeroize::Zeroize::zeroize(login.password);
            (*login.same, *login.stored, *login.remember) = (true, false, false);
        }
    };
    if wide {
        ui.horizontal(|ui| { user_part(ui, &mut login); password_part(ui, &mut login); });
    } else {
        ui.horizontal(|ui| user_part(ui, &mut login));
        ui.horizontal(|ui| password_part(ui, &mut login));
    }
}

/// What the lines need to know of the server.
struct Server<'a> { host: String, has_ssh: bool, new: bool, keys: &'a [KeyEntry], profiles: &'a [vault_core::Profile] }

fn fields(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm, kind: ServiceKind, server: &Server) -> Option<Action> {
    let host = if server.host.is_empty() { tr("this server") } else { server.host.as_str() };
    let has_ssh = server.has_ssh;
    let p = &mut form.preferences;
    match kind {
        ServiceKind::Rdp => {
            text(ui, "rdp.address", tr("Address"), &mut p.rdp.computer, &tr!("{host}, port 3389", host));
            let now = rdp_through_ssh(&p.rdp);
            through_ssh(ui, now, has_ssh, "127.0.0.1", &mut p.rdp.computer, &mut p.rdp.through_ssh);
            text(ui, "rdp.domain", tr("Domain"), &mut p.rdp.domain, "");
        }
        ServiceKind::Vnc => {
            text(ui, "vnc.address", tr("Address"), &mut p.vnc.computer, &tr!("{host}, port 5900", host));
            let now = vnc_through_ssh(&p.vnc);
            through_ssh(ui, now, has_ssh, "127.0.0.1:5900", &mut p.vnc.computer, &mut p.vnc.through_ssh);
        }
        ServiceKind::Ftps => text(ui, "ftps.address", tr("Address"), &mut p.ftps.address, &tr!("{host}, port 21", host)),
        ServiceKind::Webdav => text(ui, "webdav.address", tr("Address"), &mut p.webdav.address, &tr!("https://{host}/ · a path or a full address", host)),
        ServiceKind::Smb => {
            text(ui, "smb.address", tr("Address"), &mut p.smb.computer, host);
            text(ui, "smb.share", tr("Share"), &mut p.smb.share, tr("Leave empty to choose when opening"));
            text(ui, "smb.workgroup", tr("Workgroup"), &mut p.smb.workgroup, "");
        }
        ServiceKind::Winrm => {
            text(ui, "winrm.address", tr("Address"), &mut p.winrm.computer, &tr!("{host}, port {}", if p.winrm.https { 5986 } else { 5985 }, host));
            crate::automation::check(crate::classic::checkbox(ui, &mut p.winrm.https, tr("Check the certificate of the server (HTTPS)")), "services_ui.fields.https")
                .on_hover_text(tr("Without it the commands are encrypted too, but nothing proves that it is really your server. Leave it off only in a network you trust."));
            if !p.winrm.certificate.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(tr("You trust the certificate of this server."));
                    if crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Forget it"))), "services_ui.fields.forget_it").clicked() { p.winrm.certificate.clear(); }
                });
            }
        }
        ServiceKind::Telnet => {
            text(ui, "telnet.address", tr("Address"), &mut p.telnet.computer, &tr!("{host}, port 23", host));
            crate::automation::problem(&ui.colored_label(t.warning, tr("Telnet sends everything, including passwords, unencrypted.")));
        }
        ServiceKind::Serial => {
            ui.horizontal(|ui| {
                let id = form_label(ui, tr("Port"));
                crate::automation::field(ui.add(egui::TextEdit::singleline(&mut p.serial.path).hint_text(tr("Leave empty to choose when opening"))
                    .desired_width((ui.available_width() - 100.0).max(80.0))), "services_ui.fields.path").labelled_by(id);
                Button::new(icons::PLUG, tr("Devices")).anchor("menu.fields.devices").menu(ui, |ui| match brossh_serial::available_ports() {
                    Ok(ports) if ports.is_empty() => { ui.weak(tr("No serial devices found")); }
                    Ok(ports) => for port in ports {
                        if crate::automation::named(ui.button(&port.port_name), &format!("services_ui.port.{:x}", crate::automation::key(&port.port_name))).clicked() { p.serial.path = port.port_name; ui.close(); }
                    },
                    Err(error) => { ui.weak(crate::i18n::shown(error.to_string())); }
                });
            });
            text(ui, "serial.settings", tr("Settings"), &mut p.serial.config, "9600,8,N,1,none");
        }
    }
    if !server.host.is_empty() {
        if let Err(error) = check_service(kind, &form.preferences, &server.host) { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error))); }
    }
    match kind {
        ServiceKind::Rdp => {
            let more = egui::CollapsingHeader::new(tr("Screen, sharing and more computers")).id_salt(("service-rdp", &form.original))
                .show(ui, |ui| crate::rdp_tab::more(ui, t, form));
            crate::automation::mark(&more.header_response, "services_ui.rdp.more");
        }
        ServiceKind::Smb => if crate::automation::named(ui.add(Button::new(icons::MAGNIFYING_GLASS, tr("Find shares on the network…"))), "services_ui.fields.find_shares_on_the_network")
            .on_hover_text(tr("Sends this login to every SMB host found on the local network.")).clicked() { return Some(Action::FindShares); },
        _ => {}
    }
    None
}

/// Name, address and account on the left, buttons on the right.
fn line(ui: &mut Ui, t: &Tokens, icon: &str, name: &str, first: &str, second: (egui::Color32, &str), buttons: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.add(crate::classic::picture(ui, icon));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            buttons(ui);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).font(crate::theme::semibold(13.0)).color(t.accent));
                    ui.add(egui::Label::new(RichText::new(first).color(t.text_dim)).truncate()).on_hover_text(first);
                });
                ui.add(egui::Label::new(RichText::new(second.1).small().color(second.0)).truncate());
            });
        });
    });
}

/// Opens and closes the settings of a line.
fn settings_button(ui: &mut Ui, name: &str, open: bool) -> bool {
    crate::automation::named(ui.add(Button::icon(if open { icons::CHEVRON_UP } else { icons::CHEVRON_DOWN }, tr!("Settings of {name}", name)).selected(open)), "services_ui.settings").clicked()
}

fn removed_line(ui: &mut Ui, t: &Tokens, icon: &str, name: &str) -> bool {
    let mut keep = false;
    line(ui, t, icon, name, "", (t.danger, tr("Removed when you save")), |ui| keep = crate::automation::named(ui.add(Button::new(icons::UNDO, tr!("Keep {name}", name))), "services_ui.keep").clicked());
    keep
}

fn remove_button(ui: &mut Ui, name: &str) -> bool {
    crate::automation::named(ui.add(Button::icon(icons::TRASH, tr!("Remove {name}", name))), "services_ui.remove").clicked()
}

fn ssh_line(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm, saved: &ProfileForm, server: &Server, state: Ssh, focus: bool, action: &mut Option<Action>) {
    if form.removed || form.preferences.login.without_ssh {
        if removed_line(ui, t, icons::TERMINAL, "SSH") { form.removed = false; form.preferences.login.without_ssh = false; }
        return;
    }
    let has_user = !form.user.trim().is_empty();
    let port = if form.port.trim().is_empty() { "22" } else { form.port.trim() };
    let mut about = vec![tr!("port {port}", port)];
    about.extend(ssh_extras(form).into_iter().map(str::to_owned));
    let about = about.join(" · ");
    let same = |a: &str, b: &str| a.trim() == b.trim() || matches!((a.trim(), b.trim()), ("", "22") | ("22", ""));
    let changed = !same(&form.port, &saved.port) || form.preferences.login != saved.preferences.login || form.user != saved.user || form.auth != saved.auth
        || form.key_id != saved.key_id || !form.password.is_empty() || form.preferences.port_knock != saved.preferences.port_knock || form.preferences.proxy != saved.preferences.proxy;
    let (color, text) = match state {
        Ssh::Connected => (egui::Color32::from_rgb(40, 180, 90), tr("Connected").to_owned()),
        Ssh::Connecting => (t.accent, tr("Connecting…").to_owned()),
        Ssh::Idle if !has_user => (t.warning, tr("Enter a user").to_owned()),
        Ssh::Idle if !server.new && form.original.is_none() => (t.warning, tr("New, not saved").to_owned()),
        Ssh::Idle if changed && !server.new => (t.warning, tr("Changed, not saved").to_owned()),
        Ssh::Idle => (t.text_dim, tr("Terminal, files and tunnels").to_owned()),
    };
    line(ui, t, icons::TERMINAL, "SSH", &about, (color, &text), |ui| {
        if settings_button(ui, "SSH", form.open_ssh) { form.open_ssh = !form.open_ssh; form.scroll_to_ssh = form.open_ssh; }
        if remove_button(ui, "SSH") { remove_ssh(form); }
        if server.new { return; }
        match state {
            Ssh::Connecting => { if crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Abort"))), "services_ui.ssh_line.abort").clicked() { *action = Some(Action::Abort); } return; }
            Ssh::Connected => if crate::automation::named(ui.add(Button::icon(icons::SIGN_OUT, tr("Log out"))), "services_ui.ssh_line.log_out").clicked() { *action = Some(Action::LogOut); },
            Ssh::Idle => {}
        }
        if crate::automation::named(ui.add(Button::new(icons::FOLDER_TREE, tr("Open files"))), "services_ui.ssh_line.open_files").on_hover_text(tr("The files of this server over SFTP")).clicked() { *action = Some(Action::Files); }
        if crate::automation::named(ui.add(Button::new(icons::TERMINAL, tr("Open terminal")).selected(true)), "services_ui.ssh_line.open_terminal").clicked() { *action = Some(Action::Terminal); }
    });
    ui.add_space(4.0);
    ssh_login(ui, t, form, server.keys, server.profiles, focus);
    if form.open_ssh {
        ui.add_space(6.0);
        if let Some(link) = ssh_fields(ui, form) { *action = Some(Action::Link(link)); }
        if !server.new && state == Ssh::Idle && crate::automation::named(ui.add(Button::new(icons::SIGN_IN, tr("Log in"))), "services_ui.ssh_line.log_in")
            .on_hover_text(tr("Connect, start the tunnels and open what is ticked under Options")).clicked() { *action = Some(Action::LogIn); }
    }
}

fn service_line(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm, saved: &ProfileForm, server: &Server, kind: ServiceKind, focus: bool, action: &mut Option<Action>) {
    let name = kind.label();
    if form.removed || !form.preferences.has_service(kind) {
        if removed_line(ui, t, icon(kind), name) { bring_back(form, saved, kind); }
        return;
    }
    let word = if server.new || is_saved(form, saved, kind) { None } else if saved.preferences.has_service(kind) { Some(tr("Changed, not saved")) } else { Some(tr("New, not saved")) };
    let address = service_address(kind, &form.preferences, if server.host.is_empty() { tr("this server") } else { &server.host });
    let editing = form.open_service == Some(kind);
    line(ui, t, icon(kind), name, &address, word.map_or((t.text_dim, about(kind)), |word| (t.warning, word)), |ui| {
        if settings_button(ui, name, editing) {
            form.open_service = (!editing).then_some(kind);
            form.scroll_to_service = !editing;
        }
        if remove_button(ui, name) { remove(form, kind); }
        if !server.new && crate::automation::named(ui.add(Button::new(icons::SIGN_IN, tr!("Open {name}", name))), "services_ui.open").clicked() { *action = Some(Action::Open(kind)); }
    });
    if form.removed || !form.preferences.has_service(kind) { return; }
    if !matches!(kind, ServiceKind::Telnet | ServiceKind::Serial) {
        ui.add_space(4.0);
        login_fields(ui, form, kind, focus);
    }
    if form.open_service == Some(kind) {
        ui.add_space(6.0);
        if let Some(more) = fields(ui, t, form, kind, server) { *action = Some(more); }
    }
}

/// Whether SSH has a line of its own. Without a user it is no more than a possibility.
fn shows_ssh(form: &ProfileForm) -> bool {
    !form.preferences.login.without_ssh && (form.original.is_none() || !form.user.trim().is_empty() || form.open_ssh
        || form.preferences.services().is_empty() && form.logins.is_empty())
}

fn offered(kind: ServiceKind) -> bool { kind != ServiceKind::Smb || cfg!(feature = "smb") }

/// The lines. An action comes with the number of the login it is for, `None` for the server's own.
pub fn ui(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm, saved: &ProfileForm, keys: &[KeyEntry], profiles: &[vault_core::Profile], state: &dyn Fn(Option<&str>) -> Ssh) -> Option<(Option<usize>, Action)> {
    let mut action = None;
    let new = form.original.is_none();
    let has_ssh = |form: &ProfileForm| !form.removed && form.preferences.uses_ssh(&form.user);
    let server = Server { host: form.host.trim().to_owned(), has_ssh: has_ssh(form) || form.logins.iter().any(has_ssh), new, keys, profiles };
    let empty = login_of(form, None);
    let is_ssh = |form: &ProfileForm| !form.preferences.login.without_ssh;
    let mut lines: Vec<(Option<usize>, Option<ServiceKind>)> = Vec::new();
    if shows_ssh(form) || !new && !is_ssh(form) && is_ssh(saved) && !saved.user.trim().is_empty() { lines.push((None, None)); }
    lines.extend(form.logins.iter().enumerate().filter(|(_, login)| is_ssh(login)).map(|(at, _)| (Some(at), None)));
    for kind in ServiceKind::ALL {
        if form.preferences.has_service(kind) || !new && saved.preferences.has_service(kind) { lines.push((None, Some(kind))); }
        lines.extend(form.logins.iter().enumerate().filter(|(_, login)| !is_ssh(login) && login.preferences.has_service(kind)).map(|(at, _)| (Some(at), Some(kind))));
    }
    let mut service_areas = Vec::new();
    for (at, kind) in lines {
        let (form, saved) = match at {
            None => (&mut *form, saved),
            Some(at) => {
                let form = &mut form.logins[at];
                let saved = saved.logins.iter().find(|saved| form.original.is_some() && saved.original == form.original).unwrap_or(&empty);
                (form, saved)
            }
        };
        let focus = form.focus_line == Some(kind);
        if focus { form.focus_line = None; }
        // Only what was drawn with its fields has its whole size.
        let scroll = match kind {
            None => form.open_ssh && std::mem::take(&mut form.scroll_to_ssh),
            Some(kind) => form.open_service == Some(kind) && std::mem::take(&mut form.scroll_to_service),
        };
        let mut here = None;
        let protocol = kind.map_or("ssh", |k| k.label()).to_ascii_lowercase();
        let prefix = if at.is_none() { format!("login.{protocol}") } else {
            format!("login.service.{}.{protocol}", form.automation_key)
        };
        let shown = crate::automation::service(prefix, || ui.push_id(("login-line", at, kind), |ui| card(t).show(ui, |ui| match kind {
            None => { let state = state(form.original.as_deref()); ssh_line(ui, t, form, saved, &server, state, focus, &mut here) }
            Some(kind) => service_line(ui, t, form, saved, &server, kind, focus, &mut here),
        }).response).inner);
        crate::classic::bevel(ui, shown.rect, true);
        if focus || scroll { shown.scroll_to_me(None); }
        if at.is_some() || kind.is_some() { service_areas.push(shown.rect); }
        if let Some(here) = here { action = Some((at, here)); }
    }
    form.logins.retain(|login| !login.removed || login.original.is_some());
    ui.add_space(4.0);
    ui.label(RichText::new(tr("Add a connection. There can be several of a kind, each with its own user.")).small().color(t.text_dim));
    ui.horizontal_wrapped(|ui| {
        if crate::automation::named(ui.add(Button::new(icons::PLUS, "SSH")), "login.add.ssh").on_hover_text(tr("Terminal, SFTP files and tunnels")).clicked() { add(form, None); }
        for kind in ServiceKind::ALL.into_iter().filter(|kind| offered(*kind)) {
            let path = format!("login.add.{}", kind.label().to_ascii_lowercase());
            if crate::automation::named(ui.add(Button::new(icons::PLUS, kind.label())), &path).on_hover_text(about(kind)).clicked() { add(form, Some(kind)); }
        }
    });
    // What is pasted into a field here is meant for that field.
    let focused = ui.memory(|memory| memory.focused()).and_then(|id| ui.ctx().read_response(id));
    form.in_service_field = focused.is_some_and(|field| service_areas.iter().any(|area| area.contains(field.rect.center())));
    action
}

/// The name of one more login: "box (root)" or "box (RDP anna)".
pub fn login_name(server: &str, form: &ProfileForm, taken: impl Fn(&str) -> bool) -> String {
    let what = match form.preferences.services().first().filter(|_| form.preferences.login.without_ssh) {
        None => form.user.trim().to_owned(),
        Some(kind) => match service_user(*kind, &form.preferences, "") { Some(user) if !user.is_empty() => format!("{} {user}", kind.label()), _ => kind.label().to_owned() },
    };
    (1..).map(|n: usize| if n == 1 { format!("{server} ({what})") } else { format!("{server} ({what} {n})") })
        .find(|name| form.original.as_ref() == Some(name) || !taken(name)).expect("some number is free")
}

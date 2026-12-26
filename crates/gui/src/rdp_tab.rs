


use crate::i18n::tr;
use std::sync::{Arc, Mutex};

use crate::file_pick::{PickKind, Picker};
use crate::{app::ProfileForm, theme::Tokens};

const RDP_FILTER: (&str, &[&str]) = ("Remote Desktop file (*.rdp)", &["rdp"]);



#[derive(Default)]
struct RdpPickers {
    browse: Picker,
    new: Picker,
    message: Option<(String, bool)>,
}

fn rdp_pickers(ui: &Ui) -> Arc<Mutex<RdpPickers>> {
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<RdpPickers>>>(egui::Id::unique("rdp-tab-pickers"))
            .clone()
    })
}


fn take_picked(ui: &mut Ui, form: &mut ProfileForm) {
    let pickers = rdp_pickers(ui);
    let mut p = pickers.lock().unwrap_or_else(|e| e.into_inner());
    let none = tr("No file chosen (no desktop file dialog here?); type the path instead.");
    if let Some(chosen) = p.browse.take() {
        p.message = Some(match chosen {
            Some(path) => {
                form.preferences.rdp.profile_path = path.display().to_string();
                (tr("RDP profile selected.").into(), false)
            }
            None => (none.into(), false),
        });
    }
    if let Some(chosen) = p.new.take() {
        p.message = Some(match chosen {
            Some(path) => match audit::observe(
                std::fs::write(&path, rdp_file_text(&form.preferences.rdp)),
                "gui",
                "take_picked",
                file!(),
                line!(),
            ) {
                Ok(()) => {
                    form.preferences.rdp.profile_path = path.display().to_string();
                    (tr!("Wrote {}.", path.display()), false)
                }
                Err(e) => (format!("{}: {e}", path.display()), true),
            },
            None => (none.into(), false),
        });
    }
    if let Some((m, err)) = &p.message {
        let t = Tokens::get(ui.ctx());
        crate::automation::problem(&ui.colored_label(if *err { t.danger } else { t.text_dim }, crate::i18n::shown(m)));
    }
}

fn custom_id() -> egui::Id {
    egui::Id::unique("rdp-custom-settings")
}



fn custom_settings_editor(ui: &mut Ui, form: &mut ProfileForm) {
    let Some(Some((mut draft, mut error))) =
        ui.data(|d| d.get_temp::<Option<(String, Option<String>)>>(custom_id()))
    else {
        return;
    };
    let t = Tokens::get(ui.ctx());
    let mut keep = true;
    let dialog = crate::dialogs::Dialog::new(tr("Custom RDP settings")).id(egui::Id::unique("rdp-custom-modal")).modal().show(ui.ctx(), |ui| {
        crate::dialogs::form_width(ui);

        ui.label(
            egui::RichText::new(tr("One .rdp setting per line, name:type:value with type s (text), i (number) or b (hex). Added to the file FreeRDP reads for this profile."))
                .color(t.text_dim),
        );
        let l = ui.label(tr("Settings"));
        crate::automation::field(ui.add(
            egui::TextEdit::multiline(&mut draft)
                .font(crate::theme::mono(12.0))
                .hint_text(tr("audiomode:i:2\nalternate shell:s:explorer.exe"))
                .desired_rows(8)
                .desired_width(f32::INFINITY),
        ), "rdp.custom.text")
        .labelled_by(l.id);
        if let Some(e) = &error {
            crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e)));
        }
        crate::dialogs::footer(ui, |ui| {
            if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::CHECK, "OK")), "rdp.custom.ok").clicked() {
                match audit::observe(crate::core::custom_rdp_lines(&draft), "gui", "custom_settings_editor", file!(), line!()) {
                    Ok(lines) => {
                        form.preferences.rdp.custom_settings = lines.join("\n");
                        keep = false;
                    }
                    Err(e) => error = Some(e),
                }
            }
            if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "rdp_tab.custom_settings_editor.cancel").clicked() {
                keep = false;
            }
        });
    });
    keep &= !dialog.should_close();
    ui.data_mut(|d| d.insert_temp(custom_id(), keep.then_some((draft, error))));
}



pub fn rdp_file_text(rdp: &vault_core::RdpPreferences) -> String {
    let mut lines = vec![format!("full address:s:{}", rdp.computer.trim())];
    if !rdp.use_profile_auth && !rdp.username.trim().is_empty() {
        lines.push(format!("username:s:{}", rdp.username.trim()));
    }
    if !rdp.domain.trim().is_empty() {
        lines.push(format!("domain:s:{}", rdp.domain.trim()));
    }
    lines.push(format!(
        "screen mode id:i:{}",
        if rdp.full_screen { 2 } else { 1 }
    ));
    if let Some(w) = rdp.width {
        lines.push(format!("desktopwidth:i:{w}"));
    }
    if let Some(h) = rdp.height {
        lines.push(format!("desktopheight:i:{h}"));
    }
    for (key, on) in [
        ("redirectclipboard", rdp.share_clipboard),
        ("redirectprinters", rdp.share_printers),
        ("redirectsmartcards", rdp.share_smart_cards),
        ("smart sizing", rdp.smart_sizing),
        ("span monitors", rdp.span),
        ("administrative session", rdp.console),
    ] {
        lines.push(format!("{key}:i:{}", u8::from(on)));
    }
    lines.join("\r\n") + "\r\n"
}
use egui::{Align, Layout, Ui};

const LABEL_W: f32 = 76.0;

#[derive(Default, Debug, PartialEq)]
struct RdpPaste {
    computer: Option<String>,
    user: Option<String>,
    domain: Option<String>,
    password: Option<String>,
    host: Option<String>,
}

fn split_domain(user: &str) -> (Option<&str>, &str) {
    match user.split_once(['\\', '/']) {
        Some((domain, name)) if !domain.is_empty() && !name.is_empty() => (Some(domain), name),
        _ => (None, user),
    }
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value)
}

fn rdp_uri_args(text: &str) -> Option<RdpPaste> {
    let text = text.trim();
    let rest = text.get(..6).filter(|s| s.eq_ignore_ascii_case("rdp://")).map(|_| &text[6..])?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest).replace("%5C", "\\").replace("%5c", "\\");
    let (userinfo, host) = match authority.rsplit_once('@') {
        Some((userinfo, host)) => (Some(userinfo), host),
        None => (None, authority.as_str()),
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    let (user, password) = match userinfo.map(|u| u.split_once(':').map_or((u, None), |(u, p)| (u, Some(p)))) {
        Some((user, password)) => (Some(user.to_owned()).filter(|u| !u.is_empty()), password.map(str::to_owned)),
        None => (None, None),
    };
    Some(RdpPaste {
        computer: Some(host.strip_suffix(":3389").unwrap_or(host).to_owned()),
        user,
        domain: None,
        password,
        ..Default::default()
    })
}

fn labelled_user(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (label, value) = line.split_once([':', '='])?;
        let label = label.trim().to_ascii_lowercase();
        let value = value.trim();
        (matches!(label.as_str(), "user" | "username" | "user name" | "login")
            && !value.is_empty()
            && !value.contains(char::is_whitespace))
        .then(|| value.to_owned())
    })
}

fn rdp_file_args(text: &str) -> Option<RdpPaste> {
    let mut out = RdpPaste::default();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(":s:") else { continue };
        let value = Some(value.trim().to_owned()).filter(|v| !v.is_empty());
        match key.trim().to_ascii_lowercase().as_str() {
            "full address" => out.computer = value,
            "username" => out.user = value,
            "domain" => out.domain = value,
            _ => {}
        }
    }
    (out != RdpPaste::default()).then_some(out)
}

fn rdp_command_args(text: &str) -> Option<RdpPaste> {
    let mut out = RdpPaste::default();
    let (mut port, mut flagged, mut positional) = (None, false, None);
    let mut tokens = text.split_whitespace().map(unquote).peekable();
    if tokens.peek().is_some_and(|first| {
        matches!(first.to_ascii_lowercase().as_str(), "ssh" | "scp" | "sftp" | "mosh" | "telnet" | "vncviewer")
            || first.contains("://")
    }) {
        return None;
    }
    while let Some(token) = tokens.next() {
        let lower = token.to_ascii_lowercase();
        let colon = |prefix: &str| lower.starts_with(prefix).then(|| token[prefix.len()..].to_owned());
        if let Some(v) = colon("/v:") {
            out.computer = Some(v);
        } else if let Some(v) = colon("/u:") {
            out.user = Some(v);
        } else if let Some(v) = colon("/d:") {
            out.domain = Some(v);
        } else if let Some(v) = colon("/p:") {
            out.password = Some(v);
        } else if let Some(v) = colon("/port:") {
            port = v.parse::<u16>().ok();
        } else if matches!(token, "-u" | "-d" | "-p") {
            let value = tokens.next().filter(|v| *v != "-").map(str::to_owned);
            match token {
                "-u" => out.user = value,
                "-d" => out.domain = value,
                _ => out.password = value,
            }
        } else if token.starts_with(['-', '/', '+']) {
            continue;
        } else if !matches!(lower.as_str(), "xfreerdp" | "xfreerdp3" | "wlfreerdp" | "sdl-freerdp" | "sdl-freerdp3" | "rdesktop" | "mstsc" | "mstsc.exe") {
            positional = Some(token.to_owned());
            continue;
        }
        flagged |= token.starts_with(['/', '-']);
    }
    if !flagged {
        return None;
    }
    out.computer = out.computer.or(positional);
    if let (Some(computer), Some(port)) = (&mut out.computer, port) {
        if port != 3389 && !computer.contains(':') {
            *computer = format!("{computer}:{port}");
        }
    }
    (out != RdpPaste::default()).then_some(out)
}

const GAP: f32 = 4.0;

/// Take over what a copied address, note or file says about this service.
pub fn paste(form: &mut ProfileForm, text: &str) -> bool {
    use vault_core::paste_parser::{parse_connection, Scheme};

    let mut notes = Vec::new();
    let args = rdp_file_args(text)
        .or_else(|| rdp_uri_args(text))
        .or_else(|| rdp_command_args(text));
    let parsed = parse_connection(text);
    if args.is_some() {
        notes.push(args.unwrap_or_default());
    } else if !matches!(parsed.scheme, Some(Scheme::Vnc | Scheme::Telnet))
        && (parsed.host.is_some()
            || parsed.port.is_some()
            || parsed.user.is_some()
            || parsed.password.is_some())
    {
        notes.push(RdpPaste {
            computer: parsed.host.clone().map(|host| match parsed.port {
                Some(port) if port != 22 && port != 3389 => format!("{host}:{port}"),
                _ => host,
            }),
            user: parsed.user.or_else(|| labelled_user(text)),
            domain: parsed.domain,
            password: parsed.password,
            host: parsed.host,
        });
    } else {
        return false;
    }
    for note in notes {
        let rdp = &mut form.preferences.rdp;
        if rdp.computer.trim().is_empty() || rdp.computer == vault_core::RdpPreferences::default().computer {
            if let Some(computer) = note.computer {
                rdp.computer = computer;
            }
        }
        let (domain, user) = match note.user.as_deref().map(split_domain) {
            Some((domain, user)) => (note.domain.or(domain.map(str::to_owned)), Some(user.to_owned())),
            None => (note.domain, None),
        };
        if rdp.domain.trim().is_empty() {
            if let Some(domain) = domain {
                rdp.domain = domain;
            }
        }
        if rdp.username.trim().is_empty() {
            if let Some(user) = user {
                rdp.username = user;
            }
        }
        if form.rdp_password.is_empty() && !form.rdp_password_stored {
            if let Some(password) = note.password {
                form.rdp_password = password;
            }
        }
        if form.host.trim().is_empty() {
            if let Some(host) = note.host {
                form.host = host;
            }
        }
    }
    true
}

/// Whether this is a remote desktop file or the command line of an RDP client.
pub fn is_rdp(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    rdp_file_args(text).is_some() || (first.contains("freerdp") || first == "rdesktop" || first.starts_with("mstsc") || first.starts_with("/v:")) && rdp_command_args(text).is_some()
}

/// Screen, sharing, the file for FreeRDP and further computers.
pub fn more(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm) {
    egui::Grid::new("rdp-cmdline")
        .num_columns(4)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            crate::automation::check(crate::classic::checkbox(ui, &mut form.preferences.rdp.console, tr("Console")), "rdp_tab.more.console")
                .on_hover_text(tr("FreeRDP /admin: connect to the console session."));
            crate::automation::check(crate::classic::checkbox(ui, &mut form.preferences.rdp.full_screen, tr("Full-screen")), "rdp_tab.more.full_screen")
                .on_hover_text(tr("FreeRDP /f"));
            dimension(ui, "rdp.width", tr("Width"), &mut form.preferences.rdp.width);
            ui.end_row();
            disabled_check(ui, "rdp.public", tr("Public"), tr("FreeRDP has no equivalent of mstsc /public."));
            crate::automation::check(crate::classic::checkbox(ui, &mut form.preferences.rdp.span, tr("Span")), "rdp_tab.more.span")
                .on_hover_text(tr("FreeRDP /span: span all monitors."));
            dimension(ui, "rdp.height", tr("Height"), &mut form.preferences.rdp.height);
            ui.end_row();
        });
    ui.add_space(GAP);
    ui.horizontal(|ui| {
        let l = row_label(ui, tr("Custom"), true);
        crate::automation::field(ui.add(
            egui::TextEdit::singleline(&mut form.preferences.rdp.command_parameters)
                .hint_text(tr("/sound /cert:ignore"))
                .desired_width(ui.available_width()),
        ), "rdp_tab.more.command_parameters")
        .labelled_by(l)
        .on_hover_text(tr("Extra FreeRDP options, separated by spaces; added last."));
    });
    ui.horizontal_wrapped(|ui| {
        let rdp = &mut form.preferences.rdp;
        crate::automation::check(crate::classic::checkbox(ui, &mut rdp.share_clipboard, tr("Share clipboard")), "rdp_tab.more.share_clipboard");
        crate::automation::check(crate::classic::checkbox(ui, &mut rdp.share_printers, tr("Share printers")), "rdp_tab.more.share_printers");
        crate::automation::check(crate::classic::checkbox(ui, &mut rdp.share_smart_cards, tr("Share smart cards")), "rdp_tab.more.share_smart_cards");
        crate::automation::check(crate::classic::checkbox(ui, &mut rdp.smart_sizing, tr("Smart sizing")), "rdp_tab.more.smart_sizing");
    });
    
    let count = form
        .preferences
        .rdp
        .custom_settings
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    if crate::automation::named(ui
        .add(crate::buttons::Button::new(crate::icons::SLIDERS, tr!("Custom RDP settings ({count})", count))), "rdp.custom")
        .on_hover_text(tr("Extra .rdp settings, one per line: name:s|i|b:value"))
        .clicked()
    {
        let draft = form.preferences.rdp.custom_settings.clone();
        ui.data_mut(|d| d.insert_temp(custom_id(), Some((draft, None::<String>))));
    }
    let profile_label = ui
        .horizontal(|ui| {
            let id = ui.label(tr("Profile")).id;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let pickers = rdp_pickers(ui);
                let mut p = pickers.lock().unwrap_or_else(|e| e.into_inner());
                if crate::automation::named(ui
                    .add_enabled(!p.browse.busy(), crate::buttons::Button::icon(crate::icons::FOLDER_OPEN, tr("Browse"))), "rdp_tab.more.browse")
                    .on_hover_text(tr("Choose an .rdp file for FreeRDP."))
                    .clicked()
                {
                    p.browse.start(
                        ui.ctx(),
                        PickKind::Open,
                        tr("Choose RDP profile"),
                        RDP_FILTER,
                        "",
                    );
                }
                ui.add_space(12.0);
                if crate::automation::named(ui
                    .add_enabled(!p.new.busy(), crate::buttons::Button::icon(crate::icons::FILE_PLUS, tr("New"))), "rdp_tab.more.new")
                    .on_hover_text(tr("Write an .rdp file from these settings and use it."))
                    .clicked()
                {
                    let name = format!(
                        "{}.rdp",
                        if form.name.trim().is_empty() {
                            "profile"
                        } else {
                            form.name.trim()
                        }
                    );
                    p.new.start(
                        ui.ctx(),
                        PickKind::Save,
                        "New RDP profile",
                        RDP_FILTER,
                        &name,
                    );
                }
            });
            id
        })
        .inner;
    crate::automation::field(ui.add(
        egui::TextEdit::singleline(&mut form.preferences.rdp.profile_path)
            .hint_text(tr(".rdp file for FreeRDP (optional)"))
            .desired_width(ui.available_width()),
    ), "rdp_tab.more.profile_path")
    .labelled_by(profile_label);
    take_picked(ui, form);
    ui.add_space(GAP);
    more_computers(ui, t, &mut form.preferences.rdp.more);
    custom_settings_editor(ui, form);
}


/// Further computers that are reached through the same server.
fn more_computers(ui: &mut Ui, t: &Tokens, more: &mut Vec<vault_core::RdpComputer>) {
    let mut remove = None;
    for (index, other) in more.iter_mut().enumerate() {
        ui.push_id(("rdp-more", index), |ui| {
            ui.horizontal(|ui| {
                let width = ((ui.available_width() - 28.0 - 3.0 * ui.spacing().item_spacing.x) / 3.0).max(40.0);
                let wrong = other.computer.trim().is_empty() || other.computer.trim().contains(char::is_whitespace);
                for (what, text, hint, bad, path) in [(tr("Name"), &mut other.name, "name", false, "name"), (tr("Computer"), &mut other.computer, "address", wrong, "address"), (tr("User"), &mut other.username, tr("user, if other"), false, "user")] {
                    let name = tr!("{what} of computer {}", index + 2, what);
                    let edit = egui::TextEdit::singleline(text).hint_text(hint).desired_width(width)
                        .text_color(if bad { t.danger } else { ui.visuals().text_color() });
                    let edit = ui.add(edit);
                    edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, &name));
                    crate::automation::field(edit, &format!("rdp.computer.{}.{path}", index + 2));
                }
                if crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::TRASH, tr("Remove this computer"))), &format!("rdp.computer.{}.remove", index + 2)).clicked() { remove = Some(index); }
            });
        });
    }
    if let Some(index) = remove { more.remove(index); }
    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PLUS, tr("Another computer")).hint(tr("One more computer that is reached through this server; choose it in the menu of the host"))), "rdp.add").clicked() {
        more.push(Default::default());
    }
}

fn row_label(ui: &mut Ui, label: &str, enabled: bool) -> egui::Id {
    let r = ui.add_enabled(enabled, egui::Label::new(label));
    ui.add_space((LABEL_W - r.rect.width()).max(4.0));
    r.id
}

fn disabled_check(ui: &mut Ui, path: &str, label: &str, why: &str) {
    let mut value = false;
    crate::automation::check(ui.add_enabled(false, crate::classic::check_widget(&mut value, label)), path)
        .on_disabled_hover_text(why);
}



fn dimension(ui: &mut Ui, path: &str, label: &str, value: &mut Option<u16>) {
    let l = ui.label(label);
    let id = l.id.with("text");
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| value.map(|v| v.to_string()).unwrap_or_default());
    let parsed = match text.trim() {
        "" => Some(None),
        t => t
            .parse::<u16>()
            .ok()
            .filter(|n| (320..=8192).contains(n))
            .map(Some),
    };
    let mut edit = egui::TextEdit::singleline(&mut text).desired_width(48.0);
    if parsed.is_none() {
        edit = edit.text_color(ui.visuals().error_fg_color);
    }
    let response = crate::automation::field(ui.add(edit), path).labelled_by(l.id);
    let response = if parsed.is_none() {
        response.on_hover_text(tr("Enter 320-8192 pixels, or leave empty."))
    } else {
        response
    };
    let parsed = match text.trim() {
        "" => Some(None),
        t => t
            .parse::<u16>()
            .ok()
            .filter(|n| (320..=8192).contains(n))
            .map(Some),
    };
    if let Some(v) = parsed {
        *value = v;
    }
    if response.has_focus() || parsed.is_none() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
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
    fn reference_rows_enable_only_preferences_applied_by_core() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 440.0])
            .build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                super::more(ui, &Tokens::get(ui.ctx()), &mut form);
            });
        harness.run();
        for label in [
            "Console",
            "Full-screen",
            "Span",
            "Custom",
            "Share clipboard",
            "Share printers",
            "Share smart cards",
            "Smart sizing",
        ] {
            assert!(
                !harness.get_by_label(label).accesskit_node().is_disabled(),
                "{label}"
            );
        }
        for label in ["Browse", "New", "Custom RDP settings (0)"] {
            assert!(
                !harness.get_by_label(label).accesskit_node().is_disabled(),
                "{label}"
            );
        }
        
        for label in ["Public"] {
            assert!(
                harness.get_by_label(label).accesskit_node().is_disabled(),
                "{label}"
            );
        }
    }
}

#[cfg(test)]
mod paste_tests {
    use super::*;

    fn pasted(text: &str) -> vault_core::RdpPreferences {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        paste(&mut form, text);
        form.preferences.rdp
    }

    #[test]
    fn domain_is_split_from_backslash_and_slash_users() {
        assert_eq!(split_domain("CORP\\alice"), (Some("CORP"), "alice"));
        assert_eq!(split_domain("corp/alice"), (Some("corp"), "alice"));
        assert_eq!(split_domain("alice@corp.example"), (None, "alice@corp.example"));
        assert_eq!(split_domain("\\alice"), (None, "\\alice"));
        let rdp = pasted("Host: desk.lan\nUser: CORP\\alice\nPassword: pw");
        assert_eq!(rdp.computer, "desk.lan");
        assert_eq!(rdp.domain, "CORP");
        assert_eq!(rdp.username, "alice");
    }

    #[test]
    fn existing_domain_is_kept_when_user_carries_one() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.preferences.rdp.domain = "KEEP".into();
        paste(&mut form, "/v:desk.lan /u:CORP\\alice");
        assert_eq!(form.preferences.rdp.domain, "KEEP");
        assert_eq!(form.preferences.rdp.username, "alice");
    }

    #[test]
    fn freerdp_and_rdesktop_command_lines_fill_the_form() {
        let rdp = pasted("xfreerdp /v:desk.lan:3390 /d:CORP /u:alice /p:\"pw\" /cert:ignore");
        assert_eq!((rdp.computer.as_str(), rdp.domain.as_str(), rdp.username.as_str()), ("desk.lan:3390", "CORP", "alice"));
        let rdp = pasted("rdesktop -u alice -d CORP -g 1280x1024 desk.lan");
        assert_eq!((rdp.computer.as_str(), rdp.domain.as_str(), rdp.username.as_str()), ("desk.lan", "CORP", "alice"));
        let rdp = pasted("-u alice -d CORP");
        assert_eq!((rdp.domain.as_str(), rdp.username.as_str()), ("CORP", "alice"));
        assert_eq!(rdp_command_args("/v:desk.lan /port:3390").and_then(|a| a.computer).as_deref(), Some("desk.lan:3390"));
        assert_eq!(rdp_command_args("ssh -p 2222 root@box"), None);
        assert_eq!(rdp_command_args("just some words"), None);
    }

    #[test]
    fn rdp_command_password_reaches_the_password_field() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        paste(&mut form, "xfreerdp /v:desk.lan /u:alice /p:hunter2");
        assert_eq!(form.rdp_password, "hunter2");
    }

    #[test]
    fn only_text_about_a_remote_desktop_is_taken_for_one() {
        for text in ["full address:s:desk.lan", "xfreerdp /v:desk.lan /u:alice", "mstsc /v:desk.lan", "/v:desk.lan /u:alice"] { assert!(is_rdp(text), "{text}"); }
        for text in ["mysql -u root -p", "ssh -p 2222 root@box", "just some words", "desk.lan", ""] { assert!(!is_rdp(text), "{text}"); }
    }

    #[test]
    fn rdp_file_contents_fill_the_form() {
        let rdp = pasted("screen mode id:i:2\r\nfull address:s:desk.lan:3390\r\nusername:s:CORP\\alice\r\n");
        assert_eq!((rdp.computer.as_str(), rdp.domain.as_str(), rdp.username.as_str()), ("desk.lan:3390", "CORP", "alice"));
        let rdp = pasted("full address:s:desk.lan\nusername:s:alice\ndomain:s:CORP");
        assert_eq!((rdp.computer.as_str(), rdp.domain.as_str(), rdp.username.as_str()), ("desk.lan", "CORP", "alice"));
    }
}

#[cfg(test)]
mod file_tests {
    #[test]
    fn new_rdp_file_carries_the_tab_settings() {
        let rdp = vault_core::RdpPreferences {
            computer: "desk.lan:3390".into(),
            use_profile_auth: false,
            username: "alice".into(),
            domain: "CORP".into(),
            width: Some(1280),
            full_screen: true,
            ..Default::default()
        };
        let text = super::rdp_file_text(&rdp);
        for want in [
            "full address:s:desk.lan:3390\r\n",
            "username:s:alice\r\n",
            "domain:s:CORP\r\n",
            "screen mode id:i:2\r\n",
            "desktopwidth:i:1280\r\n",
            "redirectclipboard:i:1\r\n",
            "redirectprinters:i:0\r\n",
        ] {
            assert!(text.contains(want), "{want:?} missing from {text:?}");
        }
        assert!(!text.contains("desktopheight"));
    }
}

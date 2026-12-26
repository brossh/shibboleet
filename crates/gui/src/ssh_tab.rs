



use crate::i18n::{mark, tr};
use egui::Ui;
use ssh_transport::algorithms::{AlgorithmRow, SshAlgorithms};

use crate::{app::ProfileForm, theme::Tokens};

pub const NO_MODEL: &str = mark("Only algorithms supported by this SSH client can be saved.");


pub const ROWS: [(&str, AlgorithmRow, usize); 5] = [
    (mark("Key exchange"), AlgorithmRow::Kex, 4),
    (mark("Host key"), AlgorithmRow::HostKey, 2),
    (mark("Encryption"), AlgorithmRow::Cipher, 2),
    (mark("Data integrity"), AlgorithmRow::Mac, 1),
    (mark("Compression"), AlgorithmRow::Compression, 1),
];

pub fn ui(ui: &mut Ui, _t: &Tokens, form: &mut ProfileForm) {
    let defaults = SshAlgorithms::default();
    let field_width = (ui.available_width() - 110.0).max(200.0);
    egui::Grid::new("ssh-tab")
        .num_columns(2)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            for (label, row, rows) in ROWS {
                let values = match row {
                    AlgorithmRow::Kex => (&mut form.preferences.ssh.kex, &defaults.kex),
                    AlgorithmRow::HostKey => {
                        (&mut form.preferences.ssh.host_keys, &defaults.host_key)
                    }
                    AlgorithmRow::Cipher => (&mut form.preferences.ssh.ciphers, &defaults.cipher),
                    AlgorithmRow::Mac => (&mut form.preferences.ssh.macs, &defaults.mac),
                    AlgorithmRow::Compression => {
                        (&mut form.preferences.ssh.compression, &defaults.compression)
                    }
                };
                let link = algorithm_picker(ui, tr(label), row, values.0, values.1);
                let mut value = if values.0.is_empty() {
                    values.1.join(", ")
                } else {
                    values.0.join(", ")
                };
                if row == AlgorithmRow::Compression {
                    ui.horizontal(|ui| {
                        let response = ui
                            .add(
                                
                                egui::TextEdit::multiline(&mut value)
                                    .desired_rows(1)
                                    .desired_width((ui.available_width() - 340.0).clamp(110.0, 200.0)),
                            )
                            .labelled_by(link.id)
                            .on_hover_text(tr(NO_MODEL));
                        crate::automation::mark(&response, &format!("{}.list", picker_path(row)));
                        if response.changed() {
                            *values.0 = ssh_transport::algorithms::parse_list(&value);
                        }
                        ui.add_space(8.0);
                        
                        crate::automation::check(crate::classic::checkbox(ui, &mut form.preferences.ssh.prefer_zlib, tr("Prefer zlib compression")), "ssh_tab.prefer_zlib");
                    });
                } else {
                    let response = ui
                        .add(
                            egui::TextEdit::multiline(&mut value)
                                .desired_rows(rows)
                                .desired_width(field_width),
                        )
                        .labelled_by(link.id)
                        .on_hover_text(tr(NO_MODEL));
                    crate::automation::mark(&response, &format!("{}.list", picker_path(row)));
                    if response.changed() {
                        *values.0 = ssh_transport::algorithms::parse_list(&value);
                    }
                }
                ui.end_row();
                if row == AlgorithmRow::Kex {
                    ui.label("");
                    only_post_quantum(ui, &mut form.preferences.ssh.kex, &defaults.kex);
                    ui.end_row();
                }
            }
            let l = ui.label(tr("DH gex min bits"));
            ui.horizontal(|ui| {
                gex_bits(ui, l.id, &mut form.preferences.ssh.dh_gex_min_bits);
                ui.add_space(8.0);
                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SLIDERS, tr("SSH timeouts"))), "ssh_tab.ssh_timeouts").clicked() {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(egui::Id::unique("ssh-timeouts"), true));
                }
            });
            ui.end_row();
        });
    
    timeouts_dialog(ui.ctx(), form);
}

/// The list of the profile stays the only thing that is saved.
fn only_post_quantum(ui: &mut Ui, chosen: &mut Vec<String>, defaults: &[String]) {
    use ssh_transport::algorithms::is_post_quantum;
    let mut only = !chosen.is_empty() && chosen.iter().all(|name| is_post_quantum(name));
    let hover = tr("Without such an exchange the connection is refused. Servers need OpenSSH 9.0 or later.");
    if crate::automation::check(crate::classic::checkbox(ui, &mut only, tr("Only key exchange that is safe against quantum computers")), "ssh_tab.only_post_quantum.only").on_hover_text(hover).changed() {
        *chosen = if only { defaults.iter().filter(|name| is_post_quantum(name)).cloned().collect() } else { Vec::new() };
    }
}

fn timeouts_dialog(ctx: &egui::Context, form: &mut ProfileForm) {
    let open = ctx
        .data(|d| d.get_temp::<bool>(egui::Id::unique("ssh-timeouts")).unwrap_or(false));
    if !open {
        return;
    }
    let mut open = true;
    crate::dialogs::Dialog::new(tr("SSH timeouts"))
        .open(&mut open)
        
        .resizable(false)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(tr("Leave a field on its default when you want the client's built-in value."))
                    .weak()
                    .small(),
            );
            ui.add_space(6.0);
            let t = Tokens::get(ui.ctx());
            crate::widgets::group_box(ui, tr("Connection timing"), t.card, |ui| {
            timeout_field(
                ui,
                "ssh.keep_alive",
                tr("Keep-alive interval"),
                &mut form.preferences.ssh.keep_alive_seconds,
                15,
            );
            timeout_field(
                ui,
                "ssh.connect_timeout",
                tr("Connect timeout"),
                &mut form.preferences.ssh.connect_timeout_seconds,
                20,
            );
            });
            ui.add_space(6.0);
            crate::dialogs::footer(ui, |ui| {
                if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Close"))), "ssh_tab.timeouts_dialog.close").clicked() {
                    ui.ctx()
                        .data_mut(|d| d.remove::<bool>(egui::Id::unique("ssh-timeouts")));
                }
                if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::UNDO, tr("Reset to defaults"))), "ssh_tab.timeouts_dialog.reset_to_defaults").clicked() {
                    form.preferences.ssh.keep_alive_seconds = None;
                    form.preferences.ssh.connect_timeout_seconds = None;
                }
            });
        });
    if !open {
        ctx.data_mut(|d| d.remove::<bool>(egui::Id::unique("ssh-timeouts")));
    }
}

fn timeout_field(ui: &mut Ui, path: &str, label: &str, value: &mut Option<u32>, default: u32) {
    ui.horizontal(|ui| {
        let mut enabled = value.is_some();
        if crate::automation::check(crate::classic::checkbox(ui, &mut enabled, label), &format!("{path}.enabled")).changed() {
            *value = if enabled { Some(default) } else { None };
        }
        if let Some(v) = value {
            let mut n = *v;
            if crate::automation::field(ui
                .add(egui::DragValue::new(&mut n).range(1..=86400).suffix(tr(" s"))), &format!("{path}.seconds"))
                .changed()
            {
                *value = Some(n);
            }
        } else {
            ui.label(egui::RichText::new(tr!("{default} s (default)", default)).weak());
        }
    });
}



/// The automation name of a list of algorithms.
fn picker_path(row: AlgorithmRow) -> &'static str {
    match row {
        AlgorithmRow::Kex => "ssh.kex",
        AlgorithmRow::HostKey => "ssh.host_key",
        AlgorithmRow::Cipher => "ssh.cipher",
        AlgorithmRow::Mac => "ssh.mac",
        AlgorithmRow::Compression => "ssh.compression",
    }
}

fn algorithm_picker(
    ui: &mut Ui,
    label: &str,
    row: AlgorithmRow,
    values: &mut Vec<String>,
    defaults: &[String],
) -> egui::Response {
    let supported = ssh_transport::algorithms::supported(row);
    let summary = if values.is_empty() {
        tr("client defaults").to_string()
    } else {
        values.join(", ")
    };
    let resp = crate::buttons::Button::new(crate::icons::SHIELD, label)
        .menu(ui, |ui| {
            ui.label(
                egui::RichText::new(tr("Tick what to offer. The field lists it in order of preference."))
                    .weak()
                    .small(),
            );
            ui.add_space(4.0);
            for name in &supported {
                // An empty list means the defaults, so those are the ticked ones.
                let mut chosen = if values.is_empty() { defaults.to_vec() } else { values.clone() };
                let mut checked = chosen.contains(name);
                if crate::automation::named(crate::widgets::menu_checkbox(ui, &mut checked, name), &format!("{}.offer.{}", picker_path(row), name.to_ascii_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_"))).changed() {
                    if checked {
                        chosen.push(name.clone());
                    } else {
                        chosen.retain(|v| v != name);
                    }
                    // Unticking the last one would silently bring all defaults back.
                    if !chosen.is_empty() {
                        *values = chosen;
                    }
                }
            }
            ui.separator();
            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::UNDO, tr("Use client defaults"))), "ssh_tab.algorithm_picker.use_client_defaults").clicked() {
                values.clear();
                ui.close();
            }
        })
        .response
        .on_hover_text(summary);
    crate::automation::mark(&resp, picker_path(row));
    resp
}

fn gex_bits(ui: &mut Ui, label: egui::Id, value: &mut u16) {
    let id = label.with("text");
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| value.to_string());
    let parse = |t: &str| {
        t.trim()
            .parse::<u16>()
            .ok()
            .filter(|n| (2048..=8192).contains(n))
    };
    let invalid = parse(&text).is_none();
    let mut edit = egui::TextEdit::singleline(&mut text).desired_width(70.0);
    if invalid {
        edit = edit.text_color(ui.visuals().error_fg_color);
    }
    let response = ui
        .add(edit)
        .labelled_by(label)
        .on_hover_text(tr("2048-8192 bits"));
    crate::automation::mark(&response, "ssh.gex_bits");
    let parsed = parse(&text);
    if let Some(n) = parsed {
        *value = n;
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
    use crate::theme;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn algorithm_menu_ticks_the_defaults_and_unticking_keeps_the_rest() {
        use egui_kittest::kittest::Queryable;
        let defaults = SshAlgorithms::default().cipher;
        let expected = defaults.clone();
        let mut h = egui_kittest::Harness::builder().with_size([700.0, 700.0]).build_ui_state(
            move |ui, values: &mut Vec<String>| { algorithm_picker(ui, "Encryption", AlgorithmRow::Cipher, values, &defaults); },
            Vec::new(),
        );
        h.run();
        h.get_by_label("Encryption").click();
        h.run();
        for name in &expected {
            assert_eq!(h.get_by_label(name).accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "{name}");
        }
        h.get_by_label(&expected[0]).click();
        h.run();
        assert_eq!(h.state().as_slice(), &expected[1..]);
    }

    #[test]
    fn timeouts_window_opens_and_closes_without_changing_the_form() {
        let form = crate::app::ProfileForm::new(&crate::settings::Settings::default());
        let mut h = Harness::builder().with_size([900.0, 700.0]).build_ui_state(|ui, form| {
            theme::install_fonts(ui.ctx());
            timeouts_dialog(ui.ctx(), form);
        }, form);
        h.ctx.data_mut(|d| d.insert_temp(egui::Id::unique("ssh-timeouts"), true));
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Window, "SSH timeouts");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog").click(); h.run();
        assert!(h.query_by_label("SSH timeouts").is_none());
        assert!(h.state().preferences.ssh.connect_timeout_seconds.is_none());
    }

    #[test]
    fn rows_match_the_reference_and_show_the_transport_lists() {
        let mut harness = Harness::builder().with_size([620.0, 360.0]).build_ui(|ui| {
            theme::install_fonts(ui.ctx());
            theme::apply(ui.ctx());
            let t = Tokens::get(ui.ctx());
            let mut form = crate::app::ProfileForm::new(&crate::settings::Settings::default());
            super::ui(ui, &t, &mut form);
        });
        harness.run();
        for label in ["SSH timeouts"] {
            assert!(
                !harness.get_by_label(label).accesskit_node().is_disabled(),
                "{label}"
            );
        }
        assert!(harness
            .get_all_by_role(egui::accesskit::Role::MultilineTextInput)
            .any(|n| !n.accesskit_node().is_disabled()));
        assert!(!harness
            .get_by_label("Prefer zlib compression")
            .accesskit_node()
            .is_disabled());
        assert!(harness
            .get_all_by_label("DH gex min bits")
            .any(|n| n.value().as_deref() == Some("3072") && !n.accesskit_node().is_disabled()));
        
        SshAlgorithms::default().to_preferred().expect("valid");
    }
}

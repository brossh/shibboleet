





use crate::classic::ComboExt as _;
use crate::i18n::{mark, tr};
use egui::{Align, Layout, Ui};

use crate::{app::ProfileForm, theme::Tokens, widgets::group_box};

const ROW_GAP: f32 = 7.0;
const LABEL_W: f32 = 176.0;
const UNAVAILABLE: &str = mark("Disabled by a related option.");

pub fn ui(ui: &mut Ui, t: &Tokens, core: &crate::core::Core, form: &mut ProfileForm) {
    let gap = 14.0;
    let left_w = ((ui.available_width() - gap) * 0.5).floor();
    let right_w = ui.available_width() - gap - left_w;

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(left_w);
            group_box(ui, tr("Connection"), t.card, |ui| {
                let p = &mut form.preferences.options;
                checkbox(ui, "options.reconnect", tr("Automatically reconnect"), &mut p.reconnect, true);
                text_row(
                    ui,
                    tr("First retry after (seconds)"),
                    &mut p.reconnect_timeout_secs,
                    48.0,
                    p.reconnect,
                );
                checkbox(ui, "options.ipv6", tr("Prefer IPv6"), &mut p.ipv6, true);
                text_string_row(
                    ui,
                    tr("Connect from (local address)"),
                    &mut p.connect_interface,
                    ui.available_width(),
                    true,
                );
            });
            ui.add_space(12.0);
            group_box(ui, tr("Safety"), t.card, |ui| {
                crate::automation::check(crate::classic::checkbox(ui, &mut form.preferences.park.protected, tr("Protected server")), "options_tab.protected")
                    .on_hover_text(tr("For servers where a mistake is costly: everything is marked in red, and a dangerous command waits until you confirm it."));
                ui.add_space(ROW_GAP);
                let label = ui.label(tr("What AI agents may do on this server")).id;
                let access = crate::assistants_ui::access_box(ui, "server-agents", "options.agents", &mut form.preferences.park.agents, Some(label));
                crate::automation::mark(&access, "options.agent_access");
                crate::dialogs::description(ui, crate::assistants_ui::explanation(form.preferences.park.agents));
                ui.add_space(ROW_GAP);
                let label = ui.label(tr("Password for sudo")).id;
                let hint = if form.forget_sudo_password { tr("Will be deleted") } else if form.sudo_password_stored { tr("Saved in the vault") } else { tr("Not saved") };
                ui.horizontal(|ui| {
                    let forget = form.sudo_password_stored && !form.forget_sudo_password;
                    let width = ui.available_width() - if forget { 90.0 } else { 0.0 };
                    let field = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut form.sudo_password).password(true).hint_text(hint).desired_width(width)), "options.sudo_password").labelled_by(label);
                    if field.changed() { form.forget_sudo_password = false; }
                    if forget && crate::automation::button(ui.button(tr("Forget")), "options_tab.forget").clicked() {
                        form.forget_sudo_password = true;
                        zeroize::Zeroize::zeroize(&mut form.sudo_password);
                    }
                });
                crate::dialogs::description(ui, tr("Kept in the encrypted vault. Shibboleet offers it where sudo asks, uses it for files opened as administrator, and enters it for AI agents. An agent never sees it."));
            });
        });

        ui.vertical(|ui| {
            ui.set_width(right_w);
            group_box(ui, tr("After login"), t.card, |ui| {
                let p = &mut form.preferences.options;
                combo_bool_row(
                    ui,
                    "options.open_terminal", tr("Open terminal"),
                    &mut p.open_terminal_on_login,
                    [tr("Never"), tr("After successful connection")],
                    true,
                );
                combo_bool_row(
                    ui,
                    "options.open_desktop", tr("Open remote desktop"),
                    &mut p.open_rdp_on_login,
                    [tr("Never"), tr("After successful connection")],
                    true,
                );
                checkbox(ui, "options.open_sftp", tr("Open SFTP"), &mut p.open_sftp_on_login, true);
                ui.add_space(2.0);
                let command_label = ui.label(tr("Run a command on this computer")).id;
                crate::automation::field(ui
                    .add(
                    egui::TextEdit::singleline(&mut p.local_command)
                        .hint_text(tr("Optional"))
                        .desired_width(ui.available_width()),
                ), "options_tab.local_command")
                .labelled_by(command_label)
                .on_hover_text(if cfg!(windows) {
                    tr("Runs with cmd.exe after the profile connects.")
                } else {
                    tr("Runs with /bin/sh after the profile connects.")
                });
                ui.add_space(ROW_GAP);
                checkbox(
                    ui,
                    "options.reexecute", tr("Run it again after a reconnect"),
                    &mut p.reexecute_local_command,
                    true,
                );
                checkbox(
                    ui,
                    "options.terminate", tr("Stop it on disconnect"),
                    &mut p.terminate_on_disconnect,
                    true,
                );
            });

            ui.add_space(12.0);
            checkbox(
                ui,
                "options.banner", tr("Show the server's login banner"),
                &mut form.preferences.options.show_banner,
                true,
            );
            checkbox(
                ui,
                "options.logout", tr("Log out when the last window is closed"),
                &mut form.preferences.options.logout_when_idle,
                true,
            );
            ui.add_space(12.0);
            crate::follow_ui::ui(ui, t, core, form);
        });
    });
}

fn text_row(ui: &mut Ui, label: &str, value: &mut u16, width: f32, enabled: bool) {
    ui.horizontal(|ui| {
        let id = ui
            .allocate_ui_with_layout(
                egui::vec2(LABEL_W, ui.spacing().interact_size.y),
                Layout::left_to_right(Align::Center),
                |ui| ui.label(label),
            )
            .inner
            .id;
        let response = ui
            .add_enabled_ui(enabled, |ui| {
                ui.add_sized(
                    [
                        width.min(ui.available_width()),
                        ui.spacing().interact_size.y,
                    ],
                    egui::DragValue::new(value).range(1..=600),
                )
            })
            .inner
            .labelled_by(id);
        crate::automation::mark(&response, "options.retry_delay");
        if !enabled {
            response.on_disabled_hover_text(tr(UNAVAILABLE));
        }
    });
    ui.add_space(ROW_GAP);
}

fn text_string_row(ui: &mut Ui, label: &str, value: &mut String, width: f32, enabled: bool) {
    ui.horizontal(|ui| {
        let id = ui
            .allocate_ui_with_layout(
                egui::vec2(LABEL_W, ui.spacing().interact_size.y),
                Layout::left_to_right(Align::Center),
                |ui| ui.label(label),
            )
            .inner
            .id;
        let response = ui
            .add_enabled_ui(enabled, |ui| {
                ui.add_sized(
                    [
                        width.min(ui.available_width()),
                        ui.spacing().interact_size.y,
                    ],
                    egui::TextEdit::singleline(value),
                )
            })
            .inner
            .labelled_by(id);
        crate::automation::mark(&response, "options.bind_address");
        if !enabled {
            response.on_disabled_hover_text(tr(UNAVAILABLE));
        }
    });
    ui.add_space(ROW_GAP);
}

fn combo_bool_row(ui: &mut Ui, path: &str, label: &str, value: &mut bool, choices: [&str; 2], enabled: bool) {
    ui.horizontal(|ui| {
        let id = ui
            .allocate_ui_with_layout(
                egui::vec2(LABEL_W, ui.spacing().interact_size.y),
                Layout::left_to_right(Align::Center),
                |ui| ui.label(label),
            )
            .inner
            .id;
        let response = ui
            .add_enabled_ui(enabled, |ui| {
                let combo = egui::ComboBox::from_id_salt(("options", label))
                    .selected_text(choices[usize::from(*value)])
                    .width(ui.available_width())
                    .show_styled(ui, |ui| {
                        crate::automation::named(ui.selectable_value(value, false, choices[0]), &format!("{path}.never"));
                        crate::automation::named(ui.selectable_value(value, true, choices[1]), &format!("{path}.connected"));
                    })
                    .response
                    .labelled_by(id);
                crate::automation::named(combo, path)
            })
            .response;
        if !enabled {
            response.on_disabled_hover_text(tr(UNAVAILABLE));
        }
    });
    ui.add_space(ROW_GAP);
}

fn checkbox(ui: &mut Ui, path: &str, label: &str, checked: &mut bool, enabled: bool) {
    let response = crate::automation::check(ui.add_enabled(enabled, crate::classic::check_widget(checked, label)), path);
    if !enabled {
        response.on_disabled_hover_text(tr(UNAVAILABLE));
    }
    ui.add_space(ROW_GAP);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    fn core() -> (tempfile::TempDir, tokio::runtime::Runtime, std::sync::Arc<crate::core::Core>) {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let core = crate::core::Core::new(crate::paths::Paths::under(dir.path()), rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
        (dir, rt, core)
    }

    #[test]
    fn options_with_runtime_behavior_are_editable() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.preferences.options.reconnect = true;
        
        let (_dir, _rt, core) = core();
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 360.0])
            .build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                let theme = Tokens::get(ui.ctx());
                super::ui(ui, &theme, &core, &mut form);
            });
        harness.run();
        for label in [
            "Automatically reconnect",
            "First retry after (seconds)",
            "Open terminal",
            "Open remote desktop",
            "Open SFTP",
            "Run a command on this computer",
            "Show the server's login banner",
            "Log out when the last window is closed",
        ] {
            assert!(
                !harness.get_by_label(label).accesskit_node().is_disabled(),
                "{label}"
            );
        }
    }

    #[test]
    fn new_profile_options_show_defaults_and_supported_rows_are_editable() {
        let form = ProfileForm::new(&crate::settings::Settings::default());
        let defaults = vault_core::OptionsPreferences::default();
        assert_eq!(form.preferences.options, defaults);

        let mut form = form;
        
        let (_dir, _rt, core) = core();
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 560.0])
            .build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                let theme = Tokens::get(ui.ctx());
                super::ui(ui, &theme, &core, &mut form);
            });
        harness.run();
        for label in [
            "Automatically reconnect",
            "Open terminal",
            "Open remote desktop",
            "Open SFTP",
            "Run a command on this computer",
            "Run it again after a reconnect",
            "Stop it on disconnect",
            "Prefer IPv6",
            "Connect from (local address)",
            "Show the server's login banner",
            "Log out when the last window is closed",
        ] {
            assert!(
                !harness.get_by_label(label).accesskit_node().is_disabled(),
                "new-profile {label} should be editable"
            );
        }
    }
}

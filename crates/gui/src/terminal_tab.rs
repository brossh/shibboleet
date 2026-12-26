





use crate::classic::ComboExt as _;
use crate::i18n::{mark, tr};
use egui::{Align, Layout, Ui};

use crate::{app::ProfileForm, theme::Tokens, widgets::group_box};

const LABEL_W: f32 = 122.0;

/// Caption of a row; the controls after it start in one column.
fn caption(ui: &mut Ui, text: &str) -> egui::Response {
    ui.allocate_ui_with_layout(
        egui::vec2(LABEL_W, ui.spacing().interact_size.y),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(LABEL_W);
            ui.label(text)
        },
    )
    .inner
}
const GAP: f32 = 7.0;

/// Set for a moment when the person wants to see the recorded sessions.
pub fn open_recordings_id() -> egui::Id {
    egui::Id::unique("terminal-open-recordings")
}

fn dimensions_open_id() -> egui::Id {
    egui::Id::unique("terminal-tab-dimensions-open")
}

pub fn ui(ui: &mut Ui, t: &Tokens, form: &mut ProfileForm) {
    let gap = 14.0;
    let left_w = ((ui.available_width() - gap) * 0.5).floor();
    let right_w = ui.available_width() - gap - left_w;

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(left_w);
            group_box(ui, tr("Terminal"), t.card, |ui| {
                protocol_row(ui, &mut form.term);
                let p = &mut form.preferences.terminal;
                let mut keys = |ui: &mut Ui| {
                        crate::automation::check(crate::classic::checkbox(ui, &mut p.alt_backspace, tr("Backspace sends ^H")), "terminal.alt_backspace")
                            .on_hover_text(tr("Backspace sends ^H (0x08) instead of DEL (0x7f)."));
                        crate::automation::check(crate::classic::checkbox(ui, &mut p.alt_fn, tr("PuTTY function keys")), "terminal.alt_fn")
                            .on_hover_text(tr("F1-F20 send PuTTY's ESC[n~ form (F1 = ESC[11~) instead of xterm's."));
                        crate::automation::check(crate::classic::checkbox(ui, &mut p.alt_shift_fn, tr("Shift+F1 sends F11")), "terminal.alt_shift_fn")
                            .on_hover_text(tr("Shift+F1-F10 send F11-F20, as PuTTY does (Shift+F1 = F11)."));
                };
                // Two columns only when the captions fit without breaking.
                let columns = ui.available_width() >= 300.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.vertical(|ui| {
                        crate::automation::check(crate::classic::checkbox(ui, &mut p.beep, tr("Beep on a bell")), "terminal.beep")
                            .on_hover_text(tr("A bell (BEL) from the server makes a sound and flashes the terminal."));
                        crate::automation::check(crate::classic::checkbox(ui, &mut p.copy_on_select, tr("Copy on select")), "terminal.copy_on_select")
                            .on_hover_text(tr("Copy selected terminal text when the mouse button is released. Enabled by default."));
                        crate::automation::check(crate::classic::checkbox(ui, &mut p.clickable_links, tr("Clickable links")), "terminal.clickable_links")
                            .on_hover_text(tr("Underline URLs in the terminal; Ctrl+click opens one in the OS default browser (file:// links are never opened). Enabled by default."));
                        crate::automation::check(crate::classic::checkbox(ui, &mut p.application_cursor, tr("Application cursor keys")), "terminal.application_cursor")
                            .on_hover_text(tr("Start in application cursor mode: arrows send ESC O A..D."));
                        if !columns { keys(ui); }
                    });
                    if columns { ui.vertical(&mut keys); }
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let shown = if p.palette.is_empty() { tr("Built-in").to_owned() } else { p.palette.clone() };
                    let label = caption(ui, tr("Color palette"))
                        .id;
                    {
                        let palette = egui::ComboBox::from_id_salt("terminal-tab-palette")
                            .selected_text(shown)
                            .width(ui.available_width())
                            .truncate()
                            .height(320.0)
                            .show_styled(ui, |ui| {
                                
                                
                                let search_id = egui::Id::unique("terminal-tab-palette-search");
                                let mut query = ui.data_mut(|d| {
                                    d.get_temp_mut_or_default::<String>(search_id).clone()
                                });
                                crate::automation::field(ui.add(
                                    egui::TextEdit::singleline(&mut query)
                                        .hint_text(tr("Search\u{2026}"))
                                        .desired_width(f32::INFINITY),
                                ), "terminal.palette.search");
                                ui.data_mut(|d| d.insert_temp(search_id, query.clone()));
                                crate::automation::named(ui.selectable_value(&mut p.palette, String::new(), tr("Built-in")), "terminal.palette.default");
                                for name in crate::palette::matching(&query) {
                                    let key = name.to_ascii_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_");
                                    crate::automation::named(ui.selectable_value(&mut p.palette, name.to_owned(), name), &format!("terminal.palette.item.{key}"));
                                }
                            })
                            .response
                            .labelled_by(label);
                        crate::automation::field(palette, "terminal.palette");
                    }
                });
                ui.horizontal(|ui| {
                    const HINT: &str = mark("Two hexadecimal digits: background, then text color. 07 is light gray on black.");
                    let caption = caption(ui, tr("Color code"))
                        .on_hover_text(tr(HINT))
                        .id;
                    let attribute = ui
                        .add(egui::TextEdit::singleline(&mut p.color_scheme).desired_width(34.0))
                        .on_hover_text(tr(HINT))
                        .labelled_by(caption);
                    crate::automation::mark(&attribute, "terminal.color_scheme");
                    if let Err(e) = audit::observe(crate::palette::parse_attribute(&p.color_scheme), "gui", "ui", file!(), line!()) {
                        attribute.on_hover_text(e);
                        ui.colored_label(t.danger, "!");
                    }
                });
                ui.horizontal(|ui| {
                    let caption = ui.allocate_ui_with_layout(
                        egui::vec2(LABEL_W, ui.spacing().interact_size.y),
                        Layout::left_to_right(Align::Center),
                        |ui| ui.add(egui::Label::new(tr("Background opacity"))),
                    )
                    .inner
                    .on_hover_text(tr("Terminal background transparency (100 = fully opaque). Text stays opaque."))
                    .id;
                    
                    
                    
                    let value_w = ui.spacing().interact_size.x.max(64.0) + ui.spacing().item_spacing.x;
                    ui.spacing_mut().slider_width = (ui.available_width() - value_w).max(40.0);
                    crate::automation::slider(ui, &mut p.opacity, 0..=100, 1.0, "%", caption, "terminal.opacity")
                        .on_hover_text(tr("Terminal background transparency (100 = fully opaque). Applies to the next opened terminal."));
                });
                let close = match p.close_on_exit_code {
                    Some(0) => tr("When the shell exits normally").to_owned(),
                    Some(n) => tr!("On exit code {n}", n),
                    None => tr("Never").to_owned(),
                };
                ui.horizontal(|ui| {
                    let id = caption(ui, tr("Close the terminal"))
                        .id;
                    let close_policy = egui::ComboBox::from_id_salt("terminal-auto-close")
                        .selected_text(close)
                        .width(ui.available_width())
                        .show_styled(ui, |ui| {
                            crate::automation::named(ui.selectable_value(&mut p.close_on_exit_code, None, tr("Never")), "terminal.close_policy.never");
                            crate::automation::named(ui.selectable_value(&mut p.close_on_exit_code, Some(0), tr("When the shell exits normally")), "terminal.close_policy.normal");
                        })
                        .response
                        .labelled_by(id)
                        .on_hover_text(tr("Close the terminal window when the shell exits with this status."));
                    crate::automation::field(close_policy, "terminal.close_policy");
                });
                
                
                ui.horizontal_wrapped(|ui| {
                    crate::automation::check(crate::classic::checkbox(ui, &mut p.window_title, tr("Server may set the title")), "terminal.window_title")
                        .on_hover_text(tr("Programs on the server can change the title of the terminal tab."));
                    crate::automation::check(crate::classic::checkbox(ui, &mut p.recording, tr("Record sessions")), "terminal.recording")
                        .on_hover_text(tr("Save the terminal output of every session of this profile to a text file of its own. Passwords and keys that Shibboleet recognises are cut out."));
                    if p.recording && crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Recordings"))), "terminal.recordings").clicked() {
                        ui.ctx().data_mut(|d| d.insert_temp(open_recordings_id(), true));
                    }
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::TABLE_COLUMNS, tr("Window dimensions"))), "terminal.dimensions").clicked() {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(dimensions_open_id(), true));
                    }
                });
            });
        });

        ui.vertical(|ui| {
            ui.set_width(right_w.min(ui.available_width()));
            let p = &mut form.preferences.terminal;
            group_box(ui, "", t.card, |ui| {
                let label = crate::automation::check(crate::classic::checkbox(ui, &mut p.execute_remote_command, tr("Run a command after login")), "terminal.execute_remote_command");
                let command = ui.add_enabled(
                    p.execute_remote_command,
                    egui::TextEdit::singleline(&mut p.remote_command)
                        .desired_width(ui.available_width()),
                )
                .labelled_by(label.id)
                .on_hover_text(tr("Runs this command in the remote terminal after the shell opens."))
                .on_disabled_hover_text(tr("Tick the option above to enter a command."));
                crate::automation::mark(&command, "terminal.remote_command");
                if p.execute_remote_command && p.remote_command.trim().is_empty() {
                    crate::automation::problem(&ui.colored_label(t.warning, tr("Enter a command, or untick the option.")));
                }
            });

            ui.add_space(8.0);
            group_box(ui, "", t.card, |ui| {
                crate::automation::check(crate::classic::checkbox(ui, &mut p.x11_forwarding, tr("X11 forwarding")), "terminal.x11_forwarding").on_hover_text(
                    tr("X clients run on the server open windows on this display."),
                );
                ui.horizontal(|ui| {
                    let label = ui.label(tr("Display")).id;
                    let display = ui.add_enabled(
                        p.x11_forwarding,
                        egui::TextEdit::singleline(&mut p.x11_display)
                            .desired_width(ui.available_width()),
                    )
                    .labelled_by(label)
                    .on_hover_text(tr("For example :0. Empty: this session's $DISPLAY."))
                    .on_disabled_hover_text(tr("Tick X11 forwarding to choose a display."));
                    crate::automation::mark(&display, "terminal.x11_display");
                });
                if p.x11_forwarding && !x11_display_valid(&p.x11_display) {
                    crate::automation::problem(&ui.colored_label(t.warning, tr("Display must look like :0, :0.0 or host:0.")));
                }
            });

            ui.add_space(8.0);
            crate::automation::check(crate::classic::checkbox(ui, &mut p.agent_forwarding, tr("Forward the authentication agent")), "terminal.agent_forwarding")
                .on_hover_text(tr("The server's agent requests go to the local agent at $SSH_AUTH_SOCK."));
        });
    });

    let mut open = ui
        .ctx()
        .data_mut(|d| d.get_temp::<bool>(dimensions_open_id()).unwrap_or(false));
    if open {
        crate::dialogs::Dialog::new(tr("Window dimensions"))
            .open(&mut open)
            
            .resizable(false)
            .show(ui.ctx(), |ui| {
                let t = Tokens::get(ui.ctx());
                crate::widgets::group_box(ui, tr("Terminal grid"), t.card, |ui| {
                ui.horizontal(|ui| { let label = ui.label(tr("Columns")).id; crate::automation::slider(ui, &mut form.cols, 20..=300, 1.0, "", label, "terminal.dimensions.columns") });
                ui.horizontal(|ui| { let label = ui.label(tr("Rows")).id; crate::automation::slider(ui, &mut form.rows, 5..=120, 1.0, "", label, "terminal.dimensions.rows") });
                });
                crate::dialogs::footer(ui, |ui| { if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Close"))), "terminal.dimensions.close").clicked() { ui.close_kind(egui::UiKind::Window); } });
            });
    }
    ui.ctx()
        .data_mut(|d| d.insert_temp(dimensions_open_id(), open));
}

fn protocol_row(ui: &mut Ui, term: &mut String) {
    ui.horizontal(|ui| {
        let label = caption(ui, tr("Terminal type"))
            .id;
        let protocol = egui::ComboBox::from_id_salt("terminal-protocol")
            .selected_text(term.as_str())
            .width(ui.available_width())
            .show_styled(ui, |ui| {
                
                
                for option in ["xterm", "xterm-256color", "vt100"] {
                    let path = format!("terminal.protocol.{}", option.replace('-', "_"));
                    crate::automation::named(ui.selectable_value(term, option.to_owned(), option), &path);
                }
            })
            .response
            .labelled_by(label);
        crate::automation::field(protocol, "terminal.protocol");
    });
    ui.add_space(GAP);
}

fn x11_display_valid(display: &str) -> bool {
    let display = display.trim();
    if display.is_empty() {
        return true;
    }
    let Some((_, number)) = display.rsplit_once(':') else {
        return false;
    };
    let (display, screen) = number.split_once('.').unwrap_or((number, "0"));
    display.bytes().all(|b| b.is_ascii_digit())
        && display.parse::<u16>().is_ok()
        && !screen.is_empty()
        && screen.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn reference_controls_enable_terminal_settings_with_runtime_support() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 360.0])
            .build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                let theme = Tokens::get(ui.ctx());
                super::ui(ui, &theme, &mut form);
            });
        harness.run();
        
        
        for label in [
            "Run a command after login",
            "Backspace sends ^H",
            "Application cursor keys",
            "PuTTY function keys",
            tr("Shift+F1 sends F11"),
            "Beep on a bell",
            "Forward the authentication agent",
            "X11 forwarding",
        ] {
            assert!(
                harness
                    .get_all_by_role(egui::accesskit::Role::CheckBox)
                    .any(|n| n.accesskit_node().label().as_deref() == Some(label)
                        && !n.accesskit_node().is_disabled()),
                "{label}"
            );
        }
        assert!(harness
            .get_all_by_label("Close the terminal")
            .any(|n| !n.accesskit_node().is_disabled()));
        drop(harness);
        assert_eq!(form.term, "xterm");
    }

    #[test]
    fn x11_display_accepts_x_display_names_only() {
        for ok in ["", ":0", ":10.1", "localhost:0", "unix:1.0"] {
            assert!(x11_display_valid(ok), "{ok}");
        }
        for bad in ["0", ":", ":x", ":+1", ":70000", "host:0.", "host:0.a"] {
            assert!(!x11_display_valid(bad), "{bad}");
        }
    }

    #[test]
    fn opacity_slider_is_live_and_fits_its_column_when_narrow() {
        const W: f32 = 600.0;
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.preferences.terminal.opacity = 73;
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([W, 420.0])
            .build_ui(|ui| {
                
                crate::theme::apply(ui.ctx());
                crate::theme::install_fonts(ui.ctx());
                let theme = Tokens::get(ui.ctx());
                super::ui(ui, &theme, &mut form);
            });
        harness.run();
        harness.get_by_role_and_label(egui::accesskit::Role::Label, "Background opacity");
        let slider = harness.get_by_role(egui::accesskit::Role::Slider);
        let node = slider.accesskit_node();
        assert!(!node.is_disabled());
        assert_eq!(node.numeric_value(), Some(73.0));
        let bounds = node.raw_bounds().expect("slider bounds");
        
        assert!(
            bounds.x1 <= f64::from((W - 14.0) * 0.5),
            "slider ends at {}",
            bounds.x1
        );
    }

    #[test]
    fn palette_and_color_code_are_visible_and_live() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 420.0])
            .build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                let theme = Tokens::get(ui.ctx());
                super::ui(ui, &theme, &mut form);
            });
        harness.run();
        let palette = harness.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Color palette");
        assert!(!palette.accesskit_node().is_disabled());
        assert!(
            harness
                .get_all_by_role(egui::accesskit::Role::TextInput)
                .any(|n| n.accesskit_node().value().as_deref() == Some("07")
                    && !n.accesskit_node().is_disabled()),
            "the attribute field is live"
        );
    }

    #[test]
    fn terminal_settings_survive_profile_save_and_reload() {
        let dir = tempfile::tempdir().expect("temp dir");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (tx, _rx) = std::sync::mpsc::channel();
        let core = crate::core::Core::new(
            crate::paths::Paths::under(dir.path()),
            rt.handle().clone(),
            tx,
        )
        .expect("core");
        core.unlock(b"test master password").expect("unlock");

        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        form.name = "terminal-profile".into();
        form.host = "example.test".into();
        form.user = "tester".into();
        form.term = "xterm".into();
        form.cols = 132;
        form.rows = 43;
        let (profile, password) = form.to_profile().expect("valid profile");
        core.save_profile(profile, password.as_deref(), None)
            .expect("save");
        let (_, mut preferences) = core
            .get_profile_preferences("terminal-profile")
            .expect("preferences");
        preferences.options.open_terminal_on_login = true;
        preferences.options.open_sftp_on_login = true;
        preferences.terminal.execute_remote_command = true;
        preferences.terminal.remote_command = "printf profile-command-marker".into();
        preferences.terminal.recording = true;
        preferences.terminal.window_title = false;
        core.save_profile_preferences("terminal-profile", 0, &preferences)
            .expect("save preferences");

        let reloaded = ProfileForm::edit(&core.profile("terminal-profile").expect("reload"));
        assert_eq!(
            (reloaded.term.as_str(), reloaded.cols, reloaded.rows),
            ("xterm", 132, 43)
        );
        let (_, reloaded_preferences) = core
            .get_profile_preferences("terminal-profile")
            .expect("reopen preferences");
        assert!(reloaded_preferences.options.open_terminal_on_login);
        assert!(reloaded_preferences.options.open_sftp_on_login);
        assert!(reloaded_preferences.terminal.execute_remote_command);
        assert_eq!(
            reloaded_preferences.terminal.remote_command,
            "printf profile-command-marker"
        );
        assert!(reloaded_preferences.terminal.recording);
        assert!(!reloaded_preferences.terminal.window_title);
    }
}

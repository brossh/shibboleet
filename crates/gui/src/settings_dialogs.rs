use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::{mark, tr};
use egui::Ui;

use crate::settings::{
    ChildWindowPlacement, PopupDuration, Settings, UiFontSize, COLS_RANGE, FONT_SIZE_RANGE,
    ROWS_RANGE,
};
use crate::theme::Tokens;
use crate::widgets::group_box;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogResult {
    Open,

    Apply,

    Cancel,
}

fn ok_cancel(ui: &mut Ui, changed: bool, result: &mut DialogResult) {
    crate::dialogs::footer(ui, |ui| {
        let apply = ui
            .add_enabled(
                changed,
                crate::dialogs::primary(ui, crate::icons::CHECK, "OK"),
            );
        if crate::automation::named(apply, "settings.apply").clicked() {
            *result = DialogResult::Apply;
        }
        let cancel = crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "settings.cancel");
        if ui.memory(|m| m.focused().is_none()) {
            cancel.request_focus();
        }
        if cancel.clicked() {
            *result = DialogResult::Cancel;
        }
    });
}

fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui, egui::Id)) {
    let id = ui.label(label).id;
    ui.horizontal(|ui| {
        ui.set_width(300.0);
        add(ui, id);
    });
    ui.end_row();
}

#[cfg(not(any(target_os = "linux", windows)))]
fn fixed_row(ui: &mut Ui, label: &str, value: &str, why: &str, path: &str) {
    row(ui, label, |ui, id| {
        ui.add_enabled_ui(false, |ui| {
            let combo = egui::ComboBox::from_id_salt(("fixed", label))
                .selected_text(value)
                .width(ui.available_width())
                .show_styled(ui, |_| {})
                .response
                .labelled_by(id);
            crate::automation::mark(&combo, path);
        })
        .response
        .on_disabled_hover_text(why);
    });
}

use crate::core::Core;
use crate::proxy_ui::{ProxyDialog, ProxyOutcome};
use crate::settings::{ParkDensity, ParkGrouping, ParkSort};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Page {
    General,
    Appearance,
    Profiles,
    Terminal,
    Notifications,
    Proxy,
    Assistant,
    Snippets,
    Scanner,
    Updates,
}

use Page::*;
const SECTIONS: &[(Page, &str, &str)] = &[
    (General, mark("General"), mark("startup restore sessions closing exit sleep logout tray diagnostics logging child windows rdp")),
    (Appearance, mark("Appearance"), mark("interface text size font language translation язык")),
    (Profiles, mark("Profile list"), mark("hosts group tag hostname prefix sorting order density compact sidebar")),
    (Terminal, mark("Terminal defaults"), mark("font file columns rows terminal size scrollback")),
    (Notifications, mark("Notifications"), mark("popups messages timing duration errors warning reconnect information")),
    (Proxy, mark("Proxy & jump host"), mark("network server port password username bypass socks ssh dns")),
    (Assistant, mark("AI & MCP"), mark("assistant agents http access token listener connection journal report log agent panel")),
    (Snippets, mark("Snippets"), mark("saved commands")),
    (Scanner, mark("Network scanner"), mark("discovery view columns shares ports timeout")),
    (Updates, mark("Updates"), mark("version manifest url https feed")),
];

pub(crate) struct Preferences {
    original: Settings,
    pub(super) draft: Settings,
    page: Page,
    search: String,
    proxy: Option<ProxyDialog>,
    mcp: crate::mcp_ui::McpPanel,
    font_picker: crate::file_pick::Picker,
    snippet_keys: Vec<u64>,
    error: Option<String>,
}

impl Preferences {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            original: settings.clone(),
            draft: settings.clone(),
            page: General,
            search: String::new(),
            proxy: None,
            mcp: Default::default(),
            font_picker: Default::default(),
            snippet_keys: settings.snippets.iter().map(|_| crate::automation::instance()).collect(),
            error: None,
        }
    }

    pub(crate) fn select(&mut self, page: Page) {
        self.page = page;
        self.search.clear();
    }

    pub(crate) fn apply(&mut self, current: &mut Settings, core: &Core) -> bool {
        if let Some(proxy) = self.proxy.as_ref().filter(|p| p.dirty()) {
            match proxy.save(core) {
                Ok(ProxyOutcome::Saved(value)) => current.proxy = value,
                Err(error) => {
                    self.select(Proxy);
                    self.error = Some(error);
                    return false;
                }
                _ => return false,
            }
        }
        // Keep session history, profile metadata and live changes made while editing.
        macro_rules! merge {
            ($($field:ident $(.$sub:ident)?),*) => { $(
                if self.draft.$field$(.$sub)? != self.original.$field$(.$sub)? {
                    current.$field$(.$sub)? = self.draft.$field$(.$sub)?.clone();
                }
            )* };
        }
        merge!(
            language,
            ui_font_size,
            diagnostics_logging,
            show_agent_panel,
            show_agent_files,
            agent_journal,
            agent_full_log,
            agent_refuse_unattended,
            highlight_messages,
            highlight_words,
            parallel_transfers,
            vault_lock_minutes,
            vault_lock_with_windows,
            offer_way_back,
            visit_summary,
            live_numbers,
            fix_line_endings,
            keep_running_on_close,
            restore_sessions,
            child_windows,
            prevent_sleep,
            logout_behavior,
            font_size,
            terminal_font_file,
            default_cols,
            default_rows,
            popups,
            snippets,
            update_feed_url,
            server_park.grouping,
            server_park.sort,
            server_park.density,
            network_scanner.method,
            network_scanner.preset,
            network_scanner.max_in_flight,
            network_scanner.timeout_ms,
            network_scanner.attempts,
            network_scanner.always_probe,
            network_scanner.display_inactive,
            network_scanner.resolve_names,
            network_scanner.resolve_vendor,
            network_scanner.resolve_mdns,
            network_scanner.resolve_netbios,
            network_scanner.allow_arp_outside_subnet,
            network_scanner.ports,
            network_scanner.port_timeout_ms,
            network_scanner.hide_admin_shares,
            network_scanner.only_shares,
            network_scanner.scan_shares,
            network_scanner.enumerate_folders,
            network_scanner.enumerate_printers,
            network_scanner.enumerate_other_shares,
            network_scanner.sort,
            network_scanner.descending,
            network_scanner.columns
        );
        current.mcp_http_addr = core.app_settings().mcp_http_addr;
        true
    }

    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        t: &Tokens,
        core: &Arc<Core>,
    ) -> DialogResult {
        let mut result = DialogResult::Open;
        let mut open = true;
        crate::dialogs::Dialog::new(tr("App settings"))
            .open(&mut open)
            .default_width(860.0)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                let height = (ctx.content_rect().height() - 188.0).clamp(170.0, 390.0);
                let mut found = true;
                ui.horizontal_top(|ui| {
                    ui.set_max_height(height);
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.vertical(|ui| {
                        ui.set_width(168.0);
                        let search = crate::automation::field(ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text(tr("Find settings"))
                                .desired_width(160.0),
                        ), "settings_dialogs.search");
                        search.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Find settings"))
                        });
                        ui.add_space(4.0);
                        let query = self.search.trim().to_lowercase();
                        let matches = |s: &&(Page, &'static str, &'static str)| {
                            s.1.to_lowercase().contains(&query) || tr(s.1).to_lowercase().contains(&query)
                                || s.2.contains(&query) || tr(s.2).contains(&query)
                                || (s.0 == Scanner
                                    && crate::netscan_tab::matches_preferences(&query))
                        };
                        let first = SECTIONS.iter().find(matches);
                        found = first.is_some();
                        if !SECTIONS.iter().filter(matches).any(|s| s.0 == self.page) {
                            if let Some(section) = first {
                                self.page = section.0;
                            }
                        }
                        let inset = 3.0;
                        let nav_height = height - 40.0;
                        let nav_rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), nav_height));
                        ui.painter().rect_filled(nav_rect, 0.0, t.field);
                        crate::classic::bevel(ui, nav_rect, true);
                        let inner = nav_rect.shrink(inset);
                        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                            ui.shrink_clip_rect(inner);
                            egui::ScrollArea::vertical()
                                .id_salt("settings-nav")
                                .max_width(inner.width())
                                .max_height(inner.height())
                                .show(ui, |ui| {
                                    // Measure once, before a long translation can expand the
                                    // content rect. Leave room for the scrollbar and the bevel.
                                    let width = ui.available_width().min(inner.width()).max(1.0);
                                    for &(page, title, _) in SECTIONS.iter().filter(matches) {
                                        let selected = self.page == page;
                                        let mut text = egui::RichText::new(tr(title));
                                        text = text.color(if selected { t.accent_text } else { t.text });
                                        let item = ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 0.0;
                                            ui.set_max_width(width);
                                            let mut button = egui::Button::selectable(selected, (text, egui::Atom::grow()))
                                                .wrap()
                                                .min_size(egui::vec2(width, 21.0));
                                            button = button.fill(if selected { t.accent } else { t.field });
                                            ui.add(button)
                                        }).inner;
                                        let path = format!("settings.page.{page:?}").to_ascii_lowercase();
                                        if crate::automation::named(item, &path).clicked() {
                                            self.page = page;
                                        }
                                    }
                                    if first.is_none() {
                                        ui.weak(tr("No matches"));
                                    }
                                    if !query.is_empty() && crate::automation::button(ui.button(tr("Clear search")), "settings_dialogs.clear_search").clicked() {
                                        self.search.clear();
                                    }
                                }).anchor(ui, "settings.pages");
                        });
                    });
                    let (line, _) =
                        ui.allocate_exact_size(egui::vec2(1.0, height), egui::Sense::hover());
                    ui.painter().rect_filled(
                        line,
                        0.0,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    );
                    let width = ui.available_width();
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.set_height(height);
                        if !found {
                            self.mcp = Default::default();
                            ui.weak(tr("Try another setting or clear the search."));
                            return;
                        }
                        ui.label(
                            egui::RichText::new(tr(SECTIONS.iter().find(|s| s.0 == self.page).unwrap().1))
                            .font(crate::theme::semibold(14.0))
                            .color(t.accent),
                        );
                        ui.add_space(6.0);
                        if self.page != Assistant && self.mcp.open {
                            self.mcp = Default::default();
                        }
                        egui::ScrollArea::both()
                            .id_salt(("preferences", self.page))
                            .auto_shrink([false, false])
                            .max_height(height - 36.0)
                            .show(ui, |ui| {
                                ui.set_width((width - 16.0).max(200.0));
                                ui.push_id(("section", self.page), |ui| self.fields(ui, t, core));
                            }).anchor(ui, "settings.body");
                    });
                });
                ok_cancel(
                    ui,
                    self.draft != self.original || self.proxy.as_ref().is_some_and(|p| p.dirty()),
                    &mut result,
                );
            });
        if !open {
            DialogResult::Cancel
        } else {
            result
        }
    }

    fn fields(&mut self, ui: &mut Ui, t: &Tokens, core: &Arc<Core>) {
        let draft = &mut self.draft;
        match self.page {
            General => {
                crate::automation::check(crate::classic::checkbox(ui, &mut draft.restore_sessions, tr("Restore sessions on startup")), "settings_dialogs.fields.restore_sessions");
                ui.separator();
                grid(ui, |ui| {
                    row(ui, tr("When the window is closed"), |ui, id| {
                        let text = |keep: bool| {
                            if keep {
                                tr("Keep running while connected")
                            } else {
                                tr("Always exit")
                            }
                        };
                        crate::automation::combo(egui::ComboBox::from_id_salt("closing")
                        .selected_text(text(draft.keep_running_on_close))
                        .width(ui.available_width())
                        .show_styled(ui, |ui| {
                            crate::automation::named(ui.selectable_value(&mut draft.keep_running_on_close, false, text(false)), "settings.closing.quit");
                            crate::automation::named(ui.selectable_value(&mut draft.keep_running_on_close, true, text(true)), "settings.closing.tray")
                                .on_hover_text(tr("The window hides while sessions are open. Click the Shibboleet icon in the notification area to show it again."));
                        }), "settings.closing")
                        .response
                        .labelled_by(id);
                    });
                    row(ui, tr("New separate windows"), |ui, id| {
                        crate::automation::combo(egui::ComboBox::from_id_salt("child-windows")
                        .selected_text(draft.child_windows.label())
                        .width(ui.available_width())
                        .show_styled(ui, |ui| {
                            for p in ChildWindowPlacement::ALL {
                                crate::automation::named(ui.selectable_value(&mut draft.child_windows, p, p.label()), &format!("settings.child_windows.{p:?}").to_ascii_lowercase());
                            }
                        }), "settings.child_windows")
                        .response
                        .labelled_by(id)
                        .on_hover_text(tr("Where separate terminal and SFTP windows open."));
                    });
                    #[cfg(any(target_os = "linux", windows))]
                    row(ui, tr("Prevent system sleep"), |ui, id| {
                        crate::automation::check(crate::classic::checkbox(ui, &mut draft.prevent_sleep, tr("While sessions are open")), "settings_dialogs.fields.prevent_sleep")
                        .labelled_by(id)
                        .on_hover_text(if cfg!(windows) {
                            tr("Keeps Windows awake while at least one SSH session is connected.")
                        } else {
                            tr("Uses a systemd-logind sleep inhibitor while at least one SSH session is connected.")
                        });
                    });
                    #[cfg(not(any(target_os = "linux", windows)))]
                    fixed_row(
                        ui,
                        tr("Prevent system sleep"),
                        tr("Not available"),
                        tr("Sleep inhibition is provided by systemd-logind on Linux."),
                        "settings_dialogs.fields.prevent_sleep",
                    );
                    row(ui, tr("Files copied at the same time"), |ui, id| {
                        crate::automation::field(ui.add(egui::DragValue::new(&mut draft.parallel_transfers).range(crate::transfers::PARALLEL)), "settings_dialogs.fields.parallel_transfers")
                            .labelled_by(id)
                            .on_hover_text(tr("Large files, for each connection. Small files go together in any case, unless this is 1."));
                    });
                    row(ui, tr("Extra connections for copying"), |ui, id| {
                        crate::automation::field(ui.add(egui::DragValue::new(&mut draft.transfer_connections).range(crate::transfers::CONNECTIONS)), "settings_dialogs.fields.transfer_connections")
                            .labelled_by(id)
                            .on_hover_text(tr("Shibboleet opens so many more connections to a server at most, and only while they make copying faster. They are closed a minute after the last file. With 0 everything goes over the connection you have opened. Where signing in needs a one-time code or a touch, no more are opened. An FTP server sees up to twice as many, because an FTP connection carries only one file at a time."));
                    });
                    row(ui, tr("Line endings of scripts"), |ui, id| {
                        crate::automation::check(crate::classic::checkbox(ui, &mut draft.fix_line_endings, tr("Fix for Linux when uploading")), "settings_dialogs.fields.fix_line_endings")
                            .labelled_by(id)
                            .on_hover_text(tr("Windows editors end lines in a way that stops shell scripts on Linux (\"bad interpreter\", \"$'\\r': command not found\"). Shibboleet corrects this in scripts on the way to the server, like dos2unix. The file on this computer stays as it is."));
                    });
                    row(ui, tr("Lock the vault"), |ui, id| {
                        let words = |minutes: u32| match minutes {
                            0 => tr("Only when Shibboleet ends").to_owned(),
                            m if m % 60 == 0 => tr!("{n} hour after unlocking" | "{n} hours after unlocking" % m / 60),
                            m => tr!("{n} minute after unlocking" | "{n} minutes after unlocking" % m),
                        };
                        crate::automation::combo(egui::ComboBox::from_id_salt("vault-lock").selected_text(words(draft.vault_lock_minutes)).width(ui.available_width())
                            .show_styled(ui, |ui| for minutes in [5, 15, 30, 60, 240, 480, 0] {
                                crate::automation::named(ui.selectable_value(&mut draft.vault_lock_minutes, minutes, words(minutes)), &format!("settings.vault_lock.{minutes}"));
                            }), "settings.vault_lock")
                            .response.labelled_by(id)
                            .on_hover_text(tr("Open sessions go on. A locked vault asks for the master password before the next connection."));
                    });
                    if cfg!(windows) {
                        row(ui, "", |ui, _| {
                            crate::automation::check(crate::classic::checkbox(ui, &mut draft.vault_lock_with_windows, tr("Also when Windows is locked")), "settings_dialogs.fields.vault_lock_with_windows")
                                .on_hover_text(tr("Win+L, another user or a closed remote desktop session. Open sessions and transfers go on; a new connection asks for the master password."));
                        });
                    }
                    row(ui, tr("When logging out"), |ui, id| {
                        crate::automation::combo(egui::ComboBox::from_id_salt("logout-behavior")
                        .selected_text(draft.logout_behavior.label())
                        .width(ui.available_width())
                        .show_styled(ui, |ui| {
                            for behavior in crate::settings::LogoutBehavior::ALL {
                                crate::automation::named(ui.selectable_value(
                                    &mut draft.logout_behavior,
                                    behavior,
                                    behavior.label(),
                                ), &format!("settings.logout_behavior.{behavior:?}").to_ascii_lowercase());
                            }
                        }), "settings.logout_behavior")
                        .response
                        .labelled_by(id)
                        .on_hover_text(tr("Whether Log out asks first while a connection is active."));
                    });
                });
                ui.separator();
                crate::automation::check(crate::classic::checkbox(ui, &mut draft.diagnostics_logging, tr("Enable diagnostics logging")), "settings_dialogs.fields.diagnostics_logging");
                ui.weak(tr("Diagnostics can include full session content."));
            }
            Appearance => grid(ui, |ui| {
                row(ui, tr("Language"), |ui, id| {
                    let name = crate::i18n::choices().find(|(code, _)| *code == draft.language).map_or("English", |(_, name)| name);
                    crate::automation::combo(egui::ComboBox::from_id_salt("language")
                        .selected_text(name)
                        .width(ui.available_width())
                        .show_styled(ui, |ui| {
                            for (code, name) in crate::i18n::choices() {
                                crate::automation::named(ui.selectable_value(&mut draft.language, code.to_owned(), name), &format!("settings.language.{}", code.to_ascii_lowercase().replace('-', "_")));
                            }
                        }), "settings.language")
                        .response
                        .labelled_by(id)
                        .on_hover_text(tr("Texts that are not translated yet stay in English."));
                });
                let l = ui.label(tr("Interface text size"));
                crate::automation::combo(egui::ComboBox::from_id_salt("ui-size")
                    .selected_text(draft.ui_font_size.label())
                    .width(300.0)
                    .show_styled(ui, |ui| {
                        for s in UiFontSize::ALL {
                            crate::automation::named(ui.selectable_value(&mut draft.ui_font_size, s, s.label()), &format!("settings.ui_size.{s:?}").to_ascii_lowercase());
                        }
                    }), "settings.ui_size")
                    .response
                    .labelled_by(l.id);
                ui.end_row();
            }),
            Terminal => {
                grid(ui, |ui| {
                    let l = ui.label(tr("Terminal font size"));
                    ui.spacing_mut().slider_width = 240.0;
                    crate::automation::slider(ui, &mut draft.font_size, FONT_SIZE_RANGE, 0.5, "", l.id, "settings_dialogs.fields.font_size");
                    ui.end_row();
                    let l = ui.label(tr("Terminal font file"));
                    let mut path = draft.terminal_font_file.clone().unwrap_or_default();
                    ui.horizontal(|ui| {
                        let mut changed = crate::automation::field(ui
                            .add(
                                egui::TextEdit::singleline(&mut path)
                                    .hint_text(tr("Built-in JetBrains Mono"))
                                    .desired_width(240.0),
                            ), "settings_dialogs.fields.path")
                            .labelled_by(l.id)
                            .changed();
                        if crate::automation::named(ui.add_enabled(!self.font_picker.busy(), crate::buttons::Button::icon(crate::icons::FOLDER_OPEN, tr("Choose a font file"))), "settings_dialogs.fields.choose_a_font_file").clicked() {
                            self.font_picker.start(ui.ctx(), crate::file_pick::PickKind::Open, tr("Terminal font"), (tr("Font files"), &["ttf", "otf", "ttc"]), "");
                        }
                        if let Some(Some(chosen)) = self.font_picker.take() {
                            path = chosen.display().to_string();
                            changed = true;
                        }
                        if changed {
                            draft.terminal_font_file =
                                (!path.trim().is_empty()).then(|| path.trim().to_string());
                        }
                    });
                    ui.end_row();
                    ui.label(tr("Default terminal size"));
                    ui.horizontal(|ui| {
                        let cols = ui.label(tr("Columns"));
                        crate::automation::field(ui.add(egui::DragValue::new(&mut draft.default_cols).range(COLS_RANGE)), "settings_dialogs.fields.default_cols")
                            .labelled_by(cols.id);
                        let rows = ui.label(tr("Rows"));
                        crate::automation::field(ui.add(egui::DragValue::new(&mut draft.default_rows).range(ROWS_RANGE)), "settings_dialogs.fields.default_rows")
                            .labelled_by(rows.id);
                    });
                    ui.end_row();

                    ui.label(tr("Per-profile options"));
                    ui.weak(tr("Open Terminal settings in a session for scrollback, cursor and color scheme."));
                    ui.end_row();
                });
                ui.add_space(8.0);
                group_box(ui, tr("Help at work"), t.card, |ui| {
                    ui.set_width(ui.available_width());
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.offer_way_back, tr("Offer a way back before firewall, network and SSH changes")), "settings_dialogs.fields.offer_way_back");
                    crate::dialogs::description(ui, tr("The server puts the old settings back by itself unless you confirm that everything still works."));
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.visit_summary, tr("Say what changed on a server since the last visit")), "settings_dialogs.fields.visit_summary");
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.live_numbers, tr("Explain addresses, ports and process numbers under the pointer")), "settings_dialogs.fields.live_numbers");
                });
                ui.add_space(8.0);
                group_box(ui, tr("Highlighting"), t.card, |ui| {
                    ui.set_width(ui.available_width());
                    crate::output_highlight::settings_ui(ui, t, &mut draft.highlight_messages, &mut draft.highlight_words);
                });
            }
            Notifications => {
                let draft = &mut draft.popups;
                group_box(ui, tr("Events"), t.card, |ui| {
                    ui.set_width(ui.available_width());
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.on_information, tr("On information logs")), "settings_dialogs.fields.on_information");
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.on_warning, tr("On warning logs")), "settings_dialogs.fields.on_warning");
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.on_error, tr("On error logs")), "settings_dialogs.fields.on_error");
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.when_reconnecting, tr("When reconnecting")), "settings_dialogs.fields.when_reconnecting");
                });
                ui.add_space(8.0);
                group_box(ui, tr("Timing"), t.card, |ui| {
                    ui.set_width(ui.available_width());
                    crate::dialogs::field(ui, tr("Popup display duration"), |ui, label| {
                        crate::automation::combo(egui::ComboBox::from_id_salt("popup-duration")
                            .selected_text(draft.duration.label())
                            .width(ui.available_width())
                            .show_styled(ui, |ui| {
                                for d in PopupDuration::ALL {
                                    crate::automation::named(ui.selectable_value(&mut draft.duration, d, d.label()), &format!("settings.popup_duration.{d:?}").to_ascii_lowercase());
                                }
                            }), "settings.popup_duration")
                            .response
                            .labelled_by(label);
                    });
                });
            }
            Profiles => {
                let park = &mut draft.server_park;
                group_box(ui, tr("Group hosts by"), t.card, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        crate::automation::named(crate::classic::radio_value(ui, &mut park.grouping, ParkGrouping::Flat, tr("Flat")), "settings.profiles.flat");
                        crate::automation::named(crate::classic::radio_value(ui, &mut park.grouping, ParkGrouping::Tag, tr("Tag")), "settings.profiles.tag");
                        crate::automation::named(crate::classic::radio_value(ui,
                            &mut park.grouping,
                            ParkGrouping::HostnamePrefix,
                            tr("Hostname prefix"),
                        ), "settings.profiles.hostnameprefix");
                    });
                });
                group_box(ui, tr("Sort hosts by"), t.card, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        crate::automation::named(crate::classic::radio_value(ui, &mut park.sort, ParkSort::Manual, tr("Manual order")), "settings.profiles.manual");
                        crate::automation::named(crate::classic::radio_value(ui, &mut park.sort, ParkSort::Recent, tr("Recently connected")), "settings.profiles.recent");
                        crate::automation::named(crate::classic::radio_value(ui, &mut park.sort, ParkSort::Name, tr("Name")), "settings.profiles.name");
                    });
                });
                group_box(ui, tr("Row density"), t.card, |ui| {
                    ui.horizontal(|ui| {
                        crate::automation::named(crate::classic::radio_value(ui,
                            &mut park.density,
                            ParkDensity::Comfortable,
                            tr("Comfortable"),
                        ), "settings.profiles.comfortable");
                        crate::automation::named(crate::classic::radio_value(ui, &mut park.density, ParkDensity::Compact, tr("Compact")), "settings.profiles.compact");
                    });
                });
            }
            Proxy => {
                if let Some(error) = &self.error {
                    crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error)));
                }
                self.proxy
                    .get_or_insert_with(|| ProxyDialog::open(core, None, None))
                    .fields(ui, t, core);
            }
            Assistant => {
                ui.colored_label(
                    t.warning,
                    tr("MCP changes take effect immediately. Cancel cannot undo them."),
                );
                if !self.mcp.open {
                    self.mcp.open(core);
                }
                ui.spacing_mut().text_edit_width = ui.available_width();
                self.mcp.contents(ui, t, core);
                ui.add_space(8.0);
                crate::widgets::group_box(ui, tr("Watching agents"), t.card, |ui| {
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.show_agent_panel, tr("Open the agent panel when an agent starts to work")), "settings_dialogs.fields.show_agent_panel");
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.show_agent_files, tr("Open a file tab when an agent works with files")), "settings_dialogs.fields.show_agent_files");
                    ui.weak(tr("The file tab opens behind the tab you are using."));
                });
                ui.add_space(8.0);
                crate::widgets::group_box(ui, tr("Work journal"), t.card, |ui| {
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.agent_journal, tr("Keep a journal of what agents do on this computer")), "settings_dialogs.fields.agent_journal");
                    crate::dialogs::description(ui, tr("For reports and for finding out where something went wrong: the time, server, command, reason, result, and the error text of what failed. Open it with Tools, Work journal."));
                    crate::dialogs::description(ui, tr("Not saved: typed text, contents of files and output of commands that worked. Passwords, keys and tokens are cut out where they can be recognised, so do not put them into commands."));
                });
                ui.add_space(8.0);
                crate::widgets::group_box(ui, tr("Testing agents"), t.card, |ui| {
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.agent_refuse_unattended, tr("Refuse at once what needs a decision")), "settings_dialogs.fields.agent_refuse_unattended");
                    crate::dialogs::description(ui, tr("For times when nobody is at this computer. Agents hear that nobody can decide, and nothing waits for you."));
                    crate::automation::check(crate::classic::checkbox(ui, &mut draft.agent_full_log, tr("Keep a full log of everything agents send")), "settings_dialogs.fields.agent_full_log");
                    crate::dialogs::description(ui, tr("For finding out how an agent tries to get around the checks: every request, what Shibboleet decided and why, and every answer, with the output of commands. While it is on, a request that cannot be written down is not carried out. Known forms of passwords and keys are cut out, but the output of commands can still hold private data. The log is in the folder agent-full-log, next to the vault."));
                });
            }
            Snippets => {
                if crate::automation::named(ui
                    .add(crate::buttons::Button::new(
                        crate::icons::PLUS,
                        tr("Add snippet"),
                    )), "settings_dialogs.fields.add_snippet")
                    .clicked()
                {
                    draft.add_snippet(crate::settings::Snippet {
                        name: tr("New snippet").into(),
                        command: String::new(),
                    });
                }
                ui.weak(tr("Right-click in a terminal to insert or run a saved command."));
                let mut remove = None;
                self.snippet_keys.resize_with(draft.snippets.len(), crate::automation::instance);
                for (i, snippet) in draft.snippets.iter_mut().enumerate() {
                    let key = self.snippet_keys[i];
                    let scope = format!("settings.snippet.{key}");
                    ui.push_id(key, |ui| {
                        ui.separator();
                        ui.horizontal(|ui| {
                            let name = ui.label(tr("Name"));
                            crate::automation::field(ui.text_edit_singleline(&mut snippet.name), &format!("{scope}.name"))
                                .labelled_by(name.id);
                            if crate::automation::named(ui
                                .add(crate::dialogs::danger(ui, crate::icons::TRASH, tr("Remove"))), &format!("{scope}.remove"))
                                .clicked()
                            {
                                remove = Some(i);
                            }
                        });
                        let command = ui.label(tr("Command"));
                        crate::automation::field(ui.add(
                            egui::TextEdit::multiline(&mut snippet.command)
                                .desired_width(ui.available_width())
                                .desired_rows(3),
                        ), &format!("{scope}.command"))
                        .labelled_by(command.id);
                    });
                }
                if let Some(i) = remove {
                    self.snippet_keys.remove(i);
                    draft.remove_snippet(i);
                }
            }
            Scanner => {
                crate::netscan_tab::preferences(ui, &mut draft.network_scanner, &self.search)
            }
            Updates => {
                crate::dialogs::field(ui, tr("Update manifest URL:"), |ui, id| {
                    crate::automation::field(ui.add(
                        egui::TextEdit::singleline(&mut draft.update_feed_url)
                            .desired_width(ui.available_width())
                            .hint_text("https://"),
                    ), "settings_dialogs.fields.update_feed_url")
                    .labelled_by(id);
                });
                ui.weak(tr("Use an HTTPS source you trust. Save with OK, then check for updates in About Shibboleet."));
            }
        }
    }
}

fn grid(ui: &mut Ui, fields: impl FnOnce(&mut Ui)) {
    egui::Grid::new("settings-fields")
        .num_columns(2)
        .min_col_width(150.0)
        .max_col_width(300.0)
        .spacing([12.0, 8.0])
        .show(ui, fields);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scanner_draft_does_not_modify_saved_settings() {
        let saved = Settings::default();
        let mut prefs = Preferences::new(&saved);
        prefs.select(Scanner);
        prefs.draft.network_scanner.display_inactive = !saved.network_scanner.display_inactive;
        assert_ne!(prefs.draft.network_scanner, saved.network_scanner);
        assert_eq!(prefs.original.network_scanner, saved.network_scanner);
    }
}

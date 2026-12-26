









use crate::classic::ComboExt as _;
use crate::i18n::tr;
use egui::Ui;

use crate::file_pick::{PickKind, Picker};
use crate::{
    app::ProfileForm,
    theme::Tokens,
    widgets::{group_box_check},
};

const LABEL_W: f32 = 76.0;
const GAP: f32 = 7.0;

fn mount_picker(ui: &Ui) -> std::sync::Arc<std::sync::Mutex<Picker>> {
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<std::sync::Arc<std::sync::Mutex<Picker>>>(egui::Id::unique(
            "sftp-mount-picker",
        ))
        .clone()
    })
}

fn row_label(ui: &mut Ui, label: &str, enabled: bool) -> egui::Id {
    let r = ui.add_enabled(enabled, egui::Label::new(label));
    ui.add_space((LABEL_W - r.rect.width()).max(4.0));
    r.id
}



/// A folder of the server as a drive of this computer.
fn windows_drive(ui: &mut Ui, t: &Tokens, core: &std::sync::Arc<crate::core::Core>, profile: Option<&str>, sftp: &mut vault_core::SftpPreferences) {
    group_box_check(ui, "files.drive_mapping", tr("Windows drive"), &mut sftp.drive_mapping, true, "", t.card, |ui| {
        ui.set_min_width(ui.available_width());
        crate::dialogs::description(ui, tr("After login a folder of the server appears in Explorer as a drive, for any program."));
        let label = ui.label(tr("Folder on the server")).id;
        crate::automation::field(ui.add(egui::TextEdit::singleline(&mut sftp.drive_folder).hint_text(tr("the login folder")).desired_width(ui.available_width())), "sftp_tab.windows_drive.drive_folder").labelled_by(label);
        ui.add_space(GAP);
        ui.horizontal(|ui| {
            let label = ui.label(tr("Letter")).id;
            let drive = egui::ComboBox::from_id_salt("drive-letter").selected_text(if sftp.drive.eq_ignore_ascii_case("auto") { tr("Any free").to_owned() } else { sftp.drive.clone() })
                .width(90.0).show_styled(ui, |ui| {
                    crate::automation::named(ui.selectable_value(&mut sftp.drive, "Auto".into(), tr("Any free")), "files.drive.auto");
                    for letter in ('D'..='Z').rev() { crate::automation::named(ui.selectable_value(&mut sftp.drive, format!("{letter}:"), format!("{letter}:")), &format!("files.drive.{letter}").to_ascii_lowercase()); }
                }).response.labelled_by(label);
            crate::automation::mark(&drive, "files.drive_letter");
            crate::automation::check(crate::classic::checkbox(ui, &mut sftp.read_only, tr("Read-only")), "sftp_tab.windows_drive.read_only").on_hover_text(tr("Files can be read, not changed."));
        });
        drive_notes(ui, t);
    });
    let Some(live) = profile.and_then(|name| core.sessions().into_iter().find(|s| s.profile.name == name && !s.session.is_closed())) else { return; };
    ui.add_space(GAP);
    for drive in core.drives().into_iter().filter(|d| d.session_id == live.id) { drive_row(ui, t, core, &drive); }
    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::HARD_DRIVE, tr("Connect the drive now"))), "sftp_tab.windows_drive.connect_the_drive_now").clicked() {
        match crate::core::drives::parse_letter(&sftp.drive) {
            Ok(letter) => core.connect_drive_soon(live.id, live.profile.name.clone(), crate::core::drives::DriveWish { folder: sftp.drive_folder.trim().to_owned(), letter, read_only: sftp.read_only }),
            Err(e) => core.error(e),
        }
    }
}

/// What people run into with such a drive, said before it happens.
fn drive_notes(ui: &mut Ui, t: &Tokens) {
    if let Err(e) = webdav_drive::available() { crate::automation::problem(&ui.colored_label(t.warning, crate::i18n::shown(e.to_string()))); }
    if let Some(limit) = webdav_drive::size_limit() {
        crate::dialogs::description(ui, tr!("Windows opens files up to {} on such a drive. Use the file window for bigger ones.", crate::widgets::human_size(limit)));
    }
}

/// One connected drive with what can be done with it.
pub(crate) fn drive_row(ui: &mut Ui, t: &Tokens, core: &std::sync::Arc<crate::core::Core>, drive: &crate::core::drives::DriveInfo) {
    ui.horizontal(|ui| {
        let folder = if drive.folder.is_empty() { tr("the login folder") } else { &drive.folder };
        ui.strong(tr!("Drive {}:", drive.letter));
        let place = ui.available_width() - 210.0;
        ui.add_sized([place.max(60.0), ui.spacing().interact_size.y], egui::Label::new(format!("{folder}{}", if drive.read_only { " (read-only)" } else { "" })).truncate().halign(egui::Align::LEFT));
        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::FOLDER_OPEN, tr("Open"))), &format!("drive.{}.open", drive.letter.to_ascii_lowercase())).clicked() {
            if let Err(e) = open::that_detached(format!("{}:\\", drive.letter)) { core.error(format!("Could not open drive {}: {e}", drive.letter)); }
        }
        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::XMARK, tr("Disconnect drive"))), &format!("drive.{}.disconnect", drive.letter.to_ascii_lowercase())).clicked() {
            let (c, id, letter) = (core.clone(), drive.session_id, drive.letter);
            core.runtime().spawn(async move {
                match c.disconnect_drive(id, letter).await {
                    Ok(()) => c.info(format!("Drive {letter}: is disconnected.")),
                    Err(e) => c.error(format!("Drive {letter}: {e}")),
                }
            });
        }
    });
    if !drive.unsaved.is_empty() {
        crate::automation::problem(&ui.colored_label(t.danger, tr!("Not saved on the server: {}. Save them again from the program that has them open.", drive.unsaved.join(", "))));
    }
    if drive.skipped > 0 { ui.weak(tr!("Names Windows cannot show: {}. The file window shows them.", drive.skipped)); }
}

const SFTP_VERSIONS: [&str; 5] = ["3-6", "3", "4", "5", "6"];



fn pipeline_kb(ui: &mut Ui, label: egui::Id, value: &mut u16) {
    let id = label.with("text");
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| value.to_string());
    let parse = |t: &str| {
        t.trim()
            .parse::<u16>()
            .ok()
            .filter(|n| (16..=16384).contains(n))
    };
    let invalid = parse(&text).is_none();
    let mut edit = egui::TextEdit::singleline(&mut text).desired_width(52.0);
    if invalid {
        edit = edit.text_color(ui.visuals().error_fg_color);
    }
    let response = ui
        .add(edit)
        .labelled_by(label)
        .on_hover_text(tr("The most data on its way at once for each channel, 16-16384 kB. With 512 Shibboleet finds the best amount by itself; choose less only for a server that cannot cope."));
    crate::automation::mark(&response, "files.pipeline");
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

pub fn ui(
    ui: &mut Ui,
    t: &Tokens,
    core: &std::sync::Arc<crate::core::Core>,
    form: &mut ProfileForm,
) {
    let gap = 14.0;
    let left_w = ((ui.available_width() - gap) * 0.5).floor();
    let right_w = ui.available_width() - gap - left_w;
    let sftp = &mut form.preferences.sftp;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(left_w);
            if cfg!(windows) {
                windows_drive(ui, t, core, form.original.as_deref(), sftp);
                return;
            }
            ui.add_space(10.0);
            
            
            let mounted = form.original.as_deref().and_then(|name| {
                core.mount_list().into_iter().find(|m| m.1 == name).map(|m| m.2)
            });
            group_box_check(ui, "files.drive_mapping", tr("SFTP Drive Mapping"), &mut sftp.drive_mapping, true, "", t.card, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add(egui::Label::new(egui::RichText::new(tr("Mount the remote folder at login (sshfs over this session).")).color(t.text_dim)).wrap());
                ui.add_space(GAP);
                ui.horizontal(|ui| {
                    let l = row_label(ui, tr("Mount at"), true);
                    let picked = mount_picker(ui);
                    let mut p = picked.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(Some(dir)) = p.take() {
                        sftp.mountpoint = dir.display().to_string();
                    }
                    let browse = crate::automation::named(ui.add_enabled(!p.busy(), crate::buttons::Button::icon(crate::icons::FOLDER_OPEN, tr("Choose local folder"))), "sftp_tab.choose_local_folder").on_hover_text(tr("Choose an empty local folder"));
                    if browse.clicked() {
                        p.start(ui.ctx(), PickKind::Folder, tr("Mount the remote folder at"), (tr("Folders"), &[]), "");
                    }
                    crate::automation::field(ui.add(
                        egui::TextEdit::singleline(&mut sftp.mountpoint)
                            .hint_text(tr("/home/me/remote (an empty folder)"))
                            .desired_width(ui.available_width()),
                    ), "sftp_tab.mountpoint")
                    .labelled_by(l)
                    .on_hover_text(tr("An empty local folder; the remote login folder appears there."));
                });
                ui.add_space(GAP);
                ui.horizontal(|ui| {
                    crate::automation::check(crate::classic::checkbox(ui, &mut sftp.read_only, tr("Read-only")), "sftp_tab.read_only")
                        .on_hover_text(tr("Mount read-only: files can be read, not changed."));
                    ui.add_space(12.0);
                    crate::automation::check(crate::classic::checkbox(ui, &mut sftp.multithreaded, tr("Multi-threaded")), "sftp_tab.multithreaded")
                        .on_hover_text(tr("Unticked, sshfs runs single-threaded (-s)."));
                });
                ui.add_space(GAP);
                ui.horizontal(|ui| {
                    let l = row_label(ui, tr("sshfs options"), true);
                    let mut text = sftp.sshfs_options.join(",");
                    let r = crate::automation::field(ui
                        .add(egui::TextEdit::singleline(&mut text).hint_text("reconnect,cache=yes").desired_width(ui.available_width())), "files.mount_options")
                        .labelled_by(l)
                        .on_hover_text(tr("Extra sshfs -o options, comma separated. Options that would open another connection are refused."));
                    if r.changed() {
                        sftp.sshfs_options = text.split(',').map(str::trim).filter(|o| !o.is_empty()).map(str::to_string).collect();
                    }
                });
                if let Err(e) = audit::observe(crate::mounts::parse_options(&sftp.sshfs_options.join(",")), "sftp", "ui", file!(), line!()) {
                    crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(e)));
                }
                ui.add_space(GAP);
                ui.horizontal(|ui| {
                    let live = form.original.as_deref().and_then(|n| core.sessions().into_iter().find(|s| s.profile.name == n));
                    let mp = std::path::PathBuf::from(sftp.mountpoint.trim());
                    match (&mounted, &live) {
                        (Some(at), _) => {
                            ui.add(egui::Label::new(egui::RichText::new(tr!("Mounted at {}", at.display())).color(t.text_dim)).truncate());
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::SIGN_OUT, tr("Unmount"))), "sftp_tab.unmount").clicked() {
                                let (c, name, at) = (core.clone(), form.original.clone().unwrap_or_default(), at.clone());
                                core.runtime().spawn(async move {
                                    match audit::observe(c.sftp_unmount(&name, &at).await, "sftp", "ui", file!(), line!()) {
                                        Ok(m) => c.info(m),
                                        Err(e) => c.error(e),
                                    }
                                });
                            }
                        }
                        (None, Some(_)) => {
                            let ok = mp.is_absolute();
                            if crate::automation::named(ui
                                .add_enabled(ok, crate::buttons::Button::new(crate::icons::HARD_DRIVE, tr("Mount now"))), "sftp_tab.mount_now")
                                .on_disabled_hover_text(tr("Enter the folder to mount at."))
                                .clicked()
                            {
                                let (c, name) = (core.clone(), form.original.clone().unwrap_or_default());
                                let (ro, single, opts) = (sftp.read_only, !sftp.multithreaded, sftp.sshfs_options.join(","));
                                core.runtime().spawn(async move {
                                    match audit::observe(c.sftp_mount(&name, &mp, ro, single, &opts).await, "sftp", "ui", file!(), line!()) {
                                        Ok(m) => c.info(m),
                                        Err(e) => c.error(e),
                                    }
                                });
                            }
                        }
                        (None, None) => {
                            ui.add(egui::Label::new(egui::RichText::new(tr("Log in to mount now; ticked, it mounts at login.")).color(t.text_faint)).wrap());
                        }
                    }
                });
            });
        });
        ui.vertical(|ui| {
            ui.set_width(right_w);
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let l = row_label(ui, tr("Subsystem"), true);
                crate::automation::field(ui.add(
                    egui::TextEdit::singleline(&mut sftp.subsystem)
                        .hint_text("sftp")
                        .desired_width(ui.available_width()),
                ), "sftp_tab.subsystem")
                .labelled_by(l)
                .on_hover_text(tr("Empty starts the standard sftp subsystem; a name requests that subsystem; a path starting with / is run as the SFTP server command."));
            });
            ui.add_space(GAP);
            ui.horizontal(|ui| {
                let l = row_label(ui, tr("Pipeline kB"), true);
                pipeline_kb(ui, l, &mut sftp.pipeline_kb);
                let version = egui::ComboBox::from_id_salt("sftp-version")
                    .selected_text(format!("SFTP v{}", sftp.protocol_version))
                    .width(ui.available_width().min(104.0))
                    .truncate()
                    .show_styled(ui, |ui| {
                        for v in SFTP_VERSIONS {
                            crate::automation::named(ui.selectable_value(&mut sftp.protocol_version, v.to_string(), format!("SFTP v{v}")), &format!("files.version.v{v}"));
                        }
                    })
                    .response
                    .labelled_by(l)
                    .on_hover_text(tr("The protocol versions to negotiate: v3 is OpenSSH's; v4-v6 add owner names, nanosecond and create times, hard links and byte-range locks."));
                crate::automation::mark(&version, "files.version");
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn backed_rows_are_editable_and_bind_to_the_profile() {
        let dir = tempfile::tempdir().expect("tmp");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("rt");
        let (tx, _rx) = std::sync::mpsc::channel();
        let core = crate::core::Core::new(
            crate::paths::Paths::under(dir.path()),
            rt.handle().clone(),
            tx,
        )
        .expect("core");
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        let mut harness = Harness::builder().with_size([760.0, 520.0]).build_ui_state(
            move |ui, form: &mut ProfileForm| {
                crate::theme::install_fonts(ui.ctx());
                super::ui(ui, &Tokens::get(ui.ctx()), &core, form);
            },
            form.clone(),
        );
        harness.run();
        if cfg!(windows) {
            assert!(harness.query_by_label("Mount at").is_none());
            harness.get_by_label("Windows drive").click();
            harness.run();
            harness.get_by_label("Folder on the server").focus();
            harness.run();
            harness.get_by_label("Folder on the server").type_text("/srv/www");
            harness.run();
            let sftp = &harness.state().preferences.sftp;
            assert!(sftp.drive_mapping && sftp.drive_folder == "/srv/www" && sftp.drive == "Auto");
        } else {
        for label in [
            "SFTP Drive Mapping",
            "Mount at",
            "Read-only",
            "Multi-threaded",
            "sshfs options",
        ] {
            assert!(
                harness
                    .get_all_by_label(label)
                    .any(|n| !n.accesskit_node().is_disabled()),
                "{label}"
            );
        }
        harness.get_by_label("SFTP Drive Mapping").click();
        harness.get_by_label("Read-only").click();
        harness.run();
        assert!(
            harness.state().preferences.sftp.drive_mapping
                && harness.state().preferences.sftp.read_only
        );
        }
        assert!(harness
            .get_all_by_label("Pipeline kB")
            .any(|n| !n.accesskit_node().is_disabled()));
        let version = harness.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Pipeline kB");
        assert!(
            !version.accesskit_node().is_disabled(),
            "Use SFTP v3-6 is live"
        );
        assert_eq!(harness.state().preferences.sftp.protocol_version, "3-6");
        for v in super::SFTP_VERSIONS {
            assert!(
                ssh_transport::sftp_v6::parse_versions(v).is_ok(),
                "{v} is a range Core accepts"
            );
        }
        
        version.click();
        harness.run();
        harness.get_by_label("SFTP v3").click();
        harness.run();
        assert_eq!(harness.state().preferences.sftp.protocol_version, "3");
        let pipeline =
            harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Pipeline kB");
        pipeline.focus();
        harness.run();
        harness.key_combination_modifiers(egui::Modifiers::COMMAND, &[egui::Key::A]);
        harness
            .get_by_role_and_label(egui::accesskit::Role::TextInput, "Pipeline kB")
            .type_text("64");
        harness.run();
        assert_eq!(harness.state().preferences.sftp.pipeline_kb, 64);
        harness.key_combination_modifiers(egui::Modifiers::COMMAND, &[egui::Key::A]);
        harness
            .get_by_role_and_label(egui::accesskit::Role::TextInput, "Pipeline kB")
            .type_text("8");
        harness.run();
        assert_eq!(
            harness.state().preferences.sftp.pipeline_kb,
            64,
            "invalid text cannot replace the saved value"
        );
        let subsystem = harness.get_by_label("Subsystem");
        assert!(!subsystem.accesskit_node().is_disabled());
        subsystem.focus();
        harness.run();
        harness
            .get_by_label("Subsystem")
            .type_text("/usr/lib/sftp-server");
        harness.run();
        assert_eq!(
            harness.state().preferences.sftp.subsystem,
            "/usr/lib/sftp-server"
        );
        form = harness.state().clone();
        assert!(form.preferences.sftp.subsystem.starts_with('/'));
    }
}

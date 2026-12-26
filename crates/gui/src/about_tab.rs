


use crate::i18n::{mark, tr};
use brossh_control::ControlTarget;
use egui::{Align, Layout, Ui};
use std::sync::{Arc, Mutex};

use crate::{core::Core, theme::Tokens, widgets::group_box};

const UNCONFIGURED: &str = mark("This build has no configured project URL or update service.");

pub fn ui(ui: &mut Ui, t: &Tokens) {
    ui_inner(ui, t, None);
}

#[derive(Default)]
pub struct UpdateUiState {
    pub info: Option<brossh_control::api::UpdateCheckInfo>,
    pub busy: bool,
    pub error: Option<String>,
}

pub fn ui_with_updates(
    ui: &mut Ui,
    t: &Tokens,
    core: &Arc<Core>,
    feed_url: &str,
    state: &Arc<Mutex<UpdateUiState>>,
) {
    ui_inner(ui, t, Some((core, feed_url, state)));
}

type UpdateContext<'a> = (&'a Arc<Core>, &'a str, &'a Arc<Mutex<UpdateUiState>>);

fn ui_inner(
    ui: &mut Ui,
    t: &Tokens,
    update: Option<UpdateContext<'_>>,
) {
    ui.horizontal(|ui| {
        ui.label(tr!("Shibboleet {} - Copyright (C) 2026 Shibboleet contributors.", env!("CARGO_PKG_VERSION")));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            disabled_link(
                ui,
                "about.resources",
                tr("Installed resources"),
                tr("No installed-resource manifest is available."),
            );
        });
    });
    ui.horizontal(|ui| {
        ui.label(tr("Version status:"));
        ui.label(tr!("{} (local build)", env!("CARGO_PKG_VERSION")));
    });

    ui.add_space(8.0);
    group_box(ui, tr("Updates"), t.card, |ui| match update {
        None => {
            ui.horizontal(|ui| {
                ui.label(tr("Update status:"));
                ui.label(tr("Update checking is not configured for this build."));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    disabled_link(ui, "about.release_notes", tr("Release notes"), tr(UNCONFIGURED));
                });
            });
            ui.label(tr("Last check for updates: Not checked."));
            disabled_link(ui, "about.updates", tr("Check for updates"), tr(UNCONFIGURED));
        }
        Some((core, feed_url, state)) => {
            ui.weak(tr("Configure the update source in Settings → Updates."));
            let (info, busy, error) = {
                let s = state.lock().unwrap_or_else(|e| e.into_inner());
                (s.info.clone(), s.busy, s.error.clone())
            };
            let configured = !feed_url.trim().is_empty();
            if let Some(error) = error {
                crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error)));
            }
            let status = if !configured {
                "unconfigured"
            } else {
                info.as_ref()
                    .map(|i| i.status.as_str())
                    .unwrap_or("not_checked")
            };
            match status {
                "available" => {
                    let i = info.as_ref().unwrap();
                    ui.label(tr!("Update available: version {} ({} bytes).", i.latest_version.as_deref().unwrap_or(tr("unknown")), i.size.unwrap_or_default()));
                }
                "up_to_date" => {
                    ui.label(tr("This build is up to date."));
                }
                "failed" => {
                    ui.colored_label(
                        t.danger,
                        tr!("Update check failed: {}", info.as_ref()
                                .and_then(|i| i.reason.as_deref())
                                .unwrap_or(tr("unknown reason"))),
                    );
                }
                "unconfigured" => {
                    ui.label(tr("Update checking is not configured for this build."));
                }
                _ => {
                    ui.label(tr("No update check has run yet."));
                }
            };
            if configured {
                if let Some(i) = &info {
                    if !i.checked_at.is_empty() {
                        ui.label(tr!("Last checked: {}", i.checked_at));
                    }
                    if let Some(path) = &i.staged_path {
                        ui.label(tr!("Verified update staged at: {path}. Review it and replace the installed AppImage yourself.", path));
                    }
                    if let Some(url) = &i.changelog_url {
                        crate::automation::named(ui.hyperlink_to(tr("Release notes"), url), "about.release_notes");
                    }
                }
            }
            let mut trigger_check = false;
            let mut trigger_download = false;
            ui.horizontal(|ui| {
                let check = ui
                    .add_enabled(
                        configured && !busy,
                        crate::buttons::Button::new(crate::icons::ROTATE, if busy {
                            tr("Checking…")
                        } else {
                            tr("Check for updates")
                        }),
                    );
                if crate::automation::named(check, "about.updates").clicked() {
                    trigger_check = true;
                }
                if status == "available"
                    && crate::automation::named(ui
                        .add_enabled(!busy, crate::buttons::Button::new(crate::icons::SHIELD, tr("Download and verify"))), "about_tab.download_and_verify")
                        .clicked()
                {
                    trigger_download = true;
                }
            });
            if trigger_check || trigger_download {
                state.lock().unwrap_or_else(|e| e.into_inner()).busy = true;
                let state = state.clone();
                let ctx = ui.ctx().clone();
                let core = core.clone();
                let runtime = core.runtime().clone();
                let command = if trigger_check {
                    brossh_control::Command::CheckForUpdates
                } else {
                    brossh_control::Command::DownloadUpdate
                };
                runtime.spawn(async move {
                    let result = core.execute(command).await;
                    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                    s.busy = false;
                    match audit::observe(result, "gui", "ui_inner", file!(), line!()) {
                        Ok(reply) if trigger_check => {
                            match reply.data.and_then(|v| serde_json::from_value(v).ok()) {
                                Some(info) => {
                                    s.info = Some(info);
                                    s.error = None;
                                }
                                None => {
                                    s.error =
                                        Some(tr("The core returned no update check result.").into())
                                }
                            }
                        }
                        Ok(reply) => match reply.data.and_then(|v| {
                            serde_json::from_value::<brossh_control::api::UpdateDownloadInfo>(v)
                                .ok()
                        }) {
                            Some(download) => {
                                if let Some(info) = &mut s.info {
                                    info.staged_path = Some(download.staged_path);
                                }
                            }
                            None => {
                                s.error = Some(tr("The core returned no staged update path.").into())
                            }
                        },
                        Err(e) => {
                            s.error = Some(tr!("Update request failed: {e}", e));
                            if trigger_check {
                                s.info = None;
                            }
                        }
                    }
                    ctx.request_repaint();
                });
            }
        }
    });

    ui.add_space(8.0);
    group_box(ui, tr("License"), t.card, |ui| {
        ui.label(tr!("Project license: {}", env!("CARGO_PKG_LICENSE")));
    });

    ui.add_space(8.0);
    group_box(ui, tr("Profile documents"), t.card, |ui| {
        ui.label(tr("File type registration runs automatically; an existing default application is preserved."));
        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::CHECK, tr("Make Shibboleet the default for .vssh files"))), "about_tab.make_shibboleet_the_default_for_vssh_files").clicked()
        {
            crate::profile_association::start(true);
        }
        ui.label(tr("The registration result is written to the application log."));
    });

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(tr("For support, visit:"));
        ui.label(tr("No project support URL is configured."));
    });
}

fn disabled_link(ui: &mut Ui, path: &str, label: &str, reason: &str) {
    crate::automation::named(ui.add_enabled(false, crate::buttons::Button::new(crate::icons::EXTERNAL, label)), path)
        .on_disabled_hover_text(reason);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn about_shows_project_facts_and_disables_unconfigured_actions() {
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 440.0])
            .build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                let theme = Tokens::get(ui.ctx());
                super::ui(ui, &theme);
            });
        harness.run();
        harness.get_by_label(concat!("Shibboleet ", env!("CARGO_PKG_VERSION"), " - Copyright (C) 2026 Shibboleet contributors."));
        harness.get_by_label(concat!("Project license: ", env!("CARGO_PKG_LICENSE")));
        for label in [
            "Installed resources",
            "Release notes",
            "Check for updates",
        ] {
            assert!(
                harness.get_by_label(label).accesskit_node().is_disabled(),
                "{label}"
            );
        }
    }

    #[test]
    fn configured_update_check_runs_from_about_and_shows_feed_failure() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let core = crate::core::Core::new(
            crate::paths::Paths::under(dir.path()),
            rt.handle().clone(),
            std::sync::mpsc::channel().0,
        )
        .unwrap();
        let mut settings = core.app_settings();
        settings.update_feed_url = "https://127.0.0.1:1/manifest.json".into();
        core.update_app_settings(settings).unwrap();
        let state = Arc::new(Mutex::new(UpdateUiState::default()));
        let feed = "https://127.0.0.1:1/manifest.json".to_string();
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .with_size([760.0, 440.0])
            .build_ui_state(
                {
                    let core = core.clone();
                    move |ui, (feed, state): &mut (String, Arc<Mutex<UpdateUiState>>)| {
                        crate::theme::install_fonts(ui.ctx());
                        super::ui_with_updates(ui, &Tokens::get(ui.ctx()), &core, feed, state);
                    }
                },
                (feed, state.clone()),
            );
        harness.run();
        harness.get_by_label("Check for updates").click();
        // Windows takes about two seconds to refuse a local connection.
        for _ in 0..500 {
            harness.run();
            if !state.lock().unwrap().busy {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let state = state.lock().unwrap();
        assert_eq!(state.info.as_ref().unwrap().status, "failed");
        assert!(state.info.as_ref().unwrap().reason.is_some());
    }
}

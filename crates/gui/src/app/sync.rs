//! The window for hosts that several computers share through a folder.

use crate::classic::ComboExt as _;
use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;
use crate::buttons::Button;
use crate::core::host_sync::{Act, Difference, HostDifference};
use crate::{dialogs, icons};
use zeroize::Zeroizing;

type Answer = Result<Vec<HostDifference>, String>;

#[derive(Default)]
pub(super) struct SyncWindow {
    open: bool,
    pub(super) folder: String,
    /// The folder this computer knows already, with its password.
    known: Option<std::path::PathBuf>,
    password: Zeroizing<String>,
    repeated: Zeroizing<String>,
    picker: crate::file_pick::Picker,
    rows: Option<Vec<(HostDifference, Option<Act>)>>,
    problems: Vec<String>,
    pub(super) waiting: Option<Receiver<(Answer, Vec<String>)>>,
}

fn says(what: Difference) -> &'static str {
    match what {
        Difference::OnlyHere => tr("new here"),
        Difference::OnlyThere => tr("new in the folder"),
        Difference::ChangedHere => tr("changed here"),
        Difference::ChangedThere => tr("changed on another computer"),
        Difference::Both => tr("changed on both sides"),
        Difference::DeletedHere => tr("deleted here"),
        Difference::DeletedThere => tr("deleted on another computer"),
    }
}

fn act_says(act: Act) -> &'static str {
    match act {
        Act::Upload => tr("Put into the folder"),
        Act::Download => tr("Take from the folder"),
        Act::DeleteHere => tr("Delete here too"),
        Act::DeleteThere => tr("Delete from the folder"),
    }
}

impl BrosshApp {
    pub(super) fn open_sync(&mut self) {
        let known = self.core.sync_folder();
        self.sync = SyncWindow { open: true, folder: known.as_ref().map(|f| f.display().to_string()).unwrap_or_default(), known, ..Default::default() };
        if self.sync.known.is_some() { self.compare_hosts(None); }
    }

    /// Compare in the background; first do what was chosen.
    fn compare_hosts(&mut self, chosen: Option<Vec<(HostDifference, Act)>>) {
        let folder = std::path::PathBuf::from(self.sync.folder.trim());
        let password = Some(std::mem::take(&mut self.sync.password)).filter(|p| !p.is_empty());
        self.sync.repeated = Zeroizing::default();
        let (tx, rx) = std::sync::mpsc::channel();
        self.sync.waiting = Some(rx);
        self.sync.rows = None;
        self.sync.problems.clear();
        let core = self.core.clone();
        self.core.runtime().spawn_blocking(move || {
            let mut problems = Vec::new();
            if let Some(chosen) = chosen {
                match core.sync_hosts(&chosen) {
                    Ok((done, failed)) => { core.info(format!("Hosts synchronised with the folder: {done}.")); problems = failed; }
                    Err(e) => problems.push(e),
                }
            }
            let _ = tx.send((core.compare_hosts(&folder, password), problems));
            core.repaint();
        });
    }

    pub(super) fn sync_window(&mut self, ctx: &egui::Context) {
        if !self.sync.open { return; }
        if let Some((answer, problems)) = self.sync.waiting.as_ref().and_then(|rx| rx.try_recv().ok()) {
            let window = &mut self.sync;
            window.waiting = None;
            window.problems = problems;
            match answer {
                Ok(rows) => {
                    window.known = Some(window.folder.trim().into());
                    window.rows = Some(rows.into_iter().map(|d| { let act = d.what.usual(); (d, act) }).collect());
                }
                // A password that did not fit was not kept either.
                Err(e) => { window.known = self.core.sync_folder(); window.problems.push(e); }
            }
            self.reload_profiles();
        }
        let t = Tokens::get(ctx);
        let window = &mut self.sync;
        if let Some(Some(folder)) = window.picker.take() { window.folder = folder.display().to_string(); window.rows = None; }
        let busy = window.waiting.is_some();
        let (mut open, mut compare, mut run, mut forget, mut close) = (true, false, false, false, false);
        dialogs::Dialog::new(tr("Hosts on several computers")).id(egui::Id::unique("host-sync")).open(&mut open).default_width(620.0).show(ctx, |ui| {
            dialogs::description(ui, tr("Keep the hosts of your computers the same through a folder both can open: OneDrive, Syncthing or a network drive. The files are encrypted with the password of the folder; passwords of the SSH login and client keys come along."));
            ui.horizontal(|ui| {
                let label = ui.label(tr("Folder")).id;
                if crate::automation::field(ui.add_enabled(!busy, egui::TextEdit::singleline(&mut window.folder).desired_width(ui.available_width() - 100.0)), "app.sync.sync_window.folder").labelled_by(label).changed() { window.rows = None; }
                if crate::automation::named(ui.add_enabled(!busy, Button::new(icons::FOLDER_OPEN, tr("Choose…"))), "app.sync.sync_window.choose").clicked() {
                    window.picker.start(ctx, crate::file_pick::PickKind::Folder, tr("Folder for the hosts"), ("", &[]), "");
                }
            });
            let folder = std::path::Path::new(window.folder.trim());
            let known = window.known.as_deref() == Some(folder);
            let mut ready = !busy && folder.is_absolute();
            if !known && ready {
                match Core::sync_folder_is_used(folder) {
                    Err(e) => { crate::automation::problem(&ui.colored_label(t.warning, crate::i18n::shown(e))); ready = false; }
                    Ok(used) => {
                        dialogs::description(ui, if used { tr("Another computer uses this folder already. Enter the password chosen there.") } else { tr("The folder is new. Choose a password; the other computers will need it. It cannot be recovered.") });
                        ui.horizontal(|ui| {
                            let label = ui.label(tr("Password")).id;
                            crate::automation::field(ui.add(egui::TextEdit::singleline(&mut *window.password).password(true).desired_width(180.0)), "sync.password").labelled_by(label);
                            if !used {
                                let label = ui.label(tr("Again")).id;
                                crate::automation::field(ui.add(egui::TextEdit::singleline(&mut *window.repeated).password(true).desired_width(180.0)), "sync.repeat").labelled_by(label);
                            }
                        });
                        let short = window.password.chars().count() < 10;
                        if !used && short && !window.password.is_empty() { crate::automation::problem(&ui.colored_label(t.warning, tr("At least 10 characters: whoever can read the folder can try passwords without a limit."))); }
                        if !used && !short && !window.repeated.is_empty() && window.repeated != window.password { crate::automation::problem(&ui.colored_label(t.warning, tr("The two passwords are different."))); }
                        ready = !window.password.is_empty() && (used || !short && window.password == window.repeated);
                    }
                }
            }
            for problem in &window.problems { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(problem))); }
            if busy { ui.horizontal(|ui| { crate::classic::busy(ui); ui.label(tr("Reading the folder…")); }); }
            if let Some(rows) = &mut window.rows {
                if rows.is_empty() { ui.strong(tr("Everything is the same here and in the folder.")); }
                egui::ScrollArea::vertical().id_salt("host-sync-list").max_height(320.0).show(ui, |ui| {
                    egui::Grid::new("host-sync").num_columns(3).striped(true).show(ui, |ui| {
                        for (difference, act) in rows.iter_mut() {
                            ui.label(&difference.name);
                            ui.colored_label(if difference.what.usual().is_none() { t.warning } else { t.text_dim }, says(difference.what));
                            let action = egui::ComboBox::from_id_salt(("host-sync-act", &difference.name)).width(170.0)
                                .selected_text(act.map_or(tr("Leave as it is"), act_says)).show_styled(ui, |ui| {
                                    for &choice in difference.what.choices() { crate::automation::named(ui.selectable_value(act, Some(choice), act_says(choice)), &format!("sync.item.{:x}.{choice:?}", crate::automation::key(&difference.name)).to_ascii_lowercase()); }
                                    crate::automation::named(ui.selectable_value(act, None, tr("Leave as it is")), &format!("sync.keep.{:x}", crate::automation::key(&difference.name)));
                                }).response;
                            crate::automation::field(action, &format!("sync.item.{:x}.action", crate::automation::key(&difference.name)));
                            ui.end_row();
                        }
                    });
                }).anchor(ui, "sync.list");
            }
            if known {
                dialogs::description(ui, tr("Not in the folder: known host keys, passwords for sudo, VNC and SMB, drives, and folders of this computer."));
                forget = crate::automation::named(ui.add_enabled(!busy, Button::new(icons::XMARK, tr("Stop using this folder")).hint(tr("The hosts here and the files in the folder stay"))), "sync.stop").clicked();
            }
            dialogs::footer(ui, |ui| {
                let count = window.rows.iter().flatten().filter(|(_, act)| act.is_some()).count();
                if count > 0 {
                    run = crate::automation::named(ui.add_enabled(!busy, dialogs::primary(ui, icons::CHECK, &tr!("Synchronise {}", tr!("{n} host" | "{n} hosts" % count)))), "sync.submit").clicked();
                } else {
                    compare = crate::automation::named(ui.add_enabled(ready, dialogs::primary(ui, icons::ROTATE, tr("Compare"))), "app.sync.sync_window.compare").clicked();
                }
                close = crate::automation::named(ui.add(dialogs::secondary(tr("Close"))), "app.sync.sync_window.close").clicked();
            });
        });
        if forget {
            match self.core.forget_sync_folder() {
                Ok(()) => self.sync = SyncWindow { open: true, ..Default::default() },
                Err(e) => self.sync.problems.push(e),
            }
        }
        if compare { self.compare_hosts(None); }
        if run {
            let chosen = self.sync.rows.take().unwrap_or_default().into_iter().filter_map(|(d, act)| act.map(|a| (d, a))).collect();
            self.compare_hosts(Some(chosen));
        }
        // What was started goes on to its end.
        if !open || close { self.sync = SyncWindow::default(); }
    }

    /// Once after the vault is opened: say when another computer changed something.
    pub(super) fn look_into_sync_folder(&self) {
        let core = self.core.clone();
        self.core.runtime().spawn_blocking(move || {
            let Some(folder) = core.sync_folder() else { return };
            match core.compare_hosts(&folder, None) {
                Ok(rows) if rows.is_empty() => {}
                Ok(rows) => core.info(format!("{} differ from the shared folder. Open Tools, Hosts on several computers.", tr!("{n} host" | "{n} hosts" % rows.len()))),
                Err(e) => core.info(format!("The shared folder of hosts could not be read: {e}")),
            }
        });
    }
}

//! The window that brings in servers other programs already know.

use crate::automation::Area as _;
use crate::i18n::tr;
use super::*;
use crate::buttons::Button;
use crate::server_import::{self, Found, PasswordState};
use crate::{dialogs, icons};

#[derive(Default)]
pub(super) struct ImportWindow {
    pub open: bool,
    found: Vec<(Found, bool)>,
    problems: Vec<String>,
    no_passwords: bool,
    picker: crate::file_pick::Picker,
    picking: Option<oxideterm_import::Source>,
    /// The MobaXterm file whose passwords need its master password.
    locked: Option<std::path::PathBuf>,
    master_password: zeroize::Zeroizing<String>,
    /// The chosen servers are being saved.
    pub work: Option<std::sync::mpsc::Receiver<Imported>>,
}

#[derive(Default)]
pub(super) struct Imported {
    pub done: usize,
    pub passwords: usize,
    pub problems: Vec<String>,
}

/// Save the servers under names that are still free. Every one writes the vault, so this takes time.
pub(super) fn save_servers(core: &crate::core::Core, servers: &[Found], with_passwords: bool) -> Imported {
    let mut result = Imported::default();
    let mut taken: Vec<String> = match core.profiles() {
        Ok(profiles) => profiles.into_iter().map(|p| p.name).collect(),
        Err(e) => { result.problems.push(tr!("Could not import the servers: {e}", e)); return result; }
    };
    for server in servers {
        let name = server_import::free_name(&server.name, &|name| taken.iter().any(|t| t.eq_ignore_ascii_case(name)));
        let (profile, preferences) = server.profile(name.clone());
        let password = server.password().filter(|_| with_passwords);
        if let Err(e) = core.save_profile(profile, password, None) { result.problems.push(tr!("Could not import {name}: {e}", name, e)); continue; }
        // From here on the name is in use, whatever happens next.
        taken.push(name.clone());
        result.done += 1;
        result.passwords += usize::from(password.is_some());
        let saved = core.get_profile_preferences(&name).and_then(|(revision, _)| core.save_profile_preferences(&name, revision, &preferences));
        if let Err(e) = saved { result.problems.push(tr!("{name} was imported, but without its notes and settings: {e}", name, e)); }
    }
    result
}

impl BrosshApp {
    pub(super) fn open_server_import(&mut self) {
        let (found, problems) = server_import::search();
        self.offer_servers(found, problems);
    }

    pub(super) fn offer_servers(&mut self, found: Vec<Found>, problems: Vec<String>) {
        // What is here already is offered, but not chosen.
        let found = found.into_iter().map(|server| { let new = !self.knows_server(&server); (server, new) }).collect();
        let work = self.server_import.work.take();
        self.server_import = ImportWindow { open: true, found, problems, work, ..Default::default() };
    }

    /// Put the servers of one file or folder on top of the list, in place of what came from the same program.
    fn read_program(&mut self, source: oxideterm_import::Source, path: &std::path::Path) {
        let master = std::mem::take(&mut self.server_import.master_password);
        self.server_import.problems.clear();
        match server_import::from_program(source, path, &master) {
            Ok((servers, others)) => {
                let locked = source == oxideterm_import::Source::MobaXterm && servers.iter().any(|s| s.password == PasswordState::Unreadable);
                let new: Vec<_> = servers.into_iter().map(|server| { let new = !self.knows_server(&server); (server, new) }).collect();
                let window = &mut self.server_import;
                window.found.retain(|(s, _)| s.source != server_import::Source::Other(source));
                window.found.splice(0..0, new);
                if others > 0 { window.problems.push(tr!("{others} entries of {} are not SSH servers (remote desktop, Telnet or FTP) and are left out.", source.label(), others)); }
                window.locked = locked.then(|| path.to_owned());
            }
            Err(e) => self.server_import.problems.push(format!("{}: {e}", source.label())),
        }
    }

    fn knows_server(&self, server: &Found) -> bool {
        self.profiles.iter().any(|p| p.port == server.port && (p.user == server.user || server.user.is_empty())
            && (p.host.eq_ignore_ascii_case(&server.host) || p.host == server.name))
    }

    pub(super) fn server_import_window(&mut self, ctx: &egui::Context) {
        self.servers_imported();
        if !self.server_import.open { return; }
        let t = Tokens::get(ctx);
        if let Some(picked) = self.server_import.picker.take() {
            if let (Some(path), Some(source)) = (picked, self.server_import.picking.take()) { self.read_program(source, &path); }
        }
        let mut unlock = None;
        let known: Vec<bool> = self.server_import.found.iter().map(|(s, _)| self.knows_server(s)).collect();
        let window = &mut self.server_import;
        let count = window.found.iter().filter(|(_, on)| *on).count();
        let (mut open, mut import, mut close) = (true, false, false);
        dialogs::Dialog::new(tr("Import servers from other programs")).id(egui::Id::unique("server-import")).open(&mut open)
            .default_width(620.0).show(ctx, |ui| {
                dialogs::description(ui, tr("Servers saved by other programs on this computer. Passwords that can be read go into the encrypted vault of Shibboleet."));
                ui.horizontal(|ui| {
                    let pick = &mut window.picker;
                    let picking = &mut window.picking;
                    crate::buttons::Button::new(icons::FOLDER_OPEN, tr("From a file…")).anchor("menu.server_import_window.from_a_file").menu(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for source in oxideterm_import::Source::ALL {
                                let title = tr!("Servers of {}", source.label());
                                if !source.extensions().is_empty() && crate::automation::named(ui.button(source.label()), &format!("import.file.{source:?}").to_ascii_lowercase()).clicked() {
                                    pick.start(ctx, crate::file_pick::PickKind::Open, &title, (source.label(), source.extensions()), "");
                                    *picking = Some(source);
                                    ui.close();
                                }
                                if source.accepts_folder() && crate::automation::named(ui.button(format!("{} (folder)", source.label())), &format!("import.folder.{source:?}").to_ascii_lowercase()).clicked() {
                                    pick.start(ctx, crate::file_pick::PickKind::Folder, &title, ("", &[]), "");
                                    *picking = Some(source);
                                    ui.close();
                                }
                            }
                        }).anchor(ui, "import.sources");
                    });
                    ui.weak(tr("An export or the settings of the other program."));
                });
                if let Some(path) = &window.locked {
                    ui.horizontal(|ui| {
                        let label = ui.label(tr("Master password of MobaXterm")).id;
                        crate::automation::field(ui.add(egui::TextEdit::singleline(&mut *window.master_password).password(true).desired_width(160.0)), "import.password").labelled_by(label);
                        if crate::automation::named(ui.add_enabled(!window.master_password.is_empty(), Button::new(icons::KEY, tr("Read the passwords"))), "import.unlock").clicked() { unlock = Some(path.clone()); }
                    });
                }
                for problem in &window.problems { crate::automation::problem(&ui.colored_label(t.warning, crate::i18n::shown(problem))); }
                if window.found.is_empty() { ui.strong(tr("No saved servers were found.")); }
                else {
                    ui.horizontal(|ui| {
                        if crate::automation::named(ui.add(Button::new(icons::CHECK, tr("All"))), "app.import.server_import_window.all").clicked() { for (_, on) in &mut window.found { *on = true; } }
                        if crate::automation::named(ui.add(Button::new(icons::XMARK, tr!("choose" => "None"))), "import.none").clicked() { for (_, on) in &mut window.found { *on = false; } }
                        if window.found.iter().any(|(s, _)| s.password().is_some()) {
                            let mut with = !window.no_passwords;
                            crate::automation::check(crate::classic::checkbox(ui, &mut with, tr("With saved passwords")), "import.with_passwords");
                            window.no_passwords = !with;
                        }
                    });
                }
                egui::ScrollArea::vertical().id_salt("server-import-list").max_height(360.0).show(ui, |ui| {
                    let mut source = None;
                    for ((server, on), known) in window.found.iter_mut().zip(&known) {
                        if source.replace(server.source) != Some(server.source) {
                            ui.add_space(4.0);
                            ui.strong(server.source.label());
                        }
                        ui.horizontal(|ui| {
                            let name = match &server.folder { Some(folder) => format!("{folder} / {}", server.name), None => server.name.clone() };
                            crate::automation::check(crate::classic::checkbox(ui, on, name), &format!("import.item.{:x}", crate::automation::key((&server.name,&server.folder, &server.user, server.address()))));
                            ui.colored_label(t.text_dim, server.address());
                            if server.user.is_empty() { ui.weak(tr("no user name there, root is used")); }
                            if let Some(jump) = &server.jump { ui.weak(tr!("through {}", jump.host)); }
                            if server.key.is_some() { ui.weak("key").on_hover_text(server.key.as_deref().unwrap_or_default()); }
                            match &server.password {
                                PasswordState::Saved(_) if !window.no_passwords => { ui.weak("password"); }
                                PasswordState::Unreadable => { ui.colored_label(t.warning, tr("password not readable")).on_hover_text(match server.source {
                                    server_import::Source::WinScp => tr("WinSCP protects it with its master password. Turn the master password off in WinSCP for the time of the import, or enter the password when you connect."),
                                    _ => tr("The other program protects it. Enter the password when you connect."),
                                }); }
                                _ => {}
                            }
                            if *known { ui.weak(tr("already here")); }
                        });
                    }
                }).anchor(ui, "import.list");
                dialogs::footer(ui, |ui| {
                    let label = if count == 1 { tr("Import 1 server").to_owned() } else { tr!("Import {count} servers", count) };
                    import = crate::automation::named(ui.add_enabled(count > 0 && window.work.is_none(), dialogs::primary(ui, icons::IMPORT, &label)), "import.submit").clicked();
                    close = crate::automation::named(ui.add(dialogs::secondary(tr("Cancel"))), "app.import.server_import_window.cancel").clicked();
                    if window.work.is_some() { ui.label(tr("Saving the servers you chose before…")); crate::classic::busy(ui); }
                });
            });
        if let Some(path) = unlock { self.read_program(oxideterm_import::Source::MobaXterm, &path); }
        if import { self.import_servers(ctx); }
        if !open || close || import { self.server_import = ImportWindow { work: self.server_import.work.take(), ..Default::default() }; }
    }

    fn import_servers(&mut self, ctx: &egui::Context) {
        let with_passwords = !self.server_import.no_passwords;
        let servers: Vec<Found> = std::mem::take(&mut self.server_import.found).into_iter().filter_map(|(s, on)| on.then_some(s)).collect();
        let (send, receive) = std::sync::mpsc::channel();
        self.server_import.work = Some(receive);
        let (core, ctx) = (self.core.clone(), ctx.clone());
        self.core.runtime().spawn_blocking(move || {
            let _ = send.send(save_servers(&core, &servers, with_passwords));
            ctx.request_repaint();
        });
    }

    fn servers_imported(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let imported = match self.server_import.work.as_ref().map(|work| work.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(imported)) => imported,
            Some(Err(TryRecvError::Disconnected)) => Imported { problems: vec![tr("The import stopped before it was done. Look at the list to see what is there.").into()], ..Default::default() },
        };
        self.server_import.work = None;
        for problem in imported.problems { self.log(LogLevel::Error, problem); }
        self.log(LogLevel::Info, format!("Imported servers: {}, with passwords: {}. Notes say where each came from.", imported.done, imported.passwords));
        self.reload_profiles();
    }
}

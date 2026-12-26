//! The question for the address of a server that is not an SSH server. It can be saved.

use crate::i18n::tr;
use vault_core::SavedServer;

use crate::core::Core;
use crate::remote_fs::Place;

#[derive(Default)]
pub struct RemoteDialog {
    server: SavedServer,
    /// "Save this server" is ticked.
    save: bool,
    /// A saved server is changed, not opened.
    editing: bool,
    error: Option<String>,
    shown: bool,
}

pub enum Answer {
    Waiting,
    Cancelled,
    Open(Place),
    /// The saved server with this number was changed.
    Saved(String),
}

/// An address that begins with the name of the server, for places where not all of it fits.
pub fn host_first(address: &str) -> String { address.trim().split_once("://").map_or(address.trim(), |(_, rest)| rest).trim_end_matches('/').to_owned() }

impl RemoteDialog {
    pub fn edit(server: SavedServer) -> Self { Self { server, save: true, editing: true, ..Self::default() } }

    pub fn show(&mut self, ctx: &egui::Context, core: &Core) -> Answer {
        let mut open = true;
        let (mut cancel, mut done) = (false, false);
        crate::dialogs::Dialog::new(if self.editing { tr("Edit saved server") } else { tr("Open remote filesystem") })
            .open(&mut open).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                ui.weak(if cfg!(feature = "s3") { tr("WebDAV: https://host/path · FTPS: ftps://host · SMB: smb://host/share · S3: s3://bucket") }
                    else { tr("WebDAV: https://host/path · FTPS: ftps://host · SMB: smb://host/share") });
                ui.add_space(4.0);
                let server = &mut self.server;
                let url = crate::dialogs::field(ui, "URL", |ui, label| crate::automation::field(ui.text_edit_singleline(&mut server.url), "remote_dialog.url").labelled_by(label));
                if !std::mem::replace(&mut self.shown, true) { url.request_focus(); }
                let is_s3 = server.url.trim().starts_with("s3://");
                crate::dialogs::field(ui, if is_s3 { tr("Access key (optional)") } else { tr("Username") }, |ui, label| crate::automation::field(ui.text_edit_singleline(&mut server.username), "remote_dialog.username").labelled_by(label));
                crate::dialogs::field(ui, if is_s3 { tr("Secret key (optional)") } else { tr("Password") }, |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(&mut *server.password).password(true)), "remote_dialog.password").labelled_by(label));
                if server.url.trim().starts_with("smb://") {
                    crate::dialogs::field(ui, tr("Workgroup"), |ui, label| crate::automation::field(ui.text_edit_singleline(&mut server.workgroup), "remote_dialog.workgroup").labelled_by(label));
                }
                if is_s3 {
                    crate::dialogs::field(ui, tr("AWS region"), |ui, label| crate::automation::field(ui.text_edit_singleline(&mut server.region), "remote_dialog.region").labelled_by(label));
                }
                if !self.editing {
                    crate::automation::check(crate::classic::checkbox(ui, &mut self.save, tr("Save this server")), "remote_dialog.save").on_hover_text(tr("Keep the address and the password in the encrypted vault. The server is then in the list of profiles and in the menu of the left file panel."));
                }
                if self.save {
                    let hint = host_first(&server.url);
                    crate::dialogs::field(ui, tr("Name"), |ui, label| crate::automation::field(ui.add(egui::TextEdit::singleline(&mut server.name).hint_text(hint)), "remote_dialog.name").labelled_by(label));
                }
                if let Some(error) = &self.error { ui.colored_label(ui.visuals().error_fg_color, crate::i18n::shown(error)); }
                crate::dialogs::footer(ui, |ui| {
                    let (icon, label) = if self.editing { (crate::icons::SAVE, tr("Save")) } else { (crate::icons::SIGN_IN, tr("Connect")) };
                    done = ui.add_enabled(!self.server.url.trim().is_empty(), crate::dialogs::primary(ui, icon, label).anchor("remote_dialog.submit")).clicked();
                    cancel = crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "remote_dialog.cancel").clicked();
                });
            });
        if done {
            match self.finish(core) {
                Ok(answer) => return answer,
                Err(error) => self.error = Some(error),
            }
        }
        if !open || cancel { Answer::Cancelled } else { Answer::Waiting }
    }

    fn finish(&self, core: &Core) -> Result<Answer, String> {
        let connections = core.transfers().ftp_connections();
        // An address that cannot be opened is not saved either.
        let place = Place::new(&self.server, connections)?;
        if !self.save { return Ok(Answer::Open(place)); }
        let mut server = self.server.clone();
        server.url = server.url.trim().to_owned();
        if server.name.trim().is_empty() { server.name = host_first(&server.url); }
        let server = core.save_server(server)?;
        Ok(if self.editing { Answer::Saved(server.id) } else { Answer::Open(Place::new(&server, connections)?) })
    }
}

//! Saved servers without SSH: FTPS, WebDAV, Windows shares and S3. They are in the vault
//! with everything one needs to connect to them.

use vault_core::SavedServer;

use super::*;
use crate::remote_fs::Place;

/// A saved server in a list. The password stays in the vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerLine {
    pub id: String,
    pub name: String,
    /// "anna@nas.home/files"
    pub account: String,
}

/// How the transfers of a saved server are filed, so that a profile may have the same name.
pub fn saved_server_key(name: &str) -> String { format!("{name}{}", sudo::SAVED) }

fn error(e: vault_core::Error) -> String {
    match e {
        vault_core::Error::Conflict => "Another saved server has this name.".into(),
        vault_core::Error::NotFound => "This server is not saved any more.".into(),
        vault_core::Error::InvalidData => "A saved server needs a name and an address.".into(),
        other => other.to_string(),
    }
}

impl Core {
    pub fn saved_servers(&self) -> Result<Vec<ServerLine>, String> {
        let servers = self.with_vault(|vault| vault.saved_servers().map_err(error))?;
        Ok(servers.into_iter().map(|server| {
            let host = crate::remote_dialog::host_first(&server.url);
            // An access key says nothing to a person.
            let account = if server.username.is_empty() || server.url.starts_with("s3://") { host } else { format!("{}@{host}", server.username) };
            ServerLine { id: server.id, name: server.name, account }
        }).collect())
    }

    pub fn saved_server(&self, id: &str) -> Result<SavedServer, String> { self.with_vault(|vault| vault.saved_server(id).map_err(error)) }

    /// How to connect to a saved server.
    pub fn saved_place(&self, id: &str) -> Result<Place, String> {
        if let Some((profile, kind)) = self.service_of(id) { return self.service_place(&profile, kind)?.ok_or_else(|| "Choose a share on the Login page first.".into()); }
        Place::new(&self.saved_server(id)?, self.transfers().ftp_connections())
    }

    /// Save a new server or a changed one. Returns it as it is saved now.
    pub fn save_server(&self, mut server: SavedServer) -> Result<SavedServer, String> {
        server.name = server.name.trim().to_owned();
        let before = self.with_vault(|vault| {
            let before = if server.id.is_empty() { None } else { Some(vault.saved_server(&server.id).map_err(error)?.name) };
            server.id = vault.save_server(&server).map_err(error)?;
            Ok(before)
        })?;
        if let Some(before) = before.filter(|before| *before != server.name) {
            self.transfers().rename_server(&saved_server_key(&before), &saved_server_key(&server.name));
        }
        self.notify(UiEvent::Changed);
        Ok(server)
    }

    pub fn delete_saved_server(&self, id: &str) -> Result<(), String> {
        self.with_vault(|vault| vault.delete_saved_server(id).map_err(error))?;
        self.notify(UiEvent::Changed);
        Ok(())
    }
}

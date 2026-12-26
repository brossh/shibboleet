//! Servers without SSH that the person saved: FTPS, WebDAV, Windows shares and S3.
//! The whole record is one encrypted secret, so that an older Shibboleet still opens the vault
//! and nobody reads an address or an account without the master password.

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{Error, Result, Vault};

const PREFIX: &str = "network-server:";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedServer {
    /// Given by the vault when it is saved for the first time.
    #[serde(skip)]
    pub id: String,
    pub name: String,
    /// `https://host/path`, `ftps://host`, `smb://host/share` or `s3://bucket`, never with a password.
    pub url: String,
    pub username: String,
    #[serde(with = "hidden")]
    pub password: Zeroizing<String>,
    pub workgroup: String,
    pub region: String,
}

impl Default for SavedServer {
    fn default() -> Self {
        Self {
            id: String::new(), name: String::new(), url: String::new(), username: String::new(), password: Zeroizing::default(),
            workgroup: "WORKGROUP".into(), region: "us-east-1".into(),
        }
    }
}

impl fmt::Debug for SavedServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedServer").field("id", &self.id).field("name", &self.name).finish_non_exhaustive()
    }
}

mod hidden {
    use super::*;

    pub fn serialize<S: serde::Serializer>(password: &Zeroizing<String>, to: S) -> std::result::Result<S::Ok, S::Error> { to.serialize_str(password) }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> std::result::Result<Zeroizing<String>, D::Error> { String::deserialize(from).map(Zeroizing::new) }
}

impl Vault {
    /// Sorted by name. A record that cannot be read does not hide the others.
    pub fn saved_servers(&self) -> Result<Vec<SavedServer>> {
        let ids: Vec<String> = self.connection.prepare("SELECT id FROM secrets WHERE id GLOB ?1")?
            .query_map([format!("{PREFIX}*")], |row| row.get(0))?.collect::<std::result::Result<_, _>>()?;
        let mut servers: Vec<_> = ids.iter().filter_map(|id| self.saved_server(id.strip_prefix(PREFIX)?).ok()).collect();
        servers.sort_by_cached_key(|server| (server.name.to_lowercase(), server.id.clone()));
        Ok(servers)
    }

    pub fn saved_server(&self, id: &str) -> Result<SavedServer> {
        let secret = self.get_secret(&format!("{PREFIX}{id}"))?;
        // The error of the parser could quote the record.
        let server: SavedServer = audit::observe(serde_json::from_slice(&secret.payload.0).map_err(|_| Error::InvalidData), "vault", "saved_server", file!(), line!())?;
        Ok(SavedServer { id: id.to_owned(), ..server })
    }

    /// Save a new server, if it has no `id`, or a changed one. Returns its `id`.
    /// It is a conflict if another one has the name.
    pub fn save_server(&mut self, server: &SavedServer) -> Result<String> {
        if server.name.trim().is_empty() || server.name.chars().any(char::is_control) || server.url.trim().is_empty() { return Err(Error::InvalidData); }
        let name = server.name.to_lowercase();
        if self.saved_servers()?.iter().any(|other| other.id != server.id && other.name.to_lowercase() == name) { return Err(Error::Conflict); }
        let id = if server.id.is_empty() { crate::new_profile_id()? } else { server.id.clone() };
        // The name of a secret is not encrypted, so it tells nothing.
        self.put_secret(&format!("{PREFIX}{id}"), "saved server", &Zeroizing::new(serde_json::to_vec(server)?))?;
        Ok(id)
    }

    pub fn delete_saved_server(&mut self, id: &str) -> Result<bool> { self.delete_secret(&format!("{PREFIX}{id}")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nas() -> SavedServer {
        SavedServer { name: "NAS at home".into(), url: "https://nas.test/files".into(), username: "anna".into(), password: Zeroizing::new("hidden-word".into()), ..SavedServer::default() }
    }

    #[test]
    fn a_server_comes_back_after_the_vault_was_closed_and_can_be_changed_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.db");
        let mut vault = Vault::create(&path, b"pw").unwrap();
        vault.put_secret("password:x", "password", b"of a profile").unwrap();
        let id = vault.save_server(&nas()).unwrap();
        let other = vault.save_server(&SavedServer { name: "backup".into(), url: "ftps://b.test".into(), ..SavedServer::default() }).unwrap();
        drop(vault);

        let mut vault = Vault::open(&path, b"pw").unwrap();
        let servers = vault.saved_servers().unwrap();
        assert_eq!(servers.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["backup", "NAS at home"]);
        assert_eq!(servers[1], SavedServer { id: id.clone(), ..nas() });

        assert!(matches!(vault.save_server(&SavedServer { name: "nas AT home".into(), ..nas() }), Err(Error::Conflict)));
        assert!(matches!(vault.save_server(&SavedServer { name: " ".into(), ..nas() }), Err(Error::InvalidData)));
        let changed = SavedServer { id: id.clone(), name: "NAS".into(), password: Zeroizing::new("new".into()), ..nas() };
        assert_eq!(vault.save_server(&changed).unwrap(), id);
        assert_eq!(vault.saved_server(&id).unwrap(), changed);
        assert!(vault.delete_saved_server(&other).unwrap() && !vault.delete_saved_server(&other).unwrap());
        assert_eq!(vault.saved_servers().unwrap(), [changed]);
    }

    #[test]
    fn nothing_of_it_is_readable_in_the_file_or_in_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.db");
        let mut vault = Vault::create(&path, b"pw").unwrap();
        vault.save_server(&nas()).unwrap();
        assert!(!format!("{:?}", vault.saved_servers().unwrap()).contains("hidden-word"));
        drop(vault);
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            for text in ["hidden-word", "nas.test", "anna", "NAS at home"] { assert!(!bytes.windows(text.len()).any(|part| part == text.as_bytes()), "{text}"); }
        }
    }

    #[test]
    fn a_damaged_record_does_not_hide_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::create(dir.path().join("v.db"), b"pw").unwrap();
        vault.put_secret(&format!("{PREFIX}broken"), "saved server", b"no json").unwrap();
        // Written by another version, with less and with more in it.
        vault.put_secret(&format!("{PREFIX}later"), "saved server", br#"{"name":"later","url":"ftps://l.test","color":"red"}"#).unwrap();
        let servers = vault.saved_servers().unwrap();
        assert_eq!((servers.len(), servers[0].name.as_str(), servers[0].workgroup.as_str()), (1, "later", "WORKGROUP"));
    }
}

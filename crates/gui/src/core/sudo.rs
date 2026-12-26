//! The saved sudo password of a server. It stays in the vault; Shibboleet types it
//! where sudo asks for it. Agents only learn that there is one. How a command of
//! an agent gets to root with it is in [`super::sudo_door`].

use zeroize::Zeroizing;

use super::*;

pub(super) fn secret_id(record_id: &str) -> String { format!("sudo-password-of:{record_id}") }

/// Files of a session that are reached as root have a number of their own:
/// their transfers and windows never mix with those of the account itself.
const ROOT: u64 = 1 << 60;

pub fn root_id(session_id: u64) -> u64 { session_id | ROOT }
pub fn is_root_id(session_id: u64) -> bool { session_id & (ROOT | 3 << 61) == ROOT }
/// The connection behind either of the two numbers.
pub fn connection_of(session_id: u64) -> u64 { if is_root_id(session_id) { session_id & !ROOT } else { session_id } }

/// How the transfers of a server as root are filed; a profile name has no such character.
pub fn root_server(name: &str) -> String { format!("{name}\u{1}root") }

/// How the key of a saved server without SSH ends, see [`super::saved_servers`].
pub(super) const SAVED: &str = "\u{1}saved";

/// A server of the transfer list in words.
pub fn server_title(server: &str) -> String {
    if let Some(name) = server.strip_suffix(SAVED) { return name.to_owned(); }
    server.strip_suffix("\u{1}root").map_or_else(|| server.to_owned(), |name| format!("{name} (administrator)"))
}

impl LiveSession {
    pub fn as_root(&self) -> Result<SshSession, String> {
        lock(&self.as_root).clone().ok_or_else(|| "open the files of this server as administrator first".to_owned())
    }

    /// The connection for files under a session number.
    pub fn files(&self, session_id: u64) -> Result<SshSession, String> {
        if is_root_id(session_id) { self.as_root() } else { Ok(self.session.clone()) }
    }
}

impl Core {
    /// Reach the files of a session as root, with the saved password or, where
    /// sudo asks for none, without one. Returns the number of these files.
    pub fn open_as_root(&self, session_id: u64) -> Result<(u64, SshSession), String> {
        let live = self.session(session_id).ok_or("that session is gone")?;
        let elevated = live.session.with_root_files(self.sudo_password(&live.profile.name));
        *lock(&live.as_root) = Some(elevated.clone());
        let id = root_id(live.id);
        let goes_on = self.transfers.adopt(&root_server(&live.profile.name), id);
        if goes_on > 0 { self.info(format!("{goes_on} unfinished transfers of the administrator go on.")); }
        Ok((id, elevated))
    }

    /// Save the sudo password of a profile, or forget it if `password` is empty.
    pub fn set_sudo_password(&self, name: &str, password: &str) -> Result<(), String> {
        if password.contains(['\n', '\r', '\0']) { return Err("a sudo password has only one line".into()); }
        lock(&self.agent_control).refused.remove(name);
        self.with_vault(|vault| {
            let id = secret_id(&vault.get_profile_record(name).map_err(vault_error)?.id);
            if password.is_empty() {
                vault.delete_secret(&id).map(|_| ()).map_err(vault_error)
            } else {
                vault.put_secret(&id, &format!("sudo password of {name}"), password.as_bytes()).map_err(vault_error)
            }
        })
    }

    /// The saved password; none while the vault is locked.
    pub fn sudo_password(&self, name: &str) -> Option<Zeroizing<String>> {
        self.with_vault(|vault| {
            let id = secret_id(&vault.get_profile_record(name).map_err(vault_error)?.id);
            vault.get_secret(&id).map_err(vault_error)
        }).ok().and_then(|secret| std::str::from_utf8(&secret.payload.0).ok().map(|text| Zeroizing::new(text.to_owned())))
    }

    pub fn has_sudo_password(&self, name: &str) -> bool { self.sudo_password(name).is_some() }
}


//! One host as the template of others. A follower always holds real values: saving the
//! template writes them into every follower, so nothing else has to know about this.

use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use crate::{Error, ProfilePreferences, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct FollowPreferences {
    /// The id of the host whose settings are taken over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<SettingsGroup>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SettingsGroup {
    Terminal,
    Connection,
    Proxy,
    Encryption,
    Files,
    Safety,
}

impl SettingsGroup {
    pub const ALL: [Self; 6] = [Self::Terminal, Self::Connection, Self::Proxy, Self::Encryption, Self::Files, Self::Safety];

    pub fn copy(self, from: &ProfilePreferences, to: &mut ProfilePreferences) {
        match self {
            Self::Terminal => to.terminal = from.terminal.clone(),
            Self::Connection => to.options = from.options.clone(),
            Self::Proxy => to.proxy = from.proxy.clone(),
            Self::Encryption => to.ssh = from.ssh.clone(),
            Self::Files => {
                // Drives and column widths belong to the one host.
                let own = to.sftp.clone();
                to.sftp = crate::SftpPreferences {
                    mountpoint: own.mountpoint, drive_mapping: own.drive_mapping, assign_drive: own.assign_drive, drive: own.drive,
                    drive_folder: own.drive_folder, unc_path: own.unc_path, file_column_widths: own.file_column_widths, ..from.sftp.clone()
                };
            }
            Self::Safety => { to.park.protected = from.park.protected; to.park.agents = from.park.agents; }
        }
    }

    pub fn same(self, a: &ProfilePreferences, b: &ProfilePreferences) -> bool {
        let mut copy = b.clone();
        self.copy(a, &mut copy);
        copy == *b
    }
}

fn stored(tx: &Transaction<'_>, name: &str) -> Result<Option<(i64, ProfilePreferences)>> {
    let row: Option<(i64, String)> = tx.query_row("SELECT revision,data FROM profile_preferences WHERE profile_name=?1", [name], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    row.map(|(revision, data)| {
        let mut preferences = serde_json::from_str(&data)?;
        crate::migrate_profile_preferences(&mut preferences)?;
        Ok((revision, preferences))
    }).transpose()
}

fn write(tx: &Transaction<'_>, name: &str, revision: i64, preferences: &ProfilePreferences) -> Result<()> {
    let revision = revision.checked_add(1).ok_or(Error::InvalidData)?;
    tx.execute("UPDATE profile_preferences SET data=?2,revision=?3 WHERE profile_name=?1", params![name, serde_json::to_string(preferences)?, revision])?;
    Ok(())
}

/// What one more login of a server has from it: everything but the login itself, its services
/// and what only one of them can hold, such as a drive letter or a listening port.
fn share(server: &ProfilePreferences, login: &mut ProfilePreferences) {
    let own = std::mem::replace(login, server.clone());
    for kind in crate::ServiceKind::ALL { login.take_service(kind, &own); }
    login.login = crate::LoginPreferences {
        totp_secret: own.login.totp_secret, kbdi_fallback: own.login.kbdi_fallback, without_ssh: own.login.without_ssh, server: own.login.server, ..server.login.clone()
    };
    login.services = own.services;
    login.sftp = own.sftp;
    SettingsGroup::Files.copy(server, login);
    login.park.connect_on_startup = own.park.connect_on_startup;
    login.options.open_rdp_on_login = false;
    login.follow = FollowPreferences::default();
}

fn all(tx: &Transaction<'_>) -> Result<Vec<String>> {
    Ok(tx.prepare("SELECT profile_name FROM profile_preferences")?.query_map([], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?)
}

/// The other logins of a server take over its settings.
fn share_out(tx: &Transaction<'_>, name: &str, from: &ProfilePreferences) -> Result<()> {
    if from.login.server.is_some() { return Ok(()); }
    for login in all(tx)?.into_iter().filter(|login| login != name) {
        let Ok(Some((revision, old))) = stored(tx, &login) else { continue };
        if old.login.server.as_deref() != Some(name) { continue; }
        let mut new = old.clone();
        share(from, &mut new);
        if new != old { write(tx, &login, revision, &new)?; }
    }
    Ok(())
}

/// The other logins of a server stay with it when it gets another name.
pub(crate) fn server_renamed(tx: &Transaction<'_>, old_name: &str, new_name: &str) -> Result<()> {
    for login in all(tx)? {
        let Ok(Some((revision, mut p))) = stored(tx, &login) else { continue };
        if p.login.server.as_deref() != Some(old_name) { continue; }
        p.login.server = Some(new_name.to_owned());
        write(tx, &login, revision, &p)?;
    }
    Ok(())
}

/// Bring the preferences that are about to be saved in line with their template.
pub(crate) fn settle(tx: &Transaction<'_>, name: &str, new: &mut ProfilePreferences) -> Result<()> {
    if let Some(server) = new.login.server.clone() {
        let exists = tx.query_row("SELECT EXISTS(SELECT 1 FROM profiles WHERE name=?1 AND name<>?2)", params![server, name], |r| r.get::<_, bool>(0))?;
        if exists {
            let from = stored(tx, &server)?.map(|(_, p)| p).unwrap_or_default();
            // The logins of a server have no logins of their own.
            if from.login.server.is_some() { return Err(Error::InvalidData); }
            share(&from, new);
            return Ok(());
        }
    }
    let Some(template) = new.follow.template.clone() else { new.follow.groups.clear(); return Ok(()); };
    let source: Option<String> = tx.query_row("SELECT name FROM profiles WHERE id=?1 AND name<>?2", params![template, name], |r| r.get(0)).optional()?;
    // The template was deleted: what the host has now is its own.
    let Some(source) = source else { new.follow = FollowPreferences::default(); return Ok(()); };
    let from = stored(tx, &source)?.map(|(_, p)| p).unwrap_or_default();
    // One level is easy to understand, and there can be no circles.
    if from.follow.template.is_some() { return Err(Error::InvalidData); }
    let old = stored(tx, name)?.map(|(_, p)| p).unwrap_or_default();
    let followed = |g: SettingsGroup| old.follow.template.as_ref() == Some(&template) && old.follow.groups.contains(&g);
    // Changing a followed setting on the host itself makes the group its own.
    let own: Vec<_> = new.follow.groups.iter().copied().filter(|g| followed(*g) && !g.same(&from, new) && !g.same(&old, new)).collect();
    new.follow.groups.retain(|g| !own.contains(g));
    for group in new.follow.groups.clone() { group.copy(&from, new); }
    if new.follow.groups.is_empty() { new.follow = FollowPreferences::default(); }
    Ok(())
}

/// Write what the template now says into every host that follows it.
pub(crate) fn spread(tx: &Transaction<'_>, name: &str, from: &ProfilePreferences) -> Result<()> {
    let id: String = tx.query_row("SELECT id FROM profiles WHERE name=?1", [name], |r| r.get(0))?;
    let names: Vec<String> = tx.prepare("SELECT profile_name FROM profile_preferences WHERE profile_name<>?1")?
        .query_map([name], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
    for follower in names {
        // Broken settings of another host are not this one's problem.
        let Ok(Some((revision, old))) = stored(tx, &follower) else { continue };
        if old.follow.template.as_deref() != Some(&id) { continue; }
        // A template cannot itself follow.
        if from.follow.template.is_some() { return Err(Error::InvalidData); }
        let mut new = old.clone();
        for group in old.follow.groups.iter() { group.copy(from, &mut new); }
        if new == old { continue; }
        write(tx, &follower, revision, &new)?;
        share_out(tx, &follower, &new)?;
    }
    share_out(tx, name, from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Vault, Profile, AuthMethod};

    fn vault(names: &[&str]) -> (tempfile::TempDir, Vault) {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::create(&dir.path().join("v.db"), b"pw").unwrap();
        for name in names {
            vault.put_profile(&Profile {
                name: (*name).into(), host: format!("{name}.test"), port: 22, user: "u".into(), auth_method: AuthMethod::Password, secret_id: None,
                certificate: None, forwarding: Vec::new(), terminal: crate::TerminalPreferences { terminal_type: "xterm".into(), columns: 80, rows: 24 },
            }).unwrap();
        }
        (dir, vault)
    }

    fn change(vault: &mut Vault, name: &str, edit: impl FnOnce(&mut ProfilePreferences)) -> Result<u64> {
        let (revision, mut p) = vault.get_profile_preferences(name).unwrap();
        edit(&mut p);
        vault.save_profile_preferences(name, revision, &p)
    }

    #[test]
    fn the_logins_of_a_server_have_its_settings_and_keep_their_own_services() {
        let (_dir, mut v) = vault(&["box", "box (root)", "other"]);
        change(&mut v, "box (root)", |p| {
            p.login.server = Some("box".into());
            p.login.totp_secret = "own".into();
            p.add_service(crate::ServiceKind::Telnet);
            p.sftp.drive = "R:".into();
        }).unwrap();
        change(&mut v, "box", |p| {
            p.park.protected = true;
            p.notes = "careful".into();
            p.login.totp_secret = "first".into();
            p.add_service(crate::ServiceKind::Ftps);
            p.sftp.drive = "S:".into();
            p.services.ftp_bridge = true;
        }).unwrap();
        let root = v.get_profile_preferences("box (root)").unwrap().1;
        assert!(root.park.protected && root.notes == "careful" && !root.services.ftp_bridge);
        assert_eq!((root.login.totp_secret.as_str(), root.sftp.drive.as_str(), root.services()), ("own", "R:", vec![crate::ServiceKind::Telnet]));
        assert!(!v.get_profile_preferences("other").unwrap().1.park.protected);
        // It cannot be less protected than the server, and it goes with its new name.
        change(&mut v, "box (root)", |p| p.park.protected = false).unwrap();
        assert!(v.get_profile_preferences("box (root)").unwrap().1.park.protected);
        let record = v.get_profile_record("box").unwrap();
        let renamed = Profile { name: "crate".into(), ..record.profile };
        v.save_profile_atomic(Some("box"), Some(record.revision), &renamed, crate::ProfileCredentialChange::Keep).unwrap();
        assert_eq!(v.get_profile_preferences("box (root)").unwrap().1.login.server.as_deref(), Some("crate"));
        assert!(change(&mut v, "other", |p| p.login.server = Some("box (root)".into())).is_err());
    }

    #[test]
    fn a_change_in_the_template_reaches_those_who_follow_it() {
        let (_dir, mut v) = vault(&["base", "web", "db"]);
        let id = v.get_profile_record("base").unwrap().id;
        change(&mut v, "base", |p| { p.options.ipv6 = true; p.notes = "of base".into(); p.sftp.drive = "R:".into(); }).unwrap();
        change(&mut v, "web", |p| p.follow = FollowPreferences { template: Some(id.clone()), groups: vec![SettingsGroup::Connection, SettingsGroup::Files] }).unwrap();
        let read = |v: &Vault, name: &str| v.get_profile_preferences(name).unwrap().1;
        assert!(read(&v, "web").options.ipv6, "taken over at once");
        change(&mut v, "base", |p| { p.options.reconnect = true; p.sftp.pipeline_kb = 64; p.ssh.kex = vec!["x".into()]; }).unwrap();
        let web = read(&v, "web");
        assert!(web.options.reconnect && web.sftp.pipeline_kb == 64);
        assert!(web.notes.is_empty() && web.sftp.drive == "Auto" && web.ssh.kex != ["x"], "nothing else comes along");
        assert!(!read(&v, "db").options.reconnect);
        // Its own change makes the group its own; the other one goes on.
        change(&mut v, "web", |p| p.options.reconnect = false).unwrap();
        change(&mut v, "base", |p| { p.options.ipv6 = false; p.sftp.pipeline_kb = 128; }).unwrap();
        let web = read(&v, "web");
        assert_eq!((web.options.reconnect, web.options.ipv6, web.sftp.pipeline_kb), (false, true, 128));
        assert_eq!(web.follow.groups, [SettingsGroup::Files]);
        // No chains and no circles.
        let web_id = v.get_profile_record("web").unwrap().id;
        assert!(change(&mut v, "db", |p| p.follow = FollowPreferences { template: Some(web_id), groups: vec![SettingsGroup::Safety] }).is_err());
        let db = v.get_profile_record("db").unwrap().id;
        assert!(change(&mut v, "base", |p| p.follow = FollowPreferences { template: Some(db), groups: vec![SettingsGroup::Safety] }).is_err());
        // The values stay when the template goes.
        v.delete_profile("base").unwrap();
        change(&mut v, "web", |p| p.notes = "x".into()).unwrap();
        let web = read(&v, "web");
        assert!(web.follow == FollowPreferences::default() && web.sftp.pipeline_kb == 128);
    }
}

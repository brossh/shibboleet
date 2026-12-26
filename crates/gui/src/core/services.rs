//! What the server of a profile offers besides SSH: how it is saved, and how it is opened.

use vault_core::{FileServicePreferences, Profile, ProfilePreferences, SavedServer, ServiceKind};
use zeroize::Zeroizing;

use super::saved_servers::{saved_server_key, ServerLine};
use super::*;
use crate::remote_fs::Place;

/// The number of the files of a profile among the saved servers.
const FILES: &str = "profile:";

/// `host` or `host:port` as an address, also for a bare IPv6 address.
fn bracketed(host: &str) -> String {
    let host = host.trim();
    if host.parse::<std::net::Ipv6Addr>().is_ok() { format!("[{host}]") } else { host.to_owned() }
}

/// The address of a service; the server of the profile if nothing else is set.
pub(super) fn or_host(address: &str, host: &str) -> String { bracketed(if address.trim().is_empty() { host } else { address }) }

/// Seen from the server "this computer" is the server itself. That is what the untouched
/// settings of older profiles say, and it makes sense through SSH only.
pub fn rdp_through_ssh(rdp: &vault_core::RdpPreferences) -> bool { rdp.through_ssh || rdp.computer.trim() == "127.0.0.1" }
pub fn vnc_through_ssh(vnc: &vault_core::VncPreferences) -> bool { vnc.through_ssh || vnc.computer.trim() == "127.0.0.1:5900" }

fn webdav_url(address: &str, host: &str) -> String {
    let address = address.trim();
    if address.contains("://") { address.to_owned() }
    else if address.is_empty() || address.starts_with('/') { format!("https://{}/{}", bracketed(host), address.trim_start_matches('/')) }
    else { format!("https://{address}") }
}

/// The computer and the port of WinRM.
fn winrm_endpoint(winrm: &vault_core::WinrmPreferences, host: &str) -> Result<(String, u16), String> {
    let address = or_host(&winrm.computer, host);
    let (computer, port) = match address.rsplit_once(':').filter(|(computer, _)| !computer.contains(':') || computer.ends_with(']')) {
        Some((computer, port)) => (computer.to_owned(), port.parse().ok().filter(|port| *port != 0).ok_or("the port must be a number from 1 to 65535")?),
        None => (address, if winrm.https { 5986 } else { 5985 }),
    };
    if computer.is_empty() || computer.contains(|c: char| c.is_whitespace() || matches!(c, '/' | '@')) { return Err("the address must be a host or host:port".into()); }
    Ok((computer, port))
}

/// Where the files of this service are.
fn files_url(kind: ServiceKind, preferences: &ProfilePreferences, host: &str) -> Option<String> {
    Some(match kind {
        ServiceKind::Ftps => {
            let address = preferences.ftps.address.trim();
            format!("ftps://{}", or_host(address.strip_prefix("ftps://").unwrap_or(address).trim_end_matches('/'), host))
        }
        ServiceKind::Webdav => webdav_url(&preferences.webdav.address, host),
        ServiceKind::Smb => {
            let share = preferences.smb.share.trim().trim_matches('/');
            if share.is_empty() { return None; }
            format!("smb://{}/{share}", or_host(&preferences.smb.computer, host))
        }
        _ => return None,
    })
}

/// In words, where this service is.
pub fn service_address(kind: ServiceKind, preferences: &ProfilePreferences, host: &str) -> String {
    let through = |address: &str, ssh: bool| if ssh {
        format!("{} through SSH", if matches!(address.trim(), "" | "127.0.0.1" | "127.0.0.1:5900") { "this server" } else { address.trim() })
    } else { or_host(address, host) };
    match kind {
        ServiceKind::Rdp => through(&preferences.rdp.computer, rdp_through_ssh(&preferences.rdp)),
        ServiceKind::Vnc => through(&preferences.vnc.computer, vnc_through_ssh(&preferences.vnc)),
        ServiceKind::Winrm => or_host(&preferences.winrm.computer, host),
        ServiceKind::Telnet => or_host(&preferences.telnet.computer, host),
        ServiceKind::Serial if preferences.serial.path.trim().is_empty() => "port chosen when opening".into(),
        ServiceKind::Serial => format!("{} · {}", preferences.serial.path.trim(), preferences.serial.config.trim()),
        ServiceKind::Smb if preferences.smb.share.trim().is_empty() => format!("{} · all shares", or_host(&preferences.smb.computer, host)),
        ServiceKind::Ftps | ServiceKind::Webdav | ServiceKind::Smb => crate::remote_dialog::host_first(&files_url(kind, preferences, host).unwrap_or_default()),
    }
}

/// Whether an address can be used at all. Empty is the server of the profile.
pub fn check_service(kind: ServiceKind, preferences: &ProfilePreferences, host: &str) -> Result<(), String> {
    let checked = match kind {
        ServiceKind::Rdp => parse_rdp_endpoint(&or_host(&preferences.rdp.computer, host)).map(drop),
        ServiceKind::Vnc => parse_vnc_endpoint(&or_host(&preferences.vnc.computer, host)).map(drop),
        ServiceKind::Winrm => winrm_endpoint(&preferences.winrm, host).map(drop),
        ServiceKind::Telnet => parse_telnet_endpoint(&preferences.telnet.computer, host).map(drop),
        ServiceKind::Serial => Ok(()),
        ServiceKind::Ftps | ServiceKind::Webdav | ServiceKind::Smb => match files_url(kind, preferences, host) {
            Some(url) => Place::new(&SavedServer { url, ..Default::default() }, 1).map(drop),
            None => Ok(()),
        },
    };
    checked.map_err(|error| format!("{}: {error}", kind.label()))
}

/// The user name of a service, if it takes one.
pub fn service_user<'a>(kind: ServiceKind, preferences: &'a ProfilePreferences, user: &'a str) -> Option<&'a str> {
    let pick = |same: bool, own: &'a str| if same || own.trim().is_empty() { user.trim() } else { own.trim() };
    // Of FTPS and WebDAV an own login without a name is one without a name.
    let files = |f: &'a FileServicePreferences| if f.use_profile_auth { user.trim() } else { f.username.trim() };
    Some(match kind {
        ServiceKind::Rdp => pick(preferences.rdp.use_profile_auth, &preferences.rdp.username),
        ServiceKind::Winrm => pick(preferences.winrm.use_profile_auth, &preferences.winrm.username),
        ServiceKind::Smb => pick(preferences.smb.use_profile_auth, &preferences.smb.username),
        ServiceKind::Ftps => files(&preferences.ftps),
        ServiceKind::Webdav => files(&preferences.webdav),
        ServiceKind::Vnc | ServiceKind::Telnet | ServiceKind::Serial => return None,
    })
}

impl Core {
    /// Whether one logs in to the server of this profile over SSH.
    pub fn uses_ssh(&self, name: &str) -> bool {
        let Ok(profile) = self.profile(name) else { return false };
        self.get_profile_preferences(name).map_or(!profile.user.trim().is_empty(), |(_, p)| p.uses_ssh(&profile.user))
    }

    #[cfg(test)]
    pub fn password_for_test(&self, name: &str) -> Option<String> {
        self.with_vault(|v| v.get_secret(&password_secret_id(name)).map_err(vault_error)).ok().map(|secret| String::from_utf8_lossy(&secret.payload.0).into_owned())
    }

    /// The other logins, each with the name of its server.
    pub fn logins(&self) -> std::collections::BTreeMap<String, String> {
        self.with_vault(|v| {
            let names: std::collections::BTreeSet<_> = v.list_profile_records().map_err(vault_error)?.into_iter().map(|record| record.profile.name).collect();
            Ok(names.iter().filter_map(|name| {
                let server = v.get_profile_preferences(name).ok()?.1.login.server?;
                (server != *name && names.contains(&server)).then(|| (name.clone(), server))
            }).collect())
        }).unwrap_or_default()
    }

    /// The other logins of this server.
    pub fn logins_of(&self, server: &str) -> Vec<String> { self.logins().into_iter().filter(|(_, of)| of == server).map(|(login, _)| login).collect() }

    /// The profile whose SSH connection leads to the services of this one.
    pub(super) fn ssh_of(&self, name: &str) -> String {
        if self.uses_ssh(name) { return name.to_owned(); }
        let server = self.logins().remove(name).unwrap_or_else(|| name.to_owned());
        if self.uses_ssh(&server) { return server; }
        self.logins_of(&server).into_iter().find(|login| self.uses_ssh(login)).unwrap_or(server)
    }

    /// The services of this profile whose own password is saved.
    pub fn service_passwords(&self, name: &str) -> Vec<ServiceKind> {
        self.with_vault(|v| {
            let record = v.get_profile_record(name).map_err(vault_error)?;
            Ok(ServiceKind::ALL.into_iter().filter(|kind| kind.secret_id(&record.id).is_some_and(|id| v.get_secret(&id).is_ok())).collect())
        }).unwrap_or_default()
    }

    /// Save the own password of a service. An empty one is removed.
    pub fn set_service_password(&self, name: &str, kind: ServiceKind, password: &str) -> Result<(), String> {
        self.with_vault(|v| {
            let record = v.get_profile_record(name).map_err(vault_error)?;
            let Some(id) = kind.secret_id(&record.id) else { return Ok(()) };
            if password.is_empty() { v.delete_secret(&id).map(drop) } else { v.put_secret(&id, &format!("{} password for {name}", kind.label()), password.as_bytes()) }.map_err(vault_error)
        })
    }

    pub(super) fn forget_service_passwords(&self, record_id: &str) {
        for id in ServiceKind::ALL.into_iter().filter_map(|kind| kind.secret_id(record_id)) {
            if let Err(error) = self.with_vault(|v| v.delete_secret(&id).map_err(vault_error)) { log::warn!("a password of a deleted profile stays in the vault: {error}"); }
        }
    }

    fn files_password(&self, name: &str, kind: ServiceKind, files: &FileServicePreferences) -> Zeroizing<String> {
        self.login_password(name, kind, files.use_profile_auth, files.remember_login)
    }

    fn login_password(&self, name: &str, kind: ServiceKind, same: bool, saved: bool) -> Zeroizing<String> {
        let id = if same { Some(password_secret_id(name)) }
            else if saved { self.with_vault(|v| v.get_profile_record(name).map_err(vault_error)).ok().and_then(|record| kind.secret_id(&record.id)) }
            else { None };
        id.and_then(|id| self.with_vault(|v| v.get_secret(&id).map_err(vault_error)).ok())
            .map(|secret| Zeroizing::new(String::from_utf8_lossy(&secret.payload.0).into_owned())).unwrap_or_default()
    }

    /// Where PowerShell of a profile is, and who logs in there.
    pub fn winrm_target(&self, name: &str) -> Result<crate::winrm_view::WinrmTarget, String> {
        let profile = self.profile(name)?;
        let (_, preferences) = self.get_profile_preferences(name)?;
        let winrm = &preferences.winrm;
        let (host, port) = winrm_endpoint(winrm, &profile.host)?;
        Ok(crate::winrm_view::WinrmTarget {
            profile: name.to_owned(), host, port, https: winrm.https, certificate: winrm.certificate.clone(),
            user: service_user(ServiceKind::Winrm, &preferences, &profile.user).unwrap_or_default().to_owned(),
            password: self.login_password(name, ServiceKind::Winrm, winrm.use_profile_auth, winrm.remember_login),
        })
    }

    /// The files of a profile over FTPS, WebDAV or SMB. `None`: a share is to be chosen first.
    pub fn service_place(&self, name: &str, kind: ServiceKind) -> Result<Option<Place>, String> {
        let record = self.with_vault(|v| v.get_profile_record(name).map_err(vault_error))?;
        let (_, preferences) = self.get_profile_preferences(name)?;
        let Some(url) = files_url(kind, &preferences, &record.profile.host) else { return Ok(None) };
        let password = match kind {
            ServiceKind::Ftps => self.files_password(name, kind, &preferences.ftps),
            ServiceKind::Webdav => self.files_password(name, kind, &preferences.webdav),
            _ => self.smb_credentials(name)?.1,
        };
        let server = SavedServer {
            id: format!("{FILES}{}:{}", record.id, kind.label()), name: format!("{name} · {}", kind.label()), url,
            username: service_user(kind, &preferences, &record.profile.user).unwrap_or_default().to_owned(),
            password, workgroup: preferences.smb.workgroup.trim().to_owned(), ..Default::default()
        };
        Place::new(&server, self.transfers().ftp_connections()).map(Some)
    }

    /// The profile and the service that a saved number stands for.
    pub fn service_of(&self, saved: &str) -> Option<(String, ServiceKind)> {
        let (record_id, label) = saved.strip_prefix(FILES)?.rsplit_once(':')?;
        let kind = ServiceKind::ALL.into_iter().find(|kind| kind.label() == label)?;
        let records = self.with_vault(|v| v.list_profile_records().map_err(vault_error)).ok()?;
        records.into_iter().find(|record| record.id == record_id).map(|record| (record.profile.name, kind))
    }

    /// The files of all profiles that can be reached without SSH.
    pub fn file_services(&self) -> Result<Vec<ServerLine>, String> {
        self.with_vault(|v| {
            let mut lines = Vec::new();
            for record in v.list_profile_records().map_err(vault_error)? {
                let Profile { name, host, user, .. } = &record.profile;
                let (_, preferences) = v.get_profile_preferences(name).map_err(vault_error)?;
                for kind in preferences.services() {
                    let Some(url) = files_url(kind, &preferences, host) else { continue };
                    let address = crate::remote_dialog::host_first(&url);
                    let user = service_user(kind, &preferences, user).unwrap_or_default();
                    lines.push(ServerLine {
                        id: format!("{FILES}{}:{}", record.id, kind.label()), name: format!("{name} · {}", kind.label()),
                        account: if user.is_empty() { address } else { format!("{user}@{address}") },
                    });
                }
            }
            Ok(lines)
        })
    }

    /// The transfers of the files of this profile go with its new name.
    pub fn rename_file_services(&self, old: &str, new: &str) {
        for kind in [ServiceKind::Ftps, ServiceKind::Webdav, ServiceKind::Smb] {
            let key = |name: &str| saved_server_key(&format!("{name} · {}", kind.label()));
            self.transfers().rename_server(&key(old), &key(new));
        }
    }

    /// The tunnel of a desktop stays when its window is closed. It must not keep the person from
    /// opening the desktop once more.
    async fn close_tunnel_of(&self, name: &str, kind: ServiceKind, preferences: &ProfilePreferences) {
        let (prefix, computer) = match kind {
            ServiceKind::Rdp => ("rdp-", preferences.rdp.computer.trim()),
            ServiceKind::Vnc => ("vnc-", preferences.vnc.computer.trim()),
            _ => return,
        };
        let Some(live) = self.live_for(&self.ssh_of(name)) else { return };
        let ids: Vec<_> = lock(&live.desktop).iter()
            .filter(|d| d.owner == name && d.id.starts_with(prefix) && d.computer == computer && d.client.is_none() && d.native.is_none() && d.vnc.is_none())
            .map(|d| d.id.clone()).collect();
        for id in ids { let _ = self.close_remote_desktop(&id).await; }
    }

    /// Open a service that is not a folder of files.
    pub async fn open_service(&self, name: &str, kind: ServiceKind) -> Result<(), String> {
        let (_, preferences) = self.get_profile_preferences(name)?;
        self.close_tunnel_of(name, kind, &preferences).await;
        match kind {
            ServiceKind::Rdp if rdp_through_ssh(&preferences.rdp) => self.info(self.remote_desktop_native(name, None).await?),
            ServiceKind::Vnc if vnc_through_ssh(&preferences.vnc) => self.info(self.vnc_native(name).await?),
            ServiceKind::Rdp => self.open_rdp(name).await?,
            ServiceKind::Vnc => self.open_vnc(name).await?,
            ServiceKind::Winrm => self.open_profile_window(name, WindowKind::Winrm).await?,
            ServiceKind::Telnet => self.open_profile_window(name, WindowKind::Telnet).await?,
            ServiceKind::Serial => self.open_profile_window(name, WindowKind::Serial).await?,
            ServiceKind::Smb => self.open_profile_window(name, WindowKind::Smb).await?,
            ServiceKind::Ftps | ServiceKind::Webdav => return Err(format!("{} is opened as a file window", kind.label())),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, user: &str) -> Profile {
        Profile {
            certificate: None, name: name.into(), host: "nas.home".into(), port: 22, user: user.into(), auth_method: vault_core::AuthMethod::Password,
            secret_id: None, forwarding: Vec::new(), terminal: Default::default(),
        }
    }

    #[test]
    fn addresses_are_those_of_the_server_unless_set() {
        let mut p = ProfilePreferences::default();
        assert_eq!(files_url(ServiceKind::Ftps, &p, "nas.home").unwrap(), "ftps://nas.home");
        assert_eq!(files_url(ServiceKind::Ftps, &p, "fd00::7").unwrap(), "ftps://[fd00::7]");
        assert_eq!(files_url(ServiceKind::Webdav, &p, "nas.home").unwrap(), "https://nas.home/");
        assert_eq!(files_url(ServiceKind::Smb, &p, "nas.home"), None);
        p.ftps.address = "ftps://files.home:2121/".into();
        p.webdav.address = "/dav/anna".into();
        p.smb.share = "/media/".into();
        assert_eq!(files_url(ServiceKind::Ftps, &p, "nas.home").unwrap(), "ftps://files.home:2121");
        assert_eq!(files_url(ServiceKind::Webdav, &p, "nas.home").unwrap(), "https://nas.home/dav/anna");
        assert_eq!(files_url(ServiceKind::Smb, &p, "nas.home").unwrap(), "smb://nas.home/media");
        p.webdav.address = "http://dav.home:8080/a".into();
        assert_eq!(files_url(ServiceKind::Webdav, &p, "nas.home").unwrap(), "http://dav.home:8080/a");
        // Older profiles say "this computer", which means the server and goes through SSH.
        assert!(rdp_through_ssh(&p.rdp) && vnc_through_ssh(&p.vnc));
        p.rdp.computer.clear();
        assert!(!rdp_through_ssh(&p.rdp));
        for kind in ServiceKind::ALL { assert_eq!(check_service(kind, &p, "nas.home"), Ok(()), "{kind:?}"); }
        p.ftps.address = "two words".into();
        assert!(check_service(ServiceKind::Ftps, &p, "nas.home").is_err());
    }

    #[test]
    fn services_of_a_profile_survive_a_restart_and_a_rename_and_go_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let start = || {
            let core = Core::new(Paths::under(dir.path()), rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
            core.unlock(b"correct horse").unwrap();
            core
        };
        let core = start();
        core.save_profile(server("nas", "anna"), Some("ssh-word"), None).unwrap();
        let (revision, mut p) = core.get_profile_preferences("nas").unwrap();
        p.add_service(ServiceKind::Ftps);
        p.webdav = FileServicePreferences { address: "/dav".into(), use_profile_auth: false, username: "web".into(), remember_login: true };
        p.vnc.computer.clear();
        core.save_profile_preferences("nas", revision, &p).unwrap();
        core.set_service_password("nas", ServiceKind::Webdav, "dav-word").unwrap();
        core.set_vnc_password("nas", "vnc-word").unwrap();
        core.set_smb_password("nas", "smb-word").unwrap();
        let record = core.with_vault(|v| v.get_profile_record("nas").map_err(vault_error)).unwrap();
        drop(core);

        let core = start();
        let login = |place: &Place| match &place.backend {
            crate::remote_fs::Backend::Ftps { host, port, username, password, .. } => (format!("{host}:{port}"), username.clone(), password.clone()),
            crate::remote_fs::Backend::Webdav { url, username, password } => (url.clone(), username.clone(), password.clone()),
            _ => unreachable!(),
        };
        let ftps = core.service_place("nas", ServiceKind::Ftps).unwrap().unwrap();
        assert_eq!(login(&ftps), ("nas.home:21".into(), "anna".into(), "ssh-word".into()));
        let webdav = core.service_place("nas", ServiceKind::Webdav).unwrap().unwrap();
        assert_eq!(login(&webdav), ("https://nas.home/dav".into(), "web".into(), "dav-word".into()));
        // A panel finds it again by its number, and its copies by its key.
        let id = webdav.saved.clone().unwrap();
        assert_eq!(core.saved_place(&id).unwrap().title, "nas · WebDAV");
        assert_eq!(core.file_services().unwrap().into_iter().map(|s| (s.name, s.account)).collect::<Vec<_>>(),
            [("nas · FTPS".to_owned(), "anna@nas.home".to_owned()), ("nas · WebDAV".to_owned(), "web@nas.home/dav".to_owned())]);
        assert_eq!(crate::core::sudo::server_title(&webdav.key().unwrap()), "nas · WebDAV");

        core.save_profile(server("box", "anna"), None, Some("nas")).unwrap();
        assert_eq!(core.service_of(&id), Some(("box".into(), ServiceKind::Webdav)));
        assert_eq!(login(&core.saved_place(&id).unwrap()).2, "dav-word");

        // Nothing of it stays in the vault.
        assert_eq!(core.service_passwords("box"), [ServiceKind::Vnc, ServiceKind::Webdav, ServiceKind::Smb]);
        core.delete_profile("box").unwrap();
        for kind in ServiceKind::ALL.into_iter().filter_map(|kind| kind.secret_id(&record.id)) {
            assert!(core.with_vault(|v| v.get_secret(&kind).map_err(vault_error)).is_err(), "{kind}");
        }
        assert!(core.saved_place(&id).is_err());
        drop(core);
        let mut bytes = Vec::new();
        for file in std::fs::read_dir(dir.path()).unwrap().flatten().filter(|f| f.path().is_file()) { bytes.extend(std::fs::read(file.path()).unwrap_or_default()); }
        for word in ["dav-word", "vnc-word", "ssh-word"] { assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()), "{word}"); }
    }

    #[test]
    fn a_server_without_ssh_is_saved_but_ssh_asks_for_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let core = Core::new(Paths::under(dir.path()), rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
        core.unlock(b"correct horse").unwrap();
        core.save_profile(server("windows", ""), None, None).unwrap();
        assert!(rt.block_on(core.login("windows", None)).err().unwrap().contains("no user name for SSH"));
    }
}

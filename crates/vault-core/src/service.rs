//! What a server offers besides SSH: remote desktops, files, consoles. All of it belongs to the
//! profile of the server; the passwords are secrets of their own.

use serde::{Deserialize, Serialize};

use crate::ProfilePreferences;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind { Rdp, Vnc, Ftps, Webdav, Smb, Winrm, Telnet, Serial }

impl ServiceKind {
    pub const ALL: [Self; 8] = [Self::Rdp, Self::Vnc, Self::Ftps, Self::Webdav, Self::Smb, Self::Winrm, Self::Telnet, Self::Serial];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Ftps => "FTPS",
            Self::Webdav => "WebDAV",
            Self::Smb => "SMB",
            Self::Winrm => "WinRM",
            Self::Telnet => "Telnet",
            Self::Serial => "Serial",
        }
    }

    /// How its password is filed in the vault, before the id of the profile.
    pub fn secret_prefix(self) -> Option<&'static str> {
        match self {
            Self::Rdp => Some("rdp-password:"),
            Self::Vnc => Some("vnc-password:"),
            Self::Ftps => Some("ftps-password:"),
            Self::Webdav => Some("webdav-password:"),
            Self::Smb => Some("smb-password:"),
            Self::Winrm => Some("winrm-password:"),
            Self::Telnet | Self::Serial => None,
        }
    }

    pub fn secret_id(self, record_id: &str) -> Option<String> { self.secret_prefix().map(|prefix| format!("{prefix}{record_id}")) }
}

/// FTPS or WebDAV on the server of a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct FileServicePreferences {
    /// Empty for the server of the profile. FTPS: host or host:port. WebDAV: a URL or a path.
    pub address: String,
    pub use_profile_auth: bool,
    pub username: String,
    pub remember_login: bool,
}

impl Default for FileServicePreferences {
    fn default() -> Self { Self { address: String::new(), use_profile_auth: true, username: String::new(), remember_login: false } }
}

/// PowerShell on a Windows computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct WinrmPreferences {
    /// Empty for the server of the profile.
    pub computer: String,
    /// With a certificate, on port 5986. Without it 5985.
    pub https: bool,
    /// The SHA-256 of a certificate that nobody has signed but the person accepted.
    pub certificate: String,
    pub use_profile_auth: bool,
    pub username: String,
    pub remember_login: bool,
}

impl Default for WinrmPreferences {
    fn default() -> Self { Self { computer: String::new(), https: true, certificate: String::new(), use_profile_auth: true, username: String::new(), remember_login: false } }
}

pub(crate) fn is_default<T: Default + PartialEq>(value: &T) -> bool { *value == T::default() }

impl ProfilePreferences {
    /// The person has set it up, or added it as it is.
    pub fn has_service(&self, kind: ServiceKind) -> bool {
        self.added_services.contains(&kind) || match kind {
            ServiceKind::Rdp => !is_default(&self.rdp),
            ServiceKind::Vnc => !is_default(&self.vnc),
            ServiceKind::Ftps => !is_default(&self.ftps),
            ServiceKind::Webdav => !is_default(&self.webdav),
            ServiceKind::Smb => !is_default(&self.smb),
            ServiceKind::Winrm => !is_default(&self.winrm),
            ServiceKind::Telnet => !is_default(&self.telnet),
            ServiceKind::Serial => !is_default(&self.serial),
        }
    }

    /// SSH needs a user name, and the person can say that the server has none.
    pub fn uses_ssh(&self, user: &str) -> bool { !self.login.without_ssh && !user.trim().is_empty() }

    pub fn services(&self) -> Vec<ServiceKind> { ServiceKind::ALL.into_iter().filter(|kind| self.has_service(*kind)).collect() }

    pub fn add_service(&mut self, kind: ServiceKind) {
        if !self.added_services.contains(&kind) {
            self.added_services.push(kind);
            self.added_services.sort();
        }
    }

    pub fn remove_service(&mut self, kind: ServiceKind) { self.take_service(kind, &Self::default()); }

    /// Make this service the same as in `from`.
    pub fn take_service(&mut self, kind: ServiceKind, from: &Self) {
        match kind {
            ServiceKind::Rdp => self.rdp = from.rdp.clone(),
            ServiceKind::Vnc => self.vnc = from.vnc.clone(),
            ServiceKind::Ftps => self.ftps = from.ftps.clone(),
            ServiceKind::Webdav => self.webdav = from.webdav.clone(),
            ServiceKind::Smb => self.smb = from.smb.clone(),
            ServiceKind::Winrm => self.winrm = from.winrm.clone(),
            ServiceKind::Telnet => self.telnet = from.telnet.clone(),
            ServiceKind::Serial => self.serial = from.serial.clone(),
        }
        self.added_services.retain(|added| *added != kind);
        if from.added_services.contains(&kind) { self.add_service(kind); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_are_added_taken_over_and_removed() {
        let mut one = ProfilePreferences::default();
        assert!(one.services().is_empty());
        // As it is: Telnet on the server itself needs no setting at all.
        one.add_service(ServiceKind::Telnet);
        one.add_service(ServiceKind::Telnet);
        one.ftps.address = "files.home:2121".into();
        assert_eq!(one.services(), [ServiceKind::Ftps, ServiceKind::Telnet]);
        let mut other = ProfilePreferences::default();
        for kind in one.services() { other.take_service(kind, &one); }
        assert_eq!(other, one);
        for kind in one.services() { one.remove_service(kind); }
        assert_eq!(one, ProfilePreferences::default());
    }

    #[test]
    fn settings_of_an_older_version_are_read_and_stay_as_they_were() {
        let old = r#"{"vnc":{"computer":"kvm:5901","use_profile_auth":false,"username":"","remember_login":true,"width":null,"height":null}}"#;
        let read: ProfilePreferences = serde_json::from_str(old).unwrap();
        assert_eq!(read.services(), [ServiceKind::Vnc]);
        assert!(!read.vnc.through_ssh);
        let written = serde_json::to_string(&read).unwrap();
        for new in ["through_ssh", "ftps", "webdav", "winrm", "added_services"] { assert!(!written.contains(new), "{new}: {written}"); }
    }
}

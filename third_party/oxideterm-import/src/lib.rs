// Part of the BroSSH port of OxideTerm's connection import, revision d498aa6e46.
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Written for BroSSH, 2026-12-23: the public face of the code in `connection_import`.

//! Reads the servers that other programs have saved. Nothing is written, nothing is sent.
//!
//! The parsers come from OxideTerm. PuTTY, WinSCP and OpenSSH are not here, BroSSH reads
//! those itself.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use zeroize::Zeroizing;

mod connection_import;
mod secret;

use connection_import::{ImportedConnectionDraft, ImportedConnectionProtocol, parse_import_path};
use secret::SecretString;

/// A program whose saved servers can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    SecureCrt,
    Xshell,
    Termius,
    MobaXterm,
    WindTerm,
    Electerm,
    FinalShell,
    XTerminal,
    Tabby,
    RemoteDesktopManager,
    RoyalTs,
    MRemoteNg,
    SuperPutty,
    FileZilla,
    Cyberduck,
    Zoc,
    Csv,
}

impl Source {
    pub const ALL: [Source; 17] = [
        Self::SecureCrt,
        Self::Xshell,
        Self::Termius,
        Self::MobaXterm,
        Self::WindTerm,
        Self::Electerm,
        Self::FinalShell,
        Self::XTerminal,
        Self::Tabby,
        Self::RemoteDesktopManager,
        Self::RoyalTs,
        Self::MRemoteNg,
        Self::SuperPutty,
        Self::FileZilla,
        Self::Cyberduck,
        Self::Zoc,
        Self::Csv,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SecureCrt => "SecureCRT",
            Self::Xshell => "Xshell",
            Self::Termius => "Termius",
            Self::MobaXterm => "MobaXterm",
            Self::WindTerm => "WindTerm",
            Self::Electerm => "Electerm",
            Self::FinalShell => "FinalShell",
            Self::XTerminal => "XTerminal",
            Self::Tabby => "Tabby",
            Self::RemoteDesktopManager => "Remote Desktop Manager",
            Self::RoyalTs => "Royal TS",
            Self::MRemoteNg => "mRemoteNG",
            Self::SuperPutty => "SuperPuTTY",
            Self::FileZilla => "FileZilla",
            Self::Cyberduck => "Cyberduck",
            Self::Zoc => "ZOC",
            Self::Csv => "CSV",
        }
    }

    /// Usual extensions for a file dialog, in lower case without the dot. Only a hint: `read`
    /// goes by the content. Empty when the program is read from a folder.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::SecureCrt => &["ini", "xml"],
            Self::Xshell => &["xsh", "xrdp", "xts"],
            Self::MobaXterm => &["mxtsessions", "mobaconf", "ini"],
            Self::WindTerm => &["sessions", "json"],
            Self::Termius | Self::Electerm | Self::RemoteDesktopManager | Self::RoyalTs => {
                &["json"]
            }
            Self::FinalShell => &[],
            Self::XTerminal => &["txt"],
            Self::Tabby => &["yaml", "yml", "json"],
            Self::MRemoteNg | Self::SuperPutty | Self::FileZilla => &["xml"],
            Self::Cyberduck => &["duck"],
            Self::Zoc => &["ini", "txt"],
            Self::Csv => &["csv"],
        }
    }

    /// Whether `read` also takes a folder of session files. FinalShell takes nothing else.
    pub fn accepts_folder(self) -> bool {
        matches!(
            self,
            Self::SecureCrt | Self::Xshell | Self::FinalShell | Self::SuperPutty | Self::Cyberduck
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    /// SSH, and SFTP which runs over it.
    Ssh,
    Telnet,
    Rdp,
    Vnc,
    /// FTP and FTPS.
    Other,
}

/// One saved server. The debug output never shows the password.
#[derive(Clone, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    /// Folders are separated by `/`.
    pub group: Option<String>,
    pub host: String,
    pub port: u16,
    /// For RDP with a domain: `DOMAIN\user`.
    pub user: Option<String>,
    pub protocol: Protocol,
    pub password: Option<Zeroizing<String>>,
    /// The program has saved a password that this crate cannot read.
    pub password_unreadable: bool,
    /// As written in the file; it may not exist on this computer.
    pub key_file: Option<PathBuf>,
    /// User, host and port of the jump host. With several in a row it is the last one.
    pub jump: Option<(Option<String>, String, u16)>,
    pub note: Option<String>,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("name", &self.name)
            .field("group", &self.group)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("protocol", &self.protocol)
            .field("password", &self.password.as_ref().map(|_| "[redacted]"))
            .field("password_unreadable", &self.password_unreadable)
            .field("key_file", &self.key_file)
            .field("jump", &self.jump)
            .field("note", &self.note)
            .finish()
    }
}

/// The texts are fixed, so they cannot carry anything out of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("The file or folder could not be read.")]
    Unreadable,
    #[error("The file is too large.")]
    TooLarge,
    #[error("Choose a file, not a folder.")]
    NeedsFile,
    #[error("Choose a folder, not a file.")]
    NeedsFolder,
    #[error("{0}")]
    Invalid(&'static str),
    #[error("No saved servers were found.")]
    Empty,
}

/// Reads all servers from one file, or from a folder where `Source::accepts_folder` says so.
/// Broken entries are left out.
pub fn read(source: Source, path: &Path) -> Result<Vec<Server>, Error> {
    read_with(source, path, None)
}

/// Like `read`, for MobaXterm passwords behind a master password. With a wrong one the
/// servers come with `password_unreadable`. Other programs ignore it.
pub fn read_with_master_password(
    source: Source,
    path: &Path,
    master_password: &str,
) -> Result<Vec<Server>, Error> {
    read_with(source, path, Some(&SecretString::new(master_password)))
}

fn read_with(
    source: Source,
    path: &Path,
    master_password: Option<&SecretString>,
) -> Result<Vec<Server>, Error> {
    let servers = parse_import_path(source, path, master_password)?
        .into_iter()
        .filter(|draft| !draft.host.trim().is_empty() && draft.port > 0)
        .map(server)
        .collect::<Vec<_>>();
    if servers.is_empty() {
        return Err(Error::Empty);
    }
    Ok(servers)
}

fn server(draft: ImportedConnectionDraft) -> Server {
    let user = match (filled(draft.domain), filled(Some(draft.username))) {
        (Some(domain), Some(user)) => Some(format!("{domain}\\{user}")),
        (_, user) => user,
    };
    Server {
        name: draft.name,
        group: draft.group.and_then(|group| without_import_folder(&group)),
        host: draft.host,
        port: draft.port,
        user,
        protocol: match draft.protocol {
            ImportedConnectionProtocol::Ssh | ImportedConnectionProtocol::Sftp => Protocol::Ssh,
            ImportedConnectionProtocol::Telnet => Protocol::Telnet,
            ImportedConnectionProtocol::Rdp => Protocol::Rdp,
            ImportedConnectionProtocol::Vnc => Protocol::Vnc,
            ImportedConnectionProtocol::Ftp | ImportedConnectionProtocol::Ftps => Protocol::Other,
        },
        password: draft.password.map(SecretString::into_zeroizing),
        password_unreadable: draft.password_unreadable,
        key_file: draft.key_path.as_deref().and_then(key_file),
        jump: draft
            .proxy_chain
            .into_iter()
            .next_back()
            .map(|hop| (filled(Some(hop.username)), hop.host, hop.port)),
        note: filled(draft.note),
    }
}

fn filled(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

/// OxideTerm puts everything below a folder "Imported"; here the caller decides that.
fn without_import_folder(group: &str) -> Option<String> {
    if group == "Imported" {
        return None;
    }
    let group = group.strip_prefix("Imported/").unwrap_or(group);
    (!group.is_empty()).then(|| group.to_string())
}

/// Programs also write key text, `file://` addresses (Tabby), references to a vault, or a
/// marker behind the path (SecureCRT) here.
fn key_file(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let value = value.strip_suffix("::rawkey").unwrap_or(value);
    let value = match value.strip_prefix("file://") {
        // file:///C:/keys/id has one slash more than a Windows path.
        Some(path) if path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') => &path[1..],
        Some(path) => path,
        None => value,
    };
    let is_path = !value.is_empty()
        && !value.contains("://")
        && !value.contains("-----BEGIN")
        && !value.contains(['\r', '\n', '\0']);
    is_path.then(|| PathBuf::from(value))
}

/// Default places on Windows that exist, most recent version of a program last. A program can
/// be listed more than once. Programs that only offer an export are never listed.
pub fn find_installed() -> Vec<(Source, PathBuf)> {
    let folders = Folders {
        roaming: dirs::config_dir(),
        local: dirs::data_local_dir(),
        documents: dirs::document_dir(),
        home: dirs::home_dir(),
    };
    installed_in(&folders)
}

struct Folders {
    roaming: Option<PathBuf>,
    local: Option<PathBuf>,
    documents: Option<PathBuf>,
    home: Option<PathBuf>,
}

fn installed_in(folders: &Folders) -> Vec<(Source, PathBuf)> {
    let mut found = Vec::new();
    if let Some(roaming) = &folders.roaming {
        found.push((Source::SecureCrt, roaming.join("VanDyke/Config/Sessions")));
        found.push((Source::MobaXterm, roaming.join("MobaXterm/MobaXterm.ini")));
        found.push((Source::Tabby, roaming.join("tabby/config.yaml")));
        found.push((Source::MRemoteNg, roaming.join("mRemoteNG/confCons.xml")));
        found.push((Source::FileZilla, roaming.join("FileZilla/sitemanager.xml")));
        found.push((Source::Cyberduck, roaming.join("Cyberduck/Bookmarks")));
    }
    if let Some(local) = &folders.local {
        found.push((Source::FinalShell, local.join("finalshell/conn")));
    }
    if let Some(documents) = &folders.documents {
        // Version 5 has no folder for the version.
        found.push((Source::Xshell, documents.join("NetSarang/Xshell/Sessions")));
        for version in subfolders(&documents.join("NetSarang Computer")) {
            found.push((Source::Xshell, version.join("Xshell/Sessions")));
        }
        found.push((Source::MobaXterm, documents.join("MobaXterm/MobaXterm.ini")));
        found.push((
            Source::SuperPutty,
            documents.join("SuperPuTTY/Sessions.XML"),
        ));
    }
    if let Some(home) = &folders.home {
        for profile in subfolders(&home.join(".wind/profiles")) {
            found.push((Source::WindTerm, profile.join("terminal/user.sessions")));
        }
    }
    found.retain(|(source, path)| {
        if path.extension().is_some() {
            path.is_file()
        } else {
            source.accepts_folder() && path.is_dir()
        }
    });
    // A stable sort in the order of `Source::ALL`.
    found.sort_by_key(|(source, _)| *source);
    // Back to one kind of separator.
    found
        .into_iter()
        .map(|(source, path)| (source, path.components().collect()))
        .collect()
}

fn subfolders(folder: &Path) -> Vec<PathBuf> {
    let mut found = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    found.sort();
    found
}

#[cfg(test)]
mod tests;

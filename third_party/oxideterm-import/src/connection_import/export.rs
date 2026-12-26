// Derived from OxideTerm, revision d498aa6e46 (crates/connection/oxideterm-connections/src/connection_import/export.rs).
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Modified for BroSSH, 2026-12-23. See README.md for the changes.

use super::*;

pub(super) type Drafts = Result<Vec<ImportedConnectionDraft>, ConnectionImportError>;

pub(super) fn invalid(message: &'static str) -> ConnectionImportError {
    ConnectionImportError::Invalid(message)
}

pub(super) fn files(path: &Path, extension: &str, parse: impl Fn(&Path) -> Drafts) -> Drafts {
    if !path.is_dir() {
        return parse(path);
    }
    let mut drafts = Vec::new();
    visit_files(path, &mut |file| {
        if file
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        {
            // One broken file must not hide the others.
            drafts.extend(parse(file).unwrap_or_default());
        }
    })?;
    Ok(drafts)
}

pub(super) fn password_field(key: &str) -> bool {
    let key = normalize_key(key);
    key.contains("password")
        || key.contains("passphrase")
        || matches!(key.as_str(), "pass" | "pwd" | "passwd" | "encryptedpass")
}

/// Like `password_field`, without the passphrase of a key.
pub(super) fn login_password_field(key: &str) -> bool {
    password_field(key) && !normalize_key(key).contains("passphrase")
}

pub(super) fn protocol(value: &str) -> Option<ImportedConnectionProtocol> {
    use ImportedConnectionProtocol::*;
    Some(match normalize_key(value).as_str() {
        "ssh" | "ssh1" | "ssh2" => Ssh,
        "telnet" => Telnet,
        "rdp" | "rds" => Rdp,
        "vnc" => Vnc,
        "sftp" => Sftp,
        "ftp" => Ftp,
        "ftps" | "ftpes" => Ftps,
        _ => return None,
    })
}

pub(super) fn folder(parent: &str, name: &str) -> String {
    [parent, name.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

// Only allowlisted metadata crosses from the sensitive source buffer to a preview.
#[derive(Default)]
pub(super) struct Site<'a> {
    pub name: &'a str,
    pub group: &'a str,
    pub host: &'a str,
    pub port: &'a str,
    pub user: &'a str,
    pub domain: &'a str,
    pub auth: &'a str,
    pub key: &'a str,
    pub remote: &'a str,
    pub note: &'a str,
    /// A password is saved in the file.
    pub password: bool,
    /// The password itself, if the file holds it in readable form.
    pub secret: Option<SecretString>,
}

impl Site<'_> {
    pub fn draft(
        self,
        source: ConnectionImportSource,
        path: &Path,
        protocol: ImportedConnectionProtocol,
    ) -> Result<ImportedConnectionDraft, ConnectionImportError> {
        use ImportedConnectionAuthType::*;
        let host = self.host.trim();
        if host.contains(['@', '/', '\\', '?', '#', '\0', '\r', '\n'])
            || host.chars().any(char::is_whitespace)
            || self.user.contains(':')
            || [self.name, self.group, self.remote, self.key, self.domain]
                .iter()
                .any(|s| s.contains("://") && s.contains('@'))
        {
            return Err(invalid("Expected separate host and login fields."));
        }
        let secret = self.secret.filter(|secret| !secret.is_empty());
        let password_unreadable = self.password && secret.is_none();
        let mut warnings = Vec::new();
        if password_unreadable {
            warnings.push("Password was not imported".to_owned());
        }
        let port = if self.port.trim().is_empty() {
            protocol.default_port()
        } else {
            self.port.trim().parse().unwrap_or(0)
        };
        if port == 0 {
            warnings.push("Invalid port".to_owned());
        }
        if host.is_empty() {
            warnings.push("Missing host".to_owned());
        }
        let key_path = if self.key.contains("-----BEGIN") || self.key.contains(['\r', '\n']) {
            warnings.push("Embedded key was not imported".to_owned());
            None
        } else {
            nonempty(self.key)
        };
        let auth_type = match normalize_key(self.auth).as_str() {
            "agent" | "sshagent" => Agent,
            "password" => Password,
            "certificate" | "cert" => Certificate,
            "key" | "publickey" | "privatekey" => Key,
            _ if key_path.is_some() => Key,
            _ => Password,
        };
        Ok(ImportedConnectionDraft {
            source,
            source_path: path.display().to_string(),
            name: nonempty(self.name).unwrap_or_else(|| host.to_owned()),
            group: group_from_segments(self.group.split(['/', '\\'])),
            protocol,
            host: host.to_owned(),
            port,
            username: nonempty(self.user).unwrap_or_default(),
            domain: nonempty(self.domain),
            initial_remote_path: nonempty(self.remote),
            auth_type,
            key_path,
            cert_path: None,
            proxy_chain: Vec::new(),
            warnings,
            unsupported_fields: Vec::new(),
            importable: !host.is_empty() && port != 0,
            note: nonempty(self.note),
            password: secret,
            password_unreadable,
        })
    }
}

fn nonempty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

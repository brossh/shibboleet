// Derived from OxideTerm, revision d498aa6e46 (crates/connection/oxideterm-connections/src/connection_import/rdm.rs).
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Modified for BroSSH, 2026-12-23. See README.md for the changes.

// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

use std::path::Path;

use serde_json::{Map, Value};

use crate::secret::SecretString;

use super::{
    ConnectionImportError, ConnectionImportSource, DEFAULT_IMPORTED_GROUP,
    ImportedConnectionAuthType, ImportedConnectionDraft, ImportedConnectionProtocol, dedupe,
    group_from_segments, pick_json_string, pick_json_u16, read_sensitive_text_file,
};

const SOURCE: ConnectionImportSource = ConnectionImportSource::RemoteDesktopManager;

pub(super) fn parse_path(
    path: &Path,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    if path.is_dir() {
        return Err(ConnectionImportError::NeedsFile);
    }
    let content = read_sensitive_text_file(path)?;
    let value: Value = serde_json::from_str(&content)
        .map_err(|_| ConnectionImportError::Invalid("Invalid Remote Desktop Manager JSON."))?;
    let mut drafts = Vec::new();
    collect_value(path, &value, &mut Vec::new(), &mut drafts);
    Ok(drafts)
}

fn collect_value(
    path: &Path,
    value: &Value,
    inherited_group: &mut Vec<String>,
    drafts: &mut Vec<ImportedConnectionDraft>,
) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_value(path, item, inherited_group, drafts);
            }
        }
        Value::Object(map) => {
            let conn_type = connection_type_label(map);
            let is_group = conn_type
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("group") || kind == "25");

            let explicit_group = pick_json_string(map, &["Group", "group", "GroupDetails"]);
            let pushed_group = if is_group {
                pick_json_string(map, &["Name", "name"]).map(|name| {
                    inherited_group.push(name);
                    1usize
                })
            } else {
                None
            };

            if !is_group
                && let Some(draft) = parse_connection(
                    path,
                    map,
                    conn_type.as_deref(),
                    inherited_group,
                    explicit_group.as_deref(),
                )
            {
                drafts.push(draft);
            }

            for child_key in [
                "Connections",
                "connections",
                "SubConnections",
                "subConnections",
            ] {
                if let Some(children) = map.get(child_key) {
                    collect_value(path, children, inherited_group, drafts);
                }
            }

            if pushed_group.is_some() {
                inherited_group.pop();
            }
        }
        _ => {}
    }
}

fn parse_connection(
    path: &Path,
    map: &Map<String, Value>,
    conn_type: Option<&str>,
    inherited_group: &[String],
    explicit_group: Option<&str>,
) -> Option<ImportedConnectionDraft> {
    let protocol = match conn_type?.to_ascii_lowercase().as_str() {
        "sshshell" | "ssh" | "putty" | "11" | "78" | "81" => ImportedConnectionProtocol::Ssh,
        "rdpconfigured" | "rdp" | "1" => ImportedConnectionProtocol::Rdp,
        "vnc" | "10" => ImportedConnectionProtocol::Vnc,
        _ => return None,
    };

    let terminal = map.get("Terminal").and_then(Value::as_object);
    let rdp_section = map.get("RDP").and_then(Value::as_object);
    let vnc_section = map.get("VNC").and_then(Value::as_object);
    let credentials_section = map.get("Credentials").and_then(Value::as_object);

    let raw_host = pick_json_string(map, &["Host", "host", "Url", "url", "HostName", "hostName"])
        .or_else(|| terminal.and_then(|t| pick_json_string(t, &["Host", "host"])))
        .or_else(|| rdp_section.and_then(|r| pick_json_string(r, &["Host", "host", "Server"])))
        .or_else(|| vnc_section.and_then(|v| pick_json_string(v, &["Host", "host"])))?;

    let (host, embedded_port) = split_host_and_port(&raw_host);
    let default_port = protocol.default_port();
    let port = pick_json_u16(map, &["HostPort", "Port", "port"])
        .or_else(|| terminal.and_then(|t| pick_json_u16(t, &["HostPort", "Port", "port"])))
        .or_else(|| rdp_section.and_then(|r| pick_json_u16(r, &["Port", "port"])))
        .or_else(|| vnc_section.and_then(|v| pick_json_u16(v, &["Port", "port"])))
        .or(embedded_port)
        .filter(|port| *port > 0)
        .unwrap_or(default_port);

    let raw_username = pick_json_string(map, &["UserName", "Username", "username", "User"])
        .or_else(|| {
            credentials_section
                .and_then(|c| pick_json_string(c, &["UserName", "Username", "username"]))
        })
        .or_else(|| terminal.and_then(|t| pick_json_string(t, &["UserName", "Username"])));
    let raw_domain = pick_json_string(map, &["Domain", "domain"])
        .or_else(|| credentials_section.and_then(|c| pick_json_string(c, &["Domain", "domain"])));

    let (username, domain) = match (raw_username, raw_domain) {
        (Some(user), Some(domain)) => (user, Some(domain)),
        (Some(user), None) if protocol == ImportedConnectionProtocol::Rdp => {
            if let Some((dom, name)) = user.split_once('\\')
                && !dom.is_empty()
                && !name.is_empty()
            {
                (name.to_string(), Some(dom.to_string()))
            } else {
                (user, None)
            }
        }
        (Some(user), None) => (user, None),
        (None, domain) => (String::new(), domain),
    };

    let name = pick_json_string(map, &["Name", "name"]).unwrap_or_else(|| host.clone());
    let key_path = pick_json_string(map, &["PrivateKeyPath", "PrivateKeyFileName", "KeyPath"])
        .or_else(|| {
            credentials_section.and_then(|c| {
                pick_json_string(c, &["PrivateKeyPath", "PrivateKeyFileName", "KeyPath"])
            })
        })
        .or_else(|| {
            terminal.and_then(|t| pick_json_string(t, &["PrivateKeyPath", "PrivateKeyFileName"]))
        });

    let mut warnings = Vec::new();
    let mut unsupported_fields = Vec::new();

    // RDM JSON exports include plaintext `Password` only when the user explicitly
    // exported credentials unencrypted; `SafePassword` is encrypted and cannot be decrypted here.
    let plain_password = extract_plaintext_password(map)
        .or_else(|| credentials_section.and_then(extract_plaintext_password));
    let has_encrypted_password = has_non_empty_field(map, "SafePassword")
        || credentials_section.is_some_and(|c| has_non_empty_field(c, "SafePassword"));

    let password_unreadable = plain_password.is_none() && has_encrypted_password;
    if password_unreadable {
        warnings.push("Password was not imported".to_string());
        unsupported_fields.push("SafePassword".to_string());
    }

    let auth_type = if key_path.is_some() && protocol == ImportedConnectionProtocol::Ssh {
        ImportedConnectionAuthType::Key
    } else {
        ImportedConnectionAuthType::Password
    };

    let group = if let Some(explicit) = explicit_group {
        group_from_segments(explicit.split(['\\', '/']))
    } else {
        group_from_segments(inherited_group.iter().map(String::as_str))
    };

    Some(ImportedConnectionDraft {
        source: SOURCE,
        source_path: path.display().to_string(),
        name,
        group: group.or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string())),
        protocol,
        host,
        port,
        username,
        domain,
        initial_remote_path: None,
        auth_type,
        key_path,
        cert_path: None,
        proxy_chain: Vec::new(),
        warnings: dedupe(warnings),
        unsupported_fields: dedupe(unsupported_fields),
        importable: true,
        note: pick_json_string(map, &["Description", "description"]),
        password: plain_password,
        password_unreadable,
    })
}

fn connection_type_label(map: &Map<String, Value>) -> Option<String> {
    let value = map
        .get("ConnectionType")
        .or_else(|| map.get("connectionType"))?;
    match value {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn extract_plaintext_password(map: &Map<String, Value>) -> Option<SecretString> {
    let raw = map
        .get("Password")
        .or_else(|| map.get("password"))
        .and_then(Value::as_str)?;
    if raw.is_empty() {
        return None;
    }
    Some(SecretString::from(raw.to_string()))
}

fn has_non_empty_field(map: &Map<String, Value>, key: &str) -> bool {
    map.get(key)
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
}

fn split_host_and_port(raw: &str) -> (String, Option<u16>) {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((host, suffix)) = rest.split_once(']')
    {
        let port = suffix.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
        return (host.to_string(), port);
    }
    if trimmed.matches(':').count() == 1
        && let Some((host, port_str)) = trimmed.rsplit_once(':')
        && let Ok(port) = port_str.parse::<u16>()
    {
        return (host.trim().to_string(), Some(port));
    }
    (trimmed.to_string(), None)
}

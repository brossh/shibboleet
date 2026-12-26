// Derived from OxideTerm, revision d498aa6e46 (crates/connection/oxideterm-connections/src/connection_import/xterminal.rs).
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Modified for BroSSH, 2026-12-23. See README.md for the changes.

use super::*;

const SOURCE: ConnectionImportSource = ConnectionImportSource::XTerminal;

pub(super) fn parse_path(
    path: &Path,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    if path.is_dir() {
        return Err(ConnectionImportError::NeedsFile);
    }
    let text = read_sensitive_text_file(path)?;
    let mut drafts = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        // Rows that are broken or not SSH are left out.
        let Some(mut draft) = parse_record(&path.display().to_string(), line) else {
            continue;
        };
        if draft.auth_type == ImportedConnectionAuthType::Key {
            draft.warnings.push(
                if draft.key_path.is_some() {
                    "xterminal_key_path"
                } else {
                    "xterminal_key_missing"
                }
                .into(),
            );
        }
        drafts.push(draft);
    }
    Ok(drafts)
}

fn parse_record(path: &str, line: &str) -> Option<ImportedConnectionDraft> {
    let mut fields = fields(line)?;
    let value = |key| fields.get(key).map(|value| value.as_str());
    let protocol = value("protocol").or_else(|| value("type"));
    if protocol.is_some_and(|value| !value.eq_ignore_ascii_case("ssh")) {
        return None;
    }
    let auth = value("authType").or_else(|| value("auth"));
    // Some other XTerminal protocols share the same host/user fields. Accept only SSH rows.
    let auth_type = match auth {
        Some("password" | "askEveryTime") => ImportedConnectionAuthType::Password,
        Some("privateKey" | "identity") => ImportedConnectionAuthType::Key,
        None if protocol.is_some() => ImportedConnectionAuthType::Password,
        _ => return None,
    };
    let host = value("host")?.trim();
    if host.is_empty() || host.chars().any(char::is_whitespace) || host.contains(['/', '@']) {
        return None;
    }
    let username = value("user").or_else(|| value("username"))?.trim();
    if username.is_empty() {
        return None;
    }
    let port = value("port").map_or(Some(22), |port| port.parse().ok())?;
    if port == 0 {
        return None;
    }
    let name = value("title")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(host);
    let key_path = (auth_type == ImportedConnectionAuthType::Key)
        .then(|| {
            value("privateKey").filter(|path| !path.is_empty() && !path.starts_with("-----BEGIN "))
        })
        .flatten()
        .map(str::to_owned);
    // For a key, a saved password is not used by XTerminal either.
    let asks = auth == Some("askEveryTime") || auth_type == ImportedConnectionAuthType::Key;
    let mut draft = ImportedConnectionDraft {
        source: SOURCE,
        source_path: path.to_owned(),
        name: name.to_owned(),
        group: None,
        protocol: ImportedConnectionProtocol::Ssh,
        host: host.to_owned(),
        port,
        username: username.to_owned(),
        domain: None,
        initial_remote_path: None,
        auth_type,
        key_path,
        cert_path: None,
        proxy_chain: Vec::new(),
        warnings: Vec::new(),
        unsupported_fields: Vec::new(),
        importable: true,
        note: None,
        password: None,
        password_unreadable: false,
    };
    if !asks {
        draft.password = fields
            .remove("password")
            .or_else(|| fields.remove("pass"))
            .filter(|secret| !secret.is_empty())
            .map(SecretString::from);
    }
    Some(draft)
}

fn fields(mut line: &str) -> Option<HashMap<&str, Zeroizing<String>>> {
    let mut fields = HashMap::new();
    while !line.is_empty() {
        let (key, rest) = line.split_once('=')?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return None;
        }
        let (value, remainder) = if let Some(quoted) = rest.strip_prefix('"') {
            let mut chars = quoted.char_indices().peekable();
            let end = loop {
                let (index, ch) = chars.next()?;
                match ch {
                    '"' => break index,
                    '\\' if chars
                        .peek()
                        .is_some_and(|(_, next)| matches!(next, '"' | '\\')) =>
                    {
                        chars.next();
                    }
                    _ => {}
                }
            };
            let remainder = &quoted[end + 1..];
            if remainder
                .chars()
                .next()
                .is_some_and(|ch| !ch.is_whitespace())
            {
                return None;
            }
            // Reserve the full value before decoding so there is no freed secret copy.
            let mut value = Zeroizing::new(String::with_capacity(end));
            let mut chars = quoted[..end].chars().peekable();
            while let Some(ch) = chars.next() {
                if ch == '\\' && chars.peek().is_some_and(|next| matches!(next, '"' | '\\')) {
                    value.push(chars.next()?);
                } else {
                    value.push(ch);
                }
            }
            (value, remainder)
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            (Zeroizing::new(rest[..end].to_owned()), &rest[end..])
        };
        if fields.insert(key, value).is_some() {
            return None;
        }
        line = remainder.trim_start();
    }
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xterminal_passwords_are_read_and_debug_output_never_contains_them() {
        let directory = tempfile::tempdir().unwrap();
        let export = directory.path().join("SSH.txt");
        fs::write(
            &export,
            concat!(
                "\u{feff}host=dev.example user=deploy port=2201 authType=password password=\"synthetic = \\\"secret\\\"\" title=\"Dev server\"\r\n",
                "host=dev.example user=deploy port=2202 authType=askEveryTime password=synthetic-unselected title=\"Dev server\"\r\n",
                "host=router.example user=admin port=23 type=telnet password=synthetic-router\r\n",
                "host=bad.example user=ops authType=password password=\"synthetic-invalid\r\n",
            ),
        )
        .unwrap();
        let drafts = parse_path(&export).unwrap();
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].name, "Dev server");
        assert_eq!(drafts[0].port, 2201);
        assert!(!format!("{drafts:?}").contains("synthetic"));
        assert_eq!(
            drafts[0].password.as_ref().map(SecretString::expose_secret),
            Some("synthetic = \"secret\"")
        );
        assert!(drafts[1].password.is_none());
    }

    #[test]
    fn xterminal_keeps_exported_key_paths_and_never_the_passphrase() {
        let directory = tempfile::tempdir().unwrap();
        let export = directory.path().join("SSH.txt");
        let passphrase = "synthetic-key-passphrase";
        fs::write(
            &export,
            format!(
                r#"host=managed.example user=ops authType=privateKey privateKey="C:\old\id_test" passphrase="{passphrase}"
host=unresolved.example user=ops authType=identity identityId=source-only"#
            ),
        )
        .unwrap();
        let drafts = parse_path(&export).unwrap();
        assert_eq!(drafts[0].warnings, ["xterminal_key_path"]);
        assert_eq!(drafts[0].key_path.as_deref(), Some("C:\\old\\id_test"));
        assert_eq!(drafts[1].warnings, ["xterminal_key_missing"]);
        assert!(drafts.iter().all(|draft| draft.password.is_none()));
        assert!(!format!("{drafts:?}").contains(passphrase));
    }
}

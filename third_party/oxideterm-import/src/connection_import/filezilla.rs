// Derived from OxideTerm, revision d498aa6e46 (crates/connection/oxideterm-connections/src/connection_import/filezilla.rs).
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Modified for BroSSH, 2026-12-23. See README.md for the changes.

use super::{
    export::{Drafts, Site, folder},
    xml::Element,
    *,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};

pub(super) fn parse_path(path: &Path) -> Drafts {
    let mut drafts = Vec::new();
    visit(&xml::read(path)?, path, "", &mut drafts)?;
    Ok(drafts)
}

fn visit(
    node: &Element,
    path: &Path,
    parent: &str,
    out: &mut Vec<ImportedConnectionDraft>,
) -> Result<(), ConnectionImportError> {
    let mut group = parent.to_owned();
    match node.tag.as_str() {
        "Folder" => {
            group = folder(
                parent,
                if node.value().is_empty() {
                    node.get(&["Name"])
                } else {
                    node.value()
                },
            )
        }
        "Server" => {
            let protocol = match node.get(&["Protocol"]) {
                "0" => ImportedConnectionProtocol::Ftp,
                "1" => ImportedConnectionProtocol::Sftp,
                "3" | "4" | "5" | "6" => ImportedConnectionProtocol::Ftps,
                _ => return Ok(()),
            };
            let remote = remote_dir(node.get(&["RemoteDir"])).unwrap_or_default();
            let name = node.get(&["Name"]);
            out.extend(
                Site {
                    name: if name.is_empty() { node.value() } else { name },
                    group: parent,
                    host: node.get(&["Host"]),
                    port: node.get(&["Port"]),
                    user: node.get(&["User"]),
                    key: node.get(&["Keyfile"]),
                    remote: &remote,
                    note: node.get(&["Comments"]),
                    password: node.password(),
                    secret: secret(node),
                    ..Default::default()
                }
                .draft(ConnectionImportSource::FileZilla, path, protocol),
            );
            return Ok(());
        }
        _ => {}
    }
    for child in &node.children {
        visit(child, path, &group, out)?;
    }
    Ok(())
}

/// FileZilla writes the password as Base64, very old versions as plain text. With a master
/// password it is encrypted (`encoding="crypt"`) and stays unread.
fn secret(node: &Element) -> Option<SecretString> {
    let pass = node.children.iter().find(|child| child.tag == "Pass")?;
    let encoding = pass
        .attributes
        .iter()
        .find(|(key, _)| key == "encoding")
        .map_or("", |(_, value)| value.as_str());
    match encoding {
        "" => Some(SecretString::from(pass.text.clone())),
        "base64" => {
            let bytes = Zeroizing::new(STANDARD.decode(pass.value()).ok()?);
            std::str::from_utf8(&bytes).ok().map(SecretString::from)
        }
        _ => None,
    }
}

fn remote_dir(raw: &str) -> Option<String> {
    let Some(mut rest) = raw.strip_prefix("1 0") else {
        return Some(raw.to_owned());
    };
    if !rest.is_empty() && !rest.starts_with(' ') {
        return Some(raw.to_owned());
    }
    let mut segments = Vec::new();
    while !rest.is_empty() {
        let (len, text) = rest.strip_prefix(' ')?.split_once(' ')?;
        let count = len.parse::<usize>().ok()?.checked_sub(1)?;
        // Segment lengths count characters, including spaces, not UTF-8 bytes.
        let (offset, last) = text.char_indices().nth(count)?;
        let (segment, tail) = text.split_at(offset + last.len_utf8());
        segments.push(segment);
        rest = tail;
    }
    Some(format!("/{}", segments.join("/")))
}

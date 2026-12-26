// Derived from OxideTerm, revision d498aa6e46 (crates/connection/oxideterm-connections/src/connection_import/mremoteng.rs).
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Modified for BroSSH, 2026-12-23. See README.md for the changes.

use super::{
    export::{Drafts, Site, folder, protocol},
    xml::Element,
    *,
};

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
    let name = node.get(&["Name"]);
    let mut group = parent.to_owned();
    if node.tag == "Node" {
        match node.get(&["Type"]) {
            "Container" => group = folder(parent, name),
            "Connection" => {
                let Some(
                    p @ (ImportedConnectionProtocol::Ssh
                    | ImportedConnectionProtocol::Telnet
                    | ImportedConnectionProtocol::Rdp
                    | ImportedConnectionProtocol::Vnc),
                ) = protocol(node.get(&["Protocol"]))
                else {
                    return Ok(());
                };
                out.extend(
                    Site {
                        name,
                        group: parent,
                        host: node.get(&["Hostname"]),
                        port: node.get(&["Port"]),
                        user: node.get(&["Username"]),
                        domain: node.get(&["Domain"]),
                        note: node.get(&["Descr"]),
                        // Other attributes with "Password" in the name are switches and gateways.
                        password: !node.get(&["Password"]).is_empty(),
                        ..Default::default()
                    }
                    .draft(ConnectionImportSource::MRemoteNg, path, p),
                );
            }
            _ => {}
        }
    }
    for child in &node.children {
        visit(child, path, &group, out)?;
    }
    Ok(())
}

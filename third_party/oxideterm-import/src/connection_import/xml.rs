// Derived from OxideTerm, revision d498aa6e46 (crates/connection/oxideterm-connections/src/connection_import/xml.rs).
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Modified for BroSSH, 2026-12-23. See README.md for the changes.

use super::export::{invalid, login_password_field};
use super::*;
use quick_xml::events::BytesRef;

// Values may include passwords or command arguments. Keep them scoped to a single file.
#[derive(Default)]
pub(super) struct Element {
    pub tag: String,
    pub text: Zeroizing<String>,
    pub(super) attributes: Vec<(String, Zeroizing<String>)>,
    pub children: Vec<Element>,
}

impl Element {
    pub fn value(&self) -> &str {
        self.text.trim()
    }

    fn fields(&self) -> impl Iterator<Item = (&str, &str)> {
        self.attributes
            .iter()
            .map(|(k, v)| (k.as_str(), v.trim()))
            .chain(self.children.iter().map(|c| (c.tag.as_str(), c.value())))
    }
    pub fn get(&self, keys: &[&str]) -> &str {
        keys.iter()
            .find_map(|key| {
                self.fields()
                    .find(|(k, v)| k.eq_ignore_ascii_case(key) && !v.is_empty())
                    .map(|(_, v)| v)
            })
            .unwrap_or("")
    }
    pub fn password(&self) -> bool {
        self.fields()
            .any(|(k, v)| login_password_field(k) && !v.is_empty())
    }

    // A plist dictionary alternates keys and values, unlike ordinary XML fields.
    pub fn pairs(&self) -> impl Iterator<Item = (&str, &Element)> {
        self.children.chunks_exact(2).map(|p| (p[0].value(), &p[1]))
    }
    pub fn property(&self, keys: &[&str]) -> &str {
        keys.iter()
            .find_map(|key| {
                self.pairs()
                    .find(|(k, v)| {
                        k.eq_ignore_ascii_case(key)
                            && matches!(v.tag.as_str(), "string" | "integer")
                            && !v.value().is_empty()
                    })
                    .map(|(_, v)| v.value())
            })
            .unwrap_or("")
    }
    pub fn plist_password(&self) -> bool {
        self.pairs().any(|(k, v)| {
            login_password_field(k) && (!v.value().is_empty() || !v.children.is_empty())
        })
    }
}

pub(super) fn read(path: &Path) -> Result<Element, ConnectionImportError> {
    let text = read_sensitive_text_file(path)?;
    parse(&text).ok_or_else(|| invalid("Invalid XML export."))
}

pub(super) fn plist(path: &Path) -> Result<Element, ConnectionImportError> {
    let mut root = read(path)?;
    if root.tag != "plist" || root.children.len() != 1 {
        return Err(invalid("Expected an XML property list."));
    }
    Ok(root.children.remove(0))
}

pub(super) fn parse(text: &str) -> Option<Element> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = vec![Element::default()];
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) => {
                if stack.len() > 128 {
                    return None;
                }
                let mut node = Element {
                    tag: std::str::from_utf8(start.local_name().as_ref())
                        .ok()?
                        .to_owned(),
                    ..Default::default()
                };
                for attr in start.attributes() {
                    let attr = attr.ok()?;
                    let key = std::str::from_utf8(attr.key.as_ref()).ok()?.to_owned();
                    let value = attr
                        .decoded_and_normalized_value(XmlVersion::Implicit1_0, reader.decoder())
                        .ok()?;
                    node.attributes
                        .push((key, Zeroizing::new(value.into_owned())));
                }
                stack.push(node);
            }
            Event::End(_) => {
                let node = stack.pop()?;
                if node.tag == "dict"
                    && (node.children.len() % 2 != 0
                        || node.children.iter().step_by(2).any(|k| k.tag != "key"))
                {
                    return None;
                }
                stack.last_mut()?.children.push(node);
            }
            Event::Text(t) => stack
                .last_mut()?
                .text
                .push_str(&t.xml_content(XmlVersion::Implicit1_0).ok()?),
            Event::CData(t) => stack.last_mut()?.text.push_str(&t.decode().ok()?),
            Event::GeneralRef(r) => stack.last_mut()?.text.push_str(&resolve(&r)?),
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() != 1 {
        return None;
    }
    let mut root = stack.pop()?;
    if !root.value().is_empty() || root.children.len() != 1 {
        return None;
    }
    root.children.pop()
}

/// The text of `&amp;`, `&#65;` and the like.
pub(super) fn resolve(reference: &BytesRef<'_>) -> Option<String> {
    if let Some(c) = reference.resolve_char_ref().ok()? {
        return Some(c.to_string());
    }
    quick_xml::escape::resolve_xml_entity(&reference.decode().ok()?).map(str::to_owned)
}

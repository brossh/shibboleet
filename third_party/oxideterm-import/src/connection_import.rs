// Derived from OxideTerm, revision d498aa6e46 (crates/connection/oxideterm-connections/src/connection_import.rs).
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Modified for BroSSH, 2026-12-23. See README.md for the changes.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Read,
    path::Path,
};

use encoding_rs::Encoding;
use quick_xml::{
    Reader, XmlVersion,
    events::{BytesStart, Event},
};
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::{
    Error as ConnectionImportError, Source as ConnectionImportSource, secret::SecretString,
};

const DEFAULT_IMPORTED_GROUP: &str = "Imported";

/// Larger files are refused; no program here saves that much.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Limits for a folder of session files.
const MAX_FOLDER_DEPTH: usize = 32;
const MAX_FOLDER_FILES: usize = 20_000;
/// Limits for an Xshell archive: one session, and all of them unpacked.
const MAX_ARCHIVE_ENTRY_BYTES: u64 = 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;

mod csv;
mod cyberduck;
mod export;
mod filezilla;
mod mobaxterm;
mod mremoteng;
mod rdm;
mod royalts;
mod superputty;
mod tabby;
mod xml;
mod xterminal;
mod zoc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportedConnectionProtocol {
    Ssh,
    Telnet,
    Rdp,
    Vnc,
    Sftp,
    Ftp,
    Ftps,
}

impl ImportedConnectionProtocol {
    pub(crate) fn default_port(self) -> u16 {
        match self {
            Self::Ssh | Self::Sftp => 22,
            Self::Telnet => 23,
            Self::Ftp | Self::Ftps => 21,
            Self::Rdp => 3389,
            Self::Vnc => 5900,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportedConnectionAuthType {
    Password,
    Key,
    Certificate,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportedProxyHopDraft {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) username: String,
}

// Some fields are only looked at by the tests; they show what a parser recognised.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportedConnectionDraft {
    pub(crate) source: ConnectionImportSource,
    pub(crate) source_path: String,
    pub(crate) name: String,
    pub(crate) group: Option<String>,
    pub(crate) protocol: ImportedConnectionProtocol,
    pub(crate) host: String,
    pub(crate) port: u16,
    /// Empty when the file does not name a user.
    pub(crate) username: String,
    pub(crate) domain: Option<String>,
    pub(crate) initial_remote_path: Option<String>,
    pub(crate) auth_type: ImportedConnectionAuthType,
    pub(crate) key_path: Option<String>,
    pub(crate) cert_path: Option<String>,
    pub(crate) proxy_chain: Vec<ImportedProxyHopDraft>,
    pub(crate) warnings: Vec<String>,
    pub(crate) unsupported_fields: Vec<String>,
    pub(crate) importable: bool,
    pub(crate) password: Option<SecretString>,
    pub(crate) password_unreadable: bool,
    pub(crate) note: Option<String>,
}

pub(crate) fn parse_import_path(
    source: ConnectionImportSource,
    path: &Path,
    master_password: Option<&SecretString>,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    match source {
        ConnectionImportSource::SecureCrt => parse_securecrt_path(path),
        ConnectionImportSource::Xshell => parse_xshell_path(path),
        ConnectionImportSource::Termius => parse_termius_path(path),
        ConnectionImportSource::MobaXterm => {
            mobaxterm::parse_path(path, master_password).map(|(drafts, _)| drafts)
        }
        ConnectionImportSource::WindTerm => parse_windterm_path(path),
        ConnectionImportSource::Electerm => parse_electerm_path(path),
        ConnectionImportSource::FinalShell => parse_finalshell_path(path),
        ConnectionImportSource::XTerminal => xterminal::parse_path(path),
        ConnectionImportSource::Tabby => tabby::parse_path(path),
        ConnectionImportSource::RemoteDesktopManager => rdm::parse_path(path),
        ConnectionImportSource::RoyalTs => royalts::parse_path(path),
        ConnectionImportSource::MRemoteNg => mremoteng::parse_path(path),
        ConnectionImportSource::SuperPutty => superputty::parse_path(path),
        ConnectionImportSource::FileZilla => filezilla::parse_path(path),
        ConnectionImportSource::Cyberduck => cyberduck::parse_path(path),
        ConnectionImportSource::Zoc => zoc::parse_path(path),
        ConnectionImportSource::Csv => csv::parse_path(path),
    }
}

fn parse_securecrt_path(
    path: &Path,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    if path.is_dir() {
        return parse_directory(path, |file, root| parse_securecrt_file(file, Some(root)));
    }
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"))
    {
        return parse_securecrt_xml_file(path);
    }
    parse_securecrt_file(path, None).map(|draft| vec![draft])
}

fn parse_xshell_path(path: &Path) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    if path.is_dir() {
        let root = if path.join("Sessions").is_dir() {
            path.join("Sessions")
        } else {
            path.to_path_buf()
        };
        return parse_directory(&root, |file, base| {
            if !is_xshell_session_file(file) {
                return Err(ConnectionImportError::Invalid("Skipped non-session file."));
            }
            parse_xshell_file(file, Some(base))
        });
    }
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xts"))
    {
        return parse_xshell_archive(path);
    }
    parse_xshell_file(path, None).map(|draft| vec![draft])
}

fn is_xshell_session_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xsh") || ext.eq_ignore_ascii_case("xrdp"))
}

fn parse_termius_path(path: &Path) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    if path.is_dir() {
        return Err(ConnectionImportError::NeedsFile);
    }
    parse_termius_file(path)
}

fn parse_windterm_path(path: &Path) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    if path.is_dir() {
        return Err(ConnectionImportError::NeedsFile);
    }
    parse_windterm_file(path)
}

fn parse_electerm_path(path: &Path) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    if path.is_dir() {
        return Err(ConnectionImportError::NeedsFile);
    }
    parse_electerm_file(path)
}

fn parse_finalshell_path(
    path: &Path,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    if !path.is_dir() {
        return Err(ConnectionImportError::NeedsFolder);
    }
    let conn_root = if path.join("conn").is_dir() {
        path.join("conn")
    } else {
        path.to_path_buf()
    };
    parse_finalshell_directory(&conn_root)
}

fn parse_directory<F>(
    root: &Path,
    mut parse_file: F,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError>
where
    F: FnMut(&Path, &Path) -> Result<ImportedConnectionDraft, ConnectionImportError>,
{
    let mut drafts = Vec::new();
    // One broken or locked session file must not hide the others.
    visit_files(root, &mut |path| {
        if let Ok(draft) = parse_file(path, root) {
            drafts.push(draft);
        }
    })?;
    Ok(drafts)
}

fn visit_files<F>(root: &Path, visit: &mut F) -> Result<(), ConnectionImportError>
where
    F: FnMut(&Path),
{
    let mut left = MAX_FOLDER_FILES;
    visit_folder(root, 0, &mut left, visit).map_err(|_| ConnectionImportError::Unreadable)
}

fn visit_folder<F>(
    folder: &Path,
    depth: usize,
    left: &mut usize,
    visit: &mut F,
) -> std::io::Result<()>
where
    F: FnMut(&Path),
{
    let mut entries = fs::read_dir(folder)?.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        // Links and junctions are not followed, they could form a loop.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() && depth < MAX_FOLDER_DEPTH {
            let _ = visit_folder(&path, depth + 1, left, visit);
        } else if kind.is_file() {
            if *left == 0 {
                break;
            }
            *left -= 1;
            visit(&path);
        }
    }
    Ok(())
}

fn read_sensitive_text_file(path: &Path) -> Result<Zeroizing<String>, ConnectionImportError> {
    let read_error = |_| ConnectionImportError::Unreadable;
    let file = fs::File::open(path).map_err(read_error)?;
    let size = file.metadata().map_err(read_error)?.len();
    let mut bytes = Zeroizing::new(Vec::with_capacity(size.min(MAX_FILE_BYTES) as usize + 1));
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(ConnectionImportError::TooLarge);
    }
    // The decoded source may contain third-party credentials and is wiped after parsing.
    Ok(Zeroizing::new(decode_import_text(bytes.as_slice())))
}

fn decode_import_text(bytes: &[u8]) -> String {
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        let (decoded, _, _) = encoding.decode(&bytes[bom_len..]);
        return decoded.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(value) => value.to_string(),
        Err(_) => {
            // Several Windows terminal tools export Chinese paths or sessions as GBK.
            let (decoded, _, _) = encoding_rs::GBK.decode(bytes);
            decoded.into_owned()
        }
    }
}

/// Remembers only that a secret was there, `true` when it was not empty.
#[derive(Default)]
struct IgnoredSensitiveField(bool);

impl<'de> Deserialize<'de> for IgnoredSensitiveField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        // Consume secret-bearing values without allocating a second owned copy.
        CollectionPresence::deserialize(deserializer).map(|value| Self(value.0))
    }
}

fn saved(field: &Option<IgnoredSensitiveField>) -> bool {
    field.as_ref().is_some_and(|field| field.0)
}

#[derive(Default)]
struct CollectionPresence(bool);

impl<'de> Deserialize<'de> for CollectionPresence {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct PresenceVisitor;

        impl<'de> serde::de::Visitor<'de> for PresenceVisitor {
            type Value = CollectionPresence;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any value")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(CollectionPresence(!value.is_empty()))
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
                Ok(CollectionPresence(value))
            }

            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(CollectionPresence(true))
            }

            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(CollectionPresence(true))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(CollectionPresence(true))
            }

            fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut present = false;
                while sequence.next_element::<serde::de::IgnoredAny>()?.is_some() {
                    present = true;
                }
                Ok(CollectionPresence(present))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut present = false;
                while map
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {
                    present = true;
                }
                Ok(CollectionPresence(present))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(CollectionPresence(false))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(CollectionPresence(false))
            }
        }

        deserializer.deserialize_any(PresenceVisitor)
    }
}

fn deserialize_optional_port<'de, D>(deserializer: D) -> Result<Option<u16>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct PortVisitor;

    impl<'de> serde::de::Visitor<'de> for PortVisitor {
        type Value = Option<u16>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a valid TCP port as a number or string")
        }

        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
            Ok(u16::try_from(value).ok().filter(|port| *port > 0))
        }

        fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
            Ok(u16::try_from(value).ok().filter(|port| *port > 0))
        }

        fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
            Ok(value.parse::<u16>().ok().filter(|port| *port > 0))
        }

        fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            self.visit_str(&value)
        }
    }

    deserializer.deserialize_any(PortVisitor)
}

#[derive(Default)]
struct SecureCrtXmlFrame {
    name: String,
    password_unreadable: bool,
    fields: BTreeMap<String, String>,
    warnings: Vec<String>,
    unsupported_fields: Vec<String>,
}

enum SecureCrtXmlCapture {
    Safe(String),
    Secret(String),
    Proxy(String),
    Ignored,
}

fn parse_securecrt_xml_file(
    path: &Path,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    let content = read_sensitive_text_file(path)?;
    let mut reader = Reader::from_str(content.as_str());
    let mut buffer = Vec::new();
    let mut stack = Vec::<SecureCrtXmlFrame>::new();
    let mut capture = None;
    let mut captured_value = String::new();
    let mut secret_present = false;
    let mut drafts = Vec::new();

    loop {
        match reader
            .read_event_into(&mut buffer)
            .map_err(|_| ConnectionImportError::Invalid("Invalid SecureCRT XML."))?
        {
            Event::Start(event) if event.name().as_ref() == b"key" => {
                stack.push(SecureCrtXmlFrame {
                    name: securecrt_xml_name(&reader, &event)?.unwrap_or_default(),
                    ..SecureCrtXmlFrame::default()
                });
            }
            Event::Start(event) if is_securecrt_xml_value(event.name().as_ref()) => {
                capture = securecrt_xml_name(&reader, &event)?.map(classify_securecrt_xml_field);
                captured_value.clear();
                secret_present = false;
            }
            Event::Empty(event) if is_securecrt_xml_value(event.name().as_ref()) => {
                if let (Some(frame), Some(field)) =
                    (stack.last_mut(), securecrt_xml_name(&reader, &event)?)
                {
                    finish_securecrt_xml_field(
                        frame,
                        classify_securecrt_xml_field(field),
                        "",
                        false,
                    );
                }
            }
            Event::Text(event) => {
                if matches!(capture, Some(SecureCrtXmlCapture::Secret(_))) {
                    secret_present |= holds_secret(event.as_ref());
                } else if matches!(capture, Some(SecureCrtXmlCapture::Safe(_))) {
                    let value = reader
                        .decoder()
                        .decode(event.as_ref())
                        .map_err(|_| ConnectionImportError::Invalid("Invalid SecureCRT XML."))?;
                    let value = quick_xml::escape::unescape(&value)
                        .map_err(|_| ConnectionImportError::Invalid("Invalid SecureCRT XML."))?;
                    captured_value.push_str(&value);
                }
            }
            Event::CData(event) => {
                if matches!(capture, Some(SecureCrtXmlCapture::Secret(_))) {
                    secret_present |= holds_secret(event.as_ref());
                } else if matches!(capture, Some(SecureCrtXmlCapture::Safe(_))) {
                    let value = reader
                        .decoder()
                        .decode(event.as_ref())
                        .map_err(|_| ConnectionImportError::Invalid("Invalid SecureCRT XML."))?;
                    captured_value.push_str(&value);
                }
            }
            Event::GeneralRef(event) => {
                if matches!(capture, Some(SecureCrtXmlCapture::Secret(_))) {
                    secret_present = true;
                } else if matches!(capture, Some(SecureCrtXmlCapture::Safe(_)))
                    && let Some(value) = xml::resolve(&event)
                {
                    captured_value.push_str(&value);
                }
            }
            Event::End(event) if is_securecrt_xml_value(event.name().as_ref()) => {
                if let (Some(frame), Some(field)) = (stack.last_mut(), capture.take()) {
                    finish_securecrt_xml_field(frame, field, captured_value.trim(), secret_present);
                }
                captured_value.clear();
            }
            Event::End(event) if event.name().as_ref() == b"key" => {
                if let Some(frame) = stack.pop()
                    && let Some(draft) = securecrt_xml_frame_to_draft(path, frame, &stack)
                {
                    drafts.push(draft);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }

    if drafts.is_empty() {
        return Err(ConnectionImportError::Empty);
    }
    Ok(drafts)
}

fn is_securecrt_xml_value(name: &[u8]) -> bool {
    matches!(name, b"string" | b"dword")
}

fn securecrt_xml_name(
    reader: &Reader<&[u8]>,
    event: &BytesStart<'_>,
) -> Result<Option<String>, ConnectionImportError> {
    for attribute in event.attributes() {
        let attribute =
            attribute.map_err(|_| ConnectionImportError::Invalid("Invalid SecureCRT XML."))?;
        if attribute.key.as_ref() == b"name" {
            let value = attribute
                .decoded_and_normalized_value(XmlVersion::Implicit1_0, reader.decoder())
                .map_err(|_| ConnectionImportError::Invalid("Invalid SecureCRT XML."))?;
            return Ok(Some(value.into_owned()));
        }
    }
    Ok(None)
}

fn classify_securecrt_xml_field(name: String) -> SecureCrtXmlCapture {
    let normalized = normalize_key(&name);
    if looks_like_secret_key(&normalized) {
        SecureCrtXmlCapture::Secret(name)
    } else if looks_like_proxy_key(&normalized) {
        SecureCrtXmlCapture::Proxy(name)
    } else if is_imported_connection_field(&normalized) {
        SecureCrtXmlCapture::Safe(name)
    } else {
        // Unrelated XML settings are skipped so embedded scripts never become owned strings.
        SecureCrtXmlCapture::Ignored
    }
}

fn finish_securecrt_xml_field(
    frame: &mut SecureCrtXmlFrame,
    field: SecureCrtXmlCapture,
    value: &str,
    secret_present: bool,
) {
    match field {
        SecureCrtXmlCapture::Safe(name) => {
            frame.fields.insert(normalize_key(&name), value.to_string());
        }
        // Every session has these settings, mostly empty.
        SecureCrtXmlCapture::Secret(_) if !secret_present => {}
        SecureCrtXmlCapture::Secret(name) => {
            frame.password_unreadable |= is_password_key(&normalize_key(&name));
            frame.warnings.push("Password was not imported".to_string());
            frame.unsupported_fields.push(name);
        }
        SecureCrtXmlCapture::Proxy(name) => {
            frame
                .warnings
                .push("Proxy/jump setting was not imported".to_string());
            frame.unsupported_fields.push(name);
        }
        SecureCrtXmlCapture::Ignored => {}
    }
}

fn securecrt_xml_frame_to_draft(
    path: &Path,
    frame: SecureCrtXmlFrame,
    ancestors: &[SecureCrtXmlFrame],
) -> Option<ImportedConnectionDraft> {
    let sessions_index = ancestors
        .iter()
        .position(|ancestor| ancestor.name == "Sessions")?;
    let protocol = pick_field(&frame.fields, &["protocolname", "protocol"])?;
    let protocol = securecrt_protocol(&protocol)?;
    let host = pick_field(&frame.fields, &["hostname", "host"])?;
    if host.trim().is_empty() {
        return None;
    }
    let username = pick_field(&frame.fields, &["username", "user"])
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_default();
    let port_keys: &[&str] = match protocol {
        ImportedConnectionProtocol::Telnet => &["port"],
        _ => &["ssh2port", "port"],
    };
    let port = pick_field(&frame.fields, port_keys)
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port > 0)
        .unwrap_or(protocol.default_port());
    let name = if frame.name.trim().is_empty() {
        host.clone()
    } else {
        frame.name.trim().to_string()
    };
    let group_segments = ancestors[sessions_index + 1..]
        .iter()
        .map(|ancestor| ancestor.name.as_str())
        .filter(|segment| !segment.trim().is_empty())
        .collect::<Vec<_>>();
    let group = group_from_segments(group_segments.iter().copied())
        .or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string()));
    let key_path = pick_field(
        &frame.fields,
        &[
            "identityfilename",
            "identityfilenamev2",
            "keyfile",
            "keypath",
        ],
    );
    let cert_path = pick_field(&frame.fields, &["certificatefile", "certificatepath"]);
    let auth_type = if cert_path.is_some() {
        ImportedConnectionAuthType::Certificate
    } else if key_path.is_some() {
        ImportedConnectionAuthType::Key
    } else {
        ImportedConnectionAuthType::Password
    };
    let virtual_name = group_segments
        .iter()
        .copied()
        .chain(std::iter::once(name.as_str()))
        .collect::<Vec<_>>()
        .join("/");
    let draft = ImportedConnectionDraft {
        source: ConnectionImportSource::SecureCrt,
        source_path: format!("{}:{virtual_name}", path.display()),
        name,
        group,
        protocol,
        host,
        port,
        username,
        domain: None,
        initial_remote_path: None,
        auth_type,
        key_path,
        cert_path,
        proxy_chain: Vec::new(),
        warnings: dedupe(frame.warnings),
        unsupported_fields: dedupe(frame.unsupported_fields),
        importable: true,
        note: None,
        password: None,
        password_unreadable: frame.password_unreadable,
    };
    Some(draft)
}

fn securecrt_protocol(name: &str) -> Option<ImportedConnectionProtocol> {
    match export::protocol(name) {
        Some(protocol @ (ImportedConnectionProtocol::Ssh | ImportedConnectionProtocol::Telnet)) => {
            Some(protocol)
        }
        _ => None,
    }
}

fn parse_securecrt_file(
    path: &Path,
    root: Option<&Path>,
) -> Result<ImportedConnectionDraft, ConnectionImportError> {
    let content = read_sensitive_text_file(path)?;
    let mut fields = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut unsupported_fields = Vec::new();
    let mut password_unreadable = false;

    for line in content.lines() {
        let Some((key, raw_value)) = parse_securecrt_setting(line) else {
            continue;
        };
        let normalized = normalize_key(&key);
        if looks_like_secret_key(&normalized) {
            // Every session has these settings, mostly empty.
            if !holds_secret(unquote(raw_value).as_bytes()) {
                continue;
            }
            password_unreadable |= is_password_key(&normalized);
            warnings.push("Password was not imported".to_string());
            unsupported_fields.push(key);
            continue;
        }
        if looks_like_proxy_key(&normalized) {
            warnings.push("Proxy/jump setting was not imported".to_string());
            unsupported_fields.push(key);
            continue;
        }
        if is_imported_connection_field(&normalized) {
            let number = line.trim_start().starts_with("D:");
            fields.insert(normalized, securecrt_value(raw_value, number));
        }
    }

    let protocol = match pick_field(&fields, &["protocolname", "protocol"]) {
        Some(name) => securecrt_protocol(&name).ok_or(ConnectionImportError::Invalid(
            "This session is neither SSH nor Telnet.",
        ))?,
        None => ImportedConnectionProtocol::Ssh,
    };
    // SecureCRT keeps the SSH port apart, "Port" is then the one of Telnet.
    if protocol == ImportedConnectionProtocol::Ssh
        && let Some(port) = fields.remove("ssh2port")
    {
        fields.insert("port".to_string(), port);
    }

    draft_from_fields(
        ConnectionImportSource::SecureCrt,
        protocol,
        path,
        root,
        fields,
        warnings,
        unsupported_fields,
        password_unreadable,
    )
}

/// Numbers are written as eight hexadecimal digits: `D:"[SSH2] Port"=00000016`.
fn securecrt_value(raw: &str, number: bool) -> String {
    let value = unquote(raw);
    if number
        && value.len() == 8
        && let Ok(number) = u32::from_str_radix(&value, 16)
    {
        return number.to_string();
    }
    value
}

fn parse_xshell_file(
    path: &Path,
    root: Option<&Path>,
) -> Result<ImportedConnectionDraft, ConnectionImportError> {
    let content = read_sensitive_text_file(path)?;
    parse_xshell_content(&content, path, root)
}

fn parse_xshell_content(
    content: &str,
    path: &Path,
    root: Option<&Path>,
) -> Result<ImportedConnectionDraft, ConnectionImportError> {
    let mut fields = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut unsupported_fields = Vec::new();
    let mut password_unreadable = false;

    for line in content.lines() {
        let Some((key, value)) = parse_plain_setting(line) else {
            continue;
        };
        let normalized = normalize_key(&key);
        if looks_like_secret_key(&normalized) {
            if !holds_secret(value.as_bytes()) {
                continue;
            }
            password_unreadable |= is_password_key(&normalized);
            warnings.push("Password was not imported".to_string());
            unsupported_fields.push(key);
            continue;
        }
        if looks_like_proxy_key(&normalized) {
            warnings.push("Proxy/jump setting was not imported".to_string());
            unsupported_fields.push(key);
            continue;
        }
        fields.insert(normalized, value);
    }

    let is_xrdp = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xrdp"));
    let protocol = match pick_field(&fields, &["protocol"]) {
        Some(protocol) if protocol.eq_ignore_ascii_case("ssh") => ImportedConnectionProtocol::Ssh,
        Some(protocol) if protocol.eq_ignore_ascii_case("telnet") => {
            ImportedConnectionProtocol::Telnet
        }
        Some(protocol) if protocol.eq_ignore_ascii_case("rdp") => ImportedConnectionProtocol::Rdp,
        Some(_) => {
            return Err(ConnectionImportError::Invalid(
                "This session is neither SSH, Telnet nor RDP.",
            ));
        }
        None if is_xrdp => ImportedConnectionProtocol::Rdp,
        None => ImportedConnectionProtocol::Ssh,
    };

    if protocol == ImportedConnectionProtocol::Rdp {
        let host = pick_field(&fields, &["hostname", "host", "address"])
            .ok_or(ConnectionImportError::Invalid("Missing host."))?;
        let raw_port = pick_field(&fields, &["port"]);
        let port = raw_port
            .as_deref()
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|port| *port > 0)
            .unwrap_or_else(|| {
                if raw_port.is_some() {
                    warnings.push("Invalid port; defaulted to 3389".to_string());
                }
                3389
            });
        let raw_username = pick_field(&fields, &["username", "user", "loginname", "account"]);
        let raw_domain = pick_field(&fields, &["domain"]);
        let (username, domain) = match (raw_username, raw_domain) {
            (Some(user), Some(domain)) => (user, Some(domain)),
            (Some(user), None) => {
                if let Some((dom, name)) = user.split_once('\\')
                    && !dom.is_empty()
                    && !name.is_empty()
                {
                    (name.to_string(), Some(dom.to_string()))
                } else {
                    (user, None)
                }
            }
            (None, domain) => (String::new(), domain),
        };
        let name = pick_field(&fields, &["name", "sessionname", "label"])
            .unwrap_or_else(|| file_stem(path));
        let draft = ImportedConnectionDraft {
            source: ConnectionImportSource::Xshell,
            source_path: path.display().to_string(),
            name,
            group: group_from_path(path, root).or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string())),
            protocol: ImportedConnectionProtocol::Rdp,
            host,
            port,
            username,
            domain,
            initial_remote_path: None,
            auth_type: ImportedConnectionAuthType::Password,
            key_path: None,
            cert_path: None,
            proxy_chain: Vec::new(),
            warnings: dedupe(warnings),
            unsupported_fields: dedupe(unsupported_fields),
            importable: true,
            note: None,
            password: None,
            password_unreadable,
        };
        return Ok(draft);
    }

    draft_from_fields(
        ConnectionImportSource::Xshell,
        protocol,
        path,
        root,
        fields,
        warnings,
        unsupported_fields,
        password_unreadable,
    )
}

fn parse_xshell_archive(
    path: &Path,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    let file = fs::File::open(path).map_err(|_| ConnectionImportError::Unreadable)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|_| ConnectionImportError::Invalid("Invalid Xshell archive."))?;

    let mut drafts = Vec::new();
    let mut left = MAX_ARCHIVE_BYTES;
    for index in 0..archive.len().min(MAX_FOLDER_FILES) {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }

        let entry_path = decode_import_text(entry.name_raw()).replace('\\', "/");
        let entry_lower = entry_path.to_ascii_lowercase();
        if !entry_lower.ends_with(".xsh") && !entry_lower.ends_with(".xrdp") {
            continue;
        }

        // Sizes in the archive are only a claim, so the unpacked bytes are counted.
        let mut bytes = Zeroizing::new(Vec::new());
        let result = entry
            .take(left.min(MAX_ARCHIVE_ENTRY_BYTES + 1))
            .read_to_end(&mut bytes);
        left -= bytes.len() as u64;
        if left == 0 {
            return Err(ConnectionImportError::TooLarge);
        }
        if result.is_err() || bytes.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
            continue;
        }
        let content = Zeroizing::new(decode_import_text(&bytes));
        let virtual_path = Path::new(&entry_path);
        if let Ok(mut draft) =
            parse_xshell_content(&content, virtual_path, Some(Path::new("Xshell/Sessions")))
        {
            draft.source_path = format!("{}:{entry_path}", path.display());
            draft.group = xshell_archive_group(&entry_path)
                .or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string()));
            drafts.push(draft);
        }
    }

    if drafts.is_empty() {
        return Err(ConnectionImportError::Empty);
    }
    Ok(drafts)
}

fn parse_termius_file(path: &Path) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    let content = read_sensitive_text_file(path)?;
    let value: serde_json::Value = serde_json::from_str(&content)
        .map_err(|_| ConnectionImportError::Invalid("Invalid JSON."))?;

    let mut drafts = Vec::new();
    collect_termius_drafts(path, &value, None, &mut drafts);
    if drafts.is_empty() {
        return Err(ConnectionImportError::Empty);
    }
    Ok(drafts)
}

fn parse_windterm_file(path: &Path) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    let content = read_sensitive_text_file(path)?;
    let values: Vec<serde_json::Value> = serde_json::from_str(&content)
        .map_err(|_| ConnectionImportError::Invalid("Invalid JSON."))?;
    let mut drafts = Vec::new();

    for value in values {
        let serde_json::Value::Object(map) = value else {
            continue;
        };
        let protocol = pick_json_string(&map, &["session.protocol"]).unwrap_or_default();
        let Some(protocol @ (ImportedConnectionProtocol::Ssh | ImportedConnectionProtocol::Telnet)) =
            export::protocol(&protocol)
        else {
            continue;
        };
        let target = pick_json_string(&map, &["session.target"]).unwrap_or_default();
        let (host, username) = parse_windterm_target(&target);
        if host.is_empty() {
            continue;
        }
        let name = pick_json_string(&map, &["session.label"]).unwrap_or_else(|| host.clone());
        let port = pick_json_u16(&map, &["session.port"])
            .filter(|port| *port > 0)
            .unwrap_or(protocol.default_port());
        let group = pick_json_string(&map, &["session.group"])
            .and_then(|value| group_from_segments(value.split('>')));

        let mut unsupported_fields = Vec::new();
        collect_secret_json_keys(&map, &mut unsupported_fields);
        let warnings = if unsupported_fields.is_empty() {
            Vec::new()
        } else {
            vec!["Password was not imported".to_string()]
        };
        let password_unreadable = names_password(&unsupported_fields);
        let draft = ImportedConnectionDraft {
            source: ConnectionImportSource::WindTerm,
            source_path: path.display().to_string(),
            name,
            group: group.or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string())),
            protocol,
            host,
            port,
            username,
            domain: None,
            initial_remote_path: None,
            auth_type: ImportedConnectionAuthType::Password,
            key_path: None,
            cert_path: None,
            proxy_chain: Vec::new(),
            warnings: dedupe(warnings),
            unsupported_fields: dedupe(unsupported_fields),
            importable: true,
            note: None,
            password: None,
            password_unreadable,
        };
        drafts.push(draft);
    }

    if drafts.is_empty() {
        return Err(ConnectionImportError::Empty);
    }
    Ok(drafts)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ElectermBookmarksFile {
    #[serde(default)]
    bookmark_groups: Vec<ElectermBookmarkGroup>,
    #[serde(default)]
    bookmarks: Vec<ElectermBookmark>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ElectermBookmarkGroup {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    bookmark_ids: Vec<String>,
    #[serde(default)]
    bookmark_group_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ElectermBookmark {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    host: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    auth_type: String,
    #[serde(default, deserialize_with = "deserialize_optional_port")]
    port: Option<u16>,
    #[serde(default, rename = "type")]
    session_type: String,
    #[serde(default)]
    enable_ssh: Option<bool>,
    #[serde(default)]
    use_ssh_agent: bool,
    #[serde(default)]
    password: Option<IgnoredSensitiveField>,
    #[serde(default)]
    passphrase: Option<IgnoredSensitiveField>,
    #[serde(default)]
    private_key: Option<IgnoredSensitiveField>,
    #[serde(default)]
    certificate: Option<IgnoredSensitiveField>,
    #[serde(default)]
    proxy: Option<IgnoredSensitiveField>,
    #[serde(default)]
    ssh_tunnels: CollectionPresence,
    #[serde(default)]
    connection_hoppings: CollectionPresence,
}

fn parse_electerm_file(path: &Path) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    let content = read_sensitive_text_file(path)?;
    let trimmed = content.trim_start();
    let file = if trimmed.starts_with('[') {
        ElectermBookmarksFile {
            bookmark_groups: Vec::new(),
            bookmarks: serde_json::from_str(trimmed)
                .map_err(|_| ConnectionImportError::Invalid("Invalid Electerm bookmarks JSON."))?,
        }
    } else {
        serde_json::from_str(trimmed)
            .map_err(|_| ConnectionImportError::Invalid("Invalid Electerm bookmarks JSON."))?
    };
    let groups_by_id = file
        .bookmark_groups
        .into_iter()
        .map(|group| (group.id.clone(), group))
        .collect::<HashMap<_, _>>();
    let bookmark_groups = electerm_bookmark_group_map(&groups_by_id);
    let mut drafts = file
        .bookmarks
        .into_iter()
        .filter_map(|bookmark| {
            electerm_bookmark_to_draft(path, bookmark, &groups_by_id, &bookmark_groups)
        })
        .collect::<Vec<_>>();

    if drafts.is_empty() {
        return Err(ConnectionImportError::Empty);
    }
    drafts.sort_by(|left, right| left.source_path.cmp(&right.source_path));
    Ok(drafts)
}

fn electerm_bookmark_group_map(
    groups: &HashMap<String, ElectermBookmarkGroup>,
) -> HashMap<String, String> {
    let mut bookmark_groups = HashMap::new();
    for (group_id, group) in groups {
        for bookmark_id in &group.bookmark_ids {
            bookmark_groups
                .entry(bookmark_id.clone())
                .or_insert_with(|| group_id.clone());
        }
    }
    bookmark_groups
}

fn electerm_group_segments(
    group_id: &str,
    groups: &HashMap<String, ElectermBookmarkGroup>,
) -> Option<Vec<String>> {
    let mut child_to_parent = HashMap::<&str, &str>::new();
    for (parent_id, group) in groups {
        for child_id in &group.bookmark_group_ids {
            child_to_parent
                .entry(child_id.as_str())
                .or_insert(parent_id.as_str());
        }
    }

    let mut segments = Vec::new();
    let mut visited = HashSet::new();
    let mut current = group_id;
    while visited.insert(current) {
        let group = groups.get(current)?;
        if !group.title.trim().is_empty() {
            segments.push(group.title.trim().to_string());
        }
        let Some(parent_id) = child_to_parent.get(current) else {
            break;
        };
        current = parent_id;
    }
    segments.reverse();
    (!segments.is_empty()).then_some(segments)
}

fn electerm_bookmark_to_draft(
    path: &Path,
    bookmark: ElectermBookmark,
    groups: &HashMap<String, ElectermBookmarkGroup>,
    bookmark_groups: &HashMap<String, String>,
) -> Option<ImportedConnectionDraft> {
    let protocol = match export::protocol(&bookmark.session_type)? {
        ImportedConnectionProtocol::Ssh if bookmark.enable_ssh != Some(false) => {
            ImportedConnectionProtocol::Ssh
        }
        ImportedConnectionProtocol::Telnet => ImportedConnectionProtocol::Telnet,
        _ => return None,
    };
    let host = bookmark.host.trim().to_string();
    if host.is_empty() {
        return None;
    }
    let name = if bookmark.title.trim().is_empty() {
        host.clone()
    } else {
        bookmark.title.trim().to_string()
    };
    let username = if bookmark.username.trim().is_empty() {
        String::new()
    } else {
        bookmark.username.trim().to_string()
    };
    let group_segments = bookmark_groups
        .get(&bookmark.id)
        .and_then(|group_id| electerm_group_segments(group_id, groups));
    let group = group_segments
        .as_ref()
        .and_then(|segments| group_from_segments(segments.iter().map(String::as_str)))
        .or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string()));
    let mut warnings = Vec::new();
    let mut unsupported_fields = Vec::new();

    if saved(&bookmark.password) || saved(&bookmark.passphrase) {
        warnings.push("Password was not imported".to_string());
    }
    if saved(&bookmark.password) {
        unsupported_fields.push("password".to_string());
    }
    if saved(&bookmark.passphrase) {
        unsupported_fields.push("passphrase".to_string());
    }
    if saved(&bookmark.private_key) || saved(&bookmark.certificate) {
        warnings.push("Private key material was not imported".to_string());
    }
    if saved(&bookmark.private_key) {
        unsupported_fields.push("privateKey".to_string());
    }
    if saved(&bookmark.certificate) {
        unsupported_fields.push("certificate".to_string());
    }
    if saved(&bookmark.proxy) || bookmark.connection_hoppings.0 {
        warnings.push("Proxy/jump setting was not imported".to_string());
    }
    if saved(&bookmark.proxy) {
        unsupported_fields.push("proxy".to_string());
    }
    if bookmark.connection_hoppings.0 {
        unsupported_fields.push("connectionHoppings".to_string());
    }
    if bookmark.ssh_tunnels.0 {
        warnings.push("Port forwarding settings were not imported".to_string());
        unsupported_fields.push("sshTunnels".to_string());
    }
    let auth_type = if bookmark.auth_type.eq_ignore_ascii_case("agent")
        || (bookmark.auth_type.trim().is_empty() && bookmark.use_ssh_agent)
    {
        ImportedConnectionAuthType::Agent
    } else {
        // Secret-backed Electerm auth falls back to a normal credential prompt.
        ImportedConnectionAuthType::Password
    };
    let source_suffix = if bookmark.id.is_empty() {
        &name
    } else {
        &bookmark.id
    };
    let draft = ImportedConnectionDraft {
        source: ConnectionImportSource::Electerm,
        source_path: format!("{}:{source_suffix}", path.display()),
        name,
        group,
        protocol,
        host,
        port: bookmark.port.unwrap_or(protocol.default_port()),
        username,
        domain: None,
        initial_remote_path: None,
        auth_type,
        key_path: None,
        cert_path: None,
        proxy_chain: Vec::new(),
        warnings: dedupe(warnings),
        unsupported_fields: dedupe(unsupported_fields),
        importable: true,
        note: None,
        password: None,
        password_unreadable: saved(&bookmark.password),
    };
    Some(draft)
}

#[derive(Deserialize)]
struct FinalShellFolder {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    delete_time: u64,
}

#[derive(Deserialize)]
struct FinalShellConnection {
    #[serde(default)]
    name: String,
    #[serde(default)]
    host: String,
    #[serde(default, deserialize_with = "deserialize_optional_port")]
    port: Option<u16>,
    #[serde(default)]
    user_name: Option<String>,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    conection_type: Option<i64>,
    #[serde(default)]
    delete_time: u64,
    #[serde(default)]
    password: Option<IgnoredSensitiveField>,
    #[serde(default)]
    secret_key_id: Option<String>,
    #[serde(default)]
    proxy_id: Option<String>,
    #[serde(default)]
    port_forwarding_list: CollectionPresence,
}

fn parse_finalshell_directory(
    root: &Path,
) -> Result<Vec<ImportedConnectionDraft>, ConnectionImportError> {
    let mut files = Vec::new();
    visit_files(root, &mut |path| {
        files.push(path.to_path_buf());
    })?;
    files.sort();

    let mut folders = HashMap::new();
    for path in files.iter().filter(|path| {
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("folder.json"))
    }) {
        let Ok(folder) = read_sensitive_json::<FinalShellFolder>(path) else {
            continue;
        };
        if folder.delete_time == 0 && !folder.id.trim().is_empty() {
            folders.insert(folder.id.clone(), folder);
        }
    }

    let mut drafts = Vec::new();
    for path in files.iter().filter(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with("_connect_config.json"))
    }) {
        let Ok(connection) = read_sensitive_json::<FinalShellConnection>(path) else {
            continue;
        };
        if let Some(draft) = finalshell_connection_to_draft(path, connection, &folders) {
            drafts.push(draft);
        }
    }

    if drafts.is_empty() {
        return Err(ConnectionImportError::Empty);
    }
    Ok(drafts)
}

fn read_sensitive_json<T>(path: &Path) -> Result<T, ConnectionImportError>
where
    T: for<'de> Deserialize<'de>,
{
    let content = read_sensitive_text_file(path)?;
    serde_json::from_str(content.as_str())
        .map_err(|_| ConnectionImportError::Invalid("Invalid FinalShell JSON."))
}

fn finalshell_group_segments(
    parent_id: &str,
    folders: &HashMap<String, FinalShellFolder>,
) -> Option<Vec<String>> {
    if parent_id.trim().is_empty() || matches!(parent_id, "root" | "0") {
        return None;
    }
    let mut segments = Vec::new();
    let mut visited = HashSet::new();
    let mut current = parent_id;
    while visited.insert(current) {
        let folder = folders.get(current)?;
        if !folder.name.trim().is_empty() {
            segments.push(folder.name.trim().to_string());
        }
        let Some(parent_id) = folder.parent_id.as_deref() else {
            break;
        };
        if parent_id.trim().is_empty() || matches!(parent_id, "root" | "0") {
            break;
        }
        current = parent_id;
    }
    segments.reverse();
    (!segments.is_empty()).then_some(segments)
}

fn finalshell_connection_to_draft(
    path: &Path,
    connection: FinalShellConnection,
    folders: &HashMap<String, FinalShellFolder>,
) -> Option<ImportedConnectionDraft> {
    if connection.delete_time != 0 || connection.conection_type != Some(100) {
        return None;
    }
    let host = connection.host.trim().to_string();
    if host.is_empty() {
        return None;
    }
    let name = if connection.name.trim().is_empty() {
        host.clone()
    } else {
        connection.name.trim().to_string()
    };
    let username = connection
        .user_name
        .as_deref()
        .map(str::trim)
        .filter(|username| !username.is_empty())
        .map(str::to_string)
        .unwrap_or_default();
    let group_segments = connection
        .parent_id
        .as_deref()
        .and_then(|parent_id| finalshell_group_segments(parent_id, folders));
    let group = group_segments
        .as_ref()
        .and_then(|segments| group_from_segments(segments.iter().map(String::as_str)))
        .or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string()));
    let mut warnings = Vec::new();
    let mut unsupported_fields = Vec::new();
    if saved(&connection.password) {
        warnings.push("Password was not imported".to_string());
        unsupported_fields.push("password".to_string());
    }
    if connection
        .secret_key_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
    {
        warnings.push("Private key reference was not imported".to_string());
        unsupported_fields.push("secret_key_id".to_string());
    }
    if connection
        .proxy_id
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty() && value != "0")
    {
        warnings.push("Proxy/jump setting was not imported".to_string());
        unsupported_fields.push("proxy_id".to_string());
    }
    if connection.port_forwarding_list.0 {
        warnings.push("Port forwarding settings were not imported".to_string());
        unsupported_fields.push("port_forwarding_list".to_string());
    }
    let draft = ImportedConnectionDraft {
        source: ConnectionImportSource::FinalShell,
        source_path: path.display().to_string(),
        name,
        group,
        protocol: ImportedConnectionProtocol::Ssh,
        host,
        port: connection.port.unwrap_or(22),
        username,
        domain: None,
        initial_remote_path: None,
        auth_type: ImportedConnectionAuthType::Password,
        key_path: None,
        cert_path: None,
        proxy_chain: Vec::new(),
        warnings: dedupe(warnings),
        unsupported_fields: dedupe(unsupported_fields),
        importable: true,
        note: None,
        password: None,
        password_unreadable: saved(&connection.password),
    };
    Some(draft)
}

#[allow(clippy::too_many_arguments)]
fn draft_from_fields(
    source: ConnectionImportSource,
    protocol: ImportedConnectionProtocol,
    path: &Path,
    root: Option<&Path>,
    fields: BTreeMap<String, String>,
    mut warnings: Vec<String>,
    unsupported_fields: Vec<String>,
    password_unreadable: bool,
) -> Result<ImportedConnectionDraft, ConnectionImportError> {
    let host = pick_field(&fields, &["hostname", "host", "address", "ssh2hostname"])
        .ok_or(ConnectionImportError::Invalid("Missing host."))?;
    let username = pick_field(
        &fields,
        &["username", "user", "loginname", "account", "userid"],
    )
    .unwrap_or_default();
    let raw_port = pick_field(&fields, &["port", "sshport"]);
    let port = raw_port
        .as_deref()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port > 0)
        .unwrap_or_else(|| {
            if raw_port.is_some() {
                warnings.push(format!(
                    "Invalid port; defaulted to {}",
                    protocol.default_port()
                ));
            }
            protocol.default_port()
        });
    let name =
        pick_field(&fields, &["name", "sessionname", "label"]).unwrap_or_else(|| file_stem(path));
    let key_path = pick_field(
        &fields,
        &[
            "identityfilename",
            "identityfilenamev2",
            "privatekey",
            "privatekeypath",
            "keyfile",
            "keypath",
            "publickeyfile",
        ],
    );
    let cert_path = pick_field(&fields, &["certificatefile", "certificatepath", "certpath"]);
    let auth_type = if cert_path.is_some() {
        ImportedConnectionAuthType::Certificate
    } else if key_path.is_some() {
        ImportedConnectionAuthType::Key
    } else {
        ImportedConnectionAuthType::Password
    };
    let draft = ImportedConnectionDraft {
        source,
        source_path: path.display().to_string(),
        name,
        group: group_from_path(path, root).or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string())),
        protocol,
        host,
        port,
        username,
        domain: None,
        initial_remote_path: None,
        auth_type,
        key_path,
        cert_path,
        proxy_chain: Vec::new(),
        warnings: dedupe(warnings),
        unsupported_fields: dedupe(unsupported_fields),
        importable: true,
        note: None,
        password: None,
        password_unreadable,
    };
    Ok(draft)
}

fn collect_termius_drafts(
    path: &Path,
    value: &serde_json::Value,
    group: Option<String>,
    drafts: &mut Vec<ImportedConnectionDraft>,
) {
    match value {
        serde_json::Value::Object(map) => {
            let next_group = map
                .get("group")
                .or_else(|| map.get("folder"))
                .or_else(|| map.get("folderName"))
                .and_then(value_as_string)
                .or(group);

            if let Some(host) = pick_json_string(map, &["hostname", "host", "address"]) {
                let username =
                    pick_json_string(map, &["username", "user", "login"]).unwrap_or_default();
                let port = pick_json_u16(map, &["port"])
                    .filter(|port| *port > 0)
                    .unwrap_or(22);
                let name = pick_json_string(map, &["label", "name", "title"])
                    .unwrap_or_else(|| host.clone());
                let key_path =
                    pick_json_string(map, &["identityFile", "keyPath", "privateKeyPath"]);
                let cert_path = pick_json_string(map, &["certificateFile", "certPath"]);
                let mut warnings = Vec::new();
                let mut unsupported_fields = Vec::new();
                collect_secret_json_keys(map, &mut unsupported_fields);
                if !unsupported_fields.is_empty() {
                    warnings.push("Password was not imported".to_string());
                }
                let auth_type = if cert_path.is_some() {
                    ImportedConnectionAuthType::Certificate
                } else if key_path.is_some() {
                    ImportedConnectionAuthType::Key
                } else {
                    ImportedConnectionAuthType::Password
                };
                let password_unreadable = names_password(&unsupported_fields);
                let draft = ImportedConnectionDraft {
                    source: ConnectionImportSource::Termius,
                    source_path: path.display().to_string(),
                    name,
                    group: next_group
                        .and_then(|group| group_from_segments(group.split('/')))
                        .or_else(|| Some(DEFAULT_IMPORTED_GROUP.to_string())),
                    protocol: ImportedConnectionProtocol::Ssh,
                    host,
                    port,
                    username,
                    domain: None,
                    initial_remote_path: None,
                    auth_type,
                    key_path,
                    cert_path,
                    proxy_chain: Vec::new(),
                    warnings: dedupe(warnings),
                    unsupported_fields: dedupe(unsupported_fields),
                    importable: true,
                    note: None,
                    password: None,
                    password_unreadable,
                };
                drafts.push(draft);
                return;
            }

            for child in map.values() {
                collect_termius_drafts(path, child, next_group.clone(), drafts);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_termius_drafts(path, item, group.clone(), drafts);
            }
        }
        _ => {}
    }
}

fn parse_securecrt_setting(line: &str) -> Option<(String, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return None;
    }
    let (_, rest) = trimmed.split_once(':')?;
    let (key_part, value_part) = rest.split_once('=')?;
    Some((unquote(key_part.trim()), value_part.trim()))
}

fn parse_plain_setting(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with(';')
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return None;
    }
    let (key, value) = trimmed.split_once('=')?;
    Some((key.trim().to_string(), unquote(value.trim())))
}

fn normalize_key(key: &str) -> String {
    key.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

/// The login password of the server, not a passphrase or a proxy password.
fn is_password_key(key: &str) -> bool {
    matches!(
        key,
        "password" | "passwordv2" | "encryptedpassword" | "passwordencrypted"
    )
}

/// Whether the value of a secret setting is more than an empty string or a zero.
fn holds_secret(value: &[u8]) -> bool {
    !value.eq_ignore_ascii_case(b"false")
        && value
            .iter()
            .any(|byte| *byte != b'0' && !byte.is_ascii_whitespace())
}

fn looks_like_secret_key(key: &str) -> bool {
    key.contains("password")
        || key.contains("passphrase")
        || key.contains("credential")
        || key.contains("vault")
        || key.contains("ciphertext")
        || key.contains("secret")
}

fn looks_like_proxy_key(key: &str) -> bool {
    key.contains("proxy")
        || key.contains("firewall")
        || key.contains("jumphost")
        || key.contains("jumpserver")
        || key.contains("bastion")
        || key.contains("gateway")
        || key.contains("socks")
}

fn is_imported_connection_field(key: &str) -> bool {
    matches!(
        key,
        "protocolname"
            | "protocol"
            | "hostname"
            | "host"
            | "address"
            | "ssh2hostname"
            | "username"
            | "user"
            | "loginname"
            | "account"
            | "userid"
            | "port"
            | "sshport"
            | "ssh2port"
            | "name"
            | "sessionname"
            | "label"
            | "identityfilename"
            | "identityfilenamev2"
            | "privatekeypath"
            | "keyfile"
            | "keypath"
            | "publickeyfile"
            | "certificatefile"
            | "certificatepath"
            | "certpath"
    )
}

fn pick_field(fields: &BTreeMap<String, String>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| fields.get(*key).filter(|value| !value.trim().is_empty()))
        .cloned()
}

fn pick_json_string(
    map: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<String> {
    keys.iter()
        .find_map(|key| map.get(*key).and_then(value_as_string))
        .filter(|value| !value.trim().is_empty())
}

fn pick_json_u16(map: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<u16> {
    keys.iter().find_map(|key| match map.get(*key)? {
        serde_json::Value::Number(number) => {
            number.as_u64().and_then(|value| u16::try_from(value).ok())
        }
        serde_json::Value::String(value) => value.parse::<u16>().ok(),
        _ => None,
    })
}

fn value_as_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(value) => Some(value.clone()),
        _ => None,
    }
}

fn collect_secret_json_keys(
    map: &serde_json::Map<String, serde_json::Value>,
    unsupported_fields: &mut Vec<String>,
) {
    for (key, value) in map {
        let present = match value {
            serde_json::Value::Null | serde_json::Value::Bool(_) => false,
            serde_json::Value::String(value) => !value.is_empty(),
            _ => true,
        };
        if present && looks_like_secret_key(&normalize_key(key)) {
            unsupported_fields.push(key.clone());
        }
    }
}

fn names_password(unsupported_fields: &[String]) -> bool {
    unsupported_fields
        .iter()
        .any(|key| normalize_key(key).contains("password"))
}

fn group_from_path(path: &Path, root: Option<&Path>) -> Option<String> {
    let root = root?;
    let relative = path.strip_prefix(root).ok()?;
    let parent = relative.parent()?;
    if parent.as_os_str().is_empty() {
        return None;
    }
    Some(format!(
        "{}/{}",
        DEFAULT_IMPORTED_GROUP,
        parent
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    ))
}

fn group_from_segments<'a>(segments: impl Iterator<Item = &'a str>) -> Option<String> {
    let normalized = segments
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    if normalized.is_empty() {
        return None;
    }
    Some(format!(
        "{}/{}",
        DEFAULT_IMPORTED_GROUP,
        normalized.join("/")
    ))
}

fn xshell_archive_group(entry_path: &str) -> Option<String> {
    let parent = Path::new(entry_path).parent()?.to_string_lossy();
    if parent == "Xshell/Sessions" {
        return None;
    }
    let stripped = parent
        .strip_prefix("Xshell/Sessions/")
        .or_else(|| parent.strip_prefix("Xshell/"))
        .unwrap_or(&parent);
    group_from_segments(stripped.split('/'))
}

fn parse_windterm_target(target: &str) -> (String, String) {
    let trimmed = target.trim();
    if let Some((username, host)) = trimmed.rsplit_once('@') {
        let username = username.trim();
        let host = host.trim();
        if !username.is_empty() && !host.is_empty() {
            return (host.to_string(), username.to_string());
        }
    }
    (trimmed.to_string(), String::new())
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "Imported connection".to_string())
}

fn unquote(value: &str) -> String {
    let trimmed = value.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(trimmed)
        .to_string()
}

fn dedupe(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

#[cfg(test)]
mod tests;

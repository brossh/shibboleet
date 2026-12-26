//! File work for agents over SFTP.
//!
//! Looking is immediate. A change is prepared first: the paths are resolved on
//! the server, and the person sees what will happen. When it runs, it is
//! prepared again, and it goes ahead only if the files still look the same, so
//! what was approved is what happens.

use super::activity::Undo;
use super::*;
use crate::mirror::local_name_ok;
use crate::transfers::{Direction, IfExists, JobState};
use crate::widgets::human_size;
use brossh_control::agent::*;
use brossh_control::TransferDirection;
use sha2::{Digest, Sha256};
use ssh_transport::sftp::{join_remote, parent_remote, EntryKind, RemoteStat, SftpClient};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Largest file that can be read or edited as text.
const MAX_TEXT_FILE: u64 = 2 * 1024 * 1024;
/// Most text returned by one read.
const MAX_READ: usize = 256 * 1024;
const MAX_LINES: u32 = 2000;
const MAX_LISTED: u32 = 5000;
/// Files and folders one recursive action may touch.
const MAX_TREE: usize = 20_000;
/// Files one upload or download may put into the transfer queue.
const MAX_TRANSFER: usize = 2000;
const PREVIEW_ITEMS: usize = 200;

/// A change that is ready to be shown to a person.
#[derive(Debug)]
pub(super) struct Prepared {
    /// The request with every path resolved.
    pub op: FileOp,
    pub summary: String,
    pub preview: ActionPreview,
    /// Fingerprint of everything the preview depends on.
    pub basis: String,
    /// Remote paths that change. Empty when no allowed folder may cover it.
    pub covers: Vec<String>,
    /// Creates only new files in the agent download folder.
    pub harmless: bool,
    /// The answer when there is nothing to do.
    pub nothing: Option<String>,
}

/// What the file window shows while the agent works.
pub(super) struct Place {
    pub folder: String,
    pub item: Option<String>,
}

pub(super) fn is_change(op: &FileOp) -> bool {
    !matches!(op, FileOp::List { .. } | FileOp::Stat { .. } | FileOp::Read { .. } | FileOp::Hash { .. })
}

/// Whether a request could leave something different on the server.
pub(super) fn changes_server(op: &FileOp) -> bool {
    is_change(op) && !matches!(op, FileOp::Download { .. } | FileOp::Sync { dry_run: true, .. } | FileOp::Sync { direction: TransferDirection::Download, .. })
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(super) fn name_of(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

fn kind_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::File => "file",
        EntryKind::Directory => "directory",
        EntryKind::Symlink => "symlink",
        EntryKind::Other => "other",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn item(path: String, stat: &RemoteStat) -> RemoteItem {
    let name = |name: &Option<String>, id: Option<u32>| name.clone().or_else(|| id.map(|n| n.to_string()));
    let owner = match (name(&stat.owner, stat.uid), name(&stat.group, stat.gid)) {
        (Some(user), Some(group)) => Some(format!("{user}:{group}")),
        (one, other) => one.or(other),
    };
    RemoteItem {
        path,
        kind: kind_name(stat.kind).into(),
        size: stat.size,
        mode: stat.permissions.map(|mode| format!("{mode:04o}")),
        modified: stat.modified
            .and_then(|t| chrono::DateTime::from_timestamp(i64::from(t), 0))
            .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        owner,
    }
}

/// `*` matches any run of characters and `?` one character.
fn matches(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < n.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            i += 1;
            j += 1;
        } else if let Some((at, from)) = star {
            i = at + 1;
            j = from + 1;
            star = Some((at, from + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// The path as the server knows it. A link in the last place is followed only
/// when `follow` is set, so that deleting or moving a link touches the link.
async fn resolve(sftp: &SftpClient, path: &str, follow: bool) -> Result<String, String> {
    if path.trim().is_empty() || path.contains('\0') || path.len() > 4096 {
        return Err("a path on the server is required".into());
    }
    let absolute = if path.starts_with('/') {
        path.to_owned()
    } else {
        let home = sftp.canonicalize(".").await.map_err(text)?;
        let rest = path.strip_prefix("~/").unwrap_or(if path == "~" { "" } else { path });
        join_remote(&home, rest)
    };
    // The server resolves ".." after links; do not guess for it.
    if absolute.split('/').any(|part| part == "..") {
        return sftp.canonicalize(&absolute).await.map_err(text);
    }
    let absolute = command_risk::normalized(&absolute);
    if absolute == "/" {
        return Ok(absolute);
    }
    match sftp.lstat(&absolute).await {
        Ok(stat) if follow && stat.kind == EntryKind::Symlink => {
            return sftp.canonicalize(&absolute).await
                .map_err(|e| format!("{absolute} is a symbolic link that cannot be followed: {e}"));
        }
        Ok(stat) if stat.is_dir() => return sftp.canonicalize(&absolute).await.map_err(text),
        _ => {}
    }
    // Resolve the nearest folder that exists and keep the rest as written.
    let (mut folder, mut rest) = (parent_remote(&absolute), vec![name_of(&absolute).to_owned()]);
    while folder != "/" && !sftp.exists(&folder).await.map_err(text)? {
        if sftp.lstat(&folder).await.is_ok() {
            return Err(format!("{folder} is a symbolic link that leads nowhere"));
        }
        rest.push(name_of(&folder).to_owned());
        folder = parent_remote(&folder);
    }
    let mut out = sftp.canonicalize(&folder).await.map_err(text)?;
    for part in rest.iter().rev() {
        out = join_remote(&out, part);
    }
    Ok(out)
}

/// Reading a file follows the same rule as `cat` in the terminal.
fn may_read(path: &str) -> Result<(), String> {
    match command_risk::classify_for_agent(&format!("cat '{}'", path.replace('\'', "'\\''"))) {
        command_risk::Risk::Safe => Ok(()),
        command_risk::Risk::Dangerous(reason) => Err(format!(
            "reading {path} needs the administrator's decision ({reason}); ask for it with run_command and cat"
        )),
    }
}

/// An open folder does not cover a change that touches a file with secrets.
fn asks_if_private(path: &str, covers: Vec<String>) -> Vec<String> {
    if may_read(path).is_ok() { covers } else { Vec::new() }
}

/// The paths on the server a request names.
fn remote_paths(op: &FileOp) -> Vec<&str> {
    match op {
        FileOp::List { path, .. } | FileOp::Stat { path } | FileOp::Read { path, .. } | FileOp::Hash { path, .. } | FileOp::Write { path, .. }
        | FileOp::Edit { path, .. } | FileOp::MakeDir { path, .. } | FileOp::Delete { path, .. } | FileOp::Chmod { path, .. } => vec![path],
        FileOp::Move { from, to } | FileOp::Copy { from, to } => vec![from, to],
        FileOp::Download { remote_path, .. } | FileOp::Upload { remote_path, .. } | FileOp::Sync { remote_path, .. } => vec![remote_path],
    }
}

async fn existing(sftp: &SftpClient, path: &str) -> Result<Option<RemoteStat>, String> {
    match sftp.lstat(path).await {
        Ok(stat) => Ok(Some(stat)),
        Err(TransportError::Sftp { kind: ssh_transport::SftpErrorKind::NotFound, .. }) => Ok(None),
        Err(e) => Err(text(e)),
    }
}

async fn must_exist(sftp: &SftpClient, path: &str) -> Result<RemoteStat, String> {
    existing(sftp, path).await?.ok_or_else(|| format!("{path} does not exist"))
}

async fn read_text(sftp: &SftpClient, path: &str) -> Result<(Vec<u8>, String), String> {
    let stat = must_exist(sftp, path).await?;
    if stat.kind != EntryKind::File {
        return Err(format!("{path} is a {}, not a regular file", kind_name(stat.kind)));
    }
    if stat.size > MAX_TEXT_FILE {
        return Err(format!("{path} is {} long; the limit for text is {}. Use run_command with head, tail or grep, or sftp_download",
            human_size(stat.size), human_size(MAX_TEXT_FILE)));
    }
    let bytes = sftp.read_file(path).await.map_err(text)?;
    let content = String::from_utf8(bytes.clone())
        .ok().filter(|t| !t.contains('\0'))
        .ok_or_else(|| format!("{path} is not UTF-8 text; use sftp_download or sftp_hash"))?;
    Ok((bytes, content))
}

/// Everything below `root`, links not followed, paths absolute.
async fn walk(sftp: &SftpClient, root: &str, limit: usize) -> Result<Vec<(String, RemoteStat)>, String> {
    let (mut found, mut folders) = (Vec::new(), vec![root.to_owned()]);
    while let Some(folder) = folders.pop() {
        for entry in sftp.list_dir(&folder).await.map_err(text)? {
            let path = join_remote(&folder, &entry.name);
            if entry.stat.is_dir() {
                folders.push(path.clone());
            }
            found.push((path, entry.stat));
            if found.len() > limit {
                return Err(format!("{root} holds more than {limit} files and folders; work on smaller parts, or use run_command"));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

fn fingerprint(entries: &[(String, RemoteStat)]) -> String {
    let mut all = String::new();
    for (path, stat) in entries {
        let _ = writeln!(all, "{path}\0{:?}\0{}\0{:?}", stat.kind, stat.size, stat.modified);
    }
    sha(all.as_bytes())
}

fn tree_text(entries: &[(String, RemoteStat)]) -> String {
    let files = entries.iter().filter(|(_, s)| !s.is_dir()).count();
    let folders = entries.len() - files;
    let size = entries.iter().filter(|(_, s)| s.kind == EntryKind::File).map(|(_, s)| s.size).sum();
    format!("{} in {}, {}", plural(files, "file", "files"), plural(folders, "folder", "folders"), human_size(size))
}

fn shorten(items: impl Iterator<Item = String>, total: usize) -> Vec<String> {
    let mut out: Vec<String> = items.take(PREVIEW_ITEMS).collect();
    if total > out.len() {
        out.push(format!("… and {} more", total - out.len()));
    }
    out
}

/// Things a person should notice about a path before saying yes.
fn warnings<'a>(paths: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut notes = Vec::new();
    for path in paths {
        if command_risk::is_login_file(path) {
            notes.push(format!("{path} runs at login or controls who may log in."));
        } else if command_risk::is_system_path(path) {
            notes.push(format!("{path} belongs to the system or its settings."));
        }
    }
    notes.dedup();
    notes
}

fn parse_mode(mode: &str) -> Result<u32, String> {
    let digits = mode.trim().trim_start_matches("0o");
    u32::from_str_radix(digits, 8).ok().filter(|m| *m <= 0o7777 && (3..=4).contains(&digits.len()))
        .ok_or_else(|| format!("'{mode}' is not an octal mode such as 644 or 0755"))
}

fn apply_edits(path: &str, content: &str, edits: &[TextEdit]) -> Result<String, String> {
    if edits.is_empty() {
        return Err("give at least one edit".into());
    }
    let windows_lines = content.contains("\r\n");
    let mut out = content.to_owned();
    for (n, edit) in edits.iter().enumerate() {
        let n = n + 1;
        if edit.old_text.is_empty() {
            return Err(format!("edit {n}: old_text is empty"));
        }
        let (mut old, mut new) = (edit.old_text.clone(), edit.new_text.clone());
        if windows_lines && !out.contains(&old) && !old.contains('\r') {
            (old, new) = (old.replace('\n', "\r\n"), new.replace("\r\n", "\n").replace('\n', "\r\n"));
        }
        match out.matches(&old).count() {
            0 => return Err(format!("edit {n}: old_text was not found in {path}; read the file again and copy the text exactly")),
            1 => {}
            many if !edit.replace_all => return Err(format!("edit {n}: old_text occurs {many} times in {path}; add surrounding lines or set replace_all")),
            _ => {}
        }
        out = out.replace(&old, &new);
    }
    Ok(out)
}

fn local_path(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path.trim());
    let plain = path.components().all(|c| !matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir));
    if !path.is_absolute() || !plain {
        return Err(format!("{} is not a full local path", path.display()));
    }
    Ok(path)
}

fn free_name(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (2..).map(|n| folder.join(format!("{stem} ({n}){extension}")))
        .find(|path| std::fs::symlink_metadata(path).is_err())
        .unwrap_or(first)
}

/// Files below a local folder (or the file itself) by relative path.
fn local_files(root: &Path) -> Result<(BTreeMap<String, crate::mirror::Node>, Vec<String>), String> {
    let mut skipped = Vec::new();
    let meta = std::fs::symlink_metadata(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let tree = if meta.is_dir() {
        crate::mirror::walk_local(root, &mut skipped)?.into_iter().collect()
    } else if meta.is_file() {
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
        BTreeMap::from([(String::new(), crate::mirror::Node { dir: false, size: meta.len(), mtime })])
    } else {
        return Err(format!("{} is not a regular file or folder", root.display()));
    };
    Ok((tree, skipped))
}

fn below_local(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').filter(|part| !part.is_empty()).fold(root.to_path_buf(), |p, part| p.join(part))
}

fn below_remote(root: &str, rel: &str) -> String {
    if rel.is_empty() { root.to_owned() } else { join_remote(root, rel) }
}

fn mirror_text(plan: &api::SftpMirrorInfo) -> String {
    format!("{} to copy, {} to create, {} to delete, {} unchanged",
        plural(plan.copied.len(), "file", "files"), plural(plan.created_folders.len(), "folder", "folders"),
        plan.deleted.len(), plan.unchanged)
}

/// Jobs that are not finished leave the queue when the action ends early.
struct Jobs<'a> {
    core: &'a Core,
    ids: Vec<u64>,
}

impl Drop for Jobs<'_> {
    fn drop(&mut self) {
        let open: Vec<u64> = self.core.transfers.jobs().iter().filter(|j| !j.state.finished()).map(|j| j.id).collect();
        for id in self.ids.iter().filter(|id| open.contains(id)) {
            let _ = self.core.transfers.remove(*id);
        }
    }
}

impl Core {
    /// Downloads for agents go here unless they ask for another place.
    pub fn agent_download_folder(&self) -> PathBuf {
        self.paths.agent_downloads.clone()
    }

    /// Whether a local path lies in the agent download folder, links included.
    fn in_download_folder(&self, path: &Path) -> bool {
        let root = self.agent_download_folder();
        let nearest = path.ancestors().skip(1).find(|p| p.exists());
        path != root && path.starts_with(&root)
            && match (nearest.and_then(|p| p.canonicalize().ok()), root.canonicalize()) {
                (Some(nearest), Ok(root)) => nearest.starts_with(&root),
                // The folder does not exist yet, so nothing in it can be a link.
                (_, Err(_)) => true,
                _ => false,
            }
    }

    /// Refuse a request that leaves the folders an assistant is limited to.
    pub(super) async fn agent_stays_inside(&self, live: &LiveSession, op: &FileOp, folders: &[String]) -> Result<(), String> {
        if folders.is_empty() { return Ok(()); }
        let sftp = live.session.sftp().await.map_err(text)?;
        let result = async {
            let mut allowed = Vec::new();
            for folder in folders {
                // A folder this server does not have allows nothing on it.
                if let Ok(full) = resolve(&sftp, folder, true).await { allowed.push(full); }
            }
            let allowed: Vec<&str> = allowed.iter().map(String::as_str).filter(|f| *f != "/").collect();
            for path in remote_paths(op) {
                // Both the link and what it leads to have to be inside.
                for follow in [false, true] {
                    let full = resolve(&sftp, path, follow).await?;
                    if !command_risk::under(&full, &allowed) {
                        return Err(format!("{full} is outside the folders the administrator opened to you: {}", folders.join(", ")));
                    }
                }
            }
            Ok(())
        }.await;
        let _ = sftp.close().await;
        result
    }

    /// Requests that change nothing.
    pub(super) async fn agent_look(&self, live: &LiveSession, op: &FileOp) -> Result<(FileReply, String, Place), String> {
        let sftp = live.session.sftp().await.map_err(text)?;
        let result = self.agent_look_with(&sftp, op).await;
        let _ = sftp.close().await;
        result
    }

    async fn agent_look_with(&self, sftp: &SftpClient, op: &FileOp) -> Result<(FileReply, String, Place), String> {
        match op {
            FileOp::List { path, pattern, recursive, limit } => {
                let root = resolve(sftp, path, true).await?;
                let limit = limit.unwrap_or(200).clamp(1, MAX_LISTED) as usize;
                let (mut items, mut unreadable, mut seen, mut truncated) = (Vec::new(), Vec::new(), 0usize, false);
                let mut folders = VecDeque::from([root.clone()]);
                'folders: while let Some(folder) = folders.pop_front() {
                    let entries = match sftp.list_dir(&folder).await {
                        Ok(entries) => entries,
                        Err(e) if folder == root => return Err(text(e)),
                        Err(_) => { unreadable.push(folder); continue; }
                    };
                    for entry in entries {
                        seen += 1;
                        let full = join_remote(&folder, &entry.name);
                        if *recursive && entry.stat.is_dir() {
                            folders.push_back(full.clone());
                        }
                        let relative = full[root.len()..].trim_start_matches('/');
                        let wanted = pattern.as_deref().is_none_or(|p| matches(p, if p.contains('/') { relative } else { &entry.name }));
                        if wanted && items.len() == limit || seen > 10 * MAX_TREE {
                            truncated = true;
                            break 'folders;
                        }
                        if wanted {
                            items.push(item(full, &entry.stat));
                        }
                    }
                }
                let said = match pattern {
                    Some(pattern) => format!("Look for {pattern} in {root}"),
                    None => format!("List {root}"),
                };
                let listing = FileListing { path: root.clone(), items, truncated, unreadable };
                Ok((FileReply { listing: Some(listing), ..FileReply::default() }, said, Place { folder: root, item: None }))
            }
            FileOp::Stat { path } => {
                let full = resolve(sftp, path, false).await?;
                let found = existing(sftp, &full).await?;
                let link_target = match &found {
                    Some(stat) if stat.kind == EntryKind::Symlink => sftp.read_link(&full).await.ok(),
                    _ => None,
                };
                let stat = FileStat { path: full.clone(), exists: found.is_some(), item: found.map(|s| item(full.clone(), &s)), link_target };
                Ok((FileReply { stat: Some(stat), ..FileReply::default() }, format!("Look at {full}"), at(&full)))
            }
            FileOp::Read { path, first_line, max_lines } => {
                let full = resolve(sftp, path, true).await?;
                may_read(&full)?;
                let (bytes, content) = read_text(sftp, &full).await?;
                let content = super::redact::for_agent(&content);
                let lines: Vec<&str> = content.split_inclusive('\n').collect();
                let first = first_line.unwrap_or(1).max(1) as usize;
                if first > lines.len().max(1) {
                    return Err(format!("{full} has only {} lines", lines.len()));
                }
                let mut shown = String::new();
                let mut last = first - 1;
                for line in lines.iter().skip(first - 1).take(max_lines.unwrap_or(MAX_LINES).clamp(1, 100_000) as usize) {
                    if shown.len() + line.len() > MAX_READ {
                        break;
                    }
                    shown.push_str(line);
                    last += 1;
                }
                if last < first && !lines.is_empty() {
                    return Err(format!("line {first} of {full} is longer than {}", human_size(MAX_READ as u64)));
                }
                let reply = FileText {
                    path: full.clone(), content: shown, first_line: first as u32, last_line: last as u32,
                    total_lines: lines.len() as u32, size: bytes.len() as u64, sha256: sha(&bytes), truncated: last < lines.len(),
                };
                Ok((FileReply { text: Some(reply), ..FileReply::default() }, format!("Read {full}"), at(&full)))
            }
            FileOp::Hash { path, algorithm } => {
                let full = resolve(sftp, path, true).await?;
                may_read(&full)?;
                let (digest, size) = match algorithm {
                    SftpHashAlgorithm::Md5 => sftp.digest::<md5::Md5>(&full).await,
                    SftpHashAlgorithm::Sha1 => sftp.digest::<sha1::Sha1>(&full).await,
                    SftpHashAlgorithm::Sha256 => sftp.digest::<Sha256>(&full).await,
                    SftpHashAlgorithm::Sha512 => sftp.digest::<sha2::Sha512>(&full).await,
                }.map_err(text)?;
                let hash = api::SftpHashInfo { path: full.clone(), algorithm: *algorithm, hex: hex::encode(digest), size };
                Ok((FileReply { hash: Some(hash), ..FileReply::default() }, format!("Checksum of {full}"), at(&full)))
            }
            _ => Err("this is a change, not a look".into()),
        }
    }

    /// Resolve a change and work out what a person must see before deciding.
    pub(super) async fn agent_prepare(&self, live: &LiveSession, op: &FileOp) -> Result<Prepared, String> {
        let sftp = live.session.sftp().await.map_err(text)?;
        let result = self.agent_prepare_with(&sftp, op).await;
        let _ = sftp.close().await;
        result
    }

    async fn agent_prepare_with(&self, sftp: &SftpClient, op: &FileOp) -> Result<Prepared, String> {
        let ready = |op: FileOp, summary: String, basis: String, covers: Vec<String>| Prepared {
            preview: ActionPreview { diff: None, items: Vec::new(), notes: warnings(&covers) },
            op, summary, basis, covers, harmless: false, nothing: None,
        };
        let hidden = super::redact::HIDDEN;
        if matches!(op, FileOp::Write { content, .. } if content.contains(hidden))
            || matches!(op, FileOp::Edit { edits, .. } if edits.iter().any(|e| e.old_text.contains(hidden) || e.new_text.contains(hidden))) {
            return Err(format!("the text contains {hidden}, which stands for a secret you cannot see; writing it would destroy the secret. Use sftp_edit on the parts around it"));
        }
        match op {
            FileOp::Write { path, content, overwrite, expected_sha256 } => {
                if content.len() as u64 > MAX_TEXT_FILE {
                    return Err(format!("the content is larger than {}; use sftp_upload", human_size(MAX_TEXT_FILE)));
                }
                let fixed = crate::line_endings::fixed_script(path.rsplit('/').next().unwrap_or(path), content.as_bytes())
                    .and_then(|bytes| String::from_utf8(bytes).ok());
                let content = fixed.as_ref().unwrap_or(content);
                let full = resolve(sftp, path, true).await?;
                let before = match existing(sftp, &full).await? {
                    None => None,
                    Some(stat) if stat.kind != EntryKind::File => return Err(format!("{full} is a {}", kind_name(stat.kind))),
                    Some(_) if !overwrite => return Err(format!("{full} already exists; use sftp_edit, or set overwrite")),
                    Some(stat) if stat.size > MAX_TEXT_FILE => return Err(format!("{full} is larger than {}; use sftp_upload to replace it", human_size(MAX_TEXT_FILE))),
                    Some(_) => Some(sftp.read_file(&full).await.map_err(text)?),
                };
                if before.is_none() && existing(sftp, &parent_remote(&full)).await?.is_none() {
                    return Err(format!("the folder {} does not exist; create it with sftp_mkdir", parent_remote(&full)));
                }
                let now = before.as_deref().map(sha);
                if let Some(expected) = expected_sha256.as_ref().filter(|e| !now.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(e))) {
                    return Err(format!("{full} is not the version you expected ({expected}); read it again"));
                }
                if before.as_deref() == Some(content.as_bytes()) {
                    return Ok(Prepared { nothing: Some(format!("{full} already has exactly this content")), ..ready(op.clone(), format!("Write {full}"), String::new(), Vec::new()) });
                }
                let resolved = FileOp::Write { path: full.clone(), content: content.clone(), overwrite: *overwrite, expected_sha256: expected_sha256.clone() };
                let verb = if before.is_some() { "Replace the contents of" } else { "Create" };
                let mut prepared = ready(resolved, String::new(), format!("{full} {now:?}"), vec![full.clone()]);
                let old = String::from_utf8_lossy(before.as_deref().unwrap_or_default());
                prepared.describe_text(verb, &full, &old, content);
                Ok(prepared)
            }
            FileOp::Edit { path, edits } => {
                let full = resolve(sftp, path, true).await?;
                let (bytes, content) = read_text(sftp, &full).await?;
                let after = apply_edits(&full, &content, edits)?;
                if after.len() as u64 > MAX_TEXT_FILE {
                    return Err(format!("{full} would become larger than {}", human_size(MAX_TEXT_FILE)));
                }
                let resolved = FileOp::Edit { path: full.clone(), edits: edits.clone() };
                if after == content {
                    return Ok(Prepared { nothing: Some(format!("the edits do not change {full}")), ..ready(resolved, format!("Edit {full}"), String::new(), Vec::new()) });
                }
                let mut prepared = ready(resolved, String::new(), format!("{full} {}", sha(&bytes)), asks_if_private(&full, vec![full.clone()]));
                prepared.describe_text("Edit", &full, &content, &after);
                Ok(prepared)
            }
            FileOp::MakeDir { path, parents } => {
                let full = resolve(sftp, path, true).await?;
                let resolved = FileOp::MakeDir { path: full.clone(), parents: *parents };
                match existing(sftp, &full).await? {
                    Some(stat) if stat.is_dir() => {
                        return Ok(Prepared { nothing: Some(format!("the folder {full} already exists")), ..ready(resolved, format!("Create folder {full}"), String::new(), Vec::new()) });
                    }
                    Some(stat) => return Err(format!("{full} is a {}", kind_name(stat.kind))),
                    None => {}
                }
                if !parents && existing(sftp, &parent_remote(&full)).await?.is_none() {
                    return Err(format!("{} does not exist; set parents to create it too", parent_remote(&full)));
                }
                Ok(ready(resolved, format!("Create folder {full}"), full.clone(), vec![full]))
            }
            FileOp::Move { from, to } | FileOp::Copy { from, to } => {
                let moving = matches!(op, FileOp::Move { .. });
                let from = resolve(sftp, from, !moving).await?;
                let source = must_exist(sftp, &from).await?;
                let mut to = resolve(sftp, to, true).await?;
                if from == "/" {
                    return Err("the root folder cannot be moved or copied".into());
                }
                if existing(sftp, &to).await?.is_some_and(|s| s.is_dir()) && to != from {
                    to = join_remote(&to, name_of(&from));
                }
                if existing(sftp, &to).await?.is_some() {
                    return Err(format!("{to} already exists; nothing is overwritten"));
                }
                if source.is_dir() && command_risk::under(&to, &[from.as_str()]) {
                    return Err(format!("{from} cannot go into itself"));
                }
                if existing(sftp, &parent_remote(&to)).await?.is_none() {
                    return Err(format!("the folder {} does not exist", parent_remote(&to)));
                }
                if moving {
                    let basis = format!("{to} {}", fingerprint(&[(from.clone(), source)]));
                    let resolved = FileOp::Move { from: from.clone(), to: to.clone() };
                    return Ok(ready(resolved, format!("Move {from} to {to}"), basis, vec![from, to]));
                }
                let resolved = FileOp::Copy { from: from.clone(), to: to.clone() };
                let mut entries = vec![(from.clone(), source.clone())];
                if source.is_dir() {
                    entries.extend(walk(sftp, &from, MAX_TREE).await?);
                }
                let links = entries.iter().filter(|(_, s)| !matches!(s.kind, EntryKind::File | EntryKind::Directory)).count();
                let size = if source.is_dir() { tree_text(&entries) } else { human_size(source.size) };
                let mut prepared = ready(resolved, format!("Copy {from} to {to} ({size})"), format!("{to} {}", fingerprint(&entries)), asks_if_private(&from, vec![to]));
                if links > 0 {
                    prepared.preview.notes.push(format!("{} not copied.", if links == 1 { "1 link or special file is".into() } else { format!("{links} links or special files are") }));
                }
                Ok(prepared)
            }
            FileOp::Delete { path, recursive } => {
                let full = resolve(sftp, path, false).await?;
                let stat = must_exist(sftp, &full).await?;
                let home = sftp.canonicalize(".").await.map_err(text)?;
                if full == "/" || command_risk::under(&home, &[full.as_str()]) {
                    return Err(format!("{full} holds the whole system or the home folder; it is not deleted for an agent"));
                }
                let mut entries = vec![(full.clone(), stat.clone())];
                if stat.is_dir() {
                    entries.extend(walk(sftp, &full, MAX_TREE).await?);
                    if entries.len() > 1 && !recursive {
                        return Err(format!("{full} is not empty ({}); set recursive to delete everything in it", tree_text(&entries[1..])));
                    }
                }
                let summary = match (stat.is_dir(), entries.len()) {
                    (true, 1) => format!("Delete the empty folder {full}"),
                    (true, _) => format!("Delete the folder {full} with everything in it ({})", tree_text(&entries)),
                    (false, _) => format!("Delete {full} ({})", human_size(stat.size)),
                };
                let resolved = FileOp::Delete { path: full.clone(), recursive: *recursive };
                // No allowed folder covers a deletion.
                let mut prepared = ready(resolved, summary, fingerprint(&entries), Vec::new());
                prepared.preview.notes = warnings([&full]);
                prepared.preview.notes.push("Deleted files cannot be brought back.".into());
                if entries.len() > 1 {
                    prepared.preview.items = shorten(entries.iter().map(|(p, s)| if s.is_dir() { format!("{p}/") } else { p.clone() }), entries.len());
                }
                Ok(prepared)
            }
            FileOp::Chmod { path, mode } => {
                let wanted = parse_mode(mode)?;
                let full = resolve(sftp, path, true).await?;
                let stat = must_exist(sftp, &full).await?;
                let resolved = FileOp::Chmod { path: full.clone(), mode: format!("{wanted:04o}") };
                let was = stat.permissions.map_or_else(|| "unknown".into(), |m| format!("{m:04o}"));
                if stat.permissions == Some(wanted) {
                    return Ok(Prepared { nothing: Some(format!("{full} already has the mode {was}")), ..ready(resolved, format!("Change permissions of {full}"), String::new(), Vec::new()) });
                }
                let mut prepared = ready(resolved, format!("Change permissions of {full} from {was} to {wanted:04o}"), format!("{full} {was}"), Vec::new());
                prepared.preview.notes = warnings([&full]);
                if wanted & 0o002 != 0 {
                    prepared.preview.notes.push("Every user on the server will be able to change it.".into());
                }
                if wanted & 0o6000 != 0 {
                    prepared.preview.notes.push("It will run with the rights of its owner or group.".into());
                }
                Ok(prepared)
            }
            FileOp::Download { remote_path, local_path: local } => {
                let full = resolve(sftp, remote_path, true).await?;
                let stat = must_exist(sftp, &full).await?;
                let target = match local {
                    Some(local) => local_path(local)?,
                    None => {
                        let name = name_of(&full);
                        free_name(&self.agent_download_folder(), if local_name_ok(name) { name } else { "download" })
                    }
                };
                if std::fs::symlink_metadata(&target).is_ok() {
                    return Err(format!("{} already exists on this computer; choose another name", target.display()));
                }
                let mut entries = vec![(full.clone(), stat.clone())];
                if stat.is_dir() {
                    entries.extend(walk(sftp, &full, MAX_TREE).await?);
                }
                let files = entries.iter().filter(|(_, s)| s.kind == EntryKind::File).count();
                if files > MAX_TRANSFER {
                    return Err(format!("{full} holds {files} files, and one download may have {MAX_TRANSFER}; pack them with tar first"));
                }
                let private = entries.iter().find(|(p, s)| s.kind == EntryKind::File && may_read(p).is_err()).map(|(p, _)| p.clone());
                let harmless = private.is_none() && self.in_download_folder(&target);
                let size = if stat.is_dir() { tree_text(&entries) } else { human_size(stat.size) };
                let resolved = FileOp::Download { remote_path: full.clone(), local_path: Some(target.display().to_string()) };
                let mut prepared = ready(resolved, format!("Download {full} to {} ({size})", target.display()), fingerprint(&entries), Vec::new());
                prepared.harmless = harmless;
                if let Some(private) = &private {
                    prepared.preview.notes.push(format!("{private} may hold passwords or keys. The agent can read what is downloaded."));
                }
                if !self.in_download_folder(&target) {
                    prepared.preview.notes.push(format!("The place is outside the agent download folder {}.", self.agent_download_folder().display()));
                }
                Ok(prepared)
            }
            FileOp::Upload { local_path: local, remote_path, overwrite } => {
                let source = local_path(local)?;
                let (tree, skipped) = local_files(&source)?;
                let single = tree.contains_key("");
                let files = tree.values().filter(|n| !n.dir).count();
                if files > MAX_TRANSFER {
                    return Err(format!("{} holds {files} files, and one upload may have {MAX_TRANSFER}; pack them into an archive first", source.display()));
                }
                let mut full = resolve(sftp, remote_path, true).await?;
                if single && existing(sftp, &full).await?.is_some_and(|s| s.is_dir()) {
                    let name = source.file_name().and_then(|n| n.to_str()).ok_or("the local file name is not valid Unicode")?;
                    full = join_remote(&full, name);
                }
                let mut replaced = Vec::new();
                let mut there = String::new();
                let target_exists = existing(sftp, &full).await?;
                if single || target_exists.is_some() {
                    for (rel, node) in &tree {
                        let path = below_remote(&full, rel);
                        if let Some(stat) = existing(sftp, &path).await? {
                            if stat.is_dir() != node.dir {
                                return Err(format!("{path} is a {} on the server", kind_name(stat.kind)));
                            }
                            if !node.dir {
                                let _ = writeln!(there, "{path} {} {:?}", stat.size, stat.modified);
                                replaced.push(path);
                            }
                        }
                    }
                }
                if !replaced.is_empty() && !overwrite {
                    return Err(format!("{} already on the server, for example {}; set overwrite to replace", plural(replaced.len(), "file is", "files are"), replaced[0]));
                }
                let size: u64 = tree.values().map(|n| n.size).sum();
                let mut basis = format!("{full}\n{there}");
                for (rel, node) in &tree {
                    let _ = writeln!(basis, "{rel} {} {} {:?}", node.dir, node.size, node.mtime);
                }
                let what = if single { human_size(size) } else { format!("{}, {}", plural(files, "file", "files"), human_size(size)) };
                let resolved = FileOp::Upload { local_path: source.display().to_string(), remote_path: full.clone(), overwrite: *overwrite };
                let mut prepared = ready(resolved, format!("Upload {} to {full} ({what})", source.display()), sha(basis.as_bytes()), Vec::new());
                prepared.preview.notes = warnings([&full]);
                if !replaced.is_empty() {
                    prepared.preview.notes.push(format!("Replaces {} on the server.", plural(replaced.len(), "file", "files")));
                }
                prepared.preview.notes.extend(skipped.into_iter().take(20).map(|s| format!("Skipped: {s}")));
                if !single {
                    prepared.preview.items = shorten(tree.iter().filter(|(_, n)| !n.dir).map(|(rel, _)| rel.clone()), files);
                }
                Ok(prepared)
            }
            FileOp::Sync { direction, local_path: local, remote_path, delete_extra, dry_run } => {
                let source = local_path(local)?;
                let full = resolve(sftp, remote_path, true).await?;
                if full == "/" {
                    return Err("the root folder cannot be synchronized".into());
                }
                let plan = crate::mirror::mirror(sftp, *direction, &source, &full, *delete_extra, true).await?;
                if plan.copied.len() + plan.deleted.len() + plan.created_folders.len() > MAX_TREE {
                    return Err(format!("the folders differ in more than {MAX_TREE} places; work on smaller parts"));
                }
                let (from, to) = match direction {
                    TransferDirection::Upload => (source.display().to_string(), full.clone()),
                    TransferDirection::Download => (full.clone(), source.display().to_string()),
                };
                let resolved = FileOp::Sync { direction: *direction, local_path: source.display().to_string(), remote_path: full.clone(), delete_extra: *delete_extra, dry_run: *dry_run };
                let verb = if *dry_run { "Compare" } else { "Synchronize" };
                let basis = sha(serde_json::to_string(&plan).map_err(text)?.as_bytes());
                let mut prepared = ready(resolved, format!("{verb} {from} with {to} ({})", mirror_text(&plan)), basis, Vec::new());
                if *dry_run {
                    prepared.harmless = self.in_download_folder(&source);
                    prepared.preview.notes.push("Nothing is changed, but the agent learns the file names in the local folder.".into());
                } else {
                    let changes = plan.copied.is_empty() && plan.created_folders.is_empty() && plan.deleted.is_empty();
                    prepared.nothing = changes.then(|| "both folders already match".into());
                    prepared.preview.notes = warnings([&full]);
                    if !plan.deleted.is_empty() {
                        prepared.preview.notes.push(format!("{} deleted from {to}.", plural(plan.deleted.len(), "item is", "items are")));
                    }
                }
                let lines = plan.deleted.iter().map(|p| format!("delete  {p}"))
                    .chain(plan.created_folders.iter().map(|p| format!("create  {p}/")))
                    .chain(plan.copied.iter().map(|p| format!("copy    {p}")));
                prepared.preview.items = shorten(lines, plan.deleted.len() + plan.created_folders.len() + plan.copied.len());
                Ok(prepared)
            }
            FileOp::List { .. } | FileOp::Stat { .. } | FileOp::Read { .. } | FileOp::Hash { .. } => Err("this is not a change".into()),
        }
    }

    /// Carry out a prepared change. `basis` is what the person was shown.
    pub(super) async fn agent_apply(&self, live: &LiveSession, op: &FileOp, basis: &str, agent: &str) -> Result<(String, Option<Undo>), String> {
        let sftp = live.session.sftp().await.map_err(text)?;
        let result = async {
            let prepared = self.agent_prepare_with(&sftp, op).await?;
            if prepared.basis != basis {
                return Err("the files changed after this was prepared, so nothing was done; look again and send a new request".into());
            }
            if let Some(nothing) = prepared.nothing {
                return Ok((nothing, None));
            }
            self.agent_apply_with(live, &sftp, &prepared.op, agent).await
        }.await;
        let _ = sftp.close().await;
        result
    }

    async fn agent_apply_with(&self, live: &LiveSession, sftp: &SftpClient, op: &FileOp, agent: &str) -> Result<(String, Option<Undo>), String> {
        match op {
            FileOp::Write { path, .. } | FileOp::Edit { path, .. } => {
                let before = match existing(sftp, path).await? {
                    Some(_) => Some(sftp.read_file(path).await.map_err(text)?),
                    None => None,
                };
                let after = match op {
                    FileOp::Write { content, .. } => content.clone().into_bytes(),
                    FileOp::Edit { edits, .. } => {
                        let old = String::from_utf8(before.clone().unwrap_or_default()).map_err(|_| format!("{path} is not text any more"))?;
                        apply_edits(path, &old, edits)?.into_bytes()
                    }
                    _ => unreachable!("only writes and edits get here"),
                };
                if let Err(e) = sftp.write_file(path, &after).await {
                    let restored = match &before {
                        Some(bytes) => sftp.write_file(path, bytes).await.is_ok(),
                        None => sftp.remove_file(path).await.is_ok(),
                    };
                    return Err(format!("{e}; {}", if restored { "the file is as it was before" } else { "the file may be incomplete, check it" }));
                }
                let after_sha256 = sha(&after);
                let message = format!("Saved {path} ({}, sha256 {after_sha256}).", human_size(after.len() as u64));
                Ok((message, Some(Undo::Contents { path: path.clone(), before, after_sha256 })))
            }
            FileOp::MakeDir { path, .. } => {
                let mut missing = vec![path.clone()];
                loop {
                    let above = parent_remote(&missing[missing.len() - 1]);
                    if existing(sftp, &above).await?.is_some() { break; }
                    missing.push(above);
                }
                for folder in missing.iter().rev() {
                    sftp.create_dir(folder).await.map_err(text)?;
                }
                Ok((format!("Created {path}."), None))
            }
            FileOp::Move { from, to } => {
                sftp.rename(from, to).await.map_err(text)?;
                Ok((format!("Moved {from} to {to}."), Some(Undo::MoveBack { from: to.clone(), to: from.clone() })))
            }
            FileOp::Copy { from, to } => {
                let mut entries = vec![(from.clone(), must_exist(sftp, from).await?)];
                if entries[0].1.is_dir() {
                    entries.extend(walk(sftp, from, MAX_TREE).await?);
                }
                let mut files = 0;
                for (path, stat) in &entries {
                    let target = format!("{to}{}", &path[from.len()..]);
                    match stat.kind {
                        EntryKind::Directory => sftp.create_dir(&target).await.map_err(text)?,
                        EntryKind::File => {
                            sftp.copy(path, &target).await.map_err(text)?;
                            files += 1;
                        }
                        _ => continue,
                    }
                    if let Some(mode) = stat.permissions.filter(|_| stat.kind == EntryKind::File) {
                        let _ = sftp.set_permissions(&target, mode & 0o777).await;
                    }
                }
                Ok((format!("Copied {from} to {to} ({}).", plural(files, "file", "files")), None))
            }
            FileOp::Delete { path, .. } => {
                let mut entries = vec![(path.clone(), must_exist(sftp, path).await?)];
                if entries[0].1.is_dir() {
                    entries.extend(walk(sftp, path, MAX_TREE).await?);
                }
                let folders = entries.iter().filter(|(_, stat)| stat.is_dir()).map(|(path, _)| path.clone());
                let gone = crate::junctions::Gone::from(folders, 16, |path| async move { sftp.remove_dir(&path).await.is_ok() }).await;
                // What was listed behind a junction is still there.
                entries.retain(|(path, _)| !gone.holds(&parent_remote(path)));
                for (path, stat) in entries.iter().rev().filter(|(path, _)| !gone.holds(path)) {
                    if stat.is_dir() { sftp.remove_dir(path).await } else { sftp.remove_file(path).await }
                        .map_err(|e| format!("{e}; part of it may already be deleted"))?;
                }
                Ok((format!("Deleted {path} ({}).", plural(entries.len(), "item", "items")), None))
            }
            FileOp::Chmod { path, mode } => {
                let after = parse_mode(mode)?;
                let before = must_exist(sftp, path).await?.permissions;
                sftp.set_permissions(path, after).await.map_err(text)?;
                Ok((format!("{path} now has the mode {after:04o}."), before.map(|before| Undo::Mode { path: path.clone(), before, after })))
            }
            FileOp::Download { remote_path, local_path } => {
                let target = PathBuf::from(local_path.as_deref().ok_or("the local path is missing")?);
                let stat = must_exist(sftp, remote_path).await?;
                let mut jobs = Vec::new();
                let mut skipped = 0;
                let make = |folder: &Path| std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()));
                make(target.parent().unwrap_or(&target))?;
                if stat.is_dir() {
                    make(&target)?;
                    for (path, stat) in walk(sftp, remote_path, MAX_TREE).await? {
                        let rel = path[remote_path.len()..].trim_start_matches('/');
                        let usable = rel.split('/').all(local_name_ok);
                        match stat.kind {
                            EntryKind::Directory if usable => make(&below_local(&target, rel))?,
                            EntryKind::File if usable => jobs.push((below_local(&target, rel), path)),
                            _ => skipped += 1,
                        }
                    }
                } else {
                    jobs.push((target.clone(), remote_path.clone()));
                }
                let done = self.agent_transfer(live, Direction::Download, jobs, IfExists::Fail, agent).await?;
                let left = if skipped > 0 { format!(" {} skipped: links, special files or names this computer cannot store.", plural(skipped, "item was", "items were")) } else { String::new() };
                Ok((format!("Downloaded {done} to {}.{left}", target.display()), None))
            }
            FileOp::Upload { local_path, remote_path, overwrite } => {
                let source = PathBuf::from(local_path);
                let (tree, _) = local_files(&source)?;
                let mut jobs = Vec::new();
                if !tree.contains_key("") && existing(sftp, remote_path).await?.is_none() {
                    sftp.create_dir(remote_path).await.map_err(text)?;
                }
                for (rel, node) in &tree {
                    let to = below_remote(remote_path, rel);
                    if !node.dir {
                        jobs.push((below_local(&source, rel), to));
                    } else if existing(sftp, &to).await?.is_none() {
                        sftp.create_dir(&to).await.map_err(text)?;
                    }
                }
                let policy = if *overwrite { IfExists::Overwrite } else { IfExists::Fail };
                let done = self.agent_transfer(live, Direction::Upload, jobs, policy, agent).await?;
                Ok((format!("Uploaded {done} to {remote_path}."), None))
            }
            FileOp::Sync { direction, local_path, remote_path, delete_extra, dry_run } => {
                let plan = crate::mirror::mirror(sftp, *direction, Path::new(local_path), remote_path, *delete_extra, *dry_run).await?;
                if *dry_run {
                    return Ok((serde_json::to_string(&plan).map_err(text)?, None));
                }
                Ok((format!("Synchronized: {} copied, {} created, {} deleted.", plural(plan.copied.len(), "file", "files"),
                    plural(plan.created_folders.len(), "folder", "folders"), plan.deleted.len()), None))
            }
            FileOp::List { .. } | FileOp::Stat { .. } | FileOp::Read { .. } | FileOp::Hash { .. } => Err("this is not a change".into()),
        }
    }

    /// Move files through the transfer queue the person sees, and wait for them.
    async fn agent_transfer(&self, live: &LiveSession, direction: Direction, files: Vec<(PathBuf, String)>, policy: IfExists, agent: &str) -> Result<String, String> {
        let mut jobs = Jobs { core: self, ids: Vec::with_capacity(files.len()) };
        for (local, remote) in files {
            let id = self.transfers.enqueue(live.id, direction, local, remote, policy, false);
            self.transfers.tag_origin(id, agent.to_owned());
            jobs.ids.push(id);
        }
        loop {
            let all: HashMap<u64, crate::transfers::Job> = self.transfers.jobs().into_iter().map(|j| (j.id, j)).collect();
            let (mut open, mut failed, mut removed, mut size) = (0, Vec::new(), 0, 0);
            for id in &jobs.ids {
                match all.get(id) {
                    None => removed += 1,
                    Some(job) => match &job.state {
                        JobState::Done => size += job.done,
                        JobState::Failed(e) => failed.push(format!("{}: {e}", job.remote)),
                        JobState::Waiting => failed.push(format!("{}: the connection is lost", job.remote)),
                        _ => open += 1,
                    },
                }
            }
            if open == 0 {
                if !failed.is_empty() {
                    let more = if failed.len() > 5 { format!("; and {} more", failed.len() - 5) } else { String::new() };
                    return Err(format!("{} of {} failed: {}{more}", failed.len(), plural(jobs.ids.len(), "file", "files"), failed[..failed.len().min(5)].join("; ")));
                }
                if removed > 0 {
                    return Err(format!("{} of {} removed from the queue in the Shibboleet window", removed, plural(jobs.ids.len(), "file was", "files were")));
                }
                return Ok(format!("{}, {}", plural(jobs.ids.len(), "file", "files"), human_size(size)));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The person takes back a file change an agent made.
    pub(super) async fn undo_file_change(&self, live: &LiveSession, undo: &Undo) -> Result<String, String> {
        let sftp = live.session.sftp().await.map_err(text)?;
        let result = async {
            match undo {
                Undo::Contents { path, before, after_sha256 } => {
                    let now = sftp.read_file(path).await.map_err(text)?;
                    if sha(&now) != *after_sha256 {
                        return Err(format!("{path} was changed again since; it is left as it is"));
                    }
                    match before {
                        Some(bytes) => sftp.write_file(path, bytes).await.map_err(text)?,
                        None => sftp.remove_file(path).await.map_err(text)?,
                    }
                    Ok(format!("{path} is back as it was before the agent's change"))
                }
                Undo::MoveBack { from, to } => {
                    if existing(&sftp, to).await?.is_some() {
                        return Err(format!("{to} exists again; nothing was moved"));
                    }
                    sftp.rename(from, to).await.map_err(text)?;
                    Ok(format!("Moved {from} back to {to}"))
                }
                Undo::Mode { path, before, after } => {
                    if must_exist(&sftp, path).await?.permissions != Some(*after) {
                        return Err(format!("the permissions of {path} were changed again since; they are left as they are"));
                    }
                    sftp.set_permissions(path, *before).await.map_err(text)?;
                    Ok(format!("{path} has the mode {before:04o} again"))
                }
            }
        }.await;
        let _ = sftp.close().await;
        result
    }

    /// The folder as the server names it, if agents may be given it.
    pub(super) async fn grantable_folder(&self, live: &LiveSession, folder: &str) -> Result<String, String> {
        let sftp = live.session.sftp().await.map_err(text)?;
        let result = async {
            let full = resolve(&sftp, folder, true).await?;
            if !must_exist(&sftp, &full).await?.is_dir() {
                return Err(format!("{full} is not a folder"));
            }
            grant_refusal(&full).map_or(Ok(full), Err)
        }.await;
        let _ = sftp.close().await;
        result
    }
}

impl Prepared {
    fn describe_text(&mut self, verb: &str, path: &str, old: &str, new: &str) {
        let diff = text_diff::unified(old, new);
        let (added, removed) = text_diff::counts(&diff);
        self.summary = format!("{verb} {path} (+{added} \u{2212}{removed} lines)");
        self.preview.diff = Some(diff);
    }

    /// Whether folders the person opened for this agent cover the change.
    pub fn covered_by(&self, folders: &[String]) -> bool {
        !self.covers.is_empty() && self.covers.iter().all(|path| {
            !command_risk::is_login_file(path) && folders.iter().any(|f| path != f && command_risk::under(path, &[f.as_str()]))
        })
    }

    /// The folder a person could open to stop being asked about changes like this one.
    pub fn folder(&self) -> Option<String> {
        let folder = parent_remote(self.covers.last()?);
        (self.covered_by(std::slice::from_ref(&folder)) && grant_refusal(&folder).is_none()).then_some(folder)
    }
}

/// Folders too important to be opened as a whole.
pub(super) fn grant_refusal(folder: &str) -> Option<String> {
    let project_below = |root: &str| folder.len() > root.len() + 1 && command_risk::under(folder, &[root]);
    let system = command_risk::is_system_path(folder) && !project_below("/root") && !project_below("/opt");
    let top = folder.matches('/').count() < 2;
    (system || top || command_risk::is_login_file(&format!("{folder}/")))
        .then(|| format!("{folder} is too important to let agents change files in it without asking"))
}

fn at(path: &str) -> Place {
    Place { folder: parent_remote(path), item: Some(name_of(path).to_owned()) }
}

/// The folder to show for a change that was carried out.
pub(super) fn place_of(op: &FileOp) -> Option<Place> {
    Some(match op {
        FileOp::Write { path, .. } | FileOp::Edit { path, .. } | FileOp::MakeDir { path, .. } | FileOp::Chmod { path, .. } => at(path),
        FileOp::Delete { path, .. } => Place { folder: parent_remote(path), item: None },
        FileOp::Move { to, .. } | FileOp::Copy { to, .. } => at(to),
        FileOp::Download { remote_path, .. } | FileOp::Upload { remote_path, .. } => at(remote_path),
        FileOp::Sync { remote_path, .. } => Place { folder: remote_path.clone(), item: None },
        FileOp::List { .. } | FileOp::Stat { .. } | FileOp::Read { .. } | FileOp::Hash { .. } => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_like_a_shell() {
        assert!(matches("*.conf", "nginx.conf") && matches("a?c*", "abcdef") && matches("*", "") && matches("site/*.html", "site/index.html"));
        assert!(!matches("*.conf", "nginx.conf.bak") && !matches("a?c", "ac") && !matches("", "x"));
    }

    #[test]
    fn edits_must_be_exact_and_unambiguous() {
        let edit = |old: &str, new: &str, all| TextEdit { old_text: old.into(), new_text: new.into(), replace_all: all };
        assert_eq!(apply_edits("f", "a\nb\na\n", &[edit("b", "c", false)]).unwrap(), "a\nc\na\n");
        assert!(apply_edits("f", "a\nb\na\n", &[edit("a", "c", false)]).unwrap_err().contains("2 times"));
        assert_eq!(apply_edits("f", "a\nb\na\n", &[edit("a", "c", true)]).unwrap(), "c\nb\nc\n");
        assert!(apply_edits("f", "a", &[edit("z", "c", false)]).unwrap_err().contains("not found"));
        assert!(apply_edits("f", "a", &[edit("", "c", false)]).is_err() && apply_edits("f", "a", &[]).is_err());
        // Files with Windows line endings keep them.
        assert_eq!(apply_edits("f", "a\r\nb\r\nc\r\n", &[edit("a\nb\n", "x\ny\n", false)]).unwrap(), "x\r\ny\r\nc\r\n");
        // Later edits see the result of earlier ones.
        assert_eq!(apply_edits("f", "one", &[edit("one", "two", false), edit("two", "three", false)]).unwrap(), "three");
    }

    #[test]
    fn names_from_a_server_cannot_escape_or_break_the_download_folder() {
        for bad in ["", ".", "..", "a\\b", "c:x", "nul", "COM1.txt", "a.", "a ", "x\u{1}", "a|b", "..\\..\\evil.exe"] {
            assert!(!local_name_ok(bad), "{bad:?}");
        }
        for good in ["a.txt", ".bashrc", "отчёт.pdf", "console.log", "com10.txt"] {
            assert!(local_name_ok(good), "{good:?}");
        }
    }

    #[test]
    fn folders_that_are_too_important_cannot_be_opened() {
        for bad in ["/", "/etc", "/etc/nginx", "/home", "/root", "/usr/local", "/home/u/.ssh", "/var/lib/x", "/opt", "/srv"] {
            assert!(grant_refusal(bad).is_some(), "{bad}");
        }
        for good in ["/srv/site", "/home/u/project", "/var/www", "/root/project", "/opt/app"] {
            assert!(grant_refusal(good).is_none(), "{good}");
        }
    }

    #[test]
    fn an_open_folder_covers_only_changes_strictly_inside_it() {
        let prepared = |covers: &[&str]| Prepared {
            op: FileOp::Stat { path: String::new() }, summary: String::new(), preview: ActionPreview::default(), basis: String::new(),
            covers: covers.iter().map(|s| (*s).to_owned()).collect(), harmless: false, nothing: None,
        };
        let open = ["/srv/site".to_owned()];
        assert!(prepared(&["/srv/site/a", "/srv/site/b/c"]).covered_by(&open));
        for outside in [&["/srv/site"][..], &["/srv/site2/a"], &["/srv/site/a", "/srv/b"], &["/srv/site/.ssh/authorized_keys"], &["/srv/site/.bashrc"], &[]] {
            assert!(!prepared(outside).covered_by(&open), "{outside:?}");
        }
        assert_eq!(prepared(&["/srv/site/a"]).folder().as_deref(), Some("/srv/site"));
        assert_eq!(prepared(&["/etc/hosts"]).folder(), None);
    }

    #[test]
    fn modes_are_octal() {
        assert_eq!(parse_mode("644"), Ok(0o644));
        assert_eq!(parse_mode("0o0755"), Ok(0o755));
        for bad in ["", "9", "888", "u+x", "12345", "-644"] {
            assert!(parse_mode(bad).is_err(), "{bad}");
        }
    }
}

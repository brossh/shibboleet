//! Scripts that were edited on Windows run on Linux: the Windows line endings
//! (CRLF), and the invisible mark some editors put at the beginning, are taken
//! out on the way to the server. The file on this computer stays as it is.
//!
//! Without this, Linux answers `/bin/bash^M: bad interpreter` or `$'\r': command not found`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(true);

/// Follow the preference "Fix line endings of scripts".
pub fn set_enabled(on: bool) { ON.store(on, Ordering::Relaxed); }
pub fn enabled() -> bool { ON.load(Ordering::Relaxed) }

/// Larger files are data with the name of a script.
const LARGEST: u64 = 16 * 1024 * 1024;
const BOM: &[u8] = b"\xef\xbb\xbf";

/// Files that the shell or systemd reads, which a carriage return breaks.
const ENDINGS: [&str; 22] = [
    "sh", "bash", "zsh", "ksh", "dash", "ash", "fish", "csh", "tcsh", "bats", "command", "run",
    "env", "service", "timer", "socket", "mount", "path", "target", "awk", "sed", "expect",
];
const NAMES: [&str; 18] = [
    ".bashrc", ".bash_profile", ".bash_login", ".bash_logout", ".bash_aliases", ".profile", ".zshrc", ".zprofile", ".zshenv",
    ".kshrc", ".cshrc", ".envrc", ".env", "crontab", "makefile", "gnumakefile", "pkgbuild", "configure",
];

/// The name alone says that this is a script.
fn is_script_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    NAMES.contains(&&*name) || name.rsplit_once('.').is_some_and(|(_, ending)| ENDINGS.contains(&ending)) || name.starts_with(".env.")
}

fn starts_with_interpreter(bytes: &[u8]) -> bool {
    bytes.strip_prefix(BOM).unwrap_or(bytes).starts_with(b"#!")
}

/// The same text for Linux; none if there is nothing to change or it is no text.
pub fn to_linux(bytes: &[u8]) -> Option<Vec<u8>> {
    // Programs glued to a script, and text in UTF-16, contain zeros.
    if bytes.contains(&0) { return None; }
    let marked = bytes.starts_with(BOM);
    let text = if marked { &bytes[BOM.len()..] } else { bytes };
    let mut out = Vec::with_capacity(text.len());
    for (at, &byte) in text.iter().enumerate() {
        if byte == b'\r' && text.get(at + 1) == Some(&b'\n') { continue; }
        out.push(byte);
    }
    (marked || out.len() != text.len()).then_some(out)
}

/// What a script should look like on the server; none if it can go as it is.
pub fn fixed_script(name: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    if !enabled() || !(is_script_name(name) || starts_with_interpreter(bytes)) { return None; }
    to_linux(bytes)
}

/// Whether every line ends as on Linux. A text without any line end counts too.
pub fn is_linux_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && !bytes.windows(2).any(|pair| pair == b"\r\n")
}

/// Read a file only if its name or its beginning says that it may be a script.
fn read_script(local: &Path, remote_name: &str, always: bool) -> Option<Vec<u8>> {
    if !enabled() { return None; }
    let mut file = std::fs::File::open(local).ok()?;
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= LARGEST) { return None; }
    let mut bytes = Vec::new();
    use std::io::Read;
    (&mut file).take(5).read_to_end(&mut bytes).ok()?;
    if !always && !is_script_name(remote_name) && !starts_with_interpreter(&bytes) { return None; }
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// How long this file is on the server after the correction, if it needs one.
pub fn fixed_size(local: &Path, remote_name: &str) -> Option<u64> {
    to_linux(&read_script(local, remote_name, false)?).map(|bytes| bytes.len() as u64)
}

/// The file whose bytes are sent.
pub struct Source {
    path: PathBuf,
    /// The corrected copy, deleted with this value.
    corrected: Option<tempfile::TempPath>,
}

impl Source {
    pub fn path(&self) -> &Path { self.corrected.as_deref().unwrap_or(&self.path) }
    pub fn was_corrected(&self) -> bool { self.corrected.is_some() }
}

/// What to upload in place of `local`: a corrected copy of a script with the
/// time of the original, or the file itself. `always`: whatever the name is.
pub async fn for_upload(local: &Path, remote: &str, always: bool) -> Result<Source, String> {
    let (path, name) = (local.to_owned(), remote.rsplit('/').next().unwrap_or_default().to_owned());
    tokio::task::spawn_blocking(move || {
        let Some(fixed) = read_script(&path, &name, always).and_then(|bytes| to_linux(&bytes)) else {
            return Ok(Source { path, corrected: None });
        };
        let write = || -> std::io::Result<tempfile::TempPath> {
            let mut file = tempfile::Builder::new().prefix("brossh-").tempfile()?;
            platform::fs::restrict(file.path())?;
            std::io::Write::write_all(&mut file, &fixed)?;
            file.as_file().set_modified(std::fs::metadata(&path)?.modified()?)?;
            Ok(file.into_temp_path())
        };
        let corrected = write().map_err(|e| format!("the line endings of {name} could not be corrected: {e}"))?;
        Ok(Source { path, corrected: Some(corrected) })
    }).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_recognised_by_name_or_first_line() {
        for name in ["deploy.sh", "Backup.SH", ".bashrc", "app.service", ".env", ".env.production", "Makefile", "crontab"] {
            assert_eq!(fixed_script(name, b"a\r\nb\r\n").as_deref(), Some(&b"a\nb\n"[..]), "{name}");
        }
        assert_eq!(fixed_script("backup", b"#!/bin/bash\r\nls\r\n").as_deref(), Some(&b"#!/bin/bash\nls\n"[..]));
        assert_eq!(fixed_script("tool.py", b"\xef\xbb\xbf#!/usr/bin/env python3\r\n").as_deref(), Some(&b"#!/usr/bin/env python3\n"[..]));
        for name in ["start.bat", "run.ps1", "notes.txt", "data.csv", "sh"] { assert_eq!(fixed_script(name, b"a\r\nb\r\n"), None, "{name}"); }
    }

    #[test]
    fn only_line_endings_change() {
        assert_eq!(fixed_script("a.sh", b"echo 1\n"), None, "nothing to do");
        assert_eq!(fixed_script("a.sh", b"printf 'a\rb'\r\n\r\r\nend\r").as_deref(), Some(&b"printf 'a\rb'\n\r\nend\r"[..]));
        assert_eq!(fixed_script("installer.run", b"#!/bin/sh\r\n\x00\x01\r\n"), None, "a program is glued to it");
        assert_eq!(fixed_script("a.sh", b"\xff\xfea\0\r\0\n\0"), None, "UTF-16 is not ours to guess");
    }

    #[tokio::test]
    async fn the_original_file_stays_and_the_copy_goes_away() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.sh");
        std::fs::write(&file, "ls\r\n").unwrap();
        let source = for_upload(&file, "/srv/x.sh", false).await.unwrap();
        assert!(source.was_corrected());
        let copy = source.path().to_owned();
        assert_eq!(std::fs::read(&copy).unwrap(), b"ls\n");
        assert_eq!(std::fs::metadata(&copy).unwrap().modified().unwrap(), std::fs::metadata(&file).unwrap().modified().unwrap());
        assert_eq!(fixed_size(&file, "x.sh"), Some(3));
        drop(source);
        assert!(!copy.exists());
        assert_eq!(std::fs::read(&file).unwrap(), b"ls\r\n");
        assert!(!for_upload(&file, "/srv/x.txt", false).await.unwrap().was_corrected());
    }
}

//! The output of a terminal as a text file: one file for each session, readable
//! in any editor. Passwords and keys are cut out, full-screen programs are left out.

use std::io::Write;
use std::path::{Path, PathBuf};

/// A line longer than this is written in pieces.
const LINE: usize = 64 * 1024;
/// Lines of a private key that are held back at most.
const HELD: usize = 256;

pub struct Recorder {
    pub path: PathBuf,
    file: std::fs::File,
    /// The line that is not finished yet.
    line: Vec<u8>,
    /// A private key whose end has not been seen.
    key: Vec<String>,
    full_screen: bool,
}

/// A profile name as the name of a folder.
fn folder_name(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_alphanumeric() || " -_@()".contains(c) { c } else { '_' }).take(80).collect();
    match name.trim() { "" => "server".into(), name => name.into() }
}

/// Where the recordings of a profile are.
pub fn folder_of(recordings: &Path, profile: &str) -> PathBuf { recordings.join(folder_name(profile)) }

impl Recorder {
    /// Start a file for a session of `profile` below `folder`.
    pub fn start(folder: &Path, profile: &str) -> std::io::Result<Self> {
        let folder = folder_of(folder, profile);
        std::fs::create_dir_all(&folder)?;
        platform::fs::restrict_dir(&folder)?;
        let now = chrono::Local::now();
        let base = now.format("%Y-%m-%d %H-%M-%S").to_string();
        let (path, mut file) = (1..100).find_map(|n| {
            let path = folder.join(if n == 1 { format!("{base}.log") } else { format!("{base} ({n}).log") });
            match std::fs::File::create_new(&path) {
                Ok(file) => Some(Ok((path, file))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e)),
            }
        }).unwrap_or_else(|| Err(std::io::ErrorKind::AlreadyExists.into()))?;
        writeln!(file, "{profile}, {}", now.format("%Y-%m-%d %H:%M:%S %:z"))?;
        Ok(Self { path, file, line: Vec::new(), key: Vec::new(), full_screen: false })
    }

    pub fn push(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        for &byte in bytes {
            if byte != b'\n' { self.line.push(byte); }
            if byte == b'\n' || self.line.len() >= LINE {
                let line = std::mem::take(&mut self.line);
                self.finish_line(&line)?;
            }
        }
        Ok(())
    }

    fn finish_line(&mut self, line: &[u8]) -> std::io::Result<()> {
        let line = String::from_utf8_lossy(line);
        let mut shown = String::new();
        let mut rest = &*line;
        // Only what stands on the normal screen.
        while let Some((at, length, on)) = next_switch(rest) {
            if !self.full_screen { shown.push_str(&rest[..at]); }
            if on && !self.full_screen { shown.push_str("[full-screen program]"); }
            self.full_screen = on;
            rest = &rest[at + length..];
        }
        if self.full_screen && shown.is_empty() { return Ok(()); }
        if !self.full_screen { shown.push_str(rest); }
        let text = as_seen(&shown);
        let key = text.contains("-----BEGIN ") && (text.contains("PRIVATE KEY") || text.contains("SECRET"));
        if key || !self.key.is_empty() {
            let done = text.contains("-----END ") || self.key.len() >= HELD;
            self.key.push(text);
            if done { let key = std::mem::take(&mut self.key).join("\n"); self.write(&key)?; }
            return Ok(());
        }
        self.write(&text)
    }

    fn write(&mut self, text: &str) -> std::io::Result<()> {
        writeln!(self.file, "{}", crate::core::redact::text(text))
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let line = std::mem::take(&mut self.line);
        if !line.is_empty() { let _ = self.finish_line(&line); }
        let key = std::mem::take(&mut self.key).join("\n");
        if !key.is_empty() { let _ = self.write(&key); }
    }
}

/// The next change between the normal screen and the one of full-screen programs.
fn next_switch(text: &str) -> Option<(usize, usize, bool)> {
    ["\x1b[?1049", "\x1b[?1047", "\x1b[?47"].iter().flat_map(|code| text.match_indices(code)).filter_map(|(at, code)| {
        match text[at + code.len()..].chars().next() {
            Some('h') => Some((at, code.len() + 1, true)),
            Some('l') => Some((at, code.len() + 1, false)),
            _ => None,
        }
    }).min_by_key(|(at, ..)| *at)
}

/// A line after its corrections: a return goes back to the beginning, a
/// backspace one character back, and what follows replaces what was there.
fn as_seen(line: &str) -> String {
    let mut cells: Vec<char> = Vec::new();
    let mut at = 0usize;
    // "Erase to the end of the line" as one character that the rest leaves alone.
    let line = line.trim_end_matches('\r').replace("\x1b[K", "\x01").replace("\x1b[0K", "\x01");
    let plain = line.split_inclusive(['\r', '\u{8}', '\x01']).flat_map(|piece| {
        let end = piece.chars().next_back().filter(|c| c.is_control() && *c != '\t' && *c != '\x1b');
        let text = end.map_or(piece, |end| &piece[..piece.len() - end.len_utf8()]);
        crate::core::strip_ansi(text).chars().chain(end).collect::<Vec<_>>()
    });
    for c in plain {
        match c {
            '\x01' => cells.truncate(at),
            '\r' => at = 0,
            '\u{8}' => at = at.saturating_sub(1),
            '\t' => { cells.truncate(at); cells.push(c); at += 1; }
            c if c.is_control() => {}
            c => {
                if at < cells.len() { cells[at] = c; } else { cells.push(c); }
                at += 1;
            }
        }
    }
    cells.into_iter().collect::<String>().trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(parts: &[&str]) -> String {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Recorder::start(dir.path(), "db/1: main").unwrap();
        assert_eq!(r.path.parent().unwrap().file_name().unwrap(), "db_1_ main");
        for part in parts { r.push(part.as_bytes()).unwrap(); }
        let path = r.path.clone();
        drop(r);
        std::fs::read_to_string(path).unwrap().split_once('\n').unwrap().1.to_owned()
    }

    #[test]
    fn a_recording_is_plain_text_without_secrets() {
        let text = recorded(&["\x1b[32mroot@db\x1b[0m:~# lx\x08s /srv\r\nold ", "line\rnew\r\nexport DB_PASSWORD=hunter2 x\r\n",
            "a\x1b[?1049hmenu\r\nmore menu\r\n\x1b[?1049lb\r\n", "10%\r55%\r100%\r\n", "a long name\rshort\x1b[K\r\n", "last"]);
        assert_eq!(text, "root@db:~# ls /srv\nnew line\nexport DB_PASSWORD=*** x\na[full-screen program]\nb\n100%\nshort\nlast\n");
    }

    #[test]
    fn a_private_key_is_cut_as_a_whole() {
        let text = recorded(&["$ cat id\r\n-----BEGIN OPENSSH PRIVATE KEY-----\r\nb3BlbnNz\r\naC1rZXk\r\n-----END OPENSSH PRIVATE KEY-----\r\n$ "]);
        assert!(!text.contains("b3Blb") && !text.contains("aC1r") && text.starts_with("$ cat id\n") && text.ends_with("$\n"), "{text}");
    }
}

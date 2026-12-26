//! The line one types. PowerShell remoting has no terminal on the other side, so editing,
//! history and drawing happen here.

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;
use zeroize::Zeroize;

#[derive(Debug, PartialEq, Eq)]
pub enum Key { Line(String), Interrupt, Complete { back: bool }, Clear }

#[derive(Default)]
struct Completion { start: usize, end: usize, found: Vec<String>, at: usize }

#[derive(Default)]
pub struct Editor {
    prompt: String,
    text: Vec<char>,
    at: usize,
    cols: usize,
    /// The row of the cursor below the start of the prompt, as it was drawn.
    row: usize,
    secret: bool,
    history: Vec<String>,
    recalled: Option<usize>,
    draft: Vec<char>,
    completion: Option<Completion>,
    after_return: bool,
}

/// Where the next character goes after this text.
fn advance(text: &str, cols: usize, mut at: (usize, usize)) -> (usize, usize) {
    let mut escape = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if escape { escape = !c.is_ascii_alphabetic(); continue; }
        if c == '\x1b' && chars.peek() == Some(&'[') { chars.next(); escape = true; continue; }
        let width = c.width().unwrap_or(0);
        if at.1 + width > cols { at = (at.0 + 1, 0); }
        at.1 += width;
    }
    at
}

impl Editor {
    pub fn new(cols: u16) -> Self { Self { cols: usize::from(cols.max(2)), ..Default::default() } }

    /// Start a new line. What is above the last line of the prompt is only shown.
    pub fn begin(&mut self, prompt: &str, secret: bool, out: &mut String) {
        let prompt = prompt.replace('\r', "");
        let (above, last) = prompt.rsplit_once('\n').map_or(("", prompt.as_str()), |(above, last)| (above, last));
        if !above.is_empty() { out.push_str(&above.replace('\n', "\r\n")); out.push_str("\r\n"); }
        self.prompt = last.to_owned();
        self.text.zeroize();
        (self.at, self.row, self.secret, self.recalled, self.completion) = (0, 0, secret, None, None);
        self.draw(out);
    }

    pub fn resize(&mut self, cols: u16) {
        self.cols = usize::from(cols.max(2));
        self.row = self.place(self.at).0;
    }

    /// The text and the cursor as PowerShell counts it.
    pub fn text(&self) -> (String, usize) { (self.text.iter().collect(), self.text[..self.at].iter().map(|c| c.len_utf16()).sum()) }

    fn shown(&self, to: usize) -> String { if self.secret { "*".repeat(to) } else { self.text[..to].iter().collect() } }

    fn place(&self, to: usize) -> (usize, usize) {
        let end = advance(&self.shown(to), self.cols, advance(&self.prompt, self.cols, (0, 0)));
        if end.1 >= self.cols { (end.0 + 1, 0) } else { end }
    }

    pub fn draw(&mut self, out: &mut String) {
        if self.row > 0 { out.push_str(&format!("\x1b[{}A", self.row)); }
        out.push_str("\r\x1b[J");
        out.push_str(&self.prompt);
        out.push_str(&self.shown(self.text.len()));
        let (end, cursor) = (self.place(self.text.len()), self.place(self.at));
        // A full row leaves the cursor on it until the next character.
        if end.1 == 0 && end.0 > 0 { out.push_str("\r\n"); }
        if end.0 > cursor.0 { out.push_str(&format!("\x1b[{}A", end.0 - cursor.0)); }
        out.push('\r');
        if cursor.1 > 0 { out.push_str(&format!("\x1b[{}C", cursor.1)); }
        self.row = cursor.0;
    }

    /// Draw on an empty screen.
    pub fn redraw(&mut self, out: &mut String) { self.row = 0; self.draw(out); }

    fn leave(&mut self, out: &mut String) {
        self.at = self.text.len();
        self.draw(out);
        out.push_str("\r\n");
        (self.row, self.recalled) = (0, None);
    }

    fn set(&mut self, text: Vec<char>) { self.at = text.len(); self.text = text; }

    fn recall(&mut self, back: bool) {
        if self.secret || self.history.is_empty() { return; }
        let next = match (self.recalled, back) {
            (None, true) => { self.draft = self.text.clone(); Some(self.history.len() - 1) }
            (None, false) => return,
            (Some(at), true) => Some(at.saturating_sub(1)),
            (Some(at), false) => (at + 1 < self.history.len()).then_some(at + 1),
        };
        self.recalled = next;
        let text = next.map_or_else(|| std::mem::take(&mut self.draft), |at| self.history[at].chars().collect());
        self.set(text);
    }

    fn word(&self, back: bool) -> usize {
        let word = |at: usize| self.text[at].is_alphanumeric() || self.text[at] == '_';
        let mut at = self.at;
        if back {
            while at > 0 && !word(at - 1) { at -= 1; }
            while at > 0 && word(at - 1) { at -= 1; }
        } else {
            while at < self.text.len() && word(at) { at += 1; }
            while at < self.text.len() && !word(at) { at += 1; }
        }
        at
    }

    fn remove(&mut self, from: usize, to: usize) { self.text.drain(from..to); self.at = from; }

    /// The next answer to Tab, if there are several and nothing else was typed since.
    pub fn next_completion(&mut self, back: bool, out: &mut String) -> bool {
        let Some(mut c) = self.completion.take().filter(|c| c.found.len() > 1) else { return false };
        c.at = (c.at + if back { c.found.len() - 1 } else { 1 }) % c.found.len();
        self.put(c, out);
        true
    }

    /// Put in what PowerShell found for this part of the line, counted as PowerShell does.
    pub fn complete(&mut self, start: usize, length: usize, found: Vec<String>, back: bool, out: &mut String) {
        if found.is_empty() { return; }
        let index = |units: usize| {
            let mut seen = 0;
            self.text.iter().position(|c| { let here = seen >= units; seen += c.len_utf16(); here }).unwrap_or(self.text.len())
        };
        let (start, end) = (index(start), index(start.saturating_add(length)));
        let at = if back { found.len() - 1 } else { 0 };
        self.put(Completion { start, end, found, at }, out);
    }

    fn put(&mut self, mut c: Completion, out: &mut String) {
        let new: Vec<char> = c.found[c.at].chars().filter(|c| !c.is_control()).collect();
        self.at = c.start + new.len();
        self.text.splice(c.start..c.end, new);
        c.end = self.at;
        self.completion = Some(c);
        self.draw(out);
    }

    /// Take keys until one of them is for somebody else.
    pub fn feed(&mut self, keys: &mut VecDeque<u8>, out: &mut String) -> Option<Key> {
        let mut changed = false;
        while let Some(&first) = keys.front() {
            let after_return = std::mem::take(&mut self.after_return);
            if first == b'\t' || first == 0x1b && keys.iter().take(3).eq(b"\x1b[Z") {
                let back = first != b'\t';
                keys.drain(..if back { 3 } else { 1 });
                if self.secret { continue; }
                if changed { self.draw(out); }
                return Some(Key::Complete { back });
            }
            if first == 0x1b {
                let sequence = escape(keys);
                self.completion = None;
                match sequence.as_slice() {
                    b"\x1b" => { self.text.zeroize(); self.at = 0; }
                    b"\x1b[A" | b"\x1bOA" => self.recall(true),
                    b"\x1b[B" | b"\x1bOB" => self.recall(false),
                    b"\x1b[C" | b"\x1bOC" => self.at = (self.at + 1).min(self.text.len()),
                    b"\x1b[D" | b"\x1bOD" => self.at = self.at.saturating_sub(1),
                    b"\x1b[H" | b"\x1bOH" | b"\x1b[1~" => self.at = 0,
                    b"\x1b[F" | b"\x1bOF" | b"\x1b[4~" => self.at = self.text.len(),
                    b"\x1b[1;5C" | b"\x1bf" => self.at = self.word(false),
                    b"\x1b[1;5D" | b"\x1bb" => self.at = self.word(true),
                    b"\x1b[3~" => if self.at < self.text.len() { self.remove(self.at, self.at + 1); },
                    b"\x1b\x7f" => self.remove_word(),
                    _ => continue,
                }
                changed = true;
                continue;
            }
            let Some(c) = character(keys) else { break };
            if !after_return || c != '\n' { self.completion = None; }
            match c {
                '\n' if after_return => continue,
                '\r' | '\n' => {
                    self.after_return = c == '\r';
                    self.leave(out);
                    let line: String = self.text.iter().collect();
                    if !self.secret && !line.trim().is_empty() && self.history.last() != Some(&line) { self.history.push(line.clone()); }
                    self.text.zeroize();
                    self.at = 0;
                    return Some(Key::Line(line));
                }
                '\x03' => {
                    self.leave(out);
                    self.text.zeroize();
                    self.at = 0;
                    return Some(Key::Interrupt);
                }
                '\x0c' => return Some(Key::Clear),
                '\x01' => self.at = 0,
                '\x05' => self.at = self.text.len(),
                '\x08' | '\x7f' => if self.at > 0 { self.remove(self.at - 1, self.at); },
                '\x0b' => self.text.truncate(self.at),
                '\x15' => self.remove(0, self.at),
                '\x17' => self.remove_word(),
                c if c.is_control() => continue,
                c => { self.text.insert(self.at, c); self.at += 1; }
            }
            changed = true;
        }
        if changed { self.draw(out); }
        None
    }

    fn remove_word(&mut self) { self.remove(self.word(true), self.at); }
}

/// One sequence of a special key.
fn escape(keys: &mut VecDeque<u8>) -> Vec<u8> {
    let mut sequence = vec![keys.pop_front().expect("an escape")];
    let Some(second) = keys.pop_front() else { return sequence };
    sequence.push(second);
    match second {
        b'O' => sequence.extend(keys.pop_front()),
        b'[' => while let Some(key) = keys.pop_front() {
            sequence.push(key);
            if (0x40..=0x7e).contains(&key) { break; }
        },
        _ => {}
    }
    sequence
}

/// One character, or nothing until its other bytes have come.
fn character(keys: &mut VecDeque<u8>) -> Option<char> {
    let length = match *keys.front()? { 0..=0xbf => 1, 0xc0..=0xdf => 2, 0xe0..=0xef => 3, _ => 4 };
    if keys.len() < length { return None; }
    let bytes: Vec<u8> = keys.drain(..length).collect();
    Some(std::str::from_utf8(&bytes).ok().and_then(|text| text.chars().next()).unwrap_or('\u{fffd}'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_in(editor: &mut Editor, keys: &str) -> (Vec<Key>, String) {
        let (mut queue, mut out, mut found) = (keys.bytes().collect(), String::new(), Vec::new());
        while let Some(key) = editor.feed(&mut queue, &mut out) { found.push(key); }
        (found, out)
    }

    #[test]
    fn a_line_is_edited_and_recalled() {
        let mut e = Editor::new(80);
        e.begin("PS> ", false, &mut String::new());
        assert_eq!(type_in(&mut e, "Get-Dat\x1b[D\x1b[D\x1b[3~\x1b[Fxe\x1b[D\x1b[D\x7f\r").0, [Key::Line("Get-Dxe".into())]);
        assert_eq!(type_in(&mut e, "привет мир\x17всем\r\nдва\r").0, [Key::Line("привет всем".into()), Key::Line("два".into())]);
        assert_eq!(type_in(&mut e, "new\x1b[A\x1b[A\r").0, [Key::Line("привет всем".into())]);
        assert_eq!(type_in(&mut e, "new\x1b[A\x1b[B\r").0, [Key::Line("new".into())]);
        assert_eq!(type_in(&mut e, "lost\x03\x1b[1~x\x1b").0, [Key::Interrupt]);
        assert_eq!(type_in(&mut e, "y\r").0, [Key::Line("y".into())]);
        // A character that comes in two parts.
        let (mut queue, mut out) = (VecDeque::from(vec![0xd0]), String::new());
        assert_eq!(e.feed(&mut queue, &mut out), None);
        queue.extend([0x96, b'\r']);
        assert_eq!(e.feed(&mut queue, &mut out), Some(Key::Line("Ж".into())));
    }

    #[test]
    fn a_password_is_neither_shown_nor_kept() {
        let mut e = Editor::new(80);
        e.begin("Password: ", true, &mut String::new());
        let (keys, out) = type_in(&mut e, "s3cret\r");
        assert_eq!(keys, [Key::Line("s3cret".into())]);
        assert!(!out.contains("s3") && out.contains("******"), "{out:?}");
        assert!(e.history.is_empty() && e.text.is_empty());
    }

    #[test]
    fn tab_goes_through_what_was_found() {
        let mut e = Editor::new(80);
        e.begin("> ", false, &mut String::new());
        assert_eq!(type_in(&mut e, "😀 Get-Ch | x\x1b[D\x1b[D\x1b[D\x1b[D\t").0, [Key::Complete { back: false }]);
        assert_eq!(e.text(), ("😀 Get-Ch | x".into(), 9));
        let mut out = String::new();
        e.complete(3, 6, vec!["Get-ChildItem".into(), "Get-Child".into()], false, &mut out);
        assert_eq!(e.text().0, "😀 Get-ChildItem | x");
        assert!(e.next_completion(false, &mut out));
        assert_eq!(e.text(), ("😀 Get-Child | x".into(), 12));
        assert!(e.next_completion(true, &mut out));
        type_in(&mut e, "!");
        assert!(!e.next_completion(false, &mut out), "something else was typed");
        assert_eq!(e.text().0, "😀 Get-ChildItem! | x");
    }

    #[test]
    fn a_long_line_is_drawn_from_its_first_row() {
        let mut e = Editor::new(10);
        let mut out = String::new();
        e.begin("first\nPS> ", false, &mut out);
        assert!(out.starts_with("first\r\n"));
        let out = type_in(&mut e, "123456").1;
        assert!(out.ends_with("PS> 123456\r\n\r"), "{out:?}");
        assert_eq!(e.row, 1);
        let out = type_in(&mut e, "7").1;
        assert!(out.starts_with("\x1b[1A\r\x1b[J") && out.ends_with("\r\x1b[1C"), "{out:?}");
        let out = type_in(&mut e, "\x1b[H").1;
        assert!(out.ends_with("\x1b[1A\r\x1b[4C"), "{out:?}");
        assert_eq!(e.row, 0);
        // A wide character does not fit into the last column.
        assert_eq!(advance("界", 3, (0, 2)), (1, 2));
    }
}

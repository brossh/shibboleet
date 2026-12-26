//! The answers of the server on the control connection.

use std::fmt;

use crate::error::{FtpError, Result};

/// No answer is longer than this, whatever the server sends.
pub(crate) const LONGEST: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reply {
    pub code: u16,
    /// The text of every line, without the code.
    pub lines: Vec<String>,
}

impl Reply {
    /// It worked.
    pub fn is_done(&self) -> bool { self.code / 100 == 2 }
    /// The server waits for the command that belongs to this one.
    pub fn wants_more(&self) -> bool { self.code / 100 == 3 }
    /// There is more to come without another command.
    pub fn is_preliminary(&self) -> bool { self.code / 100 == 1 }
    /// The server does not know the command.
    pub fn is_unknown(&self) -> bool { matches!(self.code, 500 | 502 | 504) }

    /// The first line that says something.
    pub fn text(&self) -> String {
        self.lines.iter().map(|line| line.trim()).find(|line| !line.is_empty()).unwrap_or_default().to_owned()
    }
}

impl fmt::Display for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.code, self.text())
    }
}

/// Puts the answers together from whatever pieces the network delivers.
#[derive(Debug)]
pub(crate) struct Replies {
    bytes: Vec<u8>,
    /// An answer of several lines whose last line is not here yet.
    open: Option<Reply>,
    length: usize,
    /// Nothing but answers may come: true until the server has greeted.
    pub strict: bool,
}

impl Replies {
    pub fn new() -> Self { Self { bytes: Vec::new(), open: None, length: 0, strict: true } }

    /// Where new bytes from the network belong.
    pub fn buffer(&mut self) -> &mut Vec<u8> { &mut self.bytes }

    pub fn is_empty(&self) -> bool { self.bytes.is_empty() && self.open.is_none() }

    /// The next answer, if all of it is here.
    pub fn next(&mut self) -> Result<Option<Reply>> {
        while let Some(end) = self.bytes.iter().position(|byte| *byte == b'\n') {
            self.length += end + 1;
            let line = String::from_utf8_lossy(&self.bytes[..end]).trim_end_matches('\r').to_owned();
            self.bytes.drain(..=end);
            if let Some(reply) = self.line(&line)? {
                self.length = 0;
                return Ok(Some(reply));
            }
            if self.length > LONGEST { break; }
        }
        if self.length + self.bytes.len() > LONGEST { return Err(FtpError::Protocol("an endless answer".into())); }
        Ok(None)
    }

    fn line(&mut self, line: &str) -> Result<Option<Reply>> {
        let code = line.get(..3).filter(|digits| digits.bytes().all(|b| b.is_ascii_digit())).and_then(|digits| digits.parse().ok());
        let rest = line.get(3..).unwrap_or_default();
        if let Some(reply) = &mut self.open {
            let same = code == Some(reply.code);
            if same && (rest.is_empty() || rest.starts_with(' ')) {
                reply.lines.push(rest.trim().to_owned());
                return Ok(self.open.take());
            }
            reply.lines.push(if same && rest.starts_with('-') { rest[1..].to_owned() } else { line.to_owned() });
            return Ok(None);
        }
        match code.filter(|code| (100..600).contains(code)) {
            Some(code) if rest.starts_with('-') => self.open = Some(Reply { code, lines: vec![rest[1..].to_owned()] }),
            Some(code) if rest.is_empty() || rest.starts_with(' ') => return Ok(Some(Reply { code, lines: vec![rest.trim().to_owned()] })),
            // Some servers forget the code in front of a line. That does no harm later, but nobody greets like this.
            _ if self.strict && !line.trim().is_empty() => {
                return Err(FtpError::Protocol(format!("this is no FTP server, it says {:?}", line.chars().take(80).collect::<String>())));
            }
            _ => {}
        }
        Ok(None)
    }
}

/// The port of `229 Entering Extended Passive Mode (|||50001|)`.
pub(crate) fn extended_port(reply: &Reply) -> Result<u16> {
    let text = reply.lines.join(" ");
    let port = text.find('(').and_then(|at| {
        let inside = &text[at + 1..];
        let sign = inside.chars().next()?;
        inside.split(sign).nth(3)?.parse().ok()
    });
    port.filter(|port| *port > 0).ok_or_else(|| FtpError::Protocol(format!("no port in {reply}")))
}

/// The port of `227 Entering Passive Mode (192,168,1,2,195,81)`. The address in
/// it is ignored: it may lead to another computer, by mistake behind a router
/// or on purpose.
pub(crate) fn passive_port(reply: &Reply) -> Result<u16> {
    let text = reply.lines.join(" ");
    let groups = text.split(|c: char| !c.is_ascii_digit() && c != ',').map(|group| group.split(',').map(str::parse::<u8>).collect::<Result<Vec<_>, _>>());
    let port = groups.flatten().find(|numbers| numbers.len() == 6).map(|n| u16::from(n[4]) << 8 | u16::from(n[5]));
    port.filter(|port| *port > 0).ok_or_else(|| FtpError::Protocol(format!("no port in {reply}")))
}

/// The folder of `257 "/home/me" is the current folder`; a quotation mark in the name is written twice.
pub(crate) fn quoted_path(reply: &Reply) -> Option<String> {
    let text = reply.text();
    let mut inside = text[text.find('"')? + 1..].chars().peekable();
    let mut path = String::new();
    while let Some(c) = inside.next() {
        if c == '"' && inside.next_if_eq(&'"').is_none() { return Some(path).filter(|path| !path.is_empty()); }
        path.push(c);
    }
    None
}

/// What the server can do besides the oldest commands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Features {
    pub mlst: bool,
    pub utf8: bool,
    pub rest: bool,
    pub size: bool,
    pub mdtm: bool,
    pub mfmt: bool,
    /// A command that makes MLSD tell everything we ask for.
    pub facts: Option<String>,
}

impl Features {
    pub fn parse(reply: &Reply) -> Self {
        let mut found = Self::default();
        if !reply.is_done() { return found; }
        for line in &reply.lines {
            let line = line.trim().to_uppercase();
            let (name, rest) = line.split_once(' ').unwrap_or((&line, ""));
            match name {
                "MLST" => {
                    found.mlst = true;
                    found.facts = wanted_facts(rest);
                }
                "MLSD" => found.mlst = true,
                "UTF8" => found.utf8 = true,
                "REST" => found.rest = rest.contains("STREAM"),
                "SIZE" => found.size = true,
                "MDTM" => found.mdtm = true,
                "MFMT" => found.mfmt = true,
                _ => {}
            }
        }
        found
    }

    /// The server is one of today: such a one reads command after command, also
    /// when several arrive at once. A camera or printer may only see the first.
    pub fn is_modern(&self) -> bool { self.mlst || self.utf8 }
}

/// `type*;size*;modify*;UNIX.mode;` marks what is told anyway with a star.
fn wanted_facts(offered: &str) -> Option<String> {
    let known = |fact: &&str| matches!(fact.trim_end_matches('*'), "TYPE" | "SIZE" | "MODIFY" | "UNIX.MODE");
    let wanted: Vec<&str> = offered.split(';').map(str::trim).filter(known).collect();
    if wanted.iter().all(|fact| fact.ends_with('*')) { return None; }
    Some(format!("OPTS MLST {};", wanted.iter().map(|fact| fact.trim_end_matches('*')).collect::<Vec<_>>().join(";")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<Reply> {
        let mut replies = Replies::new();
        replies.strict = false;
        replies.buffer().extend(text.as_bytes());
        std::iter::from_fn(|| replies.next().unwrap()).collect()
    }
    fn one(text: &str) -> Reply { read(text).remove(0) }

    #[test]
    fn a_reply_in_pieces_is_put_together() {
        let mut replies = Replies::new();
        let mut found = Vec::new();
        for byte in b"220-Welcome\r\n220 is only the end of it when the code comes first\r\n331 Password\r\n" {
            replies.buffer().push(*byte);
            found.extend(replies.next().unwrap());
        }
        assert_eq!(found.iter().map(|r| r.code).collect::<Vec<_>>(), [220, 331]);
        assert_eq!(found[0].text(), "Welcome");
        assert!(replies.is_empty());
    }

    #[test]
    fn a_reply_of_several_lines_ends_at_its_own_code() {
        let reply = one("211-Features:\r\n MDTM\r\n211-SIZE\r\n550 not the end\r\n 211 neither\r\n211 End\r\n");
        assert_eq!(reply.lines, ["Features:", " MDTM", "SIZE", "550 not the end", " 211 neither", "End"]);
    }

    #[test]
    fn missing_texts_and_lone_line_feeds_are_understood() {
        assert_eq!(read("200\n226 \r\n250-\r\n250\r\n").iter().map(|r| (r.code, r.text())).collect::<Vec<_>>(), [(200, String::new()), (226, String::new()), (250, String::new())]);
    }

    #[test]
    fn a_line_without_a_code_does_not_confuse_later_replies() {
        assert_eq!(read("hello\r\n\r\n99 bottles\r\n999 no such code\r\n226 Done\r\n"), [Reply { code: 226, lines: vec!["Done".into()] }]);
    }

    #[test]
    fn something_that_is_no_ftp_server_is_named() {
        let mut replies = Replies::new();
        replies.buffer().extend(b"SSH-2.0-OpenSSH_9.6\r\n");
        assert!(replies.next().unwrap_err().to_string().contains("SSH-2.0-OpenSSH_9.6"));
    }

    #[test]
    fn an_endless_reply_ends_in_an_error() {
        let mut replies = Replies::new();
        replies.buffer().extend(b"220-");
        replies.buffer().resize(LONGEST + 1, b'x');
        assert!(replies.next().is_err());
        let mut replies = Replies::new();
        replies.buffer().extend("220-again\r\n".repeat(LONGEST / 11 + 1).as_bytes());
        assert!(replies.next().is_err());
    }

    #[test]
    fn text_that_is_not_utf8_stays_readable() {
        let mut replies = Replies::new();
        replies.buffer().extend(b"550 caf\xe9: No such file\r\n");
        let reply = replies.next().unwrap().unwrap();
        assert!(matches!(FtpError::refused(&reply), FtpError::NotFound(text) if text.starts_with("550 caf")));
    }

    #[test]
    fn ports_are_found_in_all_usual_ways_to_write_them() {
        for (text, port) in [("229 Entering Extended Passive Mode (|||50001|)", 50001), ("229 ok (!!!21!)", 21), ("229 (|1|10.0.0.1|6446|)", 6446)] {
            assert_eq!(extended_port(&one(&format!("{text}\r\n"))).unwrap(), port);
        }
        for text in ["229 Entering Extended Passive Mode", "229 (|||0|)", "229 (|||70000|)", "229 ()", "229 ("] {
            assert!(extended_port(&one(&format!("{text}\r\n"))).is_err(), "{text}");
        }
        for text in ["227 Entering Passive Mode (192,168,1,2,195,81)", "227 Entering Passive Mode 192,168,1,2,195,81", "227 =192,168,1,2,195,81"] {
            assert_eq!(passive_port(&one(&format!("{text}\r\n"))).unwrap(), 195 * 256 + 81);
        }
        for text in ["227 Entering Passive Mode", "227 (1,2,3,4,5)", "227 (1,2,3,4,500,6)", "227 (1,2,3,4,0,0)"] {
            assert!(passive_port(&one(&format!("{text}\r\n"))).is_err(), "{text}");
        }
    }

    #[test]
    fn the_folder_after_login_may_have_quotation_marks() {
        assert_eq!(quoted_path(&one("257 \"/home/\"\"me\"\"\" is current\r\n")).as_deref(), Some("/home/\"me\""));
        for text in ["257 /home", "257 \"/home", "257 \"\""] { assert_eq!(quoted_path(&one(&format!("{text}\r\n"))), None, "{text}"); }
    }

    #[test]
    fn features_are_read_in_any_case_and_facts_are_asked_for() {
        let found = Features::parse(&one("211-Extensions:\r\n mlst Type*;Size*;Modify*;Perm*;UNIX.mode;UNIX.uid;\r\n REST STREAM\r\n utf8\r\n SIZE\r\n MDTM\r\n211 End\r\n"));
        assert!(found.mlst && found.rest && found.utf8 && found.size && found.mdtm && !found.mfmt);
        assert_eq!(found.facts.as_deref(), Some("OPTS MLST TYPE;SIZE;MODIFY;UNIX.MODE;"));
        assert_eq!(Features::parse(&one("211-Ext\r\n MLST type*;size*;modify*;\r\n211 End\r\n")).facts, None);
        assert_eq!(Features::parse(&one("500 What?\r\n")), Features::default());
    }

    #[test]
    fn refusals_become_errors_the_app_can_judge() {
        let error = |text: &str| FtpError::refused(&one(&format!("{text}\r\n")));
        for (text, words, temporary) in [
            ("550 /a: No such file or directory", "no such file", false),
            ("550-Не удается найти указанный файл. \r\n Win32 error:   ...\r\n550 End", "no such file", false),
            ("550 Permission denied.", "permission denied", false),
            ("553 Could not create file: Access is denied.", "permission denied", false),
            ("552 Quota exceeded", "no space", false),
            ("451 write: No space left on device", "no space", false),
            ("421 Timeout.", "connection lost", true),
            ("450 File busy", "450 File busy", true),
            ("502 Command not implemented.", "not support", false),
            ("550 Is a directory", "550 Is a directory", false),
        ] {
            let error = error(text);
            assert!(error.to_string().contains(words), "{text} became {error}");
            assert_eq!(error.is_temporary(), temporary, "{text}");
        }
    }

    #[test]
    fn too_many_logins_are_not_taken_for_a_wrong_password() {
        let error = |text: &str| FtpError::login_refused(&one(&format!("{text}\r\n")));
        for text in ["421 Too many users", "530 Sorry, the maximum number of clients (5) for this user are already connected.", "530 Too many connections"] {
            let error = error(text);
            assert!(error.is_temporary(), "{text} became {error}");
        }
        assert!(matches!(error("530 Login incorrect."), FtpError::LoginRefused(_)));
    }
}

//! Protected servers: a dangerous command typed by the person waits for a second look.
//!
//! The check happens between the keyboard and the server. It only looks at a line that
//! stands at a shell prompt, so a password or an answer to a program is never examined,
//! shown or held. It is a guard against mistakes, not a restriction: the person decides.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

use local_autocomplete::direct::InputContext;

use crate::core::command_risk::{classify, may_cut_off, CutOff, Risk};

const PASTE: (&str, &str) = ("\x1b[200~", "\x1b[201~");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub command: String,
    /// Why a protected server asks; empty on another one.
    pub reason: String,
    /// The command can close the way to the server.
    pub cut_off: Option<CutOff>,
}

/// What stands on the line with the cursor.
pub struct Line {
    pub before: String,
    pub after: String,
    /// A full-screen program is running.
    pub alt: bool,
}

#[derive(Default)]
struct State {
    typed: InputContext,
    pasted: String,
    prompt: Option<String>,
    /// The computer that the first prompt named, and whether the last one named another:
    /// a way back would be opened here, but the command would run there.
    host: Option<String>,
    elsewhere: bool,
    /// The line being typed was begun at an empty shell prompt.
    begun: bool,
    held: Option<(Held, Vec<u8>)>,
}

#[derive(Default)]
pub struct Guard {
    on: AtomicBool,
    /// Commands that can close the way to the server wait on every server.
    way_back: AtomicBool,
    state: Mutex<State>,
}

pub enum Verdict {
    Send(Vec<u8>),
    /// Kept back until the person decides.
    Hold,
    /// The line was recalled or completed and has not appeared on the screen yet.
    Wait(Vec<u8>),
}

impl Guard {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::Acquire)
    }

    pub fn set(&self, on: bool) {
        self.on.store(on, Ordering::Release);
    }

    /// Whether a way back is offered.
    pub fn offer_way_back(&self, offer: bool) {
        self.way_back.store(offer, Ordering::Release);
    }

    /// The shell waits for a command: `line` is its prompt and nothing else.
    pub fn at_prompt(&self, line: &str) {
        let mut state = self.state();
        if let Some(host) = crate::shell_cwd::parse_prompt(line).and_then(|prompt| prompt.host) {
            let own = state.host.get_or_insert_with(|| host.clone());
            let elsewhere = !crate::shell_cwd::same_host(own, &host);
            state.elsewhere = elsewhere;
        }
        if state.held.is_none() {
            state.prompt = Some(line.to_owned());
            state.begun = true;
        }
    }

    /// The person is in the shell of another server, as far as the prompt says.
    pub fn elsewhere(&self) -> bool { self.state().elsewhere }

    /// The prompt the shell showed last.
    pub fn last_prompt(&self) -> Option<String> {
        self.state().prompt.clone()
    }

    pub fn held(&self) -> Option<Held> {
        self.state().held.as_ref().map(|(held, _)| held.clone())
    }

    /// The person agreed: the bytes to send.
    pub fn release(&self) -> Option<Vec<u8>> {
        let mut state = self.state();
        let (_, bytes) = state.held.take()?;
        state.pasted.clear();
        state.typed = InputContext::default();
        state.begun = false;
        Some(bytes)
    }

    /// The person refused: the line stays at the prompt, unsent.
    pub fn refuse(&self) {
        let mut state = self.state();
        if let Some((held, _)) = state.held.take() {
            // The screen shows only the last line of a pasted script.
            state.pasted = if held.command.contains('\n') { held.command } else { String::new() };
            // What is typed next continues a line that only the screen knows now.
            state.typed = InputContext::default();
            state.typed.input(b"\x1b[A");
        }
    }

    pub fn check(&self, bytes: Vec<u8>, patient: bool, line: impl FnOnce() -> Option<Line>) -> Verdict {
        let mut state = self.state();
        if state.held.is_some() {
            return Verdict::Hold;
        }
        let known = state.typed.prefix().to_owned();
        let text = String::from_utf8_lossy(&bytes);
        let (outside, pasted) = split_paste(&text);
        let offers = self.way_back.load(Ordering::Acquire) && !state.elsewhere;
        let submitted = (self.is_on() || offers) && outside.contains(['\r', '\n']);
        if submitted {
            // An empty known line and an unknown one look the same, so ask the tracker.
            let recalled = known.is_empty() && !state.typed.known_empty();
            let pasted = format!("{}{pasted}", state.pasted);
            let line = line().filter(|line| !line.alt);
            // A long line can look torn on the screen; what was typed at the prompt still counts.
            let shown = line.and_then(|line| at_prompt(&line, state.prompt.as_deref()).or_else(|| (state.begun && !known.is_empty()).then(|| known.clone())));
            if let Some(typed) = shown {
                let mut candidates = Vec::new();
                if pasted.contains(['\r', '\n']) {
                    candidates.push(pasted.replace('\r', "\n"));
                }
                if recalled {
                    if typed.trim().is_empty() && pasted.is_empty() && patient {
                        return Verdict::Wait(bytes);
                    }
                    candidates.push(typed);
                } else {
                    let mut whole = known;
                    whole.push_str(&readable(&text));
                    candidates.push(whole);
                }
                for command in candidates {
                    let command = command.trim();
                    let cut_off = if offers { may_cut_off(command) } else { None };
                    let reason = match classify(command) { Risk::Dangerous(reason) if self.is_on() => reason, _ => String::new() };
                    if cut_off.is_some() || !reason.is_empty() {
                        state.held = Some((Held { command: command.to_owned(), reason, cut_off }, bytes));
                        return Verdict::Hold;
                    }
                }
            }
            state.pasted.clear();
            state.begun = false;
        } else {
            state.pasted.push_str(&pasted);
            let long = state.pasted.len().saturating_sub(64 * 1024);
            if long > 0 { state.pasted.clear(); }
            if bytes.contains(&3) || bytes.contains(&0x15) { state.pasted.clear(); }
        }
        state.typed.input(&bytes);
        state.typed.commands.clear();
        state.typed.submitted = None;
        state.typed.raw_input.clear();
        Verdict::Send(bytes)
    }
}

/// The text of `bytes` without the paste markers and up to the last Enter.
fn readable(text: &str) -> String {
    let text = text.replace(PASTE.0, "").replace(PASTE.1, "").replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\u{8}' | '\u{7f}' => { out.pop(); }
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

fn split_paste(text: &str) -> (String, String) {
    let (mut outside, mut inside) = (String::new(), String::new());
    let mut rest = text;
    while let Some(start) = rest.find(PASTE.0) {
        outside.push_str(&rest[..start]);
        rest = &rest[start + PASTE.0.len()..];
        let end = rest.find(PASTE.1).unwrap_or(rest.len());
        inside.push_str(&rest[..end]);
        rest = rest.get(end + PASTE.1.len()..).unwrap_or("");
    }
    outside.push_str(rest);
    (outside, inside)
}

/// The command on a line that starts with a shell prompt; None when it is not one.
fn at_prompt(line: &Line, prompt: Option<&str>) -> Option<String> {
    let command = match prompt.and_then(|prompt| line.before.strip_prefix(prompt)) {
        Some(command) => command,
        // The next line of a command that is not finished yet.
        None => match line.before.strip_prefix("> ") {
            Some(command) => command,
            None => crate::shell_cwd::command_after_prompt(&line.before)?,
        },
    };
    // Text far to the right is a second prompt, not a part of the command.
    let after = line.after.split("    ").next().unwrap_or("");
    Some(format!("{command}{after}").trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROMPT: &str = "admin@db1:/srv$ ";

    fn line(command: &str) -> impl FnOnce() -> Option<Line> + '_ {
        move || Some(Line { before: format!("{PROMPT}{command}"), after: String::new(), alt: false })
    }

    fn guard() -> Guard {
        let guard = Guard::default();
        guard.set(true);
        guard.at_prompt(PROMPT);
        guard
    }

    fn sent(verdict: Verdict) -> bool {
        matches!(verdict, Verdict::Send(_))
    }

    fn type_in(guard: &Guard, text: &str) {
        for c in text.chars() {
            assert!(sent(guard.check(c.to_string().into_bytes(), true, || panic!("only Enter looks at the screen"))));
        }
    }

    #[test]
    fn a_dangerous_command_waits_and_an_ordinary_one_does_not() {
        let guard = guard();
        type_in(&guard, "ls -la /srv");
        assert!(sent(guard.check(b"\r".to_vec(), true, line("ls -la /srv"))));
        type_in(&guard, "rm -rf /srv/date\u{7f}a");
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("rm -rf /srv/data")), Verdict::Hold));
        let held = guard.held().unwrap();
        assert_eq!(held.command, "rm -rf /srv/data");
        assert!(!held.reason.is_empty());
        assert!(matches!(guard.check(b"y".to_vec(), true, || None), Verdict::Hold), "nothing goes past the question");
        assert_eq!(guard.release().as_deref(), Some(&b"\r"[..]));
        assert!(guard.held().is_none());
        type_in(&guard, "ls");
        assert!(sent(guard.check(b"\r".to_vec(), true, line("ls"))), "the next line starts afresh");
    }

    #[test]
    fn a_refused_line_can_be_edited_and_is_checked_again() {
        let guard = guard();
        type_in(&guard, "rm -rf /srv/data");
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("rm -rf /srv/data")), Verdict::Hold));
        guard.refuse();
        assert!(guard.held().is_none());
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("rm -rf /srv/data")), Verdict::Hold));
        guard.refuse();
        assert!(sent(guard.check(vec![0x15], true, || None)));
        type_in(&guard, "ls");
        assert!(sent(guard.check(b"\r".to_vec(), true, line("ls"))));
    }

    #[test]
    fn a_recalled_command_is_read_from_the_screen() {
        let guard = guard();
        assert!(sent(guard.check(b"\x1b[A".to_vec(), true, || None)));
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("")), Verdict::Wait(_)), "its echo is still on the way");
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("sudo reboot")), Verdict::Hold));
        assert_eq!(guard.held().unwrap().command, "sudo reboot");
    }

    #[test]
    fn a_way_back_is_offered_on_every_server() {
        let guard = Guard::default();
        guard.offer_way_back(true);
        guard.at_prompt(PROMPT);
        type_in(&guard, "sudo ufw enable");
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("sudo ufw enable")), Verdict::Hold));
        let held = guard.held().unwrap();
        assert!(held.reason.is_empty() && held.cut_off.is_some());
        guard.release();
        guard.at_prompt(PROMPT);
        type_in(&guard, "rm -rf /srv/data");
        assert!(sent(guard.check(b"\r".to_vec(), true, line("rm -rf /srv/data"))), "only a protected server asks about this");
    }

    #[test]
    fn no_way_back_is_offered_in_the_shell_of_another_server() {
        let guard = Guard::default();
        guard.offer_way_back(true);
        guard.at_prompt(PROMPT);
        let there = |command: &'static str| move || Some(Line { before: format!("admin@web:~$ {command}"), after: String::new(), alt: false });
        guard.at_prompt("admin@web:~$ ");
        type_in(&guard, "sudo ufw enable");
        assert!(sent(guard.check(b"\r".to_vec(), true, there("sudo ufw enable"))));
        guard.set(true);
        guard.at_prompt("admin@web:~$ ");
        type_in(&guard, "rm -rf /srv");
        assert!(matches!(guard.check(b"\r".to_vec(), true, there("rm -rf /srv")), Verdict::Hold), "a protected server still asks");
        guard.release();
        guard.at_prompt(PROMPT);
        type_in(&guard, "sudo ufw enable");
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("sudo ufw enable")), Verdict::Hold), "back on the first server");
    }

    #[test]
    fn a_pasted_script_is_read_as_a_whole() {
        let guard = guard();
        assert!(sent(guard.check(b"\x1b[200~cd /srv\nrm -rf data\nls\x1b[201~".to_vec(), true, || None)));
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("ls")), Verdict::Hold));
        assert!(guard.held().unwrap().command.contains("rm -rf data"));
        guard.refuse();
        assert!(matches!(guard.check(b"\r".to_vec(), true, line("ls")), Verdict::Hold), "the script is still there");
        guard.refuse();
        assert!(sent(guard.check(vec![3], true, || None)));
        // Without paste marks every line runs at once.
        assert!(matches!(guard.check(b"ls\rrm -rf /srv\r".to_vec(), true, line("")), Verdict::Hold));
    }

    #[test]
    fn a_line_torn_on_the_screen_is_still_checked() {
        let guard = guard();
        let torn = || Some(Line { before: "ojects:~/a/long/folder$ rm -rf logs pr".into(), after: String::new(), alt: false });
        type_in(&guard, "rm -rf logs projects");
        assert!(matches!(guard.check(b"\r".to_vec(), true, torn), Verdict::Hold));
        assert_eq!(guard.held().unwrap().command, "rm -rf logs projects");
        guard.release();
        type_in(&guard, "rm -rf logs");
        assert!(sent(guard.check(b"\r".to_vec(), true, torn)), "typed into a running program");
    }

    #[test]
    fn passwords_answers_and_full_screen_programs_are_left_alone() {
        let guard = guard();
        type_in(&guard, "sudo id");
        assert!(sent(guard.check(b"\r".to_vec(), true, line("sudo id"))));
        type_in(&guard, "rm -rf /");
        let password = || Some(Line { before: "[sudo] password for admin: ".into(), after: String::new(), alt: false });
        assert!(sent(guard.check(b"\r".to_vec(), true, password)));
        type_in(&guard, "rm -rf /");
        let editor = || Some(Line { before: format!("{PROMPT}rm -rf /"), after: String::new(), alt: true });
        assert!(sent(guard.check(b"\r".to_vec(), true, editor)));
        guard.set(false);
        type_in(&guard, "rm -rf /");
        assert!(sent(guard.check(b"\r".to_vec(), true, || panic!("an ordinary server is not watched"))));
    }
}

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, OnceLock,
};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::pty_command::{Capture, Completed};

pub struct Request {
    pub command: String,
    pub cancel: CancellationToken,
    pub reply: oneshot::Sender<Result<Completed, String>>,
    /// A folder that stands first in the PATH of the command.
    pub door: Option<String>,
}

/// It changes nothing, but afterwards the shell has said where it is.
pub const LOOK: &str = ": Shibboleet looks where this terminal is";

#[cfg(test)]
mod tests {
    use super::*;

    fn request(
        command: &str,
        cancel: CancellationToken,
    ) -> (Request, oneshot::Receiver<Result<Completed, String>>) {
        let (reply, result) = oneshot::channel();
        (
            Request {
                command: command.into(),
                cancel,
                reply,
                door: None,
            },
            result,
        )
    }

    #[test]
    fn fish_prompt_is_ready_but_application_prompt_is_not() {
        let agent = Agent::default();
        agent.observe_shell("/usr/bin/fish");
        assert!(agent.at_shell_prompt("❯ "));
        assert!(agent.at_shell_prompt("borris@server ~> "));
        assert!(!agent.at_shell_prompt("mysql> "));
        assert!(!agent.at_shell_prompt("password: "));
        assert!(!agent.at_shell_prompt("❯ unfinished input"));
        agent.set_ready(true);
        let (r, _) = request("set -g TEST fish", CancellationToken::new());
        let wire = agent.begin(r).unwrap();
        assert!(wire.contains("set --local __brossh_prev $status"));
    }

    #[test]
    fn refuses_busy_terminal_and_resolves_closed_command() {
        let agent = Agent::default();
        let (r, mut result) = request("id", CancellationToken::new());
        assert!(agent.begin(r).is_none());
        assert!(result.try_recv().unwrap().unwrap_err().contains("busy"));
        agent.set_ready(true);
        let (r, mut result) = request("id", CancellationToken::new());
        assert!(agent.begin(r).is_some());
        let (r, mut second) = request("pwd", CancellationToken::new());
        assert!(agent.begin(r).is_none());
        assert!(second
            .try_recv()
            .unwrap()
            .unwrap_err()
            .contains("already running"));
        agent.fail("connection lost");
        assert_eq!(result.try_recv().unwrap().unwrap_err(), "connection lost");
        assert!(!agent.has_work());
    }

    #[test]
    fn cancelled_command_returns_to_prompt_without_closing_terminal() {
        let agent = Agent::default();
        agent.set_ready(true);
        let cancel = CancellationToken::new();
        let (r, mut result) = request("sleep 60", cancel.clone());
        agent.begin(r).unwrap();
        cancel.cancel();
        assert!(agent.needs_interrupt());
        assert!(!agent.needs_interrupt(), "send Ctrl+C only once");
        assert!(result.try_recv().unwrap().is_err());
        agent.set_ready(true);
        assert!(agent.ready());
        assert!(!agent.interruption_expired());
        assert!(agent.place().lost, "it can have gone anywhere before");
        assert!(agent.tidy().is_none(), "nothing was changed in the shell");
    }

    #[test]
    fn an_interrupted_command_leaves_no_folder_in_the_path() {
        let agent = Agent::default();
        agent.set_ready(true);
        let cancel = CancellationToken::new();
        let (mut r, _result) = request("sudo sleep 60", cancel.clone());
        r.door = Some("/run/.brossh-a/b".into());
        assert!(agent.begin(r).unwrap().contains("PATH='/run/.brossh-a/b':$PATH; [ ! -p '/run/.brossh-a/b/line' ] || . '/run/.brossh-a/b/line'"));
        assert!(!agent.untidy());
        cancel.cancel();
        assert!(agent.needs_interrupt());
        assert!(agent.tidy().is_none(), "not before the shell is back");
        for (seconds, expired) in [(4, false), (6, true)] {
            agent.active.lock().unwrap().as_mut().unwrap().interrupted = Instant::now().checked_sub(Duration::from_secs(seconds));
            assert_eq!(agent.interruption_expired(), expired);
        }
        agent.set_ready(true);
        assert!(agent.untidy() && agent.at_prompt() && !agent.ready(), "the next command has to wait for that");
        let wire = agent.tidy().unwrap();
        assert!(wire.contains(LOOK) && wire.contains("*:'/run/.brossh-a/b':*") && wire.contains("unset -f sudo") && !wire.contains("--brossh-line"), "{wire}");
        assert!(!agent.untidy() && agent.active());
    }

    #[test]
    fn a_command_that_never_began_leaves_no_folder_in_the_path_either() {
        let agent = Agent::default();
        agent.set_ready(true);
        let cancel = CancellationToken::new();
        let (mut r, mut result) = request("sudo sleep 60", cancel.clone());
        r.door = Some("/run/.brossh-a/b".into());
        agent.begin(r).unwrap();
        cancel.cancel();
        assert!(agent.needs_interrupt());
        assert!(result.try_recv().unwrap().is_err());
        agent.feed(b"^C\r\nann@web:~$ ");
        assert!(!agent.active() && agent.untidy());
        // On a line that stalls the text that tidies up can get lost too. But a shell that never
        // answers is not asked for ever.
        for again in [true, false] {
            agent.set_ready(true);
            assert!(agent.tidy().unwrap().contains("*:'/run/.brossh-a/b':*"));
            agent.active.lock().unwrap().as_mut().unwrap().since = Instant::now().checked_sub(Duration::from_secs(13)).unwrap();
            assert!(agent.needs_interrupt());
            agent.feed(b"^C\r\nann@web:~$ ");
            assert_eq!(agent.untidy(), again);
        }
        agent.set_ready(true);
        assert!(agent.ready());
    }

    #[test]
    fn a_question_without_an_answer_ends_and_leaves_the_terminal_open() {
        let agent = Agent::default();
        let change = |change: &dyn Fn(&mut Active)| change(agent.active.lock().unwrap().as_mut().unwrap());
        let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds)).unwrap();
        for (command, open) in [(LOOK, true), ("sleep 60", false)] {
            agent.set_ready(true);
            let (r, _result) = request(command, CancellationToken::new());
            agent.begin(r).unwrap();
            assert!(!agent.needs_interrupt(), "the answer can still come");
            change(&|active| active.since = ago(13));
            assert_eq!(agent.needs_interrupt(), open, "a command may take as long as it wants");
            change(&|active| active.interrupted = Some(ago(10)));
            assert_eq!(!agent.interruption_expired(), open);
            change(&|active| active.interrupted = Some(ago(61)));
            assert!(agent.interruption_expired());
            agent.feed(b"^C\r\nadmin@device:~$ ");
            assert!(!agent.active(), "the prompt is back");
        }
    }

    #[test]
    fn what_was_typed_during_a_command_can_move_the_shell_after_it() {
        let agent = Agent::default();
        let run = |typed: bool| {
            agent.set_ready(true);
            let (r, mut result) = request("npm run build", CancellationToken::new());
            let wire = agent.begin(r).unwrap();
            let nonce = wire.split("brossh-run;").nth(1).unwrap().split(';').next().unwrap().to_owned();
            if typed { agent.person_typed(); }
            agent.feed(format!("\x1b]777;brossh-run;{nonce};start\x07built\r\n\x1b]777;brossh-run;{nonce};end;0;1000@web@77;/home/ann;/srv/app;/srv/app\x07").as_bytes());
            assert_eq!(result.try_recv().unwrap().unwrap().exit_code, 0);
            agent.place()
        };
        let place = run(false);
        assert!(!place.lost && place.folder.as_deref() == Some("/srv/app"));
        assert!(run(true).lost);
        assert!(!run(false).lost);
    }

    #[test]
    fn a_question_of_sudo_that_nobody_answers_is_noticed() {
        let agent = Agent::default();
        agent.set_ready(true);
        let (r, _result) = request("make install", CancellationToken::new());
        let wire = agent.begin(r).unwrap();
        let nonce = wire.split("brossh-run;").nth(1).unwrap().split(';').next().unwrap().to_owned();
        agent.feed(format!("\x1b]777;brossh-run;{nonce};start\x07cc a.c\r\n").as_bytes());
        for (text, asks) in [("[sudo] pass", false), ("word for ann: ", true), ("\r\nSorry, try again.\r\n", false), ("\x1b[1m[sudo: authenticate] Password: \x1b[0m", true)] {
            agent.feed(text.as_bytes());
            assert_eq!(agent.sudo_asks().is_some(), asks, "{text:?}");
        }
        agent.person_typed();
        assert!(agent.sudo_asks().is_none(), "somebody is there");
    }

    #[test]
    fn only_the_first_prompt_may_take_long() {
        let (new, old) = (Agent::default(), Agent::default());
        old.waited.set(Instant::now().checked_sub(Duration::from_secs(60)).unwrap()).unwrap();
        let now = Instant::now();
        let first = new.patience();
        assert!(first >= now + Duration::from_secs(20) && new.patience() == first, "all who wait at the start give up together");
        assert!(old.patience() < now + Duration::from_secs(6));
    }

    #[test]
    fn only_some_shells_can_sign() {
        let agent = Agent::default();
        for (name, signs) in [("/usr/bin/zsh", true), ("ksh", false), ("bash", true), ("fish", false), ("vim", false), ("sh", true), ("vim", true)] {
            agent.observe_shell(name);
            assert_eq!(agent.signs(), signs, "{name}");
        }
    }

    #[test]
    fn closing_raw_input_cancels_only_its_child_token() {
        let agent = Agent::default();
        let epoch = CancellationToken::new();
        agent.note_input(epoch.child_token());
        agent.cancel();
        assert!(agent.needs_interrupt());
        assert!(!epoch.is_cancelled());
        agent.set_ready(true);
        assert!(!agent.has_work());
    }

    #[test]
    fn interrupt_during_readline_hides_partial_wrapper_and_releases_reply() {
        let agent = Agent::default();
        agent.set_ready(true);
        let cancel = CancellationToken::new();
        let (r, mut result) = request("id", cancel.clone());
        let wire = agent.begin(r).unwrap();
        assert!(agent.feed(&wire.as_bytes()[..40]).is_empty());
        cancel.cancel();
        assert!(agent.needs_interrupt());
        let shown = agent.feed(b"^C\r\nroot@fixture:~# ");
        assert_eq!(shown, b"^C\r\nroot@fixture:~# ");
        assert!(result.try_recv().unwrap().is_err());
        assert!(!agent.active());
    }

    #[test]
    fn prompt_cannot_swallow_a_pending_interrupt() {
        let agent = Agent::default();
        agent.note_input(CancellationToken::new());
        agent.cancel();
        agent.set_ready(true);
        assert!(!agent.ready());
        assert!(agent.needs_interrupt());
        agent.set_ready(true);
        assert!(agent.ready());

        let (r, _) = request("sleep 60", CancellationToken::new());
        agent.begin(r).unwrap();
        agent.cancel();
        agent.set_ready(true);
        assert!(!agent.ready());
        assert!(agent.needs_interrupt());
        agent.set_ready(true);
        assert!(agent.ready());
    }
}

/// What an interrupted command left in the PATH of the shell, and whether to try once more if the
/// line that removes it gets lost.
type Left = (String, bool);

struct Active {
    capture: Capture,
    door: Option<String>,
    /// What an earlier command left, and this one removes.
    stale: Option<Left>,
    cancel: CancellationToken,
    reply: Option<oneshot::Sender<Result<Completed, String>>>,
    since: Instant,
    interrupted: Option<Instant>,
    /// The end of what was printed, and since when that is a question of sudo.
    tail: Vec<u8>,
    asks: Option<Instant>,
}

impl Active {
    /// Shibboleet itself asks where the shell is.
    fn is_look(&self) -> bool { self.capture.command == LOOK }

    /// What is still in the shell if this did not come to its end.
    fn left(&mut self) -> Option<Left> {
        self.door.take().map(|door| (door, true)).or_else(|| self.stale.take().filter(|(_, again)| *again).map(|(folder, _)| (folder, false)))
    }

    fn printed(&mut self, bytes: &[u8]) {
        const LINE: usize = 400;
        if bytes.is_empty() { return; }
        self.tail.extend_from_slice(&bytes[bytes.len().saturating_sub(LINE)..]);
        self.tail.drain(..self.tail.len().saturating_sub(LINE));
        let text = crate::core::strip_ansi(&String::from_utf8_lossy(&self.tail));
        let line = text.rsplit(['\n', '\r']).next().unwrap_or_default();
        self.asks = crate::terminal::asks_for_sudo(line).then(Instant::now);
    }
}

/// Where the shell was after the last command of an agent.
#[derive(Clone, Default)]
pub struct Place {
    pub folder: Option<String>,
    pub shown_folder: Option<String>,
    pub who: Option<(u32, String)>,
    /// The number of the shell.
    pub shell: Option<u32>,
    pub home: Option<String>,
    /// Something was typed since, so the shell may have moved on.
    pub lost: bool,
}

#[derive(Default)]
pub struct Agent {
    place: Mutex<Place>,
    /// Somebody typed since the command of the agent began.
    typed: AtomicBool,
    ready: AtomicBool,
    fish: AtomicBool,
    signs: AtomicBool,
    active: Mutex<Option<Active>>,
    raw: AtomicBool,
    raw_cancel: Mutex<Option<CancellationToken>>,
    raw_interrupted: Mutex<Option<Instant>>,
    stale: Mutex<Option<Left>>,
    /// Since when somebody waits for the first prompt.
    waited: OnceLock<Instant>,
    /// Held by whoever asks the shell where it is.
    pub looks: tokio::sync::Mutex<()>,
}

impl Agent {
    pub fn observe_shell(&self, name: &str) {
        let name = name.trim().rsplit('/').next().unwrap_or("");
        if !matches!(name, "fish" | "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh") { return; }
        self.fish.store(name == "fish", Ordering::Release);
        self.signs.store(!matches!(name, "fish" | "ksh"), Ordering::Release);
    }

    /// Whether the shell can sign the calls of sudo that it makes, see core/sudo_own.sh.
    pub fn signs(&self) -> bool { self.signs.load(Ordering::Acquire) }

    pub fn at_shell_prompt(&self, line: &str) -> bool {
        crate::shell_cwd::parse_prompt(line).is_some_and(|p| {
            p.probe_ok || line.trim_end().ends_with('❯')
                || (self.fish.load(Ordering::Acquire) && p.host.is_some() && line.trim_end().ends_with('>'))
        })
    }

    pub fn place(&self) -> Place { self.place.lock().unwrap_or_else(|p| p.into_inner()).clone() }

    /// The person typed, so the shell may be in another folder, or on another computer. What is
    /// typed while a command runs can reach the shell after it.
    pub fn person_typed(&self) {
        self.typed.store(true, Ordering::Release);
        self.place.lock().unwrap_or_else(|p| p.into_inner()).lost = true;
    }

    pub fn active(&self) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    /// How long sudo has been waiting in the command of the agent for a password that nobody types.
    pub fn sudo_asks(&self) -> Option<Duration> {
        if self.typed.load(Ordering::Acquire) { return None; }
        self.active.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.asks.map(|since| since.elapsed())
    }

    /// Whether the shell can take a command of an agent.
    pub fn ready(&self) -> bool { self.at_prompt() && !self.untidy() }

    /// Whether what is typed now goes to the shell.
    pub fn at_prompt(&self) -> bool { self.ready.load(Ordering::Acquire) && !self.has_work() }

    /// Until when to wait for a prompt before a command is judged. On a slow server the shell
    /// needs a while for its first one, and until then nobody knows where a command would run. But
    /// some devices never show a prompt that Shibboleet knows, so this is long only at the start.
    pub fn patience(&self) -> Instant {
        let now = Instant::now();
        (*self.waited.get_or_init(|| now) + Duration::from_secs(20)).max(now + Duration::from_secs(5))
    }

    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::Release);
        if ready {
            // Interactive shells may abandon the rest of the wrapper on SIGINT,
            // so no completion marker follows. A returned prompt releases the
            // cancelled command without destroying the administrator's terminal.
            let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(mut ended) = active.take_if(|a| a.interrupted.is_some()) {
                self.person_typed();
                *self.stale.lock().unwrap_or_else(|p| p.into_inner()) = ended.left();
                if let Some(reply) = ended.reply {
                    let _ = reply.send(Err("Agent command interrupted".into()));
                }
            }
            drop(active);
            // Do not discard a cancellation before the writer has sent Ctrl+C.
            let awaiting_interrupt = self
                .raw_cancel
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .is_some_and(|c| c.is_cancelled())
                && self
                    .raw_interrupted
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .is_none();
            if awaiting_interrupt {
                return;
            }
            self.raw.store(false, Ordering::Release);
            *self.raw_cancel.lock().unwrap_or_else(|p| p.into_inner()) = None;
            *self
                .raw_interrupted
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = None;
        }
    }

    pub fn note_input(&self, cancel: CancellationToken) {
        *self.raw_cancel.lock().unwrap_or_else(|p| p.into_inner()) = Some(cancel);
        self.raw.store(true, Ordering::Release);
        self.person_typed();
        self.set_ready(false);
    }

    pub fn has_work(&self) -> bool {
        self.active() || self.raw.load(Ordering::Acquire)
    }

    pub fn begin(&self, request: Request) -> Option<String> {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let error = if request.cancel.is_cancelled() {
            Some("Agent command cancelled")
        } else if active.is_some() {
            Some("An agent command is already running in this terminal")
        } else if !self.ready.load(Ordering::Acquire) {
            Some("Terminal is busy or is not at a shell prompt; use write_terminal to interact with the foreground application")
        } else if request.command.contains('\0') || request.command.len() > 64 * 1024 {
            Some("Shell command must contain no NUL bytes and be at most 64 KiB")
        } else {
            None
        };
        if let Some(error) = error {
            let _ = request.reply.send(Err(error.into()));
            return None;
        }
        let stale = self.stale.lock().unwrap_or_else(|p| p.into_inner()).take();
        let folder = stale.as_ref().map(|(folder, _)| folder.as_str());
        let capture = Capture::for_shell(&request.command, &crate::shell_cwd::nonce(), self.fish.load(Ordering::Acquire), request.door.as_deref(), folder);
        let wire = capture.wire.clone();
        *active = Some(Active {
            capture,
            door: request.door,
            stale,
            cancel: request.cancel,
            reply: Some(request.reply),
            since: Instant::now(),
            interrupted: None,
            tail: Vec::new(),
            asks: None,
        });
        self.ready.store(false, Ordering::Release);
        self.typed.store(false, Ordering::Release);
        Some(wire)
    }

    /// Whether the shell still has something in its PATH that belonged to an interrupted command.
    pub fn untidy(&self) -> bool { self.stale.lock().unwrap_or_else(|p| p.into_inner()).is_some() }

    /// What to type to bring the shell back to how it was, as soon as it is at its prompt.
    pub fn tidy(&self) -> Option<String> {
        if !self.untidy() || !self.at_prompt() { return None; }
        let (reply, _) = oneshot::channel();
        self.begin(Request { command: LOOK.into(), cancel: CancellationToken::new(), reply, door: None })
    }

    pub fn feed(&self, bytes: &[u8]) -> Vec<u8> {
        let mut slot = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let Some(active) = slot.as_mut() else {
            return bytes.to_vec();
        };
        let update = active.capture.feed(bytes);
        let mut shown = Vec::new();
        if active.interrupted.is_some() {
            if let Some(waiting) = active.capture.waiting_for_start() {
                let text = crate::core::strip_ansi(&String::from_utf8_lossy(waiting));
                if let Some(prompt) = text
                    .lines()
                    .last()
                    .filter(|line| self.at_shell_prompt(line))
                {
                    // Ctrl+C can cancel readline before the start marker exists.
                    // Discard the partial wrapper echo, keeping the returned prompt.
                    shown.extend_from_slice(b"^C\r\n");
                    shown.extend_from_slice(prompt.as_bytes());
                    if let Some(reply) = active.reply.take() {
                        let _ =
                            reply.send(Err("Agent command interrupted before execution".into()));
                    }
                    // The shell may have come as far as its PATH.
                    *self.stale.lock().unwrap_or_else(|p| p.into_inner()) = active.left();
                    *slot = None;
                    return shown;
                }
            }
        }
        if let Some(preamble) = update.preamble {
            shown.extend(crate::pty_command::preamble_modes(&preamble));
            for ch in active.capture.command.chars() {
                match ch {
                    '\n' => shown.extend_from_slice(b"\r\n"),
                    '\t' => shown.push(b'\t'),
                    c if c.is_control() => shown.extend(c.escape_default().to_string().as_bytes()),
                    c => {
                        let mut buf = [0; 4];
                        shown.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    }
                }
            }
            shown.extend_from_slice(b"\r\n");
        }
        active.printed(&update.display);
        shown.extend(update.display);
        if let Some(result) = update.completed {
            let mut place = self.place.lock().unwrap_or_else(|p| p.into_inner());
            match &result {
                Ok(done) if done.folder.is_some() => *place = Place { folder: done.folder.clone(), shown_folder: done.shown_folder.clone(), who: done.who.clone(), shell: done.shell, home: done.home.clone(), lost: self.typed.load(Ordering::Acquire) },
                _ => place.lost = true,
            }
            drop(place);
            if let Some(reply) = active.reply.take() {
                let result = if active.cancel.is_cancelled() {
                    Err("Agent command cancelled".into())
                } else {
                    result
                };
                let _ = reply.send(result);
            }
            *slot = None;
        }
        shown
    }

    pub fn needs_interrupt(&self) -> bool {
        if self.raw.load(Ordering::Acquire)
            && self
                .raw_cancel
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .is_some_and(|c| c.is_cancelled())
        {
            let mut interrupted = self
                .raw_interrupted
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if interrupted.is_none() {
                *interrupted = Some(Instant::now());
                return true;
            }
        }
        let mut slot = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let Some(active) = slot.as_mut() else {
            return false;
        };
        // Devices and tcsh do not know the question of Shibboleet, and must not be busy with it for ever.
        let silent = active.is_look() && active.since.elapsed() >= Duration::from_secs(12);
        if !(active.cancel.is_cancelled() || silent) || active.interrupted.is_some() {
            return false;
        }
        active.interrupted = Some(Instant::now());
        if let Some(reply) = active.reply.take() {
            let _ = reply.send(Err("Agent command cancelled by the administrator".into()));
        }
        true
    }

    pub fn cancel(&self) {
        if let Some(active) = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            active.cancel.cancel();
        }
        if let Some(cancel) = self
            .raw_cancel
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            cancel.cancel();
        }
    }

    pub fn interruption_expired(&self) -> bool {
        // That question changes nothing, so the terminal does not end because a line is slow. And to
        // a program of root the signal has a longer way.
        let limit = |active: &Active| Duration::from_secs(if active.is_look() { 60 } else if active.door.is_some() { 5 } else { 2 });
        self.active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|a| a.interrupted.is_some_and(|at| at.elapsed() >= limit(a)))
            || self
                .raw_interrupted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(2))
    }

    pub fn fail(&self, error: &str) {
        if let Some(mut active) = self.active.lock().unwrap_or_else(|p| p.into_inner()).take() {
            if let Some(reply) = active.reply.take() {
                let _ = reply.send(Err(error.into()));
            }
        }
        self.ready.store(false, Ordering::Release);
        self.raw.store(false, Ordering::Release);
        *self.raw_cancel.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *self
            .raw_interrupted
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
    }
}

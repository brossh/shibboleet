//! What agents do, step by step, for the person at the window.
//!
//! The list lives in memory. The person can save it to a file, or turn on the
//! work journal, which keeps a shorter record on disk.

use super::*;
use std::fmt::Write as _;

const KEEP: usize = 1000;
/// Longest text kept for one step (command output, a difference, a note).
const DETAIL_LIMIT: usize = 32 * 1024;
/// Original contents kept for Undo, over all steps together.
const UNDO_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    Command,
    Terminal,
    Look,
    Files,
    Transfer,
    Tunnel,
    Login,
    Message,
}

impl ActivityKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Command => "Command",
            Self::Terminal => "Terminal",
            Self::Look => "Reading",
            Self::Files => "Files",
            Self::Transfer => "Transfer",
            Self::Tunnel => "Tunnel",
            Self::Login => "Connection",
            Self::Message => "Message",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityState {
    Running,
    Waiting,
    Done,
    Failed,
    Rejected,
    Cancelled,
}

impl ActivityState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Waiting => "Needs your decision",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Rejected => "Rejected",
            Self::Cancelled => "Stopped",
        }
    }

    pub fn open(self) -> bool {
        matches!(self, Self::Running | Self::Waiting)
    }
}

/// How to take back a change an agent made to files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undo {
    /// Put the old contents back, or remove the file if it was new.
    Contents { path: String, before: Option<Vec<u8>>, after_sha256: String },
    MoveBack { from: String, to: String },
    Mode { path: String, before: u32, after: u32 },
}

impl Undo {
    fn weight(&self) -> usize {
        match self {
            Self::Contents { before: Some(bytes), .. } => bytes.len(),
            _ => 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Activity {
    pub id: u64,
    pub time: chrono::DateTime<chrono::Local>,
    started: Instant,
    pub took: Option<Duration>,
    pub agent: String,
    pub session_id: Option<u64>,
    /// user@host of the session, or empty.
    pub host: String,
    pub kind: ActivityKind,
    pub text: String,
    /// Why the agent did it, in its own words.
    pub reason: String,
    pub detail: String,
    pub state: ActivityState,
    /// It waited for the person, who let it run.
    pub allowed: bool,
    /// How a command ended.
    pub exit: Option<i32>,
    /// The same step was repeated this many times in a row.
    pub times: u32,
    pub action_id: Option<String>,
    /// The change can be taken back.
    pub undo: Option<Arc<Undo>>,
}

impl Activity {
    pub fn elapsed(&self) -> Duration {
        self.took.unwrap_or_else(|| self.started.elapsed())
    }
}

/// A step to add to the list.
pub(super) struct Step {
    pub agent: String,
    pub session: Option<(u64, String)>,
    pub kind: ActivityKind,
    pub text: String,
    pub reason: String,
    pub detail: String,
    pub state: ActivityState,
    pub action_id: Option<String>,
}

#[derive(Default)]
pub(super) struct ActivityLog {
    steps: VecDeque<Activity>,
    next: u64,
    /// Changes whenever the list does, so the window redraws only then.
    pub revision: u64,
    /// Keeps a record on disk if the person wants one.
    pub journal: Option<super::journal::Journal>,
    pub journal_error: Option<String>,
    pub full_log: Option<Arc<super::full_log::FullLog>>,
}

fn clip(mut text: String) -> String {
    if text.len() > DETAIL_LIMIT {
        let mut cut = DETAIL_LIMIT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n… (cut off)");
    }
    text
}

impl ActivityLog {
    pub fn add(&mut self, step: Step) -> u64 {
        self.revision += 1;
        let quiet = matches!(step.kind, ActivityKind::Look) && step.action_id.is_none();
        if let Some(last) = self.steps.back_mut().filter(|last| {
            quiet && last.kind == step.kind && last.text == step.text && last.agent == step.agent
                && last.session_id == step.session.as_ref().map(|s| s.0) && last.state == step.state
        }) {
            last.times += 1;
            last.time = chrono::Local::now();
            return last.id;
        }
        self.next += 1;
        let (session_id, host) = step.session.map_or((None, String::new()), |(id, host)| (Some(id), host));
        self.steps.push_back(Activity {
            id: self.next,
            time: chrono::Local::now(),
            started: Instant::now(),
            took: (!step.state.open()).then_some(Duration::ZERO),
            agent: step.agent,
            session_id,
            host,
            kind: step.kind,
            text: clip(step.text),
            reason: step.reason,
            detail: clip(step.detail),
            state: step.state,
            allowed: false,
            exit: None,
            times: 1,
            action_id: step.action_id,
            undo: None,
        });
        while self.steps.len() > KEEP {
            // Steps still waiting or running stay visible.
            let Some(old) = self.steps.iter().position(|s| !s.state.open()) else { break };
            self.steps.remove(old);
        }
        self.record(self.steps.len() - 1);
        self.next
    }

    fn record(&mut self, at: usize) {
        if let (Some(log), Some(s)) = (&self.full_log, self.steps.get(at)) {
            // A failure shows with the next request, which is then refused.
            let _ = log.write("step", serde_json::json!({
                "request": super::full_log::request(), "step": s.id, "agent": s.agent, "session": s.session_id, "server": s.host, "kind": s.kind.label(), "text": s.text,
                "reason": s.reason, "detail": s.detail, "state": s.state.label(), "person_allowed": s.allowed, "exit": s.exit, "action_id": s.action_id, "took_ms": s.took.map(|t| t.as_millis() as u64),
            }));
        }
        let (Some(journal), Some(step)) = (&self.journal, self.steps.get(at)) else { return };
        self.journal_error = journal.record(step).err();
    }

    fn change(&mut self, find: impl Fn(&Activity) -> bool, change: impl FnOnce(&mut Activity)) {
        if let Some(at) = self.steps.iter().rposition(find) {
            let before = (self.steps[at].state, self.steps[at].text.len());
            change(&mut self.steps[at]);
            self.revision += 1;
            if before != (self.steps[at].state, self.steps[at].text.len()) { self.record(at); }
        }
    }

    pub fn set(&mut self, id: u64, state: ActivityState, detail: Option<String>) {
        self.change(|s| s.id == id, |s| s.settle(state, detail));
    }

    pub fn set_action(&mut self, action_id: &str, state: ActivityState, detail: Option<String>) {
        self.change(|s| s.action_id.as_deref() == Some(action_id), |s| s.settle(state, detail));
    }

    pub fn set_undo(&mut self, action_id: &str, undo: Undo) {
        self.change(|s| s.action_id.as_deref() == Some(action_id), |s| s.undo = Some(Arc::new(undo)));
        let mut total = 0;
        for step in self.steps.iter_mut().rev() {
            total += step.undo.as_ref().map_or(0, |undo| undo.weight());
            if total > UNDO_LIMIT {
                step.undo = None;
            }
        }
    }

    pub fn clear_undo(&mut self, id: u64) {
        self.change(|s| s.id == id, |s| {
            s.undo = None;
            s.text.push_str(" (undone)");
        });
    }

    pub fn get(&self, id: u64) -> Option<&Activity> {
        self.steps.iter().find(|s| s.id == id)
    }

    pub fn steps(&self) -> impl DoubleEndedIterator<Item = &Activity> {
        self.steps.iter()
    }

    /// Forget finished steps.
    pub fn clear(&mut self) {
        self.steps.retain(|s| s.state.open());
        self.revision += 1;
    }

    pub fn report(&self) -> String {
        let mut out = String::from("What agents did in Shibboleet\n");
        for s in &self.steps {
            let _ = write!(out, "\n{}  {}  {}", s.time.format("%Y-%m-%d %H:%M:%S"), s.state.label(), s.kind.label());
            if !s.host.is_empty() {
                let _ = write!(out, "  {}", s.host);
            }
            let _ = writeln!(out, "  [{}]{}", s.agent, if s.allowed { "  allowed by the administrator" } else { "" });
            let mut block = |name: &str, text: &str| {
                if !text.trim().is_empty() {
                    let _ = writeln!(out, "    {name}{}", command_risk::display_safe(text).trim_end().replace('\n', "\n    "));
                }
            };
            block("", &s.text);
            block("Reason: ", &s.reason);
            block("", &s.detail);
            if s.times > 1 {
                let _ = writeln!(out, "    Repeated {} times", s.times);
            }
        }
        out
    }
}

impl Activity {
    fn settle(&mut self, state: ActivityState, detail: Option<String>) {
        if self.state == ActivityState::Waiting && state == ActivityState::Running {
            // Time spent waiting for a person is not running time.
            self.started = Instant::now();
            self.allowed = true;
        }
        self.state = state;
        self.took = (!state.open()).then(|| self.started.elapsed());
        if let Some(detail) = detail {
            if self.kind == ActivityKind::Command {
                self.exit = detail.lines().last().and_then(|line| line.strip_prefix("[exit status ")?.strip_suffix(']')?.parse().ok());
            }
            self.detail = clip(detail);
        }
    }
}

impl Core {
    pub(super) fn add_step(&self, step: Step) -> u64 {
        let session = step.session.as_ref().map(|s| s.0);
        let origin = step.agent.clone();
        let id = lock(&self.agent_activity).add(step);
        if let Some(session_id) = session {
            self.notify(UiEvent::AgentActivity { session_id, origin });
        }
        self.repaint();
        id
    }

    pub(crate) fn repaint(&self) {
        if let Some(ctx) = lock(&self.ctx).as_ref() {
            ctx.request_repaint();
        }
    }

    pub fn agent_activity(&self) -> Vec<Activity> {
        lock(&self.agent_activity).steps().cloned().collect()
    }

    pub fn agent_activity_revision(&self) -> u64 {
        lock(&self.agent_activity).revision
    }

    /// The step in progress, or the most recent message, for the status bar.
    pub fn agent_now(&self) -> Option<Activity> {
        let log = lock(&self.agent_activity);
        let now = log.steps().rev().find(|s| s.state == ActivityState::Running).cloned();
        now
    }

    pub fn journal_dir(&self) -> std::path::PathBuf {
        self.paths.data_dir.join("agent-journal")
    }

    /// Start or stop keeping the work journal; what is there stays.
    pub(super) fn keep_journal(&self, on: bool) {
        let mut log = lock(&self.agent_activity);
        if on != log.journal.is_some() {
            log.journal = on.then(|| super::journal::Journal::new(self.journal_dir()));
            log.journal_error = None;
        }
    }

    /// Whether the journal is kept, and why the last line could not be written.
    pub fn journal_state(&self) -> (bool, Option<String>) {
        let log = lock(&self.agent_activity);
        (log.journal.is_some(), log.journal_error.clone())
    }

    pub fn journal_note(&self, text: &str) -> Result<(), String> {
        lock(&self.agent_activity).journal.as_ref().ok_or("the work journal is off")?.note(text)
    }

    pub fn clear_agent_activity(&self) {
        lock(&self.agent_activity).clear();
    }

    pub fn agent_activity_report(&self) -> String {
        lock(&self.agent_activity).report()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(kind: ActivityKind, text: &str, state: ActivityState, action: Option<&str>) -> Step {
        Step {
            agent: "mcp:test".into(), session: Some((1, "root@host".into())), kind, text: text.into(),
            reason: String::new(), detail: String::new(), state, action_id: action.map(Into::into),
        }
    }

    #[test]
    fn repeated_reading_is_one_line_and_commands_are_not_merged() {
        let mut log = ActivityLog::default();
        for _ in 0..3 {
            log.add(step(ActivityKind::Look, "Look at the terminal", ActivityState::Done, None));
        }
        log.add(step(ActivityKind::Command, "ls", ActivityState::Done, Some("a")));
        log.add(step(ActivityKind::Command, "ls", ActivityState::Done, Some("b")));
        let steps: Vec<_> = log.steps().map(|s| (s.text.as_str(), s.times)).collect();
        assert_eq!(steps, [("Look at the terminal", 3), ("ls", 1), ("ls", 1)]);
    }

    #[test]
    fn open_steps_survive_the_limit_and_clearing() {
        let mut log = ActivityLog::default();
        log.add(step(ActivityKind::Files, "Delete /srv/a", ActivityState::Waiting, Some("a")));
        for n in 0..KEEP + 10 {
            log.add(step(ActivityKind::Command, &n.to_string(), ActivityState::Done, None));
        }
        assert_eq!(log.steps().count(), KEEP);
        assert_eq!(log.steps().next().unwrap().text, "Delete /srv/a");
        log.clear();
        assert_eq!(log.steps().count(), 1);
        log.set_action("a", ActivityState::Done, Some("deleted".into()));
        assert_eq!(log.steps().next().unwrap().detail, "deleted");
        assert!(log.steps().next().unwrap().took.is_some());
    }

    #[test]
    fn oldest_undo_copies_are_dropped_first() {
        let mut log = ActivityLog::default();
        for id in ["a", "b", "c"] {
            log.add(step(ActivityKind::Files, id, ActivityState::Done, Some(id)));
            log.set_undo(id, Undo::Contents { path: id.into(), before: Some(vec![0; UNDO_LIMIT / 2]), after_sha256: String::new() });
        }
        let kept: Vec<_> = log.steps().map(|s| s.undo.is_some()).collect();
        assert_eq!(kept, [false, true, true]);
    }

    #[test]
    fn the_saved_report_shows_invisible_characters() {
        let mut log = ActivityLog::default();
        log.add(step(ActivityKind::Command, "echo \u{202e}hidden", ActivityState::Done, None));
        let report = log.report();
        assert!(report.contains("\\u{202e}") && report.contains("root@host") && report.contains("mcp:test"), "{report}");
    }
}

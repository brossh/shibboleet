//! Everything agents asked to run or change: waiting, running and finished.

use brossh_control::agent::ActionPreview;
use brossh_control::api::AgentAction;
use std::collections::BTreeMap;

/// Finished actions kept for get_action and the history window.
const KEEP_FINISHED: usize = 400;
/// Actions that may wait for a decision at the same time.
const MAX_OPEN: usize = 256;
/// One assistant cannot take all the places.
const MAX_EACH: usize = 64;
/// Results kept in memory, over all finished actions together.
const RESULT_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub session_id: u64,
    pub profile: String,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub terminal_id: Option<String>,
}

/// What a decision is made about, apart from the action itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Basis {
    /// Fingerprint of the files the preview was made from.
    Files(String),
    Command(super::agent_requests::Basis),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub target: Target,
    pub action: AgentAction,
    /// The action in a few words.
    pub summary: String,
    pub reason: String,
    pub rollback: Option<String>,
    pub agent: String,
    /// The assistant whose own token asked for it.
    pub assistant: Option<String>,
    /// What the person is shown before deciding.
    pub preview: Option<ActionPreview>,
    pub basis: Option<Basis>,
    /// The folder the person could open for changes like this one.
    pub folder: Option<String>,
    /// The program, or the script with this content, the person could allow.
    pub program: Option<String>,
    /// The folder in which a command would run.
    pub place: Option<String>,
    pub timeout_secs: Option<u64>,
    /// The person was asked; otherwise the check alone let it through.
    pub asked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Pending,
    Running,
    Rejected(String),
    Completed(String),
    Failed(String),
    /// Stopped or withdrawn; the text says by whom.
    Cancelled(String),
}

impl Status {
    pub fn open(&self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub proposal: Proposal,
    pub status: Status,
    /// RFC 3339 time of the human's decision (approve or reject).
    pub decided_at: Option<String>,
}

impl Entry {
    pub fn pending(proposal: Proposal) -> Self {
        Self { proposal, status: Status::Pending, decided_at: None }
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[derive(Default)]
pub struct ApprovalQueue {
    entries: BTreeMap<String, Entry>,
    order: Vec<String>,
}

impl ApprovalQueue {
    /// Whether another action may be added now.
    pub fn check_room(&self, assistant: Option<&str>) -> Result<(), &'static str> {
        let mine = self.entries.values().filter(|e| e.status.open() && e.proposal.assistant.as_deref() == assistant).count();
        if assistant.is_some() && mine >= MAX_EACH || self.entries.values().filter(|entry| entry.status.open()).count() >= MAX_OPEN {
            return Err("too many agent actions are waiting for a decision; wait until the administrator has handled some of them");
        }
        Ok(())
    }

    pub fn propose(&mut self, id: String, proposal: Proposal) -> Result<(), &'static str> {
        self.add(id, Entry::pending(proposal))
    }

    /// Record an action that runs without asking.
    pub fn start(&mut self, id: String, proposal: Proposal) -> Result<(), &'static str> {
        self.add(id, Entry { proposal, status: Status::Running, decided_at: None })
    }

    fn add(&mut self, id: String, entry: Entry) -> Result<(), &'static str> {
        if self.entries.contains_key(&id) {
            return Err("duplicate action ID");
        }
        self.check_room(entry.proposal.assistant.as_deref())?;
        self.order.push(id.clone());
        self.entries.insert(id, entry);
        let mut surplus = self.entries.values().filter(|entry| !entry.status.open()).count().saturating_sub(KEEP_FINISHED);
        let weight = |entry: &Entry| match &entry.status { Status::Completed(text) | Status::Failed(text) => text.len(), _ => 0 };
        let mut heavy = self.entries.values().map(weight).sum::<usize>().saturating_sub(RESULT_LIMIT);
        let entries = &mut self.entries;
        self.order.retain(|id| {
            if surplus + heavy > 0 && entries.get(id).is_some_and(|entry| !entry.status.open()) {
                surplus = surplus.saturating_sub(1);
                heavy = heavy.saturating_sub(entries.get(id).map_or(0, weight));
                entries.remove(id);
                return false;
            }
            true
        });
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.entries.get(id)
    }

    pub fn entries(&self) -> impl DoubleEndedIterator<Item = (&str, &Entry)> {
        self.order.iter().filter_map(|id| self.entries.get(id).map(|entry| (id.as_str(), entry)))
    }

    pub fn claim(&mut self, id: &str, target: &Target, paused: bool) -> Result<Proposal, &'static str> {
        let entry = self.entries.get_mut(id).ok_or("action not found")?;
        if entry.status != Status::Pending { return Err("action is no longer pending"); }
        if paused { return Err("agent actions are paused"); }
        if &entry.proposal.target != target { return Err("action target changed"); }
        entry.status = Status::Running;
        entry.decided_at = Some(now());
        Ok(entry.proposal.clone())
    }

    pub fn reject(&mut self, id: &str, reason: String) -> Result<(), &'static str> {
        let entry = self.entries.get_mut(id).ok_or("action not found")?;
        if entry.status != Status::Pending { return Err("action is no longer pending"); }
        entry.status = Status::Rejected(reason);
        entry.decided_at = Some(now());
        Ok(())
    }

    /// The agent takes back something nobody has decided yet.
    pub fn withdraw(&mut self, id: &str) -> Result<(), &'static str> {
        let entry = self.entries.get_mut(id).ok_or("action not found")?;
        if entry.status != Status::Pending { return Err("action is no longer pending"); }
        entry.status = Status::Cancelled("withdrawn by the agent before a decision; it was not run".into());
        Ok(())
    }

    pub fn finish(&mut self, id: &str, outcome: Status) -> Result<(), &'static str> {
        let entry = self.entries.get_mut(id).ok_or("action not found")?;
        if entry.status != Status::Running { return Err("action is not running"); }
        entry.status = outcome;
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn target() -> Target {
        Target { session_id: 17, profile: "production".into(), host: "host.example".into(), user: "root".into(), port: 22, terminal_id: None }
    }

    pub fn proposal() -> Proposal {
        Proposal {
            target: target(),
            action: AgentAction::Command { command: "id".into() },
            summary: "Run: id".into(),
            reason: "inspect".into(),
            rollback: None,
            agent: "mcp:test".into(),
            assistant: None,
            preview: None,
            basis: None,
            folder: None, program: None, place: None, asked: true,
            timeout_secs: None,
        }
    }

    #[test]
    fn decision_is_bound_to_the_exact_target_and_can_only_be_claimed_once() {
        let mut queue = ApprovalQueue::default();
        let id = "action-1";
        queue.propose(id.into(), proposal()).unwrap();
        let mut changed = target();
        changed.session_id += 1;
        assert!(queue.claim(id, &changed, false).is_err());
        assert!(queue.claim(id, &target(), true).is_err());
        assert_eq!(queue.claim(id, &target(), false).unwrap(), proposal());
        assert!(queue.claim(id, &target(), false).is_err());
        assert!(queue.withdraw(id).is_err(), "a running action is stopped, not withdrawn");
        assert!(queue.finish(id, Status::Completed("done".into())).is_ok());
        assert!(queue.finish(id, Status::Completed("again".into())).is_err());
    }

    #[test]
    fn rejection_is_terminal_and_retains_the_reason() {
        let mut queue = ApprovalQueue::default();
        let id = "action-1";
        queue.propose(id.into(), proposal()).unwrap();
        queue.reject(id, "not now".into()).unwrap();
        assert_eq!(queue.get(id).unwrap().status, Status::Rejected("not now".into()));
        assert!(queue.claim(id, &target(), false).is_err());
        assert!(queue.reject(id, "again".into()).is_err());
        assert!(queue.withdraw(id).is_err());
    }

    #[test]
    fn a_withdrawn_action_can_no_longer_be_approved() {
        let mut queue = ApprovalQueue::default();
        queue.propose("a".into(), proposal()).unwrap();
        queue.withdraw("a").unwrap();
        assert!(queue.claim("a", &target(), false).is_err());
        assert!(!queue.get("a").unwrap().status.open());
    }

    #[test]
    fn changing_the_terminal_invalidates_the_proposed_target() {
        let mut queue = ApprovalQueue::default();
        let mut p = proposal();
        p.target.terminal_id = Some("terminal-one".into());
        queue.propose("action-1".into(), p.clone()).unwrap();
        let mut changed = p.target;
        changed.terminal_id = Some("terminal-two".into());
        assert!(queue.claim("action-1", &changed, false).is_err());
    }

    #[test]
    fn proposals_are_shown_in_arrival_order() {
        let mut queue = ApprovalQueue::default();
        queue.propose("z-first".into(), proposal()).unwrap();
        queue.propose("a-second".into(), proposal()).unwrap();
        assert_eq!(queue.entries().map(|(id, _)| id).collect::<Vec<_>>(), ["z-first", "a-second"]);
    }

    #[test]
    fn old_finished_actions_make_room_and_waiting_ones_are_never_dropped() {
        let mut queue = ApprovalQueue::default();
        queue.propose("waiting".into(), proposal()).unwrap();
        for n in 0..KEEP_FINISHED + 50 {
            let id = format!("run-{n}");
            queue.start(id.clone(), proposal()).unwrap();
            queue.finish(&id, Status::Completed(String::new())).unwrap();
        }
        assert!(queue.get("waiting").is_some());
        assert!(queue.get("run-0").is_none());
        assert!(queue.entries().count() <= KEEP_FINISHED + 2);
        for n in 1..MAX_OPEN {
            queue.propose(format!("open-{n}"), proposal()).unwrap();
        }
        assert!(queue.propose("one-too-many".into(), proposal()).is_err());
    }
}

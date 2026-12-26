use super::activity::{ActivityKind, ActivityState, Step, Undo};
use super::{agent_files, approvals, api, lock, redact, Core, LiveSession, Ordering};
use api::AgentAction;
use brossh_control::agent::{ActionPreview, ActionResult, ActionState, FileOp, TunnelOp, MAX_WAIT_SECONDS};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How long an approved command may run unless the agent asked for another limit.
pub(super) const DEFAULT_TIMEOUT: u64 = 600;

/// An action on its way into the queue.
pub(super) struct NewAction {
    pub session_id: u64,
    pub action: AgentAction,
    pub summary: String,
    pub reason: String,
    pub rollback: Option<String>,
    pub preview: Option<ActionPreview>,
    pub basis: Option<approvals::Basis>,
    pub folder: Option<String>,
    pub program: Option<String>,
    pub place: Option<String>,
    pub timeout_secs: Option<u64>,
}

impl NewAction {
    pub fn new(session_id: u64, action: AgentAction, reason: String) -> Self {
        let summary = summary_of(&action);
        Self { session_id, action, summary, reason, rollback: None, preview: None, basis: None, folder: None, program: None, place: None, timeout_secs: None }
    }
}

fn summary_of(action: &AgentAction) -> String {
    let short = |text: &str| {
        let line = text.trim().lines().next().unwrap_or_default();
        let mut out: String = line.chars().filter(|c| !c.is_control()).take(120).collect();
        if out.len() < text.trim().len() { out.push('\u{2026}'); }
        out
    };
    match action {
        AgentAction::Command { command } => short(command),
        AgentAction::TerminalInput { text } => format!("Type into the terminal: {}", short(text)),
        AgentAction::CreateFile { path } => format!("Create the empty file {path}"),
        AgentAction::CreateDirectory { path } => format!("Create folder {path}"),
        AgentAction::RemoveFile { path } => format!("Delete {path}"),
        AgentAction::RemoveDirectory { path } => format!("Delete the empty folder {path}"),
        AgentAction::Rename { from, to } => format!("Move {from} to {to}"),
        AgentAction::Files { .. } => "Change files".into(),
        AgentAction::Tunnel { tunnel: TunnelOp::Open { direction, bind_address, bind_port, target } } => match target {
            Some(target) => format!("Open a {direction} tunnel: {bind_address}:{bind_port} to {target}"),
            None => format!("Open a {direction} tunnel on {bind_address}:{bind_port}"),
        },
        AgentAction::Tunnel { tunnel: TunnelOp::Close { tunnel_id } } => format!("Close the tunnel {tunnel_id}"),
    }
}

pub(super) fn activity_kind(action: &AgentAction) -> ActivityKind {
    match action {
        AgentAction::Command { .. } => ActivityKind::Command,
        AgentAction::TerminalInput { .. } => ActivityKind::Terminal,
        AgentAction::Files { file: FileOp::Download { .. } | FileOp::Upload { .. } | FileOp::Sync { .. } } => ActivityKind::Transfer,
        AgentAction::Tunnel { .. } => ActivityKind::Tunnel,
        _ => ActivityKind::Files,
    }
}

/// The assistant whose own token the current request came with.
fn sender() -> Option<String> {
    brossh_control::events::request_identity().and_then(|who| who.assistant)
}

fn exit_summary(result: &str) -> Option<String> {
    let output: api::CommandOutput = serde_json::from_str(result).ok()?;
    Some(match (output.exit_status, output.exit_signal) {
        (Some(code), _) => format!("exit status {code}"),
        (None, Some(signal)) => format!("terminated by signal {signal}"),
        (None, None) => "no exit status reported".into(),
    })
}

/// The sentence an agent reads to learn what happened to its proposal.
pub(crate) fn status_message(status: &approvals::Status, action: &AgentAction) -> String {
    match status {
        approvals::Status::Pending => "Still waiting for the human decision in the Shibboleet GUI. It has NOT run. Do not resend or rephrase it; call get_action again (with wait_seconds) to wait.".into(),
        approvals::Status::Running => "Approved by the administrator; it is running now. Call get_action again to get the output.".into(),
        approvals::Status::Rejected(reason) if reason.trim().is_empty() => "The administrator REJECTED this action (no reason given). It was not run. Do not retry it or achieve the same effect another way; explain to the human and ask how to proceed.".into(),
        approvals::Status::Rejected(reason) => format!("The administrator REJECTED this action: \u{ab}{}\u{bb}. It was not run. Do not retry it or achieve the same effect another way; explain to the human and ask how to proceed.", reason.trim()),
        approvals::Status::Completed(result) => match action {
            AgentAction::Command { .. } => match exit_summary(result) {
                Some(summary) => format!("Approved by the administrator and executed once; {summary}. The output is in result."),
                None => "Approved by the administrator and executed once. The output is in result.".into(),
            },
            AgentAction::TerminalInput { .. } => "Approved by the administrator and the input was written to the terminal once; read session_log for the output.".into(),
            _ => format!("Approved by the administrator and executed once. {result}"),
        },
        approvals::Status::Cancelled(why) => format!("Stopped: {why}."),
        approvals::Status::Failed(error) => format!("Approved by the administrator, but execution failed: {error}. It may have partly run; check the state before trying anything again."),
    }
}

fn info(id: &str, entry: &approvals::Entry) -> api::AgentActionInfo {
    let proposal = &entry.proposal;
    let (status, result, rejection_reason) = match &entry.status {
        approvals::Status::Pending => ("pending_approval", None, None),
        approvals::Status::Running => ("running", None, None),
        approvals::Status::Rejected(reason) => ("rejected", None, Some(reason.clone()).filter(|r| !r.trim().is_empty())),
        approvals::Status::Completed(result) => ("completed", Some(result.clone()), None),
        approvals::Status::Failed(error) => ("failed", Some(error.clone()), None),
        approvals::Status::Cancelled(why) => ("cancelled", Some(why.clone()), None),
    };
    let decided = entry.decided_at.is_some();
    api::AgentActionInfo {
        action_id: id.into(), session_id: proposal.target.session_id,
        profile: proposal.target.profile.clone(), host: proposal.target.host.clone(),
        user: proposal.target.user.clone(), port: proposal.target.port, terminal_id: proposal.target.terminal_id.clone(),
        action: proposal.action.clone(), reason: proposal.reason.clone(),
        rollback: proposal.rollback.clone(), agent: proposal.agent.clone(),
        status: status.into(), result,
        decided_by: decided.then(|| "human (GUI)".to_owned()),
        decided_at: entry.decided_at.clone(),
        rejection_reason,
        message: status_message(&entry.status, &proposal.action),
        folder: proposal.place.clone(), summary: proposal.summary.clone(), preview: proposal.preview.clone(), timeout_seconds: proposal.timeout_secs,
    }
}

/// The same facts in the words an agent acts on.
pub(super) fn action_result(id: &str, entry: &approvals::Entry) -> ActionResult {
    use approvals::Status;
    let asked = entry.decided_at.is_some();
    let mut out = ActionResult::completed(entry.proposal.summary.clone(), "");
    out.action_id = Some(id.to_owned());
    match &entry.status {
        Status::Pending => {
            out.status = ActionState::PendingApproval;
            out.message = "Waiting for the administrator to decide in the Shibboleet window. Nothing has been done yet. Do not resend or rephrase it; call get_action with this action_id and wait_seconds, or go on with other work.".into();
        }
        Status::Running => {
            out.status = ActionState::Running;
            out.message = "Still running. Call get_action with this action_id and wait_seconds for the result, read_terminal to see output so far, or cancel_action to stop it.".into();
        }
        Status::Rejected(reason) => {
            out.status = ActionState::Rejected;
            out.rejection_reason = Some(reason.trim().to_owned()).filter(|r| !r.is_empty());
            out.message = "The administrator said no. Nothing was done. Do not retry it or reach the same effect another way; follow the reason if there is one, or ask how to proceed.".into();
        }
        Status::Cancelled(why) => {
            out.status = ActionState::Cancelled;
            out.message = format!("Stopped: {why}.");
        }
        Status::Failed(error) => {
            out.status = ActionState::Failed;
            out.message = format!("{error}. Check the current state before trying again.");
        }
        Status::Completed(result) => {
            let command = matches!(entry.proposal.action, AgentAction::Command { .. });
            match serde_json::from_str::<api::CommandOutput>(result).ok().filter(|_| command) {
                Some(output) => {
                    out.message = exit_summary(result).unwrap_or_default();
                    out.exit_code = output.exit_status;
                    out.output_truncated = output.truncated;
                    out.output = Some(if output.stderr.is_empty() { output.stdout } else { format!("{}{}", output.stdout, output.stderr) });
                }
                None => out.message = result.clone(),
            }
            if asked { out.message = format!("Approved by the administrator. {}", out.message); }
        }
    }
    out
}

fn validate_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.contains('\0')
}

fn valid_action(action: &api::AgentAction) -> bool {
    match action {
        api::AgentAction::Command { command } => validate_text(command, 32 * 1024),
        api::AgentAction::CreateFile { path } | api::AgentAction::CreateDirectory { path }
        | api::AgentAction::RemoveFile { path } | api::AgentAction::RemoveDirectory { path } => validate_text(path, 4096),
        api::AgentAction::Rename { from, to } => validate_text(from, 4096) && validate_text(to, 4096),
        api::AgentAction::TerminalInput { text } => !text.is_empty() && text.len() <= 32 * 1024 && !text.contains('\0'),
        // Checked while they were prepared.
        api::AgentAction::Files { .. } | api::AgentAction::Tunnel { .. } => true,
    }
}

impl Core {
    fn journal_agent_action(&self, event: &str, info: &api::AgentActionInfo) -> Result<(), String> {
        self.trace(event, || serde_json::json!({"action_id": info.action_id, "session": info.session_id, "why": info.reason, "decided_by": info.decided_by, "rejection_reason": info.rejection_reason, "action": serde_json::to_value(&info.action).unwrap_or_default()}));
        std::fs::create_dir_all(&self.paths.data_dir).map_err(|e| format!("approval journal directory: {e}"))?;
        let path = self.paths.data_dir.join("agent-decisions.jsonl");
        // Owner-only regular file, never through a symbolic link.
        let mut file = platform::fs::open_private_nofollow(std::fs::OpenOptions::new().create(true).append(true), &path)
            .map_err(|e| format!("approval journal: {e}"))?;
        let line = serde_json::json!({"time": chrono::Utc::now().to_rfc3339(), "event": event, "rejection_reason": info.rejection_reason.as_deref().map(redact::text), "decided_by": info.decided_by, "action": for_log(info)});
        writeln!(file, "{line}").and_then(|_| file.sync_data())
            .and_then(|_| platform::fs::sync_dir(&self.paths.data_dir))
            .map_err(|e| format!("approval journal: {e}"))
    }

    /// The same for a request that is not judged elsewhere. A decision about a command
    /// also belongs to the folder it was made for.
    pub(super) async fn propose_checked(&self, session_id: u64, action: api::AgentAction, mut reason: String, rollback: Option<String>) -> Result<api::AgentActionInfo, String> {
        let mut place = None;
        let basis = match (&action, self.session(session_id)) {
            (AgentAction::Command { command }, Some(live)) => {
                self.know_the_place(&live).await;
                place = self.folder_of_agent(&live);
                let judged = self.agent_verdict(&live, command).await;
                reason = super::agent_requests::question(&reason, self.sudo_warning(&live, command, judged.scripts));
                Some(approvals::Basis::Command(judged.basis))
            }
            (AgentAction::Files { .. } | AgentAction::Tunnel { .. }, _) => return Err("this action needs a prepared request".into()),
            _ => None,
        };
        let id = self.add_agent_action(NewAction { rollback, basis, place, ..NewAction::new(session_id, action, reason) }, true)?;
        self.agent_action(&id)
    }

    pub(super) fn propose_agent_action(&self, session_id: u64, action: api::AgentAction, reason: String, rollback: Option<String>) -> Result<api::AgentActionInfo, String> {
        if matches!(action, AgentAction::Files { .. } | AgentAction::Tunnel { .. }) {
            return Err("this action needs a prepared request".into());
        }
        let id = self.add_agent_action(NewAction { rollback, ..NewAction::new(session_id, action, reason) }, true)?;
        self.agent_action(&id)
    }

    /// Put an action into the queue: to wait for the person (`ask`), or as one that runs now.
    pub(super) fn add_agent_action(&self, new: NewAction, ask: bool) -> Result<String, String> {
        if ask && !self.interactive.load(Ordering::Acquire) { return Err("action approval requires the GUI".into()); }
        if ask && !self.is_unlocked() { return Err("the vault is locked; unlock it in the Shibboleet window".into()); }
        self.agent_epoch()?;
        if !valid_action(&new.action) || new.reason.len() > 4096 || new.reason.contains('\0') || ask && new.reason.trim().is_empty()
            || new.rollback.as_ref().is_some_and(|text| !validate_text(text, 4096)) {
            return Err("invalid action, reason, or rollback".into());
        }
        let live = self.session(new.session_id).filter(|live| !live.closing.load(Ordering::Acquire) && !live.session.is_closed())
            .ok_or("action requires an existing live session")?;
        let in_terminal = matches!(&new.action, AgentAction::Command { .. } | AgentAction::TerminalInput { .. });
        let terminal_id = if in_terminal && self.interactive.load(Ordering::Acquire) {
            Some(self.existing_agent_terminal(new.session_id).ok_or("open a terminal in the GUI before proposing a command")?.id)
        } else { None };
        let mut bytes = [0u8; 16];
        platform::random(&mut bytes)
            .map_err(|e| format!("cannot generate action ID: {e}"))?;
        let id = hex::encode(bytes);
        let options = live.session.options();
        let proposal = approvals::Proposal {
            target: approvals::Target { session_id: live.id, profile: live.profile.name.clone(), host: options.host.clone(), user: options.user.clone(), port: options.port, terminal_id },
            action: new.action, summary: new.summary, reason: new.reason, rollback: new.rollback, agent: self.agent_label(),
            assistant: sender(),
            preview: new.preview, basis: new.basis, folder: new.folder, program: new.program, place: new.place, timeout_secs: new.timeout_secs, asked: ask,
        };
        let step = Step {
            agent: proposal.agent.clone(),
            session: Some((live.id, live.place())),
            kind: activity_kind(&proposal.action),
            // The whole command, not only its first line.
            text: match &proposal.action { AgentAction::Command { command } => command.clone(), _ => proposal.summary.clone() },
            reason: proposal.reason.clone(),
            detail: proposal.preview.as_ref().and_then(|p| p.diff.clone().or_else(|| (!p.items.is_empty()).then(|| p.items.join("\n")))).unwrap_or_default(),
            state: if ask { ActivityState::Waiting } else { ActivityState::Running },
            action_id: Some(id.clone()),
        };
        if ask && self.app_settings().agent_refuse_unattended {
            let why = proposal.reason.clone();
            self.trace("refused_unattended", || serde_json::json!({"session": live.id, "why": why, "action": serde_json::to_value(&proposal.action).unwrap_or_default()}));
            self.add_step(Step { state: ActivityState::Rejected, detail: "Refused: nobody was at the computer to decide.".into(), action_id: None, ..step });
            return Err(format!("it was not run. It needs a decision ({why}), and nobody is at the computer who could take it. Do not try to reach the same effect another way"));
        }
        {
            let mut queue = lock(&self.agent_approvals);
            queue.check_room(proposal.assistant.as_deref())?;
            if ask {
                self.journal_agent_action("proposed", &info(&id, &approvals::Entry::pending(proposal.clone())))?;
                queue.propose(id.clone(), proposal).map_err(str::to_string)?;
            } else {
                queue.start(id.clone(), proposal).map_err(str::to_string)?;
            }
        }
        self.add_step(step);
        Ok(id)
    }

    pub(super) fn action_state(&self, action_id: &str) -> Result<ActionResult, String> {
        // Actions of another assistant, or on a server that is closed to this one, do not exist for it.
        let session = lock(&self.agent_approvals).get(action_id).filter(|e| e.proposal.assistant == sender()).map(|e| e.proposal.target.session_id);
        let visible = session.is_some_and(|id| self.session(id).is_none() || self.sees_session(id));
        lock(&self.agent_approvals).get(action_id).filter(|_| visible).map(|entry| action_result(action_id, entry))
            .ok_or_else(|| "there is no such action; actions are forgotten when Shibboleet restarts".into())
    }

    /// Wait until the action has moved on from `Running` or from waiting for the person.
    pub(super) async fn wait_action(&self, action_id: &str, wait: Duration) -> Result<ActionResult, String> {
        let until = tokio::time::Instant::now() + wait.min(Duration::from_secs(MAX_WAIT_SECONDS));
        loop {
            let changed = self.agent_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let state = self.action_state(action_id)?;
            if !matches!(state.status, ActionState::PendingApproval | ActionState::Running) {
                return Ok(state);
            }
            if tokio::time::timeout_at(until, changed).await.is_err() {
                return self.action_state(action_id);
            }
        }
    }

    /// The agent takes back a waiting action or stops a running one.
    pub(super) fn cancel_agent_action(&self, action_id: &str, agent: &str) -> Result<(), String> {
        let mut queue = lock(&self.agent_approvals);
        let entry = queue.get(action_id).ok_or("there is no such action")?;
        if entry.proposal.agent != agent || entry.proposal.assistant != sender() {
            return Err("this action belongs to another agent".into());
        }
        match &entry.status {
            approvals::Status::Pending => {
                queue.withdraw(action_id).map_err(str::to_string)?;
                if let Some(entry) = queue.get(action_id) {
                    self.journal_agent_action("withdrawn", &info(action_id, entry))?;
                }
                drop(queue);
                lock(&self.agent_activity).set_action(action_id, ActivityState::Cancelled, None);
            }
            approvals::Status::Running => {
                drop(queue);
                self.stop_action(action_id);
            }
            _ => return Err("this action has already finished".into()),
        }
        self.agent_changed.notify_waiters();
        self.repaint();
        Ok(())
    }

    /// Stop one running action. The person can do this for any agent.
    pub fn stop_action(&self, action_id: &str) {
        if let Some(cancel) = lock(&self.agent_control).running.get(action_id) {
            cancel.cancel();
        }
    }

    pub(super) fn agent_action(&self, action_id: &str) -> Result<api::AgentActionInfo, String> {
        let queue = lock(&self.agent_approvals);
        queue.get(action_id).map(|entry| info(action_id, entry)).ok_or_else(|| "action not found".into())
    }

    /// get_action with optional long polling. Waiting never decides anything:
    /// pausing agents or closing the window leaves a pending action pending.
    pub(super) async fn agent_action_wait(&self, action_id: &str, wait_seconds: Option<u64>) -> Result<api::AgentActionInfo, String> {
        let wait = Duration::from_secs(wait_seconds.unwrap_or(0).min(MAX_WAIT_SECONDS));
        let until = tokio::time::Instant::now() + wait;
        loop {
            let info = self.agent_action(action_id)?;
            if !matches!(info.status.as_str(), "pending_approval" | "running") || tokio::time::Instant::now() >= until {
                return Ok(info);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    pub(crate) fn pending_count(&self) -> usize {
        lock(&self.agent_approvals).entries()
            .filter(|(_, entry)| entry.status == approvals::Status::Pending).count()
    }

    pub(crate) fn pending_agent_actions(&self) -> Vec<api::AgentActionInfo> {
        lock(&self.agent_approvals).entries()
            .filter(|(_, entry)| entry.status == approvals::Status::Pending)
            .map(|(id, entry)| info(id, entry)).collect()
    }

    pub(crate) fn reject_agent_action(&self, action_id: &str, reason: String) -> Result<(), String> {
        if reason.len() > 4096 || reason.contains('\0') { return Err("invalid rejection reason".into()); }
        let mut queue = lock(&self.agent_approvals);
        let entry = queue.get(action_id).ok_or("action not found")?;
        if entry.status != approvals::Status::Pending { return Err("action is no longer pending".into()); }
        let mut record = info(action_id, entry);
        record.status = "rejected".into();
        record.decided_by = Some("human (GUI)".into());
        record.decided_at = Some(chrono::Utc::now().to_rfc3339());
        record.rejection_reason = Some(reason.clone()).filter(|r| !r.trim().is_empty());
        record.message = status_message(&approvals::Status::Rejected(reason.clone()), &entry.proposal.action);
        // Older journals kept the reason in result; keep writing it there as well.
        record.result = Some(reason.clone());
        self.journal_agent_action("rejected_by_gui", &record)?;
        queue.reject(action_id, reason.clone()).map_err(str::to_string)?;
        drop(queue);
        lock(&self.agent_activity).set_action(action_id, ActivityState::Rejected, (!reason.trim().is_empty()).then(|| format!("Your answer: {}", reason.trim())));
        self.agent_changed.notify_waiters();
        Ok(())
    }

    pub(crate) fn approve_agent_action(self: &Arc<Self>, action_id: &str) -> Result<(), String> {
        if !self.is_unlocked() { return Err("the vault is locked; unlock it in the Shibboleet window".into()); }
        let cancel = self.agent_epoch()?;
        let mut queue = lock(&self.agent_approvals);
        let entry = queue.get(action_id).ok_or("action not found")?;
        if entry.status != approvals::Status::Pending { return Err("action is no longer pending".into()); }
        let target = entry.proposal.target.clone();
        let live = self.session(target.session_id)
            .filter(|s| !s.closing.load(Ordering::Acquire) && !s.session.is_closed())
            .ok_or("the original session is no longer available")?;
        let options = live.session.options();
        let current = approvals::Target { session_id: live.id, profile: live.profile.name.clone(),
            host: options.host.clone(), user: options.user.clone(), port: options.port,
            terminal_id: if target.terminal_id.is_some() { self.existing_agent_terminal(live.id).map(|terminal| terminal.id) } else { None } };
        if current != target { return Err("action target changed; a new proposal is required".into()); }
        if cancel.is_cancelled() { return Err("agent actions are paused".into()); }
        let mut record = info(action_id, entry);
        record.status = "running".into();
        record.decided_by = Some("human (GUI)".into());
        record.decided_at = Some(chrono::Utc::now().to_rfc3339());
        self.journal_agent_action("approved_by_gui", &record)?;
        let proposal = queue.claim(action_id, &current, false).map_err(str::to_string)?;
        drop(queue);
        lock(&self.agent_activity).set_action(action_id, ActivityState::Running, None);
        self.agent_changed.notify_waiters();
        self.start_agent_action(action_id, live, proposal, cancel.child_token());
        Ok(())
    }

    /// Run a queued action in the background and keep its result.
    pub(super) fn start_agent_action(self: &Arc<Self>, action_id: &str, live: Arc<LiveSession>, proposal: approvals::Proposal, cancel: CancellationToken) {
        let id = action_id.to_owned();
        let core = self.clone();
        lock(&self.agent_control).running.insert(id.clone(), cancel.clone());
        let identity = brossh_control::events::request_identity();
        self.rt.spawn(brossh_control::events::with_identity(identity, async move {
            let result = core.run_agent_action(&live, &proposal, &cancel).await;
            lock(&core.agent_control).running.remove(&id);
            let (outcome, undo) = match result {
                Ok((text, undo)) => (approvals::Status::Completed(text), undo),
                Err(_) if cancel.is_cancelled() => (approvals::Status::Cancelled("it was interrupted and may have partly run".into()), None),
                Err(error) => (approvals::Status::Failed(error), None),
            };
            core.finish_agent_action(&id, &proposal, outcome, undo);
        }));
    }

    fn finish_agent_action(&self, id: &str, proposal: &approvals::Proposal, outcome: approvals::Status, undo: Option<Undo>) {
        let (state, detail) = match &outcome {
            approvals::Status::Completed(text) => (ActivityState::Done, match serde_json::from_str::<api::CommandOutput>(text) {
                Ok(output) if matches!(proposal.action, AgentAction::Command { .. }) => {
                    let end = exit_summary(text).unwrap_or_default();
                    Some(format!("{}{}\n[{end}]", output.stdout, output.stderr))
                }
                // Keep the difference that was shown.
                _ if proposal.preview.as_ref().is_some_and(|p| p.diff.is_some()) => None,
                _ => Some(text.clone()),
            }),
            approvals::Status::Cancelled(why) => (ActivityState::Cancelled, Some(why.clone())),
            approvals::Status::Failed(error) => (ActivityState::Failed, Some(error.clone())),
            _ => return,
        };
        let recorded = {
            let mut queue = lock(&self.agent_approvals);
            if queue.finish(id, outcome).is_err() { return; }
            queue.get(id)
                // Commands that needed no decision may show private data; the journal is for decisions and file changes.
                .filter(|entry| entry.decided_at.is_some() || matches!(entry.proposal.action, AgentAction::Files { .. }))
                .map_or(Ok(()), |entry| self.journal_agent_action("finished", &info(id, entry)))
        };
        if let Err(error) = recorded {
            self.error(format!("Could not record agent action result: {error}"));
        }
        {
            let mut log = lock(&self.agent_activity);
            log.set_action(id, state, detail);
            if let Some(undo) = undo { log.set_undo(id, undo); }
        }
        if let AgentAction::Files { file } = &proposal.action {
            if let Some(place) = agent_files::place_of(file) {
                self.notify(super::UiEvent::AgentFiles { session_id: proposal.target.session_id, folder: place.folder, item: place.item, changed: true });
            }
        }
        self.agent_changed.notify_waiters();
        self.repaint();
    }

    async fn run_agent_action(&self, live: &LiveSession, proposal: &approvals::Proposal, cancel: &CancellationToken) -> Result<(String, Option<Undo>), String> {
        if live.closing.load(Ordering::Acquire) || live.session.is_closed() {
            return Err("the original session is no longer available".into());
        }
        let terminal_id = proposal.target.terminal_id.as_deref();
        let stopped = || "it was stopped".to_owned();
        match &proposal.action {
            AgentAction::Command { command } => {
                let secs = proposal.timeout_secs.unwrap_or(DEFAULT_TIMEOUT);
                let mut output = if self.interactive.load(Ordering::Acquire) {
                    self.run_agent_command(live, command, secs, terminal_id, Some(proposal), cancel.child_token()).await?
                } else {
                    let mut door = self.checked_door(live, command, Some(proposal), cancel).await?;
                    let whole = door.as_ref().map_or_else(|| command.clone(), |(door, _)| door.before(command));
                    let output = tokio::select! {
                        _ = cancel.cancelled() => return Err(stopped()),
                        output = self.exec_command(live, command, &whole, secs) => output?,
                        never = super::sudo_door::answer_sudo(self, live, &mut door) => match never {},
                    };
                    if let Some((door, allowed)) = door { door.finish(self, live, allowed).await; }
                    output
                };
                output.stdout = redact::for_agent(&output.stdout);
                output.stderr = redact::for_agent(&output.stderr);
                Ok((serde_json::to_string(&output).map_err(|e| e.to_string())?, None))
            }
            AgentAction::TerminalInput { text } => {
                let terminal = terminal_id.ok_or("the approved terminal is missing")?;
                self.write_approved_terminal_input(live.id, terminal, text).map(|text| (text, None))
            }
            AgentAction::Files { file } => {
                let Some(approvals::Basis::Files(basis)) = &proposal.basis else { return Err("the prepared change is missing".into()) };
                let work = self.agent_apply(live, file, basis, &proposal.agent);
                match file {
                    // Short changes are never cut in the middle.
                    FileOp::Write { .. } | FileOp::Edit { .. } | FileOp::Move { .. } | FileOp::Chmod { .. } | FileOp::MakeDir { .. } => work.await,
                    _ => tokio::select! {
                        _ = cancel.cancelled() => Err(stopped()),
                        result = work => result,
                    },
                }
            }
            AgentAction::Tunnel { tunnel } => {
                let profile = &proposal.target.profile;
                match tunnel {
                    TunnelOp::Open { .. } => {
                        let tunnel = self.add_tunnel(profile, &super::agent_requests::rule_of(tunnel)?).await?;
                        Ok((format!("The tunnel is open; its id is {}. Status: {}", tunnel.id, tunnel.status), None))
                    }
                    TunnelOp::Close { tunnel_id } => self.remove_tunnel(profile, tunnel_id).await.map(|text| (text, None)),
                }
            }
            simple => {
                let sftp = live.session.sftp().await.map_err(|e| e.to_string())?;
                let result = match simple {
                    AgentAction::CreateFile { path } => sftp.create_file(path).await,
                    AgentAction::CreateDirectory { path } => sftp.create_dir(path).await,
                    AgentAction::RemoveFile { path } => sftp.remove_file(path).await,
                    AgentAction::RemoveDirectory { path } => sftp.remove_dir(path).await,
                    AgentAction::Rename { from, to } => sftp.rename(from, to).await,
                    _ => unreachable!("handled above"),
                };
                let _ = sftp.close().await;
                result.map(|_| ("Done.".into(), None)).map_err(|e| e.to_string())
            }
        }
    }

    /// The folder the person could open for changes like this waiting one.
    pub(crate) fn action_folder(&self, action_id: &str) -> Option<String> {
        lock(&self.agent_approvals).get(action_id).and_then(|entry| entry.proposal.folder.clone())
    }

    /// The program or script the person could allow with this waiting action.
    pub(crate) fn action_program(&self, action_id: &str) -> Option<String> {
        lock(&self.agent_approvals).get(action_id).and_then(|entry| entry.proposal.program.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approvals::Status;

    fn command() -> AgentAction {
        AgentAction::Command { command: "id".into() }
    }

    #[test]
    fn agents_get_a_readable_message_for_every_state() {
        let pending = status_message(&Status::Pending, &command());
        assert!(pending.starts_with("Still waiting for the human decision"), "{pending}");
        assert!(pending.contains("NOT run"));
        let rejected = status_message(&Status::Rejected("проверка".into()), &command());
        assert!(rejected.contains("REJECTED") && rejected.contains("\u{ab}проверка\u{bb}"), "{rejected}");
        assert!(rejected.contains("It was not run") && rejected.contains("Do not retry"), "{rejected}");
        let no_reason = status_message(&Status::Rejected("  ".into()), &command());
        assert!(no_reason.contains("no reason given"), "{no_reason}");
        let output = r#"{"exit_status":3,"exit_signal":null,"stdout":"","stderr":"","truncated":false}"#;
        let done = status_message(&Status::Completed(output.into()), &command());
        assert!(done.contains("executed once") && done.contains("exit status 3"), "{done}");
        let failed = status_message(&Status::Failed("boom".into()), &command());
        assert!(failed.contains("execution failed: boom"), "{failed}");
        assert!(status_message(&Status::Running, &command()).contains("running now"));
        let typed = status_message(&Status::Completed("input written".into()), &AgentAction::TerminalInput { text: "ls\r".into() });
        assert!(typed.contains("written to the terminal once"), "{typed}");
    }

    #[test]
    fn rejection_reason_is_its_own_field_not_the_result() {
        let mut entry = approvals::Entry::pending(approvals::tests::proposal());
        let pending = info("a1", &entry);
        assert_eq!((pending.status.as_str(), pending.decided_by, pending.decided_at), ("pending_approval", None, None));
        entry.status = Status::Rejected("проверка".into());
        entry.decided_at = Some("2026-12-14T20:40:00+00:00".into());
        let rejected = info("a1", &entry);
        assert_eq!(rejected.status, "rejected");
        assert_eq!(rejected.rejection_reason.as_deref(), Some("проверка"));
        assert_eq!(rejected.result, None, "the human's reason must not look like command output");
        assert_eq!(rejected.decided_by.as_deref(), Some("human (GUI)"));
        assert_eq!(rejected.decided_at.as_deref(), Some("2026-12-14T20:40:00+00:00"));
        assert!(rejected.message.contains("REJECTED"));
    }

    #[test]
    fn results_say_what_happened_and_what_to_do_next() {
        let mut entry = approvals::Entry::pending(approvals::tests::proposal());
        let pending = action_result("a1", &entry);
        assert_eq!(pending.status, ActionState::PendingApproval);
        assert!(pending.message.contains("Nothing has been done yet") && pending.message.contains("get_action"));
        entry.status = Status::Completed(r#"{"exit_status":3,"exit_signal":null,"stdout":"out\n","stderr":"","truncated":true}"#.into());
        let done = action_result("a1", &entry);
        assert_eq!((done.status, done.exit_code, done.output.as_deref(), done.output_truncated), (ActionState::Completed, Some(3), Some("out\n"), true));
        assert_eq!(done.message, "exit status 3");
        entry.decided_at = Some("2026-12-14T20:40:00+00:00".into());
        assert!(action_result("a1", &entry).message.starts_with("Approved by the administrator"));
        entry.status = Status::Rejected("use staging".into());
        let rejected = action_result("a1", &entry);
        assert_eq!((rejected.status, rejected.rejection_reason.as_deref()), (ActionState::Rejected, Some("use staging")));
        entry.status = Status::Failed("sftp write: permission denied".into());
        assert!(action_result("a1", &entry).message.contains("permission denied"));
    }
}

const NOT_SAVED: &str = "(not saved)";

/// What the decision log keeps of an action: no passwords, typed text or contents of files.
fn for_log(info: &api::AgentActionInfo) -> serde_json::Value {
    fn clean(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::String(text) => *text = redact::text(text),
            serde_json::Value::Array(items) => items.iter_mut().for_each(clean),
            serde_json::Value::Object(fields) => for (name, value) in fields {
                let private = matches!(name.as_str(), "content" | "text" | "edits" | "old" | "new" | "diff" | "decoded" | "password");
                if private && !value.is_null() { *value = NOT_SAVED.into(); } else { clean(value); }
            },
            _ => {}
        }
    }
    let mut info = info.clone();
    let typed = matches!(info.action, AgentAction::TerminalInput { .. });
    if let AgentAction::Command { command } = &mut info.action {
        if redact::shows_secrets(command) { info.result = info.result.map(|_| NOT_SAVED.into()); }
        *command = redact::command(command);
    }
    info.summary = if typed { NOT_SAVED.into() } else { redact::command(&info.summary) };
    let mut value = serde_json::to_value(&info).unwrap_or_default();
    clean(&mut value);
    value
}

#[cfg(test)]
mod log_tests {
    use super::*;

    #[test]
    fn the_decision_log_holds_no_passwords_typed_text_or_file_contents() {
        let base = serde_json::json!({"action_id": "1", "session_id": 1, "profile": "web", "host": "h", "user": "u", "port": 22, "terminal_id": null,
            "action": {"kind": "command", "command": "ls"}, "reason": "token=Qwerty123456", "rollback": null, "agent": "a", "status": "completed", "result": null});
        let mut info: api::AgentActionInfo = serde_json::from_value(base).unwrap();
        info.action = AgentAction::Command { command: "mysql -uroot -pSecret123 shop -e 'select 1'".into() };
        info.summary = "mysql -uroot -pSecret123 shop".into();
        info.result = Some("password: Secret123".into());
        let line = for_log(&info).to_string();
        assert!(line.contains("mysql -uroot") && !line.contains("Secret123") && !line.contains("Qwerty123456"), "{line}");
        info.action = AgentAction::TerminalInput { text: "hunter2 words".into() };
        info.summary = "hunter2 words".into();
        let line = for_log(&info).to_string();
        assert!(!line.contains("hunter2"), "{line}");
        info.summary = "Write /etc/app.conf".into();
        info.action = AgentAction::Files { file: serde_json::from_value(serde_json::json!({"kind": "write", "path": "/etc/app.conf", "content": "plain words"})).unwrap() };
        let line = for_log(&info).to_string();
        assert!(line.contains("/etc/app.conf") && !line.contains("plain words"), "{line}");
    }
}

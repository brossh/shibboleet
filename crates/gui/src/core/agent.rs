use super::*;
use super::agent_access::Verdict;
use super::command_risk::{self, InputRisk};
use super::sudo_door::{answer_sudo, Door};
use super::sudo_sites::{Allowed, Script};

/// How long a question of sudo may stand in the terminal if nobody types.
const ALONE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 20 });
const UNANSWERED: &str = "sudo asked for a password in the terminal and nobody typed it, so the command was interrupted; read_terminal shows what it printed. The saved password is used for calls of sudo that stand in the command or in a script that it names. This one came from another program, from /usr/bin/sudo, or from bash -l, which sets PATH anew. Send it as a command of its own";

/// Read-only operations: always allowed, even while agents are paused.
const AGENT_READ_ONLY: &[&str] = &[
    "list_profiles", "list_sessions", "list_keys", "list_tunnels", "list_terminal_channels",
    "list_remote_desktops", "list_proxy_listeners", "list_known_hosts", "list_challenges", "list_transfers",
    "session_log", "get_vault_status", "get_app_settings", "get_proxy_settings", "get_profile_preferences",
    "get_profile_attempt", "get_action", "get_update_status",
];

/// Ordinary work an agent may do while agents are not paused. Shell input
/// (run_command, write_terminal) is classified line by line by command_risk:
/// safe lines run at once, dangerous ones become approval proposals.
const AGENT_ALLOWED: &[&str] = &[
    "propose_action", "run_command", "write_terminal", "resize_terminal", "login", "new_terminal", "new_sftp",
    "sftp_list", "sftp_hash", "sftp_make_dir", "lock_vault", "decline_challenge", "cancel_login",
];

/// Remote file changes that are always queued for a human decision.
const AGENT_QUEUED: &[&str] = &["sftp_create_file", "sftp_remove_file", "sftp_remove_dir", "sftp_rename"];

/// Starting Shibboleet again, or double-clicking a .vssh file, reaches the running
/// window over the control socket. That is the person at this computer, so it
/// works even while agents are paused. MCP clients have their own origin and
/// stay subject to check_agent_action.
pub(super) fn is_second_launch(origin: &brossh_control::events::Origin, command: &Command) -> bool {
    *origin == brossh_control::events::Origin::Control
        && matches!(command, Command::OpenControlPanel | Command::OpenProfileFile { .. } | Command::OpenConnection { .. })
}

fn approval_message(reason: &str, action_id: &str) -> String {
    format!(
        "Approval required: {reason}. The action has NOT run; it is queued for a human decision in the Shibboleet window. \
         action_id={action_id}. Poll get_action with this action_id for the decision and output, and do not resend it."
    )
}

fn new_local_target(path: Option<&str>) -> Result<(), String> {
    match path {
        Some(path) if std::fs::symlink_metadata(path).is_ok() => Err(format!(
            "Agent action is not permitted: the download would overwrite the existing local path {path}; choose a new file name or ask the administrator"
        )),
        _ => Ok(()),
    }
}

pub(super) fn not_queued(reason: &str, error: &str) -> String {
    format!("Blocked: {reason}. This needs human approval, but it could not be queued ({error}); ask the administrator.")
}

#[derive(Default)]
pub(super) struct AgentControl {
    paused: bool,
    epoch: CancellationToken,
    targets: HashMap<u64, String>,
    focused: HashMap<u64, String>,
    pub(super) lanes: HashMap<u64, Arc<tokio::sync::Mutex<()>>>,
    /// Stops for actions that are running, by action ID.
    pub(super) running: HashMap<String, CancellationToken>,
    /// Remote folders the person opened for file changes, by session.
    pub(super) folders: HashMap<u64, Vec<String>>,
    /// The access each profile gives, by profile ID, for the time the vault is locked.
    pub(super) levels: HashMap<String, agent_access::AgentAccess>,
    /// Programs and scripts the person allowed, by session.
    pub(super) programs: HashMap<u64, Vec<String>>,
    /// Code that commands wrote into files and that needs a decision before it runs, by session.
    pub(super) code: HashMap<u64, Vec<super::code_files::Code>>,
    /// Commands that have ended but left programs that may call sudo, by session.
    pub(super) doors: HashMap<u64, Vec<CancellationToken>>,
    /// When sudo refused the saved password of a profile.
    pub(super) refused: HashMap<String, std::time::Instant>,
    /// Sessions in which the person types the password for sudo, because Shibboleet found no way to root.
    pub(super) by_hand: HashSet<u64>,
    /// Logins an agent started that may still wait for the person.
    pub(super) logins: HashMap<String, tokio::sync::watch::Receiver<Option<Result<u64, String>>>>,
    /// What the agent has typed on each terminal's current line.
    lines: HashMap<String, command_risk::LineBuffer>,
}

impl Core {
    pub(super) fn forget_agent_session(&self, session_id: u64) {
        let mut state = lock(&self.agent_control);
        state.targets.remove(&session_id);
        state.focused.remove(&session_id);
        state.lanes.remove(&session_id);
        state.folders.remove(&session_id);
        state.programs.remove(&session_id);
        state.code.remove(&session_id);
        state.doors.remove(&session_id);
        state.by_hand.remove(&session_id);
    }

    pub fn agents_paused(&self) -> bool {
        lock(&self.agent_control).paused
    }

    pub fn pause_agents(&self) {
        self.trace("person_paused_agents", || serde_json::json!({}));
        {
            let mut state = lock(&self.agent_control);
            state.paused = true;
            state.epoch.cancel();
        }
        for terminal in lock(&self.terminals).iter() {
            if terminal.agent.has_work() {
                terminal.agent.cancel();
                let _ = terminal
                    .input
                    .send(crate::terminal::TermInput::InterruptAgent);
            }
        }
        if let Some(ctx) = lock(&self.ctx).as_ref() {
            ctx.request_repaint();
        }
    }

    pub fn resume_agents(&self) {
        let mut state = lock(&self.agent_control);
        state.epoch = CancellationToken::new();
        state.paused = false;
        drop(state);
        if let Some(ctx) = lock(&self.ctx).as_ref() {
            ctx.request_repaint();
        }
    }

    pub fn agent_terminal_id(&self, session_id: u64) -> Option<String> {
        lock(&self.agent_control).targets.get(&session_id).cloned()
    }

    pub fn note_active_terminal(&self, session_id: u64, terminal_id: &str) {
        lock(&self.agent_control)
            .focused
            .insert(session_id, terminal_id.to_owned());
    }

    /// The folder of the terminal the person used last on this connection.
    pub fn terminal_folder(&self, session_id: u64) -> Option<String> {
        let focused = lock(&self.agent_control).focused.get(&session_id).cloned();
        let terminals = lock(&self.terminals);
        let open = || terminals.iter().rev().filter(|t| t.session_id == session_id && !t.closed.load(Ordering::Acquire));
        let terminal = open().find(|t| Some(&t.id) == focused.as_ref()).or_else(|| open().next())?;
        let folder = lock(&terminal.folder).clone();
        folder.filter(|f| f.starts_with('/'))
    }

    pub fn bind_agent_terminal(&self, session_id: u64, terminal_id: &str) -> bool {
        let mut state = lock(&self.agent_control);
        if state
            .lanes
            .get(&session_id)
            .is_some_and(|lane| lane.try_lock().is_err())
        {
            return false;
        }
        state.targets.insert(session_id, terminal_id.to_owned());
        true
    }

    pub(super) fn agent_epoch(&self) -> Result<CancellationToken, String> {
        let state = lock(&self.agent_control);
        if state.paused {
            return Err(
                "Agent actions are paused by the administrator; resume them in the GUI".into(),
            );
        }
        Ok(state.epoch.clone())
    }

    pub(super) fn check_agent_action(&self, command: &Command) -> Result<(), String> {
        let kind = command.kind();
        if AGENT_READ_ONLY.contains(&kind) {
            return Ok(());
        }
        if self.agents_paused() {
            return Err("Agent actions are paused by the administrator; resume them in the GUI".into());
        }
        if AGENT_ALLOWED.contains(&kind) || AGENT_QUEUED.contains(&kind) {
            return Ok(());
        }
        // Downloads may create new local files but never overwrite one.
        match command {
            Command::SftpGet { local_path, .. } => return new_local_target(local_path.as_deref()),
            Command::EnqueueTransfer { direction: brossh_control::TransferDirection::Download, local_path, .. } => {
                return new_local_target(Some(local_path));
            }
            Command::PauseTransfer { .. } | Command::StartTransfer { .. } | Command::RemoveTransfer { .. } => return Ok(()),
            _ => {}
        }
        Err(format!("Agent action is not permitted: {kind} is reserved for the administrator in the Shibboleet GUI"))
    }

    /// Turn a dangerous agent request into an approval proposal. Returns Ok
    /// when the request may run now, Err(message) when it was queued (the
    /// message carries the action ID) or blocked.
    pub(super) async fn queue_dangerous_agent_action(&self, command: &Command) -> Result<(), String> {
        let (profile, action, reason) = match command {
            Command::RunCommand { profile, command, .. } => match self.command_verdict(profile, command).await {
                Verdict::Run => return Ok(()),
                Verdict::Refuse(why) => return Err(why),
                Verdict::Ask(doubt) => (profile, api::AgentAction::Command { command: command.clone() }, doubt.why),
            },
            Command::SftpCreateFile { profile, path } => (profile, api::AgentAction::CreateFile { path: path.clone() }, "creating a remote file can overwrite an existing one".to_owned()),
            Command::SftpRemoveFile { profile, path } => (profile, api::AgentAction::RemoveFile { path: path.clone() }, "deletes a remote file".to_owned()),
            Command::SftpRemoveDir { profile, path } => (profile, api::AgentAction::RemoveDirectory { path: path.clone() }, "deletes a remote directory".to_owned()),
            Command::SftpRename { profile, from_path, to_path } => (profile, api::AgentAction::Rename { from: from_path.clone(), to: to_path.clone() }, "renames or moves a remote path".to_owned()),
            _ => return Ok(()),
        };
        if !self.interactive.load(Ordering::Acquire) {
            return Err(not_queued(&reason, "approval requires the Shibboleet GUI"));
        }
        let live = self.login(profile, None).await.map_err(|e| not_queued(&reason, &e))?;
        if matches!(action, api::AgentAction::Command { .. }) {
            let cancel = self.agent_epoch()?.child_token();
            self.ensure_agent_terminal(live.id, &cancel).await.map_err(|e| not_queued(&reason, &e))?;
        }
        let info = self
            .propose_checked(live.id, action, format!("Shibboleet safety check: {reason}"), None)
            .await
            .map_err(|e| not_queued(&reason, &e))?;
        Err(approval_message(&reason, &info.action_id))
    }

    /// Write input a human approved in the GUI to its terminal.
    pub(super) fn write_approved_terminal_input(&self, session_id: u64, terminal_id: &str, text: &str) -> Result<String, String> {
        let epoch = self.agent_epoch()?;
        if self.agent_terminal_id(session_id).as_deref() != Some(terminal_id) {
            return Err("the approved terminal changed".into());
        }
        let terminal = lock(&self.terminals)
            .iter()
            .find(|t| t.id == terminal_id && !t.closed.load(Ordering::Acquire))
            .cloned()
            .ok_or("the approved terminal is no longer available")?;
        if terminal.agent.active() {
            return Err("A shell command is running in this terminal; wait for it or use Stop agent in the GUI".into());
        }
        self.terminal_input(
            terminal_id,
            crate::terminal::TermInput::AgentBytes(text.as_bytes().to_vec(), epoch.child_token()),
        )?;
        lock(&self.agent_control).lines.remove(terminal_id);
        Ok("input written to the terminal; read session_log for its output".into())
    }

    pub(super) fn existing_agent_terminal(
        &self,
        session_id: u64,
    ) -> Option<crate::terminal::TerminalHandle> {
        let target = self.agent_terminal_id(session_id);
        let focused = lock(&self.agent_control).focused.get(&session_id).cloned();
        let terminals = lock(&self.terminals);
        let available = |t: &&crate::terminal::TerminalHandle| {
            t.session_id == session_id && !t.closed.load(Ordering::Acquire)
        };
        let terminal = target
            .as_ref()
            .and_then(|id| terminals.iter().filter(available).find(|t| &t.id == id))
            .or_else(|| {
                focused
                    .as_ref()
                    .and_then(|id| terminals.iter().filter(available).find(|t| &t.id == id))
            })
            .or_else(|| terminals.iter().rev().find(available))
            .cloned();
        drop(terminals);
        if let Some(terminal) = &terminal {
            lock(&self.agent_control)
                .targets
                .insert(session_id, terminal.id.clone());
        }
        terminal
    }

    pub(super) async fn ensure_agent_terminal(
        &self,
        session_id: u64,
        cancel: &CancellationToken,
    ) -> Result<crate::terminal::TerminalHandle, String> {
        if cancel.is_cancelled() {
            return Err("Agent command cancelled".into());
        }
        if let Some(terminal) = self.existing_agent_terminal(session_id) {
            return Ok(terminal);
        }
        self.notify(UiEvent::EnsureAgentTerminal { session_id });
        let until = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Err("Agent command cancelled before opening the terminal".into()),
                _ = tokio::time::sleep_until(until) => return Err("The GUI did not open a terminal for the agent".into()),
                _ = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
            if let Some(terminal) = self.existing_agent_terminal(session_id) {
                return Ok(terminal);
            }
        }
    }

    pub(super) fn write_agent_terminal(
        &self,
        terminal_id: &str,
        text: String,
    ) -> Result<(), String> {
        let waits = lock(&self.terminals).iter().find(|t| t.id == terminal_id).map(|t| t.session_id)
            .and_then(|id| self.session(id)).and_then(|live| self.session_permit(&live).typing_waits());
        match self.agent_terminal_input(terminal_id, text, waits)? {
            None => Ok(()),
            Some((reason, id)) => Err(approval_message(&reason, &id)),
        }
    }

    /// Type for an agent. Input that needs a decision is queued instead, and
    /// its reason and action ID come back. `waits` says why any input has to be
    /// decided.
    pub(super) fn agent_terminal_input(
        &self,
        terminal_id: &str,
        text: String,
        waits: Option<&str>,
    ) -> Result<Option<(String, String)>, String> {
        let epoch = self.agent_epoch()?;
        let terminal = lock(&self.terminals)
            .iter()
            .find(|t| t.id == terminal_id)
            .cloned()
            .ok_or_else(|| format!("no terminal {terminal_id}"))?;
        lock(&self.agent_control)
            .targets
            .insert(terminal.session_id, terminal.id.clone());
        if terminal.agent.active() {
            return Err("A shell command is running in this terminal; wait for it or use Stop agent in the GUI".into());
        }
        let buffer = lock(&self.agent_control).lines.get(terminal_id).cloned().unwrap_or_default();
        let place = self.session(terminal.session_id).map(|live| self.agent_place(&live)).unwrap_or_default();
        let checked = match (buffer.check_in(&text, terminal.agent.at_prompt(), terminal.full_screen(), &place), waits) {
            (InputRisk::Safe(_), Some(why)) => InputRisk::Dangerous { line: text.clone(), reason: why.to_owned() },
            (checked, _) => checked,
        };
        match checked {
            InputRisk::Safe(next) => {
                self.trace("typed", || serde_json::json!({"session": terminal.session_id, "text": text, "person_allowed": false}));
                self.terminal_input(
                    terminal_id,
                    crate::terminal::TermInput::AgentBytes(text.into_bytes(), epoch.child_token()),
                )?;
                lock(&self.agent_control).lines.insert(terminal_id.to_owned(), next);
                Ok(None)
            }
            InputRisk::Dangerous { line, reason } => {
                let shown: String = line.chars().filter(|c| !c.is_control()).take(512).collect();
                let info = self
                    .propose_agent_action(
                        terminal.session_id,
                        api::AgentAction::TerminalInput { text },
                        format!("Shibboleet safety check: {reason}. Line to be submitted: {shown}"),
                        None,
                    )
                    .map_err(|e| not_queued(&reason, &e))?;
                Ok(Some((reason, info.action_id)))
            }
        }
    }

    pub(super) async fn run_agent_command(
        &self,
        live: &LiveSession,
        command: &str,
        secs: u64,
        expected_terminal: Option<&str>,
        proposal: Option<&super::approvals::Proposal>,
        cancel: CancellationToken,
    ) -> Result<api::CommandOutput, String> {
        let _cancel_on_drop = cancel.clone().drop_guard();
        let lane = lock(&self.agent_control)
            .lanes
            .entry(live.id)
            .or_default()
            .clone();
        let _guard = tokio::select! {
            _ = cancel.cancelled() => return Err("Queued agent command cancelled".into()),
            guard = lane.lock_owned() => guard,
        };
        let terminal = if let Some(expected) = expected_terminal {
            if self.agent_terminal_id(live.id).as_deref() != Some(expected) {
                return Err("the approved terminal changed".into());
            }
            self.existing_agent_terminal(live.id).filter(|terminal| terminal.id == expected)
                .ok_or("the approved terminal is no longer available")?
        } else {
            self.ensure_agent_terminal(live.id, &cancel).await?
        };
        self.idle(&terminal, &cancel).await?;
        // The command was judged when it came in. Meanwhile another one may have moved the
        // shell, a script may have changed, or the person may have taken a permission back.
        {
            // Who asks about the next command meanwhile waits for this answer too.
            let _look = terminal.agent.looks.lock().await;
            self.refresh_place(live, &terminal, &cancel).await?;
        }
        // On a slow server that may still be going on.
        self.idle(&terminal, &cancel).await?;
        let door = self.checked_door(live, command, proposal, &cancel).await?;
        self.trace("typed", || serde_json::json!({"session": live.id, "server": live.place(), "command": command, "person_allowed": proposal.is_some_and(|p| p.asked)}));
        self.execute(live, &terminal, command, secs, door, &cancel).await
    }

    /// Judge a command right before it runs, and open the way to root if it calls sudo.
    pub(super) async fn checked_door(&self, live: &LiveSession, command: &str, proposal: Option<&super::approvals::Proposal>, cancel: &CancellationToken) -> Result<Option<(Door, Allowed)>, String> {
        let scripts = self.still_true(live, command, proposal).await?;
        let door = tokio::select! {
            _ = cancel.cancelled() => return Err("Agent command cancelled".into()),
            door = self.sudo_door(live, command, scripts, proposal.is_some_and(|p| p.asked)) => door?,
        };
        // sudo took its time.
        if door.is_some() { self.still_true(live, command, proposal).await?; }
        Ok(door)
    }

    /// Wait until the shell can take a command.
    async fn idle(&self, terminal: &crate::terminal::TerminalHandle, cancel: &CancellationToken) -> Result<(), String> {
        let until = tokio::time::Instant::now() + Duration::from_secs(5);
        while !terminal.agent.ready() {
            if terminal.closed.load(Ordering::Acquire) {
                return Err("Agent terminal is closed".into());
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err("Agent command cancelled".into()),
                _ = tokio::time::sleep_until(until) => return Err("The existing terminal is not at an idle shell prompt; use write_terminal for its foreground application, or return it to the shell".into()),
                _ = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
        }
        Ok(())
    }

    /// After somebody typed, only the shell itself can say where it is and who it runs as. An error
    /// says why it did not. Needs the lane of the session.
    async fn refresh_place(&self, live: &LiveSession, terminal: &crate::terminal::TerminalHandle, cancel: &CancellationToken) -> Result<(), String> {
        const SILENT: &str = "Shibboleet asked the shell in this terminal where it is, and got no answer within 10 seconds, so the command was not typed. A device, or a shell such as tcsh, does not understand Shibboleet: use write_terminal and read_terminal there, or start sh first. If it is only slow, send the command again";
        live.identity.get_or_init(|| async {
            let said = tokio::time::timeout(Duration::from_secs(5), live.session.exec("id -u; uname -n")).await.ok()?.ok()?;
            let text = String::from_utf8_lossy(&said.stdout).into_owned();
            let mut lines = text.lines().map(str::trim);
            Some((lines.next()?.parse().ok()?, lines.next()?.to_owned()))
        }).await;
        if !terminal.agent.place().lost || !terminal.agent.ready() { return Ok(()); }
        // Whatever ends the waiting, a question without an answer must not keep the terminal busy.
        let look = cancel.child_token();
        let _over = look.clone().drop_guard();
        let asked = std::time::Instant::now();
        let said = self.execute(live, terminal, crate::terminal_agent::LOOK, 10, None, &look).await;
        let silent = asked.elapsed() >= Duration::from_secs(10);
        look.cancel();
        let _ = self.idle(terminal, cancel).await;
        match said {
            // The person can also have interrupted it, or closed the terminal.
            Err(why) if !cancel.is_cancelled() => Err(if silent { SILENT.into() } else { why }),
            _ => Ok(()),
        }
    }

    /// The same before a new command is judged, unless one is running right now.
    pub(super) async fn know_the_place(&self, live: &LiveSession) {
        let Some(terminal) = self.existing_agent_terminal(live.id) else { return };
        let Ok(_look) = terminal.agent.looks.try_lock() else {
            // Agents like to send several commands at once. One of them asks, and its answer is for all.
            drop(terminal.agent.looks.lock().await);
            return;
        };
        let lane = lock(&self.agent_control).lanes.entry(live.id).or_default().clone();
        let Ok(_guard) = lane.try_lock_owned() else { return };
        let until = tokio::time::Instant::from_std(terminal.agent.patience());
        // A terminal that was only just opened has no prompt yet.
        while !terminal.agent.ready() && terminal.agent.place().lost && !terminal.closed.load(Ordering::Acquire) && tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = self.refresh_place(live, &terminal, &CancellationToken::new()).await;
    }

    /// Judge a command again right before it runs. Returns the scripts that were looked into.
    async fn still_true(&self, live: &LiveSession, command: &str, proposal: Option<&super::approvals::Proposal>) -> Result<Vec<Script>, String> {
        let judged = self.agent_verdict(live, command).await;
        if let Some(proposal) = proposal.filter(|p| p.asked) {
            let same = matches!(&proposal.basis, Some(super::approvals::Basis::Command(basis)) if basis.holds(&judged.basis));
            return if same { lock(&self.agent_control).code.insert(live.id, judged.code); Ok(judged.scripts) } else { Err("it was not run: the terminal is in another folder now, or a script changed since the administrator decided. Ask again".into()) };
        }
        match judged.verdict {
            Verdict::Run => { lock(&self.agent_control).code.insert(live.id, judged.code); Ok(judged.scripts) }
            Verdict::Ask(doubt) => Err(format!("it was not run: something changed after it was checked, and now it needs a decision ({}). Send it again", doubt.why)),
            Verdict::Refuse(why) => Err(why),
        }
    }

    async fn execute(&self, live: &LiveSession, terminal: &crate::terminal::TerminalHandle, command: &str, secs: u64, mut door: Option<(Door, Allowed)>, cancel: &CancellationToken) -> Result<api::CommandOutput, String> {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.terminal_input(
            &terminal.id,
            crate::terminal::TermInput::Execute(crate::terminal_agent::Request {
                command: command.to_owned(),
                cancel: cancel.clone(),
                reply,
                door: door.as_ref().map(|(door, _)| door.folder().to_owned()),
            }),
        )?;
        // A program can call the sudo of the server, past Shibboleet, and that waits for minutes.
        let by_itself = self.has_sudo_password(&live.profile.name) && !lock(&self.agent_control).by_hand.contains(&live.id) && self.agent_place(live).foreign.is_none();
        let unanswered = async {
            while !by_itself || terminal.agent.sudo_asks().is_none_or(|since| since < ALONE) { tokio::time::sleep(Duration::from_millis(500)).await; }
        };
        let result = tokio::time::timeout(Duration::from_secs(secs), async {
            tokio::select! {
                result = result => result,
                never = answer_sudo(self, live, &mut door) => match never {},
                () = unanswered => Ok(Err(UNANSWERED.into())),
            }
        })
            .await
            .map_err(|_| format!("Agent command exceeded {secs} seconds and was interrupted; read_terminal shows what it printed"))?
            .map_err(|_| "Agent terminal closed before the command completed".to_string())??;
        if let Some((door, allowed)) = door { door.finish(self, live, allowed).await; }
        let stdout = strip_ansi(&String::from_utf8_lossy(&result.output)).replace("\r\n", "\n");
        Ok(api::CommandOutput {
            stdout,
            stderr: String::new(),
            exit_status: Some(result.exit_code),
            exit_signal: None,
            truncated: result.truncated,
        })
    }
}

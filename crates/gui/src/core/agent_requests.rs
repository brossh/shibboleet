//! Every request an AI agent can make, in one place.
//!
//! Looking and harmless work runs at once. What the safety check calls
//! dangerous, and every change to files or tunnels, waits for the person,
//! unless they opened the folder for this agent work. Each step is recorded.

use super::activity::Step;
use super::agent_access::{access_name, AgentAccess, Permit, Verdict};
use super::ordinary::{self, Offer, Place};
use super::agent_approvals::{NewAction, DEFAULT_TIMEOUT};
use super::agent_files::name_of;
use super::sudo_sites::Script;
use ssh_transport::sftp::parent_remote;
use super::*;
use api::AgentAction;
use brossh_control::agent::*;
use brossh_control::events::{request_identity, with_identity, with_limits};

const DEFAULT_WAIT: u64 = 60;
const MAX_COMMAND: usize = 32 * 1024;

fn seconds(asked: Option<u64>, default: u64) -> Duration {
    Duration::from_secs(asked.unwrap_or(default).min(MAX_WAIT_SECONDS))
}

pub(super) fn rule_of(tunnel: &TunnelOp) -> Result<vault_core::ForwardRule, String> {
    let TunnelOp::Open { direction, bind_address, bind_port, target } = tunnel else {
        return Err("not a new tunnel".into());
    };
    let direction = match direction.trim().to_ascii_lowercase().as_str() {
        "local" => vault_core::ForwardDirection::Local,
        "remote" => vault_core::ForwardDirection::Remote,
        "dynamic" => vault_core::ForwardDirection::Dynamic,
        other => return Err(format!("'{other}' is not a tunnel direction; use local, remote or dynamic")),
    };
    let rule = vault_core::ForwardRule {
        direction, bind_address: bind_address.clone(), bind_port: *bind_port, target: target.clone(),
        comment: String::new(), connect_interface: None,
    };
    validate_rule(&rule).map_err(|e| e.to_string())?;
    Ok(rule)
}

fn everywhere(address: &str) -> bool {
    !matches!(address.trim().trim_matches(['[', ']']), "127.0.0.1" | "::1" | "localhost")
}

/// Ends the command if the agent goes away while it waits for the result.
struct StopOnDrop<'a> {
    core: &'a Core,
    id: Option<&'a str>,
}

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.core.stop_action(id);
        }
    }
}

/// A reason as the agent gave it. It cannot pass for a finding of the safety check.
fn agent_words(reason: Option<String>) -> String {
    let reason: String = reason.unwrap_or_default().trim().chars().take(2000).collect();
    not_ours(&reason)
}

/// Stands in front of what Shibboleet itself says in a question.
const CHECK: &str = "Shibboleet safety check: ";

/// Only Shibboleet may say that.
pub(super) fn not_ours(words: &str) -> String { words.replace("Shibboleet safety check", "(says the agent) safety check") }

/// The words of the agent, and what Shibboleet found itself. The mark stands there once: the window
/// shows everything before the last one as words of the agent. Nobody would see a text that is too long.
pub(super) fn question(words: &str, found: impl IntoIterator<Item = String>) -> String {
    const MOST: usize = 4096;
    fn within(text: &str, most: usize) -> String {
        const CUT: &str = "… (this was longer)";
        if text.len() <= most { return text.to_owned(); }
        format!("{}{CUT}", &text[..text.floor_char_boundary(most - CUT.len())])
    }
    let found = found.into_iter().take(2).map(|why| within(&why, 1400)).collect::<Vec<_>>().join(". ");
    if found.is_empty() { return within(words, MOST); }
    let found = if words.contains(CHECK) { format!(". {found}") } else { format!("\n{CHECK}{found}") };
    (within(words, MOST - found.len()) + &found).trim_start().to_owned()
}

/// What a decision of the person is about, apart from the words of the command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Basis {
    place: String,
    /// The scripts that were read, and whether the person has to know what is in them.
    scripts: Vec<(String, bool)>,
}

impl Basis {
    fn add(&mut self, mark: &str, matters: bool) {
        if !self.scripts.iter().any(|(known, _)| known == mark) { self.scripts.push((mark.to_owned(), matters)); }
    }

    /// Whether the decision is still true for what is there now. A permission that was given with
    /// it lets Shibboleet look further than before; that is no change.
    pub fn holds(&self, now: &Basis) -> bool {
        self.place == now.place && self.scripts.iter().all(|(mark, _)| now.scripts.iter().any(|(there, _)| there == mark))
            && now.scripts.iter().all(|(mark, matters)| !matters || self.scripts.iter().any(|(there, _)| there == mark))
    }
}

/// A decision, and what it was made about.
pub(super) struct Judged {
    pub verdict: Verdict,
    pub basis: Basis,
    /// What was read for it.
    pub scripts: Vec<Script>,
    /// The code in files that needs a decision once the command has run.
    pub code: Vec<super::code_files::Code>,
}

fn display_name(host: &str) -> String { host.chars().filter(|c| !c.is_control()).take(60).collect() }

/// Whether something lies where code looks for its modules first.
async fn hidden_module(sftp: &ssh_transport::sftp::SftpClient, what: &ordinary::Loaded) -> Result<Option<ordinary::Doubt>, String> {
    use super::loaded_code::{in_library, is_python, takes_a_place};
    use ssh_transport::sftp::{join_remote, EntryKind};
    let full = |path: String, home: &str| match path.strip_prefix('~') { Some(rest) => join_remote(home, rest.trim_start_matches('/')), None => path };
    let home = sftp.canonicalize(".").await.map_err(|e| e.to_string())?;
    let (folder, names) = match what {
        ordinary::Loaded::Data(path) => {
            let path = full(path.clone(), &home);
            let plain = sftp.lstat(&path).await.is_ok_and(|e| e.kind == EntryKind::File);
            return Ok((!plain).then(|| ordinary::Doubt::plain(format!("{path} is not an ordinary file, so Node could load code in its place"))));
        }
        ordinary::Loaded::Modules { folder, names } => (full(folder.clone(), &home), names),
    };
    if !sftp.exists(&folder).await.map_err(|e| e.to_string())? { return Ok(None); }
    let entries = sftp.list_dir(&folder).await.map_err(|e| format!("{folder}: {e}"))?;
    // An installed module that is not part of Python loads others Shibboleet does not know.
    let foreign = names.iter().any(|m| !in_library(m));
    for entry in entries {
        let name = entry.name;
        if name.contains('.') {
            if !(takes_a_place(&name, names) || foreign && is_python(&name)) { continue; }
        } else {
            // A folder is a module of its own only with this file in it.
            if entry.stat.kind == EntryKind::File || !foreign && !takes_a_place(&name, names) { continue; }
            let inside = sftp.list_dir(&join_remote(&folder, &name)).await.unwrap_or_default();
            if !inside.iter().any(|e| e.name.starts_with("__init__.")) { continue; }
        }
        return Ok(Some(ordinary::Doubt::plain(format!("Python would load {} before its own modules, and Shibboleet has not looked into that. python3 -I does not look in this folder", join_remote(&folder, &name)))));
    }
    Ok(None)
}

/// Whether the settings or hooks of the Git project around this folder start programs.
async fn git_doubt(sftp: &ssh_transport::sftp::SftpClient, folder: &str, works: bool, allowed: &[String]) -> Result<Option<ordinary::Doubt>, String> {
    use ssh_transport::sftp::{join_remote, EntryKind};
    const MOST: u64 = 128 * 1024;
    let Ok(mut at) = sftp.canonicalize(folder).await else { return Ok(None) };
    let entry = loop {
        let path = join_remote(&at, ".git");
        if let Ok(entry) = sftp.lstat(&path).await { break entry; }
        if at.len() < 2 { return Ok(None); }
        at = parent_remote(&at);
    };
    let mut home = join_remote(&at, ".git");
    match entry.kind {
        EntryKind::Directory => {}
        EntryKind::File => {
            let text = String::from_utf8_lossy(&sftp.read_file_up_to(&home, 4096).await.map_err(|e| e.to_string())?).into_owned();
            let Some(to) = text.trim().strip_prefix("gitdir:").map(str::trim) else { return Ok(Some(ordinary::Doubt::plain(format!("Shibboleet cannot read {home}")))) };
            let to = if to.starts_with('/') { to.to_owned() } else { join_remote(&at, to) };
            let real = sftp.canonicalize(&to).await.map_err(|e| e.to_string())?;
            // A worktree or a submodule belongs to the project it was made from.
            if let Some((main, _)) = real.split_once("/.git/worktrees/") { home = format!("{main}/.git"); }
            else if real.contains("/.git/modules/") { home = real; }
            else { return Ok(Some(ordinary::Doubt::plain(format!("{home} points to settings in another place ({real})")))); }
        }
        _ => return Ok(Some(ordinary::Doubt::plain(format!("{home} is a link to another place")))),
    }
    let config = sftp.read_file_up_to(&join_remote(&home, "config"), MOST).await.map_err(|e| format!("the settings of the Git project: {e}"))?;
    let mut all = config.clone();
    let mut why = super::programs::git_settings_doubt(&String::from_utf8_lossy(&config)).map(|setting| format!("the Git project {at} has the setting {setting}, which can start programs"));
    if works {
        let mut hooks: Vec<String> = sftp.list_dir(&join_remote(&home, "hooks")).await.unwrap_or_default().into_iter().map(|e| e.name).filter(|n| !n.ends_with(".sample") && !n.starts_with('.')).collect();
        hooks.sort();
        for name in &hooks {
            all.extend(name.as_bytes());
            all.extend(sftp.read_file_up_to(&join_remote(&join_remote(&home, "hooks"), name), MOST).await.map_err(|e| format!("the hook {name}: {e}"))?);
        }
        if why.is_none() && !hooks.is_empty() { why = Some(format!("the Git project {at} runs its own programs along with this ({})", hooks.join(", "))); }
    }
    let Some(why) = why else { return Ok(None) };
    let mark = ordinary::script_mark(&all);
    Ok((!allowed.contains(&mark)).then_some(ordinary::Doubt { why, offer: Offer::Program(mark), script: None }))
}

impl Core {
    fn shared(&self) -> Result<Arc<Self>, String> {
        lock(&self.self_ref).upgrade().ok_or_else(|| "Shibboleet is closing".into())
    }

    /// A session that can be worked in, or advice on how to get one.
    fn agent_session(&self, id: u64) -> Result<Arc<LiveSession>, String> {
        self.session(id).filter(|s| !s.closing.load(Ordering::Acquire) && !s.session.is_closed() && self.session_permit(s).sees())
            .ok_or_else(|| format!("session {id} is not connected; see get_overview for open sessions, or use connect"))
    }

    /// The same, for something that needs at least this much access.
    fn agent_session_for(&self, id: u64, least: AgentAccess, what: &str) -> Result<(Arc<LiveSession>, Permit), String> {
        let live = self.agent_session(id)?;
        let permit = self.session_permit(&live);
        permit.needs(least, what)?;
        Ok((live, permit))
    }

    pub(super) async fn agent_request(&self, request: AgentRequest) -> Result<Reply, String> {
        log::info!("agent request: {}", request.name());
        self.agent_answer(request).await.map_err(|e| format!("{EXPLAINED}{e}"))
    }

    async fn agent_answer(&self, request: AgentRequest) -> Result<Reply, String> {
        self.agent_limits()?;
        let open_while_paused = matches!(request, AgentRequest::Overview | AgentRequest::Profiles | AgentRequest::Tunnels | AgentRequest::Transfers | AgentRequest::Within { .. } | AgentRequest::GetAction { .. }
            | AgentRequest::CancelAction { .. } | AgentRequest::Progress { .. });
        if !open_while_paused && self.agents_paused() {
            return Err("agents are paused by the administrator; wait until they resume them in the Shibboleet window".into());
        }
        match request {
            AgentRequest::Within { profile, request } => Box::pin(with_limits(None, Some(profile), self.agent_answer(*request))).await,
            AgentRequest::Overview => Reply::data(&self.agent_overview()),
            AgentRequest::Profiles => Reply::data(&self.agent_profiles()?),
            AgentRequest::Tunnels => {
                Reply::data(&self.tunnel_infos(None).into_iter().filter(|t| self.sees_session(t.session_id)).collect::<Vec<_>>())
            }
            AgentRequest::Transfers => {
                Reply::data(&self.transfers.jobs().iter().filter(|j| self.sees_session(j.session_id)).map(super::transfers::transfer_info).collect::<Vec<_>>())
            }
            AgentRequest::Connect { profile, wait_seconds } => Reply::data(&self.agent_connect(&profile, wait_seconds).await?),
            AgentRequest::DiagnoseLogin { profile } => Reply::data(&self.diagnose_login(&profile)?),
            AgentRequest::Run { session_id, command, timeout_seconds, wait_seconds, reason, ask_first } => {
                Reply::data(&self.agent_run(session_id, command, timeout_seconds, wait_seconds, reason, ask_first).await?)
            }
            AgentRequest::ReadTerminal { session_id, view, lines, after, wait_for, wait_seconds } => {
                let shown = self.agent_read_terminal(session_id, view, lines, after, wait_for, wait_seconds).await?;
                self.agent_step(session_id, ActivityKind::Look, "Look at the terminal".into(), String::new());
                Reply::data(&shown)
            }
            AgentRequest::WriteTerminal { session_id, text } => Reply::data(&self.agent_write_terminal(session_id, text).await?),
            AgentRequest::GetAction { action_id, wait_seconds } => Reply::data(&self.wait_action(&action_id, seconds(wait_seconds, 0)).await?),
            AgentRequest::CancelAction { action_id } => {
                self.cancel_agent_action(&action_id, &self.agent_label())?;
                // A running command needs a moment to come back to its prompt.
                Reply::data(&self.wait_action(&action_id, Duration::from_secs(5)).await?)
            }
            AgentRequest::Files { session_id, file, reason } => Reply::data(&self.agent_files(session_id, file, reason).await?),
            AgentRequest::Tunnel { session_id, tunnel, reason } => Reply::data(&self.agent_tunnel(session_id, tunnel, reason)?),
            AgentRequest::Progress { session_id, message } => {
                let message: String = message.trim().chars().filter(|c| !c.is_control() || *c == '\n').take(2000).collect();
                if message.is_empty() {
                    return Err("the message is empty".into());
                }
                let session = session_id.and_then(|id| self.session(id)).filter(|s| self.session_permit(s).sees()).map(|s| (s.id, s.place()));
                self.add_step(Step {
                    agent: self.agent_label(), session, kind: ActivityKind::Message, text: message, reason: String::new(),
                    detail: String::new(), state: ActivityState::Done, action_id: None,
                });
                Reply::data(&ActionResult::completed("Message", "The administrator sees it in the Shibboleet window."))
            }
        }
    }

    /// Record something that is already done.
    fn agent_step(&self, session_id: u64, kind: ActivityKind, text: String, detail: String) {
        let host = self.session(session_id).map(|s| s.place()).unwrap_or_default();
        self.add_step(Step {
            agent: self.agent_label(), session: Some((session_id, host)), kind, text, reason: String::new(), detail,
            state: ActivityState::Done, action_id: None,
        });
    }

    fn agent_profiles(&self) -> Result<Vec<ProfileSummary>, String> {
        if !self.is_unlocked() {
            return Err(VAULT_LOCKED.into());
        }
        Ok(self.profile_infos()?.into_iter().filter_map(|p| {
            let permit = self.profile_permit(&p.name);
            permit.sees().then(|| ProfileSummary {
                address: format!("{}@{}:{}", p.user, p.host, p.port), access: access_name(permit.level).into(), name: p.name, auth_method: p.auth_method,
            })
        }).collect())
    }

    fn agent_overview(&self) -> Overview {
        let folders = lock(&self.agent_control).folders.clone();
        let sessions = self.sessions().iter().map(|s| (s, self.session_permit(s))).filter(|(_, permit)| permit.sees()).map(|(s, permit)| {
            let terminal = self.agent_terminal_id(s.id).and_then(|id| lock(&self.terminals).iter()
                .find(|t| t.id == id && !t.closed.load(Ordering::Acquire)).cloned());
            SessionOverview {
                session_id: s.id,
                profile: s.profile.name.clone(),
                endpoint: s.label(),
                access: access_name(permit.level).into(),
                only_folders: permit.folders,
                alive: !s.session.is_closed(),
                sudo_ready: self.has_sudo_password(&s.profile.name),
                shell_ready: terminal.as_ref().is_some_and(|t| t.agent.ready()),
                terminal_id: terminal.map(|t| t.id),
                open_folders: folders.get(&s.id).cloned().unwrap_or_default(),
            }
        }).collect();
        let mine = request_identity().and_then(|who| who.assistant);
        let open: Vec<(String, approvals::Entry)> = lock(&self.agent_approvals).entries()
            .filter(|(_, e)| e.status.open() && e.proposal.assistant == mine).map(|(id, e)| (id.to_owned(), e.clone())).collect();
        let open_actions = open.into_iter().filter(|(_, e)| self.sees_session(e.proposal.target.session_id)).map(|(id, e)| OpenAction {
            action_id: id,
            session_id: e.proposal.target.session_id,
            status: if e.status == approvals::Status::Pending { ActionState::PendingApproval } else { ActionState::Running },
            summary: e.proposal.summary.clone(),
        }).collect();
        Overview {
            vault_unlocked: self.is_unlocked(),
            agents_paused: self.agents_paused(),
            sessions,
            open_actions,
            login_questions: self.challenge_infos().into_iter().filter(|c| self.profile_permit(&c.profile).sees()).collect(),
            active_transfers: self.transfers.jobs().iter().filter(|j| !j.state.finished() && self.sees_session(j.session_id)).count() as u32,
            download_folder: self.agent_download_folder().display().to_string(),
        }
    }

    async fn agent_connect(&self, profile: &str, wait_seconds: Option<u64>) -> Result<ConnectResult, String> {
        let connected = |live: &LiveSession| ConnectResult {
            status: "connected".into(), session_id: Some(live.id), endpoint: Some(live.label()), questions: Vec::new(),
            message: format!("Use session_id {} in the other tools.", live.id),
        };
        let permit = self.profile_permit(profile);
        if let Some(live) = self.live_for(profile).filter(|_| permit.sees()) {
            return Ok(connected(&live));
        }
        if !self.is_unlocked() {
            return Err(VAULT_LOCKED.into());
        }
        if !permit.sees() {
            return Err(format!("could not connect to {profile}: there is no such profile; see list_profiles"));
        }
        permit.needs(AgentAccess::Read, "connecting to it")?;
        let core = self.shared()?;
        let mut done = {
            let mut state = lock(&self.agent_control);
            state.logins.retain(|_, login| login.borrow().is_none());
            if let Some(login) = state.logins.get(profile) {
                login.clone()
            } else {
                // The login goes on while the agent asks again, so the person
                // has time to answer its questions.
                let (report, login) = tokio::sync::watch::channel(None);
                state.logins.insert(profile.to_owned(), login.clone());
                let name = profile.to_owned();
                self.rt.spawn(with_identity(request_identity(), async move {
                    let step = core.add_step(Step {
                        agent: core.agent_label(), session: None, kind: ActivityKind::Login, text: format!("Connect to {name}"),
                        reason: String::new(), detail: String::new(), state: ActivityState::Running, action_id: None,
                    });
                    let result = core.login(&name, None).await.map(|live| live.id);
                    match &result {
                        Ok(_) => lock(&core.agent_activity).set(step, ActivityState::Done, None),
                        Err(e) => lock(&core.agent_activity).set(step, ActivityState::Failed, Some(e.clone())),
                    }
                    core.repaint();
                    let _ = report.send(Some(result));
                }));
                login
            }
        };
        let until = tokio::time::Instant::now() + seconds(wait_seconds, 30);
        loop {
            if let Some(result) = done.borrow().clone() {
                let id = result.map_err(|e| format!("could not connect to {profile}: {e}. diagnose_login may help"))?;
                return Ok(connected(&*self.agent_session(id)?));
            }
            tokio::select! {
                changed = done.changed() => if changed.is_err() { return Err("the login was interrupted".into()); },
                _ = tokio::time::sleep_until(until) => {
                    let questions: Vec<_> = self.challenge_infos().into_iter().filter(|c| c.profile == profile).collect();
                    let message = if questions.is_empty() {
                        "Still connecting. Call connect again to keep waiting."
                    } else {
                        "The administrator has to answer a question in the Shibboleet window. You cannot answer it. Call connect again to keep waiting."
                    };
                    return Ok(ConnectResult {
                        status: if questions.is_empty() { "connecting" } else { "waiting_for_person" }.into(),
                        session_id: None, endpoint: None, questions, message: message.into(),
                    });
                }
            }
        }
    }

    fn diagnose_login(&self, name: &str) -> Result<LoginDiagnosis, String> {
        if !self.is_unlocked() {
            return Err(brossh_control::agent::VAULT_LOCKED.into());
        }
        let profile = self.profile_infos()?.into_iter().find(|p| p.name == name && self.profile_permit(name).sees())
            .ok_or_else(|| format!("there is no profile named '{name}'; see list_profiles"))?;
        let mut checks = Vec::new();
        let mut check = |what: &str, state: &str, detail: String| checks.push(DiagnosisCheck { what: what.into(), state: state.into(), detail });
        let mut advice = "Call connect to try again, and read the error it returns.";
        check("Address", "ok", format!("{}@{}:{}, authentication: {}", profile.user, profile.host, profile.port, profile.auth_method));
        if let Some(live) = self.live_for(name) {
            check("Session", "ok", format!("already connected as session {}", live.id));
            advice = "It is connected. Use the session.";
        } else {
            use vault_core::ProfileAttemptOutcome as O;
            let attempt = self.with_vault(|vault| {
                let record = vault.get_profile_record(name).map_err(|e| e.to_string())?;
                vault.get_profile_attempt(&record.id).map_err(|e| e.to_string())
            })?;
            match attempt {
                None => check("Last attempt", "unknown", "never connected from here".into()),
                Some(attempt) => {
                    let when = chrono::DateTime::from_timestamp(attempt.attempted_at as i64, 0).map(|t| t.to_rfc3339()).unwrap_or_default();
                    let (state, detail, next) = match attempt.outcome {
                        O::Connected => ("ok", "connected", advice),
                        O::AuthenticationRejected => ("problem", "the server refused the login", "The user name, password or key is wrong. The administrator has to correct the profile."),
                        O::TransportFailed => ("problem", "no connection to the server", "Check the address, the port, and whether the server and network are up."),
                        O::HostKeyRejected => ("problem", "the host key was not accepted", "The administrator has to check the host key fingerprint in the Shibboleet window."),
                        O::Cancelled => ("problem", "the login was cancelled", "Ask the administrator before trying again."),
                    };
                    advice = next;
                    check("Last attempt", state, format!("{detail}, {when}"));
                }
            }
        }
        let known = lock(&self.known_hosts).fingerprints(&profile.host, profile.port);
        match known.first() {
            Some(print) => check("Host key", "ok", format!("known: {print}")),
            None => check("Host key", "unknown", "never accepted; the administrator will be asked on the first connection".into()),
        }
        match (profile.auth_method.as_str(), &profile.key_id, &profile.key_name) {
            ("publickey", None, _) => check("Key", "problem", "the profile uses a key, but none is chosen".into()),
            ("publickey", Some(id), key) => {
                let key = key.as_deref().unwrap_or("unnamed");
                match self.key_is_encrypted(id).map(|encrypted| encrypted && !self.key_is_unlocked(id)) {
                    Ok(true) => {
                        advice = "The administrator has to unlock the key in the Shibboleet window.";
                        check("Key", "problem", format!("'{key}' is locked"));
                    }
                    Ok(false) => check("Key", "ok", format!("'{key}' can be used")),
                    Err(_) => check("Key", "problem", format!("'{key}' cannot be read")),
                }
            }
            _ => {}
        }
        let (_, preferences) = self.get_profile_preferences(name)?;
        match self.proxy_for_connect(name, &preferences) {
            Ok(None) => {}
            Ok(Some(proxy)) => check("Proxy", "unknown", format!("connects through {}:{}", proxy.host, proxy.port)),
            Err(_) => check("Proxy", "problem", "the proxy settings cannot be used".into()),
        }
        let waiting = self.challenge_infos().iter().filter(|c| c.profile == name).count();
        if waiting > 0 {
            advice = "The administrator has to answer the login question in the Shibboleet window.";
            check("Login question", "problem", "a question is open in the Shibboleet window".into());
        }
        Ok(LoginDiagnosis { profile: name.into(), checks, advice: advice.into() })
    }

    async fn agent_run(&self, session_id: u64, command: String, timeout: Option<u64>, wait: Option<u64>, reason: Option<String>, ask_first: bool) -> Result<ActionResult, String> {
        if command.trim().is_empty() || command.len() > MAX_COMMAND || command.contains('\0') {
            return Err("the command is empty or longer than 32 KiB".into());
        }
        let live = self.agent_session(session_id)?;
        if let Some(program) = command_risk::draws_on_screen(&command) {
            return Err(format!("{program} waits for keys and would block the terminal. Use a command that prints and ends (cat, head, ps, journalctl --no-pager), or write_terminal"));
        }
        if self.interactive.load(Ordering::Acquire) {
            self.ensure_agent_terminal(live.id, &self.agent_epoch()?.child_token()).await?;
            self.know_the_place(&live).await;
        }
        let judged = self.agent_verdict(&live, &command).await;
        let (basis, scripts) = (judged.basis, judged.scripts);
        let (danger, offer) = match judged.verdict {
            Verdict::Ask(doubt) => (Some(doubt.why), doubt.offer),
            Verdict::Run => (None, Offer::Nothing),
            Verdict::Refuse(why) => return Err(why),
        };
        let ask = danger.is_some() || ask_first;
        let mut words = agent_words(reason);
        if words.is_empty() && ask && danger.is_none() { words = "The agent wants your decision first.".into(); }
        let reason = question(&words, danger.into_iter().chain(self.sudo_warning(&live, &command, scripts).filter(|_| ask)));
        if ask && !self.interactive.load(Ordering::Acquire) {
            return Err(agent::not_queued(&reason, "approval requires the Shibboleet GUI"));
        }
        let (folder, program) = match offer {
            Offer::Folder(folder) => (Some(folder), None),
            Offer::Program(program) => (None, Some(program)),
            Offer::Nothing => (None, None),
        };
        let new = NewAction {
            folder, program, basis: Some(approvals::Basis::Command(basis)), place: self.folder_of_agent(&live),
            timeout_secs: Some(timeout.unwrap_or(DEFAULT_TIMEOUT).clamp(1, 3600)),
            ..NewAction::new(live.id, AgentAction::Command { command }, reason)
        };
        self.agent_submit(live, new, ask, if ask { wait.unwrap_or(0) } else { wait.unwrap_or(DEFAULT_WAIT) }).await
    }

    /// Queue an action for the person, or start it, and wait for a while.
    async fn agent_submit(&self, live: Arc<LiveSession>, new: NewAction, ask: bool, wait: u64) -> Result<ActionResult, String> {
        let wait = Duration::from_secs(wait);
        let id = self.add_agent_action(new, ask)?;
        if ask {
            return self.wait_action(&id, wait).await;
        }
        let cancel = self.agent_epoch()?.child_token();
        let proposal = lock(&self.agent_approvals).get(&id).map(|e| e.proposal.clone()).ok_or("the action is gone")?;
        self.shared()?.start_agent_action(&id, live, proposal, cancel);
        let mut stop = StopOnDrop { core: self, id: Some(&id) };
        let result = self.wait_action(&id, wait).await;
        stop.id = None;
        result
    }

    async fn agent_read_terminal(&self, session_id: u64, view: TerminalView, lines: Option<u32>, after: Option<u64>, wait_for: Option<String>, wait: Option<u64>) -> Result<TerminalText, String> {
        let live = self.session(session_id).filter(|s| self.session_permit(s).sees())
            .ok_or_else(|| format!("there is no session {session_id}; see get_overview"))?;
        let terminal = match self.existing_agent_terminal(live.id) {
            Some(terminal) => terminal,
            None => {
                self.session_permit(&live).needs(AgentAccess::Read, "opening a terminal, and there is none to look at")?;
                let cancel = self.agent_epoch()?.child_token();
                self.ensure_agent_terminal(live.id, &cancel).await?;
                self.existing_agent_terminal(live.id).ok_or("the terminal was closed again")?
            }
        };
        let wait_for = wait_for.filter(|t| !t.is_empty());
        let until = tokio::time::Instant::now() + seconds(wait, if wait_for.is_some() { 30 } else { 0 });
        let lines = lines.unwrap_or(200).clamp(1, 5000) as usize;
        // What was read last and how it looks without secrets.
        let mut cleaned: Option<(String, String)> = None;
        loop {
            let (all, cursor, lost) = {
                let log = lock(&live.transcript);
                let (text, lost) = log.since(after.unwrap_or(0));
                (text.to_owned(), log.position(), lost)
            };
            let screen = terminal.screen_text();
            let raw = if view == TerminalView::Screen { screen } else { all };
            if cleaned.as_ref().is_none_or(|(seen, _)| *seen != raw) {
                let shown = redact::for_agent(&raw);
                cleaned = Some((raw, shown));
            }
            // Waiting for a text must not tell whether a hidden one is there.
            let source = cleaned.as_ref().map(|(_, shown)| shown.as_str()).unwrap_or_default();
            let found = wait_for.as_ref().map(|wanted| source.contains(wanted.as_str()));
            let ready = terminal.agent.ready();
            let closed = terminal.closed.load(Ordering::Acquire);
            if found.unwrap_or(ready) || closed || tokio::time::Instant::now() >= until {
                let total = source.lines().count();
                let start = total.saturating_sub(lines);
                let text = source.lines().skip(start).collect::<Vec<_>>().join("\n");
                return Ok(TerminalText {
                    terminal_id: terminal.id.clone(), view, text, cursor, shell_ready: ready, found,
                    truncated: start > 0 || view == TerminalView::History && lost,
                });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn agent_write_terminal(&self, session_id: u64, text: String) -> Result<ActionResult, String> {
        if text.is_empty() || text.len() > MAX_COMMAND || text.contains('\0') {
            return Err("the text is empty or longer than 32 KiB".into());
        }
        let (live, permit) = self.agent_session_for(session_id, AgentAccess::Confirm, "typing into the terminal")?;
        let cancel = self.agent_epoch()?.child_token();
        let terminal = self.ensure_agent_terminal(live.id, &cancel).await?;
        let shown: String = text.chars().map(|c| match c {
            '\r' | '\n' => '\u{23ce}',
            c if c.is_control() => '\u{b7}',
            c => c,
        }).take(200).collect();
        match self.agent_terminal_input(&terminal.id, text, permit.typing_waits())? {
            Some((_, id)) => self.action_state(&id),
            None => {
                self.agent_step(live.id, ActivityKind::Terminal, format!("Type {shown}"), String::new());
                Ok(ActionResult::completed("Typed into the terminal", "Written. Use read_terminal to see what happened."))
            }
        }
    }

    async fn agent_files(&self, session_id: u64, file: FileOp, reason: Option<String>) -> Result<FileReply, String> {
        let (live, permit) = self.agent_session_for(session_id, AgentAccess::Read, "its files")?;
        if agent_files::changes_server(&file) {
            permit.needs(AgentAccess::Confirm, "changing files")?;
        }
        self.agent_stays_inside(&live, &file, &permit.folders).await?;
        if !agent_files::is_change(&file) {
            let (reply, said, place) = self.agent_look(&live, &file).await?;
            self.agent_step(live.id, ActivityKind::Look, said, String::new());
            self.notify(UiEvent::AgentFiles { session_id, folder: place.folder, item: place.item, changed: false });
            return Ok(reply);
        }
        let prepared = self.agent_prepare(&live, &file).await?;
        if let Some(nothing) = prepared.nothing {
            return Ok(ActionResult::completed(prepared.summary, format!("Nothing to do: {nothing}.")).into());
        }
        let folders = lock(&self.agent_control).folders.get(&live.id).cloned().unwrap_or_default();
        let ask = !(prepared.harmless || prepared.covered_by(&folders));
        if ask {
            permit.needs(AgentAccess::Confirm, "this, because it needs a decision")?;
        }
        let reason = agent_words(reason);
        let compare = matches!(prepared.op, FileOp::Sync { dry_run: true, .. });
        let folder = prepared.folder();
        let new = NewAction {
            summary: prepared.summary,
            reason: if ask && reason.is_empty() { "The agent gave no reason.".into() } else { reason },
            preview: Some(prepared.preview),
            basis: Some(approvals::Basis::Files(prepared.basis)),
            folder,
            ..NewAction::new(live.id, AgentAction::Files { file: prepared.op }, String::new())
        };
        let mut done = self.agent_submit(live, new, ask, if ask { 0 } else { DEFAULT_WAIT }).await?;
        if compare && done.status == ActionState::Completed {
            if let Ok(plan) = serde_json::from_str(&done.message) {
                done.message = "Compared; nothing was changed.".into();
                return Ok(FileReply { plan: Some(plan), ..FileReply::default() });
            }
        }
        Ok(done.into())
    }

    fn agent_tunnel(&self, session_id: u64, tunnel: TunnelOp, reason: Option<String>) -> Result<ActionResult, String> {
        let (live, _) = self.agent_session_for(session_id, AgentAccess::Confirm, "opening or closing tunnels")?;
        let mut notes = Vec::new();
        match &tunnel {
            TunnelOp::Open { direction, bind_address, .. } => {
                rule_of(&tunnel)?;
                if everywhere(bind_address) {
                    let side = if direction.eq_ignore_ascii_case("remote") { "the server" } else { "this computer" };
                    notes.push(format!("Other computers that can reach {side} will be able to use this tunnel."));
                }
            }
            TunnelOp::Close { tunnel_id } => {
                let forwards = lock(&live.forwards);
                let forward = forwards.iter().find(|f| &f.id == tunnel_id).ok_or_else(|| format!("session {session_id} has no tunnel {tunnel_id}; see list_tunnels"))?;
                notes.push(format!("Tunnel: {}", forward.rule));
            }
        }
        let reason = Some(agent_words(reason)).filter(|r| !r.is_empty()).unwrap_or_else(|| "The agent gave no reason.".into());
        let new = NewAction {
            preview: Some(ActionPreview { notes, ..ActionPreview::default() }),
            ..NewAction::new(live.id, AgentAction::Tunnel { tunnel }, reason)
        };
        let id = self.add_agent_action(new, true)?;
        self.action_state(&id)
    }

    /// Remote folders the person opened, with their session.
    /// Where a command of an agent would run, and what the person allowed there.
    pub(super) fn agent_place(&self, live: &LiveSession) -> Place {
        let login = live.session.options().user.clone();
        let known = live.identity.get().cloned().flatten();
        let root = login == "root" || known.as_ref().is_some_and(|(uid, _)| *uid == 0);
        let mut place = Place { root, home: root.then(|| "/root".to_owned()), ..Place::default() };
        if let Some(terminal) = self.existing_agent_terminal(live.id) {
            let seen = terminal.agent.place();
            place.lost = seen.lost;
            place.home = seen.home.or(place.home);
            // The prompt can show the folder with its links or be an old one, because it is only
            // read while the tab is drawn. So it counts only if the shell itself has not said it.
            let prompt = lock(&terminal.folder).clone().filter(|f| f.starts_with(['/', '~'])).map(|f| match (&place.home, f.strip_prefix('~')) {
                (Some(home), Some(rest)) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
                _ => f,
            }).filter(|f| seen.folder.is_none() || seen.lost && Some(f) != seen.shown_folder.as_ref() && Some(f) != seen.folder.as_ref());
            place.cwd.extend(seen.folder);
            place.cwd.extend(prompt);
            if let Some((uid, host)) = seen.who {
                place.root = uid == 0;
                if known.is_some_and(|(_, own)| own != host) { place.foreign = Some(host); }
            }
            // The person may have become root, or have gone to another computer.
            if place.lost { place.root = true; }
        }
        if place.foreign.is_some() { return Place { lost: true, root: true, cwd: Vec::new(), ..place }; }
        let control = lock(&self.agent_control);
        place.folders = control.folders.get(&live.id).cloned().unwrap_or_default();
        place.allowed = control.programs.get(&live.id).cloned().unwrap_or_default();
        *lock(&place.code) = control.code.get(&live.id).cloned().unwrap_or_default();
        place
    }

    /// The folder of the shell an agent works in, as far as it is known.
    pub(super) fn folder_of_agent(&self, live: &LiveSession) -> Option<String> {
        let place = self.agent_place(live);
        if place.lost { return None; }
        match place.cwd.as_slice() { [] => Some("~".into()), [one] => Some(one.clone()), _ => None }
    }

    /// Whether a command may run now. Scripts it starts are read first.
    pub(super) async fn agent_verdict(&self, live: &LiveSession, command: &str) -> Judged {
        let place = self.agent_place(live);
        let here = Place { code: Default::default(), ..place.clone() };
        let code = place.code.clone();
        // Only what the shell itself said: the picture of a tab can come later than the question.
        let told = self.existing_agent_terminal(live.id).and_then(|terminal| terminal.agent.place().folder);
        let mut basis = Basis { place: format!("{told:?} {:?} {:?} {}", place.lost, place.foreign, place.root), scripts: Vec::new() };
        let folder = place.cwd.clone();
        let mut scripts = Vec::new();
        // A decision about npm test is one about the code that is there now.
        if super::command_risk::all_words(command).iter().flatten().any(|word| ordinary::PROJECT.contains(&super::command_risk::basename(word))) {
            for code in place.code() { basis.add(&code.mark, true); }
        }
        let verdict = self.judge_with_files(live, command, place, &mut basis, &mut scripts).await;
        if matches!(verdict, Verdict::Ask(_)) { self.look_for_root(live, command, here, &mut basis, &mut scripts).await; }
        self.trace("verdict", || {
            let (said, why) = match &verdict { Verdict::Run => ("run", None), Verdict::Ask(doubt) => ("ask", Some(doubt.why.clone())), Verdict::Refuse(why) => ("refuse", Some(why.clone())) };
            serde_json::json!({"session": live.id, "server": live.place(), "command": command, "folder": format!("{folder:?}"), "said": said, "why": why})
        });
        let code = std::mem::take(&mut *lock(&code));
        Judged { verdict, basis, scripts, code }
    }

    /// The first doubt ends the judgement, but the person decides about all of the command. So
    /// look into every script that calls sudo: its calls belong to the command. And neither such a
    /// script nor one that root runs may change before the command starts. What the command itself
    /// does to a script that root runs is a part of it: git pull && sudo ./install.sh
    async fn look_for_root(&self, live: &LiveSession, command: &str, place: Place, basis: &mut Basis, scripts: &mut Vec<Script>) {
        const MOST: usize = 4;
        if place.lost || place.foreign.is_some() { return; }
        let folders = if place.cwd.is_empty() { place.home.iter().cloned().collect() } else { place.cwd };
        let named = super::sudo_sites::named(command, folders, place.home);
        let saved = !place.root && self.has_sudo_password(&live.profile.name);
        for script in named.into_iter().filter(|n| n.by_root || saved).take(MOST) {
            if let Some(text) = script.text {
                // The command brings it along, so there is nothing that could change before it starts.
                if script.by_root || !super::sudo_sites::calls_sudo(&text) { continue; }
                scripts.retain(|s| s.path != script.path);
                scripts.push(Script { word: script.word, real: script.path.clone(), path: script.path, mark: ordinary::script_mark(text.as_bytes()), text, allowed: false });
                continue;
            }
            if scripts.iter().any(|s| s.word == script.word && s.path == script.path) { continue; }
            let Ok((content, real)) = self.read_script(live, &script.path).await else { continue };
            let mark = ordinary::script_mark(&content);
            if script.by_root { basis.add(&mark, true); continue; }
            if scripts.iter().any(|s| s.real == real) { continue; }
            let Ok(text) = String::from_utf8(content) else { continue };
            if !super::sudo_sites::calls_sudo(&text) { continue; }
            basis.add(&mark, true);
            let allowed = place.allowed.contains(&mark);
            scripts.push(Script { word: script.word, path: script.path, real, mark, text, allowed });
        }
    }

    async fn judge_with_files(&self, live: &LiveSession, command: &str, mut place: Place, basis: &mut Basis, scripts: &mut Vec<Script>) -> Verdict {
        const MOST_SCRIPTS: usize = 4;
        let permit = self.session_permit(live);
        // What the scripts would write counts as well.
        let mut by_scripts = Vec::new();
        loop {
            let mut doubt = match permit.judge(command, &place) {
                Verdict::Ask(doubt) => doubt,
                Verdict::Run => return match self.led_astray(live, &place, by_scripts).await { Some(doubt) => Verdict::Ask(doubt), None => Verdict::Run },
                verdict => return verdict,
            };
            if let (Some(host), true) = (&place.foreign, doubt.script.is_some()) {
                return Verdict::Ask(ordinary::Doubt::plain(format!("the terminal is on another computer now ({}), where Shibboleet cannot look into scripts", display_name(host))));
            }
            let Some(script) = doubt.script.take().filter(|_| place.looked_into.len() < MOST_SCRIPTS) else { return Verdict::Ask(doubt) };
            let (content, real) = match self.read_script(live, &script.path).await {
                Ok(found) => found,
                Err(why) => { doubt.why = format!("{}: {why}", doubt.why); return Verdict::Ask(doubt); }
            };
            let folder = parent_remote(&real);
            let mark = ordinary::script_mark(&content);
            let text = std::str::from_utf8(&content).ok();
            basis.add(&mark, text.is_some_and(super::sudo_sites::calls_sudo) && self.has_sudo_password(&live.profile.name));
            let allowed = place.allowed.contains(&mark);
            scripts.push(Script { word: script.word.clone(), path: script.path.clone(), real, mark: mark.clone(), text: text.unwrap_or_default().to_owned(), allowed });
            if let Some(text) = text {
                let runner = ordinary::runner_of(text, &script.runner);
                // The person knows what an allowed script loads, but not what lies in its way.
                place.loads_from(super::programs::interpreter(&runner).unwrap_or(&runner), if allowed { "import re" } else { text }, &folder);
            }
            if !allowed {
                let there = script.place(&place);
                let found = match text {
                    None => Some("it is a program, not a text".to_owned()),
                    Some(text) => ordinary::doubt_in_script(text, &script.runner, &there).map(|d| d.why),
                };
                by_scripts.extend(there.take_written());
                if let Some(why) = found {
                    return Verdict::Ask(ordinary::Doubt { why: format!("Shibboleet looked into {}: {why}", script.path), offer: Offer::Program(mark), script: None });
                }
            }
            place.looked_into.push(script.word);
        }
    }

    /// Links on the way of a written file can lead out of the folders that are allowed.
    async fn led_astray(&self, live: &LiveSession, place: &Place, by_scripts: Vec<(String, ordinary::How)>) -> Option<ordinary::Doubt> {
        const MOST_FILES: usize = 40;
        let mut files = by_scripts;
        files.extend(place.take_written());
        let loaded = place.take_loaded();
        files.retain(|(path, _)| !path.starts_with("/dev/"));
        files.dedup();
        if files.iter().all(|(_, how)| *how == ordinary::How::Absent) && !place.lost { files.sort_by(|a, b| a.0.cmp(&b.0)); files.dedup(); }
        if files.is_empty() && loaded.is_empty() { return None; }
        if let Some(host) = &place.foreign { return Some(ordinary::Doubt::plain(format!("the terminal is on another computer now ({}), where nothing was allowed", display_name(host)))); }
        if files.len() > MOST_FILES { return Some(ordinary::Doubt::plain("it changes too many files to look at each of them")); }
        let look = async {
            let sftp = live.session.sftp().await.map_err(|e| e.to_string())?;
            let mut found = None;
            let mut seen: HashMap<String, String> = HashMap::new();
            for what in &loaded {
                found = hidden_module(&sftp, what).await?;
                if found.is_some() { break; }
            }
            for (path, how) in if found.is_some() { Vec::new() } else { files } {
                let full = match path.strip_prefix('~') {
                    Some(rest) => ssh_transport::sftp::join_remote(&sftp.canonicalize(".").await.map_err(|e| e.to_string())?, rest.trim_start_matches('/')),
                    None => path.clone(),
                };
                if matches!(how, ordinary::How::Project | ordinary::How::ProjectWork) {
                    if let Some(doubt) = git_doubt(&sftp, &full, how == ordinary::How::ProjectWork, &place.allowed).await? { found = Some(doubt); break; }
                    continue;
                }
                if how == ordinary::How::Absent {
                    if sftp.stat(&full).await.is_ok() {
                        found = Some(ordinary::Doubt::plain(if full.ends_with("/HEAD") { format!("{} looks like a Git project without a .git folder, whose settings can start programs", parent_remote(&full)) } else if full.ends_with(".py") { format!("it would run {full}, and Shibboleet has not looked into that") } else { format!("{full} is a file or folder, so this may throw away changes in it. git switch only takes branches") }));
                        break;
                    }
                    continue;
                }
                let globbed = full.split('/').position(|part| part.contains(['*', '?', '[']));
                let fixed = globbed.map_or_else(|| full.clone(), |n| full.split('/').take(n).collect::<Vec<_>>().join("/"));
                // The nearest folder that exists already, and the rest as written.
                let (mut folder, mut rest) = if globbed.is_some() { (fixed, "/x".to_owned()) } else { (parent_remote(&fixed), format!("/{}", name_of(&fixed))) };
                let real = loop {
                    if let Some(real) = seen.get(&folder) { break real.clone(); }
                    if sftp.stat(&folder).await.is_ok() {
                        let real = sftp.canonicalize(&folder).await.map_err(|e| e.to_string())?;
                        seen.insert(folder.clone(), real.clone());
                        break real;
                    }
                    if folder.len() < 2 { break folder; }
                    rest = format!("/{}{rest}", name_of(&folder));
                    folder = parent_remote(&folder);
                };
                let mut goal = format!("{}{rest}", real.trim_end_matches('/'));
                if globbed.is_none() && sftp.lstat(&goal).await.is_ok_and(|e| e.kind == ssh_transport::sftp::EntryKind::Symlink) {
                    match sftp.canonicalize(&goal).await {
                        Ok(real) => goal = real,
                        Err(_) => { found = Some(ordinary::Doubt::plain(format!("{path} is a link, and Shibboleet cannot tell where it leads"))); break; }
                    }
                }
                if goal != full && goal != path {
                    if let Some(doubt) = place.leads_to(&goal, how) { found = Some(ordinary::Doubt { why: format!("{path} is really {goal}: {}", doubt.why), ..doubt }); break; }
                }
            }
            let _ = sftp.close().await;
            Ok::<_, String>(found)
        };
        match tokio::time::timeout(Duration::from_secs(15), look).await {
            Ok(Ok(found)) => found,
            // Without SFTP there is no way to know.
            Ok(Err(why)) => Some(ordinary::Doubt::plain(format!("Shibboleet could not check where the files are: {why}"))),
            Err(_) => Some(ordinary::Doubt::plain("Shibboleet could not check where the files are in time")),
        }
    }

    pub(super) async fn command_verdict(&self, profile: &str, command: &str) -> Verdict {
        match self.live_for(profile) {
            Some(live) => {
                self.know_the_place(&live).await;
                self.agent_verdict(&live, command).await.verdict
            }
            None => self.profile_permit(profile).judge(command, &Place::default()),
        }
    }

    /// The content of a script, and where it is without links.
    pub(super) async fn read_script(&self, live: &LiveSession, path: &str) -> Result<(Vec<u8>, String), String> {
        const MOST: u64 = 256 * 1024;
        let read = async {
            let sftp = live.session.sftp().await.map_err(|e| e.to_string())?;
            let result = async {
                let full = match path.strip_prefix('~') {
                    Some(rest) => ssh_transport::sftp::join_remote(&sftp.canonicalize(".").await.map_err(|e| e.to_string())?, rest.trim_start_matches('/')),
                    None => path.to_owned(),
                };
                let entry = sftp.stat(&full).await.map_err(|e| e.to_string())?;
                if entry.kind != ssh_transport::sftp::EntryKind::File { return Err("it is not an ordinary file".to_owned()); }
                if entry.size > MOST { return Err("it is too long to look into".to_owned()); }
                let real = sftp.canonicalize(&full).await.map_err(|e| e.to_string())?;
                Ok((sftp.read_file_up_to(&full, MOST).await.map_err(|e| e.to_string())?, real))
            }.await;
            let _ = sftp.close().await;
            result
        };
        tokio::time::timeout(Duration::from_secs(10), read).await.map_err(|_| "the server did not send it in time".to_owned())?
    }

    /// Programs the person allowed for the rest of a session. Scripts are shown as such.
    pub fn agent_programs(&self) -> Vec<(u64, String)> {
        let mut all: Vec<_> = lock(&self.agent_control).programs.iter().flat_map(|(id, names)| names.iter().map(|n| (*id, n.clone()))).collect();
        all.sort();
        all
    }

    pub fn allow_agent_program(&self, session_id: u64, program: &str) {
        self.trace("person_allowed_program", || serde_json::json!({"session": session_id, "program": program}));
        let mut state = lock(&self.agent_control);
        let programs = state.programs.entry(session_id).or_default();
        if !programs.iter().any(|p| p == program) { programs.push(program.to_owned()); }
        drop(state);
        self.repaint();
    }

    pub fn forbid_agent_program(&self, session_id: u64, program: &str) {
        if let Some(programs) = lock(&self.agent_control).programs.get_mut(&session_id) { programs.retain(|p| p != program); }
        self.repaint();
    }

    pub fn agent_folders(&self) -> Vec<(u64, String)> {
        let mut all: Vec<_> = lock(&self.agent_control).folders.iter()
            .flat_map(|(id, folders)| folders.iter().map(|f| (*id, f.clone()))).collect();
        all.sort();
        all
    }

    /// The person lets agents change files inside this folder without asking,
    /// until the session ends or the person takes it back.
    pub fn allow_agent_folder(self: &Arc<Self>, session_id: u64, folder: &str) {
        self.trace("person_allowed_folder", || serde_json::json!({"session": session_id, "folder": folder}));
        let (core, folder) = (self.clone(), folder.to_owned());
        self.rt.spawn(async move {
            let result = async {
                let live = core.agent_session(session_id)?;
                let real = core.grantable_folder(&live, &folder).await?;
                // The person agreed to the folder that was shown, not to one a link leads to.
                let shown = folder.trim_end_matches('/');
                if real != shown && shown.starts_with('/') { return Err(format!("{shown} leads to {real}; open that folder if you mean it")); }
                Ok(real)
            }.await;
            match result {
                Ok(folder) => {
                    let mut state = lock(&core.agent_control);
                    let folders = state.folders.entry(session_id).or_default();
                    if !folders.contains(&folder) { folders.push(folder.clone()); }
                    drop(state);
                    core.info(format!("Agents may now change files in {folder} without asking. Deleting and uploading still need your decision."));
                }
                Err(e) => core.error(format!("The folder was not opened for agents: {e}")),
            }
            core.repaint();
        });
    }

    pub fn close_agent_folder(&self, session_id: u64, folder: &str) {
        if let Some(folders) = lock(&self.agent_control).folders.get_mut(&session_id) {
            folders.retain(|f| f != folder);
        }
        self.repaint();
    }

    /// The person takes back one change from the activity list.
    pub fn undo_agent_change(self: &Arc<Self>, step: u64) {
        let core = self.clone();
        self.rt.spawn(async move {
            let result = async {
                let (undo, session) = lock(&core.agent_activity).get(step)
                    .and_then(|s| Some((s.undo.clone()?, s.session_id?)))
                    .ok_or("this change cannot be undone any more")?;
                let live = core.agent_session(session).map_err(|_| "the session is closed; connect again and restore the file by hand".to_owned())?;
                core.undo_file_change(&live, &undo).await
            }.await;
            match result {
                Ok(text) => {
                    lock(&core.agent_activity).clear_undo(step);
                    core.info(text);
                }
                Err(e) => core.error(format!("Not undone: {e}")),
            }
            core.repaint();
        });
    }
}

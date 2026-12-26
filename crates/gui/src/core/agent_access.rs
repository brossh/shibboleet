//! What each agent may do, and where.
//!
//! Two limits apply together: the one of the server (kept in its profile) and
//! the one of the access token the agent uses. The common token belongs to
//! nobody in particular. A named assistant has a token of its own, so its limits
//! and its name cannot be borrowed by another program that calls itself the same.

use super::command_risk::Risk;
use super::ordinary::{self, Doubt, Place};
use super::*;
use brossh_control::events::{request_identity, Origin, RequestIdentity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
pub use vault_core::AgentAccess;

/// How often ended permissions are looked for while something still runs.
const EXPIRY_CHECK: Duration = Duration::from_secs(5);
const MAX_ASSISTANTS: usize = 100;

pub fn access_name(level: AgentAccess) -> &'static str {
    match level {
        AgentAccess::Hidden => "hidden",
        AgentAccess::Watch => "watch",
        AgentAccess::Read => "read",
        AgentAccess::Confirm => "confirm",
        AgentAccess::Work => "work",
    }
}

/// The limits of one access token.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub level: AgentAccess,
    /// Profile IDs. `None` means every server.
    pub servers: Option<Vec<String>>,
    /// Folders on the servers. Empty means everywhere.
    pub folders: Vec<String>,
    /// Unix time after which the token opens nothing.
    pub expires_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assistant {
    pub id: String,
    pub name: String,
    /// SHA-256 of the token. The token itself is shown once and not kept.
    digest: String,
    pub created_at: u64,
    #[serde(flatten)]
    pub limits: Limits,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Assistants {
    /// For the common token and programs on this computer.
    pub common: Limits,
    pub named: Vec<Assistant>,
}

/// What may be done on one server by whoever sent the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Permit {
    pub level: AgentAccess,
    pub folders: Vec<String>,
}

pub(super) enum Verdict {
    Run,
    /// Wait for the person; the reason is shown to them.
    Ask(Doubt),
    Refuse(String),
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Limits {
    pub fn ended(&self) -> bool {
        self.expires_at.is_some_and(|end| end <= now())
    }
}

impl Permit {
    const NOTHING: Self = Self { level: AgentAccess::Hidden, folders: Vec::new() };

    pub fn sees(&self) -> bool {
        self.level > AgentAccess::Hidden
    }

    /// Refuse with words the agent can pass on.
    pub fn needs(&self, least: AgentAccess, what: &str) -> Result<(), String> {
        if self.level >= least {
            return Ok(());
        }
        let given = match self.level {
            AgentAccess::Hidden => "no access to this server",
            AgentAccess::Watch => "leave only to watch this server",
            AgentAccess::Read => "leave only to look around on this server",
            AgentAccess::Confirm | AgentAccess::Work => "limited access to this server",
        };
        Err(format!("the administrator gave you {given}, and that does not include {what}. Do not look for another way; ask the administrator to change it"))
    }

    pub fn judge(&self, command: &str, place: &Place) -> Verdict {
        if let Err(why) = self.needs(AgentAccess::Read, "running commands") {
            return Verdict::Refuse(why);
        }
        let danger = match command_risk::classify_for_agent(command) {
            Risk::Dangerous(why) => Some(why),
            Risk::Safe => None,
        };
        // A shell can reach every folder, so it cannot be held to some of them.
        let bounded = (!self.folders.is_empty()).then(|| "this agent is limited to some folders, and a command can reach others".to_owned());
        let unknown = || (!read_only::is_read_only(command)).then(|| "Shibboleet does not know this command to be read-only".to_owned());
        if self.level == AgentAccess::Read {
            return match danger.or(bounded).or_else(unknown) {
                None => Verdict::Run,
                Some(why) => Verdict::Refuse(format!("on this server you may only run commands that change nothing and show no secrets; this one was not run: {why}")),
            };
        }
        let root = || (self.level == AgentAccess::Work && command_risk::uses_root(command) && !read_only::root_only_reads(command)).then_some(())
            .map(|_| "it runs with root rights, and Shibboleet does not know it to be read-only".to_owned());
        let careful = || (self.level == AgentAccess::Confirm).then(unknown).flatten();
        match danger.or(bounded).or_else(careful).or_else(root).map(Doubt::plain).or_else(|| ordinary::doubt(command, place)) {
            Some(doubt) => Verdict::Ask(doubt),
            None => Verdict::Run,
        }
    }

    /// Why everything typed into the terminal has to be decided, if it has.
    pub fn typing_waits(&self) -> Option<&'static str> {
        if self.level < AgentAccess::Work {
            Some("on this server every change waits for you")
        } else if !self.folders.is_empty() {
            Some("this agent is limited to some folders, and a shell can reach others")
        } else {
            None
        }
    }
}

/// The current request, unless the person made it.
fn agent_identity() -> Option<RequestIdentity> {
    request_identity().filter(|who| !who.origin.is_gui())
}

impl Assistants {
    pub(super) fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Nothing for anyone: used when the limits cannot be read.
    pub(super) fn closed() -> Self {
        Self { common: Limits { level: AgentAccess::Hidden, ..Limits::default() }, named: Vec::new() }
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let folder = path.parent().ok_or("no folder for the agent limits")?;
        std::fs::create_dir_all(folder).map_err(|e| fail(&e))?;
        let mut file = tempfile::NamedTempFile::new_in(folder).map_err(|e| fail(&e))?;
        platform::fs::restrict(file.path()).map_err(|e| fail(&e))?;
        std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(self).map_err(|e| fail(&e))?).map_err(|e| fail(&e))?;
        file.as_file().sync_all().map_err(|e| fail(&e))?;
        file.persist(path).map_err(|e| fail(&e.error))?;
        Ok(())
    }

    fn holder(&self, token: &str) -> Option<&Assistant> {
        let digest = hex::encode(Sha256::digest(token.as_bytes()));
        self.named.iter().find(|a| a.digest == digest)
    }
}

impl Core {
    pub fn assistants(&self) -> Assistants {
        lock(&self.assistants).clone()
    }

    fn change_assistants(&self, change: impl FnOnce(&mut Assistants) -> Result<(), String>) -> Result<(), String> {
        let mut current = lock(&self.assistants);
        let mut next = current.clone();
        change(&mut next)?;
        next.save(&self.paths.assistants())?;
        *current = next;
        drop(current);
        self.repaint();
        Ok(())
    }

    /// Create an assistant and return its token, which is shown only now.
    pub fn add_assistant(&self, name: &str, limits: Limits) -> Result<zeroize::Zeroizing<String>, String> {
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
        if name.is_empty() {
            return Err("Give the assistant a name.".into());
        }
        let limits = checked(limits)?;
        let mut bytes = zeroize::Zeroizing::new([0u8; 40]);
        platform::random(bytes.as_mut()).map_err(|e| format!("cannot make a token: {e}"))?;
        let token = zeroize::Zeroizing::new(hex::encode(&bytes[..32]));
        let assistant = Assistant {
            id: hex::encode(&bytes[32..]), name: name.clone(), digest: hex::encode(Sha256::digest(token.as_bytes())), created_at: now(), limits,
        };
        self.change_assistants(|all| {
            if all.named.iter().any(|a| a.name.eq_ignore_ascii_case(&name)) {
                return Err(format!("There is already an assistant named {name}."));
            }
            if all.named.len() >= MAX_ASSISTANTS {
                return Err("There are too many assistants; remove some first.".into());
            }
            all.named.push(assistant);
            Ok(())
        })?;
        Ok(token)
    }

    /// Change the limits of an assistant, or of the common token (`None`).
    pub fn limit_assistant(&self, id: Option<&str>, limits: Limits) -> Result<(), String> {
        let limits = checked(limits)?;
        self.change_assistants(|all| {
            match id {
                None => all.common = Limits { expires_at: None, ..limits },
                Some(id) => all.named.iter_mut().find(|a| a.id == id).ok_or("This assistant is gone.")?.limits = limits,
            }
            Ok(())
        })?;
        self.end_expired_assistants();
        Ok(())
    }

    pub fn remove_assistant(&self, id: &str) -> Result<(), String> {
        self.change_assistants(|all| {
            all.named.retain(|a| a.id != id);
            Ok(())
        })?;
        self.end_expired_assistants();
        Ok(())
    }

    /// Whose token this is, for the MCP server.
    pub fn token_holder(&self, token: &str) -> Option<String> {
        lock(&self.assistants).holder(token).filter(|a| !a.limits.ended()).map(|a| a.id.clone())
    }

    pub(super) fn assistant_name(&self, id: &str) -> Option<String> {
        lock(&self.assistants).named.iter().find(|a| a.id == id).map(|a| a.name.clone())
    }

    /// Stop what assistants still do whose permission has ended or was taken back.
    pub(super) fn end_expired_assistants(&self) {
        let valid: std::collections::HashSet<String> = lock(&self.assistants).named.iter()
            .filter(|a| !a.limits.ended()).map(|a| a.id.clone()).collect();
        let over: Vec<(String, bool)> = lock(&self.agent_approvals).entries()
            .filter(|(_, e)| e.status.open() && e.proposal.assistant.as_ref().is_some_and(|id| !valid.contains(id)))
            .map(|(id, e)| (id.to_owned(), e.status == approvals::Status::Pending)).collect();
        for (id, waiting) in over {
            if waiting {
                if lock(&self.agent_approvals).withdraw(&id).is_ok() {
                    lock(&self.agent_activity).set_action(&id, ActivityState::Cancelled, Some("The permission of this assistant has ended.".into()));
                }
            } else {
                self.stop_action(&id);
            }
            self.agent_changed.notify_waiters();
            self.repaint();
        }
    }

    pub(super) fn watch_assistants(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.rt.spawn(async move {
            loop {
                tokio::time::sleep(EXPIRY_CHECK).await;
                let Some(core) = weak.upgrade() else { return };
                core.end_expired_assistants();
            }
        });
    }

    /// Who sent the current request, for the person to read.
    pub(super) fn agent_label(&self) -> String {
        let Some(who) = request_identity() else { return "unknown".into() };
        let origin = who.origin.to_string();
        if let Some(id) = &who.assistant {
            let name = lock(&self.assistants).named.iter().find(|a| &a.id == id).map_or_else(|| "removed assistant".into(), |a| a.name.clone());
            return format!("{name} ({origin})");
        }
        match who.client {
            Some(client) => format!("{origin} ({})", client.application.chars().filter(|c| !c.is_control()).take(80).collect::<String>()),
            None => origin,
        }
    }

    /// The limits of the token the current request came with.
    pub(super) fn agent_limits(&self) -> Result<Limits, String> {
        let Some(who) = agent_identity() else { return Ok(Limits::default()) };
        let all = lock(&self.assistants);
        let limits = match &who.assistant {
            None => &all.common,
            Some(id) => &all.named.iter().find(|a| &a.id == id).ok_or("your access was taken back by the administrator")?.limits,
        };
        if limits.ended() {
            return Err("your access has ended; ask the administrator if you need more time".into());
        }
        Ok(limits.clone())
    }

    /// The limit kept in a profile. It is remembered for the time the vault is locked.
    fn profile_access(&self, name: &str, id: Option<&str>) -> AgentAccess {
        // A connection that was never saved has no limit of its own.
        let Some(id) = id else { return AgentAccess::default() };
        let known = lock(&self.agent_control).levels.get(id).copied();
        let read = self.is_unlocked().then(|| self.with_vault(|v| {
            let current = match v.get_profile_record(name) {
                Ok(record) if record.id == id => name.to_owned(),
                // Renamed since the session was opened.
                _ => v.list_profile_records().map_err(vault_error)?.into_iter().find(|r| r.id == id).ok_or("deleted")?.profile.name,
            };
            v.get_profile_preferences(&current).map(|(_, p)| p.park.agents).map_err(vault_error)
        }).ok()).flatten();
        if let Some(level) = read {
            lock(&self.agent_control).levels.insert(id.to_owned(), level);
        }
        read.or(known).unwrap_or(AgentAccess::Hidden)
    }

    fn permit(&self, name: &str, id: Option<&str>) -> Permit {
        let Some(who) = agent_identity() else { return Permit { level: AgentAccess::Work, folders: Vec::new() } };
        if who.only_profile.as_deref().is_some_and(|only| only != name) {
            return Permit::NOTHING;
        }
        let Ok(limits) = self.agent_limits() else { return Permit::NOTHING };
        if limits.servers.as_ref().is_some_and(|servers| !id.is_some_and(|id| servers.iter().any(|s| s == id))) {
            return Permit::NOTHING;
        }
        Permit { level: limits.level.min(self.profile_access(name, id)), folders: limits.folders }
    }

    pub(super) fn session_permit(&self, live: &LiveSession) -> Permit {
        self.permit(&live.profile.name, live.profile_id.as_deref())
    }

    pub(super) fn sees_session(&self, id: u64) -> bool {
        self.session(id).is_some_and(|live| self.session_permit(&live).sees())
    }

    /// The rights on a saved server, which needs the vault to be open.
    pub(super) fn profile_permit(&self, name: &str) -> Permit {
        if let Some(live) = self.live_for(name) {
            return self.session_permit(&live);
        }
        match self.with_vault(|v| v.get_profile_record(name).map(|r| r.id).map_err(vault_error)) {
            Ok(id) => self.permit(name, Some(&id)),
            Err(_) => Permit::NOTHING,
        }
    }

    /// Commands that do not come through the MCP tools: programs that use the
    /// control connection. The limits of the common token apply to them.
    pub(super) fn check_command_access(&self, command: &Command) -> Result<(), String> {
        let limits = self.agent_limits()?;
        let session = |id: u64| self.session(id).map(|live| (live.profile.name.clone(), self.session_permit(&live)));
        let terminal = |id: &str| lock(&self.terminals).iter().find(|t| t.id == id).map(|t| t.session_id).and_then(session);
        let transfer = |id: u64| self.transfers.jobs().into_iter().find(|j| j.id == id).and_then(|j| session(j.session_id));
        let target = match command {
            Command::SessionLog { session: id } | Command::EnqueueTransfer { session: id, .. } | Command::ProposeAction { session_id: id, .. } => session(*id),
            Command::WriteTerminal { terminal_id, .. } | Command::ResizeTerminal { terminal_id, .. } => terminal(terminal_id),
            Command::PauseTransfer { id } | Command::StartTransfer { id } | Command::RemoveTransfer { id } => transfer(*id),
            Command::GetAction { action_id, .. } => {
                let of = lock(&self.agent_approvals).get(action_id).map(|e| e.proposal.target.session_id);
                of.and_then(session)
            }
            other => other.profile().map(|name| (name.to_owned(), self.profile_permit(name))),
        };
        let Some((name, permit)) = target else {
            // It names no server, or one that is not there; the command says so itself.
            return Ok(());
        };
        if !permit.sees() && limits != Limits::default() || permit.level == AgentAccess::Hidden && self.is_unlocked() {
            return Err(format!("there is no server {name} for you"));
        }
        let (least, what) = match command.kind() {
            "session_log" | "get_action" | "get_profile_preferences" | "get_profile_attempt" | "list_tunnels" => (AgentAccess::Watch, "this"),
            "login" | "run_command" | "sftp_list" | "sftp_hash" | "sftp_get" | "new_terminal" | "new_sftp" | "resize_terminal" | "enqueue_transfer" => (AgentAccess::Read, "this"),
            _ => (AgentAccess::Confirm, "changes"),
        };
        permit.needs(least, what)?;
        if !permit.folders.is_empty() && command.kind().starts_with("sftp_") {
            return Err("agents are limited to some folders, and only the MCP tools can keep to them".into());
        }
        Ok(())
    }

    /// Take servers the agent may not see, and secrets, out of a reply.
    pub(super) fn trim_reply(&self, kind: &str, reply: &mut Reply) {
        let Some(data) = reply.data.as_mut() else { return };
        if let serde_json::Value::Array(items) = data {
            let mut seen: HashMap<String, bool> = HashMap::new();
            items.retain(|item| {
                let text = |key: &str| item.get(key).and_then(|v| v.as_str());
                if let Some(id) = item.get("session_id").and_then(|v| v.as_u64()) {
                    return *seen.entry(format!("#{id}")).or_insert_with(|| self.sees_session(id));
                }
                match text("profile").or_else(|| (kind == "list_profiles").then(|| text("name")).flatten()) {
                    Some(name) => *seen.entry(name.to_owned()).or_insert_with(|| self.profile_permit(name).sees()),
                    None => true,
                }
            });
        }
        if matches!(kind, "session_log" | "run_command" | "get_action" | "sftp_get") {
            clean_strings(data);
        }
    }
}

fn clean_strings(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => *text = redact::for_agent(text),
        serde_json::Value::Array(items) => items.iter_mut().for_each(clean_strings),
        serde_json::Value::Object(fields) => fields.iter_mut().filter(|(key, _)| matches!(key.as_str(), "text" | "stdout" | "stderr" | "content" | "result"))
            .for_each(|(_, v)| clean_strings(v)),
        _ => {}
    }
}

fn checked(mut limits: Limits) -> Result<Limits, String> {
    for folder in &mut limits.folders {
        *folder = folder.trim().trim_end_matches('/').to_owned();
    }
    limits.folders.retain(|f| !f.is_empty());
    if let Some(wrong) = limits.folders.iter().find(|f| !f.starts_with('/') && !f.starts_with("~/") || f.contains("/../") || f.ends_with("/..") || f.contains('\0')) {
        return Err(format!("{wrong}: write the full path of a folder on the server, for example /srv/www."));
    }
    Ok(limits)
}

/// A program on this computer that is not an MCP client.
pub(super) fn is_agent(origin: &Origin) -> bool {
    !origin.is_gui()
}

//! What an AI agent may ask the running Shibboleet for, and what it gets back.
//!
//! Every request names a live session by its number. The core decides what runs
//! at once, what waits for the person at the window, and what is refused; the
//! MCP server only translates these types into tools.

use crate::api::ChallengeInfo;
use crate::protocol::{SftpHashAlgorithm, TransferDirection};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Errors the core wrote for the agent to read start with this. Any other
/// error text stays inside Shibboleet, because it was not written with that in mind.
pub const EXPLAINED: &str = "Agent request failed: ";
/// What an agent is told when saved profiles cannot be read yet.
pub const VAULT_LOCKED: &str = "the vault is locked; ask the administrator to unlock it in the Shibboleet window, then try again";

/// Longest time one request may wait for a decision, a command or new output.
pub const MAX_WAIT_SECONDS: u64 = 100;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRequest {
    Overview,
    Profiles,
    Tunnels,
    Transfers,
    /// The same request, for one profile and nothing else.
    Within {
        profile: String,
        request: Box<AgentRequest>,
    },
    Connect {
        profile: String,
        #[serde(default)]
        wait_seconds: Option<u64>,
    },
    DiagnoseLogin {
        profile: String,
    },
    Run {
        session_id: u64,
        command: String,
        #[serde(default)]
        timeout_seconds: Option<u64>,
        #[serde(default)]
        wait_seconds: Option<u64>,
        #[serde(default)]
        reason: Option<String>,
        /// Ask the person first even if the command looks harmless.
        #[serde(default)]
        ask_first: bool,
    },
    ReadTerminal {
        session_id: u64,
        #[serde(default)]
        view: TerminalView,
        #[serde(default)]
        lines: Option<u32>,
        #[serde(default)]
        after: Option<u64>,
        #[serde(default)]
        wait_for: Option<String>,
        #[serde(default)]
        wait_seconds: Option<u64>,
    },
    WriteTerminal {
        session_id: u64,
        text: String,
    },
    GetAction {
        action_id: String,
        #[serde(default)]
        wait_seconds: Option<u64>,
    },
    CancelAction {
        action_id: String,
    },
    Files {
        session_id: u64,
        file: FileOp,
        #[serde(default)]
        reason: Option<String>,
    },
    Tunnel {
        session_id: u64,
        tunnel: TunnelOp,
        #[serde(default)]
        reason: Option<String>,
    },
    Progress {
        #[serde(default)]
        session_id: Option<u64>,
        message: String,
    },
}

impl AgentRequest {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Profiles => "profiles",
            Self::Tunnels => "tunnels",
            Self::Transfers => "transfers",
            Self::Within { request, .. } => request.name(),
            Self::Connect { .. } => "connect",
            Self::DiagnoseLogin { .. } => "diagnose_login",
            Self::Run { .. } => "run",
            Self::ReadTerminal { .. } => "read_terminal",
            Self::WriteTerminal { .. } => "write_terminal",
            Self::GetAction { .. } => "get_action",
            Self::CancelAction { .. } => "cancel_action",
            Self::Files { .. } => "files",
            Self::Tunnel { .. } => "tunnel",
            Self::Progress { .. } => "progress",
        }
    }
}

/// Commands, typed text and file contents may hold passwords, so these types
/// say only what kind of request they are when something logs them.
impl std::fmt::Debug for AgentRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Files { file, .. } => write!(f, "AgentRequest({file:?})"),
            Self::Within { request, .. } => request.fmt(f),
            other => write!(f, "AgentRequest({})", other.name()),
        }
    }
}

impl std::fmt::Debug for FileOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "file {}", match self {
            Self::List { .. } => "list",
            Self::Stat { .. } => "stat",
            Self::Read { .. } => "read",
            Self::Hash { .. } => "hash",
            Self::Write { .. } => "write",
            Self::Edit { .. } => "edit",
            Self::MakeDir { .. } => "make_dir",
            Self::Move { .. } => "move",
            Self::Copy { .. } => "copy",
            Self::Delete { .. } => "delete",
            Self::Chmod { .. } => "chmod",
            Self::Download { .. } => "download",
            Self::Upload { .. } => "upload",
            Self::Sync { .. } => "sync",
        })
    }
}

impl std::fmt::Debug for TextEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TextEdit")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerminalView {
    /// The visible screen right now: best for full-screen programs and prompts.
    #[default]
    Screen,
    /// The text log of the session: best for long output that scrolled away.
    History,
}

/// One replacement in a text file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextEdit {
    /// Exact text to find, including indentation. It must occur exactly once unless replace_all is true.
    pub old_text: String,
    /// Text to put in its place; empty deletes it.
    pub new_text: String,
    #[serde(default)]
    pub replace_all: bool,
}

/// Work with files on the server over SFTP.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FileOp {
    List {
        path: String,
        #[serde(default)]
        pattern: Option<String>,
        #[serde(default)]
        recursive: bool,
        #[serde(default)]
        limit: Option<u32>,
    },
    Stat {
        path: String,
    },
    Read {
        path: String,
        #[serde(default)]
        first_line: Option<u32>,
        #[serde(default)]
        max_lines: Option<u32>,
    },
    Hash {
        path: String,
        algorithm: SftpHashAlgorithm,
    },
    Write {
        path: String,
        content: String,
        #[serde(default)]
        overwrite: bool,
        #[serde(default)]
        expected_sha256: Option<String>,
    },
    Edit {
        path: String,
        edits: Vec<TextEdit>,
    },
    MakeDir {
        path: String,
        #[serde(default)]
        parents: bool,
    },
    Move {
        from: String,
        to: String,
    },
    Copy {
        from: String,
        to: String,
    },
    Delete {
        path: String,
        #[serde(default)]
        recursive: bool,
    },
    Chmod {
        path: String,
        mode: String,
    },
    Download {
        remote_path: String,
        #[serde(default)]
        local_path: Option<String>,
    },
    Upload {
        local_path: String,
        remote_path: String,
        #[serde(default)]
        overwrite: bool,
    },
    Sync {
        direction: TransferDirection,
        local_path: String,
        remote_path: String,
        #[serde(default)]
        delete_extra: bool,
        #[serde(default)]
        dry_run: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TunnelOp {
    Open {
        /// local, remote or dynamic.
        direction: String,
        bind_address: String,
        bind_port: u16,
        #[serde(default)]
        target: Option<String>,
    },
    Close {
        tunnel_id: String,
    },
}

/// Where a request that changes something has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionState {
    /// Done; the result is complete.
    Completed,
    /// Still going on the server. Call get_action with the action_id.
    Running,
    /// Waiting for the person at the Shibboleet window. Nothing has been done yet.
    PendingApproval,
    /// The person said no. Nothing was done.
    Rejected,
    /// It was started but did not succeed.
    Failed,
    /// Withdrawn by the agent or stopped.
    Cancelled,
}

/// The answer to every request that runs or changes something, and to get_action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ActionResult {
    pub status: ActionState,
    /// What this is about, in a few words.
    pub summary: String,
    /// What happened and what to do next.
    pub message: String,
    /// Pass it to get_action or cancel_action. Absent when the action finished at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    /// Command output: stdout and stderr together, as the terminal showed them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
    /// The beginning or the middle of a very long output was left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output_truncated: bool,
    /// The words the person typed when rejecting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
}

impl ActionResult {
    pub fn completed(summary: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status: ActionState::Completed,
            summary: summary.into(),
            message: message.into(),
            action_id: None,
            output: None,
            exit_code: None,
            output_truncated: false,
            rejection_reason: None,
        }
    }
}

/// What the person sees before deciding about a file or tunnel change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ActionPreview {
    /// Line-by-line difference in unified format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// Paths the action touches (possibly shortened).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
    /// Facts worth knowing before deciding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A saved server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProfileSummary {
    pub name: String,
    /// user@host:port
    pub address: String,
    pub auth_method: String,
    /// What you may do there: watch, read, confirm or work.
    #[serde(default)]
    pub access: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionOverview {
    /// Use this number in every other tool.
    pub session_id: u64,
    pub profile: String,
    /// user@host:port
    pub endpoint: String,
    /// What you may do here: watch, read, confirm (every change waits for the administrator) or work.
    #[serde(default)]
    pub access: String,
    /// The only folders of the server you may use, if there is a limit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only_folders: Vec<String>,
    /// false when the connection was lost.
    pub alive: bool,
    /// The shared terminal, once there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    /// The terminal is at an empty shell prompt, so run_command can start at once.
    pub shell_ready: bool,
    /// The administrator saved the sudo password. Just write sudo in run_command, also in the middle of a longer command: it runs as you wrote it, and the password never appears. What sudo starts cannot ask you anything: use an option such as -y, or send the answer along.
    #[serde(default)]
    pub sudo_ready: bool,
    /// Remote folders in which the person allowed file changes without asking each time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OpenAction {
    pub action_id: String,
    pub session_id: u64,
    pub status: ActionState,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Overview {
    pub vault_unlocked: bool,
    /// The person paused agents: only reading the overview and asking about actions works.
    pub agents_paused: bool,
    pub sessions: Vec<SessionOverview>,
    /// Actions waiting for a decision or still running.
    pub open_actions: Vec<OpenAction>,
    /// Logins that wait for the person (host key or password questions).
    pub login_questions: Vec<ChallengeInfo>,
    /// Transfers not finished yet.
    pub active_transfers: u32,
    /// Where sftp_download puts files when no local_path is given.
    pub download_folder: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConnectResult {
    /// "connected", or "waiting_for_person" while a login question is open in the window.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<ChallengeInfo>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosisCheck {
    pub what: String,
    /// "ok", "problem" or "unknown".
    pub state: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LoginDiagnosis {
    pub profile: String,
    pub checks: Vec<DiagnosisCheck>,
    /// What to do next.
    pub advice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalText {
    pub terminal_id: String,
    pub view: TerminalView,
    pub text: String,
    /// Pass it as `after` to get only what was printed since.
    pub cursor: u64,
    /// The terminal is at an empty shell prompt.
    pub shell_ready: bool,
    /// Whether wait_for appeared before the time ran out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found: Option<bool>,
    /// Older text was left out.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RemoteItem {
    pub path: String,
    /// file, directory, symlink or other.
    pub kind: String,
    pub size: u64,
    /// Octal mode such as "0644".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// UTC, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// user:group, by name when the server says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileListing {
    /// The absolute folder that was listed.
    pub path: String,
    pub items: Vec<RemoteItem>,
    /// There were more matches than the limit.
    pub truncated: bool,
    /// Folders that could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileStat {
    pub path: String,
    pub exists: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<RemoteItem>,
    /// Where a symbolic link leads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileText {
    pub path: String,
    pub content: String,
    pub first_line: u32,
    pub last_line: u32,
    pub total_lines: u32,
    pub size: u64,
    /// Of the whole file. Pass it to sftp_write as expected_sha256.
    pub sha256: String,
    /// Lines remain after last_line.
    pub truncated: bool,
}

/// The reply to a file request: exactly one field is present.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listing: Option<FileListing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat: Option<FileStat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<FileText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<crate::api::SftpHashInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<crate::api::SftpMirrorInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionResult>,
}

impl From<ActionResult> for FileReply {
    fn from(action: ActionResult) -> Self {
        Self { action: Some(action), ..Self::default() }
    }
}

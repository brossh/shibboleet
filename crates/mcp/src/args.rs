//! Arguments of the tools. The comments are what the agent reads.

use brossh_control::agent::{TerminalView, TextEdit};
use brossh_control::{SftpHashAlgorithm, TransferDirection};
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

macro_rules! args {
    ($($(#[$meta:meta])* $name:ident { $($(#[$field_meta:meta])* $field:ident: $ty:ty),* $(,)? })*) => {$(
        $(#[$meta])*
        #[derive(Clone, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $($(#[$field_meta])* pub $field: $ty),* }
    )*};
}

args! {
    ConnectArgs {
        /// Name of a saved profile, as list_profiles shows it.
        #[serde(default)]
        profile: Option<String>,
        /// Seconds to wait for the login, up to 100. Default 30.
        #[serde(default)]
        wait_seconds: Option<u64>,
    }
    ProfileArgs {
        /// Name of a saved profile, as list_profiles shows it.
        profile: String,
    }
    RunArgs {
        session_id: u64,
        /// A shell command line. It runs in the terminal the administrator sees.
        command: String,
        /// Stop the command after this many seconds. Default 600, at most 3600.
        #[serde(default)]
        timeout_seconds: Option<u64>,
        /// Seconds to wait for the result, up to 100. Default 60. A longer command goes on and returns status "running" with an action_id.
        #[serde(default)]
        wait_seconds: Option<u64>,
        /// Why you run it, in one sentence for the administrator.
        #[serde(default)]
        reason: Option<String>,
        /// Set it for anything risky the safety check might not notice: the administrator decides first.
        #[serde(default)]
        ask_first: bool,
    }
    RunOnHostsArgs {
        /// 1 to 20 sessions. The command starts in all of them at the same time.
        session_ids: Vec<u64>,
        command: String,
        /// Stop the command after this many seconds. Default 600, at most 3600.
        #[serde(default)]
        timeout_seconds: Option<u64>,
        /// Seconds to wait for the results, up to 100. Default 60.
        #[serde(default)]
        wait_seconds: Option<u64>,
        /// Why you run it, in one sentence for the administrator.
        #[serde(default)]
        reason: Option<String>,
        /// Let the administrator decide first.
        #[serde(default)]
        ask_first: bool,
    }
    GetActionArgs {
        action_id: String,
        /// Wait up to this many seconds (at most 100) for a decision or for the end. Default 0.
        #[serde(default)]
        wait_seconds: Option<u64>,
    }
    ActionArgs {
        action_id: String,
    }
    ReadTerminalArgs {
        session_id: u64,
        /// "screen" is what is visible now; "history" is the text log, for output that scrolled away.
        #[serde(default)]
        view: TerminalView,
        /// Return only the last lines. Default 200.
        #[serde(default)]
        lines: Option<u32>,
        /// With view "history": a cursor from an earlier call, to get only what is new.
        #[serde(default)]
        after: Option<u64>,
        /// Return as soon as this text appears.
        #[serde(default)]
        wait_for: Option<String>,
        /// Seconds to wait for wait_for (default 30), or for the shell prompt when wait_for is not given (default 0). At most 100.
        #[serde(default)]
        wait_seconds: Option<u64>,
    }
    WriteTerminalArgs {
        session_id: u64,
        /// Text to type, exactly as given. It does not press Enter.
        #[serde(default)]
        text: String,
        /// Keys to press after the text: enter, tab, escape, backspace, delete, up, down, left, right, home, end, page_up, page_down, or ctrl+a to ctrl+z.
        #[serde(default)]
        keys: Vec<String>,
    }
    ListFilesArgs {
        session_id: u64,
        /// Folder on the server. Relative paths start at the home folder.
        path: String,
        /// Only names matching this, for example "*.conf". With a slash it is matched against the path below the folder.
        #[serde(default)]
        pattern: Option<String>,
        /// Look in all folders below as well.
        #[serde(default)]
        recursive: bool,
        /// Most entries to return. Default 200, at most 5000.
        #[serde(default)]
        limit: Option<u32>,
    }
    PathArgs {
        session_id: u64,
        path: String,
    }
    ReadFileArgs {
        session_id: u64,
        path: String,
        /// First line to return, counted from 1.
        #[serde(default)]
        first_line: Option<u32>,
        /// Default 2000.
        #[serde(default)]
        max_lines: Option<u32>,
    }
    WriteFileArgs {
        session_id: u64,
        path: String,
        /// The whole new content, UTF-8, up to 2 MB.
        content: String,
        /// Replace the file if it exists. Without it an existing file is an error.
        #[serde(default)]
        overwrite: bool,
        /// Only replace this exact version; take it from sftp_read.
        #[serde(default)]
        expected_sha256: Option<String>,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    EditFileArgs {
        session_id: u64,
        path: String,
        /// Replacements, applied in order.
        edits: Vec<TextEdit>,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    MakeFolderArgs {
        session_id: u64,
        path: String,
        /// Create missing folders above it too.
        #[serde(default)]
        parents: bool,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    FromToArgs {
        session_id: u64,
        from: String,
        /// New path, or an existing folder to put it in. Nothing is overwritten.
        to: String,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    DeleteArgs {
        session_id: u64,
        path: String,
        /// Needed for a folder that is not empty.
        #[serde(default)]
        recursive: bool,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    ChmodArgs {
        session_id: u64,
        path: String,
        /// Octal mode, for example "0644".
        mode: String,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    HashArgs {
        session_id: u64,
        path: String,
        algorithm: SftpHashAlgorithm,
    }
    DownloadArgs {
        session_id: u64,
        /// File or folder on the server.
        remote_path: String,
        /// Full path on the administrator's computer. Leave it out to use the agent download folder, which needs no decision.
        #[serde(default)]
        local_path: Option<String>,
        /// Why, in one sentence for the administrator.
        #[serde(default)]
        reason: Option<String>,
    }
    UploadArgs {
        session_id: u64,
        /// Full path of a file or folder on the administrator's computer.
        local_path: String,
        remote_path: String,
        /// Replace files that exist on the server.
        #[serde(default)]
        overwrite: bool,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    SyncArgs {
        session_id: u64,
        /// "upload" makes the server folder like the local one; "download" the other way round.
        direction: TransferDirection,
        /// Full path of a folder on the administrator's computer.
        local_path: String,
        remote_path: String,
        /// Delete what exists only in the destination.
        #[serde(default)]
        delete_extra: bool,
        /// Only compare and return the plan.
        #[serde(default)]
        dry_run: bool,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    OpenTunnelArgs {
        session_id: u64,
        /// local, remote or dynamic (a SOCKS proxy).
        direction: String,
        /// Default 127.0.0.1.
        #[serde(default)]
        bind_address: Option<String>,
        bind_port: u16,
        /// host:port to connect to. Not for dynamic.
        #[serde(default)]
        target: Option<String>,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    CloseTunnelArgs {
        session_id: u64,
        /// From list_tunnels.
        tunnel_id: String,
        /// Why, in one sentence for the administrator.
        reason: String,
    }
    ProgressArgs {
        /// One or two sentences: what you are doing, found, or need.
        message: String,
        /// The session it is about.
        #[serde(default)]
        session_id: Option<u64>,
    }
}

/// Results that exist only in the MCP server.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Profiles {
    pub profiles: Vec<brossh_control::agent::ProfileSummary>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Tunnels {
    pub tunnels: Vec<brossh_control::api::TunnelInfo>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Transfers {
    pub transfers: Vec<brossh_control::api::QueuedTransferInfo>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct HostResult {
    pub session_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<brossh_control::agent::ActionResult>,
    /// Why nothing was started in this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct HostResults {
    pub results: Vec<HostResult>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Typed {
    pub action: brossh_control::agent::ActionResult,
    /// The visible screen a moment later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    /// The terminal is at an empty shell prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_ready: Option<bool>,
}

/// A comparison, or the state of the real run: exactly one is present.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SyncResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<brossh_control::api::SftpMirrorInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<brossh_control::agent::ActionResult>,
}

/// The bytes a terminal sends for a named key.
pub fn key_bytes(key: &str) -> Result<String, String> {
    let name = key.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    let fixed = match name.as_str() {
        "enter" | "return" => "\r",
        "tab" => "\t",
        "escape" | "esc" => "\x1b",
        "backspace" => "\x7f",
        "delete" => "\x1b[3~",
        "up" => "\x1b[A",
        "down" => "\x1b[B",
        "right" => "\x1b[C",
        "left" => "\x1b[D",
        "home" => "\x1b[H",
        "end" => "\x1b[F",
        "page_up" | "pageup" => "\x1b[5~",
        "page_down" | "pagedown" => "\x1b[6~",
        "space" => " ",
        _ => "",
    };
    if !fixed.is_empty() {
        return Ok(fixed.to_owned());
    }
    let letter = name.strip_prefix("ctrl+").or_else(|| name.strip_prefix("ctrl_"));
    match letter.map(str::as_bytes) {
        Some([letter @ b'a'..=b'z']) => Ok(char::from(letter - b'a' + 1).to_string()),
        _ => Err(format!("unknown key '{key}'; use enter, tab, escape, backspace, delete, up, down, left, right, home, end, page_up, page_down or ctrl+a to ctrl+z")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_bytes_a_terminal_sends() {
        assert_eq!(key_bytes("Enter").unwrap(), "\r");
        assert_eq!(key_bytes("ctrl+c").unwrap(), "\x03");
        assert_eq!(key_bytes("Ctrl-X").unwrap(), "\x18");
        assert_eq!(key_bytes("page up").unwrap(), "\x1b[5~");
        assert!(key_bytes("ctrl+1").is_err() && key_bytes("rm -rf").is_err() && key_bytes("").is_err());
    }
}

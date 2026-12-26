//! How the MCP server reaches the running Shibboleet core.

use async_trait::async_trait;
use brossh_control::agent::EXPLAINED;
use brossh_control::events::{as_client_from, subscribe, with_limits, ClientLabel, EventStream, Origin};
use brossh_control::{Command, ControlTarget, Reply};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

/// Longer than any wait the core accepts.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(130);
const CLIENT: &str = "shibboleet-mcp";

tokio::task_local! {
    /// The MCP client that sent the current request.
    pub static AGENT: Agent;
}

#[derive(Debug, Clone, Default)]
pub struct Agent {
    /// What the client calls itself.
    pub name: String,
    /// The assistant whose own token it used.
    pub assistant: Option<String>,
    /// The number of the HTTP request, where somebody listens to them.
    pub request: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoreError {
    #[error("Shibboleet is not running or does not answer. Ask the administrator to start it, then try once more.")]
    Unavailable,
    #[error("Shibboleet did not answer in time. The request may still have been carried out: look at the current state with get_overview before repeating it.")]
    Timeout,
    #[error("Shibboleet answered with something this server does not understand. This is a version mismatch or a bug; do not retry, report the tool name.")]
    Protocol,
    /// Written by the core for the agent to read.
    #[error("{0}")]
    Explained(String),
    /// Any other error text stays inside Shibboleet: it was not written to be sent out.
    #[error("Shibboleet refused the request or it failed. Check the arguments against get_overview, make at most one corrected attempt, then report to the administrator.")]
    Refused,
}

impl CoreError {
    fn from_core(message: &str) -> Self {
        match message.strip_prefix(EXPLAINED) {
            Some(explained) => Self::Explained(explained.to_owned()),
            None => Self::Refused,
        }
    }
}

#[async_trait]
pub trait CoreBackend: Send + Sync + 'static {
    async fn call(&self, command: Command) -> Result<Reply, CoreError>;
    async fn subscribe_events(&self) -> Result<EventStream, CoreError> {
        Err(CoreError::Unavailable)
    }
}

/// The core in this process: the MCP server inside the Shibboleet window.
pub struct TargetBackend<T> {
    target: Arc<T>,
}

impl<T> TargetBackend<T> {
    pub fn from_target(target: Arc<T>) -> Self {
        Self { target }
    }
}

#[async_trait]
impl<T: ControlTarget> CoreBackend for TargetBackend<T> {
    async fn call(&self, command: Command) -> Result<Reply, CoreError> {
        let agent = AGENT.try_with(Clone::clone).unwrap_or_default();
        as_client_from(CLIENT, Origin::mcp(&agent.name), with_limits(agent.assistant, None, self.target.execute(command)))
            .await
            .map_err(|_| CoreError::Unavailable)?
            .map_err(|message| CoreError::from_core(&message))
    }

    async fn subscribe_events(&self) -> Result<EventStream, CoreError> {
        self.target.subscribe_events().ok_or(CoreError::Unavailable)
    }
}

/// The core in another process, over its control socket.
pub struct SocketBackend {
    path: PathBuf,
    next_id: AtomicU64,
}

impl SocketBackend {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), next_id: AtomicU64::new(1) }
    }

    pub fn default_path() -> Result<PathBuf, CoreError> {
        brossh_control::default_socket_path().map_err(|_| CoreError::Unavailable)
    }

    /// Never talk to a socket somebody else could have put there.
    #[cfg(unix)]
    fn check_socket(&self) -> Result<(), CoreError> {
        use std::os::unix::fs::FileTypeExt;
        let meta = std::fs::symlink_metadata(&self.path).map_err(|_| CoreError::Unavailable)?;
        let private = platform::fs::is_private(&self.path).map_err(|_| CoreError::Unavailable)?;
        if meta.file_type().is_socket() && private { Ok(()) } else { Err(CoreError::Refused) }
    }

    /// On Windows the pipe has no file; its owner is checked after connecting.
    #[cfg(not(unix))]
    fn check_socket(&self) -> Result<(), CoreError> {
        Ok(())
    }

    async fn exchange(&self, command: Command) -> Result<Reply, CoreError> {
        self.check_socket()?;
        let mut stream = platform::ipc::Stream::connect(&self.path).await.map_err(|_| CoreError::Unavailable)?;
        if !platform::ipc::peer(&stream).is_ok_and(|peer| peer.same_user) {
            return Err(CoreError::Refused);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let client = ClientLabel::current(CLIENT).map_err(|_| CoreError::Unavailable)?;
        let request = brossh_control::Request { id, command, client: Some(client) };
        let bytes = serde_json::to_vec(&request).map_err(|_| CoreError::Protocol)?;
        if bytes.len() > brossh_control::MAX_FRAME as usize {
            return Err(CoreError::Explained("the request is too large for this connection; use smaller pieces, or connect to the HTTP address Shibboleet shows".into()));
        }
        brossh_control::write_frame(&mut stream, &bytes).await.map_err(|_| CoreError::Protocol)?;
        let response = brossh_control::read_response(&mut stream).await.map_err(|_| CoreError::Protocol)?;
        if response.id != Some(id) {
            return Err(CoreError::Protocol);
        }
        if response.status != brossh_control::Status::Ok {
            return Err(CoreError::from_core(response.detail.as_deref().unwrap_or_default()));
        }
        Ok(Reply { detail: response.detail, data: response.data })
    }
}

#[async_trait]
impl CoreBackend for SocketBackend {
    async fn call(&self, command: Command) -> Result<Reply, CoreError> {
        tokio::time::timeout(REQUEST_TIMEOUT, self.exchange(command)).await.map_err(|_| CoreError::Timeout)?
    }

    async fn subscribe_events(&self) -> Result<EventStream, CoreError> {
        let client = ClientLabel::current(CLIENT).map_err(|_| CoreError::Unavailable)?;
        subscribe(&self.path, client).await.map_err(|_| CoreError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_errors_written_for_the_agent_reach_it() {
        let explained = CoreError::from_core(&format!("{EXPLAINED}/srv/x does not exist"));
        assert_eq!(explained.to_string(), "/srv/x does not exist");
        let other = CoreError::from_core("vault: cannot open C:\\Users\\someone\\vault.db with hunter2");
        assert_eq!(other, CoreError::Refused);
        assert!(!other.to_string().contains("hunter2"));
    }
}

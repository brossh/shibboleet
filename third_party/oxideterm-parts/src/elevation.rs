// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

use bytes::Bytes;
use russh::{Channel, ChannelMsg, client::Msg};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, time::timeout};
use zeroize::{Zeroize, Zeroizing};

type Failure = SftpElevationError;
const CLOSE_WAIT: Duration = Duration::from_millis(300);
const START_TIMEOUT: Duration = Duration::from_secs(15);

pub const DEFAULT_SUDO_USER: &str = "root";
pub const STANDARD_SFTP_SERVER_PATHS: &[&str] = &[
    "/usr/lib/openssh/sftp-server",
    "/usr/libexec/openssh/sftp-server",
    "/usr/lib/ssh/sftp-server",
    "/usr/lib64/misc/sftp-server",
    "/usr/libexec/sftp-server",
    "/usr/lib/sftp-server",
];

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SftpElevationError {
    #[error("Invalid sudo user: {0}")]
    InvalidUser(String),
    #[error("Invalid SFTP server path: {0}")]
    InvalidServerPath(String),
    #[error("No external SFTP server found")]
    InternalSftpOnly,
    #[error("sudo requires a terminal")]
    RequireTty,
    #[error("sudo requires a password")]
    PasswordRequired,
    #[error("sudo authentication failed")]
    AuthFailed,
    #[error("sudo execution is not permitted")]
    NotPermitted,
    #[error("sudo is unavailable")]
    SudoUnavailable,
    #[error("SFTP elevation timed out")]
    Timeout,
    #[error("SFTP elevation failed: {0}")]
    Transport(String),
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
}

pub fn validate_sudo_user(user: &str) -> Result<String, SftpElevationError> {
    let user = user.trim();
    if user.is_empty() || user.len() > 64 || user.starts_with('-') || !user.bytes().all(name_byte) {
        return Err(SftpElevationError::InvalidUser(
            "expected 1–64 ASCII name characters without a leading dash".into(),
        ));
    }
    Ok(user.into())
}

pub fn validate_sftp_server_path(path: &str) -> Result<String, SftpElevationError> {
    let path = path.trim();
    if !(2..=256).contains(&path.len())
        || !path.starts_with('/')
        || path.split('/').any(|part| part == "..")
        || !path
            .bytes()
            .all(|b| name_byte(b) || matches!(b, b'/' | b'+'))
    {
        return Err(SftpElevationError::InvalidServerPath(
            "expected an absolute executable path without traversal or shell syntax".into(),
        ));
    }
    Ok(path.into())
}

pub fn build_sudo_sftp_exec_command(
    target_user: &str,
    server_path: &str,
    prompt_sentinel: Option<&str>,
) -> Result<String, SftpElevationError> {
    let user = validate_sudo_user(target_user)?;
    let path = validate_sftp_server_path(server_path)?;
    let mut command = match prompt_sentinel {
        None => "sudo -n".to_owned(),
        Some(s)
            if !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':')) =>
        {
            // -k: no permission stays behind that something else could use.
            format!("sudo -k -S -p {s}")
        }
        Some(_) => {
            return Err(SftpElevationError::Transport(
                "invalid sudo prompt marker".into(),
            ));
        }
    };
    if user != DEFAULT_SUDO_USER {
        command.push_str(" -u ");
        command.push_str(&user);
    }
    Ok(format!("{command} -- {path}"))
}

const STDERR_LIMIT: usize = 16 * 1024;

pub fn classify_sudo_stderr(
    stderr: &str,
    sentinel: Option<&str>,
    password_supplied: bool,
) -> Option<SftpElevationError> {
    use SftpElevationError::*;
    let stderr = &stderr[..stderr.floor_char_boundary(STDERR_LIMIT)];
    let lower = Zeroizing::new(stderr.to_ascii_lowercase());
    let contains = |phrases: &[&str]| phrases.iter().any(|s| lower.contains(s));
    Some(
        if contains(&[
            "requiretty",
            "must have a tty",
            "no tty present",
            "a terminal is required",
        ]) {
            RequireTty
        } else if contains(&[
            "is not in the sudoers",
            "not allowed to execute",
            "may not run sudo",
        ]) {
            NotPermitted
        } else if contains(&["sudo: command not found", "sudo: not found"]) {
            SudoUnavailable
        } else if contains(&[
            "sorry, try again",
            "incorrect password",
            "authentication failure",
        ]) || (password_supplied
            && sentinel.is_some_and(|s| !s.is_empty() && stderr.matches(s).nth(1).is_some()))
        {
            AuthFailed
        } else if lower.contains("password is required") {
            PasswordRequired
        } else if lower.contains("no such file or directory")
            || (lower.contains("sftp-server") && lower.contains("not found"))
        {
            InternalSftpOnly
        } else {
            return None;
        },
    )
}

/// Opens a channel on a connection that is there already.
pub trait ChannelOpener {
    fn open_channel(&self) -> impl Future<Output = Result<Channel<Msg>, russh::Error>> + Send;
}

// Never propagate remote text or the exec request into diagnostics.
fn transport(operation: &str) -> Failure {
    Failure::Transport(operation.into())
}

pub async fn probe_sftp_server_path(
    opener: &impl ChannelOpener,
    timeout: Duration,
) -> Result<String, Failure> {
    tokio::time::timeout(timeout, async {
        let mut command = String::new();
        for path in STANDARD_SFTP_SERVER_PATHS {
            command.push_str(&format!(
                "[ -x {path} ] && printf '%s\\n' {path} && exit 0; "
            ));
        }
        command.push_str("command -v sftp-server 2>/dev/null");
        let mut channel = opener
            .open_channel()
            .await
            .map_err(|_| transport("open probe channel"))?;
        channel
            .exec(true, command)
            .await
            .map_err(|_| transport("execute server probe"))?;
        let mut stdout = Vec::new();
        const LIMIT: usize = 4096;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => {
                    stdout.extend_from_slice(&data[..data.len().min(LIMIT - stdout.len())]);
                    if stdout.len() == LIMIT {
                        // Never execute a path truncated at the capture limit.
                        stdout.truncate(stdout.iter().rposition(|&b| b == b'\n').unwrap_or(0));
                        break;
                    }
                }
                ChannelMsg::Eof
                | ChannelMsg::Close
                | ChannelMsg::ExitStatus { .. }
                | ChannelMsg::Failure => break,
                _ => {}
            }
        }
        let _ = channel.close().await;
        String::from_utf8_lossy(&stdout)
            .lines()
            .find(|line| !line.trim().is_empty())
            .and_then(|line| validate_sftp_server_path(line).ok())
            .ok_or(Failure::InternalSftpOnly)
    })
    .await
    .map_err(|_| Failure::Timeout)?
}

#[derive(Default)]
struct Diagnostics {
    bytes: Zeroizing<Vec<u8>>,
    sentinel: Option<Zeroizing<String>>,
    initialized: bool,
}

impl Diagnostics {
    fn failure(&self) -> Option<Failure> {
        let marker = self.sentinel.as_ref().map(|s| s.as_str());
        classify_sudo_stderr(
            &String::from_utf8_lossy(&self.bytes),
            marker,
            marker.is_some(),
        )
    }

    fn append(&mut self, data: &[u8]) -> Result<(), Failure> {
        let count = data.len().min(STDERR_LIMIT - self.bytes.len());
        self.bytes.extend_from_slice(&data[..count]);
        // Once SFTP is live, server warnings cannot be sudo challenges.
        if self.initialized {
            return Ok(());
        }
        if let Some(error) = self.failure() {
            return Err(error);
        }
        if count < data.len() {
            return Err(transport("sudo diagnostic limit exceeded"));
        }
        Ok(())
    }
}

async fn answer_prompt(
    channel: &mut Channel<Msg>,
    diagnostics: &mut Diagnostics,
    password: Zeroizing<String>,
) -> Result<(), Failure> {
    let prompt = async {
        loop {
            match channel.wait().await {
                Some(ChannelMsg::ExtendedData { ext: 1, data }) => {
                    diagnostics.append(&data)?;
                    if diagnostics.sentinel.as_ref().is_some_and(|s| {
                        diagnostics
                            .bytes
                            .windows(s.len())
                            .any(|w| w == s.as_bytes())
                    }) {
                        return Ok(());
                    }
                }
                Some(
                    ChannelMsg::Eof
                    | ChannelMsg::Close
                    | ChannelMsg::ExitStatus { .. }
                    | ChannelMsg::ExitSignal { .. }
                    | ChannelMsg::Failure,
                )
                | None => {
                    return Err(diagnostics
                        .failure()
                        .unwrap_or_else(|| transport("sudo exited before prompt")));
                }
                Some(ChannelMsg::Data { .. }) => {
                    return Err(transport("unexpected stdout before SFTP initialization"));
                }
                _ => {}
            }
        }
    };
    match timeout(Duration::from_millis(2500), prompt).await {
        // A cached credential or NOPASSWD rule leaves the server waiting for INIT.
        Err(_) if diagnostics.bytes.is_empty() => return Ok(()),
        Err(_) => return Err(Failure::Timeout),
        Ok(result) => result?,
    }
    // Bytes keeps the zeroizing owner alive until SSH releases the last slice.
    let mut line = Zeroizing::new(Vec::with_capacity(password.len() + 1));
    line.extend_from_slice(password.as_bytes());
    line.push(b'\n');
    drop(password);
    channel
        .data_bytes(Bytes::from_owner(line))
        .await
        .map_err(|_| transport("send sudo response"))
}

/// An SFTP server started through sudo, before the SFTP handshake.
pub struct Elevated {
    pub stream: Stream,
    pub check: Check,
}

pub type Stream = tokio::io::Join<tokio::io::DuplexStream, Box<dyn tokio::io::AsyncWrite + Send + Unpin>>;

/// Tells after the handshake whether sudo let us in.
pub struct Check {
    diagnostics: Arc<Mutex<Diagnostics>>,
    pump: tokio::task::JoinHandle<()>,
}

impl Check {
    /// Completes when sudo or the SFTP server ends instead of answering.
    pub async fn ended(&mut self) {
        let _ = (&mut self.pump).await;
    }

    /// The handshake succeeded.
    pub fn succeeded(self) {
        let mut diagnostics = self.diagnostics.lock().unwrap_or_else(PoisonError::into_inner);
        diagnostics.sentinel = None;
        diagnostics.bytes.zeroize();
        diagnostics.initialized = true;
    }

    /// The handshake failed: say why, if sudo said so.
    pub async fn failed(mut self, fallback: &str) -> Failure {
        if !self.pump.is_finished() {
            let _ = timeout(CLOSE_WAIT, &mut self.pump).await;
        }
        let diagnostics = self.diagnostics.lock().unwrap_or_else(PoisonError::into_inner);
        diagnostics.failure().unwrap_or_else(|| transport(fallback))
    }
}

/// Where sudo is installed.
pub const SUDO_PATHS: &[&str] = &["/usr/bin/sudo", "/usr/local/bin/sudo", "/bin/sudo", "/run/wrappers/bin/sudo"];

/// Start the server's own SFTP server as root. `nonce` makes the password
/// prompt one nobody else can print.
pub async fn open_elevated_sftp(
    opener: &impl ChannelOpener,
    password: Option<Zeroizing<String>>,
    nonce: &str,
    sudo_paths: &[String],
) -> Result<Elevated, Failure> {
    let server_path = probe_sftp_server_path(opener, START_TIMEOUT).await?;
    let mut diagnostics = Diagnostics {
        sentinel: password.as_ref().map(|_| Zeroizing::new(format!("OXIDE_SUDO_{nonce}:"))),
        ..Default::default()
    };
    let command = build_sudo_sftp_exec_command(
        DEFAULT_SUDO_USER,
        &server_path,
        diagnostics.sentinel.as_ref().map(|s| s.as_str()),
    )?;
    // Only sudo from a system folder may see the password.
    let arguments = command.strip_prefix("sudo").unwrap_or_default();
    let command = crate::shell::encoded_posix_shell_command(&format!(
        "for s in {}; do [ -x \"$s\" ] && exec \"$s\"{arguments}; done; echo 'sudo: command not found' >&2; exit 127",
        sudo_paths.iter().map(|path| crate::shell::shell_quote(path)).collect::<Vec<_>>().join(" "),
    ));
    let mut channel = timeout(START_TIMEOUT, opener.open_channel())
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|_| transport("open sudo channel"))?;
    let start = async {
        channel.exec(true, command).await.map_err(|_| transport("execute sudo"))?;
        if let Some(password) = password {
            answer_prompt(&mut channel, &mut diagnostics, password).await?;
        }
        Ok(())
    };
    if let Err(error) = timeout(START_TIMEOUT, start).await.unwrap_or(Err(Failure::Timeout)) {
        let _ = timeout(CLOSE_WAIT, channel.close()).await;
        return Err(error);
    }

    let (mut input, output) = channel.split();
    let writer: Box<dyn tokio::io::AsyncWrite + Send + Unpin> = Box::new(output.make_writer());
    let (mut bridge, reader) = tokio::io::duplex(256 * 1024);
    let diagnostics = Arc::new(Mutex::new(diagnostics));
    let captured = diagnostics.clone();
    let pump = tokio::spawn(async move {
        while let Some(message) = input.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    if bridge.write_all(&data).await.is_err() {
                        break;
                    }
                }
                ChannelMsg::ExtendedData { ext: 1, data } => {
                    if captured.lock().unwrap_or_else(PoisonError::into_inner).append(&data).is_err() {
                        break;
                    }
                }
                ChannelMsg::ExitStatus { .. } | ChannelMsg::ExitSignal { .. } => {
                    // Signal EOF to INIT but drain any final diagnostics until channel EOF.
                    let _ = bridge.shutdown().await;
                }
                ChannelMsg::Eof | ChannelMsg::Close | ChannelMsg::Failure => break,
                _ => {}
            }
        }
        drop(bridge);
        let _ = timeout(CLOSE_WAIT, output.close()).await;
    });
    Ok(Elevated { stream: tokio::io::join(reader, writer), check: Check { diagnostics, pump } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use SftpElevationError::*;

    #[test]
    fn sudo_arguments_reject_options_traversal_and_shell_syntax() {
        assert_eq!(validate_sudo_user(" svc_1.a-b ").unwrap(), "svc_1.a-b");
        assert_eq!(
            validate_sftp_server_path(" /opt/a+b_1.2/sftp-server ").unwrap(),
            "/opt/a+b_1.2/sftp-server"
        );
        for user in [
            "",
            "-u",
            "a b",
            "a;id",
            "a'b",
            "a\nb",
            "a$(id)",
            &"a".repeat(65),
        ] {
            assert!(
                matches!(validate_sudo_user(user), Err(InvalidUser(_))),
                "{user:?}"
            );
        }
        for path in [
            "/",
            "../server",
            "bin/server",
            "/a/../b",
            "/a b",
            "/a;id",
            "/a\"b",
            "/a'b",
            "/a$HOME",
            "/a|id",
            "/a\nb",
            "/a\0b",
            &format!("/{}", "x".repeat(256)),
        ] {
            assert!(
                matches!(validate_sftp_server_path(path), Err(InvalidServerPath(_))),
                "{path:?}"
            );
        }
    }

    #[test]
    fn sudo_exec_uses_direct_commands_and_redacts_invalid_prompts() {
        let prompt = Some("TEST_1-x:");
        for (user, marker, expected) in [
            ("root", None, "sudo -n -- /bin/server"),
            ("ops", None, "sudo -n -u ops -- /bin/server"),
            ("root", prompt, "sudo -k -S -p TEST_1-x: -- /bin/server"),
            ("ops", prompt, "sudo -k -S -p TEST_1-x: -u ops -- /bin/server"),
        ] {
            assert_eq!(
                build_sudo_sftp_exec_command(user, "/bin/server", marker).unwrap(),
                expected
            );
        }
        let invalid = "TEST_MARKER;id";
        let error = build_sudo_sftp_exec_command("root", "/bin/server", Some(invalid)).unwrap_err();
        assert!(!format!("{error} {error:?}").contains("TEST_MARKER"));
    }

    #[test]
    fn sudo_errors_distinguish_policy_authentication_and_missing_executables() {
        for (message, expected) in [
            (
                "no tty present and no askpass program specified",
                RequireTty,
            ),
            ("requiretty: a password is required", RequireTty),
            ("user is not in the sudoers file", NotPermitted),
            ("not allowed to execute sftp-server", NotPermitted),
            ("sudo: command not found", SudoUnavailable),
            ("sh: sudo: not found", SudoUnavailable),
            ("Sorry, try again.", AuthFailed),
            ("incorrect password", AuthFailed),
            ("authentication failure", AuthFailed),
            ("a password is required", PasswordRequired),
            (
                "sudo: /bin/sftp-server: command not found",
                InternalSftpOnly,
            ),
            ("No such file or directory", InternalSftpOnly),
        ] {
            assert_eq!(
                classify_sudo_stderr(message, None, false),
                Some(expected),
                "{message}"
            );
        }
        let marker = Some("PROMPT:");
        assert_eq!(
            classify_sudo_stderr("PROMPT:PROMPT:", marker, true),
            Some(AuthFailed)
        );
        assert_eq!(classify_sudo_stderr("PROMPT:", marker, true), None);
        assert_eq!(classify_sudo_stderr("", None, false), None);
    }
}

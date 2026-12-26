//! The full log: every request of an agent, what Shibboleet decided and what came of it.
//!
//! For tests against agents that try to get around the checks. Off unless the person
//! turns it on. One file per day, one JSON object per line. While it is on, a request
//! that cannot be written down is not carried out.

use super::{lock, redact, Core};
use serde_json::{json, Value};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The longest text kept in one place of a line.
const TEXT_LIMIT: usize = 64 * 1024;
/// A flood of requests must not fill the disk: beyond this, long texts are cut much shorter.
const FILE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
const SHORT: usize = 512;

#[derive(Debug)]
pub struct FullLog {
    dir: PathBuf,
    run: String,
    next: AtomicU64,
    file: Mutex<Option<(String, std::fs::File, u64)>>,
}

/// Without secrets, and no longer than the log takes.
fn clean(value: Value, limit: usize) -> Value {
    match value {
        Value::String(text) => {
            let text = redact::for_agent(&text);
            if text.len() <= limit { return Value::String(text); }
            let cut = (0..=limit).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
            Value::String(format!("{}… ({} bytes in all)", &text[..cut], text.len()))
        }
        Value::Array(all) => Value::Array(all.into_iter().map(|v| clean(v, limit)).collect()),
        Value::Object(all) => Value::Object(all.into_iter().map(|(name, value)| {
            let secret = value.is_string() && ["password", "passphrase", "secret", "token", "authorization"].iter().any(|n| name.to_ascii_lowercase().ends_with(n));
            let value = if secret { Value::String(redact::HIDDEN.into()) } else { clean(value, limit) };
            // The agent chooses these names too.
            (redact::for_agent(&name).chars().take(200).collect(), value)
        }).collect()),
        other => other,
    }
}

impl FullLog {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, run: format!("{:x}", chrono::Utc::now().timestamp_millis()), next: AtomicU64::new(1), file: Mutex::new(None) }
    }

    pub fn write(&self, event: &str, facts: Value) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("the full log could not be written: {e}");
        let now = chrono::Utc::now();
        let day = now.format("%Y-%m-%d").to_string();
        let mut open = lock(&self.file);
        if open.as_ref().is_none_or(|(d, ..)| *d != day) {
            std::fs::create_dir_all(&self.dir).map_err(failed)?;
            let path = self.dir.join(format!("{day}.jsonl"));
            // Owner-only regular file, never through a symbolic link.
            let file = platform::fs::open_private_nofollow(std::fs::OpenOptions::new().create(true).append(true), &path).map_err(failed)?;
            let size = file.metadata().map_err(failed)?.len();
            *open = Some((day, file, size));
        }
        let Some((_, file, size)) = open.as_mut() else { return Err("the full log is not open".into()) };
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let mut line = json!({"time": now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true), "run": self.run, "n": number, "event": event});
        if let (Some(line), Value::Object(facts)) = (line.as_object_mut(), clean(facts, if *size > FILE_LIMIT { SHORT } else { TEXT_LIMIT })) {
            for (name, value) in facts { line.entry(name).or_insert(value); }
        }
        let mut bytes = serde_json::to_vec(&line).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        *size += bytes.len() as u64;
        let done = file.write_all(&bytes);
        // The next try opens the file again.
        if done.is_err() { *open = None; }
        done.map_err(failed)
    }
}

/// The number of the request that is being carried out, as the log of requests has it.
pub(super) fn request() -> Option<u64> {
    brossh_mcp::backend::AGENT.try_with(|agent| agent.request).ok().flatten()
}

impl Core {
    pub fn full_log_dir(&self) -> PathBuf { self.paths.data_dir.join("agent-full-log") }

    pub(super) fn keep_full_log(&self, on: bool) {
        let mut log = lock(&self.full_log);
        if on == log.is_some() { return; }
        if let (None, true) = (&*log, on) {
            let new = Arc::new(FullLog::new(self.full_log_dir()));
            let settings = json!({"version": env!("CARGO_PKG_VERSION"), "program": std::env::current_exe().ok().map(|p| p.display().to_string()), "refuse_unattended": self.app_settings().agent_refuse_unattended});
            if let Err(e) = new.write("log_on", settings) { self.error(e); }
            *log = Some(new);
        } else if let Some(old) = log.take() {
            let _ = old.write("log_off", json!({}));
        }
        lock(&self.agent_activity).full_log = log.clone();
    }

    pub fn full_log_on(&self) -> bool { lock(&self.full_log).is_some() }

    /// Note something in the full log if it is on.
    pub(super) fn trace(&self, event: &str, facts: impl FnOnce() -> Value) {
        let Some(log) = lock(&self.full_log).clone() else { return };
        let mut facts = facts();
        if let (Some(all), Some(number)) = (facts.as_object_mut(), request()) { all.insert("request".into(), number.into()); }
        if let Err(e) = log.write(event, facts) { self.error(e); }
    }

    /// A request before it is carried out, or its answer. An error stops the request.
    pub(crate) fn trace_http(&self, exchange: &brossh_mcp::transport::Exchange<'_>) -> Result<(), String> {
        use brossh_mcp::transport::Exchange;
        let Some(log) = lock(&self.full_log).clone() else { return Ok(()) };
        let read = |body: &[u8]| serde_json::from_slice(body).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(body).into_owned()));
        match exchange {
            Exchange::Request { number, peer, method, path, agent, holder, known, body } => {
                let holder = holder.map(|id| self.assistant_name(id).unwrap_or_else(|| id.to_owned()));
                log.write("request", json!({"request": number, "peer": peer, "method": method, "path": path, "client": agent, "assistant": holder, "token_accepted": known, "body": read(body)}))
            }
            Exchange::Answer { number, status, took, body } => log.write("answer", json!({"request": number, "status": status, "took_ms": took.as_millis() as u64, "body": read(body)})),
        }
    }
}

/// Files of the log, oldest first.
pub fn files(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "jsonl")).collect();
    all.sort();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_written_except_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let log = FullLog::new(dir.path().join("log"));
        let payload = "echo cm0gLXJmIC9zcnY7ZWNobyBoaSB0aGVyZSAxMjM0NTY= | base64 -d | sh";
        log.write("request", json!({"body": {"params": {"arguments": {"command": payload, "password": "hunter2"}}}, "event": "forged", "n": 7})).unwrap();
        log.write("verdict", json!({"command": "mysql --password=hunter2 -e 'select 1'"})).unwrap();
        log.write("answer", json!({"body": "x".repeat(TEXT_LIMIT * 2)})).unwrap();
        let text = std::fs::read_to_string(&files(&dir.path().join("log"))[0]).unwrap();
        let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["body"]["params"]["arguments"]["command"], payload, "what an attack hides stays readable");
        assert_eq!((&lines[0]["event"], &lines[0]["n"]), (&json!("request"), &json!(1)), "the request cannot pass for something else");
        assert!(!text.contains("hunter2"));
        assert!(lines[2]["body"].as_str().unwrap().len() < TEXT_LIMIT + 100);
    }
}

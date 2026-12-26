use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use psrp_rs::{Command, HostDefaultData, HostInfo, Pipeline, PipelineEvent, ProgressRecord, PsHost, PsObject, PsValue, PsrpError, PsrpTransport, RunspacePool, RunspacePoolState, FromPsObject};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::editor::{Editor, Key};
use crate::{Input, Keyboard, Output, Problem};

const ERROR: &str = "\x1b[91m";
const NOTE: &str = "\x1b[93m";
const PLAIN: &str = "\x1b[0m";

/// .NET names the colours in another order than terminals do.
fn color(console: i32, background: bool) -> String {
    let code = [30, 34, 32, 36, 31, 35, 33, 37, 90, 94, 92, 96, 91, 95, 93, 97].get(usize::try_from(console).unwrap_or(7)).copied().unwrap_or(37);
    format!("\x1b[{}m", if background { code + 10 } else { code })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> { mutex.lock().unwrap_or_else(PoisonError::into_inner) }

/// A command asks the person.
struct Question { prompt: String, secret: bool, answer: oneshot::Sender<String> }

/// What PowerShell on the other side takes for its window.
pub(crate) struct Host {
    output: Arc<dyn Output>,
    /// What was written since the last line break: the question in front of an answer.
    unfinished: Mutex<String>,
    questions: mpsc::UnboundedSender<Question>,
    size: (u16, u16),
}

/// The part of the console on this side.
pub struct Console { host: Arc<Host>, questions: mpsc::UnboundedReceiver<Question>, size: (u16, u16) }

fn host_info((cols, rows): (u16, u16)) -> HostInfo {
    let size = |height| psrp_rs::Size::new(i32::from(cols.max(20)), height);
    let window = size(i32::from(rows.max(5)));
    HostInfo::with_default_data(HostDefaultData {
        buffer_size: size(3000), window_size: window, max_window_size: window, max_physical_window_size: window, window_title: "Shibboleet".into(), ..Default::default()
    })
}

impl Host {
    pub(crate) fn new(size: (u16, u16), output: Arc<dyn Output>) -> (Arc<Self>, Console) {
        let (sender, questions) = mpsc::unbounded_channel();
        let host = Arc::new(Self { output, unfinished: Mutex::default(), questions: sender, size });
        (host.clone(), Console { host, questions, size })
    }

    fn show(&self, text: &str) {
        let text = text.replace("\r\n", "\n");
        let mut unfinished = lock(&self.unfinished);
        match text.rsplit_once('\n') { Some((_, last)) => *unfinished = last.to_owned(), None => unfinished.push_str(&text) }
        self.output.write(&text.replace('\n', "\r\n"));
    }

    fn show_line(&self, style: &str, text: &str) { self.show(&if style.is_empty() { format!("{text}\n") } else { format!("{style}{text}{PLAIN}\n") }); }

    /// Something of ours begins at the left.
    fn new_line(&self) { if !lock(&self.unfinished).is_empty() { self.show("\n"); } }

    async fn ask(&self, prompt: &str, secret: bool) -> Result<String, PsrpError> {
        self.show(prompt);
        let (answer, answered) = oneshot::channel();
        let prompt = std::mem::take(&mut *lock(&self.unfinished));
        self.questions.send(Question { prompt, secret, answer }).map_err(|_| PsrpError::Stopped)?;
        answered.await.map_err(|_| PsrpError::Stopped)
    }

    fn headline(&self, caption: &str, message: &str) {
        for text in [caption, message] { if !text.is_empty() { self.show_line("", text); } }
    }
}

/// The key of a choice such as "&Yes", and its name.
fn choice(label: &str) -> (String, String) {
    let name = label.replace('&', "");
    let key = label.split_once('&').and_then(|(_, rest)| rest.chars().next()).map_or_else(|| name.clone(), |c| c.to_uppercase().to_string());
    (key, name)
}

#[async_trait::async_trait]
impl PsHost for Host {
    fn host_info(&self) -> HostInfo { host_info(self.size) }
    async fn write_line(&self, text: &str) { self.show_line("", text); }
    async fn write(&self, text: &str) { self.show(text); }
    async fn write_colored(&self, foreground: i32, background: i32, text: &str, line: bool) {
        // Grey on black is what we told PowerShell the window has; here it is the colour scheme.
        let mut style = String::new();
        if foreground != 7 { style.push_str(&color(foreground, false)); }
        if background != 0 { style.push_str(&color(background, true)); }
        if line { self.show_line(&style, text); } else if style.is_empty() { self.show(text); } else { self.show(&format!("{style}{text}{PLAIN}")); }
    }
    async fn write_error_line(&self, text: &str) { self.show_line(ERROR, text); }
    async fn write_warning_line(&self, text: &str) { self.show_line(NOTE, &format!("WARNING: {text}")); }
    async fn write_verbose_line(&self, text: &str) { self.show_line(NOTE, &format!("VERBOSE: {text}")); }
    async fn write_debug_line(&self, text: &str) { self.show_line(NOTE, &format!("DEBUG: {text}")); }

    async fn read_line(&self) -> Result<String, PsrpError> { self.ask("", false).await }
    async fn read_line_as_secure_string(&self) -> Result<String, PsrpError> { self.ask("", true).await }

    async fn prompt_for_choice(&self, caption: &str, message: &str, choices: &[(String, String)], default: i32) -> Result<i32, PsrpError> {
        self.headline(caption, message);
        let keys: Vec<_> = choices.iter().map(|(label, _)| choice(label)).collect();
        let usual = usize::try_from(default).ok().filter(|at| *at < keys.len());
        let mut question: String = keys.iter().map(|(key, name)| format!("[{key}] {name}  ")).collect();
        question.push_str("[?] Help");
        if let Some(at) = usual { question.push_str(&format!(" (default is \"{}\")", keys[at].0)); }
        question.push_str(": ");
        loop {
            let answer = self.ask(&question, false).await?;
            let answer = answer.trim();
            if answer == "?" { for ((key, _), (_, help)) in keys.iter().zip(choices) { self.show_line("", &format!("{key} - {help}")); } continue; }
            let picked = if answer.is_empty() { usual } else { keys.iter().position(|(key, name)| key.eq_ignore_ascii_case(answer) || name.eq_ignore_ascii_case(answer)) };
            if let Some(at) = picked { return Ok(i32::try_from(at).unwrap_or(default)); }
        }
    }

    async fn prompt_typed(&self, caption: &str, message: &str, fields: &[(String, String)]) -> Result<Vec<PsValue>, PsrpError> {
        self.headline(caption, message);
        let mut values = Vec::new();
        for (field, kind) in fields {
            values.push(match kind.as_str() {
                "SecureString" => PsValue::SecureString(self.ask(&format!("{field}: "), true).await?),
                "PSCredential" => {
                    let (user, password) = self.get_credential("", field, "").await?;
                    PsValue::Object(PsObject::new().with("UserName", PsValue::String(user)).with("Password", PsValue::SecureString(password)))
                }
                kind if kind.ends_with("[]") => {
                    let mut list = Vec::new();
                    loop {
                        let item = self.ask(&format!("{field}[{}]: ", list.len()), false).await?;
                        if item.is_empty() { break PsValue::List(list); }
                        list.push(PsValue::String(item));
                    }
                }
                _ => PsValue::String(self.ask(&format!("{field}: "), false).await?),
            });
        }
        Ok(values)
    }

    async fn get_credential(&self, caption: &str, message: &str, user: &str) -> Result<(String, String), PsrpError> {
        self.headline(caption, message);
        let user = if user.is_empty() { self.ask("User: ", false).await? } else { user.to_owned() };
        let password = self.ask(&format!("Password for {user}: "), true).await?;
        Ok((user, password))
    }
}

/// Why a command came to its end.
enum End { Done(Vec<PsValue>), Failed(String), Stopped, Lost(Problem), Closed }

struct Session<'a, T: PsrpTransport> {
    pool: &'a mut RunspacePool<T>,
    host: Arc<Host>,
    questions: mpsc::UnboundedReceiver<Question>,
    keyboard: &'a mut Keyboard,
    editor: Editor,
    /// Typed ahead.
    keys: VecDeque<u8>,
    size: (u16, u16),
}

impl<T: PsrpTransport> Session<'_, T> {
    fn draw(&self, text: &str) { if !text.is_empty() { self.host.output.write(text); } }

    fn resized(&mut self, size: (u16, u16)) {
        self.size = size;
        self.editor.resize(size.0);
        self.pool.set_host_info(host_info(size));
    }

    /// Run a command. The keyboard goes to its questions, and Ctrl+C stops it.
    async fn run(&mut self, pipeline: Pipeline) -> End {
        let stop = CancellationToken::new();
        let (pool, host, keyboard, editor, keys) = (&mut *self.pool, &self.host, &mut *self.keyboard, &mut self.editor, &mut self.keys);
        let mut new_size = None;
        let (mut closed, mut question): (bool, Option<oneshot::Sender<String>>) = (false, None);
        let result = {
            let running = async {
                let mut values = Vec::new();
                let mut handle = pipeline.start(pool).await?;
                while let Some(event) = handle.next_event_with_cancel(&stop).await? {
                    match event {
                        PipelineEvent::Output(value) => values.push(value),
                        PipelineEvent::Progress(value) => if let Some(p) = ProgressRecord::from_ps_object(&value) { host.output.progress(progress(&p)); },
                        // The rest has been written to the window.
                        _ => {}
                    }
                }
                Ok::<_, PsrpError>(values)
            };
            tokio::pin!(running);
            let mut deadline = None;
            loop {
                let give_up = async { match deadline { Some(at) => tokio::time::sleep_until(at).await, None => std::future::pending().await } };
                tokio::select! {
                    result = &mut running => break Some(result),
                    () = give_up => break None,
                    Some(asked) = self.questions.recv(), if question.is_none() => {
                        let mut out = String::new();
                        editor.begin(&asked.prompt, asked.secret, &mut out);
                        host.output.write(&out);
                        question = Some(asked.answer);
                    }
                    input = keyboard.recv(), if !closed => match input {
                        Some(Input::Keys(bytes)) => keys.extend(bytes),
                        Some(Input::Resize(cols, rows)) => { editor.resize(cols); new_size = Some((cols, rows)); }
                        Some(Input::Close) | None => {
                            closed = true;
                            question = None;
                            stop.cancel();
                            deadline = Some(tokio::time::Instant::now() + Duration::from_secs(3));
                        }
                    },
                }
                if question.is_some() {
                    let mut out = String::new();
                    let key = editor.feed(keys, &mut out);
                    host.output.write(&out);
                    match key {
                        Some(Key::Line(line)) => if let Some(answer) = question.take() { let _ = answer.send(line); },
                        Some(Key::Interrupt) => { question = None; stop.cancel(); }
                        _ => {}
                    }
                } else if let Some(at) = keys.iter().rposition(|key| *key == 3) {
                    keys.drain(..=at);
                    stop.cancel();
                }
            }
        };
        self.host.output.progress(None);
        if let Some(size) = new_size { self.resized(size); }
        if closed { return End::Closed; }
        match result {
            None => End::Closed,
            Some(Ok(values)) => End::Done(values),
            Some(Err(PsrpError::Cancelled | PsrpError::Stopped)) => End::Stopped,
            Some(Err(PsrpError::PipelineFailed(text))) => End::Failed(text),
            Some(Err(error)) if matches!(error, PsrpError::Winrm(_)) || self.pool.state() != RunspacePoolState::Opened => End::Lost(error.into()),
            Some(Err(error)) => End::Failed(error.to_string()),
        }
    }

    async fn prompt(&mut self) -> End {
        match self.run(Pipeline::new("prompt")).await {
            End::Done(values) => {
                let text: String = values.iter().filter_map(PsValue::as_str).collect();
                End::Done(vec![PsValue::String(if text.is_empty() { "PS> ".into() } else { text })])
            }
            End::Failed(_) | End::Stopped => End::Done(vec![PsValue::String("PS> ".into())]),
            end => end,
        }
    }

    /// Whether PowerShell waits for more lines, such as the closing brace of a block.
    async fn is_unfinished(&mut self, text: &str) -> bool {
        if !may_be_unfinished(text) { return false; }
        let parse = "param($text) $errors = $null; [void][Management.Automation.Language.Parser]::ParseInput($text, [ref]$null, [ref]$errors); [bool]($errors | Where-Object IncompleteInput)";
        let command = Command::script(parse).with_param("text", PsValue::String(text.to_owned()));
        matches!(self.run(Pipeline::empty().add_command(command)).await, End::Done(values) if values.first().and_then(PsValue::as_bool) == Some(true))
    }

    async fn complete(&mut self, before: &str, back: bool) -> Option<End> {
        let mut out = String::new();
        if self.editor.next_completion(back, &mut out) { self.draw(&out); return None; }
        let (line, cursor) = self.editor.text();
        let start = before.encode_utf16().count();
        let script = "param($text, $at) $r = TabExpansion2 -inputScript $text -cursorColumn $at; $r.ReplacementIndex; $r.ReplacementLength; $r.CompletionMatches | Select-Object -First 300 -ExpandProperty CompletionText";
        let command = Command::script(script).with_param("text", PsValue::String(format!("{before}{line}")))
            .with_param("at", PsValue::I32(i32::try_from(start + cursor).unwrap_or(i32::MAX)));
        match self.run(Pipeline::empty().add_command(command)).await {
            End::Done(values) => {
                let number = |at: usize| values.get(at).and_then(PsValue::as_i32).and_then(|n| usize::try_from(n).ok());
                if let (Some(index), Some(length)) = (number(0).and_then(|n| n.checked_sub(start)), number(1)) {
                    let found = values[2..].iter().filter_map(PsValue::as_str).map(str::to_owned).collect();
                    self.editor.complete(index, length, found, back, &mut out);
                    self.draw(&out);
                }
                None
            }
            End::Failed(_) | End::Stopped => None,
            end => Some(end),
        }
    }

    /// Read a command, with all its lines.
    async fn read(&mut self) -> Result<Option<String>, End> {
        let mut prompt = match self.prompt().await {
            End::Done(values) => values[0].as_str().unwrap_or_default().to_owned(),
            end => return Err(end),
        };
        self.host.new_line();
        let mut before = String::new();
        let mut out = String::new();
        self.editor.begin(&prompt, false, &mut out);
        loop {
            let key = self.editor.feed(&mut self.keys, &mut out);
            self.draw(&std::mem::take(&mut out));
            match key {
                Some(Key::Line(line)) => {
                    // An empty line ends a block, whatever is missing.
                    let ends = !before.is_empty() && line.trim().is_empty();
                    before.push_str(&line);
                    if ends || !self.is_unfinished(&before).await { return Ok(Some(before)); }
                    before.push('\n');
                    prompt = ">> ".into();
                    self.editor.begin(&prompt, false, &mut out);
                    self.draw(&std::mem::take(&mut out));
                }
                Some(Key::Interrupt) => return Ok(None),
                Some(Key::Complete { back }) => if let Some(end) = self.complete(&before, back).await { return Err(end); },
                Some(Key::Clear) => {
                    self.draw("\x1b[H\x1b[2J\x1b[3J");
                    self.editor.redraw(&mut out);
                    self.draw(&std::mem::take(&mut out));
                }
                None => match self.keyboard.recv().await {
                    Some(Input::Keys(bytes)) => self.keys.extend(bytes),
                    Some(Input::Resize(cols, rows)) => self.resized((cols, rows)),
                    Some(Input::Close) | None => return Err(End::Closed),
                },
            }
        }
    }

    async fn talk(&mut self) -> Result<(), Problem> {
        loop {
            let line = match self.read().await {
                Ok(Some(line)) => line,
                Ok(None) => continue,
                Err(End::Lost(problem)) => return Err(problem),
                Err(_) => return Ok(()),
            };
            match line.trim().to_ascii_lowercase().as_str() {
                "" => continue,
                "exit" => return Ok(()),
                // The window is on this side.
                "cls" | "clear" | "clear-host" => { self.draw("\x1b[H\x1b[2J\x1b[3J"); continue; }
                _ => {}
            }
            let command = Pipeline::empty().with_history(true).add_command(Command::script(line).merging_errors_to_output()).add_command(Command::new("Out-Default"));
            let end = self.run(command).await;
            self.host.new_line();
            match end {
                End::Done(_) => {}
                End::Failed(text) => self.host.show_line(ERROR, &text),
                End::Stopped => self.host.show_line("", "^C"),
                End::Lost(problem) => return Err(problem),
                End::Closed => return Ok(()),
            }
        }
    }
}

/// Only what looks unfinished is worth asking the server about.
fn may_be_unfinished(text: &str) -> bool {
    let count = |c: char| text.matches(c).count();
    text.trim_end().ends_with(['|', '`', ',', '=', '+', '-', '(', '{', '['])
        || [('(', ')'), ('{', '}'), ('[', ']')].into_iter().any(|(open, close)| count(open) > count(close))
        || count('"') % 2 == 1 || count('\'') % 2 == 1 || text.contains("@\"") || text.contains("@'") || count('<') > 0 && text.contains("<#")
}

fn progress(p: &ProgressRecord) -> Option<String> {
    // 1 is a finished one.
    if p.record_type == Some(1) { return None; }
    let mut text = p.activity.clone().unwrap_or_default();
    if let Some(status) = p.status_description.as_deref().filter(|s| !s.trim().is_empty()) { text.push_str(&format!(" · {status}")); }
    if let Some(percent) = p.percent_complete.filter(|n| *n >= 0) { text.push_str(&format!(" · {percent}%")); }
    Some(text.chars().filter(|c| !c.is_control()).take(300).collect())
}

/// Read commands and run them until the person leaves or the connection is lost.
pub async fn run<T: PsrpTransport>(mut pool: RunspacePool<T>, console: Console, keyboard: &mut Keyboard) -> Result<(), Problem> {
    let Console { host, questions, size } = console;
    let mut session = Session { pool: &mut pool, host, questions, keyboard, editor: Editor::new(size.0), keys: VecDeque::new(), size };
    let result = session.talk().await;
    if result.is_ok() { let _ = tokio::time::timeout(Duration::from_secs(3), pool.close()).await; }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_and_colours_are_those_of_powershell() {
        assert_eq!(choice("&Yes"), ("Y".into(), "Yes".into()));
        assert_eq!(choice("Yes to &all"), ("A".into(), "Yes to all".into()));
        assert_eq!(choice("Other"), ("Other".into(), "Other".into()));
        assert_eq!((color(12, false), color(1, true)), ("\x1b[91m".into(), "\x1b[44m".into()));
        assert!(may_be_unfinished("if (1) {") && may_be_unfinished("dir |") && !may_be_unfinished("Get-Date"));
    }
}

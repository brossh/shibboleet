















use crate::automation::Area as _;
use crate::i18n::tr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use egui::FontId;
use egui_term::{FontSettings, PtyEvent, RemoteIo, TerminalBackend, TerminalFont, TerminalView};
use ssh_transport::{PtyOptions, ShellEvent, ShellReader, ShellWriter, SshSession};
use tokio::sync::mpsc;
use vault_core::TerminalTabPreferences;

use crate::command_completion::{PathLookup, SftpProvider};
use crate::core::CommandHistory;
use crate::link::{Link, LinkEvent, LinkInput, LinkSource, Page};
use crate::local_suggestions::{InlineSuggestions, InputState};
use crate::scrollback_search::ScrollbackSearch;
use crate::shell_cwd::{self, ShellCwd};
use crate::terminal_actions::{self, TerminalAction};
use crate::terminal_settings::{self, SettingsPanel, TerminalFontChoice, TerminalPrefsStore};
use crate::theme::{icon_button, Tokens};


/// How a terminal is placed among the panes of its tab.
#[derive(Clone, Copy)]
pub(crate) struct PaneHost {
    /// The window can split and close panes.
    pub tools: bool,
    /// There are other panes beside this one.
    pub several: bool,
    /// Typing goes to this pane.
    pub active: bool,
    /// A menu was open when the frame began: Escape that closes it is not for the shell.
    pub menu_open: bool,
}

pub(crate) enum PaneCommand { Split(crate::pane_layout::SplitAxis), Close }

#[derive(Default)]
pub(crate) struct PaneOutput {
    pub command: Option<PaneCommand>,
    /// The title of the pane, by which it is dragged.
    pub handle: Option<egui::Response>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Question { ClearScreen, ClearScrollback, Reconnect }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyOwner {
    
    Emulator,
    
    
    Search,
    Palette,
}


pub enum TermInput {
    Bytes(Vec<u8>),
    AgentBytes(Vec<u8>, tokio_util::sync::CancellationToken),
    Execute(crate::terminal_agent::Request),
    InterruptAgent,
    
    ObservedBytes(Vec<u8>),
    Reply(Vec<u8>),
    
    
    Probe(Vec<u8>, tokio::sync::oneshot::Receiver<()>),
    /// Input the person agreed to send to a protected server.
    Confirmed(Vec<u8>),
    Resize(u16, u16),
    
    Close,
}



#[derive(Clone)]
pub struct TerminalHandle {
    pub id: String,
    pub session_id: u64,
    pub profile: String,
    pub title: Arc<Mutex<String>>,
    pub size: Arc<Mutex<(u16, u16)>>,
    pub closed: Arc<std::sync::atomic::AtomicBool>,
    pub input: mpsc::UnboundedSender<TermInput>,
    pub agent: Arc<crate::terminal_agent::Agent>,
    /// Live terminal contents, once the terminal is open.
    pub screen: Arc<Mutex<Option<egui_term::RemoteFeed>>>,
    /// Writes the output into a file, if the profile asks for it.
    pub recorder: Arc<Mutex<Option<crate::record::Recorder>>>,
    /// The folder the shell is in, if that is known.
    pub folder: Arc<Mutex<Option<String>>>,
}

impl TerminalHandle {
    /// What the terminal shows right now, without trailing blanks.
    pub fn screen_text(&self) -> String {
        lock(&self.screen).as_ref().map_or_else(String::new, |feed| {
            feed.inspect(|grid, _| shell_cwd::screen_text(grid))
        })
    }

    /// A program such as vim draws the whole terminal.
    pub fn full_screen(&self) -> bool {
        lock(&self.screen).as_ref().is_some_and(|feed| feed.inspect(|grid, mode| shell_cwd::screen(grid, mode).alt))
    }
}


pub struct BroadcastInput {
    pub enabled: AtomicBool,
    core: std::sync::Weak<crate::core::Core>,
}

impl BroadcastInput {
    pub fn new(core: &Arc<crate::core::Core>) -> Self {
        Self {
            enabled: AtomicBool::new(false),
            core: Arc::downgrade(core),
        }
    }

    fn send(&self, source: &str, bytes: &[u8]) {
        if self.enabled.load(Ordering::Relaxed) {
            if let Some(core) = self.core.upgrade() {
                core.broadcast_terminal_input(source, bytes);
            }
        }
    }
}

struct ChannelIo {
    broadcast: Option<Arc<BroadcastInput>>,
    id: String,
    tx: mpsc::UnboundedSender<TermInput>,
    
    alt_backspace: bool,
    input_context: InputState,
    agent: Arc<crate::terminal_agent::Agent>,
}

impl RemoteIo for ChannelIo {
    fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            if bytes.contains(&3) { self.agent.cancel(); }
            self.agent.set_ready(false);
            audit::info(
                "terminal",
                "input",
                || audit::json!({"length":bytes.len()}),
            );
            lock(&self.input_context).input(&bytes);
            let bytes = backspace(bytes, self.alt_backspace);
            if let Some(broadcast) = &self.broadcast {
                broadcast.send(&self.id, &bytes);
            }
            let _ = self.tx.send(TermInput::ObservedBytes(bytes));
        }
    }
    fn write_reply(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(TermInput::Reply(bytes));
    }
    fn resize(&self, cols: u16, rows: u16) {
        let _ = self.tx.send(TermInput::Resize(cols, rows));
    }
}



fn agent_socket(enabled: bool) -> Option<std::path::PathBuf> {
    if !enabled {
        return None;
    }
    let socket = platform::ipc::default_agent();
    if socket.is_none() {
        log::warn!("agent forwarding is on but not possible: {}", platform::ipc::NO_AGENT);
    }
    socket
}



fn x11_target(p: &TerminalTabPreferences) -> Option<ssh_transport::X11Target> {
    if !p.x11_forwarding {
        return None;
    }
    let display = match p.x11_display.trim() {
        "" => std::env::var("DISPLAY").unwrap_or_default(),
        d => d.to_string(),
    };
    if display.is_empty() {
        log::warn!("X11 forwarding is on but no display is set; not forwarding");
        return None;
    }
    let cookie = std::process::Command::new("xauth")
        .args(["list", &display])
        .output()
        .ok()
        .and_then(|o| xauth_cookie(&String::from_utf8_lossy(&o.stdout)));
    if cookie.is_none() {
        log::info!("no xauth cookie for {display}; connecting without one");
    }
    Some(ssh_transport::X11Target { display, cookie })
}


fn xauth_cookie(list: &str) -> Option<Vec<u8>> {
    let hex = audit::observe(
        list.lines().find_map(|l| {
            let f: Vec<_> = l.split_whitespace().collect();
            (f.len() == 3 && f[1] == "MIT-MAGIC-COOKIE-1").then(|| f[2].to_string())
        }),
        "terminal",
        "xauth_cookie",
        file!(),
        line!(),
    )?;
    (0..hex.len())
        .step_by(2)
        .map(|i| {
            hex.get(i..i + 2)
                .and_then(|b| u8::from_str_radix(b, 16).ok())
        })
        .collect()
}


const APP_CURSOR_ON: &[u8] = b"\x1b[?1h";


fn backspace(bytes: Vec<u8>, alt: bool) -> Vec<u8> {
    if alt && bytes == [0x7f] {
        vec![0x08]
    } else {
        bytes
    }
}

#[derive(Debug, Clone, Default)]
struct Shared {
    connected: bool,
    
    ended: Option<String>,
    
    exit_code: Option<u32>,
    
    session_lost: bool,
}


fn feed_output(
    feed: &egui_term::RemoteFeed,
    scanner: &mut crate::shell_integration::MarkScanner,
    zones: &Mutex<crate::shell_integration::Zones>,
    bytes: &[u8],
) {
    let found = scanner.scan(bytes);
    if found.is_empty() {
        feed.feed(bytes);
        return;
    }
    let offsets: Vec<usize> = found.iter().map(|(offset, _)| *offset).collect();
    let positions = feed.feed_marked(bytes, &offsets);
    let mut zones = lock(zones);
    for ((_, mark), at) in found.into_iter().zip(positions) {
        if !at.alt_screen {
            zones.apply(mark, at.row, at.column);
        }
    }
}


static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Numbers for terminals without an SSH session, far from those of the sessions.
static NEXT_LINK: AtomicU64 = AtomicU64::new(3 << 62);

/// What a terminal is opened on. The rest is the same for all.
pub enum Source {
    Ssh(SshSession),
    Link { open: crate::link::Opener, start: tokio::sync::oneshot::Receiver<()>, before: Option<Arc<AtomicBool>> },
    /// Something has to be entered first.
    Idle,
}

impl From<SshSession> for Source {
    fn from(session: SshSession) -> Self { Self::Ssh(session) }
}

enum Reader { Shell(ShellReader), Link { output: mpsc::Receiver<LinkEvent>, early: Vec<Vec<u8>>, why: Option<String> } }

impl Reader {
    async fn next(&mut self) -> Option<ShellEvent> {
        match self {
            Self::Shell(reader) => reader.next().await,
            Self::Link { early, .. } if !early.is_empty() => Some(ShellEvent::Output(early.remove(0))),
            Self::Link { output, why, .. } => loop {
                match output.recv().await? {
                    LinkEvent::Connected => {}
                    LinkEvent::Output(bytes) => return Some(ShellEvent::Output(bytes)),
                    LinkEvent::Ended(reason) => *why = Some(reason),
                }
            },
        }
    }

    /// Why a link ended, once everything it used is free again.
    async fn end(self) -> Option<String> {
        let Self::Link { mut output, mut why, .. } = self else { return None; };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while let Some(event) = output.recv().await {
                if let LinkEvent::Ended(reason) = event { why = Some(reason); }
            }
        }).await;
        Some(why.unwrap_or_else(|| "disconnected".into()))
    }
}

#[derive(Clone)]
enum Writer { Shell(ShellWriter), Link(mpsc::UnboundedSender<LinkInput>) }

impl Writer {
    async fn send(&self, bytes: &[u8]) -> Result<(), String> { self.write(bytes, LinkInput::Typed).await }
    /// What the terminal itself answers.
    async fn reply(&self, bytes: &[u8]) -> Result<(), String> { self.write(bytes, LinkInput::Reply).await }
    async fn write(&self, bytes: &[u8], kind: fn(Vec<u8>) -> LinkInput) -> Result<(), String> {
        match self {
            Self::Shell(writer) => writer.send(bytes).await.map_err(|e| e.to_string()),
            Self::Link(input) => input.send(kind(bytes.to_vec())).map_err(|_| "disconnected".into()),
        }
    }
    async fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        match self {
            Self::Shell(writer) => writer.resize(u32::from(cols), u32::from(rows)).await.map_err(|e| e.to_string()),
            Self::Link(input) => input.send(LinkInput::Resize(cols, rows)).map_err(|_| "disconnected".into()),
        }
    }
    async fn close(&self) {
        match self {
            Self::Shell(writer) => { let _ = writer.close().await; }
            Self::Link(input) => { let _ = input.send(LinkInput::Close); }
        }
    }
}

async fn open_ssh(session: &SshSession, pty: &PtyOptions, agent: &crate::terminal_agent::Agent) -> Result<(Reader, Writer), String> {
    // Detect the login shell without sending a probe into the shared PTY.
    if let Ok(Ok(out)) = tokio::time::timeout(std::time::Duration::from_secs(2), session.exec("command sh -c 'cat /proc/$PPID/comm 2>/dev/null || ps -p \"$PPID\" -o comm='; true")).await {
        if let Some(name) = String::from_utf8_lossy(&out.stdout).lines().last() {
            agent.observe_shell(name);
        }
    }
    session.open_shell(pty).await.map(|(reader, writer)| (Reader::Shell(reader), Writer::Shell(writer))).map_err(|e| format!("could not open a shell: {e}"))
}

/// Wait until the other side answers. Until then only the size and the end matter.
async fn open_link(open: crate::link::Opener, start: tokio::sync::oneshot::Receiver<()>, before: Option<Arc<AtomicBool>>, size: &Mutex<(u16, u16)>, rx: &mut mpsc::UnboundedReceiver<TermInput>) -> Result<(Reader, Writer), String> {
    let _ = start.await;
    // The connection this one replaces may hold what it needs, such as a serial port.
    for _ in 0..80 {
        if before.as_ref().is_none_or(|closed| closed.load(Ordering::Acquire)) { break; }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let now = *lock(size);
    let Link { input, mut output } = open(now);
    let mut early = Vec::new();
    loop {
        tokio::select! {
            event = output.recv() => match event {
                Some(LinkEvent::Connected) => return Ok((Reader::Link { output, early, why: None }, Writer::Link(input))),
                Some(LinkEvent::Output(bytes)) => early.push(bytes),
                Some(LinkEvent::Ended(why)) => return Err(why),
                None => return Err("disconnected".into()),
            },
            typed = rx.recv() => match typed {
                Some(TermInput::Resize(cols, rows)) => {
                    *lock(size) = (cols, rows);
                    let _ = input.send(LinkInput::Resize(cols, rows));
                }
                Some(TermInput::Close) | None => return Err("disconnected".into()),
                Some(_) => {}
            },
        }
    }
}

/// The part of a terminal that is not over SSH.
struct Linked {
    source: Box<dyn LinkSource>,
    rt: tokio::runtime::Handle,
    transcript: Arc<Mutex<crate::core::Transcript>>,
    start: Option<tokio::sync::oneshot::Sender<()>>,
}

/// How to open a terminal on a link.
pub struct LinkSettings {
    /// The saved profile, or nothing for an address that was typed.
    pub profile: String,
    pub term_size: (u16, u16),
    pub preferences: TerminalTabPreferences,
    pub snippets: Vec<crate::settings::Snippet>,
}

/// The settings of a terminal without a profile last as long as it does.
struct WindowStore(Mutex<TerminalTabPreferences>);

impl TerminalPrefsStore for WindowStore {
    fn update_terminal(&self, _: &str, edit: &mut dyn FnMut(&mut TerminalTabPreferences)) -> Result<(u64, TerminalTabPreferences), String> {
        let mut preferences = lock(&self.0);
        edit(&mut preferences);
        preferences.clamp();
        Ok((0, preferences.clone()))
    }
}

pub struct TerminalTab {
    pub title: String,
    pub session_id: u64,
    host: String,
    backend: TerminalBackend,
    events: std::sync::mpsc::Receiver<(u64, PtyEvent)>,
    shared: Arc<Mutex<Shared>>,
    
    remote_title: Option<String>,
    window_title_enabled: bool,
    
    close_on_exit_code: Option<i32>,
    handle: TerminalHandle,
    broadcast: Option<Arc<BroadcastInput>>,
    pub snippets: Vec<crate::settings::Snippet>,
    
    registered: Option<std::sync::Weak<crate::core::Core>>,
    log_picker: crate::file_pick::Picker,
    log_text: Option<String>,
    log_error: Option<String>,
    log_write_error: Arc<Mutex<Option<String>>>,
    
    
    fn_keys: Vec<(egui_term::KeyboardBinding, egui_term::BindingAction)>,
    
    bell: crate::bell::Bell,
    
    theme: egui_term::TerminalTheme,
    classic_theme: Option<egui_term::TerminalTheme>,
    share_screen: bool,
    read_cache: Option<(u64, u64, String)>,
    
    
    font_size: Option<f32>,
    inline: InlineSuggestions,
    owner: KeyOwner,
    
    history: Option<CommandHistory>,
    
    lookup: Option<PathLookup>,
    
    cwd: ShellCwd,
    
    seen_end: bool,
    
    
    
    view_id: Option<egui::Id>,
    toolbar_ids: Vec<egui::Id>,
    
    claim_focus: bool,
    
    search: ScrollbackSearch,
    pub palette: crate::command_palette::CommandPalette,
    
    prefs: TerminalTabPreferences,
    
    settings: SettingsPanel,
    store: Option<Arc<dyn TerminalPrefsStore>>,
    font_choice: TerminalFontChoice,
    
    
    pub saved: Option<(u64, TerminalTabPreferences)>,
    reconnect_requested: bool,
    /// What stands out in the output.
    pub highlighter: Arc<crate::output_highlight::Highlighter>,
    /// The connection is being opened again; the result replaces this terminal.
    pub reconnecting: bool,
    question: Option<Question>,
    guard: Arc<crate::protect::Guard>,
    /// Offer a way back before commands that can close the way to the server.
    pub offer_way_back: bool,
    way_back: Option<crate::way_back_ui::Ask>,
    /// The window with everything that changed since the last visit.
    show_news: bool,
    /// The folder to go to once the shell of a reconnected terminal is ready.
    go_back_to: Option<String>,
    
    zones: Arc<Mutex<crate::shell_integration::Zones>>,
    
    
    hint: Option<(crate::hints::HintMode, u64, usize)>,
    
    hint_action: Box<dyn FnMut(&egui::Context, &crate::hints::HintAction) + Send>,
    
    
    paste_source: Box<dyn Fn() -> Option<String> + Send>,
    pending_paste: Option<PendingPaste>,
    steps: crate::command_steps::CommandSteps,
    snippet_question: Option<crate::command_steps::Question>,
    selection_drag: Option<(egui::Pos2, bool)>,
    links: Option<((u64, usize, usize), Vec<crate::hints::Target>)>,
    /// Explain addresses, ports and process numbers.
    pub live_numbers: bool,
    link: Option<Linked>,
    /// Commands whose text has not been seen in the output yet. It can be a password.
    unseen: Vec<(String, std::time::Instant)>,
    /// The line as it stood after the prompt.
    seen_line: String,
    numbers: Option<((u64, usize, usize), Vec<(crate::hints::Target, crate::live_numbers::Thing)>)>,
    explainer: crate::live_numbers::Explainer,
}

fn native_clipboard_text() -> Option<String> {
    let mut clipboard = crate::ffi::clipboard();
    clipboard.get()
}

#[derive(Default)]
struct PasteReport { invisible: usize, bidi: usize, controls: usize }

fn paste_character_class(c: char) -> u8 {
    match c {
        '\u{200b}'..='\u{200d}' | '\u{feff}' | '\u{2060}'..='\u{2064}' => 1,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => 2,
        '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}' if !matches!(c, '\t' | '\r' | '\n') => 3,
        _ => 0,
    }
}

/// Whether sudo itself is waiting for the password in this line.
pub(crate) fn asks_for_sudo(line: &str) -> bool {
    let line = line.trim_end();
    line.trim_start().starts_with("[sudo") && line.ends_with([':', '\u{ff1a}'])
}

fn scan_paste(text: &str) -> PasteReport {
    let mut report = PasteReport::default();
    for c in text.chars() {
        match paste_character_class(c) {
            1 => report.invisible += 1,
            2 => report.bidi += 1,
            3 => report.controls += 1,
            _ => {}
        }
    }
    report
}

fn defang_paste(text: &str) -> String {
    text.replace("\x1b[200~", "").replace("\x1b[201~", "")
}

struct PendingPaste { text: String, hidden: bool }

impl Drop for TerminalTab {
    fn drop(&mut self) {
        self.handle.agent.cancel();
        let _ = self.handle.input.send(TermInput::Close);
        
        self.search.release();
        if let Some(core) = self.registered.take().and_then(|w| w.upgrade()) {
            core.unregister_terminal(&self.handle.id);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl TerminalTab {
    
    
    
    
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        rt: &tokio::runtime::Handle,
        ctx: egui::Context,
        source: impl Into<Source>,
        session_id: u64,
        title: String,
        term: &str,
        cols: u16,
        rows: u16,
        mut preferences: TerminalTabPreferences,
        transcript: Option<Arc<Mutex<crate::core::Transcript>>>,
        on_open: Box<dyn FnOnce(Result<(), String>) + Send>,
        broadcast: Arc<BroadcastInput>,
        snippets: Vec<crate::settings::Snippet>,
        initial_command: Option<String>,
    ) -> Result<Self, String> {
        preferences.clamp();
        let source = source.into();
        let ssh = match &source { Source::Ssh(session) => Some(session.clone()), _ => None };
        let (tx, mut rx) = mpsc::unbounded_channel::<TermInput>();
        let (event_tx, events) = std::sync::mpsc::channel();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let agent = Arc::new(crate::terminal_agent::Agent::default());
        // The files of the shell and the first command can lead it anywhere.
        agent.person_typed();
        let handle = TerminalHandle {
            id: format!("terminal-{id}"),
            session_id,
            profile: title.clone(),
            title: Arc::new(Mutex::new(title.clone())),
            size: Arc::new(Mutex::new((cols, rows))),
            closed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            input: tx.clone(),
            agent: agent.clone(),
            screen: Arc::default(),
            folder: Arc::default(), recorder: Arc::default(),
        };
        let (size, closed) = (handle.size.clone(), handle.closed.clone());
        let repaint_ctx = ctx.clone();
        let lookup = ssh.as_ref().map(|session| PathLookup::new(
            Arc::new(SftpProvider::new(session.clone())),
            rt.clone(),
            Arc::new(move || repaint_ctx.request_repaint()),
        ));
        let inline = InlineSuggestions::default();
        let input_context = inline.input_context.clone();
        let (mut backend, feed) = audit::observe(
            TerminalBackend::new_remote_with_history(
                id,
                ctx.clone(),
                event_tx,
                Arc::new(ChannelIo {
                    broadcast: Some(broadcast.clone()),
                    id: handle.id.clone(),
                    tx,
                    alt_backspace: preferences.alt_backspace,
                    input_context: input_context.clone(),
                    agent: agent.clone(),
                }),
                preferences.scrollback_lines,
            ),
            "terminal",
            "open",
            file!(),
            line!(),
        )
        .map_err(|e| format!("cannot start the terminal widget: {e}"))?;
        backend.set_cursor_style(terminal_settings::cursor_style(&preferences));
        *lock(&handle.screen) = Some(feed.clone());
        if preferences.application_cursor {
            feed.feed(APP_CURSOR_ON);
        }
        let pty = ssh.as_ref().map(|_| PtyOptions {
            term: term.to_string(),
            cols: u32::from(cols),
            rows: u32::from(rows),
            agent: agent_socket(preferences.agent_forwarding),
            x11: x11_target(&preferences),
        });
        let window_title_enabled = preferences.window_title;
        let s2 = shared.clone();
        let command = if preferences.execute_remote_command {
            preferences.remote_command.trim().to_owned()
        } else {
            String::new()
        };
        let recording = preferences.recording;
        let recorder = handle.recorder.clone();
        let cwd = ShellCwd::new();
        let (tap, inputs) = (cwd.tap.clone(), cwd.inputs.clone());
        let zones = Arc::new(Mutex::new(crate::shell_integration::Zones::default()));
        let task_zones = zones.clone();
        let input_input_context = input_context.clone();
        let writer_agent = agent.clone();
        let guard = Arc::new(crate::protect::Guard::default());
        let (task_guard, writer_guard, screen) = (guard.clone(), guard.clone(), feed.clone());
        rt.spawn(async move {
            let opened = match source {
                Source::Ssh(session) => match &pty { Some(pty) => open_ssh(&session, pty, &agent).await, None => return },
                Source::Link { open, start, before } => open_link(open, start, before, &size, &mut rx).await,
                Source::Idle => {
                    lock(&s2).ended = Some("not connected".into());
                    closed.store(true, Ordering::Release);
                    ctx.request_repaint();
                    return;
                }
            };
            let (mut reader, writer) = match audit::observe(opened, "terminal", "open", file!(), line!()) {
                Ok(rw) => {
                    lock(&s2).connected = true;
                    ctx.request_repaint();
                    on_open(Ok(()));
                    rw
                }
                Err(e) => {
                    on_open(Err(e.clone()));
                    lock(&s2).ended = Some(e);
                    closed.store(true, Ordering::Release);
                    ctx.request_repaint();
                    return;
                }
            };
            let w2 = writer.clone();
            if !command.is_empty() {
                if let Err(e) = audit::observe(w2.send(format!("{command}\n").as_bytes()).await, "terminal", "open", file!(), line!()) {
                    lock(&s2).ended = Some(format!("could not run the profile command: {e}"));
                    closed.store(true, Ordering::Release);
                    w2.close().await;
                    ctx.request_repaint();
                    return;
                }
            }
            if let Some(command) = initial_command {
                if let Err(e) = audit::observe(w2.send(format!("{command}\r").as_bytes()).await, "terminal", "open", file!(), line!()) {
                    lock(&s2).ended = Some(format!("could not run the initial command: {e}"));
                    closed.store(true, Ordering::Release);
                    w2.close().await;
                    ctx.request_repaint();
                    return;
                }
            }
            
            
            let (closed_here, mut closed_rx) = tokio::sync::oneshot::channel::<()>();
            let guard_ctx = ctx.clone();
            let writer_task = tokio::spawn(async move {
                // Input for a protected server; None while the person is being asked.
                let checked = async |mut bytes: Vec<u8>| {
                    let mut patient = true;
                    loop {
                        let line = || Some(screen.inspect(|grid, mode| {
                            let shown = shell_cwd::screen(grid, mode);
                            crate::protect::Line { before: shown.line, after: shell_cwd::after_cursor(grid), alt: shown.alt }
                        }));
                        match writer_guard.check(bytes, patient, line) {
                            crate::protect::Verdict::Send(bytes) => return Some(bytes),
                            crate::protect::Verdict::Hold => { guard_ctx.request_repaint(); return None; }
                            crate::protect::Verdict::Wait(back) => bytes = back,
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                        patient = false;
                    }
                };
                loop {
                    if writer_agent.needs_interrupt() {
                        if w2.send(&[3]).await.is_err() { break; }
                    }
                    if writer_agent.interruption_expired() {
                        writer_agent.fail("Agent command did not stop; its terminal channel was closed");
                        break;
                    }
                    if let Some(wire) = writer_agent.tidy() {
                        if w2.send(wire.as_bytes()).await.is_err() { break; }
                    }
                    let msg = tokio::select! {
                        msg = rx.recv() => match msg { Some(msg) => msg, None => break },
                        _ = tokio::time::sleep(std::time::Duration::from_millis(100)), if writer_agent.has_work() || writer_agent.untidy() => continue,
                    };
                    let r = match msg {
                        TermInput::Execute(request) => {
                            if let Some(wire) = writer_agent.begin(request) {
                                w2.send(wire.as_bytes()).await
                            } else { continue }
                        }
                        TermInput::AgentBytes(b, cancel) => {
                            if cancel.is_cancelled() { continue; }
                            writer_agent.note_input(cancel.clone());
                            lock(&input_input_context).input(&b);
                            inputs.fetch_add(1, Ordering::Release);
                            w2.send(&b).await
                        }
                        TermInput::InterruptAgent => {
                            writer_agent.cancel();
                            continue;
                        }
                        TermInput::Bytes(b) => {
                            writer_agent.set_ready(false);
                            writer_agent.person_typed();
                            // Never what was typed: it can be a password.
                            audit::info("terminal", "agent_input", || audit::json!({"length":b.len()}));
                            
                            let Some(b) = checked(b).await else { continue; };
                            lock(&input_input_context).input(&b);
                            inputs.fetch_add(1, Ordering::Release);
                            w2.send(&b).await
                        }
                        TermInput::ObservedBytes(b) => {
                            writer_agent.set_ready(false);
                            writer_agent.person_typed();
                            let Some(b) = checked(b).await else { continue; };
                            inputs.fetch_add(1, Ordering::Release);
                            w2.send(&b).await
                        }
                        TermInput::Confirmed(b) => {
                            writer_agent.set_ready(false);
                            writer_agent.person_typed();
                            inputs.fetch_add(1, Ordering::Release);
                            w2.send(&b).await
                        }
                        // Device reports answer the shell; they are not user edits.
                        TermInput::Reply(b) => w2.reply(&b).await,
                        TermInput::Probe(b, done) => {
                            if writer_agent.active() { continue; }
                            let r = w2.send(&b).await;
                            if r.is_ok() {
                                
                                
                                let hold = shell_cwd::PROBE_TIMEOUT + std::time::Duration::from_millis(500);
                                let _ = tokio::time::timeout(hold, done).await;
                            }
                            r
                        }
                        TermInput::Resize(c, r) => {
                            *lock(&size) = (c, r);
                            w2.resize(c, r).await
                        }
                        TermInput::Close => break,
                    };
                    if let Err(e) = audit::observe(r, "terminal", "open", file!(), line!()) {
                        log::debug!("terminal write failed: {e}");
                        break;
                    }
                }
                
                
                
                w2.close().await;
                writer_agent.fail("Terminal channel closed");
                let _ = closed_here.send(());
            });
            let mut exit = None;
            let wake = lock(&tap).wake.clone();
            
            
            let mut scanner = crate::shell_integration::MarkScanner::default();
            let mut emit = |bytes: Vec<u8>| {
                if bytes.is_empty() {
                    return;
                }
                feed_output(&feed, &mut scanner, &task_zones, &bytes);
                let ready = feed.inspect(|grid, mode| {
                    let screen = shell_cwd::screen(grid, mode);
                    (!screen.alt && screen.rest_blank
                        && lock(&input_context).prefix().is_empty()
                        && agent.at_shell_prompt(&screen.line)).then_some(screen.line)
                });
                if let Some(prompt) = &ready { task_guard.at_prompt(prompt); }
                agent.set_ready(ready.is_some());
                if recording {
                    if let Some(t) = &transcript {
                        lock(t).push(&bytes);
                    }
                }
            };
            enum Step {
                Event(Option<ShellEvent>),
                Wake,
                Tick,
            }
            loop {
                let deadline = lock(&tap).deadline();
                let step = tokio::select! {
                    e = reader.next() => Step::Event(e),
                    _ = &mut closed_rx => Step::Event(None),
                    _ = wake.notified() => Step::Wake,
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline.unwrap_or_else(std::time::Instant::now))), if deadline.is_some() => Step::Tick,
                };
                let event = match step {
                    Step::Event(e) => e,
                    Step::Wake => continue,
                    Step::Tick => {
                        emit(lock(&tap).tick(std::time::Instant::now()));
                        continue;
                    }
                };
                match event {
                    Some(ShellEvent::Output(bytes)) => {
                        audit::info("terminal", "output", || audit::json!({"session_id":session_id,"bytes":bytes,"text":String::from_utf8_lossy(&bytes)}));
                        let agent_output = agent.active();
                        let bytes = agent.feed(&bytes);
                        {
                            let mut file = lock(&recorder);
                            if let Some(Err(e)) = file.as_mut().map(|file| file.push(&bytes)) {
                                log::error!("recording ended: {e}");
                                *file = None;
                            }
                        }
                        if agent_output && !recording {
                            if let Some(transcript) = &transcript { lock(transcript).push(&bytes); }
                        }
                        lock(&input_context).output(&bytes);
                        emit(lock(&tap).push(&bytes, std::time::Instant::now()));
                    }
                    Some(ShellEvent::Exit(code)) => exit = Some(code),
                    Some(ShellEvent::Closed) | None => break,
                }
            }
            writer_task.abort();
            agent.fail("Terminal channel closed before the agent command completed");
            let lost = ssh.as_ref().and_then(SshSession::lost_reason);
            let reason = match (reader.end().await, exit, &lost) {
                (Some(why), ..) => why,
                (None, Some(code), _) => tr!("shell exited with status {code}", code),
                (None, None, Some(lost)) => tr!("connection lost: {}", lost),
                (None, None, None) => tr("shell closed").to_string(),
            };
            {
                let mut shared = lock(&s2);
                shared.ended = Some(reason);
                shared.exit_code = exit;
                shared.session_lost = lost.is_some();
            }
            closed.store(true, Ordering::Release);
            *lock(&recorder) = None;
            ctx.request_repaint();
        });
        Ok(Self {
            title,
            session_id,
            host: "unknown".into(),
            backend,
            events,
            shared,
            remote_title: None,
            window_title_enabled,
            close_on_exit_code: preferences.close_on_exit_code,
            handle,
            broadcast: Some(broadcast),
            snippets,
            registered: None,
            log_picker: Default::default(),
            log_text: None,
            log_error: None,
            log_write_error: Default::default(),
            fn_keys: crate::fn_keys::bindings(preferences.alt_fn, preferences.alt_shift_fn),
            bell: crate::bell::Bell::new(preferences.beep, Box::new(crate::bell::system_beep)),
            theme: match audit::observe(
                crate::palette::palette(&preferences.palette, &preferences.color_scheme),
                "terminal",
                "open",
                file!(),
                line!(),
            ) {
                Ok(p) => egui_term::TerminalTheme::new(Box::new(p))
                    .with_opacity(f32::from(preferences.opacity) / 100.0),
                Err(e) => {
                    log::warn!("terminal palette: {e}; using the built-in palette");
                    egui_term::TerminalTheme::default()
                        .with_opacity(f32::from(preferences.opacity) / 100.0)
                }
            },
            font_size: None,
            inline,
            owner: KeyOwner::Emulator,
            history: None,
            lookup,
            cwd,
            seen_end: false,
            view_id: None,
            toolbar_ids: Vec::new(),
            claim_focus: true,
            search: ScrollbackSearch::new(("terminal", id)),
            palette: crate::command_palette::CommandPalette::new(id),
            settings: SettingsPanel::new(("terminal", id)),
            prefs: preferences,
            store: None,
            font_choice: TerminalFontChoice::default(),
            reconnect_requested: false,
            highlighter: Default::default(),
            reconnecting: false,
            question: None,
            guard,
            offer_way_back: false,
            way_back: None,
            show_news: false,
            go_back_to: None,
            saved: None,
            zones,
            classic_theme: None,
            share_screen: false,
            read_cache: None,
            hint: None,
            hint_action: Box::new(crate::hints::perform),
            paste_source: Box::new(native_clipboard_text),
            pending_paste: None,
            steps: Default::default(),
            snippet_question: None,
            selection_drag: None,
            links: None,
            live_numbers: false,
            link: None,
            unseen: Vec::new(),
            seen_line: String::new(),
            numbers: None,
            explainer: Default::default(),
        })
    }

    
    
    
    
    /// The same terminal on something other than SSH. `previous` is the one it replaces;
    /// then the connection begins with [`Self::continue_from`].
    pub fn open_link(rt: &tokio::runtime::Handle, ctx: egui::Context, mut source: Box<dyn LinkSource>, settings: LinkSettings, on_open: Box<dyn FnOnce(Result<(), String>) + Send>, broadcast: Arc<BroadcastInput>, previous: Option<&TerminalTab>) -> Result<Self, String> {
        let LinkSettings { profile, term_size: (cols, rows), mut preferences, snippets } = settings;
        // The profile command belongs to the shell of the SSH login.
        preferences.execute_remote_command = false;
        let transcript = previous.and_then(|tab| tab.link.as_ref()).map(|link| link.transcript.clone()).unwrap_or_default();
        let (start, started) = tokio::sync::oneshot::channel();
        let opened = if source.ready() { Source::Link { open: source.open(&ctx), start: started, before: previous.map(|tab| tab.handle.closed.clone()) } } else { Source::Idle };
        let title = format!("{} {}", source.label(), source.address());
        let session_id = NEXT_LINK.fetch_add(1, Ordering::Relaxed);
        let mut tab = Self::open(rt, ctx, opened, session_id, title.trim().to_owned(), "", cols, rows, preferences, Some(transcript.clone()), on_open, broadcast, snippets, None)?;
        tab.handle.profile = profile;
        let start = if previous.is_some() { Some(start) } else { let _ = start.send(()); None };
        tab.link = Some(Linked { source, rt: rt.clone(), transcript, start });
        Ok(tab)
    }

    pub fn link(&self) -> Option<&dyn LinkSource> { self.link.as_ref().map(|link| &*link.source) }

    /// The source for the terminal that takes this place.
    pub fn take_link(&mut self) -> Option<Box<dyn LinkSource>> {
        let link = self.link.as_mut()?;
        let next = link.source.another();
        Some(std::mem::replace(&mut link.source, next))
    }

    pub fn preferences(&self) -> &TerminalTabPreferences { &self.prefs }

    pub fn register(&mut self, core: &Arc<crate::core::Core>) {
        if let Some(session) = core.session(self.session_id) {
            self.host = format!("session-{}", self.session_id);
            let options = session.session.options();
            self.inline.credentials = Some(local_autocomplete::context::ConnectionCredentials {
                host: options.host.clone(),
                
                server_ip: if options.proxy.is_none() {
                    Some(session.session.socket_peer().ip().to_string())
                } else {
                    options
                        .host
                        .parse::<std::net::IpAddr>()
                        .ok()
                        .map(|ip| ip.to_string())
                },
                port: options.port,
                username: options.user.clone(),
                password: session
                    .session
                    .login_password()
                    .map(|p| p.as_str().to_owned()),
            });
        }
        if self.prefs.recording {
            let name = if self.handle.profile.is_empty() { &self.title } else { &self.handle.profile };
            match crate::record::Recorder::start(&core.paths.recordings(), name) {
                Ok(recorder) => *lock(&self.handle.recorder) = Some(recorder),
                Err(e) => core.error(format!("This session is not recorded: {e}")),
            }
        }
        self.registered = Some(Arc::downgrade(core));
        self.history = match self.link() {
            // Agents work in SSH terminals only, so they are not told of this one.
            Some(link) => { core.register_link_terminal(self.handle.clone()); Some(core.link_history(&self.handle.profile, link.label(), &link.address())) }
            None => { core.register_terminal(self.handle.clone()); core.command_history(self.session_id) }
        };
        if let Some(history) = &self.history {
            let mut commands = history
                .with_entries(|entries| entries.take(500).map(str::to_owned).collect::<Vec<_>>());
            commands.reverse();
            lock(&self.inline.input_context).seed_history(commands);
        }
        self.store = Some(if self.link.is_some() && self.handle.profile.is_empty() { Arc::new(WindowStore(Mutex::new(self.prefs.clone()))) }
            else { Arc::new(terminal_settings::CoreStore(Arc::downgrade(core))) });
    }

    
    pub fn set_store(&mut self, store: Arc<dyn TerminalPrefsStore>) {
        self.store = Some(store);
    }

    
    pub fn profile(&self) -> &str {
        &self.handle.profile
    }

    
    
    pub fn apply_preferences(&mut self, prefs: &TerminalTabPreferences) {
        terminal_settings::copy_panel_fields(prefs, &mut self.prefs);
        self.prefs.copy_on_select = prefs.copy_on_select;
        self.prefs.clickable_links = prefs.clickable_links;
        self.backend
            .set_cursor_style(terminal_settings::cursor_style(&self.prefs));
    }

    
    
    fn save_settings(&mut self, typed: TerminalTabPreferences) {
        let Some(store) = &self.store else {
            self.settings.error = Some("this window has no profile store".into());
            return;
        };
        match audit::observe(
            store.update_terminal(&self.handle.profile, &mut |t| {
                terminal_settings::copy_panel_fields(&typed, t)
            }),
            "terminal",
            "save_settings",
            file!(),
            line!(),
        ) {
            Ok((revision, stored)) => {
                self.settings.saved(&typed, &stored);
                self.apply_preferences(&stored);
                self.saved = Some((revision, stored));
            }
            Err(e) => self.settings.error = Some(e),
        }
    }

    pub fn key_owner(&self) -> KeyOwner {
        self.owner
    }

    
    pub fn shell_directory(&self) -> Option<(&str, shell_cwd::Source)> {
        self.cwd.known()
    }

    
    
    pub fn wants_close(&self) -> bool {
        let exit = lock(&self.shared).exit_code;
        matches!((self.close_on_exit_code, exit), (Some(want), Some(got)) if i64::from(want) == i64::from(got))
    }

    pub fn ended(&self) -> Option<String> {
        lock(&self.shared).ended.clone()
    }

    pub fn connected(&self) -> bool {
        lock(&self.shared).connected
    }

    pub fn lost_connection(&self) -> bool {
        lock(&self.shared).session_lost
    }

    /// Take over from a terminal that has ended: its output stays above the new shell.
    pub fn continue_from(&mut self, old: &TerminalTab, focus: bool) {
        self.font_size = old.font_size;
        self.claim_focus = focus;
        self.guard.set(old.guard.is_on());
        if let Some(link) = &mut self.link {
            // After an attempt that failed there is nothing new to tell apart.
            self.backend.continue_from(&old.backend, if old.connected() { "--- reconnected ---" } else { "" });
            if let Some(start) = link.start.take() { let _ = start.send(()); }
            return;
        }
        // A profile command may have started something else than a shell there.
        if !self.prefs.execute_remote_command {
            // The prompt itself is fresher than what was learned from it.
            let line = lock(&old.handle.screen).as_ref().map(|feed| feed.inspect(|grid, mode| shell_cwd::screen(grid, mode).line));
            let folder = |line: &str| match shell_cwd::parse_prompt(line)?.path {
                shell_cwd::PromptPath::Full(path) => Some(path),
                _ => None,
            };
            self.go_back_to = line.as_deref().and_then(folder)
                .or_else(|| old.cwd.known().map(|(path, _)| path.to_owned()))
                // A command was running when the connection broke.
                .or_else(|| old.guard.last_prompt().as_deref().and_then(folder))
                .or_else(|| old.go_back_to.clone())
                .filter(|path| (path.starts_with('/') || path.starts_with("~/")) && !path.chars().any(char::is_control));
        }
        // The output moves over, so the old terminal can be read only until here.
        self.backend.continue_from(&old.backend, "--- reconnected ---");
    }

    /// Mistakes on this server are costly: mark it and ask before dangerous commands.
    pub fn set_protected(&mut self, on: bool) {
        self.guard.set(on);
    }

    #[cfg(test)]
    pub(crate) fn screen_text(&self) -> String {
        self.handle.screen_text()
    }

    /// Everything this terminal still has, a wrapped line as one.
    fn output_lines(&mut self) -> Vec<String> {
        self.backend.sync();
        let mut lines: Vec<String> = self.backend.search_lines(crate::scrollback_search::LINE_CAP).into_iter().map(|line| line.text.trim_end().to_owned()).collect();
        while lines.last().is_some_and(String::is_empty) { lines.pop(); }
        lines
    }

    /// The newest lines with this text and where they are, counted from the first
    /// line of the terminal; and whether there are more.
    pub fn find_in_output(&mut self, query: &crate::scrollback_search::SearchQuery, limit: usize) -> (Vec<(i64, String)>, bool) {
        self.backend.sync();
        let lines = self.backend.search_lines(crate::scrollback_search::LINE_CAP);
        let hits = crate::scrollback_search::search(&lines, query, crate::scrollback_search::HIT_CAP);
        let mut rows: Vec<i32> = hits.matches.iter().map(|hit| hit.line).collect();
        rows.dedup();
        let more = hits.more || rows.len() > limit;
        rows.truncate(limit);
        rows.reverse();
        let scrolled = self.backend.last_content().scrolled as i64;
        let found = rows.into_iter().filter_map(|row| {
            let line = &lines[lines.binary_search_by_key(&row, |line| line.line).ok()?];
            Some((scrolled + i64::from(row), line.text.trim_end().to_owned()))
        }).collect();
        (found, more)
    }

    /// Scroll to a line of `find_in_output`. False when it is not there any more.
    pub fn show_found(&mut self, ctx: &egui::Context, query: crate::scrollback_search::SearchQuery, row: i64, text: &str) -> bool {
        self.backend.sync();
        let wanted = row - self.backend.last_content().scrolled as i64;
        let lines = self.backend.search_lines(crate::scrollback_search::LINE_CAP);
        let Some(line) = lines.iter().filter(|line| line.text.trim_end() == text).min_by_key(|line| (i64::from(line.line) - wanted).abs()) else { return false; };
        if !self.search.is_open() { self.search.open(ctx, self.owner); }
        self.owner = KeyOwner::Search;
        self.claim_focus = false;
        self.search.go_to(ctx, &self.backend, query, line.line)
    }

    #[cfg(test)]
    pub(crate) fn explained_words(&self) -> &[(crate::live_numbers::Thing, egui::Rect)] { &self.explainer.words }

    /// Another server answers in this terminal, such as after `ssh` in the shell: what
    /// Shibboleet knows and does about this one is wrong there.
    fn is_elsewhere(&self) -> bool { self.guard.elsewhere() || self.cwd.foreign().is_some() }

    pub fn waits_for_decision(&self) -> bool {
        self.guard.held().is_some() || self.way_back.is_some()
    }

    /// After a reconnect the new shell starts in the home folder; go where the old one was.
    fn return_to_folder(&mut self) {
        if self.go_back_to.is_none() { return; }
        if self.cwd.inputs.load(Ordering::Acquire) > 0 { self.go_back_to = None; return; }
        if !self.handle.agent.ready() { return; }
        let Some(path) = self.go_back_to.take() else { return; };
        if self.cwd.known().is_some_and(|(now, _)| now == path) { return; }
        // The space keeps the line out of the history of shells that support it.
        let (home, rest) = path.strip_prefix("~/").map_or(("", path.as_str()), |rest| ("~/", rest));
        let line = format!(" cd -- {home}'{}'\r", rest.replace('\'', "'\\''"));
        lock(&self.inline.input_context).input(line.as_bytes());
        let _ = self.handle.input.send(TermInput::ObservedBytes(line.into_bytes()));
    }

    /// The pane was selected with the mouse; its open search bar keeps the keyboard.
    pub fn take_keyboard(&mut self) {
        self.claim_focus |= !self.search.is_open() && !self.palette.open;
    }

    pub fn terminal_id(&self) -> &str {
        &self.handle.id
    }

    pub fn take_reconnect_request(&mut self) -> bool {
        std::mem::take(&mut self.reconnect_requested)
    }

    
    pub fn remote_title(&self) -> Option<&str> {
        self.remote_title.as_deref()
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, font: &FontId) {
        let menu_open = egui::Popup::is_any_open(ui.ctx());
        self.ui_with_panes(ui, font, PaneHost { tools: false, several: false, active: true, menu_open });
    }

    pub(crate) fn ui_with_panes(&mut self, ui: &mut egui::Ui, font: &FontId, host: PaneHost) -> PaneOutput {
        let _scope = self.handle.id.strip_prefix("terminal-").and_then(|id| id.parse::<u64>().ok())
            .map(|id| crate::automation::pane(format!("session.{}.terminal.{id}", self.session_id)));
        if let Some(chosen) = self.log_picker.take() {
            if let (Some(path), Some(text)) = (chosen, self.log_text.take()) {
                let error = self.log_write_error.clone();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    if let Err(e) = audit::observe(
                        std::fs::write(path, text), "terminal", "save_session_log", file!(), line!(),
                    ) {
                        *lock(&error) = Some(format!("Could not save session log: {e}"));
                        ctx.request_repaint();
                    }
                });
            }
        }
        if let Some(error) = lock(&self.log_write_error).take() {
            self.log_error = Some(error);
        }
        if let Some(error) = &self.log_error {
            let dismiss = ui.horizontal(|ui| {
                ui.colored_label(Tokens::get(ui.ctx()).danger, error);
                crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::XMARK, tr("Dismiss"))), "terminal.ui_with_panes.dismiss").clicked()
            }).inner;
            if dismiss {
                self.log_error = None;
            }
        }
        while let Ok((_, event)) = self.events.try_recv() {
            match event {
                PtyEvent::Title(t) => {
                    self.handle.agent.observe_shell(t.rsplit(" - ").next().unwrap_or(&t));
                    if self.window_title_enabled {
                        *lock(&self.handle.title) = t.clone();
                        self.remote_title = Some(t);
                    }
                }
                PtyEvent::ResetTitle if self.window_title_enabled => {
                    *lock(&self.handle.title) = self.title.clone();
                    self.remote_title = None;
                }
                PtyEvent::Bell => {
                    let focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
                    let mode = self.backend.last_content().terminal_mode;
                    self.bell.ring(ui.ctx(), focused, mode);
                }
                PtyEvent::ClipboardStore(_, text) if self.prefs.osc52_clipboard => {
                    ui.ctx().copy_text(text);
                }
                _ => {}
            }
        }
        if !self.seen_end && self.ended().is_some() {
            self.seen_end = true;
            if let Some(lookup) = &mut self.lookup {
                lookup.invalidate_session();
            }
        }
        let app_font_size = font.size;
        let mut font = font.clone();
        font.size = self.prefs.font_size.unwrap_or(font.size);
        font = self
            .font_choice
            .font_id(ui.ctx(), self.prefs.font_family.as_deref(), &font);
        font.size = self.font_size.unwrap_or(font.size);

        
        
        
        let ctx = ui.ctx().clone();
        
        
        let search_keys = self.search.is_open()
            && (self.owner == KeyOwner::Search
                || ctx.memory(|m| m.has_focus(self.search.field_id())));
        let holds_keys = self.palette.open
            || search_keys
            || (self.view_id.is_some() && ctx.memory(|m| m.focused()) == self.view_id);
        // Copy and paste are the only keys this window takes from the shell.
        // Depending on the platform they arrive as key presses or as clipboard events.
        if !self.palette.open && !self.search.is_open() && self.hint.is_none() && holds_keys {
            let ctrl_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            let mut pastes = Vec::new();
            let (copy, paste) = ui.input_mut(|input| {
                if input.modifiers.shift || cfg!(any(target_os = "ios", target_os = "macos")) {
                    input.events.retain(|event| {
                        if let egui::Event::Paste(text) = event {
                            pastes.push(text.clone());
                            false
                        } else { true }
                    });
                }
                (
                    input.consume_key(ctrl_shift, egui::Key::C),
                    input.consume_key(ctrl_shift, egui::Key::V)
                        || input.consume_key(egui::Modifiers::SHIFT, egui::Key::Insert),
                )
            });
            for text in pastes { self.prepare_paste(text); }
            if copy {
                self.dispatch(&ctx, TerminalAction::Copy, font.size);
            }
            if paste {
                self.paste();
            }
        }
        self.return_to_folder();
        self.hint_keys(ui);
        if self.palette.open {
            let (group, text) = crate::command_palette::prefix(&self.palette.query);
            let query = if group.is_none() || group == Some(crate::command_palette::Group::Hits) {
                text.to_string()
            } else {
                String::new()
            };
            self.palette.search.set_query(query, ctx.input(|i| i.time));
            self.palette.search.refresh(&ctx, &self.backend);
            let rows = self.palette.rows(|a| self.disabled_reason(a, font.size));
            let (close, target) = self.palette.ui(&ctx, &rows);
            if close || target.is_some() {
                let previous = self.palette.close(&ctx);
                self.restore_owner(&ctx, previous);
            }
            if let Some(target) = target {
                match target {
                    crate::command_palette::Target::Command(a) => self.dispatch(&ctx, a, font.size),
                    crate::command_palette::Target::Session(id) => {
                        self.palette.session_requested = Some(id);
                        ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus)
                    }
                    crate::command_palette::Target::Hit(query) => {
                        self.search.query.text = query;
                        self.dispatch(&ctx, TerminalAction::Search, font.size);
                    }
                }
            }
        }
        
        if !self.palette.open && search_keys && self.search.is_open() {
            let keys = self.search.take_keys(ui);
            self.search_keys(&ctx, &keys);
        }

        let (clicked, output) = self.header(ui, font.size, host);
        if let Some(action) = clicked {
            self.dispatch(&ctx, action, font.size);
            font.size = self.font_size.unwrap_or(font.size);
        }

        if let Some(link) = &mut self.link {
            match link.source.page(ui, self.handle.closed.load(Ordering::Acquire)) {
                Page::Terminal => {}
                Page::Instead => return output,
                Page::Connect => self.request_reconnect(),
            }
        }

        let panel = self.settings.ui(
            &ctx,
            &self.prefs,
            self.backend.history_limit(),
            &self.font_choice.resolution,
            app_font_size,
        );
        if let Some(typed) = panel.edited {
            self.save_settings(typed);
        }

        
        
        if self.search.is_open() && !self.palette.open {
            let bar = self.search.bar(ui);
            if bar.focused {
                self.owner = KeyOwner::Search;
            } else if self.owner == KeyOwner::Search {
                
                self.owner = KeyOwner::Emulator;
            }
            self.search_keys(&ctx, &bar);
        }

        self.way_back_bar(ui);
        self.news_bar(ui);
        self.steps_bar(ui);

        if let Some(command) = lock(&self.inline.input_context).submitted.take() {
            self.cwd.ran(&command);
            self.unseen.push((command, std::time::Instant::now()));
        }
        self.record_seen_commands(&ctx);
        
        let now = std::time::Instant::now();
        let channel_open = !self.handle.closed.load(Ordering::Acquire);
        let content = self.backend.last_content();
        let _ = self.cwd.frame(
            self.backend.snapshot_generation(),
            &content.grid,
            content.terminal_mode,
            false,
            self.lookup.as_mut(),
            now,
        );
        *lock(&self.handle.folder) = self.cwd.known().map(|(folder, _)| folder.to_owned());
        let active = channel_open
            && self.hint.is_none()
            && !self.palette.open
            && !self.search.is_open()
            && self
                .view_id
                .is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
        let cwd = self
            .cwd
            .known()
            .map(|(s, _)| s)
            .unwrap_or("unknown")
            .to_owned();
        self.inline.frame(&self.backend, &cwd, &self.host, active);
        let history_ghost = self.history_ghost(&ctx, active);
        let ghost = self
            .inline
            .ghost()
            .or(history_ghost)
            .map(|s| (self.backend.snapshot_generation(), s));

        
        
        let direct_focus = !self.palette.open && !self.search.is_open() && {
            let focused = ctx.memory(|m| m.focused());
            self.claim_focus
                || focused == self.view_id
                || host.active
                    && focused.is_none_or(|f| self.toolbar_ids.contains(&f))
        };
        self.claim_focus = false;
        let size = ui.available_size();
        self.sudo_offer(ui, channel_open);
        let input_context = self.inline.input_context.clone();
        let revision = lock(&input_context).revision;
        let colors = if self.prefs.palette.is_empty() && self.prefs.color_scheme == "07" {
            let opacity = f32::from(self.prefs.opacity) / 100.0;
            self.classic_theme.get_or_insert_with(|| crate::classic::terminal(opacity)).clone()
        } else { self.theme.clone() };
        let command_colors = {
            let b = lock(&input_context);
            (active
                && !self
                    .backend
                    .last_content()
                    .terminal_mode
                    .contains(alacritty_terminal::term::TermMode::ALT_SCREEN)
                && self.backend.last_content().selectable_range.is_none())
            .then(|| {
                (
                    self.backend.current_generation(),
                    b.prefix().to_owned(),
                    crate::command_highlight::colors(b.prefix(), &colors),
                )
            })
        };
        let highlighter = self.highlighter.clone();
        let find_words = |line: &str| highlighter.find(line);
        let ghost_allowed = || lock(&input_context).revision == revision;
        let font_size = font.size;
        let deciding = self.waits_for_decision();
        let closing_menu = host.menu_open && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let view = TerminalView::new(ui, &mut self.backend)
            .set_focus(direct_focus)
            .set_remote_input(!self.palette.open && !self.search.is_open() && self.hint.is_none() && self.pending_paste.is_none() && self.snippet_question.is_none() && self.question.is_none() && !deciding && !closing_menu)
            .set_ghost_text(ghost)
            .set_command_colors(command_colors)
            .set_line_colors((!self.highlighter.is_empty()).then_some(&find_words as _))
            .set_ghost_permission(&ghost_allowed)
            .set_font(TerminalFont::new(FontSettings { font_type: font }).with_line_spacing(
                self.prefs.line_spacing.unwrap_or(vault_core::TerminalTabPreferences::LINE_SPACING_DEFAULT)))
            .set_size(size)
            .set_theme(colors)
            .set_scroll_painter(Some(crate::classic::terminal_scroll))
            .add_bindings(self.fn_keys.clone())
            .add_bindings(vec![(link_open_binding(), egui_term::BindingAction::Ignore)]);
        let response = ui.add(view);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Terminal, response.enabled(), tr("Terminal")));
        if let Some(key) = self.handle.id.strip_prefix("terminal-").and_then(|id| id.parse::<u64>().ok()) {
            crate::automation::mark(&response, &format!("session.{}.terminal.{key}.surface", self.session_id));
            self.publish_screen(&response);
            let session = self.session_id;
            if let Some(bar) = ui.read_response(response.id.with("scroll bar")) {
                bar.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ScrollBar, true, tr("Scroll")));
                crate::automation::mark(&bar, &format!("session.{session}.terminal.{key}.scroll"));
            }
            let pass = ui.ctx().cumulative_pass_nr();
            let end = ui.data(|data| data.get_temp::<(u64, egui::Id)>(response.id.with("to the end")));
            if let Some(end) = end.filter(|(seen, _)| *seen == pass).and_then(|(_, id)| ui.read_response(id)) {
                crate::automation::mark(&end, &format!("session.{session}.terminal.{key}.to_the_end"));
            }
        }
        if response.has_focus() && self.link.is_none() {
            if let Some(core) = self.registered.as_ref().and_then(|core| core.upgrade()) {
                core.note_active_terminal(self.session_id, &self.handle.id);
            }
        }
        self.view_id = Some(response.id);
        let shift = self.backend.last_content().shift;
        self.paint_gutter(ui, response.rect.translate(egui::vec2(0.0, shift)));
        // What belongs to a place in the text waits until the text stands still.
        if shift == 0.0 {
            self.paint_hints(ui, response.rect);
            self.clickable_links(ui, &response);
            self.explain_numbers(ui, &response);
        }
        self.pointer_actions(&ctx, &response, font_size);
        if response.clicked() {
            self.claim_focus = true;
        }
        self.bell.paint(ui, response.rect);
        
        
        self.search.sync(&ctx, &mut self.backend);
        self.paste_confirmation(&ctx);
        self.ask_snippet(&ctx);
        self.ask_question(&ctx);
        self.ask_about_command(&ctx);
        output
    }

    // US is a control code and cannot be a printable cell. One atomic UIA
    // value keeps the exit code, output and screen on the same frame.
    fn publish_screen(&mut self, response: &egui::Response) {
        use alacritty_terminal::grid::Dimensions;
        if !self.share_screen || !response.enabled() || self.guard.is_on() {
            self.read_cache = None;
            return;
        }
        response.ctx.accesskit_node_builder(response.id, |node| {
            node.set_read_only();
            let generation = self.backend.snapshot_generation();
            let (seq, last) = {
                let zones = lock(&self.zones);
                (zones.completed, zones.zones().iter().rev().find(|z| z.output_end.is_some()).cloned())
            };
            if generation != self.backend.current_generation() { return; }
            if let Some((g, n, value)) = &self.read_cache {
                if (*g, *n) == (generation, seq) {
                    node.set_value(value.clone());
                    return;
                }
            }
            let content = self.backend.last_content();
            let grid = &content.grid;
            let alt = content.terminal_mode.contains(alacritty_terminal::term::TermMode::ALT_SCREEN);
            let mut state = if alt { "alt" } else if seq == 0 { "none" } else { "expired" };
            let mut status = "?".to_owned();
            let mut result = String::new();
            if let Some(z) = last.filter(|_| !alt) {
                let start = z.output_start.unwrap() - content.scrolled as i64;
                let end = z.output_end.unwrap() - content.scrolled as i64;
                if start >= grid.topmost_line().0 as i64 && end <= grid.bottommost_line().0 as i64 + 1 && end >= start {
                    state = "limit";
                    if (end - start) as usize <= 65536 / grid.columns().max(1) {
                        result = crate::core::redact::text(&crate::shell_integration::grid_text(grid, start as i32, end as i32));
                        state = "ok";
                    }
                    if let Some(exit) = z.exit { status = exit.to_string(); }
                }
            }
            let screen = crate::core::redact::text(&crate::shell_integration::grid_text(grid, 0, grid.screen_lines() as i32));
            let value = format!("SH1\x1f{seq}\x1f{status}\x1f{state}\x1f{screen}\x1f{result}");
            node.set_value(value.clone());
            self.read_cache = Some((generation, seq, value));
        });
    }

    /// One line of fixed height, whatever the state is: the title, by which the pane
    /// is moved, a few buttons, and a menu with everything else.
    fn header(&mut self, ui: &mut egui::Ui, font_size: f32, host: PaneHost) -> (Option<TerminalAction>, PaneOutput) {
        let t = Tokens::get(ui.ctx());
        let mut output = PaneOutput::default();
        let mut chosen = None;
        let mut ids = Vec::new();
        let height = (ui.text_style_height(&egui::TextStyle::Button) + 8.0).max(crate::buttons::HEIGHT);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
        if !host.several || host.active { crate::classic::title_bar(ui, rect); }
        else { ui.painter().rect_filled(rect, 0.0, egui::Color32::from_gray(88)); }
        let wide = rect.width() >= 340.0;
        let ended = self.ended();
        let closed = self.handle.closed.load(Ordering::Acquire);

        let mut bar = ui.new_child(egui::UiBuilder::new().id_salt((&self.handle.id, "buttons")).max_rect(rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)));
        bar.set_clip_rect(ui.clip_rect().intersect(rect));
        bar.spacing_mut().item_spacing.x = 2.0;
        let pane = self.handle.id.strip_prefix("terminal-").and_then(|id| id.parse::<u64>().ok());
        let session = self.session_id;
        let anchor = |response: &egui::Response, action: &str| {
            if let Some(id) = pane {
                crate::automation::mark(response, &format!("session.{session}.terminal.{id}.{action}"));
            }
        };
        {
            let ui = &mut bar;
            if host.several {
                let close = icon_button(ui, crate::icons::XMARK, tr("Close pane"), tr("Close this pane"), true);
                anchor(&close, "close");
                ids.push(close.id);
                if close.clicked() { output.command = Some(PaneCommand::Close); }
            }
            let menu = crate::buttons::Button::icon(crate::icons::MORE, tr("More")).hint(tr("More actions")).stays_open()
                .menu(ui, |ui| self.header_menu(ui, font_size, host, &mut chosen, &mut output));
            ids.push(menu.response.id);
            anchor(&menu.response, "menu");
            if wide {
                if host.tools {
                    for (icon, label, axis) in [
                        (crate::icons::SPLIT_DOWN, tr("Split down"), crate::pane_layout::SplitAxis::Down),
                        (crate::icons::TABLE_COLUMNS, tr("Split right"), crate::pane_layout::SplitAxis::Right),
                    ] {
                        let split = icon_button(ui, icon, label, label, true);
                        anchor(&split, if icon == crate::icons::SPLIT_DOWN { "split_down" } else { "split_right" });
                        ids.push(split.id);
                        if split.clicked() { output.command = Some(PaneCommand::Split(axis)); }
                    }
                }
                let action = TerminalAction::Search;
                let search = icon_button(ui, action.icon(), action.label(), action.hover(), true);
                anchor(&search, "find");
                ids.push(search.id);
                if search.clicked() { chosen = Some(action); }
            }
            if closed {
                let button = if wide { crate::buttons::Button::new(crate::icons::ROTATE, tr("Reconnect")) } else { crate::buttons::Button::icon(crate::icons::ROTATE, tr("Reconnect")) };
                let again = ui.add_enabled(!self.reconnecting, button.hint(tr("Connect again in this pane; the output stays")));
                ids.push(again.id);
                anchor(&again, "reconnect");
                if again.clicked() { self.request_reconnect(); }
            }
            if let Some(broadcast) = self.broadcast.as_ref().filter(|b| b.enabled.load(Ordering::Relaxed)) {
                let button = if wide { crate::buttons::Button::new(crate::icons::NETWORK, tr("Broadcast on")) } else { crate::buttons::Button::icon(crate::icons::NETWORK, tr("Broadcast on")) };
                let stop = ui.add(button.selected(true).hint(tr("What you type goes to every open terminal. Click to turn it off.")));
                ids.push(stop.id);
                anchor(&stop, "stop_broadcast");
                if stop.clicked() { broadcast.enabled.store(false, Ordering::Relaxed); }
            }
            let connected = !closed && lock(&self.shared).connected;
            if let Some(link) = &mut self.link {
                let rt = link.rt.clone();
                if let Some(files) = link.source.files() { ids.push(files.button(ui, &rt, connected).id); }
            }
            if let Some(status) = self.agent_status() {
                ui.add(crate::classic::picture(ui, crate::icons::ROBOT)).on_hover_text(status);
            }
        }

        let title = self.remote_title.as_deref().unwrap_or(&self.title).to_owned();
        let connected = lock(&self.shared).connected;
        let note = self.link().and_then(LinkSource::note);
        let noted = |text: String| match &note { Some(note) => format!("{text} · {note}"), None => text };
        let (color, text) = if self.reconnecting {
            (t.warning, tr("Reconnecting…").to_owned())
        } else if let Some(reason) = ended {
            (t.danger, noted(reason))
        } else if closed {
            (t.danger, tr("Disconnected").to_owned())
        } else if connected {
            (egui::Color32::from_rgb(0x3f, 0xb9, 0x50), noted(title.clone()))
        } else {
            (t.warning, tr!("{title}: connecting…", title))
        };
        let handle_rect = egui::Rect::from_min_max(rect.min, egui::pos2(bar.min_rect().left().clamp(rect.left(), rect.right()) - 4.0, rect.bottom()));
        if handle_rect.width() > 0.0 {
            let lamp = egui::pos2(rect.left() + 10.0, rect.center().y);
            let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(handle_rect));
            let led = egui::Rect::from_center_size(lamp, egui::Vec2::splat(10.0));
            painter.rect_filled(led, 0.0, color);
            crate::classic::bevel(ui, led, true);
            let text_rect = egui::Rect::from_min_max(egui::pos2((rect.left() + 20.0).min(handle_rect.right()), rect.top()), handle_rect.max);
            let mut line = ui.new_child(egui::UiBuilder::new().id_salt((&self.handle.id, "title")).max_rect(text_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)));
            line.set_clip_rect(ui.clip_rect().intersect(text_rect));
            if self.guard.is_on() { crate::widgets::protected_badge(&mut line, &t); }
            let ink = egui::Color32::WHITE;
            if self.share_screen && !self.guard.is_on() { line.colored_label(egui::Color32::YELLOW, "UIA"); }
            let text = if wide {
                use alacritty_terminal::grid::Dimensions;
                let grid = &self.backend.last_content().grid;
                format!("{text}   [{}×{}]", grid.columns(), grid.screen_lines())
            } else { text };
            let caption = egui::RichText::new(&text).color(ink);
            let caption = caption.font(crate::theme::semibold(13.0));
            line.add(egui::Label::new(caption).selectable(false).truncate());
            let sense = if host.several { egui::Sense::click_and_drag() } else { egui::Sense::click() };
            let handle = ui.interact(handle_rect, egui::Id::unique((&self.handle.id, "pane-handle")), sense);
            ids.push(handle.id);
            anchor(&handle, "title");
            if handle.clicked() || handle.drag_started() { self.claim_focus = true; }
            let hover = if text == title { title } else { format!("{title}\n{text}") };
            output.handle = Some(if host.several {
                handle.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text(tr!("{hover}\nDrag to move this pane", hover))
            } else { handle.on_hover_text(hover) });
        }
        self.toolbar_ids = ids;
        (chosen, output)
    }

    fn header_menu(&mut self, ui: &mut egui::Ui, font_size: f32, host: PaneHost, chosen: &mut Option<TerminalAction>, output: &mut PaneOutput) {
        // On a protected server nobody reads it, so there is nothing to allow.
        let possible = self.share_screen || !self.guard.is_on();
        let share = ui.add_enabled_ui(possible, |ui| crate::classic::checkbox(ui, &mut self.share_screen, tr("Allow UIA to read this pane"))).inner;
        if share.changed() { ui.close(); }
        crate::automation::mark(&share, "menu.read_screen");
        let about = tr("Local programs can read the screen and last command output, including sensitive text. Disabled while protected.");
        share.on_hover_text(about).on_disabled_hover_text(about);
        use crate::buttons::Button;
        let item = |ui: &mut egui::Ui, this: &Self, action: TerminalAction| {
            let response = ui.add_enabled(this.enabled(action, font_size), Button::new(action.icon(), action.label()).shortcut_text(action.keys()));
            crate::automation::mark(&response, &format!("menu.{action:?}").to_ascii_lowercase());
            let response = match this.disabled_reason(action, font_size) {
                Some(why) => response.on_disabled_hover_text(why),
                None => response.on_hover_text(action.hover()),
            };
            if response.clicked() { ui.close(); }
            response.clicked().then_some(action)
        };
        if ui.add_enabled(!self.reconnecting, Button::new(crate::icons::ROTATE, tr("Reconnect")).anchor("menu.reconnect").hint(tr("Connect again in this pane; the output stays"))).clicked() {
            if self.handle.closed.load(Ordering::Acquire) { self.request_reconnect(); } else { self.question = Some(Question::Reconnect); }
            ui.close();
        }
        for action in [TerminalAction::CloseChannel, TerminalAction::Search, TerminalAction::Copy] {
            *chosen = item(ui, self, action).or(*chosen);
        }
        ui.separator();
        if host.tools {
            for (icon, label, axis) in [
                (crate::icons::TABLE_COLUMNS, tr("Split right"), crate::pane_layout::SplitAxis::Right),
                (crate::icons::SPLIT_DOWN, tr("Split down"), crate::pane_layout::SplitAxis::Down),
            ] {
                let path = if icon == crate::icons::SPLIT_DOWN { "menu.split_down" } else { "menu.split_right" };
                if ui.add(Button::new(icon, label).anchor(path)).clicked() {
                    output.command = Some(PaneCommand::Split(axis));
                    ui.close();
                }
            }
            ui.separator();
        }
        // Several steps are usual here, so the menu stays open.
        ui.horizontal(|ui| {
            ui.label(tr("Font"));
            for action in [TerminalAction::FontSmaller, TerminalAction::FontLarger] {
                let font_button = icon_button(ui, action.icon(), action.label(), action.hover(), self.enabled(action, font_size));
                crate::automation::mark(&font_button, &format!("menu.{action:?}").to_ascii_lowercase());
                if font_button.clicked() {
                    *chosen = Some(action);
                }
            }
            ui.weak(format!("{font_size}"));
        });
        if let Some(broadcast) = &self.broadcast {
            let on = broadcast.enabled.load(Ordering::Relaxed);
            if crate::automation::named(ui.add(Button::new(crate::icons::NETWORK, tr("Broadcast input")).selected(on).hint(tr("Send input to all open terminals"))), "menu.broadcast").clicked() {
                broadcast.enabled.store(!on, Ordering::Relaxed);
                ui.close();
            }
        }
        if let Some(core) = self.core().filter(|_| self.link.is_none()) {
            let selected = core.agent_terminal_id(self.session_id).as_deref() == Some(&self.handle.id);
            let button = Button::new(crate::icons::ROBOT, if selected { tr("Agent terminal") } else { tr("Use for agent") }).selected(selected)
                .hint(tr("Reuse this terminal for subsequent MCP commands in this SSH session"));
            if crate::automation::named(ui.add_enabled(!self.handle.agent.has_work(), button), "menu.agent").clicked() {
                core.bind_agent_terminal(self.session_id, &self.handle.id);
                ui.close();
            }
        }
        *chosen = item(ui, self, TerminalAction::TerminalSettings).or(*chosen);
        ui.separator();
        if crate::automation::named(ui.add(Button::new(crate::icons::TRASH, tr("Clear screen…")).hint(tr("Erase the screen and the whole scrollback"))), "menu.clear").clicked() {
            self.question = Some(Question::ClearScreen);
            ui.close();
        }
    }

    /// Shown only when agents have something to do with this terminal.
    fn agent_status(&self) -> Option<&'static str> {
        let core = self.registered.as_ref()?.upgrade()?;
        if self.handle.agent.active() {
            Some(tr("Agent command running"))
        } else if self.handle.agent.has_work() {
            Some(tr("Agent interacting"))
        } else {
            (core.agent_terminal_id(self.session_id).as_deref() == Some(&self.handle.id)).then_some(tr("Agents work in this terminal"))
        }
    }

    fn request_reconnect(&mut self) {
        self.share_screen = false;
        self.read_cache = None;
        self.reconnect_requested = true;
        self.reconnecting = true;
    }

    fn ask_about_command(&mut self, ctx: &egui::Context) {
        if self.handle.closed.load(Ordering::Acquire) { self.guard.refuse(); self.way_back = None; return; }
        let held = self.guard.held();
        let core = self.core();
        if let Some(core) = core.filter(|_| self.way_back.is_some() || held.as_ref().is_some_and(|held| held.cut_off.is_some())) {
            self.ask_way_back(ctx, &core, held);
            return;
        }
        let Some(held) = held else { return; };
        let (mut yes, mut no, mut open) = (false, false, true);
        crate::dialogs::Dialog::new(tr("Run this on a protected server?")).id(egui::Id::unique((&self.handle.id, "protected")))
            .open(&mut open).default_width(560.0).show(ctx, |ui| {
                let t = Tokens::get(ui.ctx());
                ui.horizontal_wrapped(|ui| { ui.label(tr("Server:")); ui.label(egui::RichText::new(&self.title).strong().color(t.danger)); });
                crate::widgets::command_well(ui, &t, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.add(egui::Label::new(egui::RichText::new(crate::core::command_risk::display_all(&held.command)).monospace()).wrap());
                });
                ui.label(tr!("Why Shibboleet asks: {}", crate::i18n::shown(&held.reason)));
                ui.weak(tr("If you do not run it, the line stays at the prompt so you can correct it."));
                let (action, cancel) = crate::dialogs::footer(ui, |ui| {
                    let action = crate::automation::named(ui.add(crate::dialogs::danger(ui, crate::icons::TERMINAL, tr("Run it"))), "terminal.ask_about_command.run_it");
                    (action, crate::automation::named(ui.add(crate::dialogs::secondary(tr("Do not run"))), "terminal.ask_about_command.do_not_run"))
                }).inner;
                (yes, no) = (action.clicked(), cancel.clicked());
            });
        if yes {
            if let Some(bytes) = self.guard.release() { let _ = self.handle.input.send(TermInput::Confirmed(bytes)); }
        } else if no || !open {
            self.guard.refuse();
        } else { return; }
        self.claim_focus = true;
    }

    fn core(&self) -> Option<Arc<crate::core::Core>> { self.registered.as_ref()?.upgrade() }

    fn ask_way_back(&mut self, ctx: &egui::Context, core: &Arc<crate::core::Core>, held: Option<crate::protect::Held>) {
        use crate::way_back_ui::{Answer, Ask};
        let cut_off = held.as_ref().and_then(|held| held.cut_off);
        let mut ask = self.way_back.take().unwrap_or_else(|| Ask::new(cut_off.is_some_and(|c| c.slow)));
        let (mut answer, mut open, busy) = (Answer::Waiting, true, ask.busy());
        let title = if held.is_some() { tr("Run this with a way back?") } else { tr("Open a way back") };
        crate::dialogs::Dialog::new(title).id(egui::Id::unique((&self.handle.id, "way-back")))
            .open(&mut open).default_width(560.0).show(ctx, |ui| {
                let t = Tokens::get(ui.ctx());
                ui.horizontal_wrapped(|ui| { ui.label(tr("Server:")); ui.label(egui::RichText::new(&self.title).strong().color(if self.guard.is_on() { t.danger } else { t.text })); });
                if let Some(held) = &held {
                    crate::widgets::command_well(ui, &t, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.add(egui::Label::new(egui::RichText::new(crate::core::command_risk::display_all(&held.command)).monospace()).wrap());
                    });
                    if !held.reason.is_empty() { ui.label(tr!("This server is protected. Why Shibboleet asks: {}", crate::i18n::shown(&held.reason))); }
                }
                answer = ask.ui(ui, core, self.session_id, &self.handle.profile, cut_off);
            });
        // While the way back is being opened there is nothing to answer yet.
        if !open && !busy { answer = ask.refuse(core, &self.handle.profile); }
        match answer {
            Answer::Waiting => { self.way_back = Some(ask); return; }
            Answer::Open | Answer::Without => {
                if answer == Answer::Without { core.decline_way_back(self.session_id); }
                if let Some(bytes) = self.guard.release() { let _ = self.handle.input.send(TermInput::Confirmed(bytes)); }
            }
            Answer::No => self.guard.refuse(),
        }
        self.claim_focus = true;
    }

    fn news_bar(&mut self, ui: &mut egui::Ui) {
        let Some((core, news)) = self.core().and_then(|core| { let news = core.news_since_last_visit(self.session_id)?; Some((core, news)) }) else { self.show_news = false; return; };
        if crate::visit_ui::bar(ui, &news, &mut self.show_news) { core.dismiss_news(self.session_id); }
        if self.show_news { crate::visit_ui::window(ui.ctx(), egui::Id::unique((&self.handle.id, "news")), &self.title, &news, &mut self.show_news); }
    }

    fn way_back_bar(&mut self, ui: &mut egui::Ui) {
        let Some(core) = self.core() else { return; };
        if self.link.is_some() { return; }
        self.guard.offer_way_back(self.offer_way_back && !self.is_elsewhere() && core.offers_way_back(self.session_id, &self.handle.profile));
        if let Some(view) = core.way_back(&self.handle.profile) { crate::way_back_ui::bar(ui, &core, &self.handle.profile, &view); }
    }

    fn ask_question(&mut self, ctx: &egui::Context) {
        let Some(question) = self.question else { return; };
        let (title, text, icon, action) = match question {
            Question::ClearScreen => (tr("Clear screen"), tr("Erase everything on the screen and the whole scrollback of this terminal? This cannot be undone."), crate::icons::TRASH, tr("Clear")),
            Question::ClearScrollback => (tr("Clear scrollback"), tr("Erase the whole scrollback of this terminal? The visible screen stays. This cannot be undone."), crate::icons::TRASH, tr("Clear")),
            Question::Reconnect => (tr("Reconnect"), tr("The shell in this pane is still running. Reconnecting ends it, with everything started in it, and opens a new one here."), crate::icons::ROTATE, tr("End and reconnect")),
        };
        let (mut yes, mut no, mut open) = (false, false, true);
        crate::dialogs::Dialog::new(title).id(egui::Id::unique((&self.handle.id, "question")))
            .open(&mut open).resizable(false).show(ctx, |ui| {
                ui.label(text);
                let (action, cancel) = crate::dialogs::confirm(ui, crate::dialogs::danger(ui, icon, action), true);
                (yes, no) = (action.clicked(), cancel.clicked());
            });
        if !(yes || no) && open { return; }
        self.question = None;
        self.claim_focus = true;
        if !yes { return; }
        match question {
            Question::ClearScreen => {
                self.backend.clear_screen_and_scrollback();
                lock(&self.zones).clear();
            }
            Question::ClearScrollback => {
                self.backend.clear_scrollback();
                let scrolled = self.backend.last_content().scrolled;
                lock(&self.zones).drop_scrollback(scrolled);
            }
            Question::Reconnect => self.request_reconnect(),
        }
    }

    
    
    
    pub fn insert_text(&mut self, text: &str, run: bool) {
        if self.handle.closed.load(Ordering::Acquire) { return; }
        self.inline.clear();
        let mut bytes = text.as_bytes().to_vec();
        if run { bytes.push(b'\r'); }
        if let Some(broadcast) = &self.broadcast { broadcast.send(&self.handle.id, &bytes); }
        let _ = self.handle.input.send(TermInput::Bytes(bytes));
    }

    fn use_snippet(&mut self, text: String, run: bool) {
        match crate::command_steps::Question::about(&text, run) {
            Some(question) => self.snippet_question = Some(question),
            None => self.insert_text(&text, run),
        }
    }

    fn ask_snippet(&mut self, ctx: &egui::Context) {
        let Some(question) = &mut self.snippet_question else { return; };
        let Some(answer) = question.ui(ctx, egui::Id::unique((&self.handle.id, "snippet"))) else { return; };
        self.snippet_question = None;
        if let Some((text, run)) = answer { self.insert_text(&text, run); }
        self.claim_focus = true;
    }

    /// What the shell is doing, as far as its own marks tell.
    fn shell_state(&self) -> crate::command_steps::Shell {
        use crate::command_steps::Shell;
        if self.backend.last_content().terminal_mode.contains(alacritty_terminal::term::TermMode::ALT_SCREEN) { return Shell::Program; }
        match lock(&self.zones).zones().last() {
            None => Shell::Unknown,
            Some(zone) if zone.output_start.is_some() && zone.output_end.is_none() => Shell::Busy,
            Some(_) => Shell::Ready,
        }
    }

    pub fn is_busy(&self) -> bool {
        use crate::command_steps::Shell;
        !self.handle.closed.load(Ordering::Acquire) && matches!(self.shell_state(), Shell::Busy | Shell::Program)
    }

    fn steps_bar(&mut self, ui: &mut egui::Ui) {
        if !self.steps.open || self.handle.closed.load(Ordering::Acquire) { return; }
        let shell = self.shell_state();
        self.steps.follow(lock(&self.zones).zones());
        let out = self.steps.bar(ui, shell);
        if let Some(command) = out.run {
            let prompt = lock(&self.zones).zones().last().filter(|_| shell == crate::command_steps::Shell::Ready).map(|zone| zone.prompt_row);
            let mut bytes = self.backend.paste_bytes(&command);
            bytes.push(b'\r');
            self.inline.clear();
            if let Some(history) = &self.history { history.record(&command); }
            let _ = self.handle.input.send(TermInput::ObservedBytes(bytes));
            self.steps.sent(prompt);
        }
        if out.close { self.steps = Default::default(); self.claim_focus = true; }
    }

    fn paste(&mut self) {
        if self.handle.closed.load(Ordering::Acquire) {
            return;
        }
        if let Some(text) = (self.paste_source)().filter(|t| !t.is_empty()) {
            self.prepare_paste(text);
        }
    }

    fn prepare_paste(&mut self, text: String) {
        if self.pending_paste.is_some() || self.handle.closed.load(Ordering::Acquire) { return; }
        let mut text = defang_paste(&text);
        let report = scan_paste(&text);
        let hidden = report.invisible + report.bidi + report.controls > 0;
        if hidden && self.prefs.paste_strip_invisible {
            text.retain(|c| paste_character_class(c) == 0);
        } else if hidden {
            self.pending_paste = Some(PendingPaste { text, hidden: true });
            return;
        }
        self.confirm_multiline_or_send(text);
    }

    fn confirm_multiline_or_send(&mut self, text: String) {
        if text.is_empty() { return; }
        if self.prefs.paste_confirm_multiline && text.contains(['\n', '\r']) {
            self.pending_paste = Some(PendingPaste { text, hidden: false });
        } else {
            self.send_paste(text);
        }
    }

    fn send_paste(&mut self, text: String) {
        if self.handle.closed.load(Ordering::Acquire) { return; }
        self.inline.clear();
        let bytes = self.backend.paste_bytes(&text);
        if let Some(broadcast) = &self.broadcast { broadcast.send(&self.handle.id, &bytes); }
        let _ = self.handle.input.send(TermInput::ObservedBytes(bytes));
    }

    fn paste_confirmation(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_paste else { return; };
        let mut choice = 0;
        let mut open = true;
        crate::dialogs::Dialog::new(tr("Confirm paste")).id(egui::Id::unique((&self.handle.id, "paste_confirmation")))
            .open(&mut open).resizable(false).show(ctx, |ui| {
                if pending.hidden {
                    let report = scan_paste(&pending.text);
                    ui.label(tr!("Paste contains {} hidden/invisible characters ({} invisible, {} bidi controls, {} control characters).", report.invisible + report.bidi + report.controls, report.invisible, report.bidi, report.controls));
                } else {
                    let lines = pending.text.matches('\n').count() + pending.text.matches('\r').count()
                        - pending.text.matches("\r\n").count() + 1;
                    ui.label(tr!("Paste {lines} lines into the shell?", lines));
                    let t = Tokens::get(ui.ctx());
                    crate::widgets::command_well(ui, &t, |ui| {
                        egui::ScrollArea::vertical().id_salt("paste-text").max_height(180.0).show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(pending.text.replace('\r', "\n").replace("\n\n", "\n")).monospace()).wrap());
                        }).anchor(ui, "paste.text");
                    });
                }
                crate::dialogs::footer(ui, |ui| {
                    if pending.hidden {
                        if crate::automation::named(ui.add(crate::dialogs::danger(ui, crate::icons::PASTE, tr("Paste as-is"))), "paste.raw").clicked() { choice = 1; }
                        if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::SHIELD, tr("Strip to plain ASCII"))), "paste.ascii").clicked() { choice = 2; }
                    } else {
                        if crate::automation::named(ui.add(crate::dialogs::primary(ui, crate::icons::PASTE, tr("Paste"))), "paste.confirm").clicked() { choice = 1; }
                        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::LIST, tr("One by one"))), "paste.lines")
                            .on_hover_text(tr("Run the commands one after another, each with a click, and see how each one ends")).clicked() { choice = 4; }
                    }
                    if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "paste.cancel").clicked() { choice = 3; }
                });
            });
        if !open { choice = 3; }
        if choice == 0 { return; }
        let Some(mut pending) = self.pending_paste.take() else { return; };
        if choice == 3 { return; }
        if choice == 4 { self.steps.start(&pending.text.replace("\r\n", "\n").replace('\r', "\n")); return; }
        if pending.hidden {
            if choice == 2 { pending.text.retain(|c| c.is_ascii() && paste_character_class(c) == 0); }
            self.confirm_multiline_or_send(pending.text);
        } else {
            self.send_paste(pending.text);
        }
    }

    
    
    
    fn save_session_log(&mut self, ctx: &egui::Context) {
        let result = match &self.link {
            Some(link) => Ok(lock(&link.transcript).text().to_owned()),
            None => self.core().ok_or_else(|| "Core is unavailable".to_string())
                .and_then(|core| core.session_log(self.handle.session_id)).map(|log| log.text),
        };
        match audit::observe(result, "terminal", "save_session_log", file!(), line!()) {
            Ok(log) => {
                self.log_error = None;
                self.log_text = Some(log);
                self.log_picker.start(
                    ctx,
                    crate::file_pick::PickKind::Save,
                    tr("Save session log"),
                    (tr("Log files"), &["log"]),
                    &if self.link.is_some() { format!("{}.log", self.title.replace(|c: char| !c.is_alphanumeric() && !".-_".contains(c), "-")) } else { format!("session-{}.log", self.handle.session_id) },
                );
            }
            Err(error) => self.log_error = Some(tr!("Could not save session log: {error}", error)),
        }
    }

    fn pointer_actions(&mut self, ctx: &egui::Context, response: &egui::Response, font_size: f32) {
        let mouse_app = self
            .backend
            .last_content()
            .terminal_mode
            .intersects(alacritty_terminal::term::TermMode::MOUSE_MODE);
        let direct = !self.palette.open && !self.search.is_open() && self.hint.is_none();
        if self.prefs.copy_on_select && direct && !mouse_app && response.has_focus() {
            for event in ctx.input(|i| i.events.clone()) {
                match event {
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => {
                        self.selection_drag = response.interact_rect.contains(pos).then_some((pos, false));
                    }
                    egui::Event::PointerMoved(pos) => {
                        if let Some((start, moved)) = &mut self.selection_drag {
                            *moved |= pos != *start;
                        }
                    }
                    egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. } => {
                        if self.selection_drag.take().is_some_and(|(_, moved)| moved) {
                            self.dispatch(ctx, TerminalAction::Copy, font_size);
                        }
                    }
                    egui::Event::PointerGone => self.selection_drag = None,
                    _ => {}
                }
            }
        } else {
            self.selection_drag = None;
        }
        if direct
            && !mouse_app
            && response.clicked_by(egui::PointerButton::Middle)
            && ctx.memory(|m| m.has_focus(response.id))
        {
            self.paste();
        }
        if mouse_app && !ctx.input(|i| i.modifiers.shift) {
            return;
        }
        let mut chosen = None;
        let mut snippet = None;
        let mut save_log = false;
        let mut insert_suggestion = false;
        response.context_menu(|ui| {
            // A small window must still reach the last item.
            egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() - 24.0).show(ui, |ui| {
            let mut entry = |ui: &mut egui::Ui, action: TerminalAction| {
                let enabled = self.enabled(action, font_size);
                let button = crate::buttons::Button::new(action.icon(), action.menu_label()).shortcut_text(action.keys());
                let r = crate::automation::named(ui.add_enabled(enabled, button), &format!("context.{action:?}").to_ascii_lowercase());
                let r = match self.disabled_reason(action, font_size) {
                    Some(why) if !enabled => r.on_disabled_hover_text(why),
                    _ => r.on_hover_text(action.hover()),
                };
                if r.clicked() {
                    chosen = Some(action);
                    ui.close();
                }
            };
            for action in [TerminalAction::Copy, TerminalAction::Paste, TerminalAction::SelectAll, TerminalAction::PrepareCommands, TerminalAction::PrepareArguments, TerminalAction::FilesHere, TerminalAction::FindEverywhere, TerminalAction::QuietOutput, TerminalAction::WayBack] { entry(ui, action); }
            ui.separator();
            if crate::automation::named(ui.add_enabled(self.has_suggestion(ctx), crate::buttons::Button::new(crate::icons::CHECK, tr("Insert suggestion"))), "terminal.pointer_actions.insert_suggestion")
                .on_hover_text(tr("Type the greyed-out suggestion into the shell; it is not run"))
                .on_disabled_hover_text(tr("No suggestion for the current line"))
                .clicked()
            {
                insert_suggestion = true;
                ui.close();
            }
            crate::buttons::Button::new(crate::icons::CODE, tr("Snippets")).anchor("menu.pointer_actions.snippets").menu(ui,|ui| {
                if self.snippets.is_empty() { crate::automation::named(ui.add_enabled(false, crate::buttons::Button::new(crate::icons::CODE, tr("No saved snippets"))), "terminal.pointer_actions.no_saved_snippets"); }
                for item in &self.snippets {
                    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::CODE, &item.name)), &format!("snippet.insert.{:x}", crate::automation::key(&item.name))).on_hover_text(tr("Type it into the shell without running it")).clicked() {
                        snippet = Some((item.command.clone(), false));
                        ui.close();
                    }
                }
            });
            if !self.snippets.is_empty() {
                crate::buttons::Button::new(crate::icons::PLAY, tr("Run snippet")).anchor("menu.pointer_actions.run_snippet").menu(ui, |ui| {
                    for item in &self.snippets {
                        if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PLAY, &item.name)), &format!("snippet.run.{:x}", crate::automation::key(&item.name))).on_hover_text(&item.command).clicked() {
                            snippet = Some((item.command.clone(), true));
                            ui.close();
                        }
                    }
                });
            }
            if crate::automation::named(ui.add_enabled(!self.log_picker.busy(), crate::buttons::Button::new(crate::icons::SAVE, tr("Save session log…"))), "terminal.pointer_actions.save_session_log").clicked() {
                save_log = true;
                ui.close();
            }
            ui.separator();
            for action in [TerminalAction::CopyLastOutput, TerminalAction::PreviousPrompt, TerminalAction::NextPrompt, TerminalAction::HintOpen, TerminalAction::HintCopy, TerminalAction::Palette] { entry(ui, action); }
            ui.separator();
            entry(ui, TerminalAction::ClearScrollback);
            }).anchor(ui, "context.list");
        });
        if save_log {
            self.save_session_log(ctx);
        }
        if insert_suggestion {
            self.insert_suggestion(ctx);
        }
        if let Some((text, run)) = snippet { self.use_snippet(text, run); }
        if let Some(action) = chosen {
            self.dispatch(ctx, action, font_size);
        }
    }

    
    
    
    fn hint_keys(&mut self, ui: &mut egui::Ui) {
        let Some((hint, generation, offset)) = &mut self.hint else {
            return;
        };
        let stale = *generation != self.backend.current_generation()
            || *offset != self.backend.last_content().grid.display_offset();
        let mut step = None;
        ui.input_mut(|i| {
            i.events.retain(|event| match event {
                egui::Event::Text(t) => {
                    step = step.take().or_else(|| match hint.key(t) {
                        crate::hints::Step::Pending => None,
                        done => Some(done),
                    });
                    false
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } => {
                    step = Some(crate::hints::Step::Cancel);
                    false
                }
                egui::Event::Key {
                    key: egui::Key::Backspace,
                    pressed: true,
                    ..
                } => {
                    hint.backspace();
                    false
                }
                egui::Event::Key { .. } | egui::Event::Copy | egui::Event::Paste(_) => false,
                _ => true,
            });
        });
        match step {
            Some(crate::hints::Step::Done(action)) => {
                (self.hint_action)(ui.ctx(), &action);
                self.hint = None;
                self.claim_focus = true;
            }
            Some(crate::hints::Step::Cancel) => {
                self.hint = None;
                self.claim_focus = true;
            }
            _ if stale => {
                self.hint = None;
                self.claim_focus = true;
            }
            _ => {}
        }
    }

    fn clickable_links(&mut self, ui: &egui::Ui, response: &egui::Response) {
        if !self.prefs.clickable_links || self.hint.is_some() {
            self.links = None;
            return;
        }
        use alacritty_terminal::grid::Dimensions;
        let content = self.backend.last_content();
        let offset = content.grid.display_offset();
        let key = content_key(&self.backend);
        if self.links.as_ref().is_none_or(|(k, _)| *k != key) {
            self.links = Some((key, visible_links(&content.grid)));
        }
        let Some((_, links)) = &self.links else {
            return;
        };
        let rect = response.rect;
        let (w, h) = (
            f32::from(content.terminal_size.cell_width),
            f32::from(content.terminal_size.cell_height),
        );
        let (columns, rows) = (content.grid.columns() as i32, content.grid.screen_lines() as i32);
        let stroke = egui::Stroke::new(1.0, ui.visuals().hyperlink_color);
        let painter = ui.painter().with_clip_rect(rect);
        for link in links {
            for line in link.start.line.0..=link.end.line.0 {
                let row = line + offset as i32;
                if !(0..rows).contains(&row) {
                    continue;
                }
                let from = if line == link.start.line.0 { link.start.column.0 as i32 } else { 0 };
                let to = if line == link.end.line.0 { link.end.column.0 as i32 + 1 } else { columns };
                let y = rect.min.y + (row + 1) as f32 * h - 1.0;
                painter.hline(
                    rect.min.x + from as f32 * w..=rect.min.x + to as f32 * w,
                    y,
                    stroke,
                );
            }
        }
        let Some(pos) = response.hover_pos().filter(|p| rect.contains(*p)) else {
            return;
        };
        let point = TerminalBackend::selection_point(
            pos.x - rect.min.x,
            pos.y - rect.min.y,
            &content.terminal_size,
            offset,
        );
        let Some(url) = links
            .iter()
            .find(|l| l.start <= point && point <= l.end)
            .map(|l| l.text.clone())
        else {
            return;
        };
        if ui.input(|i| i.modifiers.command_only()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        response
            .clone()
            .on_hover_text_at_pointer(tr!("{url}\nCtrl+click to open", url));
        let released_with_modifier = ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                    ..
                } if modifiers.command_only())
            })
        });
        if released_with_modifier && response.clicked_by(egui::PointerButton::Primary) {
            (self.hint_action)(ui.ctx(), &crate::hints::HintAction::Open(url));
        }
    }

    
    fn explain_numbers(&mut self, ui: &egui::Ui, response: &egui::Response) {
        use alacritty_terminal::grid::Dimensions;
        let content = self.backend.last_content();
        let mouse_app = content.terminal_mode.intersects(alacritty_terminal::term::TermMode::MOUSE_MODE);
        let Some(core) = self.core().filter(|_| self.link.is_none() && self.live_numbers && !self.is_elsewhere() && !mouse_app && self.hint.is_none() && !self.handle.closed.load(Ordering::Acquire)) else {
            self.numbers = None;
            self.explainer = Default::default();
            return;
        };
        let offset = content.grid.display_offset();
        let key = content_key(&self.backend);
        if self.numbers.as_ref().is_none_or(|(k, _)| *k != key) {
            let lines = visible_cells(&content.grid);
            let texts: Vec<String> = lines.iter().map(|cells| cells.iter().map(|c| c.0).collect()).collect();
            let links = self.links.as_ref().map_or(&[][..], |(_, links)| links.as_slice());
            let found = crate::live_numbers::find(&texts).into_iter().filter_map(|f| {
                let cells = &lines[f.line];
                let (start, end) = (cells.get(f.range.start)?.1, cells.get(f.range.end.checked_sub(1)?)?.1);
                let free = !links.iter().any(|link| link.start <= end && start <= link.end);
                free.then(|| (crate::hints::Target { start, end, text: String::new() }, f.thing))
            }).collect();
            self.numbers = Some((key, found));
        }
        let Some((_, numbers)) = &self.numbers else { return; };
        let rect = response.rect;
        let (w, h) = (f32::from(content.terminal_size.cell_width), f32::from(content.terminal_size.cell_height));
        let (columns, rows) = (content.grid.columns() as i32, content.grid.screen_lines() as i32);
        let painter = ui.painter().with_clip_rect(rect);
        let color = Tokens::get(ui.ctx()).text_dim;
        let pointer = response.hover_pos().filter(|p| rect.contains(*p));
        let mut under = None;
        #[cfg(test)]
        self.explainer.words.clear();
        for (target, thing) in numbers {
            for line in target.start.line.0..=target.end.line.0 {
                let row = line + offset as i32;
                if !(0..rows).contains(&row) { continue; }
                let from = if line == target.start.line.0 { target.start.column.0 as i32 } else { 0 };
                let to = if line == target.end.line.0 { target.end.column.0 as i32 + 1 } else { columns };
                let word = egui::Rect::from_min_max(rect.min + egui::vec2(from as f32 * w, row as f32 * h), rect.min + egui::vec2(to as f32 * w, (row + 1) as f32 * h));
                crate::live_numbers::underline(&painter, word.left()..=word.right(), word.bottom(), color);
                #[cfg(test)]
                self.explainer.words.push((*thing, word));
                if pointer.is_some_and(|p| word.contains(p)) { under = Some((*thing, word)); }
            }
        }
        self.explainer.ui(ui.ctx(), egui::Id::unique((&self.handle.id, "live-numbers")), &core, self.session_id, under);
    }

    fn paint_hints(&self, ui: &egui::Ui, rect: egui::Rect) {
        let Some((hint, _, _)) = &self.hint else {
            return;
        };
        let content = self.backend.last_content();
        let (w, h) = (
            f32::from(content.terminal_size.cell_width),
            f32::from(content.terminal_size.cell_height),
        );
        let offset = content.grid.display_offset() as i32;
        let font = FontId::monospace((h * 0.8).max(8.0));
        for (target, label) in hint.visible() {
            let row = target.start.line.0 + offset;
            if row < 0 {
                continue;
            }
            let at = rect.min + egui::vec2(target.start.column.0 as f32 * w, row as f32 * h);
            let size = egui::vec2(w * label.chars().count() as f32, h);
            ui.painter().rect_filled(
                egui::Rect::from_min_size(at, size),
                2.0,
                egui::Color32::from_rgb(0xf5, 0xc2, 0x11),
            );
            ui.painter().text(
                at,
                egui::Align2::LEFT_TOP,
                label,
                font.clone(),
                egui::Color32::BLACK,
            );
        }
    }

    
    
    fn paint_gutter(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        use alacritty_terminal::grid::Dimensions;
        let content = self.backend.last_content();
        let grid = &content.grid;
        let (rows, cell) = (
            grid.screen_lines(),
            f32::from(content.terminal_size.cell_height),
        );
        let mut zones = lock(&self.zones);
        zones.prune(
            content.scrolled,
            self.backend.history_limit(),
            grid.columns(),
        );
        if zones.is_empty()
            || grid.display_offset() == 0
                && content
                    .terminal_mode
                    .contains(alacritty_terminal::term::TermMode::ALT_SCREEN)
        {
            return;
        }
        let top = -(grid.display_offset() as i32);
        let t = Tokens::get(ui.ctx());
        for (line, exit) in zones.markers(top, rows, content.scrolled) {
            let color = match exit {
                Some(0) => egui::Color32::from_rgb(0x3f, 0xb9, 0x50),
                Some(_) => t.danger,
                None => t.text_faint,
            };
            let y = rect.min.y + (line - top) as f32 * cell;
            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::pos2(rect.min.x - 6.0, y), egui::vec2(3.0, cell)),
                0.0,
                color,
            );
        }
    }

    
    fn history_ghost(&self, ctx: &egui::Context, active: bool) -> Option<String> {
        if !active || self.inline.ghost().is_some() {
            return None;
        }
        if self.backend.current_generation() != self.backend.snapshot_generation() {
            ctx.request_repaint(); 
            return None;
        }
        let prefix = self.echoed_prefix()?;
        self.history
            .as_ref()?
            .with_entries(|entries| crate::history_suggest::suffix(&prefix, entries))
    }

    /// Offer the saved password where sudo asks for it. Only a click enters it.
    fn sudo_offer(&self, ui: &egui::Ui, channel_open: bool) {
        // A password never goes over a line by a button that was made for SSH.
        if !channel_open || self.link.is_some() || self.handle.agent.active() { return; }
        let line = {
            let content = self.backend.last_content();
            shell_cwd::screen(&content.grid, content.terminal_mode).line
        };
        // Another server is not to get the password of this one.
        if !asks_for_sudo(&line) || self.is_elsewhere() { return; }
        let Some(core) = self.registered.as_ref().and_then(std::sync::Weak::upgrade) else { return; };
        let Some(password) = core.sudo_password(&self.handle.profile) else { return; };
        let area = ui.available_rect_before_wrap();
        egui::Area::new(ui.id().with("sudo-offer")).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(area.right_bottom() - egui::vec2(24.0, 16.0)).show(ui.ctx(), |ui| {
                let button = crate::dialogs::primary(ui, crate::icons::KEY, tr!("Enter the saved sudo password of {}", self.handle.profile));
                if crate::automation::named(ui.add(button), "sudo.offer").clicked() {
                    let mut line = zeroize::Zeroizing::new(password.as_bytes().to_vec());
                    line.push(b'\n');
                    let _ = self.handle.input.send(TermInput::Confirmed(line.to_vec()));
                }
            });
    }

    /// Remember only the commands that the other side has shown: the rest can be passwords.
    fn record_seen_commands(&mut self, ctx: &egui::Context) {
        if !self.unseen.is_empty() {
            let line = std::mem::take(&mut self.seen_line);
            let shown = self.backend.search_lines(self.unseen.len() + 200);
            let mut waiting = Vec::new();
            for (command, since) in std::mem::take(&mut self.unseen) {
                let text = command.trim_end();
                let seen = line.chars().count() > 1 && command.starts_with(&line) || line == command
                    || shown.iter().any(|row| row.text.trim_end().ends_with(text));
                if seen {
                    if let Some(history) = &self.history { history.record(&command); }
                } else if since.elapsed() < std::time::Duration::from_secs(3) {
                    ctx.request_repaint_after(std::time::Duration::from_millis(500));
                    waiting.push((command, since));
                } else {
                    lock(&self.inline.input_context).commands.retain(|c| *c != command);
                }
            }
            self.unseen = waiting;
        }
        match self.echoed_prefix() {
            Some(line) => self.seen_line = line,
            None if lock(&self.inline.input_context).prefix().is_empty() => self.seen_line.clear(),
            None => {}
        }
    }

    /// The line being typed, when it is really on the screen. A line the remote
    /// side does not echo, such as a password, never gets a suggestion here.
    fn echoed_prefix(&self) -> Option<String> {
        let content = self.backend.last_content();
        if self.backend.current_generation() != self.backend.snapshot_generation()
            || self.handle.closed.load(Ordering::Acquire)
            || content.selectable_range.is_some()
            || content
                .terminal_mode
                .contains(alacritty_terminal::term::TermMode::ALT_SCREEN)
        {
            return None;
        }
        let prefix = lock(&self.inline.input_context).prefix().to_owned();
        egui_term::echoed_input(&content.grid, &prefix)?;
        Some(prefix)
    }

    fn has_suggestion(&self, ctx: &egui::Context) -> bool {
        self.echoed_prefix().is_some()
            && (self.inline.ghost().is_some() || self.history_ghost(ctx, true).is_some())
    }

    /// Type the suggestion shown after the cursor into the shell, without running it.
    fn insert_suggestion(&mut self, ctx: &egui::Context) {
        if self.echoed_prefix().is_none() {
            return;
        }
        let edit = match self.inline.accept() {
            Some(edit) => edit,
            None => {
                let Some(edit) = self.history_ghost(ctx, true) else { return };
                lock(&self.inline.input_context).input(edit.as_bytes());
                self.inline.clear();
                edit
            }
        };
        if let Some(broadcast) = &self.broadcast {
            broadcast.send(&self.handle.id, edit.as_bytes());
        }
        let _ = self
            .handle
            .input
            .send(TermInput::ObservedBytes(edit.into_bytes()));
        self.claim_focus = true;
    }

    
    fn search_keys(&mut self, ctx: &egui::Context, out: &crate::scrollback_search::BarOutput) {
        if out.close {
            self.close_search(ctx);
            return;
        }
        if out.next {
            self.search.step(true);
        }
        if out.previous {
            self.search.step(false);
        }
    }

    
    
    fn close_search(&mut self, ctx: &egui::Context) {
        let Some(previous) = self.search.close() else {
            return;
        };
        self.restore_owner(ctx, previous);
    }

    fn restore_owner(&mut self, ctx: &egui::Context, previous: KeyOwner) {
        if previous == KeyOwner::Search && self.search.is_open() {
            self.search.open(ctx, previous);
            self.owner = previous;
            return;
        }
        self.owner = KeyOwner::Emulator;
        self.claim_focus = true;
    }

    fn enabled(&self, action: TerminalAction, font_size: f32) -> bool {
        match action {
            TerminalAction::Copy => self.backend.last_content().selectable_range.is_some(),
            TerminalAction::FontSmaller => terminal_actions::zoom(font_size, false) < font_size,
            TerminalAction::FontLarger => terminal_actions::zoom(font_size, true) > font_size,
            TerminalAction::CloseChannel => !self.handle.closed.load(Ordering::Acquire),
            TerminalAction::PreviousPrompt | TerminalAction::NextPrompt => {
                !lock(&self.zones).is_empty()
            }
            TerminalAction::Paste | TerminalAction::PrepareCommands => !self.handle.closed.load(Ordering::Acquire),
            TerminalAction::WayBack => !self.handle.closed.load(Ordering::Acquire) && !self.is_elsewhere() && self.core().is_some_and(|core| core.can_open_way_back(self.session_id)),
            TerminalAction::PrepareArguments => !self.handle.closed.load(Ordering::Acquire) && self.backend.last_content().selectable_range.is_some(),
            TerminalAction::FilesHere => lock(&self.handle.folder).as_ref().is_some_and(|f| f.starts_with('/')),
            TerminalAction::SelectAll | TerminalAction::ClearScrollback | TerminalAction::FindEverywhere | TerminalAction::QuietOutput => true,
            TerminalAction::HintOpen | TerminalAction::HintCopy => !self
                .backend
                .last_content()
                .terminal_mode
                .contains(alacritty_terminal::term::TermMode::ALT_SCREEN),
            TerminalAction::CopyLastOutput => lock(&self.zones)
                .last_output(self.backend.last_content().scrolled)
                .is_some(),
            TerminalAction::Search
            | TerminalAction::Palette
            | TerminalAction::Settings
            | TerminalAction::TerminalSettings
            | TerminalAction::NetworkScanner => true,
        }
    }

    fn disabled_reason(&self, action: TerminalAction, size: f32) -> Option<&'static str> {
        if self.enabled(action, size) {
            return None;
        }
        Some(match action {
            TerminalAction::Copy => tr("Select output to copy"),
            TerminalAction::CloseChannel => tr("The shell channel has ended"),
            TerminalAction::Paste => tr("The shell channel has ended"),
            TerminalAction::PreviousPrompt
            | TerminalAction::NextPrompt
            | TerminalAction::CopyLastOutput => {
                tr("Needs shell integration: source the snippet from the terminal settings")
            }
            TerminalAction::HintOpen | TerminalAction::HintCopy => tr("Not on the alternate screen"),
            TerminalAction::FilesHere | TerminalAction::WayBack if self.link.is_some() => tr("Only in SSH terminals"),
            TerminalAction::FilesHere => tr("The folder of the shell is not known"),
            TerminalAction::WayBack => tr("Not possible here now"),
            TerminalAction::PrepareCommands => tr("The shell channel has ended"),
            TerminalAction::PrepareArguments => tr("Select the lines first"),
            _ => tr("Font size limit reached"),
        })
    }

    
    
    fn dispatch(&mut self, ctx: &egui::Context, action: TerminalAction, font_size: f32) {
        if !self.enabled(action, font_size) {
            return;
        }
        match action {
            TerminalAction::Settings => self.palette.settings_requested = true,
            TerminalAction::NetworkScanner => self.palette.network_scanner_requested = true,
            TerminalAction::TerminalSettings => self.settings.open = true,
            TerminalAction::Palette => {
                self.palette.open(ctx, self.owner);
                self.owner = KeyOwner::Palette;
                self.claim_focus = false;
            }
            TerminalAction::Copy => ctx.copy_text(self.backend.selectable_content()),
            TerminalAction::PreviousPrompt | TerminalAction::NextPrompt => {
                let up = action == TerminalAction::PreviousPrompt;
                let content = self.backend.last_content();
                let top = -(content.grid.display_offset() as i32);
                let target = lock(&self.zones).jump(top, content.scrolled, up);
                match (target, up) {
                    (Some(line), _) => self.backend.scroll_to_line(line),
                    
                    (None, false) => self.backend.scroll_to_line(0),
                    (None, true) => {}
                }
            }
            TerminalAction::HintOpen | TerminalAction::HintCopy => {
                let mode = if action == TerminalAction::HintOpen {
                    crate::hints::Mode::Open
                } else {
                    crate::hints::Mode::Copy
                };
                let content = self.backend.last_content();
                self.hint = crate::hints::HintMode::start(mode, &content.grid).map(|h| {
                    (
                        h,
                        self.backend.snapshot_generation(),
                        content.grid.display_offset(),
                    )
                });
            }
            TerminalAction::Paste => self.paste(),
            TerminalAction::PrepareCommands => {
                if !self.steps.open { self.steps.start(""); }
            }
            TerminalAction::PrepareArguments => {
                let lines = self.backend.selectable_content();
                self.steps.start_arguments(&lines);
            }
            TerminalAction::FilesHere => {
                let folder = lock(&self.handle.folder).clone();
                if let (Some(core), Some(directory)) = (self.registered.as_ref().and_then(|core| core.upgrade()), folder) { core.notify(crate::core::UiEvent::OpenSftpAt { session_id: self.session_id, directory }); }
            }
            TerminalAction::FindEverywhere => {
                let selected = self.backend.selectable_content();
                let text = selected.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim().to_owned();
                if let Some(core) = self.registered.as_ref().and_then(|core| core.upgrade()) { core.notify(crate::core::UiEvent::FindInTerminals { text }); }
            }
            TerminalAction::WayBack => self.way_back = Some(crate::way_back_ui::Ask::new(true)),
            TerminalAction::QuietOutput => {
                let lines = self.output_lines();
                if let Some(core) = self.registered.as_ref().and_then(|core| core.upgrade()) { core.notify(crate::core::UiEvent::QuietOutput { title: self.title.clone(), lines }); }
            }
            TerminalAction::SelectAll => self.backend.select_all(),
            TerminalAction::ClearScrollback => self.question = Some(Question::ClearScrollback),
            TerminalAction::CopyLastOutput => {
                let content = self.backend.last_content();
                let range = lock(&self.zones).last_output(content.scrolled);
                if let Some((start, end)) = range {
                    ctx.copy_text(crate::shell_integration::grid_text(
                        &content.grid,
                        start,
                        end,
                    ));
                }
            }
            TerminalAction::FontSmaller => {
                self.font_size = Some(terminal_actions::zoom(font_size, false))
            }
            TerminalAction::FontLarger => {
                self.font_size = Some(terminal_actions::zoom(font_size, true))
            }
            TerminalAction::CloseChannel => {
                let _ = self.handle.input.send(TermInput::Close);
            }
            
            
            TerminalAction::Search => {
                self.search.open(ctx, self.owner);
                self.owner = KeyOwner::Search;
                self.claim_focus = false;
            }
        }
    }
}

const LINK_TLDS: [&str; 24] = [
    "com", "org", "net", "edu", "gov", "mil", "int", "io", "dev", "app", "info", "biz", "ru", "su",
    "uk", "de", "fr", "eu", "us", "ca", "nl", "se", "ch", "jp",
];

const MAX_LINK_LINE_CHARS: usize = 4096;

fn scheme_link_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(crate::hints::URL_PATTERN)
            .unwrap_or_else(|e| unreachable!("the constant URL pattern must compile: {e}"))
    })
}

fn bare_link_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?i)(?:^|[^\w@./:~-])((?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+([a-z]{2,63})(?::\d{1,5})?(?:[/?#][^\x00-\x1F\x7F-\x9F<>"\s{}\^`\\]*)?)"#,
        )
        .unwrap_or_else(|e| unreachable!("the constant bare-link pattern must compile: {e}"))
    })
}

fn link_open_binding() -> egui_term::Binding<egui_term::InputKind> {
    egui_term::Binding {
        target: egui_term::InputKind::Mouse(egui::PointerButton::Primary),
        modifiers: egui::Modifiers::COMMAND,
        terminal_mode_include: egui_term::TerminalMode::empty(),
        terminal_mode_exclude: egui_term::TerminalMode::empty(),
    }
}

pub(crate) fn link_spans(line: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut found: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for m in scheme_link_regex().find_iter(line) {
        let url = crate::hints::post_process(m.as_str());
        if egui_term::openable(url) {
            found.push((m.start()..m.start() + url.len(), url.to_owned()));
        }
    }
    for c in bare_link_regex().captures_iter(line) {
        let (Some(m), Some(tld)) = (c.get(1), c.get(2)) else {
            continue;
        };
        let text = crate::hints::post_process(m.as_str());
        let range = m.start()..m.start() + text.len();
        let www = text.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www."));
        let known = LINK_TLDS.contains(&tld.as_str().to_ascii_lowercase().as_str());
        if (www || known) && !found.iter().any(|(r, _)| r.start < range.end && range.start < r.end) {
            found.push((range, format!("https://{text}")));
        }
    }
    found.sort_by_key(|(r, _)| r.start);
    let chars = |b: usize| line[..b].chars().count();
    found
        .into_iter()
        .map(|(r, url)| (chars(r.start)..chars(r.end), url))
        .collect()
}

type SeenCell = (char, alacritty_terminal::index::Point, Option<alacritty_terminal::term::cell::Hyperlink>);

/// The lines on the screen; rows of a line that was too long for one stand together.
/// Names the content that was last read. The terminal may already have received more, and
/// what is found in the old lines must not pass for the new ones.
fn content_key(backend: &egui_term::TerminalBackend) -> (u64, usize, usize) {
    use alacritty_terminal::grid::Dimensions;
    let grid = &backend.last_content().grid;
    (backend.snapshot_generation(), grid.display_offset(), grid.columns())
}

fn visible_cells(grid: &alacritty_terminal::grid::Grid<alacritty_terminal::term::cell::Cell>) -> Vec<Vec<SeenCell>> {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line, Point};
    use alacritty_terminal::term::cell::Flags;
    let columns = grid.columns();
    let mut lines = Vec::new();
    if columns == 0 {
        return lines;
    }
    let top = -(grid.display_offset() as i32);
    let mut line = top.max(grid.topmost_line().0);
    let last = (top + grid.screen_lines() as i32 - 1).min(grid.bottommost_line().0);
    while line <= last {
        let mut cells = Vec::new();
        loop {
            let row = &grid[Line(line)];
            for col in 0..columns {
                let cell = &row[Column(col)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                    || cells.len() >= MAX_LINK_LINE_CHARS
                {
                    continue;
                }
                let c = if cell.c == '\0' || cell.c == '\t' { ' ' } else { cell.c };
                cells.push((c, Point::new(Line(line), Column(col)), cell.hyperlink()));
            }
            let wraps = row[Column(columns - 1)].flags.contains(Flags::WRAPLINE);
            line += 1;
            if !wraps || line > last {
                break;
            }
        }
        lines.push(cells);
    }
    lines
}

fn visible_links(
    grid: &alacritty_terminal::grid::Grid<alacritty_terminal::term::cell::Cell>,
) -> Vec<crate::hints::Target> {
    let mut out = Vec::new();
    for cells in visible_cells(grid) {
        let first = out.len();
        let mut i = 0;
        while i < cells.len() {
            let Some(link) = &cells[i].2 else {
                i += 1;
                continue;
            };
            let mut j = i;
            while j + 1 < cells.len() && cells[j + 1].2.as_ref() == Some(link) {
                j += 1;
            }
            if egui_term::openable(link.uri()) {
                out.push(crate::hints::Target {
                    start: cells[i].1,
                    end: cells[j].1,
                    text: link.uri().to_owned(),
                });
            }
            i = j + 1;
        }
        let text: String = cells.iter().map(|c| c.0).collect();
        for (range, url) in link_spans(&text) {
            if range.is_empty() {
                continue;
            }
            let (start, end) = (cells[range.start].1, cells[range.end - 1].1);
            if !out[first..].iter().any(|t| t.start <= end && start <= t.end) {
                out.push(crate::hints::Target { start, end, text: url });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{ChannelIo, TermInput, TerminalHandle, TerminalTab};
    #[cfg(target_os = "linux")]
    mod clipboard_display {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/clipboard_display.rs"
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn suite_runs_without_a_display() {
        clipboard_display::headless_suite();
    }

    static CLIPBOARD_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn paste_scanner_and_defanging() {
        let report = super::scan_paste("a\u{200b}\u{202e}\t\n");
        assert_eq!((report.invisible, report.bidi, report.controls), (1, 1, 0));
        assert_eq!(super::defang_paste("a\x1b[200~b\x1b[201~c"), "abc");
    }

    #[test]
    fn paste_preferences_hold_or_strip_before_sending() {
        let (mut tab, _, mut rx) = detached();
        pasting(&mut tab, "a\nb");
        tab.paste();
        assert!(tab.pending_paste.is_some());
        no_bytes(&mut rx, "multiline confirmation");
        tab.pending_paste = None;
        tab.prefs.paste_confirm_multiline = false;
        tab.paste();
        assert_eq!(drain(&mut rx).0, vec![b"a\nb".to_vec()]);
        pasting(&mut tab, "a\u{200b}b");
        tab.paste();
        assert_eq!(drain(&mut rx).0, vec![b"ab".to_vec()]);
        tab.prefs.paste_strip_invisible = false;
        tab.paste();
        assert!(tab.pending_paste.is_some());
        no_bytes(&mut rx, "hidden character confirmation");
    }

    #[test]
    fn confirmation_orders_hidden_and_multiline_and_can_cancel() {
        let (mut tab, _, mut rx) = detached();
        tab.prefs.paste_strip_invisible = false;
        pasting(&mut tab, "one\u{200b}\ntwo");
        tab.paste();
        let mut h = harness(vec![tab]);
        h.run();
        h.get_by_label("Paste as-is").click();
        h.run();
        no_bytes(&mut rx, "hidden confirmation alone");
        assert!(h.state()[0].pending_paste.is_some());
        h.get_by_label("Cancel").click();
        h.run();
        assert!(h.state()[0].pending_paste.is_none());
        no_bytes(&mut rx, "cancelled paste");
    }

    #[test]
    fn a_pasted_script_can_run_one_command_at_a_time() {
        let (mut tab, feed, mut rx) = detached();
        pasting(&mut tab, "make\r\nfor i in 1 2; do\r\n  echo $i\r\ndone");
        tab.paste();
        let zones = tab.zones.clone();
        let mut h = harness(vec![tab]);
        h.run();
        let mark = |text: &str| super::feed_output(&feed, &mut crate::shell_integration::MarkScanner::default(), &zones, text.as_bytes());
        mark("\x1b]133;A\x07$ \x1b]133;B\x07");
        h.get_by_label("One by one").click();
        h.run();
        no_bytes(&mut rx, "nothing runs by itself");
        h.get_by_label("Command 1 of 2");
        h.get_by_label("Run").click();
        h.run();
        assert_eq!(drain(&mut rx).0, vec![b"make\r".to_vec()]);
        mark("make\r\n\x1b]133;C\x07building");
        h.run();
        h.get_by_label("the last one is running…");
        h.get_by_label("Run").click();
        h.run();
        no_bytes(&mut rx, "the first command is still running");
        mark("\r\n\x1b]133;D;2\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        h.run();
        h.get_by_label("the last one failed with exit status 2");
        h.get_by_label("Run").click();
        h.run();
        assert_eq!(drain(&mut rx).0, vec![b"for i in 1 2; do\n  echo $i\ndone\r".to_vec()]);
        h.get_by_label("All commands are done");
    }

    #[test]
    fn osc52_clipboard_writes_require_opt_in() {
        let (mut tab, feed, _) = detached();
        feed.feed(b"\x1b]52;c;aGVsbG8=\x07");
        let event = loop {
            let event = tab.events.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
            if matches!(event.1, egui_term::PtyEvent::ClipboardStore(..)) { break event; }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(event).unwrap();
        tab.events = rx;
        let mut h = harness(vec![tab]);
        h.run();
        assert!(!h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(_))));
        h.state_mut()[0].prefs.osc52_clipboard = true;
        tx.send((0, egui_term::PtyEvent::ClipboardStore(alacritty_terminal::term::ClipboardType::Clipboard, "hello".into()))).unwrap();
        h.run();
        assert!(h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "hello")));
    }
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::sync::mpsc;

    
    
    fn detached() -> (
        TerminalTab,
        egui_term::RemoteFeed,
        mpsc::UnboundedReceiver<TermInput>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (event_tx, events) = std::sync::mpsc::channel();
        let id = super::NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let inline = crate::local_suggestions::InlineSuggestions::default();
        let agent = Arc::new(crate::terminal_agent::Agent::default());
        let io = Arc::new(ChannelIo {
            broadcast: None,
            id: String::new(),
            tx: tx.clone(),
            alt_backspace: false,
            input_context: inline.input_context.clone(),
            agent: agent.clone(),
        });
        let (backend, feed) =
            egui_term::TerminalBackend::new_remote(id, egui::Context::default(), event_tx, io)
                .expect("widget");
        let handle = TerminalHandle {
            id: format!("terminal-{id}"),
            session_id: 1,
            profile: "test".into(),
            title: Arc::new(Mutex::new("test".into())),
            size: Arc::new(Mutex::new((80, 24))),
            closed: Arc::new(AtomicBool::new(false)),
            input: tx,
            agent,
            screen: Arc::default(),
            folder: Arc::default(), recorder: Arc::default(),
        };
        let tab = TerminalTab {
            title: "test".into(),
            session_id: 1,
            host: "test-host".into(),
            backend,
            events,
            shared: Default::default(),
            remote_title: None,
            window_title_enabled: false,
            close_on_exit_code: None,
            handle,
            broadcast: None,
            snippets: Vec::new(),
            registered: None,
            log_picker: Default::default(),
            log_text: None,
            log_error: None,
            log_write_error: Default::default(),
            fn_keys: Vec::new(),
            bell: crate::bell::Bell::new(false, Box::new(|| {})),
            theme: egui_term::TerminalTheme::default(),
            classic_theme: None,
            share_screen: false,
            read_cache: None,
            font_size: None,
            inline,
            owner: super::KeyOwner::Emulator,
            history: Some(crate::core::CommandHistory::detached("profile-1")),
            lookup: None,
            cwd: crate::shell_cwd::ShellCwd::new(),
            seen_end: false,
            view_id: None,
            toolbar_ids: Vec::new(),
            claim_focus: true,
            search: crate::scrollback_search::ScrollbackSearch::new(("test", id)),
            palette: crate::command_palette::CommandPalette::new(id),
            prefs: Default::default(),
            settings: crate::terminal_settings::SettingsPanel::new(("test", id)),
            store: None,
            font_choice: Default::default(),
            saved: None,
            reconnect_requested: false,
            highlighter: Default::default(),
            reconnecting: false,
            question: None,
            guard: Arc::default(),
            offer_way_back: false,
            way_back: None,
            show_news: false,
            go_back_to: None,
            zones: Default::default(),
            hint: None,
            hint_action: Box::new(|ctx, action| crate::hints::perform(ctx, action)),
            paste_source: Box::new(super::native_clipboard_text),
            pending_paste: None,
            steps: Default::default(),
            snippet_question: None,
            selection_drag: None,
            links: None,
            live_numbers: false,
            link: None,
            unseen: Vec::new(),
            seen_line: String::new(),
            numbers: None,
            explainer: Default::default(),
        };
        (tab, feed, rx)
    }

    #[test]
    fn saving_log_reports_unavailable_core() {
        let (mut tab, _, _) = detached();
        tab.save_session_log(&egui::Context::default());
        assert!(tab.log_error.as_deref().unwrap().contains("unavailable"));
    }

    #[test]
    fn insert_text_sends_bytes_and_respects_closed_handle() {
        let (mut tab, _feed, mut rx) = detached();
        tab.insert_text("echo hello", false);
        assert!(matches!(rx.try_recv(), Ok(TermInput::Bytes(bytes)) if bytes == b"echo hello"));
        tab.insert_text("pwd", true);
        assert!(matches!(rx.try_recv(), Ok(TermInput::Bytes(bytes)) if bytes == b"pwd\r"));
        tab.handle.closed.store(true, Ordering::Release);
        tab.insert_text("ignored", true);
        assert!(rx.try_recv().is_err());
    }

    fn harness(tabs: Vec<TerminalTab>) -> Harness<'static, Vec<TerminalTab>> {
        harness_with(tabs, [1200.0, 400.0], 0.25, false)
    }

    #[test]
    fn copy_on_select_defaults_and_round_trips() {
        let mut prefs: vault_core::TerminalTabPreferences = serde_json::from_str("{}").unwrap();
        assert!(prefs.copy_on_select);
        prefs.copy_on_select = false;
        let saved = serde_json::to_string(&prefs).unwrap();
        assert!(!serde_json::from_str::<vault_core::TerminalTabPreferences>(&saved).unwrap().copy_on_select);
    }

    #[test]
    fn link_spans_find_scheme_and_bare_links_but_not_paths_or_file_urls() {
        let spans = |line| super::link_spans(line);
        assert_eq!(
            spans("GET https://a.example/x?y=1. ok"),
            [(4..27, "https://a.example/x?y=1".to_owned())]
        );
        assert_eq!(
            spans("see www.example.org/docs, or mailto:ops@corp.example"),
            [
                (4..24, "https://www.example.org/docs".to_owned()),
                (29..52, "mailto:ops@corp.example".to_owned()),
            ]
        );
        assert_eq!(
            spans("host status.github.com:443 up"),
            [(5..26, "https://status.github.com:443".to_owned())]
        );
        assert_eq!(
            spans("ünï https://ü.example"),
            [(4..21, "https://ü.example".to_owned())]
        );
        for plain in [
            "file:///etc/passwd",
            "cargo build src/main.rs",
            "/var/log/example.com/access.log",
            "edit nginx.conf and config.json",
            "user root@example.com logged in",
            "version 1.2.3 node1.cluster.local",
            "ssh:host git://h/r",
        ] {
            assert_eq!(spans(plain), [], "{plain}");
        }
    }

    #[test]
    fn clickable_links_open_only_on_modifier_click_and_respect_the_preference() {
        use crate::hints::HintAction;
        for enabled in [true, false] {
            let (mut tab, feed, _rx) = detached();
            tab.prefs.clickable_links = enabled;
            let seen = recording(&mut tab);
            feed.feed(b"log: see www.example.org/x now");
            let mut h = harness(vec![tab]);
            h.run();
            let tab = &h.state()[0];
            assert_eq!(tab.links.is_some(), enabled);
            let rect = h.ctx.read_response(tab.view_id.unwrap()).unwrap().rect;
            let size = tab.backend.last_content().terminal_size;
            let pos = rect.min
                + egui::vec2(
                    12.5 * f32::from(size.cell_width),
                    0.5 * f32::from(size.cell_height),
                );
            for modifiers in [Modifiers::NONE, Modifiers::COMMAND] {
                h.hover_at(pos);
                h.run();
                for pressed in [true, false] {
                    let event = Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers,
                    };
                    h.event(event);
                    h.run();
                }
                if enabled && modifiers.is_none() {
                    assert!(seen.lock().unwrap().is_empty(), "a plain click only selects");
                }
            }
            let expected = if enabled {
                vec![HintAction::Open("https://www.example.org/x".into())]
            } else {
                vec![]
            };
            assert_eq!(*seen.lock().unwrap(), expected);
        }
    }

    #[test]
    fn copy_on_select_copies_only_when_enabled() {
        for enabled in [true, false] {
            let (mut tab, feed, _) = detached();
            tab.prefs.copy_on_select = enabled;
            let mut h = harness(vec![tab]);
            h.run();
            feed.feed("selectme".repeat(400).as_bytes());
            h.run();
            let (from, to) = (egui::pos2(100.0, 200.0), egui::pos2(400.0, 200.0));
            let button = |pos, pressed| egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
            };
            for event in [egui::Event::PointerMoved(from), button(from, true), egui::Event::PointerMoved(to)] {
                h.event(event);
                h.step();
            }
            h.event(button(to, false));
            h.step();
            let copied: Vec<_> = h.output().platform_output.commands.iter().filter_map(|c| match c {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            }).collect();
            let selected = h.state()[0].backend.selectable_content();
            assert!(!selected.is_empty());
            assert_eq!(copied, if enabled { vec![selected] } else { vec![] });
        }
    }

    #[test]
    fn terminal_responses_are_separate_from_user_input() {
        let (tab, feed, mut rx) = detached();
        tab.handle.agent.set_ready(true);
        while rx.try_recv().is_ok() {}
        feed.feed(b"\x1b[6n");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let response = loop {
            if let Ok(response) = rx.try_recv() { break response; }
            assert!(std::time::Instant::now() < deadline, "terminal reply event was not delivered");
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert!(matches!(response, TermInput::Reply(bytes) if bytes.ends_with(b"R")));
        assert!(tab.handle.agent.ready());
        assert!(lock(&tab.inline.input_context).prefix().is_empty());
    }

    #[test]
    fn a_terminal_is_given_to_agents_from_its_menu() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (tx, _) = std::sync::mpsc::channel();
        let core = crate::core::Core::new(crate::paths::Paths::under(dir.path()), rt.handle().clone(), tx).unwrap();
        let (mut tab, _, _rx) = detached();
        let id = tab.handle.id.clone();
        let session_id = tab.session_id;
        tab.register(&core);
        let mut h = harness(vec![tab]);
        h.run();
        more(&mut h, 0, "Use for agent");
        assert_eq!(core.agent_terminal_id(session_id), Some(id));
        for label in ["Stop agent", "Resume agent", "Pause agents"] {
            assert!(h.query_by_label(label).is_none(), "{label} is in the window title row only");
        }
    }

    
    
    
    /// Open the "More" menu of one terminal and click an entry.
    fn more(h: &mut Harness<'static, Vec<TerminalTab>>, terminal: usize, entry: &str) {
        open_more(h, terminal);
        h.get_by_label(entry).click();
        h.run();
    }

    fn open_more(h: &mut Harness<'static, Vec<TerminalTab>>, terminal: usize) {
        h.get_all_by_label("More").nth(terminal).expect("menu button").click();
        h.run();
    }

    fn close_more(h: &mut Harness<'static, Vec<TerminalTab>>) {
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.query_by_label("Close this shell").is_none(), "the menu is closed");
    }

    fn harness_with(
        tabs: Vec<TerminalTab>,
        size: [f32; 2],
        step_dt: f32,
        tofu: bool,
    ) -> Harness<'static, Vec<TerminalTab>> {
        let font = egui::FontId::monospace(13.0);
        let builder = Harness::builder().with_size(size).with_step_dt(step_dt);
        let builder = if tofu {
            builder.allow_missing_glyphs()
        } else {
            builder
        };
        builder.build_ui_state(
            move |ui, tabs: &mut Vec<TerminalTab>| {
                crate::theme::install_fonts(ui.ctx());
                ui.ctx()
                    .global_style_mut(|s| s.visuals.text_cursor.blink = false);
                let n = tabs.len();
                ui.columns(n, |columns| {
                    for (ui, tab) in columns.iter_mut().zip(tabs.iter_mut()) {
                        tab.ui(ui, &font);
                    }
                });
            },
            tabs,
        )
    }

    
    fn sent(rx: &mut mpsc::UnboundedReceiver<TermInput>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(input) = rx.try_recv() {
            match input {
                TermInput::Bytes(b) | TermInput::ObservedBytes(b) => {
                    out.push(format!("bytes {b:?}"))
                }
                TermInput::Probe(b, _) => out.push(format!("probe {b:?}")),
                TermInput::AgentBytes(b, _) => out.push(format!("bytes {b:?}")),
                TermInput::Execute(_) => out.push("execute".into()),
                TermInput::InterruptAgent => out.push("interrupt".into()),
                TermInput::Close => out.push("close".into()),
                TermInput::Confirmed(b) => out.push(format!("confirmed {b:?}")),
                TermInput::Resize(..) => {}
                TermInput::Reply(_) => {}
            }
        }
        out
    }

    
    #[test]
    #[ignore = "native X11 clipboard; automatically run by suite_runs_without_a_display when Xvfb is on PATH"]
    fn copy_through_the_toolbar_reads_back_on_the_clipboard() {
        let _guard = CLIPBOARD_TEST.lock().unwrap();
        let (tab, feed, mut rx) = detached();
        let mut harness = harness(vec![tab]);
        harness.run();
        open_more(&mut harness, 0);
        assert!(
            harness.get_by_label("Copy").accesskit_node().is_disabled(),
            "nothing selected yet"
        );
        close_more(&mut harness);
        feed.feed("selectme".repeat(400).as_bytes());
        harness.run();
        
        let (from, to) = (egui::pos2(100.0, 200.0), egui::pos2(400.0, 200.0));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        for event in [
            egui::Event::PointerMoved(from),
            button(from, true),
            egui::Event::PointerMoved(to),
            button(to, false),
        ] {
            harness.event(event);
            harness.step();
        }
        harness.run();
        let selected = harness.state()[0].backend.selectable_content();
        assert!(
            selected.len() > 10 && "selectme".repeat(10).contains(&selected),
            "{selected:?}"
        );
        open_more(&mut harness, 0);
        let copy = harness.get_by_label("Copy");
        assert!(!copy.accesskit_node().is_disabled());
        copy.click();
        harness.step();
        let copied: Vec<_> = harness
            .output()
            .platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(copied, [selected.clone()]);
        assert!(
            include_str!("../Cargo.toml").contains("features = [\"clipboard\", \"default_fonts\"")
        );
        
        
        let mut clipboard = crate::ffi::clipboard();
        clipboard.set_text(copied[0].clone());
        let mut reader = crate::ffi::clipboard();
        assert_eq!(reader.get(), Some(selected));
        harness.run();
        assert_eq!(sent(&mut rx), Vec::<String>::new(), "Copy is not Ctrl+C");
    }

    #[test]
    fn close_sends_only_close_for_its_own_channel() {
        let (a, _feed_a, mut rx_a) = detached();
        let (b, feed_b, mut rx_b) = detached();
        let mut harness = harness(vec![a, b]);
        harness.run();
        more(&mut harness, 0, "Close this shell");
        assert_eq!(sent(&mut rx_a), ["close"]);
        assert_eq!(
            sent(&mut rx_b),
            Vec::<String>::new(),
            "the other window's channel is untouched"
        );
        
        harness.state()[0]
            .handle
            .closed
            .store(true, Ordering::Release);
        harness.run();
        let mut disabled = |terminal: usize| {
            open_more(&mut harness, terminal);
            let entry = harness.get_by_label("Close this shell");
            let disabled = entry.accesskit_node().is_disabled();
            entry.click();
            harness.run();
            if disabled { close_more(&mut harness); }
            disabled
        };
        assert!(disabled(0));
        assert_eq!(sent(&mut rx_a), Vec::<String>::new());
        while rx_b.try_recv().is_ok() {}
        feed_b.feed(b"still here");
        assert!(!disabled(1));
        assert_eq!(sent(&mut rx_b), ["close"]);
    }

    #[test]
    fn the_title_row_never_changes_the_size_of_the_terminal() {
        for width in [1200.0, 420.0, 170.0] {
            let (mut tab, _feed, mut rx) = detached();
            tab.broadcast = Some(Arc::new(super::BroadcastInput { enabled: Default::default(), core: Default::default() }));
            let mut h = harness_with(vec![tab], [width, 400.0], 0.25, false);
            h.run();
            while rx.try_recv().is_ok() {}
            let mut same = |h: &mut Harness<'static, Vec<TerminalTab>>, state: &str| {
                h.run();
                while let Ok(input) = rx.try_recv() {
                    assert!(!matches!(input, TermInput::Resize(..)), "{state} at {width}");
                }
            };
            super::lock(&h.state()[0].shared).connected = true;
            same(&mut h, "connected");
            h.state_mut()[0].remote_title = Some("a very long title set by the remote program ".repeat(9));
            same(&mut h, "long title");
            h.state()[0].broadcast.as_ref().unwrap().enabled.store(true, Ordering::Relaxed);
            same(&mut h, "broadcast");
            super::lock(&h.state()[0].shared).ended = Some("connection lost: the remote side closed the connection ".repeat(5));
            h.state()[0].handle.closed.store(true, Ordering::Release);
            same(&mut h, "ended");
            h.state_mut()[0].reconnecting = true;
            same(&mut h, "reconnecting");
        }
    }

    #[test]
    fn reconnecting_a_running_shell_asks_first() {
        let (tab, _feed, _rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        more(&mut h, 0, "Reconnect");
        assert!(!h.state_mut()[0].take_reconnect_request());
        h.get_by_label("Cancel").click();
        h.run();
        assert!(!h.state_mut()[0].take_reconnect_request());
        more(&mut h, 0, "Reconnect");
        h.get_by_label("End and reconnect").click();
        h.run();
        assert!(h.state_mut()[0].take_reconnect_request());
    }

    #[test]
    fn a_reconnected_terminal_continues_below_the_old_output() {
        let (old, feed, _rx) = detached();
        let rows: String = (0..70).map(|i| format!("line {i}\r\n")).collect();
        feed.feed(rows.as_bytes());
        feed.feed(b"\x1b[31muser@host$ \x1b[?1049h\x1b[2Jfull screen program");
        let mut h = harness(vec![old]);
        h.run();
        let (mut new, new_feed, _new_rx) = detached();
        new.continue_from(&h.state()[0], true);
        h.state_mut()[0] = new;
        new_feed.feed(b"new prompt$ ");
        h.run();
        let lines: Vec<String> = h.state()[0].backend.search_lines(1000).iter().map(|l| l.text.trim_end().to_owned()).collect();
        let text = lines.join("\n");
        assert!(text.contains("line 0\nline 1\n") && text.contains("line 69\nuser@host$\n--- reconnected ---\nnew prompt$"), "{text}");
        assert!(!text.contains("full screen program"), "{text}");
    }

    #[test]
    fn dropped_session_offers_reconnect_without_replacing_scrollback() {
        let (tab, feed, _rx) = detached();
        let mut h = harness(vec![tab]);
        feed.feed(b"scrollback stays here\r\n");
        h.run();
        {
            let mut shared = super::lock(&h.state()[0].shared);
            shared.ended = Some("connection lost: peer reset".into());
            shared.session_lost = true;
        }
        h.state()[0].handle.closed.store(true, Ordering::Release);
        h.run();
        assert!(h.query_all_by_label_contains("connection lost: peer reset").next().is_some());
        h.get_by_label("Reconnect").click();
        h.run();
        assert!(h.state_mut()[0].take_reconnect_request());
        assert!(h.query_all_by_label_contains("Reconnecting…").next().is_some());
        assert!(h.get_by_label("Reconnect").accesskit_node().is_disabled(), "one attempt at a time");
        h.state_mut()[0].reconnecting = false;
        h.run();
        assert!(!h.get_by_label("Reconnect").accesskit_node().is_disabled(), "after a failure it can be tried again");
        assert!(h.state()[0]
            .backend
            .search_lines(100)
            .iter()
            .any(|line| line.text.contains("scrollback stays here")));
    }

    #[test]
    fn zoom_is_per_window_resizes_the_cells_and_stops_at_the_limits() {
        let (a, _fa, mut rx_a) = detached();
        let (b, _fb, _rx_b) = detached();
        let mut harness = harness(vec![a, b]);
        harness.run();
        let cells = |h: &Harness<'_, Vec<TerminalTab>>, i: usize| {
            let size = h.state()[i].backend.last_content().terminal_size;
            (size.cell_width, size.cell_height)
        };
        let before = cells(&harness, 0);
        assert_eq!(before, cells(&harness, 1));
        open_more(&mut harness, 0);
        for _ in 0..4 {
            harness.get_by_label("Larger font").click();
            harness.run();
        }
        assert_eq!(harness.state()[0].font_size, Some(15.0));
        assert_eq!(
            harness.state()[1].font_size,
            None,
            "the other window keeps its size"
        );
        let after = cells(&harness, 0);
        assert!(after.1 > before.1, "{before:?} -> {after:?}");
        assert_eq!(cells(&harness, 1), before);
        
        let mut resizes = Vec::new();
        while let Ok(input) = rx_a.try_recv() {
            if let TermInput::Resize(c, r) = input {
                resizes.push((c, r));
            }
        }
        let (first, last) = (resizes.first().unwrap(), resizes.last().unwrap());
        assert!(last.1 < first.1 && last.0 < first.0, "{resizes:?}");

        harness.state_mut()[0].font_size = Some(31.5);
        harness.run();
        harness.get_by_label("Larger font")
            .click();
        harness.run();
        assert_eq!(harness.state()[0].font_size, Some(32.0));
        assert!(harness.get_by_label("Larger font")
            .accesskit_node()
            .is_disabled());
        harness.state_mut()[0].font_size = Some(8.0);
        harness.run();
        assert!(harness.get_by_label("Smaller font")
            .accesskit_node()
            .is_disabled());
        assert!(!harness.get_by_label("Larger font")
            .accesskit_node()
            .is_disabled());
    }

    #[test]
    fn app_cursor_keys_start_the_widget_in_application_cursor_mode() {
        use egui_term::TerminalBackend;
        struct Sink;
        impl egui_term::RemoteIo for Sink {
            fn write(&self, _: Vec<u8>) {}
            fn resize(&self, _: u16, _: u16) {}
        }
        let (tx, _rx) = std::sync::mpsc::channel();
        let (mut backend, feed) = TerminalBackend::new_remote(
            99,
            egui::Context::default(),
            tx,
            std::sync::Arc::new(Sink),
        )
        .expect("widget");
        let app_cursor = |b: &mut TerminalBackend| {
            format!("{:?}", b.sync().terminal_mode).contains("APP_CURSOR")
        };
        assert!(!app_cursor(&mut backend));
        feed.feed(super::APP_CURSOR_ON);
        assert!(app_cursor(&mut backend));
    }

    
    
    fn cycles(n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for i in 0..n {
            out.extend_from_slice(
                format!(
                    "\x1b]133;A\x07$ \x1b]133;B\x07cmd{i}\r\n\x1b]133;C\x07out {i} a\r\nout {i} b\r\n\x1b]133;D;{}\x07",
                    i % 2
                )
                .as_bytes(),
            );
        }
        out
    }

    use super::{lock, TerminalAction};

    #[test]
    fn what_is_found_belongs_to_the_lines_that_were_read() {
        struct Sink;
        impl egui_term::RemoteIo for Sink {
            fn write(&self, _: Vec<u8>) {}
            fn resize(&self, _: u16, _: u16) {}
        }
        let (tx, _rx) = std::sync::mpsc::channel();
        let (mut backend, feed) = egui_term::TerminalBackend::new_remote(1, egui::Context::default(), tx, std::sync::Arc::new(Sink)).unwrap();
        feed.feed(b"port 8088\r\n");
        backend.sync();
        let read = super::content_key(&backend);
        // More arrives between reading and looking: nobody has read it yet.
        feed.feed(b"port 9090\r\n");
        assert_eq!(super::content_key(&backend), read);
        backend.sync();
        assert_ne!(super::content_key(&backend), read);
    }

    fn top_row_text(tab: &TerminalTab) -> String {
        let grid = &tab.backend.last_content().grid;
        let top = -(grid.display_offset() as i32);
        crate::shell_integration::grid_text(grid, top, top + 1)
    }

    #[test]
    fn shell_markers_jump_between_prompts_and_copy_the_last_output() {
        let (tab, feed, _rx) = detached();
        let mut scanner = crate::shell_integration::MarkScanner::default();
        
        let bytes = cycles(40);
        let (a, b) = bytes.split_at(bytes.len() / 2 + 3);
        super::feed_output(&feed, &mut scanner, &tab.zones, a);
        super::feed_output(&feed, &mut scanner, &tab.zones, b);
        let mut harness = harness(vec![tab]);
        harness.run();
        {
            let tab = &harness.state()[0];
            let content = tab.backend.last_content();
            assert!(content.grid.history_size() > 0, "the output scrolled");
            assert_eq!(lock(&tab.zones).zones().len(), 40);
            let (s, e) = lock(&tab.zones)
                .last_output(content.scrolled)
                .expect("output");
            assert_eq!(
                crate::shell_integration::grid_text(&content.grid, s, e),
                "out 39 a\nout 39 b",
                "rows stay true after scrolling"
            );
            assert_eq!(content.grid.display_offset(), 0);
        }
        act(&mut harness, TerminalAction::PreviousPrompt);
        harness.run();
        let first = top_row_text(&harness.state()[0]);
        assert!(first.starts_with("$ cmd"), "top row is a prompt: {first:?}");
        assert!(
            harness.state()[0]
                .backend
                .last_content()
                .grid
                .display_offset()
                > 0
        );
        act(&mut harness, TerminalAction::PreviousPrompt);
        harness.run();
        let second = top_row_text(&harness.state()[0]);
        let number = |t: &str| t.trim_start_matches("$ cmd").parse::<u32>().unwrap();
        assert_eq!(number(&second), number(&first) - 1, "the previous prompt");
        act(&mut harness, TerminalAction::NextPrompt);
        harness.run();
        assert_eq!(top_row_text(&harness.state()[0]), first);
    }

    
    
    
    
    const REAL_SHELLS: [(&str, &[u8], &str); 2] = [
        (
            "bash",
            include_bytes!("../tests/fixtures/osc133-bash.bin"),
            "demo$ ",
        ),
        (
            "zsh",
            include_bytes!("../tests/fixtures/osc133-zsh.bin"),
            "demo% ",
        ),
    ];

    #[test]
    fn real_bash_and_zsh_sessions_give_zones_jumps_and_exit_status() {
        for (shell, bytes, prompt) in REAL_SHELLS {
            let (tab, feed, _rx) = detached();
            let mut scanner = crate::shell_integration::MarkScanner::default();
            super::feed_output(&feed, &mut scanner, &tab.zones, bytes);
            let mut harness = harness(vec![tab]);
            harness.run();
            {
                let tab = &harness.state()[0];
                let zones = lock(&tab.zones);
                let exits: Vec<_> = zones.zones().iter().map(|z| z.exit).collect();
                
                assert_eq!(exits, [Some(1), Some(0), Some(0), Some(0), None], "{shell}");
                let content = tab.backend.last_content();
                
                let gutter: Vec<_> = zones
                    .markers(-10_000, 20_000, content.scrolled)
                    .into_iter()
                    .map(|(_, exit)| exit)
                    .collect();
                assert_eq!(gutter, [Some(1), Some(0), Some(0), Some(0)], "{shell}");
                let (s, e) = zones.last_output(content.scrolled).expect("output");
                let expected: Vec<String> = (1..=60).map(|i| i.to_string()).collect();
                assert_eq!(
                    crate::shell_integration::grid_text(&content.grid, s, e),
                    expected.join("\n"),
                    "{shell}: the output of seq 60"
                );
            }
            let up_down = |harness: &mut Harness<'static, Vec<TerminalTab>>, action| {
                act(harness, action);
                harness.run();
                top_row_text(&harness.state()[0])
            };
            for command in ["seq 60", "echo hi", "true", "false"] {
                assert_eq!(
                    up_down(&mut harness, TerminalAction::PreviousPrompt),
                    format!("{prompt}{command}"),
                    "{shell}"
                );
            }
            assert_eq!(
                up_down(&mut harness, TerminalAction::NextPrompt),
                format!("{prompt}true"),
                "{shell}"
            );
        }
    }

    #[test]
    fn without_markers_there_are_no_zones_and_the_actions_are_disabled() {
        let (tab, feed, _rx) = detached();
        let mut scanner = crate::shell_integration::MarkScanner::default();
        super::feed_output(
            &feed,
            &mut scanner,
            &tab.zones,
            b"$ ls\r\nfile\r\n\x1b]133;Z\x07\x1b]133;D;1",
        );
        let mut harness = harness(vec![tab]);
        harness.run();
        let tab = &harness.state()[0];
        assert!(lock(&tab.zones).is_empty());
        for a in [
            TerminalAction::PreviousPrompt,
            TerminalAction::NextPrompt,
            TerminalAction::CopyLastOutput,
        ] {
            assert!(!tab.enabled(a, 13.0));
        }
    }

    fn recording(tab: &mut TerminalTab) -> Arc<Mutex<Vec<crate::hints::HintAction>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        tab.hint_action = Box::new(move |_, action| sink.lock().unwrap().push(action.clone()));
        seen
    }

    const LINKS: &str =
        "see https://a.example/x. and \x1b]8;;https://b.example/\x1b\\link\x1b]8;;\x1b\\";

    #[test]
    fn hint_mode_labels_links_and_a_label_key_runs_the_action_not_the_shell() {
        use crate::hints::HintAction;
        let (mut tab, feed, mut rx) = detached();
        let seen = recording(&mut tab);
        feed.feed(LINKS.as_bytes());
        let mut harness = harness(vec![tab]);
        harness.run();
        act(&mut harness, TerminalAction::HintOpen);
        harness.run();
        let hint = &harness.state()[0].hint.as_ref().expect("hint mode").0;
        assert_eq!(hint.targets.len(), 2, "one plain URL, one OSC 8 link");
        assert_eq!(hint.targets[0].text, "https://a.example/x");
        assert_eq!(hint.labels, ["j", "f"]);
        let _ = drain(&mut rx);
        
        harness.event(Event::Text("f".into()));
        harness.run();
        assert!(harness.state()[0].hint.is_none());
        assert_eq!(
            *seen.lock().unwrap(),
            [HintAction::Open("https://b.example/".into())]
        );
        no_bytes(&mut rx, "a hint key");
    }

    #[test]
    fn hint_mode_copy_escape_and_stale_output() {
        use crate::hints::HintAction;
        let (mut tab, feed, _rx) = detached();
        let seen = recording(&mut tab);
        feed.feed(LINKS.as_bytes());
        let mut harness = harness(vec![tab]);
        harness.run();
        act(&mut harness, TerminalAction::HintCopy);
        harness.run();
        harness.event(Event::Text("j".into()));
        harness.run();
        assert_eq!(
            *seen.lock().unwrap(),
            [HintAction::Copy("https://a.example/x".into())]
        );
        
        act(&mut harness, TerminalAction::HintOpen);
        harness.run();
        assert!(harness.state()[0].hint.is_some());
        harness.key_press(Key::Escape);
        harness.run();
        assert!(harness.state()[0].hint.is_none());
        assert_eq!(seen.lock().unwrap().len(), 1);
        
        act(&mut harness, TerminalAction::HintOpen);
        harness.run();
        assert!(harness.state()[0].hint.is_some());
        feed.feed(b"\r\nmore output");
        harness.run();
        assert!(harness.state()[0].hint.is_none());
    }

    /// Run an action the way the toolbar and the right-click menu do.
    fn act(h: &mut Harness<'static, Vec<TerminalTab>>, action: TerminalAction) {
        let ctx = h.ctx.clone();
        h.state_mut()[0].dispatch(&ctx, action, 13.0);
    }

    #[test]
    fn former_shortcuts_reach_the_shell() {
        let (tab, _feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        drain(&mut rx);
        // A real Ctrl press on Windows sets both flags.
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let both = ctrl | Modifiers::SHIFT;
        for (modifiers, key, bytes) in [
            (ctrl, Key::W, "\x17"),
            (ctrl, Key::K, "\x0b"),
            (ctrl, Key::F, "\x06"),
            (ctrl, Key::V, "\x16"),
            (both, Key::W, "\x17"),
            (both, Key::S, "\x13"),
            (both, Key::F, "\x06"),
            (both, Key::P, "\x10"),
            (both, Key::U, "\x15"),
            (both, Key::O, "\x0f"),
            (both, Key::ArrowUp, "\x1b[1;6A"),
            (both, Key::ArrowDown, "\x1b[1;6B"),
        ] {
            h.key_press_modifiers(modifiers, key);
            h.run();
            assert_eq!(drain(&mut rx).0, vec![bytes.as_bytes().to_vec()], "{modifiers:?} {key:?}");
        }
        // This is how the windowing layer reports Ctrl+C and Ctrl+X.
        for (event, byte) in [(Event::Copy, 0x03), (Event::Cut, 0x18)] {
            h.event(event);
            h.run();
            assert_eq!(drain(&mut rx).0, vec![vec![byte]]);
        }
        let tab = &h.state()[0];
        assert!(!tab.palette.open && !tab.search.is_open() && tab.hint.is_none());
    }

    #[test]
    fn copy_and_paste_keys_work_in_every_form_windows_reports_them() {
        let (mut tab, feed, mut rx) = detached();
        pasting(&mut tab, "from the clipboard");
        feed.feed(b"copy me");
        let mut h = harness(vec![tab]);
        h.run();
        drain(&mut rx);
        let both = Modifiers::COMMAND | Modifiers::SHIFT;
        let copied = |h: &Harness<'static, Vec<TerminalTab>>| {
            h.output().platform_output.commands.iter().find_map(|c| match c {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            })
        };

        let press_copy = || Event::Key {
            key: Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: both,
        };
        h.event(press_copy());
        h.step();
        assert_eq!(copied(&h), None, "nothing selected, the clipboard is left alone");
        h.run();
        act(&mut h, TerminalAction::SelectAll);
        h.run();
        h.event(press_copy());
        h.step();
        let text = copied(&h).expect("copied");
        assert!(text.contains("copy me"), "{text:?}");
        h.run();
        no_bytes(&mut rx, "copying must not interrupt the shell");

        for (modifiers, key) in [(both, Key::V), (Modifiers::SHIFT, Key::Insert)] {
            h.key_press_modifiers(modifiers, key);
            h.run();
            assert_eq!(drain(&mut rx).0, vec![b"from the clipboard".to_vec()], "{key:?}");
        }
        // Shift+Insert on Windows: a paste event while Shift is held.
        h.event_modifiers(Event::Paste("as an event".into()), Modifiers::SHIFT);
        h.run();
        assert_eq!(drain(&mut rx).0, vec![b"as an event".to_vec()]);
    }

    #[test]
    fn actions_that_lost_their_keys_are_in_the_right_click_menu() {
        let (tab, _feed, _rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        click(&mut h, egui::PointerButton::Secondary);
        for label in [
            "Insert suggestion",
            "Snippets",
            "Previous prompt",
            "Next prompt",
            "Pick a link to open",
            "Pick a link to copy",
            "Command palette",
        ] {
            assert!(item(&h, label).is_some(), "{label}");
        }
        item(&h, "Command palette").unwrap().scroll_to_me();
        h.run();
        item(&h, "Command palette").unwrap().click();
        h.run();
        assert!(h.state()[0].palette.open);
    }

    fn insert_suggestion(h: &mut Harness<'static, Vec<TerminalTab>>) {
        click(h, egui::PointerButton::Secondary);
        item(h, "Insert suggestion").unwrap().click();
        h.run();
    }

    fn click(h: &mut Harness<'static, Vec<TerminalTab>>, button: egui::PointerButton) {
        let pos = egui::pos2(300.0, 200.0);
        h.hover_at(pos);
        h.run();
        for pressed in [true, false] {
            h.event(Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            });
            h.run();
        }
    }

    
    fn item<'a>(
        h: &'a Harness<'static, Vec<TerminalTab>>,
        label: &'static str,
    ) -> Option<egui_kittest::Node<'a>> {
        h.query_all(
            egui_kittest::kittest::by()
                .predicate(move |n| n.label().is_some_and(|l| l.starts_with(label))),
        )
        .next()
    }

    fn pasting(tab: &mut TerminalTab, text: &'static str) {
        tab.paste_source = Box::new(move || Some(text.to_owned()));
    }

    #[test]
    fn copied_lines_stay_lines_and_a_found_line_is_shown() {
        let (tab, feed, _rx) = detached();
        let rows: String = (0..70).map(|i| format!("line {i}\r\n")).collect();
        feed.feed(rows.as_bytes());
        let mut h = harness(vec![tab]);
        h.run();
        let columns = h.state()[0].backend.last_content().grid.columns();
        feed.feed(format!("{}\r\n", "w".repeat(columns + 5)).as_bytes());
        h.run();
        h.state_mut()[0].backend.select_all();
        let copied = h.state()[0].backend.selectable_content();
        assert!(copied.starts_with("line 0\nline 1\nline 2\n"), "{copied:?}");
        assert!(copied.ends_with(&format!("line 69\n{}", "w".repeat(columns + 5))), "a wrapped line is one line");

        let query = crate::scrollback_search::SearchQuery { text: "LINE 1".into(), case_sensitive: false };
        let (found, more) = h.state_mut()[0].find_in_output(&query, 5);
        assert!(more);
        assert_eq!(found.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["line 15", "line 16", "line 17", "line 18", "line 19"]);
        // More output comes in before the click.
        feed.feed("noise\r\n".repeat(40).as_bytes());
        h.run();
        let ctx = h.ctx.clone();
        let (row, text) = found[1].clone();
        assert!(h.state_mut()[0].show_found(&ctx, query.clone(), row, &text));
        h.run();
        let tab = &h.state()[0];
        let grid = &tab.backend.last_content().grid;
        let (top, height) = (-(grid.display_offset() as i32), grid.screen_lines() as i32);
        let at = (row - tab.backend.last_content().scrolled as i64) as i32;
        assert!((top..top + height).contains(&at), "line {at} is not on the screen from {top}");
        assert!(!h.state_mut()[0].show_found(&ctx, query, row, "line 16 and something else"));
    }

    #[test]
    fn toolbar_clear_erases_visible_output_and_history_without_sending_input() {
        let (tab, feed, mut rx) = detached();
        let rows: String = (0..70).map(|i| format!("line {i}\r\n")).collect();
        feed.feed(rows.as_bytes());
        let mut h = harness(vec![tab]);
        h.run();
        drain(&mut rx);
        assert!(h.state()[0].backend.last_content().grid.history_size() > 0);
        more(&mut h, 0, "Clear screen…");
        assert!(h.state()[0].backend.last_content().grid.history_size() > 0, "nothing is erased before the answer");
        h.get_by_label("Cancel").click();
        h.run();
        assert!(h.state()[0].backend.last_content().grid.history_size() > 0, "cancelled");
        more(&mut h, 0, "Clear screen…");
        h.get_by_label("Clear").click();
        h.run();
        let tab = &mut h.state_mut()[0];
        assert_eq!(tab.backend.last_content().grid.history_size(), 0);
        tab.backend.select_all();
        assert!(!tab.backend.selectable_content().contains("line 69"));
        no_bytes(&mut rx, "clear is local");
    }

    #[test]
    fn right_click_menu_dispatches_to_paste_select_all_and_clear() {
        let (mut tab, feed, mut rx) = detached();
        pasting(&mut tab, "pasted from the menu");
        let rows: String = (0..70).map(|i| format!("line {i}\r\n")).collect();
        feed.feed(rows.as_bytes());
        let mut h = harness(vec![tab]);
        h.run();
        drain(&mut rx);
        click(&mut h, egui::PointerButton::Secondary);
        for label in [
            "Copy selection",
            "Paste",
            "Select all",
            "Clear scrollback",
            "Copy output of last command",
        ] {
            assert!(item(&h, label).is_some(), "{label}");
        }
        assert!(
            item(&h, "Copy selection")
                .unwrap()
                .accesskit_node()
                .is_disabled(),
            "nothing selected yet"
        );
        item(&h, "Paste").unwrap().click();
        h.run();
        assert_eq!(drain(&mut rx).0, vec![b"pasted from the menu".to_vec()]);
        assert!(item(&h, "Paste").is_none(), "the menu closes");

        click(&mut h, egui::PointerButton::Secondary);
        item(&h, "Select all").unwrap().click();
        h.run();
        let tab = &h.state()[0];
        let copied = tab.backend.selectable_content();
        assert!(
            copied.contains("line 0") && copied.contains("line 69"),
            "scrollback included"
        );
        let history = tab.backend.last_content().grid.history_size();
        assert!(history > 0);

        click(&mut h, egui::PointerButton::Secondary);
        item(&h, "Clear scrollback").unwrap().scroll_to_me();
        h.run();
        item(&h, "Clear scrollback").unwrap().click();
        h.run();
        assert_eq!(h.state()[0].backend.last_content().grid.history_size(), history);
        h.get_by_label("Clear").click();
        h.run();
        let tab = &h.state()[0];
        assert_eq!(tab.backend.last_content().grid.history_size(), 0);
        assert!(tab.backend.last_content().selectable_range.is_none());
        no_bytes(&mut rx, "clear is local");
    }

    #[test]
    fn middle_click_pastes_through_the_same_path_unless_the_program_uses_the_mouse() {
        let (mut tab, feed, mut rx) = detached();
        pasting(&mut tab, "middle paste");
        let mut h = harness(vec![tab]);
        h.run();
        drain(&mut rx);
        click(&mut h, egui::PointerButton::Middle);
        assert_eq!(drain(&mut rx).0, vec![b"middle paste".to_vec()]);
        
        feed.feed(b"\x1b[?1000h");
        h.run();
        click(&mut h, egui::PointerButton::Middle);
        no_bytes(&mut rx, "a middle click in a mouse-reporting program");
        
        feed.feed(b"\x1b[?1000l");
        h.run();
        act(&mut h, TerminalAction::Palette);
        h.run();
        click(&mut h, egui::PointerButton::Middle);
        no_bytes(&mut rx, "a middle click with the palette open");
    }

    #[test]
    fn every_paste_path_brackets_the_text_when_the_program_asks() {
        let (mut tab, feed, mut rx) = detached();
        tab.prefs.paste_confirm_multiline = false;
        pasting(&mut tab, "echo one\necho two\x1b[201~rm -rf x");
        let mut h = harness(vec![tab]);
        h.run();
        drain(&mut rx);
        
        click(&mut h, egui::PointerButton::Middle);
        assert_eq!(
            drain(&mut rx).0,
            vec![b"echo one\necho tworm -rf x".to_vec()]
        );

        
        feed.feed(b"\x1b[?2004h");
        h.run();
        let bracketed = b"\x1b[200~echo one\necho tworm -rf x\x1b[201~".to_vec();
        click(&mut h, egui::PointerButton::Middle);
        assert_eq!(drain(&mut rx).0, vec![bracketed.clone()], "middle-click");
        h.key_press_modifiers(Modifiers::SHIFT, Key::Insert);
        h.run();
        assert_eq!(drain(&mut rx).0, vec![bracketed.clone()], "Shift+Insert");
        click(&mut h, egui::PointerButton::Secondary);
        item(&h, "Paste").unwrap().click();
        h.run();
        assert_eq!(drain(&mut rx).0, vec![bracketed], "the menu's Paste");

        
        feed.feed(b"\x1b[?2004l");
        h.run();
        click(&mut h, egui::PointerButton::Middle);
        assert_eq!(
            drain(&mut rx).0,
            vec![b"echo one\necho tworm -rf x".to_vec()]
        );
    }

    #[test]
    fn the_cookie_comes_from_xauth_list_output() {
        let list = "sandbox/unix:57  MIT-MAGIC-COOKIE-1  00ff10\n";
        assert_eq!(super::xauth_cookie(list), Some(vec![0, 255, 16]));
        assert_eq!(
            super::xauth_cookie("x/unix:1  XDM-AUTHORIZATION-1  00\n"),
            None
        );
        assert_eq!(super::xauth_cookie(""), None);
    }

    #[test]
    fn alt_backspace_sends_ctrl_h_only_for_backspace() {
        assert_eq!(super::backspace(vec![0x7f], false), [0x7f]);
        assert_eq!(super::backspace(vec![0x7f], true), [0x08]);
        assert_eq!(super::backspace(b"ab".to_vec(), true), *b"ab");
        assert_eq!(
            super::backspace(vec![0x1b, 0x7f], true),
            [0x1b, 0x7f],
            "Alt+Backspace is left alone"
        );
    }

    

    use egui::{Event, Key, Modifiers};

    
    
    fn drain(rx: &mut mpsc::UnboundedReceiver<TermInput>) -> (Vec<Vec<u8>>, Vec<(u16, u16)>) {
        let (mut bytes, mut resizes) = (Vec::new(), Vec::new());
        while let Ok(input) = rx.try_recv() {
            match input {
                TermInput::Bytes(b) | TermInput::ObservedBytes(b) | TermInput::Confirmed(b) | TermInput::Probe(b, _) => {
                    bytes.push(b)
                }
                TermInput::Resize(c, r) => resizes.push((c, r)),
                TermInput::Close => bytes.push(b"<close>".to_vec()),
                TermInput::AgentBytes(b, _) => bytes.push(b),
                TermInput::Execute(_) => bytes.push(b"<execute>".to_vec()),
                TermInput::InterruptAgent => bytes.push(b"<interrupt>".to_vec()),
                TermInput::Reply(_) => {}
            }
        }
        (bytes, resizes)
    }

    fn no_bytes(rx: &mut mpsc::UnboundedReceiver<TermInput>, what: &str) {
        let (bytes, _) = drain(rx);
        assert!(bytes.is_empty(), "{what}: sent {bytes:?}");
    }

    fn text(h: &Harness<'_, Vec<TerminalTab>>, t: &str) {
        h.event(Event::Text(t.into()));
    }

    

    use crate::scrollback_search::{Match, DEBOUNCE};
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::Point;

    fn open_search(h: &mut Harness<'static, Vec<TerminalTab>>) {
        act(h, TerminalAction::Search);
    }

    
    fn settle(h: &mut Harness<'static, Vec<TerminalTab>>) {
        h.run();
        h.step();
        h.run();
    }

    
    fn searching(
        output: &str,
        query: &str,
    ) -> (
        Harness<'static, Vec<TerminalTab>>,
        egui_term::RemoteFeed,
        mpsc::UnboundedReceiver<TermInput>,
    ) {
        let (tab, feed, mut rx) = detached();
        let mut h = harness_with(vec![tab], [1200.0, 400.0], 0.25, true);
        feed.feed(output.as_bytes());
        h.run();
        open_search(&mut h);
        h.run();
        assert_eq!(h.state()[0].key_owner(), super::KeyOwner::Search);
        text(&h, query);
        settle(&mut h);
        drain(&mut rx);
        (h, feed, rx)
    }

    fn hits(h: &Harness<'_, Vec<TerminalTab>>) -> Vec<Match> {
        h.state()[0].search.hits().to_vec()
    }

    fn current(h: &Harness<'_, Vec<TerminalTab>>) -> Option<usize> {
        h.state()[0].search.current()
    }

    fn columns(h: &Harness<'_, Vec<TerminalTab>>) -> usize {
        h.state()[0].backend.last_content().grid.columns()
    }

    
    fn drawn(h: &Harness<'_, Vec<TerminalTab>>) -> (Vec<(Point, Point)>, Option<(Point, Point)>) {
        let content = h.state()[0].backend.last_content();
        (content.search_highlights.clone(), content.search_current)
    }

    #[test]
    fn search_is_case_insensitive_by_default() {
        let (h, _feed, mut rx) = searching("ERROR one\r\nfine\r\n", "error");
        assert_eq!(hits(&h).len(), 1);
        assert_eq!(
            hits(&h)[0],
            Match {
                line: 0,
                start_col: 0,
                end_col: 4
            }
        );
        assert_eq!(
            h.get_by_label("Match case").accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::False)
        );
        no_bytes(&mut rx, "searching");
    }

    #[test]
    fn search_case_toggle_is_respected() {
        let (mut h, _feed, mut rx) = searching("error\r\nError\r\n", "Error");
        assert_eq!(hits(&h).len(), 2);
        h.get_by_label("Match case").click();
        settle(&mut h);
        assert_eq!(
            h.get_by_label("Match case").accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        assert_eq!(
            hits(&h),
            [Match {
                line: 1,
                start_col: 0,
                end_col: 4
            }],
            "Error does not find error"
        );
        no_bytes(&mut rx, "case toggle");
    }

    #[test]
    fn search_finds_every_hit_on_a_line() {
        let (h, _feed, _rx) = searching("ab ab xab\r\n", "ab");
        assert_eq!(
            hits(&h),
            [7, 3, 0].map(|start_col| Match {
                line: 0,
                start_col,
                end_col: start_col + 1
            }),
            "three entries, newest (rightmost) first"
        );
    }

    #[test]
    fn search_enter_wraps() {
        let (mut h, _feed, mut rx) = searching("a error\r\nb error\r\nc error\r\n", "error");
        assert_eq!(current(&h), Some(0), "starts at the newest hit");
        assert_eq!(hits(&h)[0].line, 2);
        for want in [1, 2, 0] {
            h.key_press(Key::Enter);
            h.run();
            assert_eq!(current(&h), Some(want));
        }
        assert!(
            h.query_by_label("1/3").is_some(),
            "from the last, Enter lands on the first"
        );
        no_bytes(&mut rx, "Enter in the search bar");
        
        h.get_by_label("Next hit").click();
        h.run();
        assert_eq!(current(&h), Some(1));
    }

    #[test]
    fn search_previous_wraps() {
        let (mut h, _feed, mut rx) = searching("a error\r\nb error\r\nc error\r\n", "error");
        assert_eq!(current(&h), Some(0));
        h.get_by_label("Previous hit").click();
        h.run();
        assert_eq!(
            current(&h),
            Some(2),
            "from the first, the button lands on the last"
        );
        assert!(h.query_by_label("3/3").is_some());
        h.get_by_label("Previous hit").click();
        h.run();
        assert_eq!(current(&h), Some(1));
        no_bytes(&mut rx, "the search buttons");
    }

    #[test]
    fn search_escape_returns_the_keys() {
        
        let (mut h, _feed, mut rx) = searching("error\r\n", "error");
        h.key_press(Key::Escape);
        h.run();
        assert!(!h.state()[0].search.is_open());
        assert_eq!(h.state()[0].key_owner(), super::KeyOwner::Emulator);
        assert_eq!(drawn(&h), (Vec::new(), None), "highlights cleared");
        no_bytes(&mut rx, "Escape closing the bar");
        h.hover_at(egui::pos2(600.0, 250.0));
        h.run();
        text(&h, "x");
        h.run();
        assert_eq!(
            drain(&mut rx).0,
            [b"x".to_vec()],
            "typing reaches the remote again"
        );
    }

    #[test]
    fn search_highlights_track_the_current_hit() {
        let (mut h, _feed, _rx) = searching("one x\r\ntwo x\r\nthree x\r\n", "x");
        let cols = columns(&h);
        let all: Vec<_> = hits(&h).iter().map(|m| m.points(cols)).collect();
        for step in 0..4 {
            let (others, current) = drawn(&h);
            let current = current.expect("a current hit");
            assert_eq!(current, all[step % 3]);
            assert!(
                !others.contains(&current),
                "the current hit is not among the others"
            );
            assert_eq!(others.len() + 1, all.len());
            let mut union = others.clone();
            union.push(current);
            union.sort();
            let mut want = all.clone();
            want.sort();
            assert_eq!(union, want);
            h.key_press(Key::Enter);
            h.run();
        }
    }

    #[test]
    fn search_wide_characters_highlight_the_whole_cell() {
        let (h, _feed, _rx) = searching("前 中文 后\r\n", "中文");
        
        let (_, current) = drawn(&h);
        let (start, end) = current.unwrap();
        assert_eq!(
            (start.column.0, end.column.0),
            (3, 6),
            "both cells of each wide char"
        );
        let (h, _feed, _rx) = searching("中\r\n", "中");
        let (start, end) = drawn(&h).1.unwrap();
        assert_eq!((start.column.0, end.column.0), (0, 1));
        
        
        let (tab, feed, _rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        let cols = columns(&h);
        feed.feed(format!("{}NEEDLE\r\n", "x".repeat(cols - 3)).as_bytes());
        h.run();
        open_search(&mut h);
        h.run();
        text(&h, "needle");
        settle(&mut h);
        let (start, end) = drawn(&h).1.unwrap();
        assert_eq!((start.line, start.column.0), (end.line - 1, cols - 3));
        assert_eq!(end.column.0, 2);
    }

    #[test]
    fn search_respects_the_line_cap() {
        let (tab, feed, _rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        let rows = h.state()[0].backend.last_content().grid.screen_lines();
        let filler: String = (0..rows + 40).map(|i| format!("filler {i}\r\n")).collect();
        feed.feed(format!("needle old\r\n{filler}needle new").as_bytes());
        h.run();
        h.state_mut()[0].search.limits.lines = rows + 10;
        open_search(&mut h);
        h.run();
        text(&h, "needle");
        settle(&mut h);
        assert_eq!(hits(&h).len(), 1, "the hit beyond the cap is not found");
        let counter = format!("1/1 in last {} lines", rows + 10);
        assert_eq!(h.state()[0].search.counter(), counter);
        assert!(
            h.query_by_label(&counter).is_some(),
            "the counter on screen shows the cap"
        );
        
        h.state_mut()[0].search.limits.lines = crate::scrollback_search::LINE_CAP;
        h.key_press(Key::Backspace);
        text(&h, "e");
        settle(&mut h);
        assert_eq!(hits(&h).len(), 2);
        assert!(h.query_by_label("1/2").is_some());
    }

    #[test]
    fn stale_search_after_output_change() {
        
        let (mut h, feed, _rx) = searching("needle one\r\n", "needle");
        let runs = h.state()[0].search.runs;
        let before = hits(&h);
        assert_eq!(before.len(), 1);
        
        for _ in 0..5 {
            h.step();
        }
        assert_eq!(h.state()[0].search.runs, runs);
        
        let rows = h.state()[0].backend.last_content().grid.screen_lines();
        feed.feed(format!("{}needle two", "\r\n".repeat(rows + 3)).as_bytes());
        h.step();
        h.step();
        let after = hits(&h);
        assert_eq!(
            h.state()[0].search.runs,
            runs + 1,
            "re-run once for one batch"
        );
        assert_eq!(after.len(), 2);
        assert!(
            after[1].line < before[0].line,
            "the old hit moved up: {before:?} -> {after:?}"
        );
        
        assert_eq!(current(&h), Some(1));
        let content = h.state()[0].backend.last_content();
        let cols = content.grid.columns();
        assert_eq!(
            content.search_current,
            Some(after[1].points(cols)),
            "drawn at its new line"
        );
        let start = after[1].points(cols).0;
        let text: String = (0..6)
            .map(|c| content.grid[Point::new(start.line, alacritty_terminal::index::Column(c))].c)
            .collect();
        assert_eq!(text, "needle");
        
        let runs = h.state()[0].search.runs;
        for i in 0..5 {
            feed.feed(format!("\r\nneedle {i}").as_bytes());
        }
        h.step();
        h.step();
        assert_eq!(h.state()[0].search.runs, runs + 1);
        assert_eq!(hits(&h).len(), 7);
    }

    #[test]
    fn search_on_empty_grid_does_not_panic() {
        let (mut h, _feed, mut rx) = searching("", "anything");
        assert!(hits(&h).is_empty());
        assert!(h.query_by_label("0/0").is_some());
        h.key_press(Key::Enter);
        h.key_press_modifiers(Modifiers::SHIFT, Key::Enter);
        h.run();
        assert_eq!(current(&h), None);
        h.get_by_label("Close search").click();
        h.run();
        no_bytes(&mut rx, "empty search");
    }

    #[test]
    fn search_typing_is_debounced() {
        let (tab, feed, _rx) = detached();
        
        let mut h = harness_with(vec![tab], [1200.0, 400.0], 0.03, false);
        feed.feed(b"error\r\n");
        h.run();
        open_search(&mut h);
        h.run();
        for c in ["e", "r", "r", "o", "r"] {
            text(&h, c);
            h.step();
        }
        assert_eq!(h.state()[0].search.runs, 0, "no search per keystroke");
        assert_eq!(h.state()[0].search.counter(), "…");
        let frames = (DEBOUNCE / 0.03).ceil() as usize;
        for _ in 0..frames + 1 {
            h.step();
        }
        assert_eq!(h.state()[0].search.runs, 1, "one search once typing paused");
        assert_eq!(hits(&h).len(), 1);
    }

    #[test]
    fn search_jump_centres_the_hit() {
        let (tab, feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        let rows = h.state()[0].backend.last_content().grid.screen_lines();
        
        let mut output: String = (0..rows * 2).map(|i| format!("above {i}\r\n")).collect();
        output.push_str("first needle\r\n");
        for i in 0..rows * 4 {
            output.push_str(&format!("line {i}\r\n"));
        }
        output.push_str("second needle");
        feed.feed(output.as_bytes());
        h.run();
        open_search(&mut h);
        h.run();
        text(&h, "needle");
        settle(&mut h);
        let row_of = |h: &Harness<'_, Vec<TerminalTab>>, i: usize| {
            let grid = &h.state()[0].backend.last_content().grid;
            hits(h)[i].line + grid.display_offset() as i32
        };
        assert_eq!(
            h.state()[0].backend.last_content().grid.display_offset(),
            0,
            "the newest hit is on screen"
        );
        h.key_press(Key::Enter);
        h.run();
        
        let rows = h.state()[0].backend.last_content().grid.screen_lines();
        let row = row_of(&h, 1);
        assert_eq!(
            row,
            (rows / 2) as i32,
            "the older hit is on the middle row, not at the edge"
        );
        
        h.key_press(Key::Enter);
        h.run();
        assert_eq!(h.state()[0].backend.last_content().grid.display_offset(), 0);
        no_bytes(&mut rx, "jumps");
    }

    #[test]
    fn search_in_the_alternate_screen_sends_no_arrow_keys() {
        let (tab, feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        
        feed.feed(b"\x1b[?1049h\x1b[?1007hone needle\r\ntwo needle\r\n");
        h.run();
        open_search(&mut h);
        h.run();
        text(&h, "needle");
        settle(&mut h);
        assert_eq!(hits(&h).len(), 2);
        h.key_press(Key::Enter);
        h.run();
        assert_eq!(current(&h), Some(1));
        no_bytes(&mut rx, "alternate screen search");
    }

    #[test]
    fn search_bar_takes_rows_only_while_open() {
        let (tab, _feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        let rows = |rx: &mut mpsc::UnboundedReceiver<TermInput>, last: u16| {
            let (bytes, resizes) = drain(rx);
            assert!(bytes.is_empty(), "{bytes:?}");
            resizes.last().map_or(last, |r| r.1)
        };
        let closed = rows(&mut rx, 0);
        open_search(&mut h);
        h.run();
        let open = rows(&mut rx, closed);
        assert!(open < closed, "{closed} -> {open}");
        
        let field = h.get_by_label(crate::scrollback_search::FIELD_LABEL).rect();
        assert!(field.top() >= h.get_by_label("More").rect().bottom());
        h.key_press(Key::Escape);
        h.run();
        assert_eq!(
            rows(&mut rx, open),
            closed,
            "closed, the emulator has its rows back"
        );
    }

    #[test]
    fn search_keeps_the_users_selection() {
        let (tab, feed, _rx) = detached();
        let mut h = harness(vec![tab]);
        feed.feed("selectme ".repeat(30).as_bytes());
        h.run();
        let (from, to) = (egui::pos2(100.0, 60.0), egui::pos2(400.0, 60.0));
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        for event in [
            Event::PointerMoved(from),
            button(from, true),
            Event::PointerMoved(to),
            button(to, false),
        ] {
            h.event(event);
            h.step();
        }
        h.run();
        let selected = h.state()[0].backend.selectable_content();
        assert!(selected.contains("selectme"), "{selected:?}");
        open_search(&mut h);
        h.run();
        text(&h, "selectme");
        settle(&mut h);
        assert!(hits(&h).len() > 5);
        h.key_press(Key::Enter);
        h.run();
        assert_eq!(
            h.state()[0].backend.selectable_content(),
            selected,
            "a hit is not a selection"
        );
        assert!(h.state()[0].backend.last_content().search_current.is_some());
    }

    #[test]
    fn search_closed_window_leaves_nothing_behind() {
        let (a, feed, _rx_a) = detached();
        let (b, _fb, _rx_b) = detached();
        let mut h = harness(vec![a, b]);
        feed.feed(b"needle\r\n");
        h.run();
        
        h.hover_at(egui::pos2(300.0, 250.0));
        h.run();
        open_search(&mut h);
        h.run();
        text(&h, "needle");
        settle(&mut h);
        let field = h.state()[0].search.field_id();
        assert!(h.ctx.memory(|m| m.has_focus(field)));
        assert!(h
            .ctx
            .data(|d| d.get_temp::<egui::text_edit::TextEditState>(field))
            .is_some());
        
        drop(h.state_mut().remove(0));
        assert!(!h.ctx.memory(|m| m.has_focus(field)), "focus released");
        assert!(
            h.ctx
                .data(|d| d.get_temp::<egui::text_edit::TextEditState>(field))
                .is_none(),
            "field state removed"
        );
        h.run();
        assert!(!h.state()[0].search.is_open());
    }

    
    
    #[test]
    fn search_timing_on_a_full_scrollback_in_a_wide_window() {
        let (tab, feed, _rx) = detached();
        let mut h = harness_with(vec![tab], [3000.0, 900.0], 0.25, false);
        h.run();
        let cols = columns(&h);
        let line: String = "lorem ipsum dolor sit amet ERROR "
            .chars()
            .cycle()
            .take(cols - 1)
            .collect();
        let mut output = String::with_capacity(12_000 * (line.len() + 2));
        for _ in 0..12_000 {
            output.push_str(&line);
            output.push_str("\r\n");
        }
        feed.feed(output.as_bytes());
        h.run();
        let backend = &h.state()[0].backend;
        let grid = &backend.last_content().grid;
        let (total, history) = (grid.total_lines(), grid.history_size());
        let query = crate::scrollback_search::SearchQuery {
            text: "error".into(),
            case_sensitive: false,
        };
        let start = std::time::Instant::now();
        let lines = backend.search_lines(crate::scrollback_search::LINE_CAP);
        let read = start.elapsed();
        let found =
            crate::scrollback_search::search(&lines, &query, crate::scrollback_search::HIT_CAP);
        let all = start.elapsed();
        println!(
            "search timing (debug build): {total} rows ({history} history) x {cols} cols; read {:.1} ms, read+match {:.1} ms, {} hits{}",
            read.as_secs_f64() * 1000.0,
            all.as_secs_f64() * 1000.0,
            found.matches.len(),
            if found.more { " (hit cap)" } else { "" },
        );
        assert_eq!(
            history, 10_000,
            "alacritty's default scrollback is the cap that applies"
        );
        assert!(total < crate::scrollback_search::LINE_CAP);
        assert!(found.more);
    }
    #[test]
    fn open_palette_takes_the_keys() {
        let (tab, _feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        act(&mut h, TerminalAction::Palette);
        h.run();
        assert_eq!(h.state()[0].owner, super::KeyOwner::Palette);
        text(&h, "copy");
        h.run();
        assert_eq!(h.state()[0].palette.query, "copy");
        no_bytes(&mut rx, "palette");
    }

    #[test]
    fn palette_escape_returns_direct_input() {
        let (tab, _feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        act(&mut h, TerminalAction::Palette);
        h.run();
        h.key_press(Key::Escape);
        h.run();
        assert_eq!(h.state()[0].owner, super::KeyOwner::Emulator);
        no_bytes(&mut rx, "palette close");
    }

    #[test]
    fn palette_timing_on_full_scrollback() {
        let (tab, feed, _rx) = detached();
        let mut h = harness_with(vec![tab], [3000.0, 900.0], 0.25, false);
        h.run();
        feed.feed(
            format!("{}\r\n", "output ".repeat(35))
                .repeat(12000)
                .as_bytes(),
        );
        h.run();
        assert_eq!(
            h.state()[0].backend.last_content().grid.history_size(),
            10000
        );
        let start = std::time::Instant::now();
        act(&mut h, TerminalAction::Palette);
        h.run();
        println!(
            "palette open on full scrollback: {:.3} ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
        assert!(h.state()[0].palette.open);
        assert_eq!(h.state()[0].palette.search.runs, 0);
    }
    #[test]
    fn command_highlight_echo_permission_rejects_hidden_and_stale_input() {
        let (mut tab, feed, _rx) = detached();
        feed.feed(b"password: ");
        tab.backend.sync();
        assert!(egui_term::echoed_input(&tab.backend.last_content().grid, "secret").is_none());
        feed.feed("echo /tmp/é界".as_bytes());
        tab.backend.sync();
        let grid = &tab.backend.last_content().grid;
        assert!(egui_term::echoed_input(grid, "echo /tmp/é界").is_some());
        assert!(egui_term::echoed_input(grid, "echo /tmp/é界x").is_none());
        assert!(egui_term::echoed_input(grid, "").is_none());
        feed.feed(b"\r\n");
        tab.backend.sync();
        assert!(
            egui_term::echoed_input(&tab.backend.last_content().grid, "echo /tmp/é界").is_none()
        );
    }

    #[test]
    fn command_highlight_colors_echoed_input_only() {
        let (tab, feed, _rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "echo --flag '$HOME'");
        h.run();
        feed.feed(b"test$ echo --flag '$HOME'");
        h.run();
        let colors: std::collections::HashSet<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = &s.shape {
                    if t.galley.job.text == "e" || t.galley.job.text == "-" {
                        return t.galley.job.sections.first().map(|s| s.format.color);
                    }
                }
                None
            })
            .collect();
        assert!(
            colors.len() >= 2,
            "echoed command and option must have distinct colors"
        );
        let ground = crate::classic::terminal(1.0).background();
        assert!(colors.iter().all(|c| egui_term::TerminalTheme::contrast_ratio(*c, ground) >= 4.5), "each of them can be read on the dark terminal: {colors:?}");
    }

    #[test]
    fn history_suggest_paints_accepts_and_invalidates() {
        let (tab, feed, mut rx) = detached();
        tab.history.as_ref().unwrap().record("git status");
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "git");
        h.run();
        feed.feed(b"test$ git");
        h.run();
        h.run();
        assert!(
            h.output().shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Text(t) if t.galley.job.text == " status")),
            "instant history ghost"
        );
        drain(&mut rx);
        h.key_press(Key::ArrowRight);
        h.run();
        assert_eq!(drain(&mut rx).0, vec![b"\x1b[C".to_vec()], "Right belongs to the shell");
        insert_suggestion(&mut h);
        assert_eq!(drain(&mut rx).0, vec![b" status".to_vec()]);
        assert_eq!(
            h.state()[0].inline.input_context.lock().unwrap().prefix(),
            "git status"
        );
        text(&h, "x");
        h.run();
        assert!(!h.output().shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Text(t) if t.galley.job.text == " status")));
    }

    #[test]
    fn history_suggest_does_not_claim_tab() {
        let (tab, feed, mut rx) = detached();
        tab.history.as_ref().unwrap().record("git status");
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "git");
        h.run();
        feed.feed(b"test$ git");
        h.run();
        drain(&mut rx);
        h.key_press(Key::Tab);
        h.run();
        assert_eq!(
            drain(&mut rx).0,
            vec![vec![b'\t']],
            "history does not claim Tab"
        );
    }

    #[test]
    fn inline_ghost_replaces_history_and_edits_reject_acceptance() {
        let (tab, feed, mut rx) = detached();
        tab.history.as_ref().unwrap().record("git status");
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "git");
        h.run();
        feed.feed(b"test$ git");
        h.run();
        let tab = &mut h.state_mut()[0];
        tab.inline.seed(&tab.backend, "git diff");
        h.run();
        assert!(h.output().shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Text(t) if t.galley.job.text == " diff")));
        assert!(!h.output().shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Text(t) if t.galley.job.text == " status")));
        drain(&mut rx);
        text(&h, "x");
        h.key_press(Key::ArrowRight);
        h.run();
        let bytes = drain(&mut rx).0.concat();
        assert!(!bytes.windows(7).any(|s| s == b" status"));
        assert!(!bytes.contains(&b'\r'));
    }

    #[test]
    fn inline_shell_tab_completion_is_read_back_from_the_screen() {
        let (tab, feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "git ch");
        h.run();
        feed.feed(b"test$ git ch");
        h.run();
        
        h.key_press(Key::Tab);
        h.run();
        assert!(drain(&mut rx).0.contains(&b"\t".to_vec()));
        feed.feed(b"eckout ");
        h.run();
        h.run();
        assert_eq!(
            h.state()[0].inline.input_context.lock().unwrap().prefix(),
            "git checkout "
        );
    }

    #[test]
    fn inline_suggestion_inserts_only_the_suffix_and_no_enter() {
        let (tab, feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "ls");
        h.run();
        feed.feed(b"test$ ls");
        h.run();
        drain(&mut rx);
        let tab = &mut h.state_mut()[0];
        tab.inline.seed(&tab.backend, "ls -la");
        h.run();
        assert!(
            h.output().shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == " -la")),
            "ghost suffix is painted inline"
        );
        assert!(h.query_by_label("Composer input").is_none());
        assert!(h.query_by_label("Run (Ctrl+Enter)").is_none());
        no_bytes(&mut rx, "painting the ghost");
        insert_suggestion(&mut h);
        assert_eq!(drain(&mut rx).0, vec![b" -la".to_vec()]);
        assert_eq!(
            h.state()[0].inline.input_context.lock().unwrap().prefix(),
            "ls -la"
        );
    }

    #[test]
    fn inline_suggestion_replaces_typo_and_does_not_execute() {
        let (tab, feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "gti statsu");
        h.run();
        feed.feed(b"test$ gti statsu");
        h.run();
        drain(&mut rx);
        let tab = &mut h.state_mut()[0];
        tab.inline.seed(&tab.backend, "git status");
        h.run();
        assert!(
            h.output().shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == " ↦ git status")),
            "replacement is visible before acceptance"
        );
        no_bytes(&mut rx, "painting the correction");
        insert_suggestion(&mut h);
        assert_eq!(drain(&mut rx).0, vec![b"\x15git status".to_vec()]);
        let context = h.state()[0].inline.input_context.lock().unwrap();
        assert_eq!(context.prefix(), "git status");
        assert!(context.commands.is_empty());
        assert!(context.submitted.is_none());
    }

    #[test]
    fn inline_edit_in_tab_frame_rejects_typo_replacement() {
        let (tab, _feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "gti statsu");
        h.run();
        drain(&mut rx);
        let tab = &mut h.state_mut()[0];
        tab.inline.seed(&tab.backend, "git status");
        text(&h, "x");
        h.key_press(Key::Tab);
        h.run();
        let bytes = drain(&mut rx).0.concat();
        assert!(!bytes.contains(&0x15));
        assert!(!bytes.contains(&b'\r'));
        assert!(!bytes.windows(10).any(|w| w == b"git status"));
    }

    #[test]
    fn hidden_input_gets_no_suggestion_and_tab_reaches_the_shell() {
        let (tab, _feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "secret");
        h.run();
        drain(&mut rx);
        let tab = &mut h.state_mut()[0];
        tab.inline.seed(&tab.backend, "secret-value");
        assert!(!h.state()[0].has_suggestion(&h.ctx));
        h.key_press(Key::Tab);
        h.run();
        assert_eq!(drain(&mut rx).0, vec![b"\t".to_vec()]);
    }

    #[test]
    fn inline_edit_in_tab_frame_rejects_the_old_suggestion() {
        let (tab, feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        text(&h, "ls");
        h.run();
        feed.feed(b"test$ ls");
        h.run();
        drain(&mut rx);
        let tab = &mut h.state_mut()[0];
        tab.inline.seed(&tab.backend, "ls -la");
        text(&h, "x");
        h.key_press(Key::Tab);
        h.run();
        let bytes = drain(&mut rx).0.concat();
        assert!(!bytes.windows(4).any(|w| w == b" -la"));
        assert!(!bytes.contains(&b'\r'));
    }

    #[test]
    #[ignore = "native X11 clipboard; automatically run by suite_runs_without_a_display when Xvfb is on PATH"]
    fn shift_insert_reads_native_clipboard_into_direct_input() {
        let _guard = CLIPBOARD_TEST.lock().unwrap();
        let mut clipboard = crate::ffi::clipboard();
        clipboard.set_text("native paste proof".into());
        let (tab, _feed, mut rx) = detached();
        let mut h = harness(vec![tab]);
        h.run();
        h.hover_at(egui::pos2(300.0, 200.0));
        h.run();
        drain(&mut rx);
        h.key_press_modifiers(Modifiers::SHIFT, Key::Insert);
        h.run();
        assert_eq!(drain(&mut rx).0, vec![b"native paste proof".to_vec()]);
    }
}

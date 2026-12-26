//! The PowerShell of a Windows computer, over WinRM, for a terminal tab.

use crate::i18n::tr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use tokio::sync::mpsc;
use winrm_client::{Input, Output, Problem, Settings};
use zeroize::Zeroizing;

use crate::buttons::Button;
use crate::core::Core;
use crate::link::{Link, LinkEnd, LinkEvent, LinkInput, LinkSource, Opener, Page};

/// Where to connect, as the profile says.
#[derive(Clone, PartialEq, Eq)]
pub struct WinrmTarget {
    pub profile: String,
    pub host: String,
    pub port: u16,
    pub https: bool,
    pub certificate: String,
    pub user: String,
    pub password: Zeroizing<String>,
}

impl std::fmt::Debug for WinrmTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "WinrmTarget({} at {}:{})", self.profile, self.host, self.port) }
}

#[derive(Default)]
struct State { connected: bool, problem: Option<Problem>, progress: Option<String> }

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> { mutex.lock().unwrap_or_else(PoisonError::into_inner) }

/// PowerShell does not wait for the window, so this end takes everything at once.
struct Screen { events: mpsc::UnboundedSender<LinkEvent>, state: Arc<Mutex<State>>, ctx: egui::Context }

impl Output for Screen {
    fn write(&self, text: &str) { let _ = self.events.send(LinkEvent::Output(text.as_bytes().to_vec())); }
    fn progress(&self, text: Option<String>) { lock(&self.state).progress = text; self.ctx.request_repaint(); }
}

/// Serve one connection. `session` logs in, calls the last argument, and stays until it ends.
async fn serve<S>(end: LinkEnd, state: Arc<Mutex<State>>, ctx: egui::Context, session: impl FnOnce(Arc<dyn Output>, winrm_client::Keyboard, Box<dyn FnOnce() + Send>) -> S)
where S: std::future::Future<Output = Result<(), Problem>> {
    let LinkEnd { mut input, output } = end;
    let (events, mut waiting) = mpsc::unbounded_channel();
    let forward = tokio::spawn(async move { while let Some(event) = waiting.recv().await { if output.send(event).await.is_err() { break; } } });
    let (keys, keyboard) = mpsc::unbounded_channel();
    let screen = Arc::new(Screen { events: events.clone(), state: state.clone(), ctx });
    let (told, now) = (events.clone(), state.clone());
    let ready = Box::new(move || { lock(&now).connected = true; let _ = told.send(LinkEvent::Connected); });
    let ended = {
        let mut session = std::pin::pin!(session(screen, keyboard, ready));
        let mut open = true;
        loop {
            tokio::select! {
                ended = &mut session => break ended,
                item = input.recv(), if open => match item {
                    Some(LinkInput::Typed(bytes)) => { let _ = keys.send(Input::Keys(bytes)); }
                    // What the terminal itself answers is not typed.
                    Some(LinkInput::Reply(_)) => {}
                    Some(LinkInput::Resize(cols, rows)) => { let _ = keys.send(Input::Resize(cols, rows)); }
                    Some(LinkInput::Close) | None => {
                        // While the server is asked, there is nothing to say goodbye to.
                        if !lock(&state).connected { break Ok(()); }
                        let _ = keys.send(Input::Close);
                        open = false;
                    }
                },
            }
        }
    };
    let why = match &ended { Ok(()) => "disconnected".to_owned(), Err(problem) => problem.to_string() };
    { let mut state = lock(&state); state.problem = ended.err(); state.progress = None; }
    let _ = events.send(LinkEvent::Ended(why));
    drop(events);
    let _ = forward.await;
}

pub struct Winrm { core: Weak<Core>, target: WinrmTarget, state: Arc<Mutex<State>>, claim_focus: bool }

impl Winrm {
    pub fn new(core: &Arc<Core>, target: WinrmTarget) -> Self { Self { core: Arc::downgrade(core), target, state: Arc::default(), claim_focus: true } }

    /// What the person decided here is also for the next time.
    fn remember(&self, change: impl FnOnce(&mut vault_core::WinrmPreferences)) {
        let Some(core) = self.core.upgrade() else { return };
        let saved = core.get_profile_preferences(&self.target.profile).and_then(|(revision, mut preferences)| {
            change(&mut preferences.winrm);
            core.save_profile_preferences(&self.target.profile, revision, &preferences)
        });
        match saved {
            Ok(_) => core.notify(crate::core::UiEvent::WinrmSaved { profile: self.target.profile.clone() }),
            Err(error) => core.error(format!("{}: could not be saved: {error}", self.target.profile)),
        }
    }

    fn login(&mut self, ui: &mut egui::Ui, about: &str) -> Page {
        ui.add_space(12.0);
        ui.label(about);
        ui.add_space(8.0);
        let mut enter = false;
        egui::Grid::new("winrm-login").num_columns(2).show(ui, |ui| {
            let id = ui.label(tr("User")).id;
            let user = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut self.target.user).hint_text(tr("anna or OFFICE\\anna")).desired_width(220.0)), "winrm_view.login.user").labelled_by(id);
            ui.end_row();
            let id = ui.label(tr("Password")).id;
            let password = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut *self.target.password).password(true).desired_width(220.0)), "winrm.password").labelled_by(id);
            ui.end_row();
            if std::mem::take(&mut self.claim_focus) { if self.target.user.is_empty() { user.request_focus(); } else { password.request_focus(); } }
            enter = [user, password].iter().any(egui::Response::lost_focus) && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        ui.add_space(8.0);
        let ready = self.ready();
        let clicked = crate::automation::named(ui.add_enabled(ready, Button::new(crate::icons::SIGN_IN, tr("Connect")).selected(true)), "winrm_view.login.connect").clicked();
        ui.weak(tr("To keep them, enter them on the Login page."));
        if ready && (clicked || enter) { Page::Connect } else { Page::Instead }
    }

    fn problem(&mut self, ui: &mut egui::Ui, problem: &Problem) -> Page {
        let t = crate::theme::Tokens::get(ui.ctx());
        ui.add_space(12.0);
        if let Problem::Login(_) = problem {
            crate::automation::problem(&ui.colored_label(t.danger, tr("The server did not accept this user and password.")));
            return self.login(ui, tr("The user needs the right to use WinRM: an administrator, or a member of Remote Management Users."));
        }
        crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(problem.to_string())));
        ui.add_space(8.0);
        match problem {
            Problem::Certificate { sha256, .. } => {
                ui.label(tr("Windows often makes such a certificate itself. Compare this fingerprint (SHA-256) with the one on the server:"));
                let pairs: Vec<_> = (0..sha256.len()).step_by(2).filter_map(|at| sha256.get(at..at + 2)).collect();
                ui.add(egui::Label::new(egui::RichText::new(pairs.join(":")).monospace()).wrap());
                ui.label(tr("Your password has not been sent."));
                ui.add_space(8.0);
                if crate::automation::named(ui.add(Button::new(crate::icons::SHIELD, tr("Trust this certificate"))), "winrm_view.problem.trust_this_certificate").clicked() {
                    self.target.certificate = sha256.clone();
                    self.remember(|winrm| winrm.certificate = sha256.clone());
                    return Page::Connect;
                }
            }
            Problem::Unreachable(_) if self.target.https => {
                ui.label(tr("Windows offers WinRM without a certificate first, on port 5985. The commands are encrypted there too, but nothing proves that it is really your server. Use it in a network you trust."));
                ui.add_space(8.0);
                if crate::automation::named(ui.add(Button::new(crate::icons::PLUG, tr("Use port 5985"))), "winrm_view.problem.use_port_5985").clicked() {
                    (self.target.https, self.target.port) = (false, 5985);
                    self.remember(|winrm| {
                        winrm.https = false;
                        winrm.computer = without_port(&winrm.computer);
                    });
                    return Page::Connect;
                }
            }
            Problem::Unreachable(_) => { ui.label(tr("On the server, run Enable-PSRemoting as administrator, and check that its firewall lets this port through.")); }
            _ => {}
        }
        Page::Instead
    }
}

impl LinkSource for Winrm {
    fn label(&self) -> &'static str { "PowerShell" }
    fn address(&self) -> String { format!("{}:{}", self.target.host, self.target.port) }
    fn ready(&self) -> bool { !self.target.user.trim().is_empty() && !self.target.password.is_empty() }
    fn another(&self) -> Box<dyn LinkSource> { Box::new(Self { core: self.core.clone(), target: self.target.clone(), state: Arc::default(), claim_focus: true }) }
    fn note(&self) -> Option<String> { lock(&self.state).progress.clone().or_else(|| (!self.target.https).then(|| tr("without a certificate").into())) }

    fn page(&mut self, ui: &mut egui::Ui, closed: bool) -> Page {
        let (connected, problem) = { let state = lock(&self.state); (state.connected, state.problem.clone()) };
        // What has been on the screen stays there; the header says why it ended.
        if !closed || connected { return Page::Terminal; }
        match problem {
            Some(problem) => self.problem(ui, &problem),
            None if self.ready() => Page::Terminal,
            None => self.login(ui, tr("Enter the user of this computer.")),
        }
    }

    fn open(&mut self, ctx: &egui::Context) -> Opener {
        self.state = Arc::default();
        self.claim_focus = true;
        let (state, ctx, t) = (self.state.clone(), ctx.clone(), &self.target);
        let settings = Settings { host: t.host.clone(), port: t.port, https: t.https, certificate: Some(t.certificate.clone()), user: t.user.clone(), password: t.password.clone() };
        Box::new(move |size| {
            let (link, end) = Link::new();
            tokio::spawn(serve(end, state, ctx, move |output, mut keyboard, ready| async move { winrm_client::session(settings, size, output, &mut keyboard, ready).await }));
            link
        })
    }
}

/// The address without a port of its own.
fn without_port(computer: &str) -> String {
    let computer = computer.trim();
    if computer.starts_with('[') { return computer.split_inclusive(']').next().unwrap_or(computer).to_owned(); }
    match computer.split_once(':') { Some((host, port)) if !port.contains(':') => host.to_owned(), _ => computer.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{LinkSettings, TerminalTab};
    use egui_kittest::kittest::Queryable;

    type Harness = egui_kittest::Harness<'static, TerminalTab>;

    fn target() -> WinrmTarget {
        WinrmTarget { profile: "win".into(), host: "winrm.invalid".into(), port: 5986, https: true, certificate: String::new(), user: String::new(), password: Zeroizing::default() }
    }

    fn tab(source: impl FnOnce(&Arc<Core>) -> Box<dyn LinkSource>) -> (tempfile::TempDir, tokio::runtime::Runtime, Arc<Core>, Harness) {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let core = Core::new(crate::paths::Paths::under(dir.path()), rt.handle().clone(), tx).unwrap();
        let settings = LinkSettings { profile: "win".into(), term_size: (100, 30), preferences: Default::default(), snippets: Vec::new() };
        let broadcast = Arc::new(crate::terminal::BroadcastInput::new(&core));
        let mut tab = TerminalTab::open_link(rt.handle(), egui::Context::default(), source(&core), settings, Box::new(|_| {}), broadcast, None).unwrap();
        tab.register(&core);
        let font = egui::FontId::monospace(13.0);
        (dir, rt, core, egui_kittest::Harness::builder().with_size([900.0, 500.0]).with_context_setup(crate::theme::install_fonts).build_ui_state(move |ui, tab: &mut TerminalTab| tab.ui(ui, &font), tab))
    }

    #[test]
    fn the_tab_asks_for_a_login_and_shows_a_certificate_to_compare() {
        let state: Arc<Mutex<State>> = Arc::default();
        let shared = state.clone();
        let (_dir, _rt, _core, mut h) = tab(move |core| { let mut source = Winrm::new(core, target()); source.state = shared; Box::new(source) });
        for _ in 0..200 { h.step(); if h.query_by_label("Password").is_some() { break; } std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert!(h.query_by_label("Enter the user of this computer.").is_some());
        let sha256 = "ab".repeat(32);
        lock(&state).problem = Some(Problem::Certificate { sha256, reason: "nobody signed it".into() });
        h.run_steps(3);
        assert!(h.query_by_label(&["ab"; 32].join(":")).is_some());
        h.get_by_label("Trust this certificate").click();
        h.run_steps(2);
        assert!(h.state_mut().take_reconnect_request());
        // Another user can be tried at once.
        lock(&state).problem = Some(Problem::Login("no".into()));
        h.run_steps(3);
        assert!(h.query_by_label("Password").is_some() && h.query_by_label("Connect").is_some());
    }

    /// The PowerShell of this computer speaks the same protocol on its standard input.
    #[cfg(windows)]
    #[derive(Default)]
    struct Here(Arc<Mutex<State>>);

    #[cfg(windows)]
    impl LinkSource for Here {
        fn label(&self) -> &'static str { "PowerShell" }
        fn address(&self) -> String { "here".into() }
        fn another(&self) -> Box<dyn LinkSource> { Box::<Self>::default() }
        fn open(&mut self, ctx: &egui::Context) -> Opener {
            let (state, ctx) = (self.0.clone(), ctx.clone());
            Box::new(move |size| {
                let (link, end) = Link::new();
                tokio::spawn(serve(end, state, ctx, move |output, mut keyboard, ready| async move {
                    let mut process = tokio::process::Command::new("powershell.exe").args(["-Version", "5.1", "-s", "-NoLogo", "-NoProfile"])
                        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap();
                    let (console, builder) = winrm_client::prepare(size, output);
                    let pool = builder.open(psrp_rs::stdio::transport(process.stdout.take().unwrap(), process.stdin.take().unwrap())).await.unwrap();
                    ready();
                    winrm_client::run(pool, console, &mut keyboard).await
                }));
                link
            })
        }
    }

    #[cfg(windows)]
    #[test]
    fn powershell_has_the_terminal_of_ssh_and_a_password_is_not_remembered() {
        let (_dir, _rt, core, mut h) = tab(|_| Box::<Here>::default());
        let until = |h: &mut Harness, text: &str| {
            for _ in 0..1500 {
                h.step();
                if h.state().screen_text().contains(text) { return; }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("no {text:?} in {}", h.state().screen_text());
        };
        let line = |h: &mut Harness, text: &str| { h.event(egui::Event::Text(text.into())); h.key_press(egui::Key::Enter); };
        until(&mut h, "PS ");
        h.run_steps(3);
        line(&mut h, "'при' + 'вет'; 6 * 7");
        until(&mut h, "привет\n42");
        // Backspace, and the line of before.
        h.event(egui::Event::Text("7 * 8x".into()));
        h.key_press(egui::Key::Backspace);
        h.key_press(egui::Key::Enter);
        until(&mut h, "\n56");
        line(&mut h, "$s = Read-Host -AsSecureString 'Word'; $s.Length");
        until(&mut h, "Word:");
        line(&mut h, "horse-staple");
        until(&mut h, "\n12");
        line(&mut h, "'after'");
        until(&mut h, "\nafter");
        h.run_steps(5);
        assert!(!h.state().screen_text().contains("horse"));
        let entries = core.link_history("win", "PowerShell", "here").with_entries(|all| all.map(str::to_owned).collect::<Vec<_>>());
        assert!(entries.iter().any(|e| e == "'after'") && entries.iter().any(|e| e.contains("при")), "{entries:?}");
        assert!(!entries.iter().any(|e| e.contains("horse")), "{entries:?}");
        // Agents do not see it, and what belongs to SSH is not offered.
        assert!(core.terminal_infos().is_empty());
        h.get_by_label("More").click();
        h.run_steps(3);
        assert!(h.query_by_label("Broadcast input").is_some() && h.query_by_label("Use for agent").is_none());
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        h.get_by_label("Search").click();
        h.run_steps(3);
        h.event(egui::Event::Text("привет".into()));
        h.run_steps(30);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        line(&mut h, "exit");
        for _ in 0..500 { h.step(); if h.state().ended().is_some() { break; } std::thread::sleep(std::time::Duration::from_millis(20)); }
        h.run_steps(2);
        assert_eq!(h.state().ended().as_deref(), Some("disconnected"));
        assert!(h.query_by_label("Reconnect").is_some() && h.state().screen_text().contains("привет"));
    }

    #[test]
    fn only_the_port_goes_from_an_address() {
        for (from, to) in [("win.home:5986", "win.home"), ("win.home", "win.home"), ("", ""), ("[fd00::7]:5986", "[fd00::7]"), ("fd00::7", "fd00::7")] { assert_eq!(without_port(from), to); }
    }
}

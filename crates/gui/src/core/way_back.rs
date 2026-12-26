//! A way back for changes that can lock the person out of a server.
//!
//! Before a command that changes the firewall, the network or SSH, Shibboleet saves these
//! settings on the server and starts a small program there. That program puts everything
//! back when the time is over, also when nobody can reach the server any more. Only the
//! person's word that a new connection works makes the changes stay.

use oxideterm_parts::shell::{encoded_posix_shell_command, shell_quote};
use ssh_transport::Credentials;
use zeroize::Zeroizing;

use std::sync::Weak;

use super::*;

const OPEN: &str = include_str!("way_back_open.sh");
const WATCH: &str = include_str!("way_back_watch.sh");
const MARK: &str = "BROSSH_SCRIPT";
/// How long one attempt to reach the server may take.
const PATIENCE: Duration = Duration::from_secs(10);
/// After so long without an answer the word of the check before is out of date.
const STALE: Duration = Duration::from_secs(3);
/// What `more` adds in the program on the server.
const MORE: Duration = Duration::from_secs(300);
/// How long the server may need to put everything back.
const RESTORING: Duration = Duration::from_secs(120);
/// How often a new connection is tried while it works, and after it did not. Programs
/// such as ufw and fail2ban shut out who connects too often.
const NEW: Duration = Duration::from_secs(15);
const NEW_AFTER_FAILURE: Duration = Duration::from_secs(10);

/// Whether a new connection to the server works, next to the one that is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// Not known yet.
    Running,
    Works,
    /// The server answers, but signing in takes the person.
    NeedsPerson,
    Fails(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// The server puts everything back at the deadline.
    Open,
    Restoring,
    /// What the server did, in words.
    Restored(Vec<String>),
    /// Nobody knows what the server did.
    Lost(String),
}

#[derive(Debug, Clone)]
pub struct View {
    pub phase: Phase,
    pub check: Check,
    pub left: Duration,
    /// A click is being carried out.
    pub busy: bool,
    /// The last click did not work.
    pub problem: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Root rights need a password; the text says what went wrong with the last one.
    Password(Option<String>),
    Other(String),
}

struct State {
    phase: Phase,
    check: Check,
    deadline: Instant,
    busy: bool,
    problem: Option<String>,
    /// When a new connection was tried last, and how often in a row it needed the person.
    tried: Option<Instant>,
    refused: u32,
}

impl State {
    /// How long to wait before the next new connection.
    fn until_new(&self, old_answers: bool) -> Duration {
        let Some(tried) = self.tried else { return Duration::ZERO };
        let pause = match self.check {
            // Repeated refusals could get this computer banned.
            _ if self.refused > 0 => Duration::from_secs(60 * u64::from(self.refused.min(5))),
            Check::Works if old_answers => NEW,
            _ => NEW_AFTER_FAILURE,
        };
        pause.saturating_sub(tried.elapsed())
    }
}

pub struct WayBack {
    folder: String,
    options: ConnectOptions,
    creds: Option<Credentials>,
    state: Mutex<State>,
    look: tokio::sync::Notify,
}

#[derive(Default)]
pub(super) struct WayBacks {
    /// By the name of the server: a new connection to it finds the same one.
    open: HashMap<String, Arc<WayBack>>,
    /// Connections where the person does not want to be asked.
    declined: std::collections::HashSet<u64>,
    /// Stands before every path on the server in tests.
    #[cfg(test)]
    pub(super) root: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Over {
    /// Only what works over a new connection counts.
    New,
    NewFirst,
    /// The old one, and a new one only if that is silent.
    Any,
    Old,
}

fn text(script: &str) -> String { script.replace("\r\n", "\n") }

fn open_script(root: &str, id: &str, time: Duration) -> String {
    text(OPEN).replace("@WATCH@", text(WATCH).trim_end()).replace("@ROOT@", root).replace("@ID@", id).replace("@SECONDS@", &time.as_secs().to_string())
        // How long the answer can be read afterwards; a test does not wait for it.
        .replace("@STAY@", if root.is_empty() { "600" } else { "4" })
}

/// Reads a script from stdin and runs it as root: directly, or with sudo, whose password
/// comes first. The script stays out of the command, which sudo writes into its log.
fn as_root(password: bool) -> String {
    let places = ssh_transport::sftp::sudo_paths().iter().map(|path| shell_quote(path)).collect::<Vec<_>>().join(" ");
    // Whatever stands before the mark, such as a password nobody asked for, is skipped.
    let run = format!("/bin/sh -c {}", shell_quote(&format!("while IFS= read -r l; do [ \"$l\" = {MARK} ] && break; done; eval \"$(cat)\"")));
    // sudo reads on after a wrong password and would take the next lines for more tries,
    // so the password is tried alone first.
    let ask = if password { format!(r#"IFS= read -r w
if printf '%s\n' "$w" | "$s" -k -S -p '' true; then echo BROSSH_ROOT_ready; {{ printf '%s\n' "$w"; cat; }} | "$s" -k -S -p '' {run}; fi"#) } else { "echo BROSSH_ROOT_password".to_owned() };
    format!(r#"if [ "$(id -u)" = 0 ]; then echo BROSSH_ROOT_ready; exec {run}; fi
s=
for p in {places}; do if [ -x "$p" ]; then s=$p; break; fi; done
if [ -z "$s" ] && command -v doas >/dev/null 2>&1 && doas -n true </dev/null 2>/dev/null; then echo BROSSH_ROOT_ready; exec doas -n {run}; fi
if [ -z "$s" ]; then echo BROSSH_ROOT_missing; exit 1; fi
if "$s" -n true </dev/null 2>/dev/null; then echo BROSSH_ROOT_ready; exec "$s" -n {run}; fi
{ask}"#)
}

/// The lines `name:value` of an answer.
fn lines<'a>(answer: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    answer.lines().filter_map(move |line| line.trim_end().strip_prefix(name)?.strip_prefix(':'))
}

fn note(note: &str) -> Option<String> {
    let (kind, value) = note.split_once(':')?;
    let value: String = value.chars().filter(|c| !c.is_control()).take(300).collect();
    Some(match kind {
        "sshd" => format!("SSH does not accept its settings as they are now, so it would not start again: {value}"),
        "edited" => format!("{value} was changed before this moment. Going back brings the file to how it is now, not to how it was before that."),
        "table" => format!("The nftables table “{value}” cannot be put back."),
        _ => return None,
    })
}

fn done(result: &str) -> Option<String> {
    let (kind, value) = result.split_once(':')?;
    let value: String = value.chars().filter(|c| !c.is_control()).take(300).collect();
    Some(match kind {
        "file" => format!("{value} is as it was before."),
        "rules" => format!("The firewall rules ({value}) are as they were before."),
        "started" => format!("{value} runs again."),
        "stopped" => format!("{value} was stopped again."),
        "restarted" => format!("{value} was restarted."),
        "network" => format!("The network is as it was before: {value}."),
        "saved" => format!("What you had written is kept in {value}."),
        "failed" => format!("NOT put back: {value}."),
        _ => return None,
    })
}

impl WayBack {
    fn view(&self) -> View {
        let state = lock(&self.state);
        View {
            phase: state.phase.clone(), check: state.check.clone(), busy: state.busy, problem: state.problem.clone(),
            left: state.deadline.saturating_duration_since(Instant::now()),
        }
    }

    fn finished(&self) -> bool { matches!(lock(&self.state).phase, Phase::Restored(_) | Phase::Lost(_)) }

    /// A connection of its own, as somebody who signs in now would make it.
    async fn connect(&self, known_hosts: Arc<Mutex<ssh_transport::KnownHosts>>) -> Result<SshSession, Check> {
        let Some(creds) = &self.creds else { return Err(Check::NeedsPerson) };
        let attempt = SshSession::connect(self.options.clone(), creds, known_hosts);
        match tokio::time::timeout(PATIENCE, attempt).await {
            Ok(Ok(session)) => Ok(session),
            Ok(Err(TransportError::AuthRejected { .. } | TransportError::AuthCancelled { .. } | TransportError::Agent(_) | TransportError::Key(_) | TransportError::AuthSetup(_))) => Err(Check::NeedsPerson),
            Ok(Err(e)) => Err(Check::Fails(e.to_string())),
            Err(_) => Err(Check::Fails(format!("no answer within {} seconds", PATIENCE.as_secs()))),
        }
    }

    /// Say `word` to the program on the server and hear what it does now.
    fn command(&self, word: Option<&str>) -> String {
        let folder = shell_quote(&self.folder);
        let say = match word {
            // The answer to `keep` counts, so wait for it.
            Some("keep") => ": >say/keep; i=0; while [ \"$(cat state)\" = open ] && [ $i -lt 6 ]; do sleep 1; i=$((i + 1)); done\n".to_owned(),
            Some(word) => format!(": >say/{word}\n"),
            None => String::new(),
        };
        encoded_posix_shell_command(&format!("cd {folder} 2>/dev/null || {{ echo state:gone; exit 0; }}\n{say}echo \"left:$(cat left)\"\necho \"state:$(cat state)\"\nsed 's/^/did:/' result 2>/dev/null\nexit 0"))
    }

    /// What came out of a new connection.
    fn tried(&self, check: &Check) {
        let mut state = lock(&self.state);
        state.check = check.clone();
        state.tried = Some(Instant::now());
        state.refused = if *check == Check::NeedsPerson { state.refused + 1 } else { 0 };
    }

    /// Whether the changes stay, so that nothing is left to do.
    #[must_use]
    fn heard(&self, answer: &str) -> bool {
        let mut state = lock(&self.state);
        if let Some(left) = lines(answer, "left").next().and_then(|left| left.trim().parse().ok()) {
            if state.phase == Phase::Open { state.deadline = Instant::now() + Duration::from_secs(left); }
        }
        match lines(answer, "state").next() {
            Some("kept") => return true,
            Some("undoing") => state.phase = Phase::Restoring,
            Some("undone") => state.phase = Phase::Restored(lines(answer, "did").filter_map(done).fold(Vec::new(), |mut all, line| { if !all.contains(&line) { all.push(line); } all })),
            Some("gone") => state.phase = Phase::Lost("The way back is gone from the server. Was it restarted? Nothing will be put back.".into()),
            _ => {}
        }
        false
    }
}

impl Core {
    fn way_back_of(&self, profile: &str) -> Option<Arc<WayBack>> { lock(&self.way_backs).open.get(profile).cloned() }

    pub fn way_back(&self, profile: &str) -> Option<View> { self.way_back_of(profile).map(|way| way.view()) }

    /// Whether to ask before a command that can close the way to this server.
    pub fn offers_way_back(&self, session_id: u64, profile: &str) -> bool {
        if self.session(session_id).is_none() { return false; }
        let way_backs = lock(&self.way_backs);
        !way_backs.declined.contains(&session_id) && way_backs.open.get(profile).is_none_or(|way| way.finished())
    }

    /// Servers that undo the changes of the person soon, and when.
    pub fn open_way_backs(&self) -> Vec<(String, View)> {
        let mut open: Vec<_> = lock(&self.way_backs).open.iter().map(|(name, way)| (name.clone(), way.view())).filter(|(_, view)| view.phase == Phase::Open).collect();
        open.sort_by(|a, b| a.0.cmp(&b.0));
        open
    }

    #[cfg(test)]
    pub(crate) fn put_way_back_below(&self, folder: &std::path::Path) {
        let mut root = folder.display().to_string().replace('\\', "/");
        // As the shell of the test server writes it, without a colon.
        if cfg!(windows) { root = format!("/{}{}", root[..1].to_lowercase(), &root[2..]); }
        lock(&self.way_backs).root = root;
    }

    pub fn can_open_way_back(&self, session_id: u64) -> bool {
        self.session(session_id).is_some_and(|live| lock(&self.way_backs).open.get(&live.profile.name).is_none_or(|way| way.finished()))
    }

    pub fn decline_way_back(&self, session_id: u64) { lock(&self.way_backs).declined.insert(session_id); }

    /// Save the settings on the server and start the clock there. Returns what the
    /// person should know before changing anything.
    pub async fn open_way_back(self: &Arc<Self>, session_id: u64, time: Duration, password: Option<Zeroizing<String>>) -> Result<Vec<String>, Refusal> {
        let live = self.session(session_id).ok_or_else(|| Refusal::Other("that session is gone".into()))?;
        let name = live.profile.name.clone();
        if self.way_back_of(&name).is_some_and(|way| !way.finished()) { return Err(Refusal::Other("a way back is already open".into())); }
        let mut random = [0u8; 8];
        platform::random(&mut random).map_err(|e| Refusal::Other(e.to_string()))?;
        #[cfg(test)]
        let root = lock(&self.way_backs).root.clone();
        #[cfg(not(test))]
        let root = String::new();
        let script = open_script(&root, &hex::encode(random), time);
        let typed = password.is_some();
        let password = password.or_else(|| self.sudo_password(&name));
        let line = encoded_posix_shell_command(&as_root(password.is_some()));
        let mut input = Zeroizing::new(password.as_ref().map(|p| p.as_bytes().to_vec()).unwrap_or_default());
        input.extend_from_slice(format!("\n{MARK}\n{script}").as_bytes());
        let started = Instant::now();
        let output = tokio::time::timeout(Duration::from_secs(60), live.session.exec_stdin(&line, &input)).await
            .map_err(|_| Refusal::Other("the server did not answer within a minute".into()))?
            .map_err(|e| Refusal::Other(e.to_string()))?;
        let answer = output.stdout_lossy();
        if let Some(error) = lines(&answer, "error").next() { return Err(Refusal::Other(error.to_owned())); }
        let Some(folder) = lines(&answer, "folder").next() else {
            if answer.contains("BROSSH_ROOT_password") { return Err(Refusal::Password(None)); }
            if answer.contains("BROSSH_ROOT_missing") { return Err(Refusal::Other("this account is not root, and sudo is not installed".into())); }
            if password.is_some() && !answer.contains("BROSSH_ROOT_ready") {
                let who = if typed { "this password" } else { "the saved password" };
                return Err(Refusal::Password(Some(format!("sudo did not accept {who}, or this account may not use sudo."))));
            }
            let reason: String = String::from_utf8_lossy(&output.stderr).trim().chars().take(300).collect();
            return Err(Refusal::Other(if reason.is_empty() { "the server did not say why".into() } else { reason }));
        };
        let mut options = live.session.options().clone();
        options.host_key_policy = HostKeyPolicy::Strict;
        options.auth_prompt = None;
        options.progress = None;
        let creds = self.with_vault(|v| ssh_transport::resolve(&*v, &name).map_err(|e| e.to_string())).ok().map(|(_, creds)| creds)
            .or_else(|| live.session.login_password().map(Credentials::PasswordKbdi));
        let way = Arc::new(WayBack {
            folder: folder.to_owned(), options, creds, look: tokio::sync::Notify::new(),
            state: Mutex::new(State { phase: Phase::Open, check: Check::Running, deadline: started + time, busy: false, problem: None, tried: None, refused: 0 }),
        });
        lock(&self.way_backs).open.insert(name.clone(), way.clone());
        self.info(format!("{name}: a way back is open. The server puts the settings back by itself in {} minutes unless you keep the changes.", time.as_secs() / 60));
        let core = Arc::downgrade(self);
        self.runtime().spawn(async move { follow(core, name, way).await; });
        Ok(lines(&answer, "note").filter_map(note).collect())
    }

    /// Talk to the program on the server over a new connection, or over the old one.
    /// The first part is `None` when no new connection was tried.
    async fn tell_way_back(&self, name: &str, way: &WayBack, word: Option<&str>, over: Over) -> (Option<Check>, Result<String, String>) {
        let command = way.command(word);
        let run = async |session: &SshSession| match tokio::time::timeout(PATIENCE, session.exec(&command)).await {
            Ok(Ok(output)) => { let answer = output.stdout_lossy(); if lines(&answer, "state").next().is_some() { Ok(answer) } else { Err("the server did not answer".to_owned()) } }
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("the server did not answer".to_owned()),
        };
        let old = async || match self.live_for(name) { Some(live) => run(&live.session).await, None => Err("the connection is gone".to_owned()) };
        if matches!(over, Over::Any | Over::Old) {
            let answer = old().await;
            if answer.is_ok() || over == Over::Old { return (None, answer); }
        }
        // The person sees at once what is known, also while the rest is still waiting.
        let show = |check: &Check| { way.tried(check); self.notify(UiEvent::Changed); };
        let new = async {
            lock(&way.state).tried = Some(Instant::now());
            let mut connecting = std::pin::pin!(way.connect(self.known_hosts.clone()));
            let connected = match tokio::time::timeout(STALE, &mut connecting).await {
                Ok(connected) => connected,
                Err(_) => {
                    if way.view().check == Check::Works { lock(&way.state).check = Check::Running; self.notify(UiEvent::Changed); }
                    connecting.await
                }
            };
            match connected {
                Ok(session) => {
                    show(&Check::Works);
                    let answer = run(&session).await;
                    let _ = session.disconnect().await;
                    (Check::Works, answer)
                }
                Err(check) => {
                    show(&check);
                    (check.clone(), Err(match check { Check::Fails(why) => why, _ => "Shibboleet cannot sign in by itself".into() }))
                }
            }
        };
        if over != Over::NewFirst { let (check, answer) = new.await; return (Some(check), answer); }
        // Both at the same time: a dead connection takes long to notice.
        let old = async { old().await };
        let (new, old) = (std::pin::pin!(new), std::pin::pin!(old));
        let heard = match futures::future::select(new, old).await {
            futures::future::Either::Left(((check, Ok(answer)), _)) => (Some(check), Ok(answer)),
            futures::future::Either::Left(((check, Err(_)), old)) => (Some(check), old.await),
            futures::future::Either::Right((before, new)) => { let (check, answer) = new.await; (Some(check), answer.or(before)) }
        };
        heard
    }

    /// Make the changes stay. Without `anyway` only if a new connection works now.
    pub async fn keep_way_back(&self, name: &str, anyway: bool) {
        let Some(way) = self.way_back_of(name) else { return };
        lock(&way.state).busy = true;
        let over = if anyway { Over::Any } else { Over::New };
        let (check, answer) = self.tell_way_back(name, &way, Some("keep"), over).await;
        {
            let mut state = lock(&way.state);
            state.busy = false;
            let works = check == Some(Check::Works);
            state.problem = match &answer {
                Err(why) if works || anyway => Some(format!("The changes are not kept yet: {why}.")),
                Ok(answer) if lines(answer, "state").next() == Some("open") => Some("The changes are not kept yet: the server did not confirm it.".into()),
                _ => None,
            };
        }
        if answer.is_ok_and(|answer| way.heard(&answer)) { self.changes_stay(name, &way); }
        way.look.notify_one();
    }

    fn changes_stay(&self, name: &str, way: &Arc<WayBack>) {
        // Only one of those who hear it says it.
        if self.way_back_of(name).is_some_and(|now| Arc::ptr_eq(&now, way)) {
            self.close_way_back(name);
            self.info(format!("{name}: the changes stay."));
        }
    }

    pub async fn undo_way_back(&self, name: &str) { self.say_way_back(name, "undo").await; }

    /// Five more minutes.
    pub async fn extend_way_back(&self, name: &str) { self.say_way_back(name, "more").await; }

    async fn say_way_back(&self, name: &str, word: &str) {
        let Some(way) = self.way_back_of(name) else { return };
        lock(&way.state).busy = true;
        let (_, answer) = self.tell_way_back(name, &way, Some(word), Over::Any).await;
        {
            let mut state = lock(&way.state);
            state.busy = false;
            state.problem = answer.as_ref().err().map(|why| format!("The server was not reached: {why}."));
        }
        if let Ok(answer) = &answer {
            if way.heard(answer) { return self.changes_stay(name, &way); }
            let mut state = lock(&way.state);
            if state.phase == Phase::Open {
                if word == "undo" { state.phase = Phase::Restoring; state.deadline = Instant::now(); } else { state.deadline += MORE; }
            }
        }
        way.look.notify_one();
    }

    /// Take the strip away; the program on the server goes on as it was told.
    pub fn close_way_back(&self, name: &str) {
        if let Some(way) = lock(&self.way_backs).open.remove(name) { way.look.notify_one(); }
    }
}

/// Look at the server until the matter is settled.
async fn follow(core: Weak<Core>, name: String, way: Arc<WayBack>) {
    let mut old_answers = true;
    loop {
        let pause = {
            let state = lock(&way.state);
            let left = state.deadline.saturating_duration_since(Instant::now()).max(Duration::from_secs(2));
            if state.phase == Phase::Restoring { Duration::from_secs(2) } else { state.until_new(old_answers).min(Duration::from_secs(5)).min(left) }
        };
        tokio::select! { () = tokio::time::sleep(pause) => {}, () = way.look.notified() => {} }
        let Some(core) = core.upgrade() else { return };
        let still = core.way_back_of(&name).is_some_and(|now| Arc::ptr_eq(&now, &way));
        if !still || way.finished() { return; }
        let (restoring, due) = {
            let mut state = lock(&way.state);
            if state.phase == Phase::Open && state.deadline <= Instant::now() { state.phase = Phase::Restoring; }
            (state.phase == Phase::Restoring, state.until_new(old_answers).is_zero())
        };
        // A dead connection takes long to notice: do not miss the time for a new one.
        if !due && !old_answers && !restoring { continue; }
        let over = match (due, restoring) { (false, _) => Over::Old, (true, true) => Over::Any, (true, false) => Over::NewFirst };
        let (_, answer) = core.tell_way_back(&name, &way, None, over).await;
        old_answers = answer.is_ok();
        {
            let mut state = lock(&way.state);
            if answer.is_err() && restoring && state.deadline.elapsed() > RESTORING {
                state.phase = Phase::Lost("The server should have put the settings back by now, but Shibboleet still cannot reach it.".into());
            }
        }
        if answer.is_ok_and(|answer| way.heard(&answer)) { core.changes_stay(&name, &way); return; }
        if way.finished() {
            if let Phase::Restored(_) = way.view().phase { core.info(format!("{name}: the server put the old settings back.")); }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripts_are_complete() {
        let script = open_script("/x", "00ff", Duration::from_secs(120));
        assert!(script.contains("\nR='/x'\n") && script.contains("finish undone\nEND_OF_WATCH") && script.contains("\"$R\" 120 </dev/null"));
        assert!(!script.contains('@') || !script.contains("@ROOT@") && !script.contains("@ID@") && !script.contains("@SECONDS@") && !script.contains("@WATCH@"));
        assert!(as_root(false).ends_with("echo BROSSH_ROOT_password"));
    }

    #[test]
    fn new_connections_are_not_tried_too_often() {
        let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds));
        let state = |phase, check, tried, refused| State { phase, check, deadline: Instant::now(), busy: false, problem: None, tried, refused };
        let waits = |state: State, old: bool| state.until_new(old).as_secs_f32().round() as u64;
        assert_eq!(waits(state(Phase::Open, Check::Running, None, 0), true), 0, "the first one at once");
        assert_eq!(waits(state(Phase::Open, Check::Works, ago(5), 0), true), 10);
        assert_eq!(waits(state(Phase::Open, Check::Works, ago(5), 0), false), 5, "the old connection fell silent");
        assert_eq!(waits(state(Phase::Open, Check::Fails("no".into()), ago(4), 0), true), 6);
        for phase in [Phase::Open, Phase::Restoring] {
            assert_eq!(waits(state(phase.clone(), Check::NeedsPerson, ago(10), 1), false), 50);
            assert_eq!(waits(state(phase, Check::NeedsPerson, ago(10), 9), true), 290);
        }
    }

    #[test]
    fn the_words_of_the_server_become_sentences() {
        assert!(note("sshd:line 3: Bad option").unwrap().contains("Bad option"));
        assert!(note("other").is_none());
        assert_eq!(done("file:/etc/ufw").unwrap(), "/etc/ufw is as it was before.");
        assert!(done("failed:iptables").unwrap().starts_with("NOT"));
        assert_eq!(lines("left:12\nstate:open\r\n", "state").next(), Some("open"));
    }
}

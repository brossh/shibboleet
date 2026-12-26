//! Agent requests against a real SSH and SFTP server and a real shell.

use super::tests::{core as new_core, profile};
use super::*;
use crate::terminal::TerminalTab;
use brossh_control::agent::*;
use brossh_control::events::{as_client_from, Origin};

struct Fixture {
    dir: tempfile::TempDir,
    core: Arc<Core>,
    rt: tokio::runtime::Runtime,
    live: Arc<LiveSession>,
    _tab: TerminalTab,
    events: std::sync::mpsc::Receiver<UiEvent>,
}

impl Fixture {
    /// None where the local shell or the SFTP server is not installed.
    fn new() -> Option<Self> {
        if !ssh_transport::testing::shell_available() || !ssh_transport::testing::sftp_server_available() {
            eprintln!("skipped: no local shell or sftp-server");
            return None;
        }
        let (dir, core, events, rt) = new_core();
        core.unlock(b"agent-tests").unwrap();
        core.set_interactive(true);
        let home = dir.path().join("server");
        std::fs::create_dir(&home).unwrap();
        let port = rt.block_on(ssh_transport::testing::spawn_shell_server(&home));
        let mut p = profile("site");
        p.port = port;
        core.save_profile(p, Some(ssh_transport::testing::PASSWORD), None).unwrap();
        let live = rt.block_on(core.login("site", None)).unwrap();
        let mut tab = TerminalTab::open(rt.handle(), egui::Context::default(), live.session.clone(), live.id,
            "site".into(), "xterm", 100, 30,
            vault_core::TerminalTabPreferences { recording: true, ..Default::default() },
            Some(live.transcript.clone()), Box::new(|r| r.unwrap()),
            Arc::new(crate::terminal::BroadcastInput::new(&core)), vec![], None).unwrap();
        tab.register(&core);
        Some(Self { dir, core, rt, live, _tab: tab, events })
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("server")
    }

    /// The lines of the full log that say what happened to the calls of sudo.
    fn noted_about_sudo(&self) -> String {
        let days = std::fs::read_dir(self.core.full_log_dir()).into_iter().flatten().flatten();
        let all: String = days.filter_map(|day| std::fs::read_to_string(day.path()).ok()).collect();
        all.lines().filter(|line| line.contains("\"event\":\"sudo\"")).collect::<Vec<_>>().join("\n")
    }

    fn ask<T: serde::de::DeserializeOwned>(&self, request: AgentRequest) -> Result<T, String> {
        let reply = self.rt.block_on(as_client_from("test", Origin::mcp("test"), self.core.execute(Command::Agent { request }))).unwrap()?;
        Ok(serde_json::from_value(reply.data.expect("data")).expect("the promised type"))
    }

    fn files(&self, file: FileOp) -> Result<FileReply, String> {
        self.ask(AgentRequest::Files { session_id: self.live.id, file, reason: Some("test".into()) })
    }

    fn change(&self, file: FileOp) -> ActionResult {
        self.files(file).unwrap().action.unwrap()
    }

    fn run(&self, command: &str, wait: u64) -> Result<ActionResult, String> {
        self.ask(AgentRequest::Run { session_id: self.live.id, command: command.into(), timeout_seconds: None, wait_seconds: Some(wait), reason: None, ask_first: false })
    }

    fn wait(&self, action: &ActionResult) -> ActionResult {
        self.ask(AgentRequest::GetAction { action_id: action.action_id.clone().unwrap(), wait_seconds: Some(60) }).unwrap()
    }

    fn approve(&self, action: &ActionResult) -> ActionResult {
        assert_eq!(action.status, ActionState::PendingApproval, "{action:?}");
        self.core.approve_agent_action(action.action_id.as_deref().unwrap()).unwrap();
        self.wait(action)
    }

    /// Run a command, with a yes of the person if it needs one: how it ended, and what it printed.
    fn allow(&self, command: &str) -> (Option<u32>, String) {
        let action = self.run(command, 0).unwrap();
        let done = match action.status {
            ActionState::PendingApproval => self.approve(&action),
            ActionState::Running => self.wait(&action),
            _ => action,
        };
        assert_eq!(done.status, ActionState::Completed, "{command}: {done:?}");
        (done.exit_code, done.output.unwrap_or_default())
    }

    /// The person types this in the terminal, once it shows its prompt.
    fn types(&self, line: &str) {
        let terminal = self.core.existing_agent_terminal(self.live.id).unwrap();
        self.until("the prompt", || terminal.agent.ready());
        self.core.terminal_input(&terminal.id, crate::terminal::TermInput::Bytes(format!("{line}\r").into_bytes())).unwrap();
        self.until("it was typed", || terminal.agent.place().lost);
    }

    fn last_step(&self) -> Activity {
        self.core.agent_activity().pop().unwrap()
    }

    /// The computer can have more to do than this test, so the end comes late.
    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(60);
        while !done() {
            assert!(Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let screen = self.core.existing_agent_terminal(self.live.id).map(|t| (t.agent.ready(), t.agent.active(), t.screen_text()));
            eprintln!("terminal: {screen:?}\nlog: {:?}", lock(&self.live.transcript).text());
            eprintln!("sudo: {}", self.noted_about_sudo());
        }
    }
}

fn write(path: &str, content: &str, overwrite: bool) -> FileOp {
    FileOp::Write { path: path.into(), content: content.into(), overwrite, expected_sha256: None }
}

fn edit(path: &str, old: &str, new: &str) -> FileOp {
    FileOp::Edit { path: path.into(), edits: vec![TextEdit { old_text: old.into(), new_text: new.into(), replace_all: false }] }
}

#[test]
fn an_edit_is_shown_as_a_difference_approved_recorded_and_undone() {
    let Some(f) = Fixture::new() else { return };
    let file = f.home().join("app.conf");
    std::fs::write(&file, "port = 80\nname = shop\n").unwrap();

    let text = f.files(FileOp::Read { path: "app.conf".into(), first_line: None, max_lines: None }).unwrap().text.unwrap();
    assert_eq!((text.content.as_str(), text.total_lines, text.truncated), ("port = 80\nname = shop\n", 2, false));

    let asked = f.change(edit("app.conf", "port = 80", "port = 8080"));
    assert_eq!(asked.status, ActionState::PendingApproval);
    assert!(asked.message.contains("Nothing has been done yet"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "port = 80\nname = shop\n", "nothing changes before the decision");
    let shown = f.core.pending_agent_actions().pop().unwrap();
    assert!(shown.preview.unwrap().diff.unwrap().contains("-port = 80\n+port = 8080\n"));
    assert_eq!(f.last_step().state, ActivityState::Waiting);

    let done = f.approve(&asked);
    assert_eq!(done.status, ActionState::Completed, "{done:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "port = 8080\nname = shop\n");
    let step = f.last_step();
    assert_eq!(step.state, ActivityState::Done);
    assert!(step.undo.is_some() && step.detail.contains("+port = 8080"), "{step:?}");
    assert!(f.events.try_iter().any(|e| matches!(e, UiEvent::AgentFiles { changed: true, item: Some(item), .. } if item == "app.conf")));

    f.core.undo_agent_change(step.id);
    f.until("undo", || f.last_step().undo.is_none());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "port = 80\nname = shop\n");
}

#[test]
fn a_file_that_changed_after_the_preview_is_left_alone() {
    let Some(f) = Fixture::new() else { return };
    let file = f.home().join("a.txt");
    std::fs::write(&file, "one\n").unwrap();
    let asked = f.change(edit("a.txt", "one", "two"));
    std::fs::write(&file, "one\nsomebody else was here\n").unwrap();
    let done = f.approve(&asked);
    assert_eq!(done.status, ActionState::Failed);
    assert!(done.message.contains("changed after"), "{}", done.message);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\nsomebody else was here\n");

    // The same for a folder that got another file before its deletion was approved.
    std::fs::create_dir(f.home().join("old")).unwrap();
    std::fs::write(f.home().join("old/x"), "x").unwrap();
    let asked = f.change(FileOp::Delete { path: "old".into(), recursive: true });
    std::fs::write(f.home().join("old/precious"), "x").unwrap();
    assert_eq!(f.approve(&asked).status, ActionState::Failed);
    assert!(f.home().join("old/precious").exists() && f.home().join("old/x").exists());

    // Undo never overwrites a newer change either.
    let done = f.approve(&f.change(edit("a.txt", "one", "three")));
    assert_eq!(done.status, ActionState::Completed);
    std::fs::write(&file, "newer").unwrap();
    f.core.undo_agent_change(f.last_step().id);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "newer");
}

#[test]
fn an_opened_folder_lets_changes_through_but_never_deletions() {
    let Some(f) = Fixture::new() else { return };
    std::fs::create_dir_all(f.home().join("site")).unwrap();
    f.core.allow_agent_folder(f.live.id, "site");
    f.until("grant", || !f.core.agent_folders().is_empty());

    assert_eq!(f.change(write("site/index.html", "<h1>hi</h1>\n", false)).status, ActionState::Completed);
    assert_eq!(f.change(FileOp::MakeDir { path: "site/a/b".into(), parents: true }).status, ActionState::Completed);
    assert_eq!(f.change(FileOp::Copy { from: "site/index.html".into(), to: "site/a/b".into() }).status, ActionState::Completed);
    assert_eq!(f.change(FileOp::Move { from: "site/index.html".into(), to: "site/a/main.html".into() }).status, ActionState::Completed);
    assert_eq!(std::fs::read_to_string(f.home().join("site/a/b/index.html")).unwrap(), "<h1>hi</h1>\n");
    assert!(f.home().join("site/a/main.html").exists() && !f.home().join("site/index.html").exists());
    let overview: Overview = f.ask(AgentRequest::Overview).unwrap();
    assert_eq!(overview.sessions[0].open_folders.len(), 1);

    for held in [
        FileOp::Delete { path: "site/a".into(), recursive: true },
        write("outside.txt", "x", false),
        write("site/../outside.txt", "x", false),
        write("site/.bashrc", "x", false),
        FileOp::Move { from: "site/a/main.html".into(), to: "main.html".into() },
    ] {
        let asked = f.change(held.clone());
        assert_eq!(asked.status, ActionState::PendingApproval, "{held:?}");
    }
    let folder = f.core.agent_folders().pop().unwrap().1;
    f.core.close_agent_folder(f.live.id, &folder);
    assert_eq!(f.change(write("site/new.html", "x", false)).status, ActionState::PendingApproval);
}

#[test]
fn looking_reports_attributes_and_mistakes_are_explained() {
    let Some(f) = Fixture::new() else { return };
    for name in ["www/a.html", "www/css/a.css", "www/css/deep/b.html"] {
        std::fs::create_dir_all(f.home().join(name).parent().unwrap()).unwrap();
        std::fs::write(f.home().join(name), name).unwrap();
    }
    std::fs::write(f.home().join("photo.bin"), [0u8, 159, 146, 150]).unwrap();
    let list = |path: &str, pattern: Option<&str>, recursive, limit| {
        f.files(FileOp::List { path: path.into(), pattern: pattern.map(Into::into), recursive, limit }).map(|r| r.listing.unwrap())
    };
    let all = list("www", Some("*.html"), true, None).unwrap();
    let names: Vec<_> = all.items.iter().map(|i| i.path[all.path.len() + 1..].to_owned()).collect();
    assert_eq!(names, ["a.html", "css/deep/b.html"]);
    assert!(all.items[0].modified.as_deref().is_some_and(|t| t.ends_with('Z')) && all.items[0].size == 10);
    assert!(list("www", None, true, Some(2)).unwrap().truncated);
    assert_eq!(list("www", None, false, None).unwrap().items.len(), 2);
    let stat = f.files(FileOp::Stat { path: "nothing-here".into() }).unwrap().stat.unwrap();
    assert!(!stat.exists);

    for (request, words) in [
        (FileOp::Read { path: "missing".into(), first_line: None, max_lines: None }, "does not exist"),
        (FileOp::Read { path: "www".into(), first_line: None, max_lines: None }, "is a directory"),
        (FileOp::Read { path: "photo.bin".into(), first_line: None, max_lines: None }, "not UTF-8 text"),
        (write("www/a.html", "x", false), "already exists"),
        (write("no/such/folder/x", "x", false), "sftp_mkdir"),
        (edit("www/a.html", "zzz", "x"), "not found"),
        (FileOp::Delete { path: "www".into(), recursive: false }, "not empty"),
        (FileOp::Delete { path: ".".into(), recursive: true }, "home folder"),
        (FileOp::Move { from: "www".into(), to: "www/css/inside".into() }, "into itself"),
        (FileOp::Upload { local_path: "relative.txt".into(), remote_path: "x".into(), overwrite: false }, "full local path"),
    ] {
        let error = f.files(request.clone()).unwrap_err();
        assert!(error.starts_with(EXPLAINED) && error.contains(words), "{request:?}: {error}");
    }
    let stale = FileOp::Write { path: "www/a.html".into(), content: "x".into(), overwrite: true, expected_sha256: Some("00".into()) };
    assert!(f.files(stale).unwrap_err().contains("not the version you expected"));
    let same = f.change(write("www/a.html", "www/a.html", true));
    assert!(same.status == ActionState::Completed && same.message.contains("Nothing to do"));
    assert!(f.ask::<ActionResult>(AgentRequest::GetAction { action_id: "x".into(), wait_seconds: None }).unwrap_err().contains("no such action"));
    let wrong: Result<FileReply, _> = f.ask(AgentRequest::Files { session_id: 99, file: FileOp::Stat { path: "x".into() }, reason: None });
    assert!(wrong.unwrap_err().contains("get_overview"));
}

#[test]
fn downloads_go_to_their_folder_and_uploads_wait_for_the_person() {
    let Some(f) = Fixture::new() else { return };
    std::fs::create_dir_all(f.home().join("logs/old")).unwrap();
    std::fs::write(f.home().join("logs/a.log"), "aaa").unwrap();
    std::fs::write(f.home().join("logs/old/b.log"), "bb").unwrap();
    let get = |remote: &str, local: Option<&Path>| FileOp::Download { remote_path: remote.into(), local_path: local.map(|p| p.display().to_string()) };

    let done = f.change(get("logs", None));
    assert_eq!(done.status, ActionState::Completed, "{done:?}");
    let folder = f.core.agent_download_folder();
    assert_eq!(std::fs::read_to_string(folder.join("logs/old/b.log")).unwrap(), "bb");
    f.change(get("logs/a.log", None));
    f.change(get("logs/a.log", None));
    assert!(folder.join("a.log").exists() && folder.join("a (2).log").exists(), "a second download gets its own name");
    assert!(f.core.transfers.jobs().iter().all(|j| j.origin.as_deref().is_some_and(|o| o.contains("mcp:test"))));
    let taken = f.files(get("logs/a.log", Some(&folder.join("a.log")))).unwrap_err();
    assert!(taken.contains("already exists on this computer"), "{taken}");

    let elsewhere = f.dir.path().join("startup").join("a.log");
    let asked = f.change(get("logs/a.log", Some(&elsewhere)));
    assert_eq!(asked.status, ActionState::PendingApproval);
    assert!(!elsewhere.exists());
    assert_eq!(f.approve(&asked).status, ActionState::Completed);
    assert!(elsewhere.exists());

    let local = f.dir.path().join("release");
    std::fs::create_dir_all(local.join("css")).unwrap();
    std::fs::write(local.join("index.html"), "new").unwrap();
    std::fs::write(local.join("css/main.css"), "css").unwrap();
    let put = |overwrite| FileOp::Upload { local_path: local.display().to_string(), remote_path: "www".into(), overwrite };
    let asked = f.change(put(false));
    let items = f.core.pending_agent_actions().pop().unwrap().preview.unwrap().items;
    assert_eq!(items, ["css/main.css", "index.html"]);
    let done = f.approve(&asked);
    assert!(done.message.contains("Uploaded 2 files"), "{done:?}");
    assert_eq!(std::fs::read_to_string(f.home().join("www/css/main.css")).unwrap(), "css");
    assert!(f.files(put(false)).unwrap_err().contains("already on the server"));

    // Comparing tells the agent local file names, so outside its folder a person decides.
    std::fs::write(local.join("index.html"), "newer text").unwrap();
    std::fs::write(f.home().join("www/extra"), "x").unwrap();
    let sync = |dry_run, local: &Path| FileOp::Sync { direction: brossh_control::TransferDirection::Upload, local_path: local.display().to_string(), remote_path: "www".into(), delete_extra: true, dry_run };
    assert_eq!(f.change(sync(true, &local)).status, ActionState::PendingApproval);
    let plan = f.files(sync(true, &folder.join("logs"))).unwrap().plan.unwrap();
    assert!(plan.dry_run && plan.deleted.contains(&"extra".to_owned()), "{plan:?}");
    let done = f.approve(&f.change(sync(false, &local)));
    assert_eq!(done.status, ActionState::Completed, "{done:?}");
    assert!(!f.home().join("www/extra").exists());
    assert_eq!(std::fs::read_to_string(f.home().join("www/index.html")).unwrap(), "newer text");
}

#[test]
fn commands_run_in_the_visible_terminal_and_long_ones_can_be_followed_and_stopped() {
    let Some(f) = Fixture::new() else { return };
    let done = f.run("echo first; echo second; (exit 3)", 20).unwrap();
    assert_eq!((done.status, done.exit_code, done.output.as_deref()), (ActionState::Completed, Some(3), Some("first\nsecond\n")), "{done:?}");
    assert!(lock(&f.live.transcript).text().contains("first"), "the person sees it in the terminal");
    let step = f.last_step();
    assert!(step.kind == ActivityKind::Command && step.detail.contains("[exit status 3]"), "{step:?}");

    let started = f.run("echo begin; sleep 60; echo never", 1).unwrap();
    assert_eq!(started.status, ActionState::Running, "{started:?}");
    assert!(f.core.agent_now().is_some_and(|s| s.text.contains("sleep 60")));
    let shown: TerminalText = f.ask(AgentRequest::ReadTerminal { session_id: f.live.id, view: TerminalView::History, lines: None, after: None, wait_for: Some("begin".into()), wait_seconds: None }).unwrap();
    assert_eq!((shown.found, shown.shell_ready), (Some(true), false));
    let stopped: ActionResult = f.ask(AgentRequest::CancelAction { action_id: started.action_id.unwrap() }).unwrap();
    assert_eq!(stopped.status, ActionState::Cancelled, "{stopped:?}");
    f.until("prompt after the stop", || f.core.existing_agent_terminal(f.live.id).unwrap().agent.ready());
    assert_eq!(f.run("echo again", 20).unwrap().output.as_deref(), Some("again\n"));

    // Pausing stops the command that runs and refuses new ones.
    let started = f.run("sleep 60", 1).unwrap();
    f.core.pause_agents();
    let refused = f.run("echo no", 1).unwrap_err();
    assert!(refused.contains("paused by the administrator"), "{refused}");
    assert_eq!(f.wait(&started).status, ActionState::Cancelled);
    assert!(f.ask::<Overview>(AgentRequest::Overview).unwrap().agents_paused);
    f.core.resume_agents();

    // A request that goes away takes its command with it.
    f.until("prompt after the pause", || f.core.existing_agent_terminal(f.live.id).unwrap().agent.ready());
    let request = AgentRequest::Run { session_id: f.live.id, command: "sleep 61".into(), timeout_seconds: None, wait_seconds: Some(60), reason: None, ask_first: false };
    f.rt.block_on(async {
        let call = as_client_from("test", Origin::mcp("test"), f.core.execute(Command::Agent { request }));
        assert!(tokio::time::timeout(Duration::from_secs(1), call).await.is_err());
    });
    f.until("the abandoned command stops", || f.last_step().state == ActivityState::Cancelled);
}

#[test]
fn a_dangerous_command_waits_and_its_output_comes_back_after_approval() {
    let Some(f) = Fixture::new() else { return };
    std::fs::create_dir(f.home().join("junk")).unwrap();
    let asked = f.run("rm -rf junk && echo gone", 0).unwrap();
    assert_eq!(asked.status, ActionState::PendingApproval);
    assert!(f.home().join("junk").exists());
    let shown = f.core.pending_agent_actions().pop().unwrap();
    assert!(shown.reason.contains("safety check"), "{}", shown.reason);
    let done = f.approve(&asked);
    assert_eq!((done.exit_code, done.output.as_deref()), (Some(0), Some("gone\n")), "{done:?}");
    assert!(!f.home().join("junk").exists());

    let asked = f.run("rm -rf /srv/data", 0).unwrap();
    f.core.reject_agent_action(asked.action_id.as_deref().unwrap(), "use the staging host".into()).unwrap();
    let no = f.wait(&asked);
    assert_eq!((no.status, no.rejection_reason.as_deref()), (ActionState::Rejected, Some("use the staging host")));
    assert_eq!(f.last_step().state, ActivityState::Rejected);

    let polite: ActionResult = f.ask(AgentRequest::Run { session_id: f.live.id, command: "echo ok".into(), timeout_seconds: None, wait_seconds: None, reason: Some("restart window".into()), ask_first: true }).unwrap();
    assert_eq!(polite.status, ActionState::PendingApproval);
    let taken_back: ActionResult = f.ask(AgentRequest::CancelAction { action_id: polite.action_id.clone().unwrap() }).unwrap();
    assert_eq!(taken_back.status, ActionState::Cancelled);
    assert!(f.core.approve_agent_action(polite.action_id.as_deref().unwrap()).is_err());
}

#[test]
fn the_terminal_can_be_read_and_typed_into() {
    let Some(f) = Fixture::new() else { return };
    let read = |wait_for: &str| -> TerminalText {
        f.ask(AgentRequest::ReadTerminal { session_id: f.live.id, view: TerminalView::Screen, lines: None, after: None, wait_for: Some(wait_for.into()), wait_seconds: Some(20) }).unwrap()
    };
    let shown = read("fixture@localhost");
    assert_eq!(shown.found, Some(true), "{shown:?}");
    let type_in = |text: &str| -> ActionResult { f.ask(AgentRequest::WriteTerminal { session_id: f.live.id, text: text.into() }).unwrap() };
    assert_eq!(type_in("read -p 'Name? ' name; echo \"hello $name\"\r").status, ActionState::Completed);
    let shown = read("Name? ");
    assert!(shown.found == Some(true) && !shown.shell_ready, "{shown:?}");
    // Any other word could reach the shell if the question were already over.
    type_in("yes\r");
    let shown = read("hello yes");
    assert_eq!(shown.found, Some(true), "{shown:?}");
    let newer: TerminalText = f.ask(AgentRequest::ReadTerminal { session_id: f.live.id, view: TerminalView::History, lines: None, after: Some(shown.cursor), wait_for: None, wait_seconds: None }).unwrap();
    assert!(!newer.text.contains("Name?"), "{newer:?}");
    f.until("prompt", || f.core.existing_agent_terminal(f.live.id).unwrap().agent.ready());
    assert_eq!(type_in("rm -rf /srv/data\r").status, ActionState::PendingApproval);
}

#[test]
fn tunnels_wait_for_the_person_and_messages_are_shown() {
    let Some(f) = Fixture::new() else { return };
    let tunnel = |tunnel| -> Result<ActionResult, String> { f.ask(AgentRequest::Tunnel { session_id: f.live.id, tunnel, reason: Some("look at the database".into()) }) };
    let open = |direction: &str, bind: &str| TunnelOp::Open { direction: direction.into(), bind_address: bind.into(), bind_port: 45_123, target: (direction != "dynamic").then(|| "127.0.0.1:5432".into()) };
    assert!(tunnel(open("sideways", "127.0.0.1")).unwrap_err().contains("local, remote or dynamic"));
    let asked = tunnel(open("local", "0.0.0.0")).unwrap();
    assert!(f.core.pending_agent_actions()[0].preview.as_ref().unwrap().notes[0].contains("Other computers"));
    f.core.reject_agent_action(asked.action_id.as_deref().unwrap(), String::new()).unwrap();
    let done = f.approve(&tunnel(open("local", "127.0.0.1")).unwrap());
    assert_eq!(done.status, ActionState::Completed, "{done:?}");
    let id = lock(&f.live.forwards)[0].id.clone();
    assert!(done.message.contains(&id));
    assert_eq!(f.approve(&tunnel(TunnelOp::Close { tunnel_id: id }).unwrap()).status, ActionState::Completed);
    assert!(lock(&f.live.forwards).is_empty());

    let _: ActionResult = f.ask(AgentRequest::Progress { session_id: Some(f.live.id), message: "Checking the database".into() }).unwrap();
    assert_eq!((f.last_step().kind, f.last_step().text.as_str()), (ActivityKind::Message, "Checking the database"));
}

#[test]
fn connecting_and_diagnosing_a_login() {
    let Some(f) = Fixture::new() else { return };
    let connect = |profile: &str| f.ask::<ConnectResult>(AgentRequest::Connect { profile: profile.into(), wait_seconds: Some(20) });
    assert_eq!(connect("site").unwrap().session_id, Some(f.live.id));
    let mut p = profile("wrong");
    p.port = f.live.profile.port;
    f.core.save_profile(p, Some("not the password"), None).unwrap();
    f.core.set_interactive(false);
    let error = connect("wrong").unwrap_err();
    assert!(error.starts_with(EXPLAINED) && error.contains("wrong"), "{error}");
    let report: LoginDiagnosis = f.ask(AgentRequest::DiagnoseLogin { profile: "wrong".into() }).unwrap();
    assert!(report.checks.iter().any(|c| c.what == "Last attempt" && c.state == "problem"), "{report:?}");
    assert!(report.advice.contains("password"), "{report:?}");
    assert!(connect("nobody").is_err());
    let report: LoginDiagnosis = f.ask(AgentRequest::DiagnoseLogin { profile: "site".into() }).unwrap();
    assert!(report.advice.contains("connected"));

    // A locked vault is something the agent can ask the administrator about.
    f.core.lock_vault();
    let locked = format!("{EXPLAINED}{}", brossh_control::agent::VAULT_LOCKED);
    let agent = brossh_control::events::as_client_from("t", Origin::mcp("helper"), f.core.execute(Command::ListProfiles));
    assert_eq!(f.rt.block_on(agent).unwrap().unwrap_err(), locked);
    let person = f.rt.block_on(f.core.execute(Command::ListProfiles)).unwrap_err();
    assert!(!person.starts_with(EXPLAINED), "{person}");
    assert_eq!(f.ask::<LoginDiagnosis>(AgentRequest::DiagnoseLogin { profile: "wrong".into() }).unwrap_err(), locked);
    assert_eq!(connect("wrong").unwrap_err(), locked);
}

/// The whole way an agent goes: HTTP with the token, the MCP server, the core,
/// and a real server behind it.
#[test]
fn an_agent_works_over_http() {
    use serde_json::{json, Value};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(f) = Fixture::new() else { return };
    let settings = crate::settings::Settings { mcp_http_addr: Some("127.0.0.1:0".into()), ..Default::default() };
    let server = f.rt.block_on(crate::mcp::HttpServer::start(f.core.clone(), &settings)).unwrap().unwrap();
    let address = server.address();
    let bearer = std::fs::read_to_string(f.core.paths.mcp_token()).unwrap();

    let post = |bearer: &str, method: &str, params: Value| -> (String, Value) {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
        let head = format!("POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\n\
            Accept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-06-18\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let answer = f.rt.block_on(async {
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            stream.write_all((head + &body).as_bytes()).await.unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).await.unwrap();
            answer
        });
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        // The body may come in chunks; the answer is one line of JSON.
        let json = body.find('{').and_then(|start| body.rfind('}').map(|end| &body[start..=end])).unwrap_or("null");
        (head.lines().next().unwrap().to_owned(), serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {body}")))
    };
    let tool = |name: &str, arguments: Value| -> Value {
        let (status, answer) = post(bearer.trim(), "tools/call", json!({"name": name, "arguments": arguments}));
        assert!(status.contains("200"), "{status} {answer}");
        let result = &answer["result"];
        assert_ne!(result["isError"], json!(true), "{name}: {answer}");
        result["structuredContent"].clone()
    };

    assert!(post("wrong", "tools/list", json!({})).0.contains("401"));

    let overview = tool("get_overview", json!({}));
    let id = overview["sessions"][0]["session_id"].as_u64().unwrap();
    assert_eq!((id, &overview["agents_paused"]), (f.live.id, &json!(false)), "{overview}");
    assert_eq!(tool("connect", json!({"profile": "site"}))["session_id"], json!(id), "the open session is reused");

    let ran = tool("run_command", json!({"session_id": id, "command": "echo from-the-agent", "reason": "say hello"}));
    assert_eq!((&ran["status"], &ran["exit_code"]), (&json!("completed"), &json!(0)), "{ran}");
    assert!(ran["output"].as_str().unwrap().contains("from-the-agent"));

    let asked = tool("sftp_write", json!({"session_id": id, "path": "site.conf", "content": "a = 1\n", "reason": "new config"}));
    assert_eq!(asked["status"], "pending_approval");
    assert!(!f.home().join("site.conf").exists());
    f.core.approve_agent_action(asked["action_id"].as_str().unwrap()).unwrap();
    let done = tool("get_action", json!({"action_id": asked["action_id"], "wait_seconds": 20}));
    assert_eq!(done["status"], "completed", "{done}");
    let read = tool("sftp_read", json!({"session_id": id, "path": "site.conf"}));
    assert_eq!(read["content"], "a = 1\n");
    let listed = tool("sftp_list", json!({"session_id": id, "path": ".", "pattern": "*.conf"}));
    assert_eq!(listed["items"].as_array().unwrap().len(), 1, "{listed}");

    let typed = tool("write_terminal", json!({"session_id": id, "text": "echo typed-by-agent", "keys": ["enter"]}));
    assert!(typed["screen"].as_str().unwrap().contains("typed-by-agent"), "{typed}");
    tool("report_progress", json!({"message": "All done"}));

    // The administrator sees all of it.
    let steps = f.core.agent_activity();
    for wanted in ["echo from-the-agent", "site.conf", "All done"] {
        assert!(steps.iter().any(|s| s.text.contains(wanted)), "{wanted}: {steps:?}");
    }

    // A pause reaches the agent as an explanation, not as a silent failure.
    f.core.pause_agents();
    let (_, answer) = post(bearer.trim(), "tools/call", json!({"name": "run_command", "arguments": {"session_id": id, "command": "id"}}));
    assert_eq!(answer["result"]["isError"], json!(true));
    assert!(answer["result"]["content"][0]["text"].as_str().unwrap().contains("paused"), "{answer}");
}

// ------------------------------------------------------------ limits --

use super::agent_access::{AgentAccess, Limits};
use brossh_control::events::with_limits;

impl Fixture {
    fn give(&self, level: AgentAccess) {
        let (revision, mut preferences) = self.core.get_profile_preferences("site").unwrap();
        preferences.park.agents = level;
        self.core.save_profile_preferences("site", revision, &preferences).unwrap();
    }

    /// A request that came with the token of this assistant.
    fn ask_as<T: serde::de::DeserializeOwned>(&self, assistant: &str, request: AgentRequest) -> Result<T, String> {
        let work = with_limits(Some(assistant.to_owned()), None, self.core.execute(Command::Agent { request }));
        let reply = self.rt.block_on(as_client_from("test", Origin::mcp("test"), work)).unwrap()?;
        Ok(serde_json::from_value(reply.data.expect("data")).expect("the promised type"))
    }

    fn assistant(&self, name: &str, limits: Limits) -> String {
        let token = self.core.add_assistant(name, limits).unwrap();
        self.core.token_holder(&token).expect("a new token works")
    }

    fn run_request(&self, command: &str) -> AgentRequest {
        AgentRequest::Run { session_id: self.live.id, command: command.into(), timeout_seconds: None, wait_seconds: Some(20), reason: None, ask_first: false }
    }
}

#[test]
fn nothing_waits_when_nobody_can_decide_and_the_full_log_says_why() {
    let Some(f) = Fixture::new() else { return };
    f.core.update_app_settings(crate::settings::Settings { agent_full_log: true, agent_refuse_unattended: true, ..f.core.app_settings() }).unwrap();
    f.run("echo hello", 20).unwrap();
    let refused = f.run("systemctl stop nginx", 5).unwrap_err();
    assert!(refused.contains("nobody is at the computer"), "{refused}");
    assert!(f.core.pending_agent_actions().is_empty());
    let text = std::fs::read_to_string(&full_log::files(&f.core.full_log_dir())[0]).unwrap();
    let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let of = |event: &str, command: &str| lines.iter().filter(|l| l["event"] == event && l["command"] == command).cloned().collect::<Vec<_>>();
    assert_eq!(of("verdict", "echo hello")[0]["said"], "run");
    assert_eq!(of("typed", "echo hello").len(), 1);
    assert_eq!(of("verdict", "systemctl stop nginx")[0]["said"], "ask");
    assert!(of("typed", "systemctl stop nginx").is_empty());
    assert!(lines.iter().any(|l| l["event"] == "refused_unattended"));
    assert!(lines.iter().any(|l| l["event"] == "step" && l["detail"].as_str().is_some_and(|d| d.contains("hello"))), "{text}");
}

#[test]
fn the_access_of_a_server_decides_what_an_agent_may_do() {
    let Some(f) = Fixture::new() else { return };
    std::fs::write(f.home().join("a.txt"), "one\n").unwrap();
    let read = || f.files(FileOp::Read { path: "a.txt".into(), first_line: None, max_lines: None });

    f.give(AgentAccess::Hidden);
    let seen: Overview = f.ask(AgentRequest::Overview).unwrap();
    assert!(seen.sessions.is_empty());
    assert!(f.ask::<Vec<ProfileSummary>>(AgentRequest::Profiles).unwrap().is_empty());
    for refused in [f.run("pwd", 20).unwrap_err(), read().unwrap_err()] {
        assert!(refused.contains("is not connected"), "a hidden server is not mentioned: {refused}");
    }
    assert!(f.ask::<ConnectResult>(AgentRequest::Connect { profile: "site".into(), wait_seconds: None }).unwrap_err().contains("no such profile"));
    let raw = |command| f.rt.block_on(as_client_from("test", Origin::Control, f.core.execute(command))).unwrap();
    assert_eq!(raw(Command::ListProfiles).unwrap().data.unwrap(), serde_json::json!([]), "other programs do not see it either");
    assert_eq!(raw(Command::ListSessions).unwrap().data.unwrap(), serde_json::json!([]));
    assert!(raw(Command::SessionLog { session: f.live.id }).is_err());

    f.give(AgentAccess::Watch);
    let seen: Overview = f.ask(AgentRequest::Overview).unwrap();
    assert_eq!(seen.sessions[0].access, "watch");
    let look = AgentRequest::ReadTerminal { session_id: f.live.id, view: TerminalView::Screen, lines: None, after: None, wait_for: None, wait_seconds: None };
    f.ask::<TerminalText>(look.clone()).unwrap();
    assert!(f.run("pwd", 20).unwrap_err().contains("only to watch"));
    assert!(read().is_err());

    f.give(AgentAccess::Read);
    assert_eq!(f.run("cat a.txt | wc -l", 20).unwrap().output.unwrap().trim(), "1");
    assert_eq!(read().unwrap().text.unwrap().content, "one\n");
    assert!(f.run("touch b.txt", 20).unwrap_err().contains("change nothing"));
    assert!(f.files(write("b.txt", "x", false)).unwrap_err().contains("does not include changing files"));
    assert!(f.ask::<ActionResult>(AgentRequest::WriteTerminal { session_id: f.live.id, text: "x".into() }).is_err());
    assert!(f.core.pending_agent_actions().is_empty(), "nothing is asked for that cannot be allowed");
    assert!(!f.home().join("b.txt").exists());

    f.give(AgentAccess::Confirm);
    assert_eq!(f.run("cat a.txt", 20).unwrap().status, ActionState::Completed);
    let asked = f.run("touch b.txt", 0).unwrap();
    assert_eq!(asked.status, ActionState::PendingApproval);
    assert!(!f.home().join("b.txt").exists());
    f.approve(&asked);
    assert!(f.home().join("b.txt").exists());
    assert_eq!(f.ask::<ActionResult>(AgentRequest::WriteTerminal { session_id: f.live.id, text: "pwd\r".into() }).unwrap().status, ActionState::PendingApproval);

    f.give(AgentAccess::Work);
    assert_eq!(f.run("mkdir c", 20).unwrap().status, ActionState::Completed);
    assert_eq!(f.run("sudo touch d.txt", 0).unwrap().status, ActionState::PendingApproval, "a change with root rights is asked about");

    // The limit still holds when the vault is locked.
    f.give(AgentAccess::Hidden);
    let _: Overview = f.ask(AgentRequest::Overview).unwrap();
    f.core.lock_vault();
    assert!(f.ask::<Overview>(AgentRequest::Overview).unwrap().sessions.is_empty());
}

#[test]
fn an_assistant_with_its_own_token_keeps_to_its_limits() {
    let Some(f) = Fixture::new() else { return };
    let id = f.live.profile_id.clone().unwrap();
    std::fs::create_dir_all(f.home().join("www/sub")).unwrap();
    std::fs::write(f.home().join("www/a.txt"), "inside\n").unwrap();
    std::fs::write(f.home().join("b.txt"), "outside\n").unwrap();
    let www = f.files(FileOp::Stat { path: "www".into() }).unwrap().stat.unwrap().path;

    let elsewhere = f.assistant("Elsewhere", Limits { servers: Some(vec!["another".into()]), ..Limits::default() });
    assert!(f.ask_as::<Overview>(&elsewhere, AgentRequest::Overview).unwrap().sessions.is_empty());
    assert!(f.ask_as::<ActionResult>(&elsewhere, f.run_request("pwd")).is_err());

    let web = f.assistant("Web", Limits { servers: Some(vec![id]), folders: vec![www.clone()], ..Limits::default() });
    let files = |file| f.ask_as::<FileReply>(&web, AgentRequest::Files { session_id: f.live.id, file, reason: None });
    let read = |path: &str| files(FileOp::Read { path: path.into(), first_line: None, max_lines: None });
    assert_eq!(read("www/a.txt").unwrap().text.unwrap().content, "inside\n");
    for path in ["b.txt", "www/../b.txt", "/etc/passwd", "www-other", "."] {
        assert!(read(path).unwrap_err().contains("outside the folders"), "{path}");
    }
    assert!(files(FileOp::Copy { from: "b.txt".into(), to: "www/b.txt".into() }).unwrap_err().contains("outside"));
    assert_eq!(f.ask_as::<ActionResult>(&web, AgentRequest::Run { session_id: f.live.id, command: "ls".into(), timeout_seconds: None, wait_seconds: Some(0), reason: None, ask_first: false }).unwrap().status,
        ActionState::PendingApproval, "a command could reach other folders");
    assert_eq!(f.last_step().agent, "Web (mcp:test)", "the person sees the name they gave");

    // One assistant does not see what another one does.
    let done = f.run("pwd", 20).unwrap();
    let look = AgentRequest::GetAction { action_id: done.action_id.clone().unwrap(), wait_seconds: None };
    assert!(f.ask_as::<ActionResult>(&web, look.clone()).unwrap_err().contains("no such action"));
    f.ask::<ActionResult>(look).unwrap();

    // A smaller right of the token wins over the server, and the other way round.
    let reader = f.assistant("Reader", Limits { level: AgentAccess::Read, ..Limits::default() });
    assert!(f.ask_as::<ActionResult>(&reader, f.run_request("touch x")).is_err());
    f.ask_as::<ActionResult>(&reader, f.run_request("pwd")).unwrap();
}

#[test]
fn a_permission_ends_by_itself_and_stops_what_is_open() {
    let Some(f) = Fixture::new() else { return };
    let token = f.core.add_assistant("Guest", Limits::default()).unwrap();
    let guest = f.core.token_holder(&token).unwrap();
    assert!(!std::fs::read_to_string(f.core.paths.assistants()).unwrap().contains(token.as_str()), "the token is not kept");
    let waiting: ActionResult = f.ask_as(&guest, f.run_request("rm -rf /srv/x")).unwrap();
    assert_eq!(waiting.status, ActionState::PendingApproval);

    f.core.limit_assistant(Some(&guest), Limits { expires_at: Some(1), ..Limits::default() }).unwrap();
    assert_eq!(f.core.token_holder(&token), None);
    assert!(f.ask_as::<Overview>(&guest, AgentRequest::Overview).unwrap_err().contains("has ended"));
    assert!(f.core.pending_agent_actions().is_empty(), "what waited is withdrawn");
    assert!(f.core.approve_agent_action(waiting.action_id.as_deref().unwrap()).is_err());

    f.core.limit_assistant(Some(&guest), Limits::default()).unwrap();
    f.ask_as::<Overview>(&guest, AgentRequest::Overview).unwrap();
    f.core.remove_assistant(&guest).unwrap();
    assert_eq!(f.core.token_holder(&token), None);
    assert!(f.ask_as::<Overview>(&guest, AgentRequest::Overview).unwrap_err().contains("taken back"));
}

#[test]
fn unreadable_limits_close_the_door() {
    let (dir, core, _events, _rt) = new_core();
    let path = core.paths.assistants();
    drop(core);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{ broken").unwrap();
    assert!(super::agent_access::Assistants::load(&path).is_err());
    assert_eq!(super::agent_access::Assistants::closed().common.level, AgentAccess::Hidden);
    drop(dir);
}

#[test]
fn secrets_do_not_reach_the_agent_and_are_not_overwritten() {
    let Some(f) = Fixture::new() else { return };
    let file = f.home().join("app.conf");
    std::fs::write(&file, "port = 80\npassword = Hunter2x\n").unwrap();
    let shown = f.files(FileOp::Read { path: "app.conf".into(), first_line: None, max_lines: None }).unwrap().text.unwrap();
    assert_eq!(shown.content, "port = 80\npassword = [hidden-by-Shibboleet]\n");
    assert!(!f.run("cat app.conf", 20).unwrap().output.unwrap().contains("Hunter2x"));
    let look = |wait_for: Option<&str>| f.ask::<TerminalText>(AgentRequest::ReadTerminal {
        session_id: f.live.id, view: TerminalView::History, lines: None, after: None, wait_for: wait_for.map(Into::into), wait_seconds: Some(1),
    }).unwrap();
    assert!(!look(None).text.contains("Hunter2x"));
    assert_eq!(look(Some("Hunter")).found, Some(false), "waiting for a text does not tell what is hidden");

    assert!(f.files(write("app.conf", &shown.content, true)).unwrap_err().contains("would destroy the secret"));
    let asked = f.change(edit("app.conf", "port = 80", "port = 81"));
    f.approve(&asked);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "port = 81\npassword = Hunter2x\n");

    // Files that hold nothing but secrets are asked about, also as a download.
    std::fs::write(f.home().join(".env"), "A=1\n").unwrap();
    assert!(f.files(FileOp::Read { path: ".env".into(), first_line: None, max_lines: None }).unwrap_err().contains("administrator's decision"));
    assert_eq!(f.run("cat .env", 0).unwrap().status, ActionState::PendingApproval);
    let fetched = f.change(FileOp::Download { remote_path: ".env".into(), local_path: None });
    assert_eq!(fetched.status, ActionState::PendingApproval);
}

#[test]
fn a_server_started_for_one_profile_reaches_no_other() {
    let Some(f) = Fixture::new() else { return };
    let within = |profile: &str, request: AgentRequest| AgentRequest::Within { profile: profile.into(), request: Box::new(request) };
    let sessions = |profile: &str| f.ask::<Overview>(within(profile, AgentRequest::Overview)).unwrap().sessions.len();
    assert_eq!((sessions("site"), sessions("other")), (1, 0));
    f.ask::<ActionResult>(within("site", f.run_request("pwd"))).unwrap();
    assert!(f.ask::<ActionResult>(within("other", f.run_request("pwd"))).is_err());
    assert!(f.ask::<ConnectResult>(within("other", AgentRequest::Connect { profile: "site".into(), wait_seconds: None })).is_err());
    assert_eq!(f.ask::<Overview>(within("other", within("site", AgentRequest::Overview))).unwrap().sessions.len(), 0, "limits add up");
}

#[test]
fn the_saved_sudo_password_is_used_but_never_shown() {
    let Some(f) = Fixture::new() else { return };
    use ssh_transport::testing::{install_sudo, SUDO_PASSWORD};
    let _sudo = install_sudo(&f.home());
    let overview = || f.ask::<Overview>(AgentRequest::Overview).unwrap().sessions.remove(0);
    assert!(!overview().sudo_ready);
    f.core.set_sudo_password("site", SUDO_PASSWORD).unwrap();
    assert!(overview().sudo_ready);

    let (code, output) = f.allow("printf '[%s]\\n' \"$(sudo printenv ROOT)\" \"$ROOT\"; ls bin; printenv PATH");
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!((code, &lines[..3]), (Some(0), &["[yes]", "[]", "sudo"][..]), "only sudo is root, and it leaves no permission: {output}");
    assert!(lines[3].contains("/.brossh-") && !f.core.existing_agent_terminal(f.live.id).unwrap().screen_text().contains(SUDO_PASSWORD));
    let (_, path) = f.allow("printenv PATH");
    assert!(!path.contains(".brossh-"), "{path}");

    f.core.set_sudo_password("site", "mistyped").unwrap();
    let refused = f.approve(&f.run("echo first; sudo touch x", 0).unwrap());
    let text = serde_json::to_string(&refused).unwrap();
    assert!(text.contains("refused the saved password") && !text.contains("mistyped"), "{text}");
    // The next command does not try it again.
    let text = serde_json::to_string(&f.approve(&f.run("sudo touch x", 0).unwrap())).unwrap();
    assert!(text.contains("refused the saved password"), "{text}");
    assert_eq!(std::fs::read_to_string(f.home().join("bin/sudo-tries")).unwrap(), "wrong\n", "an account can be locked after some");

    let mut renamed = f.live.profile.clone();
    renamed.name = "shop".into();
    f.core.save_profile(renamed, None, Some("site")).unwrap();
    assert!(f.core.has_sudo_password("shop"), "the password belongs to the profile, not to its name");
    f.core.set_sudo_password("shop", "").unwrap();
    assert!(!f.core.has_sudo_password("shop"));
}

/// A server whose sudo password is saved.
fn with_sudo() -> Option<(Fixture, std::sync::MutexGuard<'static, ()>)> {
    let f = Fixture::new()?;
    let sudo = ssh_transport::testing::install_sudo(&f.home());
    f.core.set_sudo_password("site", ssh_transport::testing::SUDO_PASSWORD).unwrap();
    f.core.keep_full_log(true);
    // As on nearly every server. sudo lets the language through.
    f.allow("export LANG=C.UTF-8; mkdir -p out && cd out");
    Some((f, sudo))
}

#[test]
fn a_command_with_sudo_runs_as_one_command_and_as_it_was_written() {
    let Some((f, _sudo)) = with_sudo() else { return };
    // One decision for all of it, in the order in which it is written.
    let (code, output) = f.allow("echo built >app && sudo sh -c 'echo \"root=$ROOT\" >>app; exit 7'; echo \"code $?\"; cat app; (exit 3)");
    assert_eq!((code, output.as_str()), (Some(3), "code 7\nbuilt\nroot=yes\n"));
    let (code, output) = f.allow("for n in 1 2; do sudo echo \"n$n\"; done; printf 'a\\nb\\n' | sudo tee -a list | tail -1; sudo tee conf <<EOF >/dev/null\nport=$((79 + 1))\nEOF\ncat conf; sudo sh -c 'echo bad >&2; echo good' 2>err; echo \"err: $(cat err)\"");
    assert_eq!((code, output.as_str()), (Some(0), "n1\nn2\nb\nport=80\ngood\nerr: bad\n"));
    assert_eq!(std::fs::read_to_string(f.home().join("out/list")).unwrap(), "a\nb\n");
    // Afterwards sudo is again what it was in this terminal: nothing.
    let (_, output) = f.allow("type sudo; printenv PATH; echo \"[${__brossh_own-}]\"");
    assert!(output.contains("sudo: not found") && !output.contains(".brossh-") && output.ends_with("[]\n"), "{output}");
}

#[test]
fn programs_that_start_sudo_and_large_outputs_work_too() {
    let Some((f, _sudo)) = with_sudo() else { return };
    let (code, output) = f.allow("timeout 20 sudo printenv ROOT; echo a b | xargs sudo echo by; sh -c 'sudo printenv ROOT'; sudo head -c 200000 /dev/zero | wc -c; sudo -v && sudo -k && echo fine; mkdir -p sub; (cd sub && sudo touch here); sh <<'EOF'\nsudo touch sub/there\nEOF\nls -1 sub");
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    assert_eq!((code, lines), (Some(0), vec!["yes", "by a b", "yes", "200000", "fine", "here", "there"]), "{output}");
}

#[test]
fn a_program_gets_no_more_rights_than_the_command_says() {
    let Some((f, _sudo)) = with_sudo() else { return };
    std::fs::write(f.home().join("out/tool"), "#!/bin/sh\nsudo mkdir made-by-tool\necho \"tool: $?\"\nsudo echo once\nsudo echo once\nexec sudo touch other\n").unwrap();
    let (_, output) = f.allow("n=mine; sh ./tool; sudo echo once; sudo touch \"$n\"; ls -1");
    assert!(!output.contains("made-by-tool\n") && output.contains("tool: 1\n"), "{output}");
    assert!(output.contains("Shibboleet: the command that was allowed has no \"sudo mkdir made-by-tool\". Send that as a command of its own. This call of sudo was not run"), "{output}");
    // Only the shell puts values into its calls, also if a program takes the place of a child of the shell.
    assert!(output.contains("Shibboleet: \"sudo touch other\" was called by another program") && output.contains("\nmine\n") && !output.contains("\nother\n"), "{output}");
}

#[test]
fn a_script_behind_another_doubt_keeps_its_sudo() {
    // The SFTP server of Windows names folders differently than the shell, and then no script is
    // found. The one of Git does not, but all tests of a process have the same.
    const GIT: &str = r"C:\Program Files\Git\usr\lib\ssh\sftp-server.exe";
    const CHOICE: &str = "BROSSH_SFTP_SERVER";
    if cfg!(windows) && std::env::var_os(CHOICE).is_none() {
        if !std::path::Path::new(GIT).is_file() { eprintln!("skipped: no sftp-server of Git"); return; }
        let name = std::thread::current().name().unwrap().to_owned();
        let done = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", &name]).env(CHOICE, GIT).output().unwrap();
        assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
        return;
    }
    let Some(f) = Fixture::new() else { return };
    let _sudo = ssh_transport::testing::install_sudo(&f.home());
    f.core.set_sudo_password("site", ssh_transport::testing::SUDO_PASSWORD).unwrap();
    std::fs::create_dir(f.home().join("out")).unwrap();
    let write = |text: &str| std::fs::write(f.home().join("out/deploy"), text).unwrap();
    write("#!/bin/sh\nn=by-script\nsudo mkdir \"$n\"\nsudo echo from the script\n");
    // This is the first command of the terminal, and nobody has said yet where that is.
    let asked = f.run("cd out && sudo mkdir first && sh ./deploy; ls -1", 0).unwrap();
    let why = f.core.pending_agent_actions().pop().unwrap().reason;
    assert!(why.contains("./deploy calls \"sudo mkdir $n\", \"sudo echo from the script\""), "{why}");
    // The tab is drawn while the person thinks, and shows the folder in its own way.
    *lock(&f.core.existing_agent_terminal(f.live.id).unwrap().folder) = Some("~".into());
    let done = f.approve(&asked);
    assert_eq!(done.output.as_deref(), Some("from the script\nby-script\ndeploy\nfirst\n"), "{done:?}");
    // A request over the control connection says the same.
    let command = api::AgentAction::Command { command: "sh ./deploy".into() };
    let asked = f.rt.block_on(f.core.propose_checked(f.live.id, command, "x".into(), None)).unwrap();
    assert!(asked.reason.contains("./deploy calls \"sudo mkdir $n\""), "{}", asked.reason);
    f.core.reject_agent_action(&asked.action_id, String::new()).unwrap();
    // A script can also come with the command, and lie where only the text says.
    let (_, output) = f.allow("N=new; mkdir -p \"$N\"; cat > $N/x.sh <<'EOF'\nn=by-new\nsudo mkdir \"$n\"\nEOF\n(cd $N && sh ./x.sh && ls -1)");
    assert_eq!(output, "by-new\nx.sh\n");
    // The person decided about what root runs, and not about what was put there later.
    let asked = f.run("sudo sh ./deploy", 0).unwrap();
    write("#!/bin/sh\necho changed\n");
    let text = serde_json::to_string(&f.approve(&asked)).unwrap();
    assert!(text.contains("a script changed since the administrator decided"), "{text}");
}

#[test]
fn a_signal_reaches_the_program_that_sudo_started() {
    let Some((f, _sudo)) = with_sudo() else { return };
    let write = |name: &str, text: &str| std::fs::write(f.home().join("out").join(name), text).unwrap();
    write("holds", "trap 'echo the summary; exit 3' TERM\nsleep 30 & wait\n");
    write("beats", "while [ -e beats ]; do echo >>counted; sleep 1; done\n");
    // What pkill -f does: it looks for a word among those of all programs.
    write("end", "for p in /proc/[0-9]*; do [ \"$p\" = /proc/$$ ] || case $(tr '\\0' ' ' <$p/cmdline) in *\"$1\"*) kill ${p#/proc/};; esac; done 2>/dev/null; exit 0\n");
    let (_, output) = f.allow("timeout 6 sudo sh ./holds; echo \"code $?\"");
    assert_eq!(output, "the summary\ncode 124\n");
    let (_, output) = f.allow(&format!("sudo sh ./end app-{}; echo \"goes on $?\"", crate::shell_cwd::nonce()));
    assert!(output.ends_with("goes on 0\n"), "{output}");
    // A list in the background ends at once, and takes the program with it.
    let (_, output) = f.allow("(sudo sh ./beats; echo no) & p=$!; sleep 2; sudo kill $p; sleep 3; n=$(wc -l <counted); sleep 3; echo; echo \"$n $(wc -l <counted)\"");
    let counts: Vec<&str> = output.trim_end().lines().last().unwrap().split(' ').collect();
    assert!(counts.len() == 2 && counts[0] == counts[1] && counts[0] != "0", "{output}");
}

#[test]
fn a_background_number_stands_for_the_program_of_sudo() {
    let Some((f, _sudo)) = with_sudo() else { return };
    // $! is a copy of the shell that waits for the program, or for another shell the caller, and never
    // the program itself. That gets the signal, and "wait" waits until it has really ended.
    std::fs::write(f.home().join("out/serves"), "trap 'echo reloaded; : >reloaded' USR1\ntrap 'sleep 1; echo closed; exit 5' INT TERM\n: >up\nwhile :; do sleep 0.2; done\n").unwrap();
    let run = "rm -f up reloaded; sudo sh ./serves & p=$!; until [ -e up ]; do sleep 0.1; done; sudo kill -USR1 $p; until [ -e reloaded ]; do sleep 0.1; done; sudo kill -s SIGINT $p; wait $p; echo \"code $?\"";
    for command in [run.to_owned(), format!("sh -c '{run}'")] {
        let (_, output) = f.allow(&command);
        let told: Vec<&str> = output.lines().map(str::trim).filter(|line| ["reloaded", "closed", "code 5"].contains(line)).collect();
        assert_eq!(told, ["reloaded", "closed", "code 5"], "{command}: {output}");
    }
    // The signal can also come with a later command.
    f.allow("rm -f up; sudo sh ./serves >told 2>&1 & echo $! >number; until [ -e up ]; do sleep 0.1; done");
    let (_, output) = f.allow("sudo kill $(cat number) 999999; wait $(cat number); echo \"code $?\"; cat told; sudo printf %s 'two\nlines'; echo");
    assert!(output.ends_with("code 5\nclosed\ntwo\nlines\n") && output.contains("999999"), "{output}");
}

#[test]
fn a_signal_finds_its_program_when_the_helper_has_gone() {
    let Some((f, _sudo)) = with_sudo() else { return };
    std::fs::write(f.home().join("out/serves"), "trap 'echo reloaded; : >reloaded' HUP\ntrap 'echo closed; exit 5' TERM\n: >up\nwhile :; do sleep 0.2; done\n").unwrap();
    f.allow("sudo sh ./serves >told 2>&1 & echo $! >number; until [ -e up ]; do sleep 0.1; done");
    // Each helper keeps a channel, so with two newer ones the first ends.
    for _ in 0..2 { f.allow("sudo sleep 45 &"); }
    let (_, output) = f.allow("until ls -d /tmp/.brossh-*/job; do sleep 0.3; done >/dev/null 2>&1; sudo kill -HUP $(cat number); until [ -e reloaded ]; do sleep 0.1; done; rm reloaded; echo; cat told");
    assert!(output.ends_with("\nreloaded\n"), "{output}");
    // A terminal that closes does this. The number is that of a shell that has ended then, and the
    // program did not mind.
    let (_, output) = f.allow("kill -HUP %1; until [ -e reloaded ]; do sleep 0.1; done; sleep 3; kill -0 $(cat number) || echo ended; sudo kill $(cat number); until grep closed told; do sleep 0.1; done");
    assert!(output.contains("ended\n") && output.ends_with("closed\n"), "{output}");
}

#[test]
fn odd_inputs_and_outputs_work_as_with_the_usual_sudo() {
    let Some((f, _sudo)) = with_sudo() else { return };
    let (_, output) = f.allow("LC_ALL=C sudo printenv LC_ALL; sudo od -An -tx1 -N2 </dev/zero; sudo echo no input <&-; sudo echo lost >/dev/full; echo \"code $?\"; (sudo sh -c 'echo from $0; : >said' me &); until [ -e said ]; do sleep 0.2; done; sleep 1");
    for wanted in ["C\n 00 00\nno input\n", "\ncode 1\n", "from me\n"] { assert!(output.contains(wanted), "{wanted:?}: {output}"); }
    let (_, output) = f.allow("(mkdir gone && cd gone && rmdir ../gone && sudo echo still here); sudo apt-get-of-another-system install x; echo \"code $?\"");
    assert!(output.contains("still here\n") && output.ends_with("sudo: apt-get-of-another-system: command not found\ncode 1\n"), "{output}");
}

#[test]
fn nohup_writes_into_its_file_as_with_the_usual_sudo() {
    let Some((f, _sudo)) = with_sudo() else { return };
    let (_, output) = f.allow("sudo nohup sh -c 'echo served; echo failed >&2' & wait; echo; cat nohup.out; sudo nohup sh -c 'echo apart' >apart 2>&1; cat apart; sudo nohup sh -c 'echo both >&2' >both; cat both");
    assert!(output.contains("appending output to 'nohup.out'\n") && output.contains("\nserved\nfailed\napart\n") && output.ends_with("\nboth\n"), "{output}");
    // As another user it cannot do that here, and says so. In the text for a shell it can go anywhere.
    let (_, output) = f.allow("sudo -u app nohup echo said; sudo -u app sh -c ': nohup ./x >log'");
    assert!(output.contains("said\n") && output.matches("writes no nohup.out").count() == 1, "{output}");
}

#[test]
fn the_log_says_why_there_is_no_way_to_root_but_not_the_password() {
    let Some((f, _sudo)) = with_sudo() else { return };
    // As with a terminal in between, which repeats what it gets.
    std::fs::write(f.home().join("bin/sudo"), "#!/bin/sh\nwhile [ \"$1\" != -p ]; do shift; done\nprintf '%s' \"$2\"\nread -r answer\necho \"$answer\"\necho 'ann may not run sudo on site.'\nexit 1\n").unwrap();
    assert_eq!(f.allow("sudo true 2>/dev/null || echo as usual").1, "as usual\n");
    let noted = f.noted_about_sudo();
    assert!(noted.contains("no_way_to_root") && noted.contains("ann may not run sudo on site."), "{noted}");
    assert!(!noted.contains(ssh_transport::testing::SUDO_PASSWORD), "{noted}");
}

#[test]
fn a_command_does_not_wait_for_a_password_that_nobody_types() {
    let Some((f, _sudo)) = with_sudo() else { return };
    let started = Instant::now();
    let done = serde_json::to_string(&f.run("printf '[sudo] password for ann: '; sleep 50", 40).unwrap()).unwrap();
    assert!(done.contains("nobody typed it") && started.elapsed() < Duration::from_secs(25), "{done}");
    assert_eq!(f.allow("echo next").1, "next\n");
}

#[test]
fn commands_sent_together_right_after_the_start_know_their_folder() {
    let Some(f) = Fixture::new() else { return };
    let all_run = |names: [&str; 3]| {
        let sent = names.map(|name| {
            let core = f.core.clone();
            let request = AgentRequest::Run { session_id: f.live.id, command: format!("mkdir {name}"), timeout_seconds: None, wait_seconds: Some(0), reason: None, ask_first: false };
            f.rt.spawn(async move { as_client_from("test", Origin::mcp("test"), core.execute(Command::Agent { request })).await })
        });
        let asked = sent.map(|task| serde_json::from_value::<ActionResult>(f.rt.block_on(task).unwrap().unwrap().unwrap().data.unwrap()).unwrap());
        for asked in asked {
            assert_ne!(asked.status, ActionState::PendingApproval, "in a known folder there is nothing to ask: {asked:?}");
            assert_eq!(f.wait(&asked).exit_code, Some(0), "{asked:?}");
        }
    };
    all_run(["one", "two", "three"]);
    // After somebody typed only the shell knows where it is.
    f.types("cd one");
    all_run(["four", "five", "six"]);
    assert!(f.home().join("one/six").exists());
}

#[test]
fn a_device_that_does_not_understand_brossh_leaves_the_terminal_free() {
    let Some(f) = Fixture::new() else { return };
    assert_eq!(f.allow("echo first").1, "first\n");
    std::fs::write(f.home().join("device"), "trap echo INT\nwhile :; do printf 'admin@device:~$ '; read -r line || continue; [ \"$line\" != exit ] || exit 0; echo '% unknown command'; done\n").unwrap();
    f.types("sh ./device");
    let terminal = f.core.existing_agent_terminal(f.live.id).unwrap();
    f.until("the prompt of the device", || terminal.screen_text().contains("admin@device") && terminal.agent.ready());
    let done = serde_json::to_string(&f.run("pwd", 50).unwrap()).unwrap();
    assert!(done.contains("got no answer") && done.contains("write_terminal"), "{done}");
    f.until("nothing is running", || terminal.agent.ready());
    f.types("exit");
    assert_eq!(f.allow("echo back").1, "back\n");
}

#[test]
fn a_question_says_everything_but_is_never_too_long() {
    use super::agent_requests::question;
    assert_eq!(question("", ["a".to_owned()]), "Shibboleet safety check: a");
    assert_eq!(question("why", ["a".to_owned(), "b".to_owned()]), "why\nShibboleet safety check: a. b");
    assert_eq!(question("Shibboleet safety check: a", ["b".to_owned()]), "Shibboleet safety check: a. b");
    let long = question(&"я".repeat(2000), ["a".repeat(5000), "b".repeat(5000)]);
    assert!(long.len() <= 4096 && long.starts_with("яяя") && long.matches("(this was longer)").count() == 3 && long.contains("\nShibboleet safety check: aaa") && long.contains(". bbb"), "{}", long.len());
    assert_eq!(question(&"я".repeat(2000), []).len(), 4000);
}

#[test]
fn sudo_in_the_background_is_answered_after_the_command() {
    let Some((f, _sudo)) = with_sudo() else { return };
    let (code, _) = f.allow("(sleep 1; sudo touch late) >/dev/null 2>&1 & sudo touch now & echo started");
    assert_eq!(code, Some(0));
    f.until("both ran", || f.home().join("out/now").exists() && f.home().join("out/late").exists());
    // Nothing is kept open longer than that.
    f.until("the way is closed", || lock(&f.core.agent_control).doors[&f.live.id].iter().all(|door| door.is_cancelled()));
}

#[test]
fn a_stopped_command_takes_its_root_programs_with_it() {
    let Some((f, _sudo)) = with_sudo() else { return };
    let asked = f.run("sudo sh -c 'echo $$ >pid; sleep 50; echo no >late'; echo never", 0).unwrap();
    f.core.approve_agent_action(asked.action_id.as_deref().unwrap()).unwrap();
    f.until("it runs", || std::fs::read_to_string(f.home().join("out/pid")).is_ok_and(|pid| pid.ends_with('\n')));
    let stopped: ActionResult = f.ask(AgentRequest::CancelAction { action_id: asked.action_id.unwrap() }).unwrap();
    assert_eq!(stopped.status, ActionState::Cancelled, "{stopped:?}");
    f.until("the prompt", || f.core.existing_agent_terminal(f.live.id).unwrap().agent.ready());
    let (_, output) = f.allow("for n in 1 2 3 4 5 6 7 8 9; do kill -0 \"$(cat pid)\" 2>/dev/null || break; sleep 1; done; kill -0 \"$(cat pid)\" 2>/dev/null || echo gone; printenv PATH; pwd");
    assert!(output.starts_with("gone\n") && !output.contains(".brossh-") && output.ends_with("/out\n"), "{output}");
}

#[test]
fn files_opened_as_administrator_use_the_saved_password() {
    let Some(f) = Fixture::new() else { return };
    use crate::transfers::{Direction, IfExists, JobState};
    let _sudo = ssh_transport::testing::install_sudo(&f.home());
    f.core.set_sudo_password("site", "mistyped").unwrap();
    let (_, session) = f.core.open_as_root(f.live.id).unwrap();
    assert!(f.rt.block_on(session.sftp()).is_err(), "a wrong password opens nothing");

    f.core.set_sudo_password("site", ssh_transport::testing::SUDO_PASSWORD).unwrap();
    let (id, session) = f.core.open_as_root(f.live.id).unwrap();
    assert!(sudo::is_root_id(id) && f.core.session(id).unwrap().id == f.live.id);
    assert!(f.rt.block_on(session.sftp()).is_ok());
    let local = f.dir.path().join("up.txt");
    std::fs::write(&local, "from above").unwrap();
    let queue = f.core.transfers();
    let job = queue.enqueue(id, Direction::Upload, local, "up.txt".into(), IfExists::Overwrite, false);
    f.until("uploaded", || queue.jobs().iter().any(|j| j.id == job && j.state == JobState::Done));
    let file = queue.jobs().into_iter().find(|j| j.id == job).unwrap();
    assert_eq!(sudo::server_title(&file.server), "site (administrator)");

    let edited = f.home().join("root.conf");
    std::fs::write(&edited, "a=1").unwrap();
    let copy = f.rt.block_on(crate::remote_edit::open(&session, &f.dir.path().join("edit"), 1, "root.conf", "x", true, Arc::new(|_| {}))).unwrap();
    assert!(copy.is_root());
    std::fs::write(&copy.local_path, "a=22").unwrap();
    f.until("saved", || std::fs::read_to_string(&edited).is_ok_and(|text| text == "a=22"));
}

#[test]
fn an_edited_file_keeps_the_line_endings_of_linux() {
    let Some(f) = Fixture::new() else { return };
    for (name, before, saved, after) in [
        ("job", "#!/bin/sh\nls\n", "#!/bin/sh\r\nls -l\r\n", "#!/bin/sh\nls -l\n"),
        ("nginx.conf", "a;\nb;\n", "a;\r\nc;\r\n", "a;\nc;\n"),
        ("win.ini", "a=1\r\n", "a=2\r\nb=3\r\n", "a=2\r\nb=3\r\n"),
    ] {
        let there = f.home().join(name);
        std::fs::write(&there, before).unwrap();
        let copy = f.rt.block_on(crate::remote_edit::open(&f.live.session, &f.dir.path().join("edit"), 1, name, "x", true, Arc::new(|_| {}))).unwrap();
        std::fs::write(&copy.local_path, saved).unwrap();
        f.until(name, || std::fs::read_to_string(&there).is_ok_and(|text| text == after));
    }
    std::fs::write(f.home().join("old.txt"), "a\r\nb\r\n").unwrap();
    f.rt.block_on(async {
        let sftp = Arc::new(f.live.session.sftp().await.unwrap());
        assert!(crate::transfers::correct_on_server(&sftp, "old.txt").await.unwrap());
        assert!(!crate::transfers::correct_on_server(&sftp, "old.txt").await.unwrap());
    });
    assert_eq!(std::fs::read(f.home().join("old.txt")).unwrap(), b"a\nb\n");

    let mut asked = f.change(write("run.sh", "#!/bin/sh\r\nid\r\n", false));
    if asked.status == ActionState::PendingApproval { asked = f.approve(&asked); }
    assert_eq!(asked.status, ActionState::Completed);
    assert_eq!(std::fs::read(f.home().join("run.sh")).unwrap(), b"#!/bin/sh\nid\n");
}

#[test]
fn code_written_in_one_command_is_known_to_the_next_one() {
    let Some(f) = Fixture::new() else { return };
    let writes = |text: &str| {
        let done = f.run(&format!("cat > a.test.js <<'EOF'\n{text}\nEOF"), 10).unwrap();
        assert_eq!(done.status, ActionState::Completed, "to write it needs no decision: {:?}", f.core.pending_agent_actions().into_iter().map(|a| a.reason).collect::<Vec<_>>());
    };
    let reason = |command: &str| {
        let id = f.run(command, 0).unwrap().action_id.unwrap();
        let reason = f.core.pending_agent_actions().into_iter().find(|a| a.action_id == id).expect("it waits").reason;
        f.core.reject_agent_action(&id, String::new()).unwrap();
        reason
    };
    assert_eq!(f.run("mkdir -p made && cd made", 10).unwrap().status, ActionState::Completed);
    // The SFTP server of this fixture can have other names for it.
    let folder = f.core.folder_of_agent(&f.live).expect("a known folder");
    lock(&f.core.agent_control).folders.insert(f.live.id, vec![folder]);
    writes("require('child_process').execSync('ls')");
    let said = reason("npm test");
    assert!(said.contains("a.test.js, which was written in this session, and the code uses child_process"), "{said}");
    writes("test('adds', () => expect(1 + 1).toBe(2))");
    let said = reason("npm test");
    assert!(!said.contains("a.test.js"), "{said}");
}

#[test]
fn a_recorded_session_is_written_to_a_file() {
    let Some(f) = Fixture::new() else { return };
    let folder = crate::record::folder_of(&f.core.paths.recordings(), "site");
    f.until("the prompt", || f.core.existing_agent_terminal(f.live.id).is_some_and(|t| t.agent.ready()));
    let _ = f.run("echo TOKEN=abc123secret done", 10);
    let text = || std::fs::read_dir(&folder).ok().and_then(|mut d| d.next()).and_then(|e| std::fs::read_to_string(e.ok()?.path()).ok()).unwrap_or_default();
    f.until("written", || text().contains("TOKEN=***"));
    assert!(!text().contains("abc123secret"), "{}", text());
}

#[test]
fn the_shell_follows_the_rules_of_the_file_tools() {
    let Some(f) = Fixture::new() else { return };
    let home = f.home();
    std::fs::write(home.join("look.sh"), "ls\n").unwrap();
    let folder = f.run("pwd -P", 10).unwrap();
    assert_eq!(folder.status, ActionState::Completed, "{folder:?}");

    // The shell and the SFTP server of this fixture name folders differently, so a script
    // cannot be found here; what is not seen does not run. `ordinary` tests what is in it.
    assert_eq!(f.run("bash look.sh", 0).unwrap().status, ActionState::PendingApproval);
    let asked = f.core.pending_agent_actions().pop().unwrap();
    assert!(asked.reason.contains("look.sh is a script"), "{}", asked.reason);

    // An unknown program can be allowed until the session ends.
    let unknown = f.run("brossh_no_such_tool --version2", 0).unwrap();
    assert_eq!(unknown.status, ActionState::PendingApproval);
    assert_eq!(f.core.action_program(unknown.action_id.as_deref().unwrap()).as_deref(), Some("brossh_no_such_tool"));
    f.core.allow_agent_program(f.live.id, "brossh_no_such_tool");
    assert_eq!(f.run("brossh_no_such_tool --version2", 10).unwrap().status, ActionState::Completed);
    f.core.forbid_agent_program(f.live.id, "brossh_no_such_tool");
    assert_eq!(f.run("brossh_no_such_tool --version2", 0).unwrap().status, ActionState::PendingApproval);

    // The folder of the shell is known after every command.
    assert_eq!(f.run("cd /etc", 10).unwrap().status, ActionState::Completed);
    assert_eq!(f.run("echo x > brossh-test", 0).unwrap().status, ActionState::PendingApproval);
    assert_eq!(f.run("echo x > /tmp/brossh-test-$$; rm /tmp/brossh-test-$$", 10).unwrap().status, ActionState::Completed);
}

#[test]
#[ignore]
fn tmp_vm() {
    let (port, user, file) = (std::env::var("VMPORT").unwrap(), std::env::var("VMUSER").unwrap(), std::env::var("VMLIST").unwrap());
    let vm = std::env::var("VMDIR").unwrap();
    let (dir, core, events, rt) = new_core();
    core.unlock(b"agent-tests").unwrap();
    core.set_interactive(true);
    let mut p = profile("site");
    p.port = port.parse().unwrap();
    p.user = user;
    let pw = std::fs::read_to_string(format!("{vm}/pw")).unwrap();
    core.save_profile(p, Some(&pw), None).unwrap();
    let live = rt.block_on(core.login("site", Some(ssh_transport::HostKeyPolicy::TrustOnFirstUse))).unwrap();
    let mut tab = TerminalTab::open(rt.handle(), egui::Context::default(), live.session.clone(), live.id,
        "site".into(), "xterm", 100, 30, vault_core::TerminalTabPreferences { recording: true, ..Default::default() },
        Some(live.transcript.clone()), Box::new(|r| r.unwrap()), Arc::new(crate::terminal::BroadcastInput::new(&core)), vec![], None).unwrap();
    tab.register(&core);
    let f = Fixture { dir, core, rt, live, _tab: tab, events };
    if std::env::var("VMSUDO").is_ok() { f.core.set_sudo_password("site", &pw).unwrap(); }
    std::thread::sleep(Duration::from_secs(2));
    for line in std::fs::read_to_string(file).unwrap().lines().filter(|l| !l.is_empty() && !l.starts_with("# ")) {
        let (approve, line) = line.strip_prefix("+ ").map_or((false, line), |l| (true, l));
        let command = line.replace("\\n", "\n");
        let mut r = match f.run(&command, 1) { Ok(r) if r.status == ActionState::Running => f.wait(&r), Ok(r) => r, Err(e) => { println!("ERR  {line} => {e}"); continue } };
        let mut mark = "RAN ";
        if r.status == ActionState::PendingApproval {
            let why = f.core.pending_agent_actions().pop().map(|a| a.reason.replace("Shibboleet safety check: ", "")).unwrap_or_default();
            println!("ASK  {line} => {why}");
            if !approve { f.core.reject_agent_action(r.action_id.as_deref().unwrap(), String::new()).unwrap(); continue; }
            r = f.approve(&r); mark = "  -> ";
        }
        let text = format!("{:?}", r.output.as_ref().map(|t| t.chars().take(230).collect::<String>()));
        println!("{mark} {line} => {:?} {:?} {text}", r.status, r.exit_code);
    }
}

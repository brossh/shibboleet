    use super::*;
    use crate::paths::Paths;
    use brossh_control::ControlTarget;

    #[test]
    fn cd_command_quotes_remote_paths() {
        assert_eq!(cd_command("/a b/o'ne"), "cd '/a b/o'\\''ne'");
        assert_eq!(cd_command("/"), "cd '/'");
    }

    fn split_serial(text: &str) -> Option<(String, String)> {
        split_serial_paste(text)
    }

    fn pair(device: &str, config: &str) -> Option<(String, String)> {
        Some((device.into(), config.into()))
    }

    #[test]
    fn serial_paste_splits_device_and_config() {
        assert_eq!(split_serial_paste("/dev/ttyUSB0,115200,8,N,1"), pair("/dev/ttyUSB0", "115200,8,N,1"));
        assert_eq!(split_serial_paste(" COM3 , 9600 "), pair("COM3", "9600"));
        assert_eq!(split_serial_paste("/dev/ttyUSB0"), None);
        assert_eq!(split_serial_paste(",9600"), None);
        assert_eq!(split_serial_paste("COM3,"), None);
        assert_eq!(split_serial_paste("hello world, again"), None);
    }

    #[test]
    fn serial_paste_reads_terminal_program_commands() {
        assert_eq!(split_serial("screen /dev/ttyUSB0 115200"), pair("/dev/ttyUSB0", "115200"));
        assert_eq!(split_serial("COM3 115200 8N1"), pair("COM3", "115200,8,N,1"));
        assert_eq!(split_serial("screen /dev/ttyS0 9600,cs8"), pair("/dev/ttyS0", "9600"));
        assert_eq!(split_serial("minicom -D /dev/ttyACM0 -b 57600"), pair("/dev/ttyACM0", "57600"));
        assert_eq!(split_serial("picocom -b 115200 -f h /dev/ttyUSB1"), pair("/dev/ttyUSB1", "115200,8,N,1,hardware"));
        assert_eq!(split_serial("cu -l /dev/cuaU0 -s 38400"), pair("/dev/cuaU0", "38400"));
        assert_eq!(split_serial("plink -serial COM4 -sercfg 115200,8,n,1,N"), pair("COM4", "115200,8,N,1,none"));
        assert_eq!(split_serial("tio -b 115200 /dev/ttyUSB0"), pair("/dev/ttyUSB0", "115200"));
        assert_eq!(split_serial("screen /dev/ttyUSB0"), None);
        assert_eq!(split_serial("deploy 3 servers at 115200 speed"), None);
        assert_eq!(split_serial("COMMIT 115200"), None);
    }

    #[test]
    fn serial_config_is_completed_before_connect() {
        for (typed, want) in [
            ("9600", "9600,8,N,1,none"),
            ("115200,8,N,1", "115200,8,N,1,none"),
            ("115200 7E1", "115200,7,E,1,none"),
            ("19200,8,N,1,hardware", "19200,8,N,1,hardware"),
            ("", ""),
        ] {
            assert_eq!(complete_serial_config(typed), want, "{typed:?}");
            if !want.is_empty() {
                assert!(want.parse::<brossh_serial::Config>().is_ok(), "{want}");
            }
        }
    }

    #[test]
    fn serial_dialog_paste_replaces_the_untouched_default_config() {
        let (_dir, _rt, mut app) = app();
        app.serial_dialog = Some(SerialDialog { path: String::new(), config: SERIAL_DEFAULT_CONFIG.into() });
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(|ui, app: &mut BrosshApp| app.serial_dialog_ui(&ui.ctx().clone()), app);
        harness.run();
        harness.event(egui::Event::Paste("screen /dev/ttyUSB0 115200".into()));
        harness.run();
        let dialog = harness.state().serial_dialog.as_ref().expect("dialog");
        assert_eq!(dialog.path, "/dev/ttyUSB0");
        assert_eq!(dialog.config, "115200");
    }

    #[test]
    fn telnet_dialog_paste_replaces_the_default_port() {
        let (_dir, _rt, mut app) = app();
        app.telnet_dialog = Some(TelnetDialog { host: String::new(), port: "23".into() });
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(|ui, app: &mut BrosshApp| app.telnet_dialog_ui(&ui.ctx().clone()), app);
        harness.run();
        harness.event(egui::Event::Paste("telnet://switch01.lan:2323".into()));
        harness.run();
        let dialog = harness.state().telnet_dialog.as_ref().expect("dialog");
        assert_eq!(dialog.host, "switch01.lan");
        assert_eq!(dialog.port, "2323");
    }

    #[test]
    fn rdp_uri_pasted_on_login_tab_adds_and_fills_rdp() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(
                |ui, app: &mut BrosshApp| {
                    let tokens = Tokens::get(ui.ctx());
                    app.tab_body(ui, &tokens);
                },
                app,
            );
        harness.run();
        harness.event(egui::Event::Paste("rdp://CORP\\alice@desk.lan:3390".into()));
        harness.run();
        assert!(harness.state().form.host.is_empty());
        assert!(harness.query_by_label("That looks like RDP — add RDP to this server?").is_some());
        harness.get_by_label("Add RDP").click();
        harness.run();
        let state = harness.state();
        assert!(state.form.preferences.has_service(ServiceKind::Rdp));
        assert_eq!(state.form.open_service, Some(ServiceKind::Rdp));
        assert!(!state.form.preferences.rdp.use_profile_auth);
        assert_eq!(state.form.preferences.rdp.computer, "desk.lan:3390");
        assert_eq!(state.form.preferences.rdp.username, "alice");
        assert_eq!(state.form.preferences.rdp.domain, "CORP");
        assert!(state.form.paste_switch.is_none());
    }

    #[test]
    fn telnet_uri_pasted_on_login_tab_opens_telnet_dialog() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(
                |ui, app: &mut BrosshApp| {
                    let tokens = Tokens::get(ui.ctx());
                    app.tab_body(ui, &tokens);
                },
                app,
            );
        harness.run();
        harness.event(egui::Event::Paste("telnet://switch01.lan:2323".into()));
        harness.run();
        harness.get_by_label("Open Telnet…").click();
        harness.run();
        let dialog = harness.state().telnet_dialog.as_ref().expect("dialog");
        assert_eq!(dialog.host, "switch01.lan");
        assert_eq!(dialog.port, "2323");
    }

    fn app() -> (tempfile::TempDir, tokio::runtime::Runtime, BrosshApp) {
        let dir = tempfile::tempdir().expect("tempdir");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("rt");
        let (tx, rx) = std::sync::mpsc::channel();
        let core = Core::new(Paths::under(dir.path()), rt.handle().clone(), tx).expect("core");
        (dir, rt, BrosshApp::new(core, rx))
    }

    /// The window with one session on a real SFTP server, and an agent.
    struct AgentRig {
        dir: tempfile::TempDir,
        rt: tokio::runtime::Runtime,
        core: Arc<Core>,
        session: u64,
        h: egui_kittest::Harness<'static, BrosshApp>,
    }

    impl AgentRig {
        fn new() -> Option<Self> { Self::start(false) }

        fn start(shell: bool) -> Option<Self> {
            if !ssh_transport::testing::sftp_server_available() || shell && !ssh_transport::testing::shell_available() { return None; }
            let (dir, rt, app) = app();
            let core = app.core.clone();
            core.unlock(b"agent-ui-test").unwrap();
            let home = dir.path().join("server");
            std::fs::create_dir_all(home.join("etc")).unwrap();
            std::fs::write(home.join("etc/app.conf"), "port = 80\nname = shop\n").unwrap();
            let port = if shell { rt.block_on(ssh_transport::testing::spawn_shell_server(&home)) } else { rt.block_on(ssh_transport::testing::spawn_server_with_home(&home)) };
            let profile = Profile {
                certificate: None, name: "agent-ui".into(), host: "127.0.0.1".into(), port,
                user: "tester".into(), auth_method: AuthMethod::Password, secret_id: None,
                forwarding: vec![], terminal: Default::default(),
            };
            core.save_profile(profile, Some(ssh_transport::testing::PASSWORD), None).unwrap();
            let live = rt.block_on(core.login("agent-ui", Some(HostKeyPolicy::TrustOnFirstUse))).unwrap();
            let mut h = egui_kittest::Harness::builder().with_size([1300.0, 900.0])
                .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
            h.run_steps(3);
            // The greeting of the test server.
            use egui_kittest::kittest::Queryable;
            if let Some(ok) = h.query_by_label("OK") { ok.click(); }
            h.run_steps(3);
            Some(Self { dir, rt, core, session: live.id, h })
        }

        fn ask(&mut self, file: brossh_control::agent::FileOp) -> brossh_control::agent::FileReply {
            use brossh_control::{agent::AgentRequest, events::{as_client_from, Origin}, Command};
            let request = AgentRequest::Files { session_id: self.session, file, reason: Some("for the test".into()) };
            let reply = self.rt.block_on(as_client_from("t", Origin::mcp("helper"), self.core.execute(Command::Agent { request }))).unwrap().unwrap();
            self.h.run_steps(5);
            serde_json::from_value(reply.data.unwrap()).unwrap()
        }

        fn edit(&mut self, from: &str, to: &str) {
            use brossh_control::agent::{FileOp, TextEdit};
            self.ask(FileOp::Edit { path: "etc/app.conf".into(), edits: vec![TextEdit { old_text: from.into(), new_text: to.into(), replace_all: false }] });
        }

        fn conf(&self) -> String {
            // Missing for a moment while the new version takes its place.
            std::fs::read_to_string(self.dir.path().join("server/etc/app.conf")).unwrap_or_default()
        }

        fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
            let until = Instant::now() + Duration::from_secs(15);
            while !done(self) {
                assert!(Instant::now() < until, "{what}");
                std::thread::sleep(Duration::from_millis(10));
                self.h.run_steps(1);
            }
            self.h.run_steps(3);
        }

        fn click(&mut self, label: &str) {
            use egui_kittest::kittest::Queryable;
            self.h.get_by_label(label).click();
            self.h.run_steps(4);
        }

        fn sftp(&self) -> Option<&SftpTab> {
            self.h.state().windows.iter().find_map(|w| match &w.view { SessionView::Sftp(tab) => Some(&**tab), _ => None })
        }
    }

    #[test]
    fn an_agent_change_is_reviewed_allowed_seen_and_undone_in_the_window() {
        use egui_kittest::kittest::Queryable;
        let Some(mut rig) = AgentRig::new() else { return };
        rig.edit("port = 80", "port = 8080");
        rig.h.get_by_label("Agent activity");
        rig.h.get_by_label("-port = 80");
        rig.h.get_by_label("+port = 8080");
        rig.h.get_by_label("The agent says: for the test");
        assert_eq!(rig.conf(), "port = 80\nname = shop\n");
        rig.click("Allow");
        rig.until("the change", |r| r.conf().starts_with("port = 8080"));
        rig.until("the step", |r| r.core.agent_activity().last().is_some_and(|s| s.allowed && s.undo.is_some()));
        assert!(rig.h.query_by_label("An agent needs your decision").is_none());
        // The row opens the details, which offer to take the change back.
        let row = rig.h.get_all_by_label_contains("app.conf (+1").last().unwrap().rect().center();
        rig.h.event(egui::Event::PointerMoved(row));
        for pressed in [true, false] {
            rig.h.event(egui::Event::PointerButton { pos: row, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        }
        rig.h.run_steps(3);
        rig.click("Undo");
        rig.until("the old text", |r| r.conf().starts_with("port = 80\n"));
    }

    #[test]
    fn a_person_reads_russian_while_the_agent_is_answered_in_english() {
        use brossh_control::{agent::{AgentRequest, FileOp}, events::{as_client_from, Origin}, Command};
        use egui_kittest::kittest::Queryable;
        let cyrillic = |text: &str| text.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c));
        let Some(mut rig) = AgentRig::new() else { return };
        crate::i18n::set_language("ru");
        rig.edit("port = 80", "port = 8080");
        rig.h.get_by_label("Агент ждёт вашего решения");
        // The words of the agent are its own.
        rig.h.get_by_label("Агент пишет: for the test");
        rig.click("Разрешить");
        rig.until("the change", |r| r.conf().starts_with("port = 8080"));
        rig.until("the end of the step", |r| r.core.agent_activity().last().is_some_and(|s| !s.state.open()));
        let reply = format!("{:?}", rig.ask(FileOp::Read { path: "etc/app.conf".into(), first_line: None, max_lines: None }));
        assert!(!cyrillic(&reply), "{reply}");
        let missing = AgentRequest::Files { session_id: rig.session, file: FileOp::Read { path: "etc/missing".into(), first_line: None, max_lines: None }, reason: None };
        let refused = rig.rt.block_on(as_client_from("t", Origin::mcp("helper"), rig.core.execute(Command::Agent { request: missing }))).unwrap();
        assert!(refused.as_ref().is_err_and(|e| e.contains("does not exist")), "{refused:?}");
        let activity = format!("{:?}", rig.core.agent_activity());
        assert!(!cyrillic(&activity), "{activity}");
        crate::i18n::set_language("en");
    }

    #[test]
    fn deciding_later_runs_nothing_and_an_allowed_folder_stops_the_questions() {
        use egui_kittest::kittest::Queryable;
        let Some(mut rig) = AgentRig::new() else { return };
        rig.edit("name = shop", "name = store");
        rig.click("Decide later");
        assert!(rig.h.query_by_label("An agent needs your decision").is_none());
        assert_eq!((rig.core.pending_count(), rig.conf().contains("store")), (1, false));
        // Another request must not bring back what was put off, but can be seen.
        rig.click("1 needs your decision");
        rig.h.get_by_label("An agent needs your decision");
        let folder = rig.h.get_by_label_contains("Also allow further changes in ");
        folder.click();
        rig.h.run_steps(4);
        rig.click("Allow");
        rig.until("the change", |r| r.conf().contains("store"));
        rig.until("the folder", |r| !r.core.agent_folders().is_empty());
        rig.h.get_by_label("Agents may change files here without asking");
        rig.edit("port = 80", "port = 81");
        rig.until("a change without a question", |r| r.conf().contains("port = 81"));
        // Taking the folder back brings the questions back.
        let (_, folder) = rig.core.agent_folders().remove(0);
        rig.click(&format!("Close {folder} for agents"));
        rig.edit("port = 81", "port = 82");
        assert_eq!((rig.core.pending_count(), rig.conf().contains("port = 82")), (1, false));
    }

    #[test]
    fn a_program_is_allowed_with_the_mouse_and_taken_back_in_the_panel() {
        use brossh_control::{agent::{ActionResult, ActionState, AgentRequest}, events::{as_client_from, Origin}, Command};
        use egui_kittest::kittest::Queryable;
        let Some(mut rig) = AgentRig::start(true) else { return };
        // The window has to go on drawing while the agent waits for its terminal.
        let run = |rig: &mut AgentRig, wait: u64| {
            let request = AgentRequest::Run { session_id: rig.session, command: "brossh_no_such_tool one".into(), timeout_seconds: None, wait_seconds: Some(wait), reason: None, ask_first: false };
            let core = rig.core.clone();
            let task = rig.rt.spawn(as_client_from("t", Origin::mcp("helper"), async move { core.execute(Command::Agent { request }).await }));
            rig.until("an answer", |_| task.is_finished());
            serde_json::from_value::<ActionResult>(rig.rt.block_on(task).unwrap().unwrap().unwrap().data.unwrap()).unwrap()
        };
        assert_eq!(run(&mut rig, 0).status, ActionState::PendingApproval);
        rig.click("Also run brossh_no_such_tool without asking");
        rig.click("Allow");
        rig.until("the program", |r| r.core.agent_programs().len() == 1);
        rig.h.get_by_label("Agents may run these without asking");
        let done = run(&mut rig, 10);
        assert_eq!((done.status, done.exit_code), (ActionState::Completed, Some(127)));
        rig.click("Ask again about brossh_no_such_tool");
        assert!(rig.core.agent_programs().is_empty());
        assert_eq!(run(&mut rig, 0).status, ActionState::PendingApproval);
    }

    #[test]
    fn the_file_tab_follows_the_agent_until_the_person_goes_elsewhere() {
        use brossh_control::agent::FileOp;
        let Some(mut rig) = AgentRig::new() else { return };
        rig.ask(FileOp::Read { path: "etc/app.conf".into(), first_line: None, max_lines: None });
        assert_eq!(rig.h.state().windows.len(), 1, "a file tab opened by itself");
        rig.until("the folder of the agent", |r| r.sftp().is_some_and(|t| t.agent_view().0.ends_with("/etc") && t.agent_view().1.as_deref() == Some("app.conf")));
        rig.ask(FileOp::List { path: ".".into(), pattern: None, recursive: false, limit: None });
        rig.until("the next folder", |r| r.sftp().is_some_and(|t| t.agent_view().0.ends_with("/server")));
        assert!(rig.sftp().unwrap().agent_view().2, "still following");
        let etc = format!("{}/etc", rig.sftp().unwrap().agent_view().0);
        for window in &mut rig.h.state_mut().windows {
            if let SessionView::Sftp(tab) = &mut window.view { tab.person_opens(&etc); }
        }
        rig.until("the folder of the person", |r| r.sftp().is_some_and(|t| t.agent_view().0 == etc && !t.agent_view().2));
        rig.ask(FileOp::List { path: ".".into(), pattern: None, recursive: false, limit: None });
        rig.h.run_steps(20);
        assert_eq!(rig.sftp().unwrap().agent_view().0, etc, "the person is left where they are");
        // A terminal for the agent opens behind what the person is using.
        let here = rig.h.state().workspace_active;
        rig.core.notify(UiEvent::EnsureAgentTerminal { session_id: rig.session });
        rig.h.run_steps(3);
        assert_eq!((rig.h.state().windows.len(), rig.h.state().workspace_active), (2, here));
        assert!(here.is_some());
        // Closed by the person: it does not come back.
        rig.h.state_mut().windows.clear();
        rig.ask(FileOp::Read { path: "etc/app.conf".into(), first_line: None, max_lines: None });
        assert!(rig.sftp().is_none());
    }

    #[test]
    fn the_work_journal_is_off_until_turned_on_and_can_be_read_searched_and_deleted() {
        use egui_kittest::kittest::Queryable;
        let Some(mut rig) = AgentRig::new() else { return };
        rig.edit("port = 80", "port = 8080");
        rig.click("Allow");
        rig.until("the change", |r| r.conf().starts_with("port = 8080"));
        assert!(!rig.core.journal_dir().exists(), "nothing is written unless asked");
        // The settings page is where it is turned on.
        rig.h.state_mut().open_preferences(settings_dialogs::Page::Assistant);
        rig.h.run_steps(3);
        let boxes = rig.h.get_by_label("Keep a journal of what agents do on this computer");
        boxes.scroll_to_me();
        rig.h.run_steps(3);
        rig.click("Keep a journal of what agents do on this computer");
        rig.click("OK");
        assert!(rig.core.app_settings().agent_journal && crate::settings::Settings::load(&rig.core.paths.settings()).unwrap().agent_journal);
        rig.edit("name = shop", "name = store");
        rig.click("Allow");
        rig.until("the second change", |r| r.conf().contains("store"));
        rig.until("the end of the step", |r| r.core.agent_activity().last().is_some_and(|s| !s.state.open()));
        rig.h.state_mut().agents.open = false;
        rig.h.state_mut().open_journal();
        rig.until("the journal", |r| r.h.query_by_label("1 action").is_some());
        rig.h.get_by_label("1 action");
        let row = rig.h.get_all_by_label_contains("app.conf (+1").last().unwrap();
        row.click();
        rig.h.run_steps(3);
        rig.h.get_by_label("Reason: for the test");
        rig.h.get_by_label_contains("you allowed it");
        rig.click("Delete journal…");
        rig.click("Delete");
        rig.until("the empty journal", |r| r.h.query_by_label("Nothing was recorded in this period.").is_some());
    }

    #[test]
    fn a_host_takes_over_settings_of_another_and_a_new_one_starts_like_it() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        for name in ["base", "web"] {
            app.form = ProfileForm::new(&app.settings);
            (app.form.name, app.form.host, app.form.user) = (name.into(), format!("{name}.test"), "u".into());
            app.commit_form().unwrap();
        }
        app.reload_profiles();
        app.load_profile("base");
        app.form.preferences.options.ipv6 = true;
        app.form.preferences.login.totp_secret = "JBSWY3DPEHPK3PXP".into();
        app.form.preferences.login.kbdi_fallback = true;
        app.commit_form().unwrap();
        app.load_profile("web");
        let mut h = egui_kittest::Harness::builder().with_size([800.0, 900.0]).build_ui_state(|ui, app: &mut BrosshApp| {
            crate::theme::install_fonts(ui.ctx());
            let t = Tokens::get(ui.ctx());
            crate::follow_ui::ui(ui, &t, &app.core.clone(), &mut app.form);
        }, app);
        h.run();
        h.get_by_label("Same settings as").click();
        h.run();
        h.get_by_label("base").click();
        h.run();
        assert!(h.state().form.preferences.options.ipv6);
        h.state_mut().commit_form().unwrap();
        h.state_mut().load_profile("base");
        h.state_mut().form.preferences.options.reconnect = true;
        h.state_mut().commit_form().unwrap();
        assert!(h.state().core.get_profile_preferences("web").unwrap().1.options.reconnect);
        let ctx = h.ctx.clone();
        h.state_mut().new_host_like(&ctx, "base");
        let form = &h.state().form;
        assert!(form.original.is_none() && form.host.is_empty() && form.preferences.options.reconnect && form.preferences.login.kbdi_fallback);
        assert!(form.preferences.login.totp_secret.is_empty(), "secrets are not copied");
    }

    #[test]
    fn hosts_go_to_a_shared_folder_and_back_from_the_window() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        (app.form.name, app.form.host, app.form.user) = ("web".into(), "web.test".into(), "u".into());
        app.commit_form().unwrap();
        let shared = tempfile::tempdir().unwrap();
        app.open_sync();
        app.sync.folder = shared.path().display().to_string();
        let mut h = egui_kittest::Harness::builder().with_size([900.0, 700.0]).build_ui_state(|ui, app: &mut BrosshApp| {
            crate::theme::install_fonts(ui.ctx());
            app.sync_window(&ui.ctx().clone());
        }, app);
        fn settle(h: &mut egui_kittest::Harness<'static, BrosshApp>) {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                h.run_steps(2);
                if h.state().sync.waiting.is_none() { break; }
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            h.run_steps(2);
        }
        settle(&mut h);
        for (label, text) in [("Password", "long enough words"), ("Again", "long enough words")] {
            h.get_by_label(label).focus();
            h.run_steps(2);
            h.get_by_label(label).type_text(text);
            h.run_steps(2);
        }
        h.get_by_label("Compare").click();
        settle(&mut h);
        h.get_by_label("new here");
        h.get_by_label("Synchronise 1 host").click();
        settle(&mut h);
        h.get_by_label("Everything is the same here and in the folder.");
        assert_eq!(std::fs::read_dir(shared.path()).unwrap().count(), 1);
        h.state().core.delete_profile("web").unwrap();
        h.get_by_label("Compare").click();
        settle(&mut h);
        h.get_by_label("deleted here");
        assert!(h.query_by_label_contains("Synchronise").is_none(), "nothing is chosen for a deletion");
    }

    #[test]
    fn the_settings_about_watching_agents_are_saved() {
        let (_dir, _rt, app) = app();
        let saved = app.core.app_settings();
        let mut prefs = settings_dialogs::Preferences::new(&saved);
        prefs.draft.show_agent_panel = !saved.show_agent_panel;
        prefs.draft.show_agent_files = !saved.show_agent_files;
        prefs.draft.agent_journal = !saved.agent_journal;
        prefs.draft.highlight_messages = !saved.highlight_messages;
        prefs.draft.highlight_words.push(Default::default());
        let mut current = saved.clone();
        assert!(prefs.apply(&mut current, &app.core));
        assert_eq!((current.highlight_messages, current.highlight_words.len()), (!saved.highlight_messages, 1));
        assert_eq!((current.show_agent_panel, current.show_agent_files, current.agent_journal), (!saved.show_agent_panel, !saved.show_agent_files, !saved.agent_journal));
    }

    #[test]
    fn agent_approval_window_rejects_with_a_reason() {
        use brossh_control::{api, Command};
        use brossh_control::events::{as_client_from, Origin};
        use egui_kittest::{kittest::Queryable, Harness};
        let (_dir, rt, app) = app();
        app.core.unlock(b"approval-ui-test").unwrap();
        let port = rt.block_on(ssh_transport::testing::spawn_server());
        let profile = Profile {
            certificate: None, name: "approval-ui".into(), host: "127.0.0.1".into(), port,
            user: "tester".into(), auth_method: AuthMethod::Password, secret_id: None,
            forwarding: vec![], terminal: Default::default(),
        };
        app.core.save_profile(profile, Some(ssh_transport::testing::PASSWORD), None).unwrap();
        let live = rt.block_on(app.core.login("approval-ui", Some(HostKeyPolicy::TrustOnFirstUse))).unwrap();
        let proposal = Command::ProposeAction { session_id: live.id,
            action: api::AgentAction::RemoveFile { path: "/tmp/reviewed-file".into() },
            reason: "cleanup".into(), rollback: None };
        let reply = rt.block_on(as_client_from("ui-test", Origin::mcp("test"), app.core.execute(proposal))).unwrap().unwrap();
        let proposed: api::AgentActionInfo = serde_json::from_value(reply.data.unwrap()).unwrap();
        let mut h = Harness::builder().with_size([1000.0, 800.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run();
        h.get_by_label("Answer to the agent (optional)").focus();
        h.run();
        h.get_by_label("Answer to the agent (optional)").type_text("not authorized");
        h.run();
        assert_eq!(h.state().agents.answer, "not authorized");
        h.get_by_label("Reject").click();
        h.run();
        let request = Command::GetAction { action_id: proposed.action_id, wait_seconds: None };
        let reply = rt.block_on(as_client_from("ui-test", Origin::mcp("test"), h.state().core.execute(request))).unwrap().unwrap();
        let result: api::AgentActionInfo = serde_json::from_value(reply.data.unwrap()).unwrap();
        assert_eq!(result.status, "rejected");
        assert_eq!(result.rejection_reason.as_deref(), Some("not authorized"));
        assert!(result.result.is_none() && result.message.contains("REJECTED") && result.message.contains("not authorized"));
    }

    #[test]
    fn webdav_dialog_is_accessible_and_validates_url() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let mut harness = login_harness(app);
        harness.get_by_label("Tools").click();
        harness.run_steps(2);
        harness.get_by_label("Open remote filesystem…").click();
        harness.run_steps(3);
        assert!(harness.state().webdav_dialog.is_some(), "Remote files button did not open the dialog");
        harness.get_by_label("URL").focus();
        harness.run();
        harness.get_by_label("URL").type_text("https://user:password@example.test/");
        harness.run();
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Connect").click();
        harness.run();
        assert!(harness.query_by_label("Enter an HTTP(S) URL without credentials, query or fragment, or a supported FTPS/SMB/S3 URL.").is_some());
        assert!(harness.state().webdav_dialog.is_some());
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(harness.state().webdav_dialog.is_none());
    }

    #[test]
    fn login_page_shows_saves_changes_and_removes_the_services_of_a_server() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let core = app.core.clone();
        app.form.host = "127.0.0.1".into();
        app.form.name = "nas".into();
        let mut h = egui_kittest::Harness::builder().with_size([1300.0, 1300.0]).build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(4);
        let click = |h: &mut egui_kittest::Harness<'static, BrosshApp>, label: &str| { h.get_by_label(label).click(); h.run_steps(4); };
        let write = |h: &mut egui_kittest::Harness<'static, BrosshApp>, label: &str, text: &str| {
            // The form of the service stands below the login for SSH.
            h.get_all_by_label(label).last().unwrap().focus();
            h.run_steps(2);
            h.get_all_by_label(label).last().unwrap().type_text(text);
            h.run_steps(3);
        };
        // No main login: the service gets its own.
        click(&mut h, "WebDAV");
        // Nobody listens there.
        write(&mut h, "Address", "http://127.0.0.1:9/dav");
        write(&mut h, "User", "web");
        write(&mut h, "Password", "hidden-word");
        click(&mut h, "Save");
        assert_eq!(core.service_passwords("nas"), [ServiceKind::Webdav]);
        assert!(!h.state().form.differs_from(&h.state().baseline));
        let place = |core: &Core| core.service_place("nas", ServiceKind::Webdav).unwrap().unwrap();
        assert!(matches!(place(&core).backend, crate::remote_fs::Backend::Webdav { url, username, password }
            if url == "http://127.0.0.1:9/dav" && username == "web" && password == "hidden-word"));

        // Another password is typed in the line itself.
        write(&mut h, "Password", "second-word");
        click(&mut h, "Save");
        assert!(matches!(place(&core).backend, crate::remote_fs::Backend::Webdav { username, password, .. } if username == "web" && password == "second-word"));

        // A second service does not touch the first. Opening saves.
        click(&mut h, "Telnet");
        write(&mut h, "Address", "127.0.0.1:9");
        click(&mut h, "Open WebDAV");
        assert_eq!(h.state().windows.len(), 1);
        assert_eq!(core.get_profile_preferences("nas").unwrap().1.services(), [ServiceKind::Webdav, ServiceKind::Telnet]);
        let ctx = h.ctx.clone();
        h.state_mut().activate_workspace(&ctx, None);
        h.run_steps(4);
        assert_eq!(h.state().park_rows[0].service_names(), "WebDAV, Telnet");

        // Removing takes effect with the save, until then it can be taken back.
        click(&mut h, "Remove WebDAV");
        assert!(h.query_by_label("Removed when you save").is_some());
        click(&mut h, "Keep WebDAV");
        assert!(!h.state().form.differs_from(&h.state().baseline));
        click(&mut h, "Remove WebDAV");
        assert_eq!(core.service_passwords("nas"), [ServiceKind::Webdav]);
        click(&mut h, "Save");
        assert_eq!(core.get_profile_preferences("nas").unwrap().1.services(), [ServiceKind::Telnet]);
        assert!(core.service_passwords("nas").is_empty());
        assert!(h.query_by_label("Open WebDAV").is_none() && h.query_by_label("Open Telnet").is_some());

        // The same server entered once more keeps what it has.
        h.state_mut().new_profile();
        h.state_mut().form.host = "127.0.0.1".into();
        h.run_steps(3);
        click(&mut h, "FTPS");
        click(&mut h, "Save");
        assert_eq!(core.profiles().unwrap().len(), 1);
        assert_eq!(core.get_profile_preferences("nas").unwrap().1.services(), [ServiceKind::Ftps, ServiceKind::Telnet]);
    }

    #[test]
    fn winrm_is_a_line_of_the_login_page_and_its_tab_changes_the_profile() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let core = app.core.clone();
        let mut h = egui_kittest::Harness::builder().with_size([1200.0, 1100.0]).build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(4);
        let click = |h: &mut egui_kittest::Harness<'static, BrosshApp>, label: &str| { h.get_all_by_label(label).last().unwrap().click(); h.run_steps(4); };
        let write = |h: &mut egui_kittest::Harness<'static, BrosshApp>, label: &str, text: &str| {
            h.get_all_by_label(label).last().unwrap().focus();
            h.run_steps(2);
            h.get_all_by_label(label).last().unwrap().type_text(text);
            h.run_steps(2);
        };
        // A name that no network has, with a port of its own.
        for (label, text) in [("Address", "winrm.invalid"), ("Name", "win")] { write(&mut h, label, text); }
        click(&mut h, "WinRM");
        write(&mut h, "User", "OFFICE\\anna");
        write(&mut h, "Password", "hidden-word");
        click(&mut h, "Save");
        assert_eq!(core.service_passwords("win"), [ServiceKind::Winrm]);
        let target = core.winrm_target("win").unwrap();
        assert_eq!((target.host.as_str(), target.port, target.https, target.user.as_str(), target.password.as_str()), ("winrm.invalid", 5986, true, "OFFICE\\anna", "hidden-word"));
        assert!(!format!("{target:?}").contains("hidden-word"));

        // Nobody answers there: the tab offers the port of Windows itself, and keeps the choice.
        click(&mut h, "Open WinRM");
        for _ in 0..1000 {
            h.run_steps(1);
            if h.query_by_label("Use port 5985").is_some() { break; }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        click(&mut h, "Use port 5985");
        let target = core.winrm_target("win").unwrap();
        assert_eq!((target.port, target.https), (5985, false));
        // The Login page knows it too and does not take it back.
        assert!(!h.state().form.preferences.winrm.https && !h.state().form.differs_from(&h.state().baseline));
        let ctx = h.ctx.clone();
        h.state_mut().activate_workspace(&ctx, None);
        h.run_steps(4);
        write(&mut h, "Password", "second-word");
        click(&mut h, "Save");
        let target = core.winrm_target("win").unwrap();
        assert_eq!((target.port, target.password.as_str()), (5985, "second-word"));
    }

    /// A device behind Telnet: it asks for a login, answers commands and hangs up on "bye".
    async fn telnet_device(listener: tokio::net::TcpListener, heard: Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            let (mut peer, _) = listener.accept().await.unwrap();
            let heard = heard.clone();
            tokio::spawn(async move {
                let (mut line, mut asked) = (String::new(), 0);
                peer.write_all(b"login: ").await.unwrap();
                while let Ok(byte) = peer.read_u8().await {
                    match byte {
                        b'\r' => {
                            let said = std::mem::take(&mut line);
                            heard.lock().unwrap().push(said.clone());
                            asked += 1;
                            let answer = match asked { 1 => "\r\nPassword: ".into(), 2 => "\r\nsw1$ ".into(), _ if said == "bye" => return, _ => format!("\r\nanswer to {said}\r\nsw1$ ") };
                            peer.write_all(answer.as_bytes()).await.unwrap();
                        }
                        b' '..=b'~' => {
                            line.push(char::from(byte));
                            if asked != 1 { peer.write_all(&[byte]).await.unwrap(); }
                        }
                        _ => {}
                    }
                }
            });
        }
    }

    #[test]
    fn telnet_has_the_same_terminal_as_ssh() {
        use egui_kittest::kittest::Queryable;
        let (_dir, rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let heard: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        rt.spawn(telnet_device(listener, heard.clone()));
        let mut h = egui_kittest::Harness::builder().with_size([1200.0, 800.0]).with_max_steps(64).build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        let ctx = h.ctx.clone();
        h.state_mut().open_telnet(&ctx, "", "127.0.0.1", port);
        let texts = |app: &mut BrosshApp| { let mut all = Vec::new(); app.windows[0].for_each_terminal(|t| all.push(t.screen_text())); all };
        let shows = |h: &mut egui_kittest::Harness<'static, BrosshApp>, text: &str, panes: usize| until(h, text, |app| texts(app).iter().filter(|shown| shown.contains(text)).count() == panes);
        let line = |h: &mut egui_kittest::Harness<'static, BrosshApp>, text: &str| { h.event(egui::Event::Text(text.into())); h.key_press(egui::Key::Enter); h.run_steps(2); };
        shows(&mut h, "login:", 1);
        assert_eq!(h.state().windows[0].tab_label(), format!("127.0.0.1:{port} · Telnet"));
        assert!(h.state().core.terminal_infos().is_empty(), "agents do not see it");
        line(&mut h, "anna");
        shows(&mut h, "Password:", 1);
        line(&mut h, "hidden-word");
        shows(&mut h, "sw1$", 1);
        line(&mut h, "show version");
        shows(&mut h, "answer to show version", 1);
        assert_eq!(*heard.lock().unwrap(), ["anna", "hidden-word", "show version"]);
        let history = |h: &egui_kittest::Harness<'static, BrosshApp>| h.state().core.link_history("", "Telnet", &format!("127.0.0.1:{port}")).with_entries(|all| all.map(str::to_owned).collect::<Vec<_>>());
        h.run_steps(5);
        assert_eq!(history(&h), ["show version", "anna"], "a password is not remembered");

        // Another pane is another connection, and what is typed can go to both.
        h.get_by_label("Split right").click();
        until(&mut h, "two panes", |app| app.windows[0].pane_count() == 2);
        shows(&mut h, "login:", 2);
        h.state().broadcast_input.enabled.store(true, std::sync::atomic::Ordering::Relaxed);
        line(&mut h, "both");
        shows(&mut h, "both", 2);
        h.state().broadcast_input.enabled.store(false, std::sync::atomic::Ordering::Relaxed);
        h.get_all_by_label("Close pane").last().unwrap().click();
        until(&mut h, "one pane", |app| app.windows[0].pane_count() == 1);

        // The end of the connection leaves the output, and a new one continues below it.
        h.run_steps(3);
        line(&mut h, "bye");
        until(&mut h, "the end", |app| { let mut ended = false; app.windows[0].for_each_terminal(|t| ended = t.ended().is_some()); ended });
        h.run_steps(3);
        assert!(h.query_by_label("Host").is_some() && h.query_by_label("Port").is_some());
        h.get_by_label("Reconnect").click();
        shows(&mut h, "--- reconnected ---", 1);
        until(&mut h, "a new login", |app| texts(app)[0].rsplit("reconnected").next().unwrap().contains("login:"));
        assert!(texts(h.state_mut())[0].contains("answer to show version"));
        h.run_steps(3);
        line(&mut h, "again");
        until(&mut h, "typing after the reconnect", |_| heard.lock().unwrap().last().is_some_and(|said| said == "again"));
    }

    #[test]
    fn a_serial_port_that_does_not_open_says_why_and_takes_another() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let mut h = egui_kittest::Harness::builder().with_size([1200.0, 800.0]).with_max_steps(64).build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        let ctx = h.ctx.clone();
        h.state_mut().open_serial(&ctx, "", "no-such-port", &complete_serial_config(SERIAL_DEFAULT_CONFIG));
        let reason = |app: &mut BrosshApp| { let mut all = Vec::new(); app.windows[0].for_each_terminal(|t| all.push(t.ended().unwrap_or_default())); all };
        until(&mut h, "the reason", |app| reason(app).iter().any(|why| why.contains("no-such-port could not be opened")));
        h.run_steps(3);
        assert_eq!(h.state().windows[0].tab_label(), "no-such-port · Serial");
        assert!(h.query_by_label("Device").is_some() && h.query_by_label("Connect").is_some());
        h.get_by_label("Split right").click();
        until(&mut h, "a pane that asks for a port", |app| reason(app).iter().any(|why| why == "not connected"));
    }

    #[test]
    fn a_service_takes_the_login_of_ssh_until_it_gets_its_own() {
        use egui_kittest::kittest::Queryable;
        let (_dir, rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let core = app.core.clone();
        let mut h = egui_kittest::Harness::builder().with_size([1100.0, 900.0]).build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(4);
        let click = |h: &mut egui_kittest::Harness<'static, BrosshApp>, label: &str| { h.get_all_by_label(label).last().unwrap().click(); h.run_steps(4); };
        let write = |h: &mut egui_kittest::Harness<'static, BrosshApp>, label: &str, text: &str| {
            h.get_all_by_label(label).last().unwrap().focus();
            h.run_steps(2);
            h.get_all_by_label(label).last().unwrap().type_text(text);
            h.run_steps(2);
        };
        for (label, text) in [("Address", "127.0.0.1"), ("User", "anna"), ("Password", "hidden-word"), ("Name", "nas")] { write(&mut h, label, text); }
        click(&mut h, "FTPS");
        click(&mut h, "Save");
        let login = |core: &Core| match core.service_place("nas", ServiceKind::Ftps).unwrap().unwrap().backend { crate::remote_fs::Backend::Ftps { username, password, .. } => (username, password), _ => unreachable!() };
        assert_eq!(login(&core), ("anna".into(), "hidden-word".into()));
        // A password alone goes with the user that is shown, and the login of SSH can be taken back.
        write(&mut h, "Password", "own-word");
        click(&mut h, "Save");
        assert_eq!(login(&core), ("anna".into(), "own-word".into()));
        click(&mut h, "Use the login of SSH");
        click(&mut h, "Save");
        assert_eq!(login(&core), ("anna".into(), "hidden-word".into()));

        // Without SSH the service still works, and SSH can come back.
        click(&mut h, "Remove SSH");
        click(&mut h, "Save");
        assert!(rt.block_on(core.login("nas", None)).is_err_and(|error| error.contains("SSH is not among the services")));
        assert_eq!(login(&core), ("anna".into(), "hidden-word".into()));
        assert!(h.query_by_label("Open terminal").is_none());
        assert_eq!((h.state().park_rows[0].user.as_str(), h.state().park_rows[0].service_names().as_str()), ("", "FTPS"));
        click(&mut h, "SSH");
        assert!(h.query_by_label("Open terminal").is_some() && h.query_by_label("Unsaved changes").is_some());
        click(&mut h, "Discard");
        assert!(h.query_by_label("Open terminal").is_none() && h.query_by_label("Unsaved changes").is_none());

        // A new server that is given up leads back to the one before. The address has the cursor.
        click(&mut h, "New");
        h.event(egui::Event::Text("10.0.0.9".into()));
        h.run_steps(3);
        assert_eq!(h.state().form.host, "10.0.0.9");
        click(&mut h, "Cancel");
        assert_eq!(h.state().form.original.as_deref(), Some("nas"));
    }

    #[test]
    fn a_server_has_several_logins_of_a_kind_and_one_line_in_the_list() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let core = app.core.clone();
        let mut h = egui_kittest::Harness::builder().with_size([1200.0, 1300.0]).build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(4);
        // A new line has the cursor in its first field.
        let add = |h: &mut egui_kittest::Harness<'static, BrosshApp>, kind: &str, user: &str, password: &str| {
            h.get_all_by_role_and_label(egui::accesskit::Role::Button, kind).last().unwrap().click();
            h.run_steps(4);
            if !user.is_empty() {
                h.event(egui::Event::Text(user.into()));
                h.run_steps(2);
                h.key_press(egui::Key::Tab);
                h.run_steps(2);
                // Of SSH the choice how to sign in stands between them.
                if kind == "SSH" { h.key_press(egui::Key::Tab); h.run_steps(2); }
            }
            h.event(egui::Event::Text(password.into()));
            h.run_steps(2);
        };
        let click = |h: &mut egui_kittest::Harness<'static, BrosshApp>, label: &str| { h.get_all_by_label(label).last().unwrap().click(); h.run_steps(4); };
        for (label, text) in [("Address", "127.0.0.1"), ("Name", "box"), ("User", "admin"), ("Password", "word-1")] {
            h.get_by_label(label).focus();
            h.run_steps(2);
            h.get_by_label(label).type_text(text);
            h.run_steps(2);
        }
        add(&mut h, "SSH", "root", "word-2");
        add(&mut h, "SSH", "guest", "");
        // The first takes the login of SSH; another name replaces that one.
        add(&mut h, "RDP", "petr", "word-9");
        assert_eq!(h.state().form.preferences.rdp.username, "petr");
        add(&mut h, "RDP", "ivan", "word-3");
        add(&mut h, "RDP", "olga", "word-4");
        add(&mut h, "VNC", "", "word-5");
        add(&mut h, "VNC", "", "word-6");
        click(&mut h, "Save");
        assert!(!h.state().form.differs_from(&h.state().baseline), "{:?}", h.state().log.iter().map(|e| e.text.clone()).collect::<Vec<_>>());
        assert_eq!(core.logins_of("box"), ["box (RDP ivan)", "box (RDP olga)", "box (VNC)", "box (guest)", "box (root)"]);
        assert_eq!(core.password_for_test("box (root)").as_deref(), Some("word-2"));
        assert_eq!(core.service_passwords("box (RDP olga)"), [ServiceKind::Rdp]);
        assert_eq!(core.service_passwords("box (VNC)"), [ServiceKind::Vnc]);
        // One server, one line, found by any of its logins.
        assert_eq!(h.state().park_rows.len(), 1);
        assert_eq!(h.state().park_rows[0].service_names(), "RDP, VNC");
        assert_eq!(h.get_all_by_label("Open RDP").count(), 3);

        // The same user twice is refused, and what was typed stays.
        add(&mut h, "SSH", "root", "word-7");
        click(&mut h, "Save");
        assert!(h.state().log.iter().any(|entry| entry.text.contains("SSH for root is on this page twice")));
        assert_eq!(h.state().form.logins.len(), 6);
        click(&mut h, "Discard");
        assert_eq!(h.state().form.logins.len(), 5);

        // A changed password reaches its own login only, and the name of the server goes to all.
        let root = h.state().form.logins.iter().position(|login| login.user == "root").unwrap();
        h.state_mut().form.logins[root].password = "word-8".into();
        h.state_mut().form.name = "crate".into();
        h.run_steps(2);
        click(&mut h, "Save");
        assert_eq!(core.logins_of("crate"), ["crate (RDP ivan)", "crate (RDP olga)", "crate (VNC)", "crate (guest)", "crate (root)"]);
        assert_eq!(core.password_for_test("crate (root)").as_deref(), Some("word-8"));
        assert_eq!(core.password_for_test("crate").as_deref(), Some("word-1"));
        assert_eq!(core.service_passwords("crate (RDP ivan)"), [ServiceKind::Rdp]);

        // One goes, the others stay; with the server all of them go.
        let ivan = h.state().form.logins.iter().position(|login| login.preferences.rdp.username == "ivan").unwrap();
        h.state_mut().form.logins[ivan].removed = true;
        h.run_steps(2);
        assert!(h.query_by_label("Keep RDP").is_some());
        click(&mut h, "Save");
        assert_eq!(core.logins_of("crate").len(), 4);
        core.delete_profile("crate").unwrap();
        assert!(core.profiles().unwrap().is_empty());
        assert!(!h.state().log.iter().any(|entry| entry.text.contains("word-")));
    }

    #[test]
    fn a_server_without_ssh_is_saved_listed_opened_edited_and_deleted() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let core = app.core.clone();
        let mut h = login_harness(app);
        let names = |core: &Core| core.saved_servers().unwrap().into_iter().map(|s| (s.name, s.account)).collect::<Vec<_>>();
        let saves = |h: &mut egui_kittest::Harness<'static, BrosshApp>, url: &str| {
            h.get_by_label("Tools").click();
            h.run_steps(2);
            h.get_by_label("Open remote filesystem…").click();
            h.run_steps(3);
            h.get_by_label("Save this server").click();
            h.run_steps(2);
            for (label, text) in [("URL", url), ("Username", "anna"), ("Password", "hidden-word")] {
                // The form of the profile behind it has such fields too.
                h.get_all_by_label(label).last().unwrap().focus();
                h.run_steps(2);
                h.get_all_by_label(label).last().unwrap().type_text(text);
                h.run_steps(2);
            }
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Connect").click();
            h.run_steps(4);
        };
        // Nobody listens there, but it is saved all the same. The address is its name.
        saves(&mut h, "http://127.0.0.1:9/files");
        assert!(h.state().webdav_dialog.is_none());
        assert_eq!(names(&core), [("127.0.0.1:9/files".to_owned(), "anna@127.0.0.1:9/files".to_owned())]);
        assert_eq!(h.state().windows.len(), 1);
        // The same name again is refused, and what was typed stays.
        saves(&mut h, "http://127.0.0.1:9/files");
        assert!(h.query_by_label("Another saved server has this name.").is_some());
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert_eq!((core.saved_servers().unwrap().len(), h.state().windows.len()), (1, 1));

        let ctx = h.ctx.clone();
        h.state_mut().activate_workspace(&ctx, None);
        h.run_steps(3);
        let row = |h: &egui_kittest::Harness<'static, BrosshApp>, name: &str| h.query_all_by_role_and_label(egui::accesskit::Role::Button, name)
            .map(|node| node.rect()).max_by(|a, b| a.top().total_cmp(&b.top())).map(|rect| rect.center());
        let press = |h: &mut egui_kittest::Harness<'static, BrosshApp>, at: egui::Pos2, button: egui::PointerButton| {
            h.hover_at(at);
            h.run_steps(1);
            for pressed in [true, false] { h.event(egui::Event::PointerButton { pos: at, button, pressed, modifiers: egui::Modifiers::NONE }); }
            h.run_steps(3);
        };
        let at = row(&h, "127.0.0.1:9/files").expect("the server is in the list");
        press(&mut h, at, egui::PointerButton::Secondary);
        h.get_by_label("Edit server…").click();
        h.run_steps(3);
        h.get_all_by_label("Name").last().unwrap().focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.get_all_by_label("Name").last().unwrap().type_text("nas");
        h.run_steps(2);
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Save").last().unwrap().click();
        h.run_steps(4);
        assert_eq!(names(&core), [("nas".to_owned(), "anna@127.0.0.1:9/files".to_owned())]);
        let saved = core.saved_server(&core.saved_servers().unwrap()[0].id).unwrap();
        assert_eq!(saved.password.as_str(), "hidden-word", "it is still there");
        assert!(!h.state().log.iter().any(|entry| entry.text.contains("hidden-word")));

        // One click opens it.
        let at = row(&h, "nas").expect("the new name");
        press(&mut h, at, egui::PointerButton::Primary);
        assert_eq!(h.state().windows.len(), 2);
        h.state_mut().activate_workspace(&ctx, None);
        h.state_mut().park_filter.text = "nothing like it".into();
        h.run_steps(3);
        assert!(h.state().servers_in_list().is_empty());
        h.state_mut().park_filter.text = "NAS".into();
        h.run_steps(3);
        let at = row(&h, "nas").expect("found by its name");
        press(&mut h, at, egui::PointerButton::Secondary);
        h.get_by_label("Delete server…").click();
        h.run_steps(3);
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Delete").last().unwrap().click();
        h.run_steps(3);
        assert!(names(&core).is_empty() && h.state().saved_servers.is_empty());
    }

    #[test]
    fn login_password_keeps_focus_after_first_character() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(
                |ui, app: &mut BrosshApp| {
                    let tokens = Tokens::get(ui.ctx());
                    app.tab_body(ui, &tokens);
                },
                app,
            );
        harness.run();
        harness.get_by_label("Password").click();
        harness.run();
        for ch in ["a", "b", "c"] {
            harness.event(egui::Event::Text(ch.into()));
            harness.run();
        }
        assert_eq!(harness.state().form.password, "abc");
    }

    #[test]
    fn editor_updates_and_rename_keep_id_bump_revision_and_move_owned_data() {
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        app.form.name = "original".into();
        app.form.host = "127.0.0.1".into();
        app.form.user = "vsshtest".into();
        app.form.password = "first-password".into();
        app.form.preferences.notes = "keep my preferences".into();
        app.commit_form().unwrap();
        let initial = app.core.profile_infos().unwrap()[0].clone();
        let mut revision = initial.revision;
        for change in 0..4 {
            match change {
                0 => app.form.port = "22023".into(),
                1 => app.form.password = "second-password".into(),
                2 => app.form.cols += 1,
                _ => app.form.name = "renamed".into(),
            }
            app.commit_form().unwrap();
            let profiles = app.core.profile_infos().unwrap();
            assert_eq!(profiles.len(), 1);
            assert_eq!(profiles[0].id, initial.id);
            assert!(profiles[0].revision > revision);
            revision = profiles[0].revision;
        }
        assert_eq!(app.form.original.as_deref(), Some("renamed"));
        assert!(app.core.profile("original").is_err());
        assert!(app.core.get_profile_preferences("original").is_err());
        assert_eq!(
            app.core.get_profile_preferences("renamed").unwrap().1.notes,
            "keep my preferences"
        );
        assert!(!app.core.has_stored_password("original"));
        assert!(app.core.has_stored_password("renamed"));
        app.commit_form().unwrap();
        assert_eq!(app.core.profile_infos().unwrap()[0].revision, revision);
    }

    #[test]
    fn fresh_host_alias_updates_one_stable_profile() {
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        app.form.host = "127.0.0.01".into();
        app.form.user = "vsshtest".into();
        app.form.port = "22022".into();
        let name = app.commit_form().unwrap();
        let before = app.core.profile_infos().unwrap()[0].clone();
        app.form = ProfileForm::new(&app.settings);
        app.form.host = "127.0.0.1".into();
        app.form.user = "vsshtest".into();
        app.form.port = "22022".into();
        assert_eq!(app.commit_form().unwrap(), name);
        app.commit_form().unwrap();
        let profiles = app.core.profile_infos().unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, before.id);
        assert!(profiles[0].revision > before.revision);
    }

    #[test]
    fn fresh_form_reuses_identity_and_reports_name_conflicts() {
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        app.form.host = "example.test".into();
        app.form.user = "operator".into();
        app.commit_form().unwrap();
        let revision = app.core.get_profile_preferences("example.test").unwrap().0;
        let profile_revision = app.core.profile_infos().unwrap()[0].revision;
        app.form = ProfileForm::new(&app.settings);
        app.form.host = "example.test".into();
        app.form.user = "operator".into();
        app.commit_form().unwrap();
        assert!(
            app.core.profile_infos().unwrap()[0].revision > profile_revision,
            "saving the same identity advances its revision"
        );
        app.form = ProfileForm::new(&app.settings);
        app.form.host = "example.test".into();
        app.form.user = "operator".into();
        app.form.cols += 1;
        assert_eq!(app.stored_name(), "example.test");
        app.commit_form().unwrap();
        app.commit_form().unwrap();
        assert_eq!(app.core.profiles().unwrap().len(), 1);
        assert!(app.core.get_profile_preferences("example.test").unwrap().0 > revision);
        assert!(app.core.profile_infos().unwrap()[0].revision > profile_revision);
        app.form = ProfileForm::new(&app.settings);
        app.form.host = "other.test".into();
        app.form.user = "operator".into();
        app.form.name = "example.test".into();
        assert_eq!(app.stored_name(), "example.test");
        assert!(app
            .login_blocker()
            .unwrap()
            .contains("different host identity"));
        assert!(app.commit_form().is_err());
        assert!(app.form.error.as_deref().unwrap().contains("example.test"));
        assert_eq!(app.core.profiles().unwrap().len(), 1);
        let mut duplicate = app.core.profile("example.test").unwrap();
        duplicate.name = "accidental copy".into();
        let updated = app.core.write_profile(duplicate, None, None).unwrap();
        assert_eq!(updated.id, app.core.profile_infos().unwrap()[0].id);
        assert_eq!(updated.profile.name, "accidental copy");
        app.reload_profiles();
        app.form.name.clear();
        app.form.host = "example.test".into();
        assert_eq!(app.commit_form().unwrap(), "accidental copy");
        assert_eq!(app.core.profiles().unwrap().len(), 1);
    }

    #[test]
    fn log_filters_compose_case_insensitive_and_remain_view_state() {
        let (_dir, _rt, mut state) = app();
        state.log(LogLevel::Info, "Connected to Prod-DB");
        state.log(LogLevel::Warning, "Retrying Prod-DB");
        state.log(LogLevel::Error, "Bad password");
        state.log_filter_text = "prod-db".into();
        state.log_levels = [false, true, true];

        let visible: Vec<_> = state
            .log
            .iter()
            .filter(|entry| state.log_entry_visible(entry))
            .collect();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].text, "Retrying Prod-DB");
        assert_eq!(state.log.len() - visible.len(), 3);


        let (_other_dir, _other_rt, reopened) = app();
        assert!(reopened.log_filter_text.is_empty());
        assert_eq!(reopened.log_levels, [true; 3]);
    }

    #[test]
    fn profile_column_formats_successful_and_failed_attempt_outcomes() {
        assert_eq!(
            profile_attempt_result_label(vault_core::ProfileAttemptOutcome::Connected),
            "Result: connected"
        );
        assert_eq!(
            profile_attempt_result_label(vault_core::ProfileAttemptOutcome::AuthenticationRejected),
            "Result: authentication rejected"
        );
        assert_eq!(
            profile_attempt_result_label(vault_core::ProfileAttemptOutcome::HostKeyRejected),
            "Result: host key rejected"
        );
        assert_eq!(
            profile_attempt_result_label(vault_core::ProfileAttemptOutcome::TransportFailed),
            "Result: connection failed"
        );
        assert_eq!(
            profile_attempt_result_label(vault_core::ProfileAttemptOutcome::Cancelled),
            "Result: cancelled"
        );
    }

    #[test]
    fn park_rows_use_stable_profile_identity_tags_and_operator_order() {
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        app.core
            .save_profile(
                Profile {
                    certificate: None,
                    name: "production-db".into(),
                    host: "db01.example.test".into(),
                    port: 2222,
                    user: "operator".into(),
                    auth_method: AuthMethod::Agent,
                    secret_id: None,
                    forwarding: vec![],
                    terminal: TerminalPreferences::default(),
                },
                None,
                None,
            )
            .expect("save profile");
        let (revision, mut preferences) =
            app.core.get_profile_preferences("production-db").unwrap();
        preferences.park.tag = Some("production".into());
        app.core
            .save_profile_preferences("production-db", revision, &preferences)
            .unwrap();
        app.reload_profiles();

        let row = app
            .park_rows
            .iter()
            .find(|row| row.profile_name == "production-db")
            .expect("park row");
        assert_eq!(row.host, "db01.example.test");
        assert_eq!(row.port, 2222);
        assert_eq!(row.tag.as_deref(), Some("production"));
        assert!(!row.favourite);
        assert_eq!(row.order, 0);
        assert_eq!(
            app.park_index.matching_ids(
                &app.park_rows,
                &crate::server_park::ParkFilter {
                    text: "OPERATOR".into(),
                    ..Default::default()
                }
            ),
            vec![row.id.as_str()]
        );
    }

    #[test]
    fn flat_park_defaults_to_plain_named_rows_in_operator_order() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        for name in ["zeta", "alpha", "middle"] {
            app.core
                .save_profile(
                    Profile {
                        certificate: None,
                        name: name.into(),
                        host: format!("{name}.test"),
                        port: 22,
                        user: "operator".into(),
                        auth_method: AuthMethod::Agent,
                        secret_id: None,
                        forwarding: vec![],
                        terminal: TerminalPreferences::default(),
                    },
                    None,
                    None,
                )
                .unwrap();
        }
        app.reload_profiles();
        assert_eq!(
            app.settings.server_park.grouping,
            crate::settings::ParkGrouping::Flat
        );
        assert_eq!(
            app.settings.server_park.density,
            crate::settings::ParkDensity::Compact
        );

        for row in &mut app.park_rows {
            row.order = if row.profile_name == "zeta" { 0 } else { 1 };
        }
        app.park_index.rebuild(&app.park_rows);
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(
                |ui, app: &mut BrosshApp| {
                    if !app.fonts_installed {
                        app.apply_theme(ui.ctx());
                        return;
                    }
                    let tokens = Tokens::get(ui.ctx());
                    let ctx = ui.ctx().clone();
                    ui.horizontal(|ui| app.profile_view_menus(ui));
                    app.park_header(ui);
                    app.park_list(ui, &tokens, &ctx);
                },
                app,
            );
        harness.run();
        harness.get_by_label("Profiles");
        harness.get_by_label("Search hosts, users, tags, profiles");
        harness.get_by_label("Filter profiles");
        harness.get_by_label("New");
        assert!(harness.query_by_label("Select all matching").is_none());
        assert!(harness.query_by_label("Showing 3 of 3 hosts").is_none());
        assert!(harness
            .query_by_label("Collapse group Hosts, 3 hosts, Idle")
            .is_none());
        assert!(harness.query_by_label("Add favorite").is_none());
        assert!(harness.query_by_label("Not tried").is_none());
        let y = |name: &str| {
            harness.get_by_label(&format!("Idle: {name}.test operator@{name}.test:22, profile {name}, Not connected yet, tag untagged, not favorite")).rect().min.y
        };
        assert!(y("zeta") < y("alpha"));
        assert!(y("alpha") < y("middle"));
        harness.get_by_label("Idle: zeta.test operator@zeta.test:22, profile zeta, Not connected yet, tag untagged, not favorite").click();
        harness.run();
        let zeta_id = harness
            .state()
            .park_rows
            .iter()
            .find(|row| row.profile_name == "zeta")
            .unwrap()
            .id
            .clone();
        assert_eq!(
            harness.state().park_selection.active.as_deref(),
            Some(zeta_id.as_str())
        );
        assert_eq!(harness.state().park_selection.selected.len(), 1);
        let alpha_label =
            "Idle: alpha.test operator@alpha.test:22, profile alpha, Not connected yet, tag untagged, not favorite";
        let alpha_rect = harness.get_by_label(alpha_label).rect();
        assert!(
            alpha_rect.width() > 500.0,
            "Flat list item spans its row: {alpha_rect:?}"
        );
        assert_eq!(alpha_rect.height(), 26.0);
        let name_cell = harness.get_by_label("alpha").rect();
        let host_cell = harness.get_by_label("alpha.test:22").rect();
        assert!((name_cell.center().y - host_cell.center().y).abs() < 1.0);
        let other_host = harness.get_by_label("middle.test:22").rect();
        assert!((host_cell.left() - other_host.left()).abs() < 1.0);

        let blank_space = egui::pos2(alpha_rect.right() - 4.0, alpha_rect.center().y);
        harness.event(egui::Event::PointerMoved(blank_space));
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos: blank_space,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        harness.run();
        let alpha_id = harness
            .state()
            .park_rows
            .iter()
            .find(|row| row.profile_name == "alpha")
            .unwrap()
            .id
            .clone();
        assert_eq!(
            harness.state().park_selection.active.as_deref(),
            Some(alpha_id.as_str()),
            "clicking empty space at the row edge selects the full Flat row"
        );

        let long_host = "long-host-".repeat(40);
        let long_name = "long-profile-".repeat(40);
        let row = harness
            .state_mut()
            .park_rows
            .iter_mut()
            .find(|row| row.id == alpha_id)
            .unwrap();
        row.host = long_host.clone();
        row.profile_name = long_name.clone();
        row.user = "long-user-".repeat(40);
        harness.run();
        let long_cell = harness.get_by_label(&format!("{long_host}:22")).rect();
        let long_title = harness.get_by_label(&long_name).rect();
        assert!(long_cell.height() <= 18.0);
        assert!(long_title.height() <= 18.0);
        assert!(long_title.right() <= long_cell.left() + 1.0);
        assert!(long_cell.right() <= alpha_rect.right());
        assert!((long_cell.center().y - long_title.center().y).abs() < 1.0);
    }

    #[test]
    fn park_window_filters_rows_prunes_selection_and_opens_selected_export() {
        use egui_kittest::kittest::Queryable;

        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        for (name, host, tag) in [
            ("alpha", "alpha.example.test", "production"),
            ("beta", "beta.example.test", "production"),
            ("gamma", "gamma.example.test", "lab"),
        ] {
            app.core
                .save_profile(
                    Profile {
                        certificate: None,
                        name: name.into(),
                        host: host.into(),
                        port: 22,
                        user: "operator".into(),
                        auth_method: AuthMethod::Agent,
                        secret_id: None,
                        forwarding: vec![],
                        terminal: TerminalPreferences::default(),
                    },
                    None,
                    None,
                )
                .expect("save profile");
            let (revision, mut preferences) = app.core.get_profile_preferences(name).unwrap();
            preferences.park.tag = Some(tag.into());
            app.core
                .save_profile_preferences(name, revision, &preferences)
                .unwrap();
        }
        app.reload_profiles();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();
        harness.state_mut().settings.server_park.grouping = crate::settings::ParkGrouping::Tag;
        harness.state_mut().settings.server_park.density = crate::settings::ParkDensity::Compact;
        harness.run();
        harness.get_by_label("Showing 3 of 3 hosts");
        harness.get_by_label("Idle: alpha.example.test operator@alpha.example.test:22, profile alpha, Not connected yet, tag production, not favorite");
        harness
            .get_by_label("Idle: alpha.example.test operator@alpha.example.test:22, profile alpha, Not connected yet, tag production, not favorite")
            .hover();
        harness.run();

        assert!(harness.query_by_label("Open terminal").is_none());
        assert!(harness.query_by_label("Open SFTP").is_none());

        harness
            .get_by_label("Collapse group production, 2 hosts, Idle")
            .click();
        harness.run();
        assert!(harness
            .query_all_by(|node| node
                .label()
                .or(node.value())
                .is_some_and(|value| value.contains("profile beta")))
            .next()
            .is_none());

        harness.get_by_label("Filter profiles").click();
        harness.run_steps(3);
        harness.get_by_label("Select all matching").click();
        harness.run();
        assert_eq!(harness.state().park_selection.selected.len(), 3);
        harness
            .get_by_label("Expand group production, 2 hosts, Idle")
            .click();
        harness.run();
        harness.get_by_label("3 selected").click();
        harness.run_steps(3);
        harness.get_by_label("Export selected");
        harness.get_by_label("Export selected").click();
        harness.run();
        match harness
            .state()
            .profile_dialog
            .as_ref()
            .expect("export dialog")
        {
            ProfileDialog::Bundles {
                export_names: Some(names),
                ..
            } => assert_eq!(names.len(), 3),
            _ => panic!("unexpected dialog opened for selected profile export"),
        }
        harness.state_mut().profile_dialog = None;

        harness
            .get_by_label("Search hosts, users, tags, profiles")
            .click();
        harness.run();
        harness
            .get_by_label("Search hosts, users, tags, profiles")
            .type_text("beta");
        harness.run();
        assert_eq!(harness.state().park_selection.selected.len(), 1);
        harness.get_by_label("Showing 1 of 3 hosts");
        assert_eq!(
            harness
                .state()
                .park_selection
                .selected
                .iter()
                .next()
                .unwrap(),
            &harness
                .state()
                .park_rows
                .iter()
                .find(|row| row.profile_name == "beta")
                .unwrap()
                .id
        );
    }

    #[test]
    fn park_bulk_delete_continues_after_one_stale_host_and_reports_it() {
        use egui_kittest::kittest::Queryable;

        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        for name in ["stale", "beta", "gamma"] {
            app.core
                .save_profile(
                    Profile {
                        certificate: None,
                        name: name.into(),
                        host: format!("{name}.example.test"),
                        port: 22,
                        user: "operator".into(),
                        auth_method: AuthMethod::Agent,
                        secret_id: None,
                        forwarding: vec![],
                        terminal: TerminalPreferences::default(),
                    },
                    None,
                    None,
                )
                .expect("save profile");
        }
        app.reload_profiles();
        app.settings.server_park.grouping = crate::settings::ParkGrouping::Tag;
        app.save_settings();
        let mut harness = egui_kittest::Harness::builder()
            .with_max_steps(16)
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();


        harness.state_mut().park_rows[0].profile_name = "stale".into();
        let rows = harness.state().park_rows.clone();
        harness.state_mut().park_index.rebuild(&rows);
        harness.run();
        harness.get_by_label("Filter profiles").click();
        harness.run_steps(3);
        harness.get_by_label("Select all matching").click();
        harness.run();
        assert_eq!(harness.state().park_selection.selected.len(), 3);
        harness.get_by_label("3 selected").click();
        harness.run_steps(3);
        harness.get_by_label("Delete selected").click();
        harness.run_steps(3);
        assert_eq!(harness.state().core.profile_infos().unwrap().len(), 3);
        harness.get_by_label("Delete").click();
        harness.run();

        assert!(
            harness.state().core.profile_infos().unwrap().len() < 3,
            "successful deletions continue after the stale row fails"
        );
        assert!(harness
            .state()
            .log
            .iter()
            .any(|entry| entry.level == LogLevel::Error && entry.text.contains("stale:")));
    }

    #[test]
    fn park_bulk_connect_reports_each_host_failure_and_continues() {
        use egui_kittest::kittest::Queryable;

        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        for index in 0..3 {
            let name = format!("missing-{index}");
            app.core
                .save_profile(
                    Profile {
                        certificate: None,
                        name: name.clone(),
                        host: format!("{name}.example.test"),
                        port: 22,
                        user: "operator".into(),
                        auth_method: AuthMethod::Password,
                        secret_id: Some(format!("absent-password:{name}")),
                        forwarding: vec![],
                        terminal: TerminalPreferences::default(),
                    },
                    None,
                    None,
                )
                .expect("save profile");
        }
        app.reload_profiles();
        app.settings.server_park.grouping = crate::settings::ParkGrouping::Tag;
        app.save_settings();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([800.0, 620.0])
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();
        harness.get_by_label("Filter profiles").click();
        harness.run_steps(3);
        harness.get_by_label("Select all matching").click();
        harness.run();
        assert_eq!(harness.state().park_selection.selected.len(), 3);
        harness.get_by_label("3 selected").click();
        harness.run_steps(3);
        harness.get_by_label("Connect selected").click();
        harness.run();


        // Windows asks several name services before it gives up.
        for _ in 0..1500 {
            if (0..3).all(|index| {
                harness.state().log.iter().any(|entry| {
                    entry.level == LogLevel::Error
                        && entry.text.contains(&format!("missing-{index}:"))
                })
            }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            harness.run();
        }
        for index in 0..3 {
            assert!(
                harness
                    .state()
                    .log
                    .iter()
                    .any(|entry| entry.level == LogLevel::Error
                        && entry.text.contains(&format!("missing-{index}:"))),
                "missing per-host failure for missing-{index}"
            );
        }
    }

    #[test]
    fn park_disconnect_failure_notice_names_the_profile() {
        let (_dir, _rt, app) = app();
        app.log_out_session(usize::MAX as u64, "offline-db");
        for _ in 0..50 {
            if let Ok(UiEvent::Notice { text, error }) = app.events.try_recv() {
                assert!(error);
                assert!(
                    text.contains("Could not disconnect 'offline-db':"),
                    "{text}"
                );
                assert!(text.contains("no such session"), "{text}");
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("disconnect failure notice was not delivered");
    }

    #[test]
    fn profile_name_conflict_is_resolved_through_the_minimum_size_editor() {
        use egui_kittest::kittest::Queryable;

        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        app.form.host = "saved.example.test".into();
        app.form.user = "operator".into();
        app.commit_form().unwrap();
        app.form = ProfileForm::new(&app.settings);
        app.form.host = "different.example.test".into();
        app.form.user = "operator".into();
        app.form.name = "saved.example.test".into();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();

        harness.get_by_label("Save and connect").click();
        harness.run();
        assert_eq!(harness.state().core.profile_infos().unwrap().len(), 1);
        assert!(harness.state().core.sessions().is_empty());
        let draft_label = "Idle: different.example.test operator@different.example.test:22, profile Unsaved host, Not connected yet, tag untagged, not favorite";
        harness.get_by_label(draft_label).click_secondary();
        harness.run();
        harness.get_by_label("Save host as profile").click();
        harness.run();
        assert!(harness
            .state()
            .form
            .error
            .as_deref()
            .unwrap()
            .contains("different host identity"));
        assert_eq!(harness.state().core.profile_infos().unwrap().len(), 1);
        harness.get_by_label("Name").click();
        harness.run();
        harness.key_combination_modifiers(egui::Modifiers::COMMAND, &[egui::Key::A]);
        harness.get_by_label("Name").type_text("second-host");
        harness.run();
        assert!(harness.state().login_blocker().is_none());
        harness.get_by_label(draft_label).click_secondary();
        harness.run();
        harness.get_by_label("Save host as profile").click();
        harness.run();
        assert_eq!(
            harness.state().form.original.as_deref(),
            Some("second-host")
        );
        assert!(harness.state().form.error.is_none());
        assert_eq!(harness.state().core.profile_infos().unwrap().len(), 2);
        assert_eq!(
            harness
                .state()
                .core
                .profile("saved.example.test")
                .unwrap()
                .host,
            "saved.example.test"
        );
        assert_eq!(
            harness.state().core.profile("second-host").unwrap().host,
            "different.example.test"
        );
    }

    #[test]
    fn park_rename_keeps_one_stable_host_row_at_minimum_size() {
        use egui_kittest::kittest::Queryable;

        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        app.form.host = "same.example.test".into();
        app.form.user = "operator".into();
        app.commit_form().unwrap();
        let source_id = app.core.profile_infos().unwrap()[0].id.clone();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();
        let row_label = |name: &str| {
            format!(
            "Idle: same.example.test operator@same.example.test:22, profile {name}, Not connected yet, tag untagged, not favorite"
        )
        };
        harness
            .get_by_label(&row_label("same.example.test"))
            .click_secondary();
        harness.run();
        harness.get_by_label("Rename profile…").click();
        harness.run_steps(3);
        harness.get_by_label("New name").focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.get_by_label("New name").type_text("same.example.test copy");
        harness.run();
        harness.get_by_label("Rename").click();
        harness.run();
        harness.run();
        let profiles = harness.state().core.profile_infos().unwrap();
        assert_eq!(profiles.len(), 1);
        let renamed = profiles
            .iter()
            .find(|p| p.name == "same.example.test copy")
            .unwrap();
        assert_eq!(renamed.id, source_id);
        assert!(renamed.revision > 1);
        harness.get_by_label("Profiles");
        harness
            .get_by_label(&row_label("same.example.test copy"))
            .click_secondary();
        harness.run();
        harness.get_by_label("Edit profile").click();
        harness.run();
        assert_eq!(
            harness.state().form.original.as_deref(),
            Some("same.example.test copy")
        );
        assert!(!harness.state().form.differs_from(&harness.state().baseline));
        assert_eq!(harness.state().core.profile_infos().unwrap().len(), 1);
    }

    #[test]
    fn park_context_menu_exposes_saved_profile_actions_by_name() {
        use egui_kittest::kittest::Queryable;

        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        app.core
            .save_profile(
                Profile {
                    certificate: None,
                    name: "context-host".into(),
                    host: "context.example.test".into(),
                    port: 22,
                    user: "operator".into(),
                    auth_method: AuthMethod::Agent,
                    secret_id: None,
                    forwarding: vec![],
                    terminal: TerminalPreferences::default(),
                },
                None,
                None,
            )
            .expect("save profile");
        app.reload_profiles();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();
        harness.get_by_label("Idle: context.example.test operator@context.example.test:22, profile context-host, Not connected yet, tag untagged, not favorite").click_secondary();
        harness.run();
        for action in [
            "Connect",
            "Edit profile",
            "Rename profile…",
            "Delete profile…",
            "Copy connection string",
            "Edit tag",
            "Organize",
            "Open terminal",
            "Open SFTP",
            "Open with",
        ] {
            harness.get_by_label(action);
        }
        harness.get_by_label("Open with").click();
        harness.run_steps(3);
        for action in ["Open RDP", "Open VNC", "Open Mosh", "Open System Monitor"] {
            harness.get_by_label(action);
        }
    }

    #[test]
    fn a_tag_from_the_list_leaves_the_open_profile_ready_to_save() {
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        app.form.name = "tagged".into();
        app.form.host = "tagged.example.test".into();
        app.form.user = "operator".into();
        app.commit_form().unwrap();
        app.load_profile("tagged");
        app.form.preferences.notes = "typed before the tag".into();
        app.change_park("tagged", |park| park.tag = Some("Office".into())).unwrap();
        app.change_park("tagged", |park| park.connect_on_startup = true).unwrap();
        assert!(app.form.differs_from(&app.baseline), "what was typed is still there to save");
        app.commit_form().expect("the open profile can be saved");
        let (revision, saved) = app.core.get_profile_preferences("tagged").unwrap();
        assert_eq!((saved.park.tag.as_deref(), saved.park.connect_on_startup, saved.notes.as_str()), (Some("Office"), true, "typed before the tag"));

        // A page that is older for another reason is still refused.
        app.load_profile("tagged");
        let mut other = saved.clone();
        other.notes = "from elsewhere".into();
        app.core.save_profile_preferences("tagged", revision, &other).unwrap();
        app.form.preferences.options.ipv6 = true;
        app.change_park("tagged", |park| park.tag = None).unwrap();
        assert!(app.commit_form().is_err());
        assert_eq!(app.core.get_profile_preferences("tagged").unwrap().1.notes, "from elsewhere");
    }

    #[test]
    fn profile_list_ignores_the_keyboard_and_connects_on_double_click() {
        use egui_kittest::kittest::Queryable;

        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        app.core
            .save_profile(
                Profile {
                    certificate: None,
                    name: "keyboard-target".into(),
                    host: "keyboard-target.example.test".into(),
                    port: 22,
                    user: "operator".into(),
                    auth_method: AuthMethod::Password,
                    secret_id: Some("absent-password:keyboard-target".into()),
                    forwarding: vec![],
                    terminal: TerminalPreferences::default(),
                },
                None,
                None,
            )
            .expect("save profile");
        app.core
            .save_profile(
                Profile {
                    certificate: None,
                    name: "keyboard-next".into(),
                    host: "keyboard-next.example.test".into(),
                    port: 22,
                    user: "operator".into(),
                    auth_method: AuthMethod::Password,
                    secret_id: Some("absent-password:keyboard-next".into()),
                    forwarding: vec![],
                    terminal: TerminalPreferences::default(),
                },
                None,
                None,
            )
            .expect("save second profile");
        app.reload_profiles();
        app.settings.server_park.grouping = crate::settings::ParkGrouping::Tag;
        app.save_settings();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([800.0, 620.0])
            .with_step_dt(1.0 / 60.0)
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();
        harness
            .get_by_label("Search hosts, users, tags, profiles")
            .click();
        harness.run();
        let connecting = |app: &BrosshApp| {
            !app.pending_connects.is_empty()
                || !app.core.challenges().is_empty()
                || app.log.iter().any(|entry| entry.level == LogLevel::Error)
        };
        for key in [
            egui::Key::ArrowDown,
            egui::Key::ArrowUp,
            egui::Key::Space,
            egui::Key::F10,
            egui::Key::Enter,
        ] {
            harness.key_press_modifiers(egui::Modifiers::SHIFT, key);
            harness.key_press(key);
            harness.run_steps(3);
        }
        assert!(harness.state().park_selection.active.is_none());
        assert!(harness.state().park_selection.selected.is_empty());
        assert!(harness.query_by_label("Open SFTP").is_none(), "Shift+F10 opens no menu");
        assert!(!connecting(harness.state()), "Enter does not connect");

        let row = harness
            .get_by_label_contains("profile keyboard-target,")
            .rect()
            .center();
        harness.event(egui::Event::PointerMoved(row));
        for pressed in [true, false, true, false] {
            harness.event(egui::Event::PointerButton {
                pos: row,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        harness.run();
        assert!(
            harness
                .state()
                .pending_connects
                .iter()
                .any(|name| name == "keyboard-target")
                || !harness.state().core.challenges().is_empty()
                || harness
                    .state()
                    .log
                    .iter()
                    .any(|entry| entry.level == LogLevel::Error
                        && entry.text.contains("keyboard-target:")),
            "a double click did not dispatch the row through Core"
        );
    }

    #[test]
    fn nonempty_unsaved_host_is_a_row_and_new_host_does_not_replace_it() {
        let (_dir, _rt, mut app) = app();
        app.form.host = "draft.example.test".into();
        app.form.user = "operator".into();
        app.sync_park_draft();
        assert_eq!(app.park_rows.len(), 1);
        assert!(app.park_rows[0].unsaved);
        app.new_profile();
        assert_eq!(app.form.host, "draft.example.test");
        assert!(app.park_rows[0].unsaved);
        app.reset_profile();
        app.sync_park_draft();
        assert!(app.park_rows.is_empty());
    }




    #[test]
    fn profile_file_dialogs_carry_a_body_and_a_typed_path() {
        let saved = crate::profile_ui::SaveAsDraft {
            path: "/tmp/web.vssh".into(),
            password: "file pass".into(),
            confirm: "file pass".into(),
            ..Default::default()
        };
        assert_eq!(saved.path, "/tmp/web.vssh");
        assert!(saved.error.is_none());
        const { assert!(crate::profile_ui::MIN_FILE_PASSWORD >= 4, "a file password is at least four characters") };
        let loaded = crate::profile_ui::LoadDraft {
            path: "/tmp/web.vssh".into(),
            password: "file pass".into(),
            ..Default::default()
        };
        assert!(
            loaded.report.is_none(),
            "nothing is known before the file opens"
        );
        assert_eq!(loaded.password, "file pass");
    }

    #[test]
    fn profile_bundle_window_uses_picker_results_and_core_handlers() {
        use egui_kittest::{kittest::Queryable, Harness};
        let (dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let mut form = ProfileForm::new(&app.settings);
        form.name = "bundle-web".into();
        form.host = "web.example".into();
        form.user = "alice".into();
        let (p, _) = form.to_profile().unwrap();
        app.core
            .save_profile(p, Some("must-not-leave-vault"), None)
            .unwrap();
        let (preference_revision, mut portable_preferences) =
            app.core.get_profile_preferences("bundle-web").unwrap();
        portable_preferences.park.tag = Some("production".into());
        app.core
            .save_profile_preferences("bundle-web", preference_revision, &portable_preferences)
            .unwrap();
        let original_id = app
            .core
            .profile_infos()
            .unwrap()
            .into_iter()
            .find(|profile| profile.name == "bundle-web")
            .unwrap()
            .id;
        app.settings.server_park.rows.insert(
            original_id.clone(),
            crate::settings::ParkRowPreferences {
                favourite: true,
                order: 3,
            },
        );
        let path = dir.path().join("profiles.json");
        let mut h = Harness::builder()
            .with_size([800.0, 620.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run();
        h.get_by_label("Profile").click();
        h.run();
        h.get_by_label("Profile bundles…").click();
        h.run();
        if let Some(ProfileDialog::Bundles { export, .. }) = &mut h.state_mut().profile_dialog {
            export.picker.complete_with(Some(path.clone()));
        }
        h.run();
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("must-not-leave-vault"));
        h.state().core.delete_profile("bundle-web").unwrap();
        if let Some(ProfileDialog::Bundles { import, .. }) = &mut h.state_mut().profile_dialog {
            import.picker.complete_with(Some(path.clone()));
        }
        h.run();
        assert_eq!(
            h.state().core.profile("bundle-web").unwrap().host,
            "web.example"
        );
        assert_eq!(
            h.state()
                .core
                .get_profile_preferences("bundle-web")
                .unwrap()
                .1
                .park
                .tag
                .as_deref(),
            Some("production"),
            "an imported profile carries its host tag"
        );
        let imported_id = h
            .state()
            .core
            .profile_infos()
            .unwrap()
            .into_iter()
            .find(|profile| profile.name == "bundle-web")
            .unwrap()
            .id;
        assert_ne!(imported_id, original_id, "imports receive local stable IDs");
        let park = &mut h.state_mut().settings.server_park;
        let imported_row = *park.ensure_row(imported_id);
        assert_eq!(
            imported_row,
            crate::settings::ParkRowPreferences {
                favourite: false,
                order: 4,
            },
            "the imported profile gets a fresh local arrangement at the end of the operator's ordering"
        );
        assert!(
            !park.rows.contains_key(&original_id),
            "deleting the prior profile removes its local arrangement"
        );
        assert!(!h.state().core.has_stored_password("bundle-web"));
        if let Some(ProfileDialog::Bundles { import, .. }) = &mut h.state_mut().profile_dialog {
            import.picker.complete_with(Some(path));
        }
        h.run();
        if let Some(ProfileDialog::Bundles { import, .. }) = &h.state().profile_dialog {
            assert!(
                import.message.as_ref().unwrap().1,
                "duplicate import is refused"
            );
        }
        assert_eq!(h.state().core.profiles().unwrap().len(), 1);
        h.run();
        h.get_by_label("Close").click();
        h.run();
        assert!(h.state().profile_dialog.is_none());
    }

    fn document_harness(app: BrosshApp) -> egui_kittest::Harness<'static, BrosshApp> {
        egui_kittest::Harness::builder()
            .with_size([850.0, 680.0])
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app)
    }




    fn export_document_window() -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        egui_kittest::Harness<'static, BrosshApp>,
        std::path::PathBuf,
        String,
    ) {
        use egui_kittest::kittest::Queryable;
        let (dir, rt, mut source) = app();
        source.core.unlock(b"correct horse").unwrap();
        let key = source
            .core
            .generate_key_with_passphrase(
                keyring::KeyType::Ed25519,
                "travel-key",
                "portable",
                Some("key-passphrase"),
            )
            .unwrap();
        let mut form = ProfileForm::new(&source.settings);
        form.name = "travel-web".into();
        form.host = "127.0.0.1".into();
        form.port = "9".into();
        form.user = "alice".into();
        form.auth = AuthMethod::PublicKey;
        form.key_id = Some(key.id);
        let (profile, _) = form.to_profile().unwrap();
        source.core.save_profile(profile, None, None).unwrap();
        source.core.lock_vault();
        source.core.unlock(b"correct horse").unwrap();
        source.reload_profiles();
        source.load_profile("travel-web");
        let path = dir.path().join("travel.vssh");
        source.profile_pick_kind = Some(crate::file_pick::PickKind::Save);
        source.profile_picker.complete_with(Some(path.clone()));
        let mut h = document_harness(source);
        h.run();
        h.run();
        type_into(&mut h, "File password", "file-password");
        type_into(&mut h, "Repeat", "file-password");
        h.get_by_label("Save").click();
        h.run();
        assert!(path.is_file(), "window wrote a sealed file");
        assert!(
            vault_core::ProfileFile::open(&path, "file-password")
                .unwrap()
                .client_key
                .unwrap()
                .passphrase_protected
        );
        (dir, rt, h, path, key.fingerprint)
    }

    fn load_document_window(
        h: &mut egui_kittest::Harness<'static, BrosshApp>,
        path: &std::path::Path,
        password: &str,
    ) {
        use egui_kittest::kittest::Queryable;
        h.state_mut().queue_profile_document(path.into());
        h.run();
        h.run();
        assert!(
            matches!(&h.state().profile_dialog, Some(ProfileDialog::Load(d)) if d.header.as_ref().is_some_and(|h| h.format == 1))
        );
        type_into(h, "File password", password);
        h.get_by_label("Load").click();
        h.run();
        h.run();
    }

    #[test]
    fn profile_document_window_round_trip_with_locked_key_and_rename() {
        use egui_kittest::kittest::Queryable;
        let (_source_dir, _source_rt, _source_window, path, fingerprint) = export_document_window();
        let (_fresh_data, _rt, target) = app();
        target.core.unlock(b"fresh vault password").unwrap();
        assert!(target.core.keys().is_empty());
        let mut h = document_harness(target);
        load_document_window(&mut h, &path, "file-password");
        assert!(
            matches!(&h.state().profile_dialog, Some(ProfileDialog::Load(d)) if d.report.as_ref().is_some_and(|r| r.key_locked && !r.origin.is_empty()))
        );
        h.get_by_label("Import as").focus();
        h.run();
        h.key_combination_modifiers(egui::Modifiers::COMMAND, &[egui::Key::A]);
        h.get_by_label("Import as").type_text("renamed-web");
        h.run();
        h.run();

        h.query_all_by_label("Import").last().unwrap().click();
        h.run();
        h.run();
        assert_eq!(h.state().form.original.as_deref(), Some("renamed-web"));
        let imported = h.state().core.profile("renamed-web").unwrap();
        let id = imported.secret_id.as_deref().unwrap();
        assert_eq!(h.state().core.keys()[0].fingerprint, fingerprint);
        assert!(h.state().core.key_is_encrypted(id).unwrap());
        assert!(!h.state().core.key_is_unlocked(id));
        assert!(h
            .query_all_by(|n| n
                .label()
                .or(n.value())
                .is_some_and(|l| l.contains("locked. Connecting")))
            .next()
            .is_some());
        h.get_by_label("Open terminal").click();
        h.run();
        assert!(h.query_by_label("Key passphrase").is_some());
        type_into(&mut h, "Key passphrase", "wrong-key-passphrase");
        h.get_by_label("Unlock and log in").click();
        h.run();
        h.run();
        assert!(h.state().key_login.as_ref().unwrap().2.is_some());
        assert!(h.state().core.sessions().is_empty());
        h.get_by_label("Cancel").click();
        h.run();
        let id = h.state().form.key_id.clone().unwrap();
        h.state().core.unlock_key(&id, "key-passphrase").unwrap();
        assert!(h.state().core.key_is_unlocked(&id));
    }

    #[test]
    fn profile_document_window_rejects_bad_password_truncation_and_header_splice() {
        use egui_kittest::kittest::Queryable;
        let (source_dir, _source_rt, _source_window, path, _) = export_document_window();
        let bytes = std::fs::read(&path).unwrap();
        let truncated = source_dir.path().join("truncated.vssh");
        std::fs::write(&truncated, &bytes[..12]).unwrap();
        let alternate = source_dir.path().join("alternate.vssh");
        let portable = vault_core::ProfileFile::open(&path, "file-password").unwrap();
        vault_core::ProfileFile::new(portable)
            .write(&alternate, "file-password")
            .unwrap();
        let mut swapped = bytes.clone();

        swapped[..50].copy_from_slice(&std::fs::read(&alternate).unwrap()[..50]);
        let splice = source_dir.path().join("spliced.vssh");
        std::fs::write(&splice, swapped).unwrap();
        for (file, password, has_header) in [
            (&path, "wrong-password", true),
            (&truncated, "file-password", false),
            (&splice, "file-password", true),
        ] {
            let (_fresh_data, _rt, target) = app();
            target.core.unlock(b"fresh vault password").unwrap();
            let mut h = document_harness(target);
            if has_header {
                load_document_window(&mut h, file, password);
            } else {
                h.state_mut().queue_profile_document(file.into());
                h.run();
                h.run();
                assert!(h.query_by_label("File password").is_none());
            }
            assert!(
                matches!(&h.state().profile_dialog, Some(ProfileDialog::Load(d)) if d.error.is_some() && d.report.is_none())
            );
            assert!(h.state().core.profiles().unwrap().is_empty());
            assert!(h.state().core.keys().is_empty());
            assert!(h.state().form.original.is_none());
            h.get_by_label("Cancel").click();
            h.run();
            h.run();
            assert!(h.state().profile_dialog.is_none());
        }
    }

    #[test]
    fn profile_document_window_missing_credentials_and_extra_file_are_honest() {
        use egui_kittest::kittest::Queryable;
        let (dir, rt, target) = app();
        target.core.unlock(b"fresh vault password").unwrap();
        let mut form = ProfileForm::new(&target.settings);
        form.name = "no-key".into();
        form.host = "127.0.0.1".into();
        form.user = "alice".into();
        form.auth = AuthMethod::PublicKey;
        form.key_id = Some("foreign-vault-id".into());
        let (profile, _) = form.to_profile().unwrap();
        let path = dir.path().join("without-secret.vssh");
        vault_core::ProfileFile::new(vault_core::PortableProfile {
            origin: "other-machine".into(),
            profile,
            preferences: Default::default(),
            password: None,
            rdp_password: None,
            client_key: None,
        })
        .write(&path, "file-password")
        .unwrap();

        rt.block_on(
            target
                .core
                .execute(brossh_control::Command::OpenProfileFile {
                    path: path.display().to_string(),
                }),
        )
        .unwrap();
        rt.block_on(
            target
                .core
                .execute(brossh_control::Command::OpenProfileFile {
                    path: "/ignored-second.vssh".into(),
                }),
        )
        .unwrap();
        let mut h = document_harness(target);
        h.run();
        h.run();
        assert!(h
            .state()
            .log
            .iter()
            .any(|l| l.text.contains("additional file was ignored")));
        type_into(&mut h, "File password", "file-password");
        h.get_by_label("Load").click();
        h.run();
        h.run();

        h.query_all_by_label("Import").last().unwrap().click();
        h.run();
        h.run();
        assert_eq!(h.state().form.original.as_deref(), Some("no-key"));
        assert!(h.state().form.key_id.is_none(), "foreign ID was discarded");
        assert!(h
            .query_all_by(|n| n
                .label()
                .or(n.value())
                .is_some_and(|l| l.contains("Client key is missing")))
            .next()
            .is_some());
        h.get_by_label("Open terminal").click();
        h.run();
        assert!(h.state().keys_open);
        assert_eq!(
            h.state().core.connecting_count(),
            0,
            "asks for a key before connecting"
        );
    }









    #[test]
    fn minimum_size_editor_remains_usable_with_open_session() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let size = egui::vec2(760.0, 560.0);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(size)
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();
        let ctx = harness.ctx.clone();
        harness.state_mut().open_network_scanner(&ctx);
        harness.run();
        harness.get_by_label("Profile editor").click();
        harness.run();
        assert_eq!(harness.state().windows.len(), 1);
        assert_eq!(harness.state().workspace_active, None);
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, size).expand(0.5);
        for label in ["Profile editor", "Network Scanner", "Address", "Save and connect", "Show password"] {
            let node = harness.get_by_label(label);
            assert!(!node.accesskit_node().is_disabled(), "{label} should be enabled");
            let rect = node.rect();
            assert!(rect.is_positive() && bounds.contains_rect(rect), "{label} at {rect:?} must fit within {bounds:?}");
        }
    }

    #[test]
    fn acceptance_at_the_minimum_size_live_rows_live_disabled_rows_explained() {
        use egui_kittest::kittest::{by, NodeT, Queryable};
        use egui_kittest::Harness;
        const SIZE: egui::Vec2 = egui::vec2(760.0, 560.0);
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let mut harness = Harness::builder()
            .with_size(SIZE)
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness
            .ctx
            .all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE).expand(0.5);
        let live: &[(EditorTab, &[&str])] = &[
            (
                EditorTab::Login,
                &[
                    "Address",
                    "User",
                    "Password",
                    "Settings of SSH",
                ],
            ),
            (
                EditorTab::Terminal,
                &[
                    "X11 forwarding",
                    "Forward the authentication agent",
                    "Backspace sends ^H",
                    "Application cursor keys",
                    "PuTTY function keys",
                    "Shift+F1 sends F11",
                    "Beep on a bell",
                    "Close the terminal",
                    "Run a command after login",
                ],
            ),
            (
                EditorTab::Options,
                &[
                    "Log out when the last window is closed",
                    "Show the server's login banner",
                    "Prefer IPv6",
                    "Connect from (local address)",
                ],
            ),
        ];
        // Settings that can never be changed must not take up room in the editor.
        let removed = ["Use bvterm if available", "Code page", "MIT-Magic-Cookie-1", "Use trusted LSP providers only", "Profile scope"];


        let named =
            |label: &'static str| by().predicate(move |n| n.label().as_deref() == Some(label));
        let enabled_node = |h: &Harness<'_, BrosshApp>, label: &'static str| {
            h.query_all(named(label))
                .any(|n| !n.accesskit_node().is_disabled())
        };
        let mut failures = Vec::new();



        let mut body_right: Option<f32> = None;
        // Framed icon/text buttons round their two edges independently on the pixel grid.
        let edge_rounding = 1.0 / harness.ctx.pixels_per_point();
        for tab in [EditorTab::Login, EditorTab::Terminal, EditorTab::Options] {
            harness.state_mut().tab = tab;
            harness.run();
            for label in live
                .iter()
                .filter(|(t, _)| *t == tab)
                .flat_map(|(_, l)| l.iter())
            {
                if !enabled_node(&harness, label) {
                    failures.push(format!("{tab:?}: {label} should be live"));
                }
            }
            for label in removed {
                if harness.query_all(named(label)).next().is_some() {
                    failures.push(format!("{tab:?}: {label} is a control nobody can use"));
                }
            }
            let help = harness
                .query_all(named("Save and connect"))
                .map(|n| n.rect().max.x)
                .fold(0.0, f32::max);
            match body_right {
                None => body_right = Some(help),
                Some(edge) if help > edge + edge_rounding => failures.push(format!(
                    "{tab:?}: content is {:.1} px wider than the tab body (Help edge {help:.3}, reference {edge:.3}); rightmost controls: {:?}",
                    help - edge,
                    harness.query_all(by().predicate(|n| n.label().is_some()))
                        .filter(|n| n.rect().max.x >= edge - 1.0)
                        .map(|n| (format!("{:?}", n.accesskit_node().label()), n.rect())).collect::<Vec<_>>()
                )),
                Some(_) => {}
            }
            for node in harness.query_all(by().predicate(|n| n.label().is_some())) {
                let r = node.rect();
                if r.is_positive() && !window.contains_rect(r) {
                    failures.push(format!(
                        "{tab:?}: {:?} at {r:?} extends past the window",
                        node.accesskit_node().label()
                    ));
                }
            }
        }

        harness.state_mut().tab = EditorTab::Login;
        harness.run();
        if enabled_node(&harness, "Obfuscation keyword") {
            failures.push("Login: keyword editable while obfuscation is off".into());
        }
        harness.get_by_label("Settings of SSH").click();
        harness.run_steps(30);
        if !enabled_node(&harness, "Save the password in the vault") {
            failures.push("Login: saving the password should be live".into());
        }
        harness.get_by_label("Network options").click();
        harness.run_steps(12);
        harness.get_by_label("Enable obfuscation").click();
        harness.run();
        if !enabled_node(&harness, "Obfuscation keyword") {
            failures.push("Login: keyword not editable once obfuscation is on".into());
        }
        assert!(
            failures.is_empty(),
            "{} failure(s):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn desktop_notifications_last_as_long_as_popup_settings_say() {
        let duration = crate::settings::PopupDuration::Normal;
        let n = desktop_notification("t", "b", duration);
        assert_eq!(n.summary, "t");
        assert_eq!(
            n.timeout,
            notify_rust::Timeout::Milliseconds((duration.seconds() * 1000.0) as u32)
        );
    }


    #[test]
    fn editor_saves_without_connecting() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"editor test").unwrap();
        app.form.name = "saved-only".into();
        app.form.host = "host.example.test".into();
        app.form.user = "operator".into();
        let mut h = login_harness(app);
        h.get_by_label("Help");
        h.get_by_label("Save").click();
        h.run();
        assert_eq!(h.state().core.profile("saved-only").unwrap().host, "host.example.test");
        assert!(h.state().core.sessions().is_empty());
        assert!(h.state().pending_connects.is_empty());
    }

    fn login_harness(app: BrosshApp) -> egui_kittest::Harness<'static, BrosshApp> {
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(760.0, 560.0))
            .with_max_steps(16)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();
        harness
    }

    fn type_into(harness: &mut egui_kittest::Harness<'_, BrosshApp>, label: &str, text: &str) {
        use egui_kittest::kittest::Queryable;
        harness.get_by_label(label).click();
        harness.run();
        harness.get_by_label(label).type_text(text);
        harness.run();
    }

    fn log_in_is_live(harness: &egui_kittest::Harness<'_, BrosshApp>) -> bool {
        use egui_kittest::kittest::{NodeT, Queryable};
        !harness
            .get_by_label("Save and connect")
            .accesskit_node()
            .is_disabled()
    }




    #[test]
    fn log_in_on_a_fresh_profile_stores_it_and_connects() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let mut harness = login_harness(app);
        type_into(&mut harness, "Address", "127.0.0.1:1");
        type_into(&mut harness, "User", "me");
        type_into(&mut harness, "Password", "pw");
        assert!(
            log_in_is_live(&harness),
            "Log in is grey with host, user and password filled in"
        );
        harness.get_by_label("Save and connect").click();
        harness.run();
        let app = harness.state();
        let errors: Vec<_> = app
            .log
            .iter()
            .filter(|e| e.text.starts_with("Cannot log in"))
            .map(|e| e.text.as_str())
            .collect();
        assert!(errors.is_empty(), "login refused: {errors:?}");
        assert_eq!(
            app.form.original.as_deref(),
            Some("127.0.0.1"),
            "stored under the host"
        );
        let stored = app.core.profiles().expect("profiles");
        assert!(stored
            .iter()
            .any(|p| p.name == "127.0.0.1" && p.port == 1 && p.user == "me"));
        assert!(
            app.core.has_stored_password("127.0.0.1"),
            "the typed password is kept"
        );
        assert!(
            !app.form.differs_from(&app.baseline),
            "the editor holds the stored copy"
        );
    }



    #[test]
    fn log_in_on_a_loaded_profile_with_a_typed_password_stores_it() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let mut form = ProfileForm::new(&Settings::default());
        form.name = "web".into();
        form.host = "127.0.0.1".into();
        form.port = "1".into();
        form.user = "me".into();
        let (profile, _) = form.to_profile().expect("valid profile");
        app.core.save_profile(profile, None, None).expect("save");
        app.reload_profiles();
        app.load_profile("web");
        assert!(!app.core.has_stored_password("web"));
        app.form.store_password = true;
        let mut harness = login_harness(app);
        type_into(&mut harness, "Password", "pw");
        harness.get_by_label("Open terminal").click();
        harness.run();
        let app = harness.state();
        assert!(
            app.core.has_stored_password("web"),
            "the typed password is stored"
        );
        assert_eq!(
            app.core.profiles().expect("profiles").len(),
            1,
            "updated, not copied"
        );
    }


    #[test]
    fn log_in_with_nothing_filled_in_says_what_is_missing() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let mut harness = login_harness(app);
        assert!(log_in_is_live(&harness));
        harness.get_by_label("Save and connect").click();
        harness.run();
        let last = harness
            .state()
            .log
            .last()
            .map(|e| e.text.clone())
            .unwrap_or_default();
        assert_eq!(
            last,
            "Enter a host name or address first."
        );
        type_into(&mut harness, "Address", "example.test");
        harness.get_by_label("Save and connect").click();
        harness.run();
        let last = harness
            .state()
            .log
            .last()
            .map(|e| e.text.clone())
            .unwrap_or_default();
        assert_eq!(last, "Cannot log in: The profile needs a user name.");
        assert!(
            harness
                .state()
                .core
                .profiles()
                .expect("profiles")
                .is_empty(),
            "nothing stored"
        );
    }

    #[test]
    fn acceptance_every_tab_and_dialog_renders_with_named_controls() {
        use egui_kittest::Harness;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let mut harness = Harness::builder()
            .with_size([1100.0, 760.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        let mut failures = Vec::new();
        let mut check = |harness: &mut Harness<'_, BrosshApp>, what: String| {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| harness.run()));
            if let Err(e) = r {
                let msg = e
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                failures.push(format!(
                    "{what}: {}",
                    msg.lines().take(6).collect::<Vec<_>>().join(" | ")
                ));
            }
        };
        for tab in EditorTab::ALL {
            harness.state_mut().tab = tab;
            check(&mut harness, format!("{tab:?}"));
        }
        type Open = fn(&mut BrosshApp);
        let dialogs: [(&str, Open); 8] = [
            ("app settings", |a| {
                a.open_preferences(settings_dialogs::Page::General)
            }),
            ("popup settings", |a| {
                a.open_preferences(settings_dialogs::Page::Notifications)
            }),
            ("proxy settings", |a| {
                a.proxy = Some(crate::proxy_ui::ProxyDialog::open(
                    &a.core,
                    a.form.original.as_deref(),
                    Some(&a.form.preferences),
                ))
            }),
            ("client key manager", |a| a.keys_open = true),
            ("host key manager", |a| a.host_keys_open = true),
            ("load profile", |a| {
                a.profile_dialog = Some(ProfileDialog::Load(crate::profile_ui::LoadDraft {
                    path: "/tmp/web.vssh".into(),
                    ..Default::default()
                }))
            }),
            ("save profile as", |a| {
                a.profile_dialog = Some(ProfileDialog::SaveAs(crate::profile_ui::SaveAsDraft {
                    path: "/tmp/web.vssh".into(),
                    ..Default::default()
                }))
            }),
            ("all closed", |a| {
                a.app_settings_draft = None;
                a.proxy = None;
                a.keys_open = false;
                a.host_keys_open = false;
                a.profile_dialog = None;
            }),
        ];
        harness.state_mut().tab = EditorTab::Login;
        for (name, open) in dialogs {
            open(harness.state_mut());
            check(&mut harness, name.to_string());
            if name != "all closed" {
                let a = harness.state_mut();
                a.app_settings_draft = None;
                a.proxy = None;
                a.keys_open = false;
                a.host_keys_open = false;
                a.profile_dialog = None;
                check(&mut harness, format!("{name} closed"));
            }
        }
        assert!(
            failures.is_empty(),
            "{} failure(s):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }




    #[test]
    fn acceptance_opens_terminal_and_sftp_child_windows() {
        use egui_kittest::{kittest::Queryable, Harness};
        let (_dir, rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let port = rt.block_on(ssh_transport::testing::spawn_server());
        let profile = vault_core::Profile {
            certificate: None,
            name: "child-windows".into(),
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            auth_method: AuthMethod::Password,
            secret_id: None,
            forwarding: vec![],
            terminal: Default::default(),
        };
        app.core
            .save_profile(profile, Some(ssh_transport::testing::PASSWORD), None)
            .expect("save profile");
        let live = rt
            .block_on(
                app.core
                    .login("child-windows", Some(HostKeyPolicy::TrustOnFirstUse)),
            )
            .expect("connect");
        let attached = rt
            .block_on(app.core.login("child-windows", None))
            .expect("attach to existing profile session");
        assert_eq!(
            attached.id, live.id,
            "opening another view reuses the SSH session"
        );
        let mut harness = Harness::builder()
            .with_size([1100.0, 760.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        let ctx = harness.ctx.clone();
        harness.state_mut().open_terminal(&ctx, live.id);
        harness.state_mut().open_sftp(&ctx, live.id);
        harness.run_steps(5);
        assert_eq!(harness.state().windows.len(), 2);
        assert!(harness
            .state()
            .windows
            .iter()
            .any(|w| w.title().contains("terminal")));
        assert!(harness
            .state()
            .windows
            .iter()
            .any(|w| w.title().contains("SFTP")));
        harness.get_by_label("Compare directories");
        for label in ["Transfers", "Log"] {
            assert!(harness.get_all_by_label(label).count() > 0);
        }
        assert!(harness.query_by_label("Upload queue").is_none());
        assert!(harness.query_by_label("Download queue").is_none());
        harness.get_by_label("Local files");
        harness.get_by_label("Remote files");
        let live = harness
            .state()
            .core
            .sessions()
            .into_iter()
            .find(|s| s.profile.name == "child-windows")
            .expect("session remains open");
        rt.block_on(harness.state().core.close_session(live.id))
            .expect("close session");
        harness.run_steps(2);
        assert!(
            harness.state().windows.is_empty(),
            "logout closes both child windows"
        );
    }



    #[test]
    fn enter_in_the_repeat_field_creates_the_vault() {
        use egui_kittest::{kittest::Queryable, Harness};
        let (_dir, _rt, app) = app();
        assert!(!app.core.is_unlocked());
        let mut h = Harness::builder()
            .with_size([800.0, 620.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run();
        h.get_by_label("Master password").focus();
        h.run();
        h.get_by_label("Master password").type_text("passwordx");
        h.run();
        h.get_by_label("Repeat master password").focus();
        h.run();
        h.get_by_label("Repeat master password")
            .type_text("passwordx");
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        h.run();
        assert!(h.state().core.is_unlocked(), "{:?}", h.state().unlock_error);
    }

    fn frames(ctx: &egui::Context, app: &mut BrosshApp, n: usize) {
        for _ in 0..n {
            ctx.run_ui(Default::default(), |ui| app.draw(ui))
                .textures_delta
                .clear();
        }
    }

    #[test]
    fn profile_form_round_trip_and_validation() {
        let s = Settings::default();
        let mut f = ProfileForm::new(&s);
        f.name = "web".into();
        f.host = "web.example".into();
        f.user = "me".into();
        assert_eq!(f.to_profile().expect("no password: asked at login").1, None);
        f.password = "pw".into();
        let (p, pw) = f.to_profile().expect("valid");
        assert_eq!(
            (p.port, pw.as_deref()),
            (22, Some("pw")),
            "blank port is the default port"
        );
        assert!(f.port.is_empty(), "the form keeps the blank");
        let mut e = ProfileForm::edit(&p);
        assert!(e.password.is_empty(), "the stored password is never shown");
        assert_eq!(e.to_profile().expect("edit keeps password").1, None);
        e.auth = AuthMethod::None;
        let (no_auth, secret) = e.to_profile().expect("none auth profile");
        assert_eq!(no_auth.auth_method, AuthMethod::None);
        assert_eq!(no_auth.secret_id, None);
        assert_eq!(secret, None);
        e.port = "x".into();
        assert!(e.to_profile().is_err());
        e.port = "22".into();
        e.auth = AuthMethod::PublicKey;
        assert!(e.to_profile().is_err(), "public key needs a key");
    }

    #[test]
    fn tab_strip_contains_only_profile_editor_tabs() {
        let labels: Vec<_> = EditorTab::ALL.iter().map(|t| t.label()).collect();
        assert_eq!(
            labels,
            [
                "Login", "Options", "Terminal", "Unlock", "SFTP", "C2S", "S2C",
                "SSH", "Notes", "About"
            ]
        );
    }



    #[test]
    fn classic_dialog_automation_contract() {
        use settings_dialogs::Page::*;
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"fixture only").unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut gaps = std::collections::BTreeSet::new();
        let mut check = |app: &mut BrosshApp, page: &str| {
            let mut draw = || ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200., 800.))),
                ..Default::default()
            }, |ui| app.draw(ui));
            for _ in 0..3 { draw().textures_delta.clear(); }
            let mut output = draw();
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.expect("AccessKit tree");
            let mut seen = std::collections::BTreeSet::new();
            for (_, node) in &tree.nodes {
                if let Some(id) = node.author_id() {
                    if !seen.insert(id) { gaps.insert(format!("{page} duplicate {id}")); }
                } else if matches!(node.role(), egui::Role::Button | egui::Role::CheckBox |
                    egui::Role::TextInput | egui::Role::PasswordInput | egui::Role::ComboBox |
                    egui::Role::Slider | egui::Role::RadioButton | egui::Role::Link) {
                    gaps.insert(format!("{page} {:?} {:?}", node.role(), node.label()));
                }
            }
            assert!(!seen.is_empty(), "{page}: empty tree");
        };
        for page in [General, Appearance, Profiles, Terminal, Notifications, Proxy, Assistant, Snippets, Scanner, Updates] {
            app.open_preferences(page);
            check(&mut app, &format!("{page:?}"));
        }
        app.app_settings_draft = None;
        app.proxy = Some(crate::proxy_ui::ProxyDialog::open(&app.core, None, Some(&app.form.preferences)));
        check(&mut app, "proxy");
        app.proxy = None;
        app.keys_open = true;
        check(&mut app, "client keys");
        app.keys_open = false;
        app.host_keys_open = true;
        check(&mut app, "host keys");
        app.host_keys_open = false;
        app.clipboard_open = true;
        check(&mut app, "clipboard");
        app.clipboard_open = false;
        app.telnet_dialog = Some(TelnetDialog { host: String::new(), port: "23".into() });
        check(&mut app, "telnet");
        app.telnet_dialog = None;
        app.serial_dialog = Some(SerialDialog { path: String::new(), config: "9600".into() });
        check(&mut app, "serial");
        app.serial_dialog = None;
        app.webdav_dialog = Some(Default::default());
        check(&mut app, "remote");
        app.webdav_dialog = None;
        app.profile_dialog = Some(ProfileDialog::Load(Default::default()));
        check(&mut app, "load");
        app.profile_dialog = Some(ProfileDialog::SaveAs(Default::default()));
        check(&mut app, "save");
        app.profile_dialog = None;
        app.banner = Some(("fixture".into(), "notice".into()));
        check(&mut app, "banner");
        assert!(gaps.is_empty(), "{}", gaps.into_iter().collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn automation_contract_across_editor_tabs() {
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"fixture only").unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        for tab in EditorTab::ALL {
            app.tab = tab;
            let render = |app: &mut BrosshApp| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.,800.))),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| app.draw(ui));
                output.textures_delta.clear();
                output
            };
            let _ = render(&mut app);
            let tree = render(&mut app).platform_output.accesskit_update.expect("AccessKit tree");
            let mut ids = std::collections::BTreeSet::new();
            for (_, node) in &tree.nodes {
                if let Some(id) = node.author_id() {
                    if id.starts_with("shiba.") {
                        assert!(ids.insert(id), "duplicate {id} on {tab:?}");
                        assert!(id.split('.').all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')), "{id}");
                    }
                } else if matches!(node.role(),
                    egui::Role::Button | egui::Role::CheckBox | egui::Role::TextInput |
                    egui::Role::ComboBox | egui::Role::Slider | egui::Role::RadioButton)
                {
                    panic!("unmapped {tab:?} {:?} {:?}", node.role(), node.label());
                }
            }
            for path in ["header.settings", "header.profile", "header.tools", "profiles.new",
                "profiles.search", "profiles.filter", "tabs.login", "tabs.terminal", "tabs.options",
                "tabs.ssh", "tabs.files", "tabs.tunnels", "tabs.unlock", "tabs.notes",
                "status.mcp", "agents.panel", "agents.pause"] {
                assert!(ids.contains(format!("shiba.{path}").as_str()), "missing {path} on {tab:?}");
            }
            assert_eq!(ids.contains("shiba.login.address"), tab == EditorTab::Login);
            assert_eq!(ids.contains("shiba.terminal.copy_on_select"), tab == EditorTab::Terminal);
        }
    }

    #[test]
    fn editor_renders_every_tab() {
        let (_d, _rt, mut app) = app();
        let ctx = egui::Context::default();
        frames(&ctx, &mut app, 2);
        app.core.unlock(b"correct horse").expect("unlock");
        let mut p = ProfileForm::new(&Settings::default());
        p.name = "web".into();
        p.host = "127.0.0.1".into();
        p.port = "1".into();
        p.user = "me".into();
        p.password = "pw".into();
        let (profile, pw) = p.to_profile().expect("profile");
        app.core
            .save_profile(profile, pw.as_deref(), None)
            .expect("save");
        app.reload_profiles();
        app.profile_dialog = Some(ProfileDialog::Load(Default::default()));
        frames(&ctx, &mut app, 1);
        app.profile_dialog = None;
        app.load_profile("web");
        assert_eq!(app.form.original.as_deref(), Some("web"));
        app.form.host = "edited".into();
        assert!(
            app.form.differs_from(&app.baseline),
            "an edit makes the profile dirty"
        );
        app.reset_profile();
        assert!(!app.form.differs_from(&app.baseline));
        assert_eq!(
            app.form.host, "127.0.0.1",
            "Reset returns to the loaded profile"
        );
        app.form.preferences.options.open_terminal_on_login = true;
        assert!(
            app.form.differs_from(&app.baseline),
            "a persisted tab preference makes the profile dirty"
        );
        app.reset_profile();
        assert!(!app.form.differs_from(&app.baseline));
        app.open_preferences(settings_dialogs::Page::General);
        app.keys_open = true;
        app.host_key = Some(HostKeyPrompt {
            profile: "web".into(),
            host: "127.0.0.1:1".into(),
            expected: "SHA256:a".into(),
            presented: "SHA256:b".into(),
        });
        for tab in EditorTab::ALL {
            app.tab = tab;
            frames(&ctx, &mut app, 1);
        }
        app.tab = EditorTab::Login;
        for m in [
            AuthMethod::Password,
            AuthMethod::PublicKey,
            AuthMethod::Agent,
            AuthMethod::KeyboardInteractive,
        ] {
            app.form.auth = m;
            frames(&ctx, &mut app, 1);
        }
        app.form.auth = AuthMethod::Password;
        assert_eq!(
            app.title,
            product_title(),
            "logged out: the plain product title"
        );
        app.new_profile();
        assert!(app.form.original.is_none());
        frames(&ctx, &mut app, 1);
    }

    #[test]
    fn profile_preferences_survive_closing_and_reopening_the_core() {
        let (dir, rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let mut form = ProfileForm::new(&Settings::default());
        form.name = "reopen".into();
        form.host = "example.test".into();
        form.user = "alice".into();
        form.auth = AuthMethod::Agent;
        form.preferences.options.reconnect = true;
        form.preferences.options.open_terminal_on_login = true;
        form.preferences.services.sftp_start_directory = "/srv/work".into();
        form.preferences.rdp.computer = "desktop.example:3390".into();
        let (profile, password) = form.to_profile().expect("valid profile");
        app.core
            .save_profile(profile, password.as_deref(), None)
            .expect("save profile");
        app.core
            .save_profile_preferences("reopen", 0, &form.preferences)
            .expect("save preferences");
        drop(app);

        let (tx, _rx) = std::sync::mpsc::channel();
        let reopened =
            Core::new(Paths::under(dir.path()), rt.handle().clone(), tx).expect("reopen core");
        reopened
            .unlock(b"correct horse")
            .expect("unlock reopened vault");
        let (revision, saved) = reopened
            .get_profile_preferences("reopen")
            .expect("load saved settings");
        assert_eq!(revision, 1);
        assert!(saved.options.reconnect);
        assert!(saved.options.open_terminal_on_login);
        assert_eq!(saved.services.sftp_start_directory, "/srv/work");
        assert_eq!(saved.rdp.computer, "desktop.example:3390");
    }



    #[test]
    fn host_key_dialog_answers_through_the_core() {
        use egui_kittest::kittest::Queryable;
        use egui_kittest::Harness;
        use ssh_transport::{HostKeyPrompt, Outcome};
        let (_d, rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let facts = HostKeyFacts {
            host: "203.0.113.5".into(),
            port: 2222,
            algorithm: "RSA".into(),
            bits: Some(2048),
            sha256: "ebwkSa05k1AGYg5kfnR3KaLBT0tuV".into(),
            md5: "b0:af:e4".into(),
            bubblebabble: "xorit-syseb".into(),
        };
        let mut h = Harness::builder()
            .with_size([820.0, 640.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        let ask = |h: &Harness<'_, BrosshApp>| {
            let reg = h.state().core.challenge_registry().clone();
            let prompt = HostKeyPrompt::new(reg.clone(), reg.new_attempt(), "web");
            let facts = facts.clone();
            rt.spawn(async move {
                reg.ask_host_key(&prompt, facts, HostKeyQuestion::Unknown)
                    .await
            })
        };
        let open = |h: &mut Harness<'_, BrosshApp>| {
            for _ in 0..100 {
                h.step();
                if h.query_by_label("Accept for This Connection").is_some() {

                    h.step();
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the dialog did not open");
        };
        for (button, expected) in [
            ("Accept for This Connection", HostKeyAnswer::AcceptOnce),
            ("Accept and Save", HostKeyAnswer::AcceptAndSave),
            ("Cancel", HostKeyAnswer::Cancel),
        ] {
            let task = ask(&h);
            open(&mut h);
            h.get_by_label("New host key");
            h.get_by_label("Connecting to 203.0.113.5:2222");
            h.get_by_label("Host key algorithm: RSA, size: 2048 bits.");
            h.get_by_label("ebwkSa05k1AGYg5kfnR3KaLBT0tuV");
            h.get_by_label(button).click();
            h.step();
            assert_eq!(
                rt.block_on(task).expect("join"),
                Outcome::Answered(expected),
                "{button}"
            );
            h.step();
            assert!(
                h.query_by_label("Accept for This Connection").is_none(),
                "the dialog closes once answered"
            );
        }
    }




    #[test]
    fn user_authentication_dialog_answers_through_the_core() {
        use egui_kittest::kittest::Queryable;
        use egui_kittest::Harness;
        use ssh_transport::{AuthOutcome, PromptContext};
        let (_d, rt, mut app) = app();
        app.core.unlock(b"correct horse").expect("unlock");

        app.tab = EditorTab::Notes;
        let mut h = Harness::builder()
            .with_size([820.0, 640.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        let ask = |h: &Harness<'_, BrosshApp>, q: AuthQuestion| {
            let reg = h.state().core.challenge_registry().clone();
            let prompt = PromptContext::new(reg.clone(), reg.new_attempt(), "web");
            rt.spawn(async move { reg.ask_auth(&prompt, q).await })
        };
        let open = |h: &mut Harness<'_, BrosshApp>| {
            for _ in 0..100 {
                h.step();
                if h.query_by_label("OK").is_some() {
                    h.step();
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the dialog did not open");
        };

        let task = ask(
            &h,
            AuthQuestion::Password {
                user: "bvcap".into(),
                retry: true,
                error: Some("The password was not accepted.".into()),
            },
        );
        open(&mut h);
        h.get_by_label("The password was not accepted.");
        h.get_by_label("Change password");
        h.get_by_role_and_label(egui::accesskit::Role::PasswordInput, "Password")
            .type_text("s3cret");
        h.step();

        h.key_press(egui::Key::Enter);
        h.step();
        h.step();
        assert_eq!(
            rt.block_on(task).expect("join"),
            AuthOutcome::Answered(AuthAnswer::Password(zeroize::Zeroizing::new(
                "s3cret".into()
            )))
        );

        let prompts = vec![
            ("Password: ".to_string(), false),
            ("Code: ".to_string(), true),
        ];
        let task = ask(
            &h,
            AuthQuestion::KeyboardInteractive {
                name: "Two questions".into(),
                instruction: "Answer both.".into(),
                prompts,
            },
        );
        open(&mut h);
        h.get_by_label("Answer both.");

        h.get_by_role_and_label(egui::accesskit::Role::PasswordInput, "Password:")
            .focus();
        h.step();
        h.get_by_role_and_label(egui::accesskit::Role::PasswordInput, "Password:")
            .type_text("pw");
        h.step();
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Code:")
            .focus();
        h.step();
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Code:")
            .type_text("123456");
        h.step();
        h.get_by_label("OK").click();
        h.step();
        let z = |s: &str| zeroize::Zeroizing::new(s.to_string());
        assert_eq!(
            rt.block_on(task).expect("join"),
            AuthOutcome::Answered(AuthAnswer::Responses(vec![z("pw"), z("123456")]))
        );

        let task = ask(
            &h,
            AuthQuestion::Password {
                user: "bvcap".into(),
                retry: false,
                error: None,
            },
        );
        open(&mut h);
        h.get_by_label("Cancel").click();
        h.step();
        assert_eq!(rt.block_on(task).expect("join"), AuthOutcome::Cancelled);
        h.step();
        assert!(
            h.query_by_label("OK").is_none(),
            "the dialog closes once answered"
        );
        assert!(h.state().auth_input.is_none(), "typed values are dropped");
    }



    #[test]
    fn popup_settings_and_warning_popups() {
        use egui_kittest::kittest::{NodeT, Queryable};
        use egui_kittest::Harness;
        let (_d, _rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let mut h = Harness::builder()
            .with_size([820.0, 640.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(2);
        let ok_enabled =
            |h: &Harness<'_, BrosshApp>| !h.get_by_label("OK").accesskit_node().is_disabled();

        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("Notifications").click();
        h.run_steps(2);
        assert!(!ok_enabled(&h), "nothing changed yet");
        h.get_by_label("On information logs").click();
        h.run_steps(2);
        assert!(ok_enabled(&h));
        h.get_by_label("OK").click();
        h.run_steps(2);
        assert!(h.state().settings.popups.on_information, "OK applies");
        assert!(
            h.query_by_label("Popup display duration").is_none(),
            "the dialog closed"
        );

        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("Notifications").click();
        h.run_steps(2);
        h.get_by_label("When reconnecting").click();
        h.run_steps(1);
        h.get_by_label("OK").click();
        h.run_steps(2);
        assert!(h.state().settings.popups.when_reconnecting);

        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("Notifications").click();
        h.run_steps(2);
        h.get_by_label("On error logs").click();
        h.run_steps(1);
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(
            h.state().settings.popups.on_error,
            "Cancel drops the change"
        );


        h.state_mut().log(LogLevel::Warning, "Disk nearly full.");
        h.state_mut().log(LogLevel::Info, "Loaded profile 'x'.");
        h.run_steps(2);
        assert_eq!(h.state().popups.len(), 2);
        h.state_mut().settings.popups.on_information = false;
        h.state_mut().popups.clear();
        h.state_mut().log(LogLevel::Info, "Quiet line.");
        assert!(h.state().popups.is_empty(), "information is off by default");
        h.state_mut().log(LogLevel::Error, "Something failed.");
        h.run_steps(2);
        assert_eq!(
            h.get_all_by_label("Something failed.").count(),
            2,
            "in the log and in a popup"
        );
    }

    #[test]
    fn app_settings_opens_the_live_mcp_control_panel() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let mut h = egui_kittest::Harness::builder()
            .with_size([900.0, 760.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(2);
        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("AI & MCP").click();
        h.run_steps(3);
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Allow HTTP connections");
    }



    #[test]
    fn app_settings_dialog() {
        use egui_kittest::kittest::{NodeT, Queryable};
        use egui_kittest::Harness;
        let (_d, _rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let mut h = Harness::builder()
            .with_size([900.0, 760.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(2);
        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("Enable diagnostics logging");
        for row in [
            "When the window is closed",
            "New separate windows",
            "Prevent system sleep",
            "When logging out",
        ] {
            h.get_by_label(row);
        }
        assert!(
            !h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "When logging out")
                .accesskit_node()
                .is_disabled(),
            "logout behavior is selectable"
        );
        assert!(h.get_by_label("OK").accesskit_node().is_disabled());
        assert!(
            !h.state().settings.keep_running_on_close,
            "Always exit by default"
        );
        h.get_by_label("Enable diagnostics logging").scroll_to_me();
        h.run();
        h.get_by_label("Enable diagnostics logging").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "When the window is closed")
            .click();
        h.run_steps(2);
        h.get_by_label("Keep running while connected")
            .click();
        h.run_steps(2);
        assert!(!h.get_by_label("OK").accesskit_node().is_disabled());
        assert!(
            !h.state().settings.keep_running_on_close,
            "not applied before OK"
        );
        h.get_by_label("OK").scroll_to_me();
        h.run();
        h.get_by_label("OK").click();
        h.run_steps(2);
        assert!(h.state().settings.keep_running_on_close, "applied on OK");
        let saved = Settings::load(&h.state().core.paths.settings()).expect("saved");
        assert!(saved.keep_running_on_close, "and saved");
        assert!(saved.diagnostics_logging, "diagnostics on persists");
        h.get_by_label("Settings").click();
        h.run_steps(3);
        h.get_by_label("Find settings").focus();
        h.get_by_label("Find settings").type_text("density");
        h.run_steps(3);
        h.get_by_label("Compact");
        h.get_by_label("Clear search").click();
        h.run_steps(3);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Profile list").click();
        h.run_steps(3);
        for label in ["Flat", "Tag", "Hostname prefix"] { h.get_by_label(label); }
        h.get_by_label("Tag").click();
        h.run_steps(2);
        for (page, field) in [("Appearance", "Interface text size"), ("Terminal defaults", "Terminal font size"),
            ("Snippets", "Add snippet"), ("Updates", "Update manifest URL:"), ("Proxy & jump host", "Use proxy"),
            ("Network scanner", "Ports")] {
            h.get_by_label(page).click();
            h.run_steps(3);
            assert!(h.get_all_by_label(field).count() > 0, "{page} shows {field}");
        }
        h.get_by_label("Cancel").click();
        h.run_steps(3);

        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("Enable diagnostics logging").scroll_to_me();
        h.run();
        h.get_by_label("Enable diagnostics logging").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Prevent system sleep").scroll_to_me();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Prevent system sleep")
            .click();
        h.run_steps(1);
        h.get_by_label("OK").scroll_to_me();
        h.run();
        h.get_by_label("OK").click();
        h.run_steps(2);
        assert!(h.state().settings.prevent_sleep, "sleep preference applies");
        assert!(
            !h.state().settings.diagnostics_logging,
            "diagnostics toggles back off"
        );
        assert!(
            Settings::load(&h.state().core.paths.settings())
                .expect("saved")
                .prevent_sleep,
            "sleep preference persists"
        );
    }





    #[test]
    #[ignore]
    fn host_key_verification_dialog_against_a_real_server() {
        use egui_kittest::kittest::Queryable;
        use egui_kittest::Harness;
        use std::time::Instant;
        let var = |k: &str| std::env::var(k).ok();
        let (Some(host), Some(user), Some(agent)) = (
            var("BROSSH_TEST_HOST"),
            var("BROSSH_TEST_USER"),
            var("BROSSH_TEST_AGENT"),
        ) else {
            eprintln!("skipped: BROSSH_TEST_HOST / _USER / _AGENT not set");
            return;
        };
        let port: u16 = var("BROSSH_TEST_PORT")
            .and_then(|p| p.parse().ok())
            .unwrap_or(22);

        std::env::set_var("SSH_AUTH_SOCK", &agent);

        let (_d, _rt, app) = app();
        app.core.unlock(b"correct horse").expect("unlock");
        let profile = Profile {
            certificate: None,
            name: "live".into(),
            host: host.clone(),
            port,
            user,
            auth_method: AuthMethod::Agent,
            secret_id: None,
            forwarding: Vec::new(),
            terminal: TerminalPreferences {
                terminal_type: "xterm-256color".into(),
                columns: 80,
                rows: 24,
            },
        };
        app.core
            .save_profile(profile, None, None)
            .expect("save profile");
        let known_hosts = app.core.paths.known_hosts();
        let recorded = || {
            ssh_transport::KnownHosts::open(&known_hosts)
                .expect("known_hosts")
                .fingerprints(&host, port)
        };

        let mut h = Harness::builder()
            .with_size([820.0, 640.0])
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.state_mut().reload_profiles();
        h.state_mut().load_profile("live");
        h.step();


        fn until(
            h: &mut Harness<'_, BrosshApp>,
            what: &str,
            done: impl Fn(&Harness<'_, BrosshApp>) -> bool,
        ) {
            let deadline = Instant::now() + Duration::from_secs(15);
            while !done(h) {
                if Instant::now() >= deadline {
                    let st = h.state();
                    let log: Vec<_> = st.log.iter().map(|e| e.text.as_str()).collect();
                    panic!(
                        "timed out waiting for {what}: pending={:?} open challenges={} log={log:?}",
                        st.pending_connects,
                        st.core.challenges().len()
                    );
                }
                std::thread::sleep(Duration::from_millis(30));
                h.step();
            }

            h.step();
        }
        let dialog_open =
            |h: &Harness<'_, BrosshApp>| h.query_by_label("Accept for This Connection").is_some();
        let connected = |h: &Harness<'_, BrosshApp>| h.state().live_session().is_some();
        let idle = |h: &Harness<'_, BrosshApp>| {
            !h.state().connecting() && h.state().live_session().is_none()
        };


        h.get_by_label("Open terminal").click();
        until(&mut h, "the dialog", dialog_open);
        h.step();
        h.get_by_label("New host key");
        h.get_by_label(&format!("Connecting to {host}:{port}"));
        h.get_by_label("Abort");
        let sha = match &h.state().core.challenges()[0].kind {
            ChallengeKind::HostKey { facts, .. } => facts.sha256.clone(),
            other => panic!("expected a host-key question, got {other:?}"),
        };
        h.get_by_label(&sha);
        h.get_by_label("Cancel").click();
        until(&mut h, "the cancelled login to finish", idle);
        assert!(
            h.state()
                .log
                .iter()
                .any(|e| e.text.contains("was not accepted")),
            "the refusal is logged"
        );
        assert!(recorded().is_empty(), "Cancel records nothing");


        h.get_by_label("Open terminal").click();
        until(&mut h, "the dialog", dialog_open);
        h.step();
        h.get_by_label("Accept for This Connection").click();
        until(&mut h, "the session", connected);
        assert!(recorded().is_empty(), "accept once writes nothing");
        until(&mut h, "the terminal channel", |h| {
            h.state()
                .log
                .iter()
                .any(|e| e.text == "Terminal channel opened.")
        });
        for line in [
            format!("Connecting to {host}:{port}."),
            "Host key accepted for this connection.".to_string(),
            "Attempting publickey authentication.".to_string(),
            "Authentication completed.".to_string(),
        ] {
            assert!(
                h.state().log.iter().any(|e| e.text == line),
                "log has {line:?}"
            );
        }
        assert_eq!(h.state().windows.len(), 1, "the terminal window opened");


        h.get_by_label("Log out").click_accesskit();
        h.get_by_label("Confirm logout");
        h.get_by_label("Cancel").click();
        assert!(connected(&h), "cancel keeps the session open");
        h.get_by_label("Log out").click_accesskit();
        h.get_by_label("Disconnect").click();
        until(&mut h, "log out", idle);
        until(&mut h, "the session's windows to close", |h| {
            h.state().windows.is_empty()
        });


        h.get_by_label("Open terminal").click_accesskit();
        until(&mut h, "the dialog", dialog_open);
        h.step();
        h.get_by_label("Accept and Save").click();
        until(&mut h, "the session", connected);
        assert_eq!(recorded(), vec![format!("SHA256:{sha}")]);


        h.get_by_label("Log out").click_accesskit();
        h.get_by_label("Disconnect").click();
        until(&mut h, "log out", idle);


        h.get_by_label("Open terminal").click_accesskit();
        until(&mut h, "the session", connected);
        assert!(h.state().core.challenges().is_empty());
    }

    #[test]
    fn clipboard_history_opens_from_the_menu_only_and_copies_are_recorded() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([760.0, 560.0])
            .with_context_setup(crate::theme::install_fonts)
            .build_ui_state(
                |ui, app: &mut BrosshApp| {
                    let ctx = ui.ctx().clone();
                    if crate::automation::named(ui.button("Copy host"), "test.copy_host").clicked() { ctx.copy_text("10.0.0.7".into()); }
                    if crate::automation::named(ui.button("Copy key"), "test.copy_key").clicked() {
                        ctx.copy_text("-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----".into());
                    }
                    app.clipboard_window(&ctx);
                    app.record_copies(&ctx);
                },
                app,
            );
        harness.run();
        assert!(harness.query_by_label("Clipboard history").is_none());
        harness.get_by_label("Copy host").click();
        harness.run();
        harness.get_by_label("Copy key").click();
        harness.run();
        assert_eq!(harness.state().clipboard.recent().collect::<Vec<_>>(), ["10.0.0.7"]);
        assert_eq!(harness.state().clipboard.skipped, 1);
        harness.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::V);
        harness.run();
        assert!(!harness.state().clipboard_open, "Ctrl+Shift+V pastes, it opens nothing");
        harness.state_mut().clipboard_open = true;
        harness.run();
        harness.get_by_label("Clipboard history");
        harness.get_by_label("Save as slot…");
    }

    #[test]
    fn sessions_open_as_workspace_tabs_and_close() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"correct horse").unwrap();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 700.0))
            .with_max_steps(16)
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        harness.run();
        let ctx = harness.ctx.clone();
        harness.state_mut().open_network_scanner(&ctx);
        harness.run();
        let id = harness.state().windows[0].viewport;
        assert!(!harness.state().windows[0].detached);
        assert_eq!(harness.state().workspace_active, Some(id));
        assert_eq!(harness.get_all_by_label("Network Scanner").count(), 2);
        harness.get_by_label("Hide profiles").click();
        harness.run();
        assert!(harness.query_by_label("Search hosts, users, tags, profiles").is_none());
        harness.get_by_label("Show profiles").click();
        harness.run();
        harness.get_by_label("Search hosts, users, tags, profiles");
        harness.get_by_label("All tabs").click();
        harness.run_steps(3);
        assert!(harness.get_all_by_label("Profile editor").count() >= 2);
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        harness.get_by_label("Profile editor").click();
        harness.run();
        assert_eq!(harness.state().workspace_active, None);
        harness.state_mut().open_network_scanner(&ctx);
        harness.run();
        assert_eq!(harness.state().windows.len(), 1, "the scanner tab is reused");
        assert_eq!(harness.state().workspace_active, Some(id));
        for modifiers in [egui::Modifiers::COMMAND, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT] {
            harness.key_press_modifiers(modifiers, egui::Key::W);
            harness.run();
        }
        assert_eq!(harness.state().windows.len(), 1, "no key closes a tab");
        let zoom = ctx.zoom_factor();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Plus);
        harness.run();
        assert_eq!(ctx.zoom_factor(), zoom, "no key zooms the window");
        harness.get_by_label("Close tab").click();
        harness.run();
        assert!(harness.state().windows.is_empty());
        assert_eq!(harness.state().workspace_active, None);
    }

    #[test]
    fn workspace_selection_releases_focus_and_removed_tab_selects_neighbor() {
        let (_dir, _rt, mut app) = app();
        let ctx = egui::Context::default();
        for name in ["first", "middle", "last"] {
            let tab = crate::netscan_tab::NetscanTab::new(app.core.clone());
            app.open_window(&ctx, name.into(), SessionView::Discovery(Box::new(tab)));
        }
        let previous = app.workspace_tabs();
        let field = egui::Id::new("old-text-field");
        ctx.memory_mut(|memory| memory.request_focus(field));
        app.activate_workspace(&ctx, Some(previous[1]));
        assert_eq!(ctx.memory(|memory| memory.focused()), None);
        app.windows.retain(|window| window.viewport != previous[1]);
        app.reconcile_workspace(&ctx, &previous);
        assert_eq!(app.workspace_active, Some(previous[2]));

        let previous = app.workspace_tabs();
        app.windows.retain(|window| window.viewport != previous[1]);
        app.reconcile_workspace(&ctx, &previous);
        assert_eq!(app.workspace_active, Some(previous[0]));
    }

    #[test]
    fn workspace_detach_and_return_preserves_session_and_selects_neighbor() {
        let (_dir, _rt, mut app) = app();
        let ctx = egui::Context::default();
        for name in ["first", "second"] {
            let tab = crate::netscan_tab::NetscanTab::new(app.core.clone());
            app.open_window(&ctx, name.into(), SessionView::Discovery(Box::new(tab)));
        }
        let ids = app.workspace_tabs();
        let active = ids[1];
        let address = match &app.windows[1].view {
            SessionView::Discovery(tab) => &**tab as *const _ as usize,
            _ => unreachable!(),
        };
        app.detach_workspace(&ctx, active);
        assert_eq!(app.workspace_tabs(), vec![ids[0]]);
        assert_eq!(app.workspace_active, Some(ids[0]));
        assert_eq!(app.windows.len(), 2);
        assert!(app.windows[1].detached);
        app.attach_workspace(&ctx, active);
        assert_eq!(app.workspace_tabs(), ids);
        assert_eq!(app.workspace_active, Some(active));
        let returned_address = match &app.windows[1].view {
            SessionView::Discovery(tab) => &**tab as *const _ as usize,
            _ => unreachable!(),
        };
        assert_eq!(address, returned_address);
    }

    /// The app with one real SSH terminal open in a tab.
    fn connected_app(edit: impl FnOnce(&mut vault_core::ProfilePreferences)) -> (tempfile::TempDir, tokio::runtime::Runtime, egui_kittest::Harness<'static, BrosshApp>) {
        let (dir, rt, app) = app();
        app.core.unlock(b"panes-test").expect("vault");
        let port = rt.block_on(ssh_transport::testing::spawn_server());
        let p = Profile {
            certificate: None, name: "panes".into(), host: "127.0.0.1".into(), port,
            user: "tester".into(), auth_method: AuthMethod::Password, secret_id: None,
            forwarding: vec![], terminal: Default::default(),
        };
        app.core.save_profile(p, Some(ssh_transport::testing::PASSWORD), None).expect("profile");
        let (revision, mut prefs) = app.core.get_profile_preferences("panes").expect("preferences");
        prefs.options.open_terminal_on_login = true;
        prefs.options.open_sftp_on_login = false;
        prefs.options.reconnect = false;
        prefs.options.show_banner = false;
        edit(&mut prefs);
        app.core.save_profile_preferences("panes", revision, &prefs).expect("preferences");
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .with_step_dt(1.0 / 60.0)
            .with_max_steps(64)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        rt.block_on(h.state().core.login("panes", Some(HostKeyPolicy::TrustOnFirstUse))).expect("login");
        until(&mut h, "the terminal tab", |app| app.windows.len() == 1);
        (dir, rt, h)
    }

    fn until(h: &mut egui_kittest::Harness<'static, BrosshApp>, what: &str, mut done: impl FnMut(&mut BrosshApp) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            h.run_steps(2);
            if done(h.state_mut()) { return; }
            if std::time::Instant::now() >= deadline { panic!("waited too long for {what}: {}", if h.state().windows.is_empty() { String::new() } else { screen(h.state_mut()) }); }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn pane_rects(h: &egui_kittest::Harness<'static, BrosshApp>) -> Vec<egui::Rect> {
        use egui_kittest::kittest::Queryable;
        h.query_all_by_label("Close pane").map(|n| n.rect()).collect()
    }

    fn drag(h: &mut egui_kittest::Harness<'static, BrosshApp>, from: egui::Pos2, to: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        h.event(egui::Event::PointerMoved(from));
        h.run_steps(2);
        h.event(button(from, true));
        h.run_steps(1);
        for step in 1..=5 {
            h.event(egui::Event::PointerMoved(from + (to - from) * (step as f32 / 5.0)));
            h.run_steps(1);
        }
        h.event(button(to, false));
        h.run_steps(3);
    }

    #[test]
    fn panes_are_resized_and_moved_with_the_mouse() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, mut h) = connected_app(|_| {});
        assert!(pane_rects(&h).is_empty(), "a single pane has nothing to close");
        h.get_by_label("Split right").click();
        until(&mut h, "the second pane", |app| app.windows[0].pane_count() == 2);
        h.run_steps(3);

        let border = h.get_by_label("Resize panes").rect().center();
        drag(&mut h, border, border - egui::vec2(120.0, 0.0));
        let moved = h.get_by_label("Resize panes").rect().center();
        assert!((moved.x - (border.x - 120.0)).abs() < 3.0, "{border:?} -> {moved:?}");

        // The left pane is taken by its title and dropped on the lower part of the right one.
        let before = pane_rects(&h);
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].top(), before[1].top(), "side by side");
        let left = if before[0].left() < before[1].left() { before[0] } else { before[1] };
        drag(&mut h, egui::pos2(left.left() - 200.0, left.center().y), egui::pos2(moved.x + 200.0, 640.0));
        let after = pane_rects(&h);
        assert_eq!(after.len(), 2);
        assert!((after[0].top() - after[1].top()).abs() > 100.0, "one above the other: {after:?}");
        assert_eq!(h.state().windows.len(), 1);
    }

    fn lose_connection(h: &mut egui_kittest::Harness<'static, BrosshApp>, rt: &tokio::runtime::Runtime) -> u64 {
        let old = h.state().windows[0].session_id();
        let live = h.state().core.session(old).expect("session");
        rt.block_on(live.session.disconnect()).expect("drop the connection");
        until(h, "the lost connection to show", |app| {
            let mut ended = 0;
            app.windows[0].for_each_terminal(|t| ended += u16::from(t.ended().is_some()));
            ended == app.windows[0].pane_count()
        });
        // The buttons follow with the next picture.
        h.run_steps(2);
        old
    }

    #[test]
    fn reconnect_continues_in_the_same_tab_and_panes() {
        use egui_kittest::kittest::Queryable;
        let (_dir, rt, mut h) = connected_app(|_| {});
        h.get_by_label("Split right").click();
        until(&mut h, "the second pane", |app| app.windows[0].pane_count() == 2);
        until(&mut h, "both shells", |app| {
            let mut ready = 0;
            app.windows[0].for_each_terminal(|t| ready += u8::from(t.connected()));
            ready == 2
        });
        let viewport = h.state().windows[0].viewport;
        let old = lose_connection(&mut h, &rt);
        h.get_all_by_label("Reconnect").next().expect("offered in the pane").click();
        until(&mut h, "both panes to come back", |app| {
            let mut live = 0;
            app.windows[0].for_each_terminal(|t| live += u8::from(t.session_id != old && t.connected() && t.ended().is_none()));
            live == 2
        });
        h.run_steps(5);
        let app = h.state();
        assert_eq!(app.windows.len(), 1, "no second tab");
        assert_eq!(app.windows[0].viewport, viewport);
        assert_eq!(app.windows[0].pane_count(), 2);
        assert_ne!(app.windows[0].session_id(), old);
        assert!(app.core.session(old).is_none(), "the dead session is gone");
        assert_eq!(app.core.sessions().len(), 1);
        assert!(app.core.hold_session(app.windows[0].session_id()).is_some());
    }

    #[test]
    fn automatic_reconnect_also_stays_in_the_tab() {
        let (_dir, rt, mut h) = connected_app(|prefs| {
            prefs.options.reconnect = true;
            prefs.options.reconnect_timeout_secs = 1;
        });
        until(&mut h, "the shell", |app| {
            let mut ready = false;
            app.windows[0].for_each_terminal(|t| ready = t.connected());
            ready
        });
        let old = lose_connection(&mut h, &rt);
        until(&mut h, "the terminal to come back", |app| {
            let mut live = false;
            app.windows[0].for_each_terminal(|t| live = t.session_id != old && t.connected());
            live
        });
        h.run_steps(5);
        assert_eq!(h.state().windows.len(), 1);
        assert_eq!(h.state().core.sessions().len(), 1);
    }

    /// The window with sessions on real shells; the home folder of every server is `server`.
    fn shell_app(names: &[&str]) -> Option<(tempfile::TempDir, tokio::runtime::Runtime, egui_kittest::Harness<'static, BrosshApp>)> {
        if !ssh_transport::testing::shell_available() { return None; }
        let (dir, rt, mut app) = app();
        let home = dir.path().join("server");
        std::fs::create_dir(&home).unwrap();
        app.core.unlock(b"shell-app-test").unwrap();
        for name in names {
            let port = rt.block_on(ssh_transport::testing::spawn_shell_server(&home));
            app.core.save_profile(Profile {
                certificate: None, name: (*name).into(), host: "127.0.0.1".into(), port, user: "tester".into(),
                auth_method: AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default(),
            }, Some(ssh_transport::testing::PASSWORD), None).unwrap();
            let (revision, mut prefs) = app.core.get_profile_preferences(name).unwrap();
            prefs.options.show_banner = false;
            prefs.options.open_terminal_on_login = false;
            prefs.options.open_sftp_on_login = false;
            prefs.options.reconnect = false;
            prefs.park.protected = name.starts_with("prod");
            app.core.save_profile_preferences(name, revision, &prefs).unwrap();
            rt.block_on(app.core.login(name, Some(HostKeyPolicy::TrustOnFirstUse))).unwrap();
        }
        app.reload_profiles();
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).with_step_dt(1.0 / 60.0).with_max_steps(64)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(3);
        Some((dir, rt, h))
    }

    fn screen(app: &mut BrosshApp) -> String {
        let mut text = String::new();
        app.windows[0].for_each_terminal(|t| text = t.screen_text());
        text
    }

    fn type_line(h: &mut egui_kittest::Harness<'static, BrosshApp>, line: &str) {
        let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        if !line.is_empty() { h.event(egui::Event::Text(line.to_owned())); h.run_steps(2); }
        h.event(key(true));
        h.event(key(false));
        h.run_steps(3);
    }

    fn asks(app: &mut BrosshApp) -> bool {
        let mut asks = false;
        app.windows[0].for_each_terminal(|t| asks = t.waits_for_decision());
        asks
    }

    fn open_shell(h: &mut egui_kittest::Harness<'static, BrosshApp>) {
        let session = h.state().core.sessions()[0].id;
        h.state().core.notify(UiEvent::OpenTerminalAt { session_id: session, directory: ".".into() });
        until(h, "the prompt", |app| app.windows.len() == 1 && screen(app).contains("fixture@localhost"));
    }

    #[test]
    fn a_change_of_the_firewall_gets_a_way_back_that_can_be_kept() {
        use egui_kittest::kittest::Queryable;
        let Some((dir, _rt, mut h)) = shell_app(&["web"]) else { return };
        let home = dir.path().join("server");
        let _sudo = ssh_transport::testing::install_sudo(&home);
        crate::core::way_back_tests::furnish(&home.join("box"));
        let core = h.state().core.clone();
        core.put_way_back_below(&home.join("box"));
        core.set_sudo_password("web", ssh_transport::testing::SUDO_PASSWORD).unwrap();
        open_shell(&mut h);

        type_line(&mut h, "echo ufw enable; ufw() { echo changed-$1; }; ls");
        let ready = |app: &mut BrosshApp, seen: &str| { let text = screen(app); text.contains(seen) && text.trim_end().ends_with("$") };
        until(&mut h, "an ordinary command", |app| ready(app, "\nufw enable"));
        type_line(&mut h, "ufw deny 22");
        until(&mut h, "the question", asks);
        h.run_steps(3);
        assert!(h.query_by_label("This changes the firewall. A mistake here can lock you out of the server.").is_some());
        h.get_by_label("Run with a way back").click();
        until(&mut h, "the command", |app| !asks(app) && ready(app, "changed-deny"));
        until(&mut h, "the check", |_| core.way_back("web").is_some_and(|way| way.check == crate::core::way_back::Check::Works));
        h.run_steps(3);
        h.get_by_label("A new connection works.");
        // One way back covers everything until it is over.
        type_line(&mut h, "ufw reset");
        until(&mut h, "the second command", |app| ready(app, "changed-reset"));
        // Whoever leaves now would lose sight of the clock.
        let ctx = h.ctx.clone();
        h.state_mut().exit(&ctx);
        h.run_steps(3);
        h.get_by_label_contains("If you close Shibboleet now, the server undoes your changes in ");
        assert!(!h.state().allow_close);
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(h.state().leaving.is_none() && !h.state().allow_close);
        let tab = h.state().windows[0].viewport;
        h.state_mut().tab_actions.push((tab, WindowAction::Close));
        h.run_steps(3);
        assert_eq!(h.state().windows.len(), 1);
        h.get_by_label_contains("If you close this tab now, ");
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        h.get_by_label("Keep changes").click();
        until(&mut h, "the end", |_| core.way_back("web").is_none());
        assert!(!h.state_mut().asks_about_way_back(Leaving::App), "nothing is lost any more");

        type_line(&mut h, "ufw disable");
        until(&mut h, "the next question", asks);
        h.run_steps(3);
        h.get_by_label("Run without").click();
        until(&mut h, "the third command", |app| ready(app, "changed-disable"));
        type_line(&mut h, "ufw reload");
        until(&mut h, "the fourth command", |app| ready(app, "changed-reload"));
        assert!(core.way_back("web").is_none());
    }

    #[test]
    fn changes_can_be_kept_while_leaving_and_x_does_not_run_the_command() {
        use egui_kittest::kittest::Queryable;
        let Some((dir, _rt, mut h)) = shell_app(&["web"]) else { return };
        let home = dir.path().join("server");
        let _sudo = ssh_transport::testing::install_sudo(&home);
        crate::core::way_back_tests::furnish(&home.join("box"));
        std::fs::write(home.join("box/sshd-says"), "line 3: Bad configuration option: Prot\n").unwrap();
        let core = h.state().core.clone();
        core.put_way_back_below(&home.join("box"));
        core.set_sudo_password("web", ssh_transport::testing::SUDO_PASSWORD).unwrap();
        open_shell(&mut h);
        type_line(&mut h, "echo ready-$((1 + 1)); ufw() { echo changed-$1; }");
        until(&mut h, "an ordinary command", |app| { let text = screen(app); text.contains("\nready-2") && text.trim_end().ends_with("$") });
        type_line(&mut h, "ufw deny 22");
        until(&mut h, "the question", asks);
        h.run_steps(3);
        h.get_by_label("Run with a way back").click();
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        // The settings are being saved: Escape cannot say no to that any more.
        until(&mut h, "the notes", |_| core.way_back("web").is_some());
        h.run_steps(5);
        h.get_by_label("The way back is open. Read this first:");
        assert!(asks(h.state_mut()));
        h.key_press(egui::Key::Escape);
        until(&mut h, "no way back is left", |app| !asks(app) && core.way_back("web").is_none());
        assert!(!screen(h.state_mut()).contains("changed-deny"));

        open_way_back_on(&core);
        let tab = h.state().windows[0].viewport;
        assert!(h.state_mut().asks_about_way_back(Leaving::Tab(tab)));
        h.run_steps(3);
        // The strip has the same button; the question lies above it.
        h.get_all_by_label("Keep changes").last().unwrap().click();
        until(&mut h, "the end of the tab", |app| app.windows.is_empty());
        assert!(core.way_back("web").is_none());
    }

    #[test]
    fn the_sudo_password_is_not_offered_in_the_shell_of_another_server() {
        use egui_kittest::kittest::Queryable;
        let Some((_dir, _rt, mut h)) = shell_app(&["web"]) else { return };
        h.state().core.set_sudo_password("web", ssh_transport::testing::SUDO_PASSWORD).unwrap();
        open_shell(&mut h);
        let ask = "printf '[sudo] password for me: '; read -rs x; echo";
        let asked = |app: &mut BrosshApp| screen(app).trim_end().ends_with("\n[sudo] password for me:");
        type_line(&mut h, ask);
        until(&mut h, "the question", asked);
        h.run_steps(5);
        h.get_by_label("Enter the saved sudo password of web").click();
        until(&mut h, "the prompt again", |app| screen(app).trim_end().ends_with('$'));
        // As after `ssh db`: the prompt names another computer.
        type_line(&mut h, "PS1='me@db:~$ '");
        until(&mut h, "the other prompt", |app| screen(app).trim_end().ends_with("me@db:~$"));
        type_line(&mut h, ask);
        until(&mut h, "the second question", asked);
        h.run_steps(5);
        assert!(h.query_by_label("Enter the saved sudo password of web").is_none());
    }

    #[test]
    fn a_restore_that_failed_in_part_is_not_called_a_success() {
        use crate::core::way_back::{Check, Phase, View};
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        let core = app.core.clone();
        let view = |lines: &[&str]| View { phase: Phase::Restored(lines.iter().map(|l| (*l).to_owned()).collect()), check: Check::Works, left: Duration::ZERO, busy: false, problem: None };
        let shown = |view: View| {
            let core = core.clone();
            let mut h = egui_kittest::Harness::builder().with_size([900.0, 300.0]).build_ui(move |ui| crate::way_back_ui::bar(ui, &core, "web", &view));
            h.run_steps(2);
            h.query_by_label("The server could not put everything back. Look at the red lines.").is_some()
        };
        assert!(shown(view(&["/etc/ufw is as it was before.", "NOT put back: iptables."])));
        assert!(!shown(view(&["/etc/ufw is as it was before."])));
    }

    fn open_way_back_on(core: &Arc<crate::core::Core>) {
        let session = core.sessions()[0].id;
        core.runtime().block_on(core.open_way_back(session, Duration::from_secs(300), None)).unwrap();
    }

    #[test]
    fn a_login_says_what_changed_since_the_last_visit() {
        use egui_kittest::kittest::Queryable;
        let Some((dir, rt, mut h)) = shell_app(&["web"]) else { return };
        let core = h.state().core.clone();
        let look = dir.path().join("server").join("look");
        *crate::core::lock(&core.visit_script) = Some("cat look".into());
        let again = |text: &str| {
            std::fs::write(&look, text).unwrap();
            rt.block_on(core.close_session(core.sessions()[0].id)).unwrap();
            rt.block_on(core.login("web", None)).unwrap().id
        };
        let unit = |start: u32| format!("Id=nginx.service\nActiveState=active\nSubState=running\nUnitFileState=enabled\nActiveEnterTimestampMonotonic={start}\n");
        again(&format!("[now]\n1700000000\n[boot]\nabc\n[units]\n{}", unit(5)));
        until(&mut h, "the first look", |app| app.core.knows_visits());
        assert!(core.news_since_last_visit(core.sessions()[0].id).is_none(), "the first visit has nothing to compare with");
        // The end of the visit still sees the old state. A locked vault gets it later.
        core.lock_vault();
        rt.block_on(core.close_session(core.sessions()[0].id)).unwrap();
        core.unlock(b"shell-app-test").unwrap();
        core.forget_visits_in_memory();
        std::fs::write(&look, format!("[now]\n1700090000\n[boot]\nabc\n[units]\n{}[files]\n/etc/nginx/nginx.conf\n", unit(9))).unwrap();
        let session = rt.block_on(core.login("web", None)).unwrap().id;
        until(&mut h, "the news", |app| app.core.news_since_last_visit(session).is_some());
        let news = core.news_since_last_visit(session).unwrap();
        assert!((chrono::Utc::now().timestamp() - news.since).abs() < 600, "the clock of the server is wrong, that of this computer counts");
        // Nobody has read it, so it is still there after a reconnect.
        rt.block_on(core.close_session(session)).unwrap();
        let session = rt.block_on(core.login("web", None)).unwrap().id;
        until(&mut h, "the news again", |app| app.core.news_since_last_visit(session).is_some());
        open_shell(&mut h);
        h.run_steps(3);
        h.get_by_label_contains("nginx restarted, nginx.conf changed");
        h.get_by_label("Show").click();
        h.run_steps(5);
        h.get_by_label("/etc/nginx/nginx.conf changed.");
        h.get_by_label("I have seen this").click();
        h.run_steps(5);
        assert!(h.query_by_label_contains("nginx.conf changed").is_none() && h.query_by_label("/etc/nginx/nginx.conf changed.").is_none());
    }

    #[test]
    fn an_address_under_the_pointer_is_recognised_as_a_saved_server() {
        use egui_kittest::kittest::Queryable;
        let Some((_dir, _rt, mut h)) = shell_app(&["web"]) else { return };
        h.state().core.save_profile(Profile {
            certificate: None, name: "db-primary".into(), host: "10.0.0.12".into(), port: 22, user: "tester".into(),
            auth_method: AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default(),
        }, None, None).unwrap();
        open_shell(&mut h);
        type_line(&mut h, "echo could not connect to 10.0.0.$((10 + 2)):5432");
        let place = |app: &mut BrosshApp| { let mut place = None; app.windows[0].for_each_terminal(|t| place = t.explained_words().first().map(|(_, rect)| *rect)); place };
        until(&mut h, "the word", |app| place(app).is_some());
        let word = place(h.state_mut()).unwrap();
        h.event(egui::Event::PointerMoved(word.center()));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while h.query_by_label("Open db-primary").is_none() {
            assert!(std::time::Instant::now() < end, "no explanation");
            std::thread::sleep(std::time::Duration::from_millis(20));
            h.run_steps(1);
        }
        h.get_by_label("This is your server db-primary.");
        let button = h.get_by_label("Open db-primary").rect().center();
        // The way to the button does not close the box, and going away does.
        h.event(egui::Event::PointerMoved(egui::pos2(word.center().x, word.bottom() + 5.0)));
        h.run_steps(2);
        h.event(egui::Event::PointerMoved(button));
        h.run_steps(3);
        assert!(h.query_by_label("Open db-primary").is_some());
        h.event(egui::Event::PointerMoved(word.center() + egui::vec2(300.0, 300.0)));
        h.run_steps(3);
        assert!(h.query_by_label("Open db-primary").is_none());
    }

    #[test]
    fn a_text_is_found_in_every_terminal_and_a_click_leads_to_it() {
        use egui_kittest::kittest::Queryable;
        let Some((_dir, _rt, mut h)) = shell_app(&["web", "db"]) else { return };
        for (index, session) in h.state().core.sessions().iter().map(|s| s.id).collect::<Vec<_>>().into_iter().enumerate() {
            h.state().core.notify(UiEvent::OpenTerminalAt { session_id: session, directory: ".".into() });
            until(&mut h, "the terminal", |app| app.windows.len() == index + 1 && { let mut ready = false; app.windows[index].for_each_terminal(|t| ready = t.screen_text().contains("fixture@localhost")); ready });
            type_line(&mut h, &format!("echo request-77{index}; seq 200; echo ticket-{index}-end"));
            until(&mut h, "the output", |app| { let mut done = false; app.windows[index].for_each_terminal(|t| done = t.screen_text().contains(&format!("\nticket-{index}-end"))); done });
        }
        let (first, second) = (h.state().windows[0].viewport, h.state().windows[1].viewport);
        assert_eq!(h.state().workspace_active, Some(second));
        h.state().core.notify(UiEvent::FindInTerminals { text: "request-77".into() });
        h.run_steps(5);
        h.get_by_label("“request-77”: 4 lines in 2 of 2 terminals");
        h.get_by_label("request-770").click();
        h.run_steps(8);
        assert_eq!(h.state().workspace_active, Some(first), "the tab with the line comes to the front");
        assert!(screen(h.state_mut()).contains("ticket-0-end"));
        assert!(!h.state().find_all_gone());
        h.get_by_label("Find in all terminals");
    }

    #[test]
    fn a_protected_server_asks_before_a_dangerous_command_and_a_new_shell_returns_to_the_folder() {
        use egui_kittest::kittest::Queryable;
        let Some((dir, rt, mut h)) = shell_app(&["prod db"]) else { return };
        let deep = dir.path().join("server").join("deep");
        std::fs::create_dir(&deep).unwrap();
        std::fs::write(deep.join("precious"), "data").unwrap();
        let session = h.state().core.sessions()[0].id;
        h.state().core.notify(UiEvent::OpenTerminalAt { session_id: session, directory: ".".into() });
        until(&mut h, "the prompt", |app| app.windows.len() == 1 && screen(app).contains("fixture@localhost"));
        h.get_by_label("PROTECTED");
        type_line(&mut h, "PS1='fixture@localhost:\\w\\$ '; cd deep; pwd");
        until(&mut h, "the folder", |app| screen(app).trim_end().ends_with("/deep$"));
        assert!(h.query_by_label("Run this on a protected server?").is_none(), "an ordinary command runs at once");

        type_line(&mut h, "rm -rf precious");
        until(&mut h, "the question", |app| { let mut asks = false; app.windows[0].for_each_terminal(|t| asks = t.waits_for_decision()); asks });
        h.run_steps(3);
        h.get_by_label("rm -rf precious");
        assert!(h.query_all_by_label("prod db").next().is_some(), "the question names the server");
        h.get_by_label("Do not run").click();
        h.run_steps(5);
        assert!(deep.join("precious").exists());
        until(&mut h, "the line at the prompt", |app| screen(app).trim_end().ends_with("$ rm -rf precious"));
        type_line(&mut h, "");
        until(&mut h, "the same question", |app| { let mut asks = false; app.windows[0].for_each_terminal(|t| asks = t.waits_for_decision()); asks });
        h.run_steps(3);
        h.get_by_label("Run it").click();
        until(&mut h, "the command", |_| !deep.join("precious").exists());

        let old = lose_connection(&mut h, &rt);
        h.get_all_by_label("Reconnect").next().unwrap().click();
        until(&mut h, "the new shell in the old folder", |app| app.windows[0].session_id() != old && {
            let text = screen(app);
            text.contains("--- reconnected ---") && text.contains("cd -- '") && text.contains("/server/deep'")
        });
        type_line(&mut h, "touch came-back");
        until(&mut h, "the file", |_| deep.join("came-back").exists());
    }

    #[test]
    fn one_command_runs_on_several_servers_and_equal_answers_are_grouped() {
        use egui_kittest::kittest::Queryable;
        let Some((dir, _rt, mut h)) = shell_app(&["prod one", "two", "three"]) else { return };
        std::fs::write(dir.path().join("server/file"), "x").unwrap();
        h.state_mut().open_run_many(vec!["prod one".into(), "two".into(), "three".into()]);
        h.run_steps(3);
        // The command field has the focus, not the terminal behind the window.
        h.get_by_label("Command").type_text("echo same; exit 3");
        h.run_steps(2);
        h.get_by_label("Run on 3 servers").click();
        h.run_steps(3);
        let end = Instant::now() + Duration::from_secs(15);
        while h.query_by_label("3 of 3 failed").is_none() {
            assert!(Instant::now() < end, "no answers");
            std::thread::sleep(Duration::from_millis(20));
            h.run_steps(1);
        }
        h.get_by_label("prod one, three, two");
        h.get_by_label("same");
        h.get_by_label("exit status 3 · 3 servers, the same answer");
        // A dangerous command names every server first and runs nothing until then.
        h.state_mut().open_run_many(Vec::new());
        h.state_mut().run_many_command("rm -f file && rm -rf nothing-here");
        h.run_steps(2);
        h.get_by_label("Run on 3 servers").click();
        h.run_steps(4);
        h.get_by_label("Run this on 3 servers?");
        h.get_by_label("Do not run").click();
        h.run_steps(3);
        assert!(dir.path().join("server/file").exists());
        h.get_by_label("Run on 3 servers").click();
        h.run_steps(4);
        h.get_by_label("Run everywhere").click();
        until(&mut h, "the command", |_| !dir.path().join("server/file").exists());
    }

    #[test]
    fn servers_of_other_programs_are_imported_once() {
        use crate::server_import::{Found, Password, PasswordState, Source};
        use egui_kittest::kittest::Queryable;
        let (_dir, _rt, app) = app();
        app.core.unlock(b"import-test").unwrap();
        let mut h = egui_kittest::Harness::builder().with_size([1200.0, 800.0]).build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), app);
        h.run_steps(3);
        let server = |name: &str, host: &str| Found { note: None, source: Source::Putty, name: name.into(), folder: None, host: host.into(), port: 22, user: "admin".into(),
            key: Some("C:\\keys\\a.ppk".into()), jump: None,
            password: if name == "web" { PasswordState::Saved(Password::new("from winscp".into())) } else { PasswordState::None } };
        let list = vec![server("web", "10.0.0.1"), server("db", "10.0.0.2")];
        h.state_mut().offer_servers(list.clone(), Vec::new());
        h.run_steps(3);
        h.get_by_label("Import 2 servers").click();
        until(&mut h, "the import", |app| app.profiles.len() == 2 && app.server_import.work.is_none());
        let app = h.state_mut();
        let mut names: Vec<_> = app.profiles.iter().map(|p| p.name.clone()).collect();
        names.sort();
        assert_eq!(names, ["db", "web"]);
        assert!(app.core.get_profile_preferences("web").unwrap().1.notes.contains("a.ppk"));
        let has_password = |name: &str| app.core.has_stored_password(name);
        assert!(has_password("web") && !has_password("db"));
        app.offer_servers(list, Vec::new());
        h.run_steps(3);
        h.get_by_label("Import 0 servers");
        assert_eq!(h.get_all_by_label("already here").count(), 2);
    }

    #[test]
    fn a_server_whose_settings_cannot_be_saved_still_has_its_name() {
        use crate::server_import::{Found, Jump, PasswordState, Source};
        let (_dir, _rt, app) = app();
        app.core.unlock(b"import-test").unwrap();
        let server = |host: &str, jump: Option<Jump>| Found { note: None, source: Source::Putty, name: "web".into(), folder: None, host: host.into(), port: 22, user: "admin".into(),
            key: None, jump, password: PasswordState::None };
        // The other program knew no user name for the server between.
        let incomplete = server("10.0.0.1", Some(Jump { host: "gate".into(), port: 22, user: String::new() }));
        let result = super::import::save_servers(&app.core, &[incomplete, server("10.0.0.2", None)], true);
        assert_eq!((result.done, result.problems.len()), (2, 1), "{:?}", result.problems);
        let mut saved: Vec<_> = app.core.profiles().unwrap().into_iter().map(|p| (p.name, p.host)).collect();
        saved.sort();
        assert_eq!(saved, [("web".to_owned(), "10.0.0.1".to_owned()), ("web (2)".into(), "10.0.0.2".into())]);
    }

    #[test]
    fn a_failed_reconnect_leaves_the_old_output_and_can_be_repeated() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let (_dir, rt, mut h) = connected_app(|_| {});
        until(&mut h, "the shell", |app| {
            let mut ready = false;
            app.windows[0].for_each_terminal(|t| ready = t.connected());
            ready
        });
        let old = lose_connection(&mut h, &rt);
        // Nothing listens on the port any more.
        let mut p = h.state().core.session(old).expect("session").profile.clone();
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        p.port = free.local_addr().expect("address").port();
        drop(free);
        h.state().core.save_profile(p, None, Some("panes")).expect("profile");
        h.get_by_label("Reconnect").click();
        h.run_steps(2);
        until(&mut h, "the failure", |app| {
            let mut waiting = true;
            app.windows[0].for_each_terminal(|t| waiting = t.reconnecting);
            !waiting
        });
        h.run_steps(2);
        assert_eq!(h.state().windows.len(), 1);
        assert_eq!(h.state().windows[0].session_id(), old);
        assert!(!h.get_by_label("Reconnect").accesskit_node().is_disabled());
    }

    /// The program started again on the same files.
    fn started_again(dir: &tempfile::TempDir, rt: &tokio::runtime::Runtime) -> egui_kittest::Harness<'static, BrosshApp> {
        let (tx, rx) = std::sync::mpsc::channel();
        let core = Core::new(Paths::under(dir.path()), rt.handle().clone(), tx).expect("core");
        core.unlock(b"panes-test").expect("vault");
        egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).with_step_dt(1.0 / 60.0).with_max_steps(64)
            .build_ui_state(|ui, app: &mut BrosshApp| app.draw(ui), BrosshApp::new(core, rx))
    }

    #[test]
    fn a_start_brings_back_tabs_panes_sizes_and_folders() {
        use crate::pane_layout::SplitAxis;
        use crate::workplace::{SavedLayout, SavedView};
        if !ssh_transport::testing::sftp_server_available() { return; }
        let (dir, rt, app) = app();
        let home = dir.path().join("server");
        std::fs::create_dir_all(home.join("etc")).unwrap();
        app.core.unlock(b"panes-test").unwrap();
        let port = rt.block_on(ssh_transport::testing::spawn_server_with_home(&home));
        let profile = Profile {
            certificate: None, name: "shop".into(), host: "127.0.0.1".into(), port, user: "tester".into(),
            auth_method: AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default(),
        };
        app.core.save_profile(profile, Some(ssh_transport::testing::PASSWORD), None).unwrap();
        let (revision, mut prefs) = app.core.get_profile_preferences("shop").unwrap();
        // The saved tabs decide, not what the profile opens after a login.
        prefs.options.open_terminal_on_login = true;
        prefs.options.open_sftp_on_login = true;
        prefs.options.show_banner = false;
        app.core.save_profile_preferences("shop", revision, &prefs).unwrap();
        drop(app);

        let mut h = started_again(&dir, &rt);
        let live = rt.block_on(h.state().core.login("shop", Some(HostKeyPolicy::TrustOnFirstUse))).unwrap();
        until(&mut h, "both tabs", |app| app.windows.len() == 2);
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.windows.clear();
        let etc = ssh_transport::testing::remote_path(&home.join("etc"));
        app.open_sftp_in(&ctx, live.id, Some((dir.path().display().to_string(), etc.clone())));
        app.open_terminal(&ctx, live.id);
        app.open_system(&ctx, live.id);
        for (target, axis) in [(0, SplitAxis::Right), (1, SplitAxis::Down)] {
            let (_, tab) = app.make_terminal(&ctx, live.id, None).unwrap();
            app.windows[1].split(target, axis, tab);
        }
        let second = app.windows[1].viewport;
        app.activate_workspace(&ctx, Some(second));
        until(&mut h, "the folder", |app| matches!(app.windows[0].saved_view(), Some(SavedView::Files { remote, .. }) if remote.ends_with("etc")));
        let saved = {
            let app = h.state_mut();
            app.note_workplace(true);
            app.settings.last_workplace.clone()
        };
        assert_eq!((saved.tabs.len(), saved.active), (3, Some(1)));
        assert!(matches!(&saved.tabs[1].view, SavedView::Terminal { layout: SavedLayout::Split { .. }, active: 2, .. }));
        drop(h);

        let mut h = started_again(&dir, &rt);
        until(&mut h, "all tabs", |app| app.windows.len() == 3);
        h.run_steps(5);
        until(&mut h, "the same workplace", |app| app.current_workplace() == saved);
        assert!(h.state().waiting_tabs.is_empty());

        // Under a name, and opened a second time next to the first.
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.open_workplace(&ctx, saved.clone());
        assert_eq!(app.windows.len(), 6);
        // A server that is away keeps its tabs for later.
        app.windows.clear();
        let mut away = saved.clone();
        for tab in &mut away.tabs { tab.profile = "shop".into(); }
        rt.block_on(app.core.disconnect_all());
        let mut profile = app.core.profile("shop").unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        profile.port = free.local_addr().unwrap().port();
        drop(free);
        app.core.save_profile(profile, None, Some("shop")).unwrap();
        app.reload_profiles();
        app.open_workplace(&ctx, away);
        until(&mut h, "the refusal", |app| app.waiting_tabs.iter().all(|w| w.missed() == 1) && app.pending_connects.is_empty());
        assert_eq!(h.state().current_workplace().tabs.len(), 3);
        h.state_mut().profile_renamed("shop", "store");
        assert_eq!(h.state().waiting_tabs.len(), 3);
    }

    #[test]
    fn a_burst_of_events_reads_the_profiles_once_and_still_in_time() {
        let (_dir, _rt, mut app) = app();
        app.core.unlock(b"burst-test").unwrap();
        for name in ["shop", "backup"] {
            let profile = Profile {
                name: name.into(), host: "127.0.0.1".into(), port: 1, user: name.into(), auth_method: AuthMethod::Password,
                certificate: None, secret_id: None, forwarding: vec![], terminal: TerminalPreferences::default(),
            };
            app.core.save_profile(profile, Some("secret"), None).unwrap();
        }
        let ctx = egui::Context::default();
        app.handle_events(&ctx);
        app.profiles.clear();
        app.profile_reloads = 0;
        for _ in 0..500 { app.core.notify(UiEvent::Changed); }
        app.handle_events(&ctx);
        assert_eq!((app.profile_reloads, app.profiles.len()), (1, 2));
        app.handle_events(&ctx);
        assert!(app.profile_reloads <= 2, "nothing more to read");
        // What comes next needs the profiles as they are now.
        app.profiles.clear();
        app.core.notify(UiEvent::Changed);
        app.core.notify(UiEvent::OpenTunnels { profile: "backup".into() });
        app.handle_events(&ctx);
        assert_eq!(app.form.original.as_deref(), Some("backup"));
    }

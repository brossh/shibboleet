











// Started from Explorer, a release build must not open a console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::io::{BufRead, IsTerminal};
use std::process::ExitCode;
use std::sync::Arc;

use brossh_control::{self as control, Command, ControlClient, ControlTarget};
use brossh_gui::app::{product_title, BrosshApp, APP_ID};
use brossh_gui::core::{Core, UiEvent};
use brossh_gui::paths::Paths;

const USAGE: &str = "usage:
  shibboleet                         open the window
  shibboleet FILE.vssh               open a profile file
  shibboleet --connect HOST          open a terminal on a saved host
  shibboleet --files HOST            open the files of a saved host
  shibboleet --headless              no window; the master password is read from standard input
  shibboleet --integrate             open .vssh files with Shibboleet
The window must be running for these; they follow the same rules as AI agents:
  shibboleet ctrl run HOST COMMAND   run a command, with its output and exit status
  shibboleet ctrl COMMAND [HOST]     any other control command
  shibboleet ctrl COMMAND NAME=VALUE ...
  shibboleet ctrl --json '<command>'";

#[cfg(windows)]
const NO_HOME: &str = "USERPROFILE is not set";
#[cfg(not(windows))]
const NO_HOME: &str = "neither XDG_RUNTIME_DIR nor HOME is set";

fn main() -> ExitCode {
    #[cfg(windows)]
    platform::shell::attach_parent_console();
    #[cfg(windows)]
    if let Err(reason) = brossh_gui::shield::raise() {
        platform::shell::error_box("Shibboleet", &format!("Shibboleet does not start, because its files may have been changed.\n\n{reason}\n\nInstall it again from a source you trust."));
        return ExitCode::FAILURE;
    }
    #[cfg(all(feature = "smb", target_os = "linux"))]
    if let Err(error) = brossh_gui::samba_modules::configure_appimage() {
        eprintln!("Could not initialize packaged Samba modules: {error}");
        return ExitCode::FAILURE;
    }
    audit::initialize(false);
    let _diagnostics = audit::Shutdown;
    brossh_mcp::transport::init_logging();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("ctrl") => ctrl(&args[1..]),
        Some("--headless") => run(true, Vec::new()),
        Some(which @ ("--connect" | "--files")) if args.len() == 2 => {
            run(false, vec![Command::OpenConnection { profile: args[1].clone(), files: which == "--files" }])
        }
        Some("--integrate") => match audit::observe(
            brossh_gui::profile_association::integrate(),
            "gui",
            "main",
            file!(),
            line!(),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(reason) => {
                eprintln!("Profile association: {reason}");
                ExitCode::FAILURE
            }
        },
        Some("-h" | "--help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        None => run(false, Vec::new()),
        Some(path) if !path.starts_with('-') => {
            run(false, args.iter().map(|p| {
                let path = std::path::absolute(p).unwrap_or_else(|_| p.into());
                Command::OpenProfileFile { path: path.display().to_string() }
            }).collect())
        }
        Some(other) => {
            eprintln!("unknown argument '{other}'\n{USAGE}");
            ExitCode::from(2)
        }
    }
}


fn parse_ctrl(args: &[String]) -> Result<Command, String> {
    audit::observe(
        match args {
            [flag, json] if flag == "--json" => {
                let body = format!(r#"{{"id":0,"command":{json}}}"#);
                audit::observe(
                    control::parse_request(body.as_bytes())
                        .map(|r| r.command)
                        .map_err(|(_, e)| e.to_string()),
                    "gui",
                    "parse_ctrl",
                    file!(),
                    line!(),
                )
            }
            [name, profile, command @ ..] if name == "run" => {
                if command.is_empty() { return Err("run needs a host and a command".into()); }
                Ok(Command::RunCommand { profile: profile.clone(), command: command.join(" "), timeout_secs: None })
            }
            [name, rest @ ..] => {
                let kind = audit::observe(
                    control::kind_from_name(name).ok_or_else(|| {
                        format!(
                            "unknown command '{name}' (one of: {})",
                            control::kinds().join(", ")
                        )
                    }),
                    "gui",
                    "parse_ctrl",
                    file!(),
                    line!(),
                )?;
                let mut obj = serde_json::Map::new();
                obj.insert("kind".into(), kind.into());
                match rest {
                    [] => {}
                    values if values.iter().all(|v| v.contains('=')) => {
                        for (key, value) in values.iter().filter_map(|v| v.split_once('=')) {
                            // Numbers and yes/no are written as such; everything else is text.
                            let value = match value {
                                "true" | "false" => (value == "true").into(),
                                _ if key.ends_with("_secs") || matches!(key, "columns" | "rows") => value.parse::<u64>().map_err(|_| format!("{key} must be a number"))?.into(),
                                _ => serde_json::Value::from(value),
                            };
                            obj.insert(key.into(), value);
                        }
                    }
                    [profile] => {
                        obj.insert("profile".into(), profile.clone().into());
                    }
                    _ => {
                        return audit::observe(
                            Err(format!(
                                "'{name}' takes at most one argument; use --json for others"
                            )),
                            "gui",
                            "parse_ctrl",
                            file!(),
                            line!(),
                        )
                    }
                }
                let body = serde_json::json!({ "id": 0, "command": obj }).to_string();
                audit::observe(
                    control::parse_request(body.as_bytes())
                        .map(|r| r.command)
                        .map_err(|(_, e)| e.to_string()),
                    "gui",
                    "parse_ctrl",
                    file!(),
                    line!(),
                )
            }
            [] => audit::observe(Err(USAGE.into()), "gui", "parse_ctrl", file!(), line!()),
        },
        "gui",
        "parse_ctrl",
        file!(),
        line!(),
    )
}

fn ctrl(args: &[String]) -> ExitCode {
    let command = match audit::observe(parse_ctrl(args), "gui", "ctrl", file!(), line!()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let Some(paths) = Paths::from_env() else {
        eprintln!("{NO_HOME}");
        return ExitCode::FAILURE;
    };
    let rt = match audit::observe(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build(),
        "gui",
        "ctrl",
        file!(),
        line!(),
    ) {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("could not start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let client = ControlClient::new(paths.control_socket).with_application("shibboleet");
    match audit::observe(
        rt.block_on(client.execute(command)),
        "gui",
        "ctrl",
        file!(),
        line!(),
    ) {
        Ok(reply) => {
            if let Some(d) = reply.detail {
                println!("{d}");
            }
            // A script wants the output itself and the exit status of the command.
            if args.first().is_some_and(|a| a == "run") {
                if let Some(output) = reply.data.as_ref().and_then(|d| serde_json::from_value::<control::api::CommandOutput>(d.clone()).ok()) {
                    print!("{}", output.stdout);
                    eprint!("{}", output.stderr);
                    return output.exit_status.map_or(ExitCode::FAILURE, |code| ExitCode::from(code.min(255) as u8));
                }
            }
            if let Some(data) = reply.data {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&data).unwrap_or_default()
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(headless: bool, requests: Vec<Command>) -> ExitCode {
    if !headless {
        // Give Explorer a stable identity across portable installs and separate
        // the taskbar group from legacy BroSSH windows.
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
            let id: Vec<u16> = APP_ID.encode_utf16().chain([0]).collect();
            // SAFETY: the string is NUL terminated and lives through the call.
            let hr = unsafe { SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) };
            if hr < 0 {
                log::warn!("Could not set the Shibboleet taskbar ID: {hr:#x}");
            }
        }
        brossh_gui::profile_association::start(false);
    }
    let Some(paths) = Paths::from_env() else {
        eprintln!("{NO_HOME}");
        return ExitCode::FAILURE;
    };
    let rt = match audit::observe(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("brossh-core")
            // Large async command frames also need this budget when launched from KDE.
            .thread_stack_size(16 * 1024 * 1024)
            .build(),
        "gui",
        "run",
        file!(),
        line!(),
    ) {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("could not start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };


    let listener = match audit::observe(
        rt.block_on(control::bind(&paths.control_socket)),
        "gui",
        "run",
        file!(),
        line!(),
    ) {
        Ok(l) => l,
        Err(control::SocketError::AlreadyRunning(path)) => {
            if headless {
                eprintln!("a Shibboleet core is already running ({})", path.display());
                return ExitCode::FAILURE;
            }
            let r = rt.block_on(async {
                let client = ControlClient::new(&path).with_application("shibboleet");
                let mut reply = audit::observe(
                    client.execute(Command::OpenControlPanel).await,
                    "gui",
                    "run",
                    file!(),
                    line!(),
                )?;
                for request in requests {
                    reply = audit::observe(
                        client
                            .execute(request)
                            .await,
                        "gui",
                        "run",
                        file!(),
                        line!(),
                    )?;
                }
                Ok::<_, String>(reply)
            });
            return match audit::observe(r, "gui", "run", file!(), line!()) {
                Ok(_) => {
                    eprintln!("Shibboleet is already running; raised its window");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("Shibboleet is already running, but: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        Err(e) => {
            eprintln!("control socket: {e}");
            return ExitCode::FAILURE;
        }
    };

    let (tx, rx) = std::sync::mpsc::channel();
    let core = match audit::observe(
        Core::new(paths.clone(), rt.handle().clone(), tx),
        "gui",
        "run",
        file!(),
        line!(),
    ) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    #[cfg(windows)]
    brossh_gui::shield::watch(&core);
    rt.spawn(control::serve(listener, core.clone()));
    for request in requests {
        if let Err(e) = audit::observe(
            rt.block_on(core.execute(request)),
            "gui",
            "run",
            file!(),
            line!(),
        ) {
            core.error(e);
        }
    }
    log::info!("control socket at {}", paths.control_socket.display());


    rt.block_on(core.start_saved_mcp());

    let code = if headless {
        headless_main(&rt, core.clone(), rx)
    } else {
        window_main(core.clone(), rx)
    };
    rt.block_on(core.stop_mcp());
    #[cfg(unix)]
    let _ = std::fs::remove_file(&paths.control_socket);
    code
}

fn headless_main(
    rt: &tokio::runtime::Runtime,
    core: Arc<Core>,
    rx: std::sync::mpsc::Receiver<UiEvent>,
) -> ExitCode {
    if std::io::stdin().is_terminal() {
        eprint!("master password: ");
    }
    let mut line = zeroize::Zeroizing::new(String::new());
    if let Err(e) = audit::observe(
        std::io::stdin().lock().read_line(&mut line),
        "gui",
        "headless_main",
        file!(),
        line!(),
    ) {
        eprintln!("could not read the master password: {e}");
        return ExitCode::FAILURE;
    }
    let master = line.trim_end_matches(['\r', '\n']);
    if let Err(e) = audit::observe(
        core.unlock(master.as_bytes()),
        "gui",
        "headless_main",
        file!(),
        line!(),
    ) {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    log::info!("vault unlocked; serving control commands until the process is ended");

    loop {
        match rx.recv() {
            Ok(UiEvent::Quit) | Err(_) => break,
            Ok(UiEvent::Notice { text, error: true }) => log::warn!("{text}"),
            Ok(UiEvent::Notice { text, .. }) => log::info!("{text}"),
            Ok(other) => log::debug!("(headless) {other:?}"),
        }
    }
    rt.block_on(core.disconnect_all());
    ExitCode::SUCCESS
}

fn window_main(core: Arc<Core>, rx: std::sync::mpsc::Receiver<UiEvent>) -> ExitCode {
    // Not without a window: there nobody could unlock the vault again.
    #[cfg(windows)]
    let _lock_watch = {
        let core = Arc::downgrade(&core);
        platform::LockWatch::start(move || if let Some(core) = core.upgrade() { core.windows_was_locked(); })
            .inspect_err(|error| log::warn!("the vault will not lock together with Windows: {error}"))
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(product_title())
            .with_app_id(APP_ID)
            .with_icon(brossh_gui::app::window_icon())

            .with_inner_size([800.0, 620.0])
            .with_min_inner_size([760.0, 560.0]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "shibboleet",
        options,
        Box::new(move |cc| {
            core.attach(cc.egui_ctx.clone());
            Ok(Box::new(BrosshApp::new(core, rx)))
        }),
    );
    match audit::observe(result, "gui", "window_main", file!(), line!()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("could not open the window: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn ctrl_reads_a_command_to_run_and_named_values() {
        assert_eq!(parse_ctrl(&s(&["run", "web", "df", "-h"])), Ok(Command::RunCommand { profile: "web".into(), command: "df -h".into(), timeout_secs: None }));
        assert!(parse_ctrl(&s(&["run", "web"])).is_err());
        assert_eq!(parse_ctrl(&s(&["sftp_list", "profile=web", "path=/etc/a=b"])), Ok(Command::SftpList { profile: "web".into(), path: "/etc/a=b".into() }));
        assert!(parse_ctrl(&s(&["run_command", "profile=a", "command=x", "timeout_secs=soon"])).is_err());
    }

    #[test]
    fn ctrl_accepts_reference_and_snake_spellings() {
        assert_eq!(
            parse_ctrl(&s(&["newTerminal", "prod-web"])),
            Ok(Command::NewTerminal {
                profile: "prod-web".into()
            })
        );
        assert_eq!(
            parse_ctrl(&s(&["open_control_panel"])),
            Ok(Command::OpenControlPanel)
        );
        assert_eq!(
            parse_ctrl(&s(&["list-profiles"])),
            Ok(Command::ListProfiles)
        );
        assert!(parse_ctrl(&s(&["login"])).is_err(), "login needs a profile");
        assert!(parse_ctrl(&s(&["exit", "x"])).is_err());
        assert!(parse_ctrl(&s(&["reboot"])).is_err());
        assert!(matches!(
            parse_ctrl(&s(&[
                "--json",
                r#"{"kind":"run_command","profile":"p","command":"id"}"#
            ])),
            Ok(Command::RunCommand { .. })
        ));
    }
}

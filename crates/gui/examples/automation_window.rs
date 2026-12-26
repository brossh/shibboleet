//! Isolated interactive target for automation/autoit. No external servers.
use brossh_gui::{app::BrosshApp, core::Core, paths::Paths};
use eframe::egui;
use std::time::{Duration, Instant};

struct Fixture {
    app: BrosshApp,
    deadline: Instant,
    core: std::sync::Arc<Core>,
    capture: Option<std::path::PathBuf>,
    next_capture: Instant,
    files: Option<(ftp_client::testing::TestServer, std::path::PathBuf)>,
}

impl eframe::App for Fixture {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // A temporary vault has no edits to preserve. Let WM_CLOSE complete
        // even if the script stopped halfway through editing the profile.
        if ctx.input(|i| i.viewport().close_requested()) { return; }
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.request_repaint_after(remaining);
        self.app.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
        if let Some(path) = self.capture.clone() {
            if Instant::now() >= self.next_capture {
                self.next_capture = Instant::now() + Duration::from_secs(1);
                ui.ctx().request_screenshot(move |image: std::sync::Arc<egui::ColorImage>| {
                    let mut pixels = format!("P6 {} {} 255\n", image.width(), image.height()).into_bytes();
                    pixels.reserve(image.pixels.len() * 3);
                    for pixel in &image.pixels {
                        pixels.extend_from_slice(&[pixel.r(),pixel.g(),pixel.b()]);
                    }
                    std::fs::write(path, pixels).unwrap();
                });
            }
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if let Ok(path) = std::env::var("SHIBA_FIXTURE_RESULT") {
            let profiles = self.core.profiles().unwrap();
            let ok = if let Some((server, local)) = &self.files {
                server.bytes("/upload.txt").is_some_and(|data| data.as_slice() == b"from local")
                    && std::fs::read(local.join("download.txt")).is_ok_and(|data| data == b"from server")
            } else {
                profiles.len() == 1 && profiles[0].host == "example.invalid" && profiles[0].user == "fixture"
            };
            std::fs::write(path, if ok { "OK" } else { "unexpected fixture data" }).unwrap();
        }
        self.app.on_exit(gl);
    }
}

/// A remote desktop of one color. It gets lighter with every Delete key, so a script can see
/// on the screen that its click arrived.
fn vnc_server() -> u16 {
    use std::io::{Read, Write};
    const WIDTH: u16 = 320;
    const HEIGHT: u16 = 200;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || -> std::io::Result<()> {
        let (mut stream, _) = listener.accept()?;
        let mut buf = [0u8; 20];
        stream.write_all(b"RFB 003.008\n")?;
        stream.read_exact(&mut buf[..12])?;
        stream.write_all(&[1, 1])?;
        stream.read_exact(&mut buf[..1])?;
        stream.write_all(&[0; 4])?;
        stream.read_exact(&mut buf[..1])?;
        stream.write_all(&[WIDTH.to_be_bytes(), HEIGHT.to_be_bytes()].concat())?;
        stream.write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0, 0, 0, 0, 0])?;
        let (mut light, mut drawn) = (40u8, None);
        loop {
            stream.read_exact(&mut buf[..1])?;
            match buf[0] {
                0 => stream.read_exact(&mut buf[..19])?,
                2 => {
                    stream.read_exact(&mut buf[..3])?;
                    stream.read_exact(&mut vec![0; u16::from_be_bytes([buf[1], buf[2]]) as usize * 4])?;
                }
                3 => {
                    stream.read_exact(&mut buf[..9])?;
                    if drawn == Some(light) {
                        std::thread::sleep(Duration::from_millis(30));
                        stream.write_all(&[0, 0, 0, 0])?;
                        continue;
                    }
                    drawn = Some(light);
                    let mut update = vec![0, 0, 0, 1, 0, 0, 0, 0];
                    update.extend([WIDTH.to_be_bytes(), HEIGHT.to_be_bytes()].concat());
                    update.extend([0; 4]);
                    update.extend([light, light, light, 0].repeat(WIDTH as usize * HEIGHT as usize));
                    stream.write_all(&update)?;
                }
                4 => {
                    stream.read_exact(&mut buf[..7])?;
                    if buf[0] == 1 && buf[3..7] == 0xffffu32.to_be_bytes() { light = light.saturating_add(80); }
                }
                5 => stream.read_exact(&mut buf[..5])?,
                _ => return Ok(()),
            }
        }
    });
    port
}

fn main() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let core = Core::new(Paths::under(folder.path()), runtime.handle().clone(), tx).unwrap();
    core.unlock(b"temporary-automation-fixture").unwrap();
    if std::env::args().nth(1).as_deref() == Some("terminal") {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            for status in [0, 7, 0] {
                let answer = if status == 0 { "Shiba online" } else { "Ошибка 7" };
                let msg = format!("\x1b]133;A\x07\x1b[32madmin@shiba\x1b[0m $ \x1b]133;B\x07status\r\n\x1b]133;C\x07\x1b[36m{answer}\x1b[0m\r\n\x1b]133;D;{status}\x07");
                if client.write_all(msg.as_bytes()).is_err() { return; }
                std::thread::sleep(Duration::from_secs(5));
            }
            std::thread::sleep(Duration::from_secs(45));
        });
        core.notify(brossh_gui::core::UiEvent::OpenTelnet { profile: String::new(), host: "127.0.0.1".into(), port });
    }
    if std::env::args().nth(1).as_deref() == Some("vnc") {
        let port = vnc_server();
        core.notify(brossh_gui::core::UiEvent::OpenVnc { host: "127.0.0.1".into(), port, password: String::new() });
    }
    if std::env::args().nth(1).as_deref() == Some("connect") {
        let home = folder.path().join("server");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("hello.txt"), b"from the server").unwrap();
        let port = runtime.block_on(ssh_transport::testing::spawn_shell_server(&home));
        core.save_profile(vault_core::Profile {
            certificate: None, name: "local server".into(), host: "127.0.0.1".into(), port,
            user: "tester".into(), auth_method: vault_core::AuthMethod::Password, secret_id: None,
            forwarding: vec![], terminal: Default::default(),
        }, Some(ssh_transport::testing::PASSWORD), None).unwrap();
    }
    let files = if std::env::args().nth(1).as_deref() == Some("files") {
        let local = folder.path().join("local");
        std::fs::create_dir(&local).unwrap();
        std::fs::write(local.join("upload.txt"), b"from local").unwrap();
        std::fs::write(local.join("notes.txt"), b"not selected").unwrap();
        let server = runtime.block_on(ftp_client::testing::TestServer::start(Default::default()));
        server.put("/download.txt", *b"from server");
        server.put("/report.txt", *b"not selected");
        let client = runtime.block_on(ftp_client::FtpClient::connect(server.options())).unwrap();
        Some((server, local, client))
    } else { None };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Shiba Automation Fixture")
            .with_inner_size([1200.0, 800.0]),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native("Shiba Automation Fixture", options, Box::new(move |cc| {
        core.attach(cc.egui_ctx.clone());
        let mut app = BrosshApp::new(core.clone(), rx);
        let files = files.map(|(server, local, client)| {
            app.open_ftp_client(&cc.egui_ctx, "Shiba Files".into(), client, local.clone());
            (server, local)
        });
        Ok(Box::new(Fixture {
            app, files,
            core,
            capture: std::env::var_os("SHIBA_FIXTURE_CAPTURE").map(Into::into),
            next_capture: Instant::now() + Duration::from_millis(400),
            deadline: Instant::now() + Duration::from_secs(std::env::var("SHIBA_FIXTURE_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(60)),
        }))
    })).unwrap();
}

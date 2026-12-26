// temporary: drives the real window with private data and a local test SSH server
use brossh_gui::{app::BrosshApp, core::Core, paths::Paths};
use eframe::egui;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering::SeqCst}};
type Nodes = Arc<Mutex<Vec<(String, String, egui::Rect)>>>;
struct Grab(Nodes);
impl egui::Plugin for Grab {
    fn debug_name(&self) -> &'static str { "grab" }
    fn output_hook(&mut self, _: &egui::Context, out: &mut egui::FullOutput) {
        let Some(update) = &out.platform_output.accesskit_update else { return };
        let mut v = Vec::new();
        for (_, n) in &update.nodes {
            let Some(b) = n.bounds() else { continue };
            let label = n.label().or(n.value()).unwrap_or("").to_string();
            v.push((label, format!("{:?}", n.role()), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))));
        }
        *self.0.lock().unwrap() = v;
    }
}
struct Ux { app: BrosshApp, core: Arc<Core>, rt: tokio::runtime::Handle, steps: Vec<String>, at: usize, wait: u32, pos: egui::Pos2, out: String, pending: Arc<AtomicBool>, nodes: Nodes, queue: Vec<egui::Event> }
impl eframe::App for Ux {
    fn logic(&mut self, ctx: &egui::Context, f: &mut eframe::Frame) { self.app.logic(ctx, f); }
    fn ui(&mut self, ui: &mut egui::Ui, f: &mut eframe::Frame) { ui.ctx().enable_accesskit(); self.app.ui(ui, f); ui.ctx().request_repaint(); }
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        raw.focused = true;
        raw.events.retain(|e| matches!(e, egui::Event::AccessKitActionRequest(_)));
        if self.pending.load(SeqCst) { return; }
        if !self.queue.is_empty() { raw.events.push(self.queue.remove(0)); return; }
        if self.wait > 0 { self.wait -= 1; return; }
        let Some(step) = self.steps.get(self.at).cloned() else { ctx.send_viewport_cmd(egui::ViewportCommand::Close); return; };
        self.at += 1; self.wait = 6;
        let (cmd, arg) = step.split_once(' ').unwrap_or((step.as_str(), ""));
        let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        use egui::PointerButton::{Primary, Secondary};
        let click = |q: &mut Vec<egui::Event>, pos, b| { q.push(egui::Event::PointerMoved(pos)); q.push(egui::Event::PointerMoved(pos)); q.push(button(pos, b, true)); q.push(button(pos, b, false)); };
        match cmd {
            "click" | "rclick" | "dclick" | "hover" | "last" => {
                let found = { let n = self.nodes.lock().unwrap();
                    let mut it = n.iter().filter(|(l, r, b)| l == arg && r != "Window" && b.width() > 0.0);
                    if cmd == "last" { it.last().cloned() } else { it.next().cloned() } };
                let Some((_, _, b)) = found else { println!("MISSING '{arg}'"); return };
                self.pos = b.center();
                if cmd == "hover" { self.queue.push(egui::Event::PointerMoved(self.pos)); self.wait = 45; }
                else { click(&mut self.queue, self.pos, if cmd == "rclick" { Secondary } else { Primary }); if cmd == "dclick" { click(&mut self.queue, self.pos, Primary); } self.wait = 12; }
            }
            "at" | "rat" | "mv" | "drag" => {
                let v: Vec<f32> = arg.split(' ').map(|x| x.parse().unwrap()).collect(); let p = egui::pos2(v[0], v[1]);
                match cmd { "at" => click(&mut self.queue, p, Primary), "rat" => click(&mut self.queue, p, Secondary), "mv" => self.queue.push(egui::Event::PointerMoved(p)),
                    _ => { let to = egui::pos2(v[2], v[3]); self.queue.extend([egui::Event::PointerMoved(p), button(p, Primary, true), egui::Event::PointerMoved(p.lerp(to, 0.5)), egui::Event::PointerMoved(to), button(to, Primary, false)]); } }
                self.pos = p; self.wait = 12;
            }
            "text" => raw.events.push(egui::Event::Text(arg.into())),
            "key" => { let k = egui::Key::from_name(arg).unwrap(); self.queue.extend([key(k, true), key(k, false)]); }
            "size" => { let (w, h) = arg.split_once(' ').unwrap(); ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w.parse().unwrap(), h.parse().unwrap()))); self.wait = 30; }
            "wheel" => raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, arg.parse().unwrap()), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: egui::Modifiers::NONE }),
            "wait" => self.wait = arg.parse().unwrap(),
            "telnet" => { self.core.notify(brossh_gui::core::UiEvent::OpenTelnet { profile: String::new(), host: "127.0.0.1".into(), port: arg.parse().unwrap() }); self.wait = 60; }
            "logout" => { let id = self.core.sessions()[0].id; self.rt.block_on(self.core.close_session(id)).unwrap(); }
            "pw" => raw.events.push(egui::Event::Text(std::fs::read_to_string(std::env::var("VMPW").unwrap()).unwrap())),
            "root" => { println!("root: {}", String::from_utf8_lossy(&std::process::Command::new("C:/Program Files/Git/usr/bin/ssh.exe").current_dir(std::path::Path::new(&std::env::var("VMPW").unwrap()).parent().unwrap()).args(["-i", "key", "-p", &std::env::var("VMPORT").unwrap(), "-o", "UserKnownHostsFile=kh", "-o", "StrictHostKeyChecking=no", "-o", "LogLevel=ERROR", "root@127.0.0.1", arg]).output().unwrap().stdout)); }
            "lose" => for s in self.core.sessions() { let _ = self.rt.block_on(s.session.disconnect()); },
            "set" => { let mut v = serde_json::to_value(self.core.app_settings()).unwrap(); let (k, x) = arg.split_once(' ').unwrap(); v[k] = serde_json::from_str(x).unwrap(); self.core.update_app_settings(serde_json::from_value(v).unwrap()).unwrap(); self.core.notify(brossh_gui::core::UiEvent::SettingsChanged); self.wait = 20; }
            "settings" => println!("{}", serde_json::to_string(&self.core.app_settings()).unwrap()),
            "login" => { let (c, n) = (self.core.clone(), arg.to_string()); self.rt.spawn(async move { if let Err(e) = c.login(&n, Some(ssh_transport::HostKeyPolicy::TrustOnFirstUse)).await { println!("login {e}"); } }); self.wait = 60; }
            "sftp" => { let id = self.core.sessions()[0].id; self.core.notify(brossh_gui::core::UiEvent::OpenSftp { session_id: id }); self.wait = 60; }
            "agent" => { // agent start | agent edit from|to | agent run command
                use brossh_control::{agent::{AgentRequest, FileOp, TextEdit}, events::{as_client_from, Origin}, Command, ControlTarget};
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                if what == "start" {
                    let home = std::path::PathBuf::from(&self.out).join(format!("data-{}/server", std::process::id()));
                    std::fs::create_dir_all(home.join("etc")).unwrap(); std::fs::write(home.join("etc/app.conf"), "port = 80\nname = shop\n").unwrap();
                    let port = self.rt.block_on(ssh_transport::testing::spawn_shell_server(&home));
                    self.core.save_profile(vault_core::Profile { certificate: None, name: "agent-ui".into(), host: "127.0.0.1".into(), port, user: "tester".into(), auth_method: vault_core::AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default() }, Some(ssh_transport::testing::PASSWORD), None).unwrap();
                    self.rt.block_on(self.core.login("agent-ui", Some(ssh_transport::HostKeyPolicy::TrustOnFirstUse))).unwrap();
                } else {
                    let session_id = self.core.sessions()[0].id;
                    let request = if what == "edit" { let (from, to) = rest.split_once('|').unwrap();
                        AgentRequest::Files { session_id, file: FileOp::Edit { path: "etc/app.conf".into(), edits: vec![TextEdit { old_text: from.into(), new_text: to.into(), replace_all: false }] }, reason: Some("Move the site to another port".into()) }
                    } else { serde_json::from_str(&rest.replace("SESSION", &session_id.to_string())).unwrap() };
                    let core = self.core.clone();
                    self.rt.spawn(async move { println!("agent: {:?}", as_client_from("t", Origin::mcp("helper"), core.execute(Command::Agent { request })).await); });
                }
                self.wait = 90;
            }
            "dump" => for (l, r, b) in self.nodes.lock().unwrap().iter().filter(|(l, _, _)| !l.is_empty()) { println!("{r} '{}' {:.0},{:.0} {:.0}x{:.0}", l.chars().take(90).collect::<String>().replace('\n', "|"), b.min.x, b.min.y, b.width(), b.height()); },
            "shot" => {
                self.pending.store(true, SeqCst);
                let (done, path) = (self.pending.clone(), format!("{}/{arg}.ppm", self.out));
                ctx.request_screenshot(move |image: Arc<egui::ColorImage>| {
                    let mut data = format!("P6 {} {} 255\n", image.size[0], image.size[1]).into_bytes();
                    for p in &image.pixels { data.extend_from_slice(&[p.r(), p.g(), p.b()]); }
                    std::fs::write(path, data).unwrap(); done.store(false, SeqCst);
                });
            }
            _ => println!("? {step}"),
        }
    }
}
fn main() {
    let arg = |n| std::env::args().nth(n).unwrap();
    let out = arg(1);
    let steps: Vec<String> = std::fs::read_to_string(arg(2)).unwrap().lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let dir = std::path::PathBuf::from(&out).join(format!("data-{}", std::process::id()));
    let home = dir.join("home");
    for d in ["projects", "logs", ".config"] { std::fs::create_dir_all(home.join(d)).unwrap(); }
    for (f, n) in [("report-2026.pdf", 48213), ("backup.tar.gz", 734003), ("notes.txt", 812), ("deploy.sh", 2210), (".bashrc", 300)] { std::fs::write(home.join(f), vec![b'x'; n]).unwrap(); }
    let (tx, rx) = std::sync::mpsc::channel();
    let core = Core::new(Paths::under(&dir), rt.handle().clone(), tx).unwrap();
    let empty = std::env::args().any(|a| a == "empty");
    if !empty {
        core.unlock(b"pane-shots").unwrap();
        let port = rt.block_on(async { std::env::var("VMPORT").unwrap().parse::<u16>().unwrap() });
        for (name, host, port, user) in [("testbox", "127.0.0.1", port, "admin"), ("shop-db", "10.0.2.2", 22, "deploy"), ("web-frontend-02", "10.20.0.12", 22, "deploy"),
            ("db-primary", "db1.internal.example.com", 2222, "postgres"), ("very-long-name-of-the-staging-cluster-node", "staging-node-17.eu-central.internal.example.com", 22, "administrator"), ("router", "192.168.1.1", 22, "admin")] {
            core.save_profile(vault_core::Profile { certificate: None, name: name.into(), host: host.into(), port, user: user.into(),
                auth_method: vault_core::AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default() }, Some(&std::fs::read_to_string(std::env::var("VMPW").unwrap()).unwrap()), None).unwrap();
        }
        let (rev, mut prefs) = core.get_profile_preferences("testbox").unwrap();
        prefs.options.show_banner = false; prefs.options.reconnect = false; prefs.options.open_sftp_on_login = false;
        core.save_profile_preferences("testbox", rev, &prefs).unwrap();
    }
    let options = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_title("ux").with_inner_size([1200.0, 800.0]).with_active(false), persist_window: false, ..Default::default() };
    let handle = rt.handle().clone();
    let d2 = dir.clone();
    eframe::run_native("ux", options, Box::new(move |cc| {
        core.attach(cc.egui_ctx.clone());
        let nodes = Nodes::default();
        cc.egui_ctx.add_plugin(Grab(nodes.clone()));
        Ok(Box::new(Ux { app: BrosshApp::new(core.clone(), rx), core, rt: handle, steps, at: 0, wait: 40, pos: Default::default(), out, pending: Default::default(), nodes, queue: vec![] }))
    })).unwrap();
    drop(rt);
    let _ = std::fs::remove_dir_all(d2);
}

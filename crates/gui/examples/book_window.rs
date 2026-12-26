//! Shibboleet with an empty vault of its own, driven by `automation/book`, which takes the pictures
//! of the guide and films it. Arguments: a folder for the data, the language (ru). Commands come as JSON lines on stdin. It never touches the real mouse and keyboard,
//! and the real ones reach it only after the command `live`.
use brossh_gui::{app::BrosshApp, core::{Core, UiEvent}, paths::Paths};
use eframe::egui;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Everything that can be named on the screen, as the last frame showed it.
#[derive(Default)]
struct Seen(Arc<Mutex<Vec<Value>>>);

impl egui::Plugin for Seen {
    fn debug_name(&self) -> &'static str { "book" }
    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let Some(update) = &output.platform_output.accesskit_update else { return };
        if update.nodes.len() < 3 { return }
        let scale = f64::from(ctx.pixels_per_point());
        let list = update.nodes.iter().filter_map(|(_, node)| {
            let r = node.bounds()?;
            Some(json!({
                "id": node.author_id().unwrap_or("").trim_start_matches("shiba."),
                "label": node.label().unwrap_or(""), "value": node.value().unwrap_or(""),
                "role": format!("{:?}", node.role()), "off": node.is_disabled(), "on": format!("{:?}", node.toggled()),
                "rect": [r.x0 * scale, r.y0 * scale, r.x1 * scale, r.y1 * scale],
            }))
        }).collect();
        *self.0.lock().unwrap() = list;
    }
}

struct Book {
    app: BrosshApp,
    commands: std::sync::mpsc::Receiver<Value>,
    events: std::collections::VecDeque<Value>,
    seen: Arc<Mutex<Vec<Value>>>,
    /// Frames to draw before the next command is taken.
    rest: u32,
    modifiers: egui::Modifiers,
    film: Option<Film>,
    /// The real mouse and keyboard reach it: for filming a script of AutoIt.
    /// It then draws only when something changes, because a script waits for every frame;
    /// film it from the screen, not with `film`.
    live: bool,
}

/// Every frame goes to ffmpeg with the time it was drawn, and the pointer is painted into it.
struct Film {
    frames: std::sync::mpsc::SyncSender<Option<Arc<egui::ColorImage>>>,
    writer: std::thread::JoinHandle<bool>,
    pointer: Option<egui::Pos2>,
    pressed: Option<std::time::Instant>,
}

impl Film {
    fn start(path: &str, size: [usize; 2]) -> std::io::Result<Self> {
        use std::io::Write;
        let mut ffmpeg = std::process::Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-use_wallclock_as_timestamps", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
            .arg(format!("{}x{}", size[0], size[1])).args(["-i", "-", "-r", "30", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "10", "-pix_fmt", "yuv444p"])
            .arg(path).stdin(std::process::Stdio::piped()).spawn()?;
        let mut pipe = ffmpeg.stdin.take().expect("piped");
        let (frames, queue) = std::sync::mpsc::sync_channel::<Option<Arc<egui::ColorImage>>>(4);
        let writer = std::thread::spawn(move || {
            // Pictures still on their way hold the sender, so the end is told, not awaited.
            while let Ok(Some(image)) = queue.recv() {
                if [image.width(), image.height()] == size && pipe.write_all(image.as_raw()).is_err() { break }
            }
            drop(pipe);
            ffmpeg.wait().is_ok_and(|status| status.success())
        });
        Ok(Self { frames, writer, pointer: None, pressed: None })
    }

    fn paint(&self, ctx: &egui::Context) {
        let Some(p) = self.pointer else { return };
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("film")));
        if let Some(age) = self.pressed.map(|at| at.elapsed().as_secs_f32()).filter(|age| *age < 0.45) {
            let left = 1.0 - age / 0.45;
            painter.circle(p, 6.0 + 22.0 * (1.0 - left), egui::Color32::from_white_alpha((50.0 * left) as u8), egui::Stroke::new(2.5, egui::Color32::from_rgba_unmultiplied(255, 196, 0, (255.0 * left) as u8)));
        }
        // A plain arrow, made of its body and its tail, a white edge under a black shape.
        let at = |x: f32, y: f32| p + egui::vec2(x, y) * 1.25;
        for (color, edge) in [(egui::Color32::WHITE, 3.0), (egui::Color32::BLACK, 0.0)] {
            for shape in [vec![at(0.0, 0.0), at(11.0, 11.2), at(0.0, 16.0)], vec![at(3.2, 11.0), at(6.0, 9.8), at(9.0, 17.0), at(6.3, 18.2)]] {
                painter.add(egui::Shape::convex_polygon(shape, color, egui::Stroke::new(edge, color)));
            }
        }
    }
}

fn answer(value: Value) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn modifiers(e: &Value) -> egui::Modifiers {
    let has = |name: &str| e["mods"].as_str().is_some_and(|m| m.contains(name));
    egui::Modifiers { alt: has("alt"), ctrl: has("ctrl"), shift: has("shift"), mac_cmd: false, command: has("ctrl") }
}

impl eframe::App for Book {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.live {
            return;
        }
        raw.events.clear();
        raw.focused = true;
        raw.hovered_files.clear();
        if let Some(info) = raw.viewports.get_mut(&raw.viewport_id) {
            info.focused = Some(true);
            info.minimized = Some(false);
            info.occluded = Some(false);
        }
        if let Some(e) = self.events.pop_front() {
            self.modifiers = modifiers(&e);
            raw.events.push(egui::Event::ModifiersChanged(self.modifiers));
            let scale = ctx.pixels_per_point();
            let pos = egui::pos2(e["x"].as_f64().unwrap_or(0.0) as f32 / scale, e["y"].as_f64().unwrap_or(0.0) as f32 / scale);
            if let Some(film) = self.film.as_mut().filter(|_| e["do"] == "down") { film.pressed = Some(std::time::Instant::now()); }
            let button = if e["button"] == "right" { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
            match e["do"].as_str().unwrap_or("") {
                "move" => { raw.events.push(egui::Event::PointerMoved(pos)); if let Some(film) = &mut self.film { film.pointer = Some(pos); } }
                "away" => { raw.events.push(egui::Event::PointerGone); if let Some(film) = &mut self.film { film.pointer = None; } }
                what @ ("down" | "up") => raw.events.push(egui::Event::PointerButton { pos, button, pressed: what == "down", modifiers: self.modifiers }),
                "text" => raw.events.push(egui::Event::Text(e["text"].as_str().unwrap_or("").into())),
                "paste" => raw.events.push(egui::Event::Paste(e["text"].as_str().unwrap_or("").into())),
                "copy" => raw.events.push(egui::Event::Copy),
                "wheel" => raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, e["dy"].as_f64().unwrap_or(0.0) as f32), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: self.modifiers }),
                "key" => if let Some(key) = e["key"].as_str().and_then(egui::Key::from_name) {
                    for pressed in [true, false] {
                        raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: self.modifiers });
                    }
                },
                _ => {}
            }
        } else {
            raw.events.push(egui::Event::ModifiersChanged(Default::default()));
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(if self.live { 500 } else if self.film.is_some() { 8 } else { 25 }));
        self.app.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
        if let Some(film) = &self.film {
            film.paint(ui.ctx());
            let frames = film.frames.clone();
            ui.ctx().request_screenshot(move |image: Arc<egui::ColorImage>| { let _ = frames.try_send(Some(image)); });
        }
        if !self.events.is_empty() { return }
        if self.rest > 0 {
            self.rest -= 1;
            if self.rest == 0 { answer(json!({ "ok": true })); }
            return;
        }
        let Ok(command) = self.commands.try_recv() else { return };
        match command["cmd"].as_str().unwrap_or("") {
            "tree" => answer(Value::Array(self.seen.lock().unwrap().clone())),
            "events" => {
                self.events = command["events"].as_array().cloned().unwrap_or_default().into();
                self.rest = command["rest"].as_u64().unwrap_or(6) as u32 + 1;
            }
            "size" => {
                let side = |name: &str| command[name].as_f64().unwrap_or(1000.0) as f32;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(side("w"), side("h"))));
                self.rest = 12;
            }
            "live" => {
                self.live = command["on"].as_bool().unwrap_or(false);
                let at = if self.live && !command["far"].as_bool().unwrap_or(false) { egui::pos2(40.0, 40.0) } else { egui::pos2(-4000.0, 100.0) };
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::OuterPosition(at));
                if at.x > 0.0 { ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus); }
                self.rest = 3;
            }
            "shot" => {
                let path = command["path"].as_str().unwrap_or("").to_owned();
                ui.ctx().request_screenshot(move |image: Arc<egui::ColorImage>| {
                    let mut pixels = format!("P6 {} {} 255\n", image.width(), image.height()).into_bytes();
                    for pixel in &image.pixels { pixels.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b()]); }
                    let done = std::fs::write(&path, pixels);
                    answer(json!({ "ok": done.is_ok() }));
                });
            }
            "film" => {
                let size = ui.ctx().content_rect().size() * ui.ctx().pixels_per_point();
                self.film = Film::start(command["path"].as_str().unwrap_or(""), [size.x.round() as usize, size.y.round() as usize]).ok();
                answer(json!({ "ok": self.film.is_some(), "size": [size.x, size.y] }));
            }
            "cut" => {
                let done = self.film.take().is_some_and(|film| { let _ = film.frames.send(None); film.writer.join().unwrap_or(false) });
                answer(json!({ "ok": done }));
            }
            "quit" => { answer(json!({ "ok": true })); std::process::exit(0) }
            _ => answer(json!({ "ok": false })),
        }
    }
}

fn main() {
    let home = std::path::PathBuf::from(std::env::args().nth(1).expect("a folder for the data"));
    std::fs::create_dir_all(&home).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (tx, told) = std::sync::mpsc::channel();
    let (pass, rx) = std::sync::mpsc::channel();
    // Files to edit are not shown on the desktop of whoever is filming.
    std::thread::spawn(move || told.into_iter().filter(|e| !matches!(e, UiEvent::OpenLocalPath { .. })).all(|e| pass.send(e).is_ok()));
    let core = Core::new(Paths::under(&home), runtime.handle().clone(), tx).unwrap();
    let mut settings = core.app_settings();
    settings.language = std::env::args().nth(2).unwrap_or_else(|| "ru".into());
    core.update_app_settings(settings).unwrap();
    let (send, commands) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if let Ok(value) = serde_json::from_str(&line) { if send.send(value).is_err() { return } }
        }
        // Nobody is left to drive it.
        std::process::exit(0);
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Shibboleet book").with_inner_size([1080.0, 720.0])
            .with_position([-4000.0, 100.0]).with_active(false).with_taskbar(false),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native("Shibboleet book", options, Box::new(move |cc| {
        core.attach(cc.egui_ctx.clone());
        cc.egui_ctx.enable_accesskit();
        cc.egui_ctx.set_embed_viewports(true);
        let seen = Seen::default();
        let list = seen.0.clone();
        cc.egui_ctx.add_plugin(seen);
        Ok(Box::new(Book { app: BrosshApp::new(core.clone(), rx), commands, events: Default::default(), seen: list, rest: 0, modifiers: Default::default(), film: None, live: false }))
    })).unwrap();
}

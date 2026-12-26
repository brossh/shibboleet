//! What a terminal is connected to when it is not SSH. The terminal itself is the same for all.

use crate::classic::ComboExt as _;
use crate::i18n::tr;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;

/// What the terminal sends.
pub enum LinkInput {
    /// Typed or pasted by the person.
    Typed(Vec<u8>),
    /// An answer of the terminal itself to a question of the other side.
    Reply(Vec<u8>),
    Resize(u16, u16),
    Close,
}

pub enum LinkEvent {
    Connected,
    Output(Vec<u8>),
    /// Why there is no connection any more.
    Ended(String),
}

/// One connection. It ends when `output` does, and by then everything it used is free again.
pub struct Link {
    pub input: mpsc::UnboundedSender<LinkInput>,
    pub output: mpsc::Receiver<LinkEvent>,
}

/// The ends of a link for the task that serves it.
pub struct LinkEnd {
    pub input: mpsc::UnboundedReceiver<LinkInput>,
    pub output: mpsc::Sender<LinkEvent>,
}

impl Link {
    pub fn new() -> (Self, LinkEnd) {
        let (input, from) = mpsc::unbounded_channel();
        // A server that sends without end has to wait for the window.
        let (to, output) = mpsc::channel(64);
        (Self { input, output }, LinkEnd { input: from, output: to })
    }
}

impl LinkEnd {
    /// False when nobody reads any more.
    pub async fn show(&self, bytes: Vec<u8>) -> bool { bytes.is_empty() || self.output.send(LinkEvent::Output(bytes)).await.is_ok() }
    pub async fn connected(&self) -> bool { self.output.send(LinkEvent::Connected).await.is_ok() }
    pub async fn ended(&self, why: impl Into<String>) { let _ = self.output.send(LinkEvent::Ended(why.into())).await; }
}

/// Opens the connection once the size of the window is known. Runs inside the runtime.
pub type Opener = Box<dyn FnOnce((u16, u16)) -> Link + Send>;

/// What stands in the window instead of the terminal, or above it.
pub enum Page { Terminal, Instead, Connect }

pub trait LinkSource: Send {
    /// As the tab names it, such as "Telnet".
    fn label(&self) -> &'static str;
    /// Where it leads.
    fn address(&self) -> String;
    fn icon(&self) -> &'static str { crate::icons::TERMINAL }
    /// Whether everything is there that a connection needs, such as a password.
    fn ready(&self) -> bool { true }
    fn open(&mut self, ctx: &egui::Context) -> Opener;
    /// One more of the same kind, for another pane.
    fn another(&self) -> Box<dyn LinkSource>;
    /// The fields to change before connecting again, or a question.
    fn page(&mut self, _ui: &mut egui::Ui, _closed: bool) -> Page { Page::Terminal }
    /// Something to say beside the title.
    fn note(&self) -> Option<String> { None }
    /// Files that go out as they are.
    fn files(&mut self) -> Option<&mut FileSender> { None }
}

pub enum FileChunk { Data(Vec<u8>), Done, Failed(String) }

#[derive(Default)]
pub struct FileState { busy: bool, message: String }

/// Sends a file as raw bytes, for devices that take their firmware or settings so.
pub struct FileSender {
    picker: crate::file_pick::Picker,
    tx: mpsc::Sender<FileChunk>,
    state: Arc<Mutex<FileState>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

/// The side of the connection.
pub struct FileEnd { chunks: mpsc::Receiver<FileChunk>, state: Arc<Mutex<FileState>>, ctx: egui::Context }

impl FileEnd {
    /// The next bytes to send.
    pub async fn next(&mut self) -> Vec<u8> {
        loop {
            match self.chunks.recv().await {
                Some(FileChunk::Data(bytes)) => return bytes,
                Some(FileChunk::Done) => self.end(tr("File sent").into()),
                Some(FileChunk::Failed(error)) => self.end(tr!("File transfer failed: {error}", error)),
                None => std::future::pending().await,
            }
        }
    }
    fn end(&self, message: String) { FileSender::update(&self.state, &self.ctx, false, message); }
}

impl Drop for FileEnd {
    fn drop(&mut self) {
        let busy = lock(&self.state).busy;
        if busy { self.end(tr("File transfer interrupted: disconnected").into()); }
    }
}

impl FileSender {
    pub fn new(ctx: &egui::Context) -> (Self, FileEnd) {
        let (tx, chunks) = mpsc::channel(1);
        let state: Arc<Mutex<FileState>> = Arc::default();
        (Self { picker: Default::default(), tx, state: state.clone() }, FileEnd { chunks, state, ctx: ctx.clone() })
    }

    pub fn status(&self) -> String { lock(&self.state).message.clone() }
    pub fn busy(&self) -> bool { lock(&self.state).busy }

    fn update(state: &Mutex<FileState>, ctx: &egui::Context, busy: bool, message: String) {
        *lock(state) = FileState { busy, message };
        ctx.request_repaint();
    }

    pub fn button(&mut self, ui: &mut egui::Ui, rt: &tokio::runtime::Handle, connected: bool) -> egui::Response {
        if let Some(Some(path)) = self.picker.take() {
            if connected { self.send(rt, ui.ctx().clone(), path); }
            else { Self::update(&self.state, ui.ctx(), false, tr("File transfer failed: disconnected").into()); }
        }
        let enabled = connected && !self.picker.busy() && !self.busy();
        let button = crate::theme::icon_button(ui, crate::icons::FILE_ARROW_UP, tr("Send file"), tr("Send file as raw bytes"), enabled);
        crate::automation::mark(&button, "send_file");
        if button.clicked() { self.picker.start(ui.ctx(), crate::file_pick::PickKind::Open, tr("Send file"), (tr("All files"), &[]), ""); }
        button
    }

    pub fn send(&self, rt: &tokio::runtime::Handle, ctx: egui::Context, path: std::path::PathBuf) {
        let (state, tx) = (self.state.clone(), self.tx.clone());
        Self::update(&state, &ctx, true, tr!("Sending {}…", path.display()));
        rt.spawn(async move {
            use tokio::io::AsyncReadExt;
            let sent: std::io::Result<()> = async {
                let gone = |_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, tr("connection closed"));
                let mut file = tokio::fs::File::open(&path).await?;
                let mut buffer = vec![0; 16 * 1024];
                loop {
                    let n = file.read(&mut buffer).await?;
                    if n == 0 { break; }
                    tx.send(FileChunk::Data(buffer[..n].to_vec())).await.map_err(gone)?;
                }
                tx.send(FileChunk::Done).await.map_err(gone)
            }.await;
            if let Err(error) = sent {
                let error = error.to_string();
                if tx.send(FileChunk::Failed(error.clone())).await.is_err() { Self::update(&state, &ctx, false, tr!("File transfer failed: {error}", error)); }
            }
        });
    }
}

/// The row with the address of a connection that has ended. True when it should be opened again.
fn address_row(ui: &mut egui::Ui, ready: bool, fields: impl FnOnce(&mut egui::Ui) -> bool) -> Page {
    let connect = ui.horizontal_wrapped(|ui| {
        let entered = fields(ui);
        crate::automation::named(ui.add_enabled(ready, crate::buttons::Button::new(crate::icons::SIGN_IN, tr("Connect"))), "link.address_row.connect").clicked() || entered && ready
    }).inner;
    if connect { Page::Connect } else { Page::Terminal }
}

fn entered(ui: &egui::Ui, field: &egui::Response) -> bool { field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) }

// ---------------------------------------------------------------- Telnet

pub struct Telnet { host: String, port: String, files: Option<FileSender> }

impl Telnet {
    pub fn new(host: &str, port: u16) -> Self { Self { host: host.to_owned(), port: port.to_string(), files: None } }
    fn target(&self) -> Option<(String, u16)> {
        let host = self.host.trim();
        Some((host.to_owned(), self.port.trim().parse().ok().filter(|port| *port != 0)?)).filter(|_| !host.is_empty())
    }
}

/// Enter is one key here and two bytes on the line; the codec writes them for a line feed.
fn telnet_lines(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut after_return = false;
    for &byte in bytes {
        match byte {
            b'\r' => out.push(b'\n'),
            b'\n' if after_return => {}
            byte => out.push(byte),
        }
        after_return = byte == b'\r';
    }
    out
}

impl LinkSource for Telnet {
    fn label(&self) -> &'static str { "Telnet" }
    fn address(&self) -> String { format!("{}:{}", self.host.trim(), self.port.trim()) }
    fn ready(&self) -> bool { self.target().is_some() }
    fn another(&self) -> Box<dyn LinkSource> { Box::new(Self { host: self.host.clone(), port: self.port.clone(), files: None }) }
    fn files(&mut self) -> Option<&mut FileSender> { self.files.as_mut() }
    fn note(&self) -> Option<String> { self.files.as_ref().map(FileSender::status).filter(|text| !text.is_empty()) }

    fn page(&mut self, ui: &mut egui::Ui, closed: bool) -> Page {
        if !closed { return Page::Terminal; }
        let ready = self.ready();
        address_row(ui, ready, |ui| {
            let label = ui.label(tr("Host")).id;
            let host = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut self.host).desired_width(200.0)), "link.page.host").labelled_by(label);
            let label = ui.label(tr("Port")).id;
            let port = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut self.port).hint_text("23").desired_width(56.0)), "link.page.port").labelled_by(label);
            entered(ui, &host) || entered(ui, &port)
        })
    }

    fn open(&mut self, ctx: &egui::Context) -> Opener {
        let (sender, mut files) = FileSender::new(ctx);
        self.files = Some(sender);
        let target = self.target();
        Box::new(move |size| {
            let (link, mut end) = Link::new();
            let handle = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || handle.block_on(async move {
                let Some((host, port)) = target else { return end.ended(tr("enter a host and a port")).await };
                let connecting = telnet_client::TelnetClient::connect(&host, port);
                let mut client = tokio::select! {
                    client = connecting => match client { Ok(client) => client, Err(error) => return end.ended(tr!("connection failed: {error}", error)).await },
                    _ = end.output.closed() => return,
                };
                let _ = client.resize(size.0, size.1).await;
                if !end.connected().await { return; }
                let why = loop {
                    let sent = tokio::select! {
                        ready = client.readable() => match ready {
                            Err(error) => break tr!("connection lost: {error}", error),
                            Ok(()) => match client.receive().await {
                                Ok(Some(bytes)) => { if !end.show(bytes).await { return; } Ok(()) }
                                Ok(None) => break tr("the server closed the connection").into(),
                                Err(error) => Err(error),
                            },
                        },
                        item = end.input.recv() => match item {
                            Some(LinkInput::Typed(bytes)) => client.send_text(&telnet_lines(&bytes)).await,
                            Some(LinkInput::Reply(bytes)) => client.send(&bytes).await,
                            Some(LinkInput::Resize(cols, rows)) => client.resize(cols, rows).await,
                            Some(LinkInput::Close) | None => break "disconnected".into(),
                        },
                        bytes = files.next() => client.send(&bytes).await,
                    };
                    if let Err(error) = sent { break tr!("connection lost: {error}", error); }
                };
                drop(client);
                end.ended(why).await;
            }));
            link
        })
    }
}

// ---------------------------------------------------------------- Serial

pub struct Serial { path: String, config: brossh_serial::Config, files: Option<FileSender> }

impl Serial {
    pub fn new(path: &str, config: brossh_serial::Config) -> Self { Self { path: path.to_owned(), config, files: None } }
}

impl LinkSource for Serial {
    fn label(&self) -> &'static str { tr("Serial") }
    fn address(&self) -> String { self.path.trim().to_owned() }
    fn icon(&self) -> &'static str { crate::icons::PLUG }
    fn ready(&self) -> bool { !self.path.trim().is_empty() }
    // A port can be open only once, so the other pane asks for another one.
    fn another(&self) -> Box<dyn LinkSource> { Box::new(Self::new("", self.config.clone())) }
    fn files(&mut self) -> Option<&mut FileSender> { self.files.as_mut() }
    fn note(&self) -> Option<String> {
        let sent = self.files.as_ref().map(FileSender::status).filter(|text| !text.is_empty()).map(|text| format!(" · {text}")).unwrap_or_default();
        Some(tr!("{} baud", self.config.baud_rate) + &sent)
    }

    fn page(&mut self, ui: &mut egui::Ui, closed: bool) -> Page {
        if !closed { return Page::Terminal; }
        let ready = self.ready();
        address_row(ui, ready, |ui| {
            let label = ui.label(tr("Device")).id;
            let path = crate::automation::field(ui.add(egui::TextEdit::singleline(&mut self.path).hint_text(if cfg!(windows) { "COM3" } else { "/dev/ttyUSB0" }).desired_width(160.0)), "link.page.path").labelled_by(label);
            crate::automation::combo(egui::ComboBox::from_id_salt("serial-ports").selected_text(tr("Devices")).show_styled(ui, |ui| match brossh_serial::available_ports() {
                Ok(ports) => for port in ports { ui.selectable_value(&mut self.path, port.port_name.clone(), port.port_name); },
                Err(error) => { ui.label(error.to_string()); }
            }), "serial.devices");
            crate::automation::combo(egui::ComboBox::from_id_salt("serial-baud").selected_text(tr!("{} baud", self.config.baud_rate)).show_styled(ui, |ui| {
                for rate in [9600, 19200, 38400, 57600, 115200, 230400] { ui.selectable_value(&mut self.config.baud_rate, rate, rate.to_string()); }
            }), "serial.baud");
            entered(ui, &path)
        })
    }

    fn open(&mut self, ctx: &egui::Context) -> Opener {
        let (sender, mut files) = FileSender::new(ctx);
        self.files = Some(sender);
        let (path, config) = (self.path.trim().to_owned(), self.config.clone());
        Box::new(move |_| {
            let (link, mut end) = Link::new();
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let port = match brossh_serial::open(&path, &config) { Ok(port) => port, Err(error) => return end.ended(tr!("{path} could not be opened: {error}", path, error)).await };
                if !end.connected().await { return; }
                let (mut reader, mut writer) = tokio::io::split(port);
                let mut buffer = [0u8; 8192];
                let why = loop {
                    let sent = tokio::select! {
                        read = reader.read(&mut buffer) => match read {
                            Ok(0) => break tr("the device is gone").into(),
                            Ok(n) => { if !end.show(buffer[..n].to_vec()).await { return; } Ok(()) }
                            Err(error) => Err(error),
                        },
                        item = end.input.recv() => match item {
                            Some(LinkInput::Typed(bytes) | LinkInput::Reply(bytes)) => writer.write_all(&bytes).await,
                            Some(LinkInput::Resize(..)) => Ok(()),
                            Some(LinkInput::Close) | None => break "disconnected".into(),
                        },
                        bytes = files.next() => writer.write_all(&bytes).await,
                    };
                    if let Err(error) = sent { break tr!("the device is gone: {error}", error); }
                };
                // Only one can have the port; the next connection may be waiting for it.
                drop((reader, writer));
                end.ended(why).await;
            });
            link
        })
    }
}

// ---------------------------------------------------------------- Mosh

/// The first connection is made by the login; every other one starts its own mosh-server.
pub struct Mosh { core: std::sync::Weak<crate::core::Core>, profile: String, session: Option<Arc<crate::core::MoshSession>> }

impl Mosh {
    pub fn new(core: &Arc<crate::core::Core>, session: Arc<crate::core::MoshSession>) -> Self {
        Self { core: Arc::downgrade(core), profile: session.profile.clone(), session: Some(session) }
    }
}

impl LinkSource for Mosh {
    fn label(&self) -> &'static str { "Mosh" }
    fn address(&self) -> String { self.profile.clone() }
    fn another(&self) -> Box<dyn LinkSource> { Box::new(Self { core: self.core.clone(), profile: self.profile.clone(), session: None }) }

    fn open(&mut self, _: &egui::Context) -> Opener {
        let (core, profile, session) = (self.core.clone(), self.profile.clone(), self.session.take());
        Box::new(move |size| {
            let (link, mut end) = Link::new();
            tokio::spawn(async move {
                let session = match (session, core.upgrade()) {
                    (Some(session), _) => session,
                    (None, None) => return,
                    (None, Some(core)) => tokio::select! {
                        opened = core.open_mosh(&profile) => match opened { Ok(session) => session, Err(error) => return end.ended(error).await },
                        _ = end.output.closed() => return,
                    },
                };
                let Some(mut painted) = session.client.take_output() else { return end.ended("this session is open elsewhere").await };
                session.client.resize(size.0, size.1);
                let mut leaves = false;
                while !leaves && !session.client.heard_from_server() && !session.client.is_closed() {
                    tokio::select! {
                        _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
                        _ = end.output.closed() => leaves = true,
                        item = end.input.recv() => match item {
                            Some(LinkInput::Resize(cols, rows)) => session.client.resize(cols, rows),
                            Some(LinkInput::Close) | None => leaves = true,
                            Some(_) => {}
                        },
                    }
                }
                if !leaves && end.connected().await {
                    loop {
                        tokio::select! {
                            bytes = painted.recv() => match bytes { Some(bytes) => if !end.show(bytes).await { break; }, None => break },
                            item = end.input.recv() => match item {
                                Some(LinkInput::Typed(bytes)) => session.client.send(&bytes),
                                // mosh-server answers such questions itself.
                                Some(LinkInput::Reply(_)) => {}
                                Some(LinkInput::Resize(cols, rows)) => session.client.resize(cols, rows),
                                Some(LinkInput::Close) | None => break,
                            },
                        }
                    }
                }
                let why = session.client.error().unwrap_or_else(|| "disconnected".into());
                if let Some(core) = core.upgrade() { core.close_mosh(session.id); } else { session.client.shutdown(); }
                end.ended(why).await;
            });
            link
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn soon<T>(work: impl std::future::Future<Output = T>) -> T { tokio::time::timeout(std::time::Duration::from_secs(5), work).await.expect("in time") }

    #[test]
    fn every_kind_of_line_end_is_one_enter() {
        assert_eq!(telnet_lines(b"a\rb\r\nc\nd\r"), b"a\nb\nc\nd\n");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn telnet_negotiates_types_sends_a_file_and_tells_why_it_ended() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ctx = egui::Context::default();
        let mut source = Telnet::new("127.0.0.1", listener.local_addr().unwrap().port());
        let mut link = source.open(&ctx)((80, 24));
        let (mut peer, _) = soon(listener.accept()).await.unwrap();
        peer.write_all(&[255, 251, 1, b'O', b'K']).await.unwrap();
        assert!(matches!(soon(link.output.recv()).await, Some(LinkEvent::Connected)));
        assert!(matches!(soon(link.output.recv()).await, Some(LinkEvent::Output(bytes)) if bytes == b"OK"));
        let mut answer = [0; 3];
        soon(peer.read_exact(&mut answer)).await.unwrap();
        assert_eq!(answer, [255, 253, 1]);
        assert!(link.input.send(LinkInput::Typed(b"hi\r".to_vec())).is_ok());
        let mut typed = [0; 4];
        soon(peer.read_exact(&mut typed)).await.unwrap();
        assert_eq!(&typed, b"hi\r\n");

        let folder = tempfile::tempdir().unwrap();
        let mut bytes = vec![b'a'; 40_000];
        (bytes[3], bytes[20]) = (255, b'\n');
        std::fs::write(folder.path().join("file"), &bytes).unwrap();
        let files = source.files().unwrap();
        files.send(&tokio::runtime::Handle::current(), ctx.clone(), folder.path().join("file"));
        bytes.insert(3, 255);
        let mut received = vec![0; bytes.len()];
        soon(peer.read_exact(&mut received)).await.unwrap();
        assert!(received == bytes);
        soon(async { while files.status() != "File sent" { tokio::time::sleep(std::time::Duration::from_millis(10)).await; } }).await;
        files.send(&tokio::runtime::Handle::current(), ctx, folder.path().join("missing"));
        soon(async { while files.busy() { tokio::time::sleep(std::time::Duration::from_millis(10)).await; } }).await;
        assert!(files.status().contains("failed"));

        drop(peer);
        assert!(matches!(soon(link.output.recv()).await, Some(LinkEvent::Ended(why)) if !why.is_empty()));
        assert!(soon(link.output.recv()).await.is_none());
    }
}

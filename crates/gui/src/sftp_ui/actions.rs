use crate::i18n::tr;
use super::*;

fn copy_no_replace(source: &Path, destination: &Path) -> std::io::Result<()> {
    let mut source = std::fs::File::open(source)?;
    let permissions = source.metadata()?.permissions();
    let mut destination = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    std::io::copy(&mut source, &mut destination)?;
    destination.set_permissions(permissions)
}

fn names(names: &[&str]) -> String {
    match names { [name] => (*name).to_owned(), names => tr!("{n} item" | "{n} items" % names.len()) }
}

pub(super) async fn direct(fs: &RemoteFilesystem, command: Command) -> Result<(), String> {
    match command {
        Command::SftpRename { from_path, to_path, .. } => fs.rename(&from_path, &to_path).await,
        Command::SftpCopy { from_path, to_path, .. } => fs.copy(&from_path, &to_path).await,
        Command::SftpCreateLink { link_path, target_path, .. } => match fs {
            RemoteFilesystem::Sftp(client, _) => client.symlink(&target_path, &link_path).await,
            _ => return Err("This server has no links".into()),
        },
        _ => return Err("This operation is not supported by this server".into()),
    }.map_err(|e| e.to_string())
}

/// False if the profile could not be written; the values count as unsaved then.
pub(super) fn save_display(core: &Core, profile: &str, (folder, widths): &(String, [u16; 8])) -> bool {
    let mut tried = None;
    loop {
        let Ok((revision, mut preferences)) = core.get_profile_preferences(profile) else { return false; };
        // Another try only helps if a second window of this profile was quicker.
        if tried.replace(revision) == Some(revision) { return false; }
        preferences.sftp.local_directory = folder.clone();
        preferences.sftp.file_column_widths = *widths;
        if core.save_profile_preferences(profile, revision, &preferences).is_ok() { return true; }
    }
}

use crate::remote_fs::Place;

type Connecting = std::pin::Pin<Box<dyn std::future::Future<Output = Result<RemoteFilesystem, ssh_transport::TransportError>> + Send>>;

struct BackendOptions {
    session_id: u64,
    profile_name: String,
    title: String,
    start_directory: String,
    local_directory: String,
    file_column_widths: [u16; 8],
    queue: Arc<TransferQueue>,
    on_open: Box<dyn FnOnce(Result<(), String>) + Send>,
    webdav: bool,
    protocol: &'static str,
    /// Under what the transfers of a saved server without a session are filed.
    key: Option<String>,
}

impl SftpTab {
    pub(super) fn folder_context_action(&mut self, side: Side, action: &str, ctx: &egui::Context) {
        let path = match side {
            Side::Local => self.local_dir.display().to_string(),
            Side::Remote => lock(&self.shared).remote_dir.clone(),
        };
        match action {
            "new_folder" => self.dialog = Some(Dialog::NewFolder { side, name: String::new() }),
            "new_file" => self.dialog = Some(Dialog::NewFile { side, name: String::new() }),
            "create_link" => self.create_link_dialog(side, None),
            "paste" => self.paste(side),
            "refresh" => self.refresh(side),
            "copy_path" => ctx.copy_text(path),
            "permissions" => self.permissions_dialog(side, vec![Row { path, is_dir: true, ..Row::default() }]),
            "select_all" => self.mark_all(side),
            "properties" => self.current_folder_properties_dialog(side),
            "terminal" => self.core.notify(UiEvent::OpenTerminalAt { session_id: crate::core::sudo::connection_of(self.session_id), directory: path }),
            "open_folder" => self.open_local_path(Path::new(&path)),
            "drive" => self.connect_as_drive(path),
            _ => {}
        }
    }
    pub fn open(
        core: Arc<Core>,
        rt: &tokio::runtime::Handle,
        ctx: egui::Context,
        session: SshSession,
        session_id: u64,
        title: String,
        start_directory: String,
        queue: Arc<TransferQueue>,
        on_open: Box<dyn FnOnce(Result<(), String>) + Send>,
    ) -> Self {
        Self::open_for_profile(
            core,
            rt,
            ctx,
            session,
            session_id,
            title.clone(),
            title,
            start_directory,
            String::new(),
            [0, 80, 100, 120, 0, 80, 100, 120],
            queue,
            on_open,
        )
    }

    pub fn open_for_profile(
        core: Arc<Core>,
        rt: &tokio::runtime::Handle,
        ctx: egui::Context,
        session: SshSession,
        session_id: u64,
        profile_name: String,
        title: String,
        start_directory: String,
        local_directory: String,
        file_column_widths: [u16; 8],
        queue: Arc<TransferQueue>,
        on_open: Box<dyn FnOnce(Result<(), String>) + Send>,
    ) -> Self {
        let backend = async move {
            session.sftp().await.map(|client| RemoteFilesystem::from_sftp(Arc::new(client)))
        };
        Self::open_backend(core, rt, ctx, BackendOptions {
            session_id, profile_name, title, start_directory, local_directory, file_column_widths,
            queue, on_open, webdav: false, protocol: "SFTP", key: None,
        }, Box::pin(backend))
    }

    pub fn open_webdav(
        core: Arc<Core>, rt: &tokio::runtime::Handle, ctx: egui::Context,
        url: String, username: String, password: String,
        on_open: Box<dyn FnOnce(Result<(), String>) + Send>,
    ) -> Self {
        let place = Place { title: url.clone(), backend: crate::remote_fs::Backend::Webdav { url, username, password }, saved: None };
        Self::open_network(core, rt, ctx, place, on_open)
    }

    pub fn set_smb_discovery(&mut self, event: crate::core::UiEvent) {
        self.smb_discovery = Some(event);
    }

    pub fn open_network(
        core: Arc<Core>, rt: &tokio::runtime::Handle, ctx: egui::Context,
        place: Place,
        on_open: Box<dyn FnOnce(Result<(), String>) + Send>,
    ) -> Self {
        let protocol = match &place.backend {
            crate::remote_fs::Backend::Webdav { .. } => "WebDAV",
            crate::remote_fs::Backend::Ftps { .. } => "FTPS",
            crate::remote_fs::Backend::Smb { .. } => "SMB",
            crate::remote_fs::Backend::S3 { .. } => "S3",
            crate::remote_fs::Backend::Sftp(_) => "SFTP",
        };
        let discovery = match &place.backend {
            crate::remote_fs::Backend::Smb { username, password, workgroup, .. } => Some(UiEvent::OpenSmbDiscovery {
                address: String::new(), username: username.clone(), password: zeroize::Zeroizing::new(password.clone()), workgroup: workgroup.clone(),
            }),
            _ => None,
        };
        let mut tab = Self::open_server(core, rt, ctx, place.title.clone(), protocol, place.key(), Box::pin(RemoteFilesystem::connect(place.backend.clone())), on_open);
        tab.smb_discovery = discovery;
        // Other windows offer this server for their left panel.
        tab.queue.register_place(tab.session_id, place);
        tab
    }

    pub(crate) fn open_ftp_client(
        core: Arc<Core>, ctx: egui::Context, title: String, client: ftp_client::FtpClient,
        local: PathBuf, on_open: Box<dyn FnOnce(Result<(), String>) + Send>,
    ) -> Self {
        let rt = core.runtime().clone();
        let backend = Box::pin(async move { Ok(RemoteFilesystem::from_ftp(client)) });
        Self::open_network_folder(core, &rt, ctx, title, "FTPS", None, backend, on_open, local.to_string_lossy().into_owned())
    }

    pub(super) fn open_server(
        core: Arc<Core>, rt: &tokio::runtime::Handle, ctx: egui::Context,
        title: String, protocol: &'static str, key: Option<String>, backend: Connecting,
        on_open: Box<dyn FnOnce(Result<(), String>) + Send>,
    ) -> Self {
        Self::open_network_folder(core, rt, ctx, title, protocol, key, backend, on_open, String::new())
    }

    fn open_network_folder(
        core: Arc<Core>, rt: &tokio::runtime::Handle, ctx: egui::Context,
        title: String, protocol: &'static str, key: Option<String>, backend: Connecting,
        on_open: Box<dyn FnOnce(Result<(), String>) + Send>, local_directory: String,
    ) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(3 << 61);
        let session_id = NEXT.fetch_add(1, Ordering::Relaxed);
        let queue = core.transfers().clone();
        // An FTP server tells where the files of this login are.
        let start_directory = if protocol == "FTPS" { "." } else { "/" }.into();
        Self::open_backend(core, rt, ctx, BackendOptions {
            session_id, profile_name: String::new(), title, start_directory,
            local_directory, file_column_widths: [0, 80, 100, 120, 0, 80, 100, 120],
            queue, on_open, webdav: true, protocol, key,
        }, backend)
    }

    fn open_backend(
        core: Arc<Core>, rt: &tokio::runtime::Handle, ctx: egui::Context,
        options: BackendOptions,
        backend: Connecting,
    ) -> Self {
        let BackendOptions { session_id, profile_name, title, start_directory, local_directory,
            file_column_widths, queue, on_open, webdav, protocol, key,
        } = options;
        let shared = Arc::new(Mutex::new(Shared { loading: true, ..Default::default() }));
        let (s2, c2) = (shared.clone(), ctx.clone());
        let (network_queue, asked) = (queue.clone(), core.clone());
        rt.spawn(async move {
            let result = async {
                let client = backend.await?;
                let start = if start_directory.trim().is_empty() { "." } else { start_directory.trim() };
                let remote_dir = client.canonicalize(start).await?;
                let began = std::time::Instant::now();
                let list = client.list_dir(&remote_dir).await?;
                Ok::<_, ssh_transport::TransportError>((client, remote_dir, list, began))
            }.await;
            on_open(result.as_ref().map(|_| ()).map_err(|e| e.to_string()));
            let mut s = lock(&s2);
            s.loading = false;
            match result {
                Ok((client, home, list, began)) => {
                    // The window was closed while it was still connecting.
                    if s.closed { return; }
                    let client = Arc::new(client);
                    if let Some(ftp) = client.ftp_client() { network_queue.register_ftp(session_id, ftp); }
                    else if webdav { network_queue.register_net(session_id, client.clone()); }
                    #[cfg(feature = "smb")]
                    if let Some(native) = client.smb_native() {
                        let transfer = Arc::new(crate::smb_transfer::SmbTransfer::new(native, client.clone()));
                        network_queue.register_smb(session_id, transfer.clone());
                        s.smb_transfer = Some(transfer);
                    }
                    if let Some(key) = key {
                        let goes_on = network_queue.adopt(&key, session_id);
                        if goes_on > 0 { asked.info(format!("{}: {goes_on} unfinished transfers go on.", crate::core::sudo::server_title(&key))); }
                    }
                    s.client = Some(client);
                    s.show(home, Arc::new(list), began, true);
                }
                Err(e) => s.error = Some(e.to_string()),
            }
            c2.request_repaint();
        });
        let default_local = platform::dirs::home()
            .unwrap_or_else(|| PathBuf::from("/"));
        let local_dir = if local_directory.is_empty() {
            default_local
        } else {
            PathBuf::from(&local_directory)
        };
        let mut tab = Self {
            profile_name,
            title,
            session_id,
            webdav,
            protocol,
            core,
            rt: rt.clone(),
            ctx,
            shared,
            queue,
            view: View::Browse,
            local_dir,
            file_column_widths,
            persisted_display: (local_directory, file_column_widths),
            local: Arc::default(),
            local_error: None,
            panes: [Pane::new(), Pane::new()],
            active: Side::Remote,
            split: 0.5,
            drag_rows: Default::default(),
            enqueue_paused: [false, false],
            if_exists: [IfExists::Ask, IfExists::Ask],
            auto_refresh: true,
            show_hidden: true,
            compare: false,
            cache_folders: true,
            follow: true,
            queue_sel: None,
            deferred_transfer_conflicts: HashSet::new(),
            log: Vec::new(),
            seen_finished: Default::default(),
            dialog: None,
            clip: None,
            action: WindowAction::None,
            reconnecting: false,
            agent: None,
            follow_agent: true,
            follow_terminal: false,
            terminal_folder: None,
            protected: false,
            sync: None,
            smb_discovery: None,
            open_copies: Arc::new(Mutex::new(Vec::new())),
            shown: Default::default(),
            travel: Default::default(),
            transfers: Default::default(),
            pair: Default::default(),
            display_unsaved: None,
            #[cfg(test)]
            gate: None,
        };
        tab.refresh_local();
        tab
    }

    /// This window reaches the files as root.
    pub fn is_root(&self) -> bool { crate::core::sudo::is_root_id(self.session_id) }

    pub fn is_webdav(&self) -> bool { self.protocol == "WebDAV" }

    /// The SSH connection under this file manager is gone; the lists only show what was there.
    pub(super) fn connection_lost(&self) -> bool {
        !self.webdav && self.core.session(self.session_id).is_some_and(|live| live.session.is_closed())
    }

    pub fn reconnect_failed(&mut self) { self.reconnecting = false; }

    /// Local and remote folder on screen, to continue there after a reconnect.
    pub fn folders(&self) -> (String, String) {
        (self.local_dir.display().to_string(), lock(&self.shared).remote_dir.clone())
    }

    pub fn protocol(&self) -> &'static str { self.protocol }

    pub(super) fn note(&mut self, text: impl Into<String>) {
        let time = chrono::Local::now().format("%H:%M:%S").to_string();
        self.log.push(format!("{time}  {}", crate::i18n::shown(text.into())));
        if self.log.len() > 2000 { self.log.drain(..200); }
    }

    pub(super) fn set_split(&mut self, split: f32) {
        self.split = split.clamp(0.2, 0.8);
    }

    /// The local folder or the width of a column is another one now.
    pub(super) fn display_changed(&mut self) { self.display_unsaved = Some(std::time::Instant::now()); }

    /// Remember folder and columns a moment after the last change, on another
    /// thread: the profile is encrypted and written to the disk.
    pub(super) fn save_display_soon(&mut self, ctx: &egui::Context) {
        const PAUSE: std::time::Duration = std::time::Duration::from_secs(1);
        let Some(changed) = self.display_unsaved else { return; };
        // A column is being dragged.
        let rest = if ctx.input(|i| i.pointer.any_down()) { PAUSE } else { PAUSE.saturating_sub(changed.elapsed()) };
        if !rest.is_zero() { return ctx.request_repaint_after(rest); }
        self.display_unsaved = None;
        let Some(display) = self.unsaved_display() else { return; };
        let (core, profile) = (self.core.clone(), self.profile_name.clone());
        self.elsewhere(move || save_display(&core, &profile, &display).then_some(display), |tab, saved| if let Some(display) = saved { tab.persisted_display = display; });
    }

    /// Local folder and widths, if they are not remembered yet.
    fn unsaved_display(&self) -> Option<(String, [u16; 8])> {
        let display = (self.folder_of(Side::Local), self.file_column_widths);
        (!self.webdav && self.persisted_display != display).then_some(display)
    }

    /// Remember folder and columns now.
    pub(super) fn persist_display_preferences(&mut self) {
        let Some(display) = self.unsaved_display() else { return; };
        if save_display(&self.core, &self.profile_name, &display) { self.persisted_display = display; }
    }

    /// An agent looked at or changed something here.
    pub fn agent_worked(&mut self, folder: &str, item: Option<&str>, changed: bool) {
        let place = AgentPlace { folder: folder.to_owned(), item: item.map(Into::into), arriving: false };
        self.agent = Some(place);
        let here = self.folder_of(Side::Remote);
        // The list on screen follows by itself.
        if changed { lock(&self.shared).touch(folder); }
        let busy = self.dialog.is_some();
        if self.follow_agent && !busy && here != folder {
            self.go_to_agent();
        } else if here == folder {
            if let Some(place) = self.agent.as_mut().filter(|_| self.follow_agent && !busy) { place.arriving = true; }
        }
    }

    /// Remote folder, selected item and whether the tab follows the agent.
    #[cfg(test)]
    pub(crate) fn agent_view(&self) -> (String, Option<String>, bool) {
        (lock(&self.shared).remote_dir.clone(), self.panes[1].selected.clone(), self.follow_agent)
    }

    #[cfg(test)]
    pub(crate) fn person_opens(&mut self, dir: &str) {
        self.go_remote(dir.into(), true);
    }

    pub(super) fn go_to_agent(&mut self) {
        let Some(place) = &mut self.agent else { return };
        place.arriving = true;
        let folder = place.folder.clone();
        self.go_remote(folder, true);
    }

    /// Select what the agent works on as soon as its folder is listed, and stop
    /// following when the person has gone somewhere else.
    pub(super) fn watch_agent(&mut self) {
        let Some(place) = &mut self.agent else { return };
        let (here, ready, failed) = {
            let s = lock(&self.shared);
            (s.remote_dir.clone(), s.settled(), s.error.is_some())
        };
        if !ready { return; }
        if here == place.folder {
            if std::mem::take(&mut place.arriving) {
                let listed = place.item.clone().filter(|item| lock(&self.shared).remote.iter().any(|e| &e.name == item));
                if listed.is_some() { self.panes[1].selected = listed; }
            }
        } else if place.arriving {
            // Opening the folder failed, or the first listing came after the request.
            place.arriving = false;
            if !failed && self.follow_agent { self.go_to_agent(); }
        } else {
            self.follow_agent = false;
        }
    }

    pub fn show_folder(&mut self, folder: String) {
        self.view = View::Browse;
        if lock(&self.shared).remote_dir != folder { self.go_remote(folder, true); }
    }

    /// Only a change of folder in the terminal moves this window, so one may look around in between.
    pub(super) fn watch_terminal(&mut self) {
        if !self.follow_terminal || self.dialog.is_some() || !self.connected() || lock(&self.shared).loading { return; }
        let folder = self.core.terminal_folder(crate::core::sudo::connection_of(self.session_id));
        if folder.is_none() || folder == self.terminal_folder { return; }
        self.terminal_folder.clone_from(&folder);
        if let Some(folder) = folder { self.show_folder(folder); }
    }

    pub(super) fn agent_strip(&mut self, ui: &mut Ui, t: &Tokens) {
        let Some(place) = &self.agent else { return };
        let text = match &place.item {
            Some(item) => tr!("Agent: {item} in {}", place.folder, item),
            None => tr!("Agent: {}", place.folder),
        };
        ui.horizontal(|ui| {
            ui.colored_label(t.accent, "●");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let follow = crate::buttons::Button::selectable(self.follow_agent, crate::icons::EYE, tr("Follow agent"))
                    .hint(tr("Open the folder where the agent works. Going to another folder turns this off."));
                if crate::automation::named(ui.add(follow), "agent.follow").clicked() {
                    self.follow_agent = !self.follow_agent;
                    if self.follow_agent { self.go_to_agent(); }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(crate::core::command_risk::display_safe(&text)).truncate()).on_hover_text(&text);
                });
            });
        });
    }

    pub(super) fn connected(&self) -> bool {
        lock(&self.shared).client.is_some()
    }

    pub(super) fn erase_dialog(&mut self, side: Side) {
        if side == Side::Remote && !self.connected() { return; }
        let rows = self.selected_rows(side);
        if !rows.is_empty() { self.dialog = Some(Dialog::Delete(delete::Deletion::new(self, side, rows))); }
    }

    pub(super) fn rename_dialog(&mut self, side: Side) {
        if side == Side::Remote && !self.connected() {
            return;
        }
        if let Some(r) = self.selected_row(side) {
            self.dialog = Some(Dialog::Rename {
                side,
                from: r.path,
                to: r.name,
                focus: true,
            });
        }
    }

    pub(super) fn properties_dialog(&mut self) {
        if !self.connected() {
            return;
        }
        if let Some(row) = self.selected_row(Side::Remote) {
            self.show_properties(row);
        }
    }

    pub(super) fn current_folder_properties_dialog(&mut self, side: Side) {
        let row = match side {
            Side::Local => {
                let dir = self.local_dir.clone();
                let name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dir.display().to_string());
                let modified = std::fs::metadata(&dir)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs());
                Row {
                    name,
                    path: dir.display().to_string(),
                    is_dir: true,
                    size: 0,
                    modified,
                    stat: None,
                }
            }
            Side::Remote => {
                let dir = lock(&self.shared).remote_dir.clone();
                let name = dir
                    .rsplit('/')
                    .find(|s| !s.is_empty())
                    .unwrap_or(&dir)
                    .to_string();
                Row {
                    name,
                    path: dir,
                    is_dir: true,
                    size: 0,
                    modified: None,
                    stat: None,
                }
            }
        };
        self.show_properties(row);
    }

    pub(super) fn create_link_dialog(&mut self, side: Side, selected: Option<&Row>) {
        let (link_path, target_path) = match (side, selected) {
            (Side::Local, Some(row)) => (format!("{}.link", row.path), row.path.clone()),
            (Side::Remote, Some(row)) => (format!("{}.link", row.path), row.path.clone()),
            (Side::Local, None) => (
                self.local_dir.join("link").display().to_string(),
                String::new(),
            ),
            (Side::Remote, None) => (
                join_remote(&lock(&self.shared).remote_dir, "link"),
                String::new(),
            ),
        };
        self.dialog = Some(Dialog::CreateLink {
            side,
            link_path,
            target_path,
        });
    }

    pub(super) fn submit_create_link(&self, side: Side, link_path: String, target_path: String) {
        let command = Command::SftpCreateLink {
            profile: self.profile_name.clone(),
            location: match side {
                Side::Local => SftpLinkLocation::Local,
                Side::Remote => SftpLinkLocation::Remote,
            },
            link_path: link_path.clone(),
            target_path,
        };
        if side == Side::Remote {
            return self.core_remote_op(command);
        }
        let (core, shared, ctx) = (self.core.clone(), self.shared.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            match audit::observe(
                core.execute(command).await,
                "sftp",
                "submit_create_link",
                file!(),
                line!(),
            ) {
                Ok(reply) => core.info(
                    reply
                        .detail
                        .unwrap_or_else(|| format!("created link {link_path}")),
                ),
                Err(error) => core.error(format!("could not create link {link_path}: {error}")),
            }
            lock(&shared).changed_here();
            ctx.request_repaint();
        });
    }

    pub(super) fn open_remote(&mut self, edit: bool, choose_application: bool) {
        if self.protocol == "SMB" && !edit {
            let Some(row) = self.selected_row(Side::Remote).filter(|r| !r.is_dir) else { return; };
            let Some(client) = lock(&self.shared).client.clone() else { return; };
            let copies = Arc::downgrade(&self.open_copies);
            let (core, ctx) = (self.core.clone(), self.ctx.clone());
            self.note(tr!("Opening {}.", row.name));
            self.rt.spawn(async move {
                let result: Result<(), String> = async {
                    let name = Path::new(&row.name).file_name()
                        .filter(|name| *name != "." && *name != "..")
                        .ok_or("Invalid remote file name")?;
                    let dir = tempfile::Builder::new().prefix("brossh-smb-open-").tempdir()
                        .map_err(|e| e.to_string())?;
                    let path = dir.path().join(name);
                    let output = platform::fs::open_private(
                        std::fs::OpenOptions::new().write(true).create_new(true), &path,
                    ).map_err(|e| e.to_string())?;
                    let mut output = tokio::fs::File::from_std(output);
                    client.download_to(&row.path, &mut output).await.map_err(|e| e.to_string())?;
                    drop(output);
                    platform::fs::set_read_only(&path).map_err(|e| e.to_string())?;
                    let copies = copies.upgrade().ok_or("The SMB tab was closed")?;
                    if choose_application {
                        crate::portal::open_with(&path, false).await?;
                    } else {
                        core.open_local_path(&path.to_string_lossy())?;
                    }
                    lock(&copies).push(dir);
                    Ok(())
                }.await;
                if let Err(error) = result {
                    core.error(format!("Could not open {}: {error}", row.path));
                }
                ctx.request_repaint();
            });
            return;
        }
        if self.webdav { self.note(tr("This operation is not supported by this server.")); return; }
        let Some(row) = self.selected_row(Side::Remote).filter(|r| !r.is_dir) else {
            return;
        };
        let core = self.core.clone();
        let (profile, root) = (self.profile_name.clone(), self.is_root());
        self.note(format!(
            "{} {}.",
            if edit { tr("Editing") } else { tr("Opening") },
            row.name
        ));
        self.rt.spawn(async move {
            if let Err(e) = audit::observe(
                core.sftp_open_as(&profile, &row.path, edit, choose_application, root).await,
                "sftp",
                "open_remote",
                file!(),
                line!(),
            ) {
                core.error(format!("Could not open {}: {e}", row.path));
            }
        });
    }

    pub(super) fn hash_dialog(&mut self, path: String, algorithm: SftpHashAlgorithm) {
        if self.webdav { self.note(tr("This operation is not supported by this server.")); return; }
        let result = Arc::new(Mutex::new(None));
        let (core, ctx, slot) = (self.core.clone(), self.ctx.clone(), result.clone());
        let command = Command::SftpHash {
            profile: self.profile_name.clone(),
            path: path.clone(),
            algorithm,
        };
        let own = self.own_sftp();
        let file = path.clone();
        self.rt.spawn(async move {
            let answer = if let Some(sftp) = own { crate::core::file_hash(&sftp, &file, algorithm).await.map(|(hex, _)| hex) } else { core.execute(command).await.and_then(|reply| {
                audit::observe(
                    serde_json::from_value::<brossh_control::api::SftpHashInfo>(
                        reply.data.unwrap_or_default(),
                    )
                    .map(|info| info.hex)
                    .map_err(|e| e.to_string()),
                    "sftp",
                    "hash_dialog",
                    file!(),
                    line!(),
                )
            }) };
            *lock(&slot) = Some(answer);
            ctx.request_repaint();
        });
        self.dialog = Some(Dialog::Hash {
            path,
            algorithm,
            result,
        });
    }

    pub(super) fn mirror_dialog(&mut self, direction: TransferDirection) {
        if self.webdav { self.note(tr("This operation is not supported by this server.")); return; }
        let remote_dir = lock(&self.shared).remote_dir.clone();
        let local_dir = self.local_dir.display().to_string();
        let (local, remote) = match direction {
            TransferDirection::Upload => {
                match self.selected_row(Side::Local).filter(|r| r.is_dir) {
                    Some(r) => (r.path, join_remote(&remote_dir, &r.name)),
                    None => (local_dir, remote_dir),
                }
            }
            TransferDirection::Download => {
                match self.selected_row(Side::Remote).filter(|r| r.is_dir) {
                    Some(r) => (self.local_dir.join(&r.name).display().to_string(), r.path),
                    None => (local_dir, remote_dir),
                }
            }
        };
        self.dialog = Some(Dialog::Mirror {
            direction,
            local,
            remote,
            delete_extra: false,
            result: None,
        });
    }

    /// The states of a remote file edited in this session, the oldest first.
    pub(super) fn file_versions(&self, path: &str) -> Vec<crate::remote_edit::Version> {
        self.core.session(self.session_id).and_then(|live| {
            lock(&live.working_copies).iter().find(|c| c.edit && c.remote_path == path && c.is_root() == self.is_root()).map(|c| c.versions())
        }).unwrap_or_default()
    }

    pub(super) fn restore_version(&mut self, path: &str, version: &crate::remote_edit::Version) {
        let Some(live) = self.core.session(self.session_id) else { return };
        let result = lock(&live.working_copies).iter().find(|c| c.edit && c.remote_path == path && c.is_root() == self.is_root())
            .map_or_else(|| Err("the file is no longer open for editing".to_owned()), |c| c.restore(version));
        self.note(match result {
            Ok(()) => tr!("Restoring an earlier version of {path}; it is uploaded now.", path),
            Err(e) => tr!("Could not restore {path}: {e}", path, e),
        });
    }

    /// What dos2unix does, for a file that is on the server already.
    pub(super) fn correct_line_endings(&mut self, path: &str) {
        let Some(fs) = lock(&self.shared).client.clone() else { return; };
        let (core, path) = (self.core.clone(), path.to_owned());
        self.remote_change(vec![path.clone()], move |_| async move {
            let changed = match &*fs {
                RemoteFilesystem::Sftp(client, _) => crate::transfers::correct_on_server(client, &path).await?,
                fs => {
                    let bytes = fs.read_file(&path).await.map_err(|e| e.to_string())?;
                    if bytes.contains(&0) { return Err("this is not a text file".into()); }
                    match crate::line_endings::to_linux(&bytes) {
                        Some(fixed) => { fs.write_file(&path, &fixed).await.map_err(|e| e.to_string())?; true }
                        None => false,
                    }
                }
            };
            core.info(if changed { format!("{path} has Linux line endings now.") } else { format!("{path} has Linux line endings already.") });
            Ok(())
        });
    }

    pub(super) fn sync_dialog(&mut self) {
        let remote_dir = lock(&self.shared).remote_dir.clone();
        let (local, remote) = match self.selected_row(Side::Local).filter(|r| r.is_dir) {
            Some(r) => (r.path, join_remote(&remote_dir, &r.name)),
            None => (self.local_dir.display().to_string(), remote_dir),
        };
        self.dialog = Some(Dialog::Sync { local, remote, skip: crate::folder_sync::DEFAULT_SKIP.into() });
    }

    /// Look at the folder once more: "Start" may be clicked before the dialog knows about it.
    pub(super) fn start_sync(&mut self, local: &str, remote: &str, skip: &str) {
        use rows::Work;
        let [local, remote, skip] = [local, remote, skip].map(str::to_owned);
        let folder = rows::WatchedFolder(PathBuf::from(&local));
        self.elsewhere(move || folder.run(), move |tab, found| match found {
            Ok(()) => tab.keep_up_to_date(&local, &remote, &skip),
            Err(why) => {
                tab.note(why);
                if tab.dialog.is_none() { tab.dialog = Some(Dialog::Sync { local, remote, skip }); }
            }
        });
    }

    fn keep_up_to_date(&mut self, local: &str, remote: &str, skip: &str) {
        let Some(live) = self.core.session(self.session_id) else { self.note(tr("The connection is closed.")); return; };
        let session = match live.files(self.session_id) {
            Ok(session) => session,
            Err(error) => { self.note(error); return; }
        };
        let (ctx, shared, folder) = (self.ctx.clone(), Arc::downgrade(&self.shared), remote.to_owned());
        let changed = Arc::new(move |remote: bool| {
            if let Some(shared) = shared.upgrade().filter(|_| remote) { lock(&shared).touch(&folder); }
            ctx.request_repaint();
        });
        self.note(tr!("Keeping {remote} up to date with {local}.", remote, local));
        self.sync = Some(crate::folder_sync::FolderSync::start(&self.rt, session, PathBuf::from(local), remote.to_owned(), skip, changed));
    }

    pub(super) fn sync_strip(&mut self, ui: &mut Ui, t: &Tokens) {
        use crate::{buttons::Button, icons};
        let Some(sync) = &self.sync else { return };
        let status = sync.status();
        let trouble = status.ended.is_some() || !status.errors.is_empty();
        let text = if let Some(why) = &status.ended { tr!("Uploading of changes stopped: {why}", why) }
            else if let Some(file) = &status.busy { tr!("Uploading {file}…", file) }
            else if let Some((file, why)) = status.errors.iter().next() { format!("{file}: {why}") }
            else if let Some((file, at)) = &status.last { tr!("Uploaded {file} at {}", at.format("%H:%M:%S"), file) }
            else { tr!("Waiting for changes in {}", sync.local.display()) };
        let hover = tr!("{}\n→ {}\nUploaded since the start: {}", sync.local.display(), sync.remote, status.uploaded);
        let mut stop = false;
        ui.horizontal(|ui| {
            ui.colored_label(if trouble { t.danger } else { t.accent }, "●");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if status.ended.is_some() { tr("Close") } else { tr("Stop") };
                stop = crate::automation::named(ui.add(Button::new(icons::XMARK, label)), "sync.stop").clicked();
                ui.weak(tr!("{} uploaded", status.uploaded));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(text).truncate()).on_hover_text(hover);
                });
            });
        });
        if let Some(file) = status.conflicts.first().filter(|_| status.ended.is_none()) {
            ui.horizontal_wrapped(|ui| {
                crate::automation::problem(&ui.colored_label(t.warning, tr!("{file} was changed on the server, so it was not replaced.", file)));
                if crate::automation::named(ui.add(Button::new(icons::UPLOAD, tr("Replace with mine"))), "sftp_ui.actions.sync_strip.replace_with_mine").clicked() { sync.overwrite(file); }
                if crate::automation::named(ui.add(Button::new(icons::XMARK, tr("Leave it"))), "sftp_ui.actions.sync_strip.leave_it").on_hover_text(tr("It is offered again when the file changes here")).clicked() { sync.leave(file); }
            });
        }
        if stop { self.sync = None; self.note(tr("Changes are no longer uploaded.")); }
    }

    pub(super) fn run_mirror(
        &mut self,
        direction: TransferDirection,
        local: String,
        remote: String,
        delete_extra: bool,
        dry_run: bool,
    ) {
        let slot = Arc::new(Mutex::new(None));
        let (core, ctx, shared, out) = (
            self.core.clone(),
            self.ctx.clone(),
            self.shared.clone(),
            slot.clone(),
        );
        let command = Command::SftpMirror {
            profile: self.profile_name.clone(),
            direction,
            local_path: local.clone(),
            remote_path: remote.clone(),
            delete_extra,
            dry_run,
        };
        let own = self.own_sftp().map(|sftp| (sftp, PathBuf::from(&local), remote.clone()));
        let folder = remote.clone();
        self.rt.spawn(async move {
            let answer = if let Some((sftp, local, remote)) = own {
                crate::mirror::mirror(&sftp, direction, &local, &remote, delete_extra, dry_run).await
            } else { core.execute(command).await.and_then(|reply| {
                audit::observe(
                    serde_json::from_value::<SftpMirrorInfo>(reply.data.unwrap_or_default())
                        .map_err(|e| e.to_string()),
                    "sftp",
                    "run_mirror",
                    file!(),
                    line!(),
                )
            }) };
            if !dry_run {
                let mut s = lock(&shared);
                s.touch(&folder);
                s.changed_here();
            }
            *lock(&out) = Some(answer);
            ctx.request_repaint();
        });
        self.dialog = Some(Dialog::Mirror {
            direction,
            local,
            remote,
            delete_extra,
            result: Some(slot),
        });
    }

    pub(super) fn clip_selected(&mut self, side: Side, cut: bool) {
        let mut rows = self.selected_rows(side);
        if rows.is_empty() { return; }
        // Another server takes folders too.
        if side == Side::Remote { self.clip_for_other(if cut { Vec::new() } else { rows.clone() }); }
        rows.retain(|r| cut || !r.is_dir);
        if rows.is_empty() { self.clip = None; return; }
        self.note(if cut { tr!("Cut {}.", names(&rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>())) } else { tr!("Copied {}.", names(&rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>())) });
        self.ctx.copy_text(rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>().join("\n"));
        self.clip = Some(Clip { cut, side, items: rows.into_iter().map(|r| (r.path, r.name)).collect() });
    }

    pub(super) fn paste(&mut self, side: Side) {
        if self.clip.is_none() && self.pair.across { self.pair.paste = true; return; }
        let Some(clip) = self.clip.clone() else { return; };
        if clip.side != side {
            return self.note(tr("Copy/cut across panes — drag the file instead (or use the transfer buttons)."));
        }
        let to_dir = self.folder_of(side);
        let place = |name: &str| match side {
            Side::Local => PathBuf::from(&to_dir).join(name).display().to_string(),
            Side::Remote => join_remote(&to_dir, name),
        };
        if clip.items.iter().any(|(path, name)| place(name) == *path) {
            return self.note(tr!("{} is already in this folder.", clip.items[0].1));
        }
        match side {
            Side::Remote => {
                if clip.cut { self.clip = None; }
                let mut commands: Vec<Command> = clip.items.iter().map(|(path, name)| {
                    let (profile, from_path, to_path) = (self.profile_name.clone(), path.clone(), place(name));
                    if clip.cut { Command::SftpRename { profile, from_path, to_path } } else { Command::SftpCopy { profile, from_path, to_path } }
                }).collect();
                // Also a single copy may take long, and has to be seen and stopped.
                if !clip.cut || commands.len() > 1 { self.paste_many(clip, commands); }
                else if let Some(command) = commands.pop() { self.core_remote_op(command); }
            }
            Side::Local => {
                if clip.cut { self.clip = None; }
                let items: Vec<(PathBuf, PathBuf)> = clip.items.iter().map(|(path, name)| (PathBuf::from(path), PathBuf::from(place(name)))).collect();
                // A big file takes its time, also on the same drive.
                self.elsewhere(move || {
                    let mut left = Vec::new();
                    let mut problem = None;
                    for ((from, to), item) in items.iter().zip(&clip.items) {
                        let done = if clip.cut { crate::ffi::rename_no_replace(from, to) } else { copy_no_replace(from, to) };
                        let Err(e) = done else { continue; };
                        problem.get_or_insert(if e.kind() == std::io::ErrorKind::AlreadyExists {
                            tr!("Could not paste: destination {} already exists.", to.display())
                        } else { tr!("Could not paste {}: {e}", item.1, e) });
                        left.push(item.clone());
                    }
                    (clip, left, problem)
                }, |tab, (clip, left, problem)| {
                    tab.note(problem.unwrap_or_else(|| format!("{} {}.", if clip.cut { tr("Moved") } else { tr("Copied") },
                        names(&clip.items.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>()))));
                    // What could not be moved can be pasted elsewhere, unless something else was cut meanwhile.
                    if clip.cut && !left.is_empty() && tab.clip.is_none() { tab.clip = Some(Clip { items: left, ..clip }); }
                    tab.read_local();
                });
            }
        }
    }

    /// The administrator's own connection, for work the core would do with the ordinary login.
    fn own_sftp(&self) -> Option<Arc<ssh_transport::SftpClient>> {
        self.sftp_client().filter(|_| self.is_root())
    }

    pub(super) fn show_properties(&mut self, row: Row) {
        let target: Arc<Mutex<Option<String>>> = Arc::default();
        let link = row.stat.as_ref().is_some_and(|s| s.kind == EntryKind::Symlink);
        if let Some(sftp) = self.sftp_client().filter(|_| link) {
            let (slot, path, ctx) = (target.clone(), row.path.clone(), self.ctx.clone());
            self.rt.spawn(async move {
                let text = match (sftp.read_link(&path).await, sftp.canonicalize(&path).await) {
                    (Ok(to), Ok(real)) if real != to && real != path => tr!("{to}\n(now {real})", to, real),
                    (Ok(to), Ok(_)) => to,
                    (Ok(to), Err(_)) => tr!("{to}\n(there is nothing there)", to),
                    (Err(e), _) => format!("unknown: {e}"),
                };
                *lock(&slot) = Some(text);
                ctx.request_repaint();
            });
        }
        self.dialog = Some(Dialog::Properties { row, target });
    }

    pub(super) fn connect_as_drive(&mut self, folder: String) {
        // Every program on this computer could then write as root.
        if self.is_root() { return self.note(tr("A folder opened as administrator cannot become a drive. Use an ordinary file window.")); }
        self.note(tr!("Connecting {folder} as a drive…", folder));
        self.core.connect_drive_soon(self.session_id, self.profile_name.clone(), crate::core::drives::DriveWish { folder, letter: None, read_only: false });
    }

    pub(super) fn sftp_client(&self) -> Option<Arc<ssh_transport::SftpClient>> {
        match lock(&self.shared).client.as_deref() { Some(RemoteFilesystem::Sftp(client, _)) => Some(client.clone()), _ => None }
    }

    pub(super) fn move_dialog(&mut self) {
        if let Some(r) = self.selected_row(Side::Remote) {
            self.dialog = Some(Dialog::MoveTo {
                from: r.path,
                folder: lock(&self.shared).remote_dir.clone(),
                error: None,
            });
        }
    }

    pub(super) fn open_local_path(&mut self, path: &Path) {
        if let Err(e) = audit::observe(
            self.core.open_local_path(&path.to_string_lossy()),
            "sftp",
            "open_local_path",
            file!(),
            line!(),
        ) {
            self.note(tr!("Could not open {}: {e}", path.display(), e));
        }
    }

    pub(super) fn open_local_with(&mut self) {
        let Some(r) = self.selected_row(Side::Local).filter(|r| !r.is_dir) else {
            return;
        };
        let path = PathBuf::from(&r.path);
        let (ctx, core) = (self.ctx.clone(), self.core.clone());
        self.note(tr!("Opening {} with…", r.name));
        self.rt.spawn(async move {
            if let Err(e) = crate::portal::open_with(&path, false).await {
                core.error(format!("Could not open {}: {e}", path.display()));
            }
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod local_paste_tests {
    use super::*;

    #[test]
    fn copy_does_not_replace_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let destination = dir.path().join("destination");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&destination, b"destination").unwrap();
        let error = copy_no_replace(&source, &destination).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        assert_eq!(std::fs::read(&destination).unwrap(), b"destination");
    }

    #[test]
    fn cut_does_not_replace_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let destination = dir.path().join("destination");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&destination, b"destination").unwrap();
        let error = crate::ffi::rename_no_replace(&source, &destination).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        assert_eq!(std::fs::read(&destination).unwrap(), b"destination");
    }
}

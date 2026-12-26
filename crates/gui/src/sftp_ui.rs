





















use std::collections::HashSet;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Align, Layout, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use crate::i18n::tr;
use ssh_transport::sftp::{join_remote, parent_remote};
use ssh_transport::{EntryKind, RemoteEntry, RemoteStat, SshSession};
use crate::remote_fs::RemoteFilesystem;

use crate::core::lock;
use crate::core::{Core, UiEvent};
use crate::theme::Tokens;
use crate::transfers::{Direction, IfExists, JobState, TransferQueue};
use brossh_control::api::SftpMirrorInfo;
use brossh_control::{
    Command, ControlTarget, SftpHashAlgorithm, SftpLinkLocation, TransferDirection,
};

type MirrorResult = Arc<Mutex<Option<Result<SftpMirrorInfo, String>>>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<u64>,
}


pub fn list_local(dir: &Path) -> Result<Vec<LocalEntry>, String> {
    let rd = audit::observe(
        audit::observe(
            std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display())),
            "sftp",
            "list_local",
            file!(),
            line!(),
        ),
        "sftp",
        "list_local",
        file!(),
        line!(),
    )?;
    let mut out = Vec::new();
    for ent in rd {
        let ent = audit::observe(
            audit::observe(
                ent.map_err(|e| format!("{}: {e}", dir.display())),
                "sftp",
                "list_local",
                file!(),
                line!(),
            ),
            "sftp",
            "list_local",
            file!(),
            line!(),
        )?;
        let meta = match audit::observe(ent.metadata(), "sftp", "list_local", file!(), line!()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        out.push(LocalEntry {
            name: ent.file_name().to_string_lossy().into_owned(),
            path: ent.path(),
            is_dir: meta.is_dir(),
            size: meta.len(),
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
        });
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    audit::observe(Ok(out), "sftp", "list_local", file!(), line!())
}


pub fn valid_name(name: &str) -> Result<&str, String> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." || n.contains('/') || n.contains('\0') {
        return audit::observe(
            Err(format!("'{name}' is not a valid file name")),
            "sftp",
            "valid_name",
            file!(),
            line!(),
        );
    }
    audit::observe(Ok(n), "sftp", "valid_name", file!(), line!())
}



pub fn move_destination(from: &str, folder: &str) -> Result<String, String> {
    let folder = folder.trim();
    if folder.is_empty() || folder.contains('\0') {
        return audit::observe(
            Err(format!("'{folder}' is not a valid folder")),
            "sftp",
            "move_destination",
            file!(),
            line!(),
        );
    }
    let name = from
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(from);
    let to = join_remote(
        folder,
        audit::observe(
            valid_name(name),
            "sftp",
            "move_destination",
            file!(),
            line!(),
        )?,
    );
    if to == from || parent_remote(&to) == parent_remote(from) {
        return audit::observe(
            Err(format!("{from} is already in {folder}")),
            "sftp",
            "move_destination",
            file!(),
            line!(),
        );
    }
    audit::observe(Ok(to), "sftp", "move_destination", file!(), line!())
}


pub fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}


/// "1 file" or "10 000 files".
fn plural(count: usize, one: &str) -> String {
    let number = group_digits(count as u64);
    match one {
        "file" => tr!("{number} file" | "{number} files" % count, number),
        "folder" => tr!("{number} folder" | "{number} folders" % count, number),
        _ => tr!("{number} item" | "{number} items" % count, number),
    }
}

/// "3 files", "1 folder", or both.
fn amount(files: usize, folders: usize) -> String {
    match (files, folders) {
        (files, 0) => plural(files, "file"),
        (0, folders) => plural(folders, "folder"),
        (files, folders) => tr!("{} and {}", plural(files, "file"), plural(folders, "folder")),
    }
}


pub fn type_label(name: &str, is_dir: bool) -> String {
    if is_dir {
        return tr("Folder").into();
    }
    match name.rfind('.') {
        Some(i) if i + 1 < name.len() => tr!("{} file", &name[i..]),
        _ => tr("File").into(),
    }
}

fn date_label(secs: Option<u64>) -> String {
    secs.and_then(|s| chrono::DateTime::from_timestamp(s as i64, 0))
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Browse,
    Log,
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    None,
    NewSftp,
    /// The files of the server with the rights of root.
    NewRootSftp,
    NewTerminal,
    NewRemoteDesktop,
    /// Connect the lost session again and continue in the same folders.
    Reconnect,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Size,
    Type,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Local,
    Remote,
}

impl Side {
    fn index(self) -> usize {
        match self {
            Side::Local => 0,
            Side::Remote => 1,
        }
    }
}


#[derive(Debug, Clone, Default)]
struct Row {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    modified: Option<u64>,

    stat: Option<RemoteStat>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffStatus {
    OnlyHere,
    Differs,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct DirComparison {
    only_a: HashSet<String>,
    only_b: HashSet<String>,
    differ: HashSet<String>,
}

impl DirComparison {
    fn status(&self, side: Side, name: &str) -> Option<DiffStatus> {
        let only = match side {
            Side::Local => &self.only_a,
            Side::Remote => &self.only_b,
        };
        if only.contains(name) {
            Some(DiffStatus::OnlyHere)
        } else if self.differ.contains(name) {
            Some(DiffStatus::Differs)
        } else {
            None
        }
    }

    fn summary(&self, [here, there]: [&str; 2]) -> String {
        tr!(
            "{} only {here}, {} only {there}, {} differ",
            self.only_a.len(),
            self.only_b.len(),
            self.differ.len(),
            here,
            there
        )
    }
}

fn compare_listings<K: AsRef<str> + Eq + std::hash::Hash>(
    a: &std::collections::HashMap<K, u64>,
    b: &std::collections::HashMap<K, u64>,
) -> DirComparison {
    let mut out = DirComparison::default();
    for (name, size) in a {
        match b.get(name) {
            None => {
                out.only_a.insert(name.as_ref().to_owned());
            }
            Some(other) if other != size => {
                out.differ.insert(name.as_ref().to_owned());
            }
            Some(_) => {}
        }
    }
    for name in b.keys() {
        if !a.contains_key(name) {
            out.only_b.insert(name.as_ref().to_owned());
        }
    }
    out
}

struct Pane {
    automation_key: u64,
    filter: String,
    path_input: String,
    selected: Option<String>,
    /// Every chosen name and the folder they are in, when there is more than one.
    marked: Arc<rows::Marks>,
    back: Vec<String>,
    forward: Vec<String>,
    recent: Vec<String>,
    sort: (SortKey, bool),
}

impl Pane {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            automation_key: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            filter: String::new(),
            path_input: String::new(),
            selected: None,
            marked: Default::default(),
            back: Vec::new(),
            forward: Vec::new(),
            recent: Vec::new(),
            sort: (SortKey::Name, true),
        }
    }

    fn remember(&mut self, dir: &str) {
        self.recent.retain(|d| d != dir);
        self.recent.insert(0, dir.to_string());
        self.recent.truncate(12);
    }
}

#[derive(Default)]
struct Shared {
    closed: bool,
    client: Option<Arc<RemoteFilesystem>>,
    #[cfg(feature = "smb")]
    smb_transfer: Option<Arc<crate::smb_transfer::SmbTransfer>>,
    remote_dir: String,
    remote: Arc<Vec<RemoteEntry>>,
    loading: bool,
    error: Option<String>,
    cache: cache::FolderCache,

    /// Something is different in the folder on screen.
    local_stale: bool,
    stale: bool,
    /// Changes since the server was asked for the list that is under way.
    changes: Vec<(std::time::Instant, String)>,
    look: browse::Look,
    local_look: browse::Look,

    /// Counts the listings. One that is not the last any more is not shown.
    listing: u64,
    /// The listing that opens another folder, and does not only read this one again.
    opening: Option<u64>,
    stop: Option<tokio_util::sync::CancellationToken>,
    /// Stops the listing nobody sees.
    quiet: Option<tokio_util::sync::CancellationToken>,

    answers: Vec<background::Answer>,
    /// Long work with many files, for as long as somebody does it.
    works: Vec<std::sync::Weak<background::Progress>>,

    /// How long a server far away takes for a list, and how many it was asked for.
    #[cfg(test)]
    slowness: std::time::Duration,
    #[cfg(test)]
    looks: usize,
}

enum Dialog {
    Permissions(permissions::Editor),
    CreateLink {
        side: Side,
        link_path: String,
        target_path: String,
    },
    Rename {
        side: Side,
        from: String,
        to: String,

        focus: bool,
    },
    MoveTo {
        from: String,
        folder: String,
        error: Option<String>,
    },



    Mirror {
        direction: TransferDirection,
        local: String,
        remote: String,
        delete_extra: bool,
        result: Option<MirrorResult>,
    },

    /// What a file edited in this session looked like before.
    Versions { path: String, picked: Option<PathBuf>, difference: String, error: Option<String> },

    /// Upload what changes in a local folder from now on.
    Sync { local: String, remote: String, skip: String },

    Hash {
        path: String,
        algorithm: SftpHashAlgorithm,
        result: Arc<Mutex<Option<Result<String, String>>>>,
    },



    Delete(delete::Deletion),

    /// Names of a downloaded folder that Windows cannot store.
    ChangedNames { folder: String, names: Vec<(String, String)> },

    Properties {
        row: Row,
        /// Where a link leads.
        target: Arc<Mutex<Option<String>>>,
    },
    NewFolder {
        side: Side,
        name: String,
    },
    NewFile {
        side: Side,
        name: String,
    },
}




#[derive(Clone)]
struct Clip {
    cut: bool,
    side: Side,
    /// Path and name.
    items: Vec<(String, String)>,
}




type DialogAction = Box<dyn FnOnce(&mut SftpTab)>;

pub struct SftpTab {
    pub title: String,
    pub session_id: u64,
    /// The server is marked as protected: questions name it.
    pub protected: bool,
    /// Uploads what changes in a folder of this computer.
    sync: Option<crate::folder_sync::FolderSync>,
    webdav: bool,
    protocol: &'static str,
    profile_name: String,
    core: Arc<Core>,
    rt: tokio::runtime::Handle,
    ctx: egui::Context,
    shared: Arc<Mutex<Shared>>,
    queue: Arc<TransferQueue>,
    view: View,
    local_dir: PathBuf,
    file_column_widths: [u16; 8],
    persisted_display: (String, [u16; 8]),
    /// When the local folder or a column was changed last, until that is remembered.
    display_unsaved: Option<std::time::Instant>,
    local: Arc<Vec<LocalEntry>>,
    local_error: Option<String>,
    panes: [Pane; 2],

    active: Side,
    split: f32,
    drag_rows: std::collections::HashMap<String, (Side, rows::Chosen)>,

    enqueue_paused: [bool; 2],
    if_exists: [IfExists; 2],
    auto_refresh: bool,
    show_hidden: bool,
    compare: bool,

    cache_folders: bool,
    follow: bool,
    queue_sel: Option<u64>,
    deferred_transfer_conflicts: HashSet<u64>,
    log: Vec<String>,
    /// Transfers that have ended, and whether they failed.
    seen_finished: std::collections::HashMap<u64, bool>,
    dialog: Option<Dialog>,

    clip: Option<Clip>,
    action: WindowAction,
    reconnecting: bool,
    agent: Option<AgentPlace>,
    /// Go where the agent works. The person moving elsewhere turns it off.
    follow_agent: bool,
    /// Go where the terminal of this connection goes.
    follow_terminal: bool,
    /// Where the terminal was last.
    terminal_folder: Option<String>,
    smb_discovery: Option<crate::core::UiEvent>,
    open_copies: Arc<Mutex<Vec<tempfile::TempDir>>>,
    shown: rows::Shown,
    travel: browse::Travel,
    transfers: queue::Transfers,
    /// Another server in the left panel.
    pair: pair::Pair,
    /// Holds up the work on other threads, to look at the time in between.
    #[cfg(test)]
    gate: Option<Arc<Mutex<()>>>,
}

/// Where an agent worked last in this session.
struct AgentPlace {
    folder: String,
    item: Option<String>,
    /// The folder is being opened or refreshed; the item is selected afterwards.
    arriving: bool,
}

impl Drop for SftpTab {


    fn drop(&mut self) {
        self.persist_display_preferences();
        lock(&self.shared).closed = true;
        if self.webdav { self.queue.close_network(self.session_id); }
        if let Some(client) = lock(&self.shared).client.take() {
            self.rt.spawn(async move {
                let _ = client.close().await;
            });
        }
    }
}

mod actions;
mod background;
mod batch;
mod browse;
mod cache;
mod delete;
mod view;
mod pair;
pub(crate) use pair::short;
mod permissions;
mod queue;
mod rows;
mod tail;
#[cfg(test)]
mod window_tests;
#[cfg(test)]
mod ftp_window_tests;
#[cfg(test)]
mod pair_tests;


const HASH_ACTIONS: [&str; 4] = ["hash_md5", "hash_sha1", "hash_sha256", "hash_sha512"];



#[cfg(test)]
mod tests {
    use super::*;
    use ssh_transport::testing::remote_path;
    use super::view::{mode_string, name_stem_chars};

    #[test]
    fn compare_listings_splits_only_and_differ() {
        let map = |pairs: &[(&str, u64)]| -> std::collections::HashMap<String, u64> {
            pairs.iter().map(|(n, s)| (n.to_string(), *s)).collect()
        };
        let a = map(&[("same", 10), ("bigger", 5), ("left", 1)]);
        let b = map(&[("same", 10), ("bigger", 7), ("right", 2)]);
        let cmp = compare_listings(&a, &b);
        let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        assert_eq!(cmp.only_a, set(&["left"]));
        assert_eq!(cmp.only_b, set(&["right"]));
        assert_eq!(cmp.differ, set(&["bigger"]));
        assert_eq!(cmp.status(Side::Local, "left"), Some(DiffStatus::OnlyHere));
        assert_eq!(cmp.status(Side::Remote, "bigger"), Some(DiffStatus::Differs));
        assert_eq!(cmp.status(Side::Remote, "same"), None);
        assert_eq!(cmp.summary(["local", "remote"]), "1 only local, 1 only remote, 1 differ");
        assert_eq!(compare_listings(&a, &a), DirComparison::default());
    }

    #[test]
    fn sftp_log_keeps_long_lines_selectable_and_reachable() {
        use egui_kittest::kittest::Queryable;

        let mut c = connected(|_| {});
        let line = format!(
            "-rw-r--r-- 1 operator operator {} {} {} {}",
            "1234567890".repeat(24),
            "Oct",
            "18",
            "/srv/".to_owned() + &"nested/".repeat(24) + "payload.dat"
        );
        {
            let tab = sftp_tab(&mut c.harness);
            tab.log.push(line.clone());
            tab.view = View::Log;
        }
        c.harness.run();

        assert!(
            c.harness.query_by_label(&line).is_some(),
            "the full log line remains available as selectable text"
        );
    }

    #[test]
    fn two_pane_layout_remembers_its_splitter() {
        let mut c = connected(|_| {});
        sftp_tab(&mut c.harness).set_split(0.63);
        c.harness.run();
        c.harness.run();
        assert_eq!(sftp_tab(&mut c.harness).split, 0.63);
    }

    #[test]
    fn a_window_an_agent_touched_shows_a_bullet_until_the_human_does() {
        let mut c = connected(|_| {});
        let plain = c.harness.state().title();
        assert!(!plain.starts_with('•'), "{plain}");
        c.harness.state_mut().agent_mark = Some("mcp:claude-code".into());
        c.harness.run();
        assert_eq!(c.harness.state().title(), format!("• {plain}"));

        for _ in 0..3 {
            c.harness.step();
        }
        assert!(c.harness.state().agent_mark.is_some());
        c.harness.key_press(egui::Key::A);
        c.harness.run();
        assert!(c.harness.state().agent_mark.is_none());
        assert_eq!(c.harness.state().title(), plain);
    }

    #[test]
    fn drag_remote_to_local_enqueues_a_download() {
        let mut c = connected(|p| {
            std::fs::write(p.join("drag.txt"), b"drag content").unwrap();
        });
        let tab = sftp_tab(&mut c.harness);
        tab.enqueue_paused[1] = true;
        let row = tab
            .rows(Side::Remote)
            .into_iter()
            .find(|r| r.name == "drag.txt")
            .unwrap();
        let id = tab.begin_drag(Side::Remote, vec![row.clone()]);
        tab.drop_drag(&id, Side::Local, None);
        let jobs = tab.queue.jobs();
        let job = jobs.last().unwrap();
        assert_eq!(job.direction, Direction::Download);
        assert_eq!(job.remote, row.path);
        assert_eq!(job.local, tab.local_dir.join("drag.txt"));
        assert_eq!(job.if_exists, tab.if_exists[1]);
    }

    #[test]
    fn drop_on_a_folder_row_targets_that_folder() {
        let mut c = connected(|p| {
            std::fs::write(p.join("drag.txt"), b"drag content").unwrap();
        });
        let tab = sftp_tab(&mut c.harness);
        tab.enqueue_paused[1] = true;
        let row = tab
            .rows(Side::Remote)
            .into_iter()
            .find(|r| r.name == "drag.txt")
            .unwrap();
        let folder = tab.local_dir.join("subfolder");
        let id = tab.begin_drag(Side::Remote, vec![row]);
        tab.drop_drag(&id, Side::Local, Some(folder.display().to_string()));
        assert_eq!(
            tab.queue.jobs().last().unwrap().local,
            folder.join("drag.txt")
        );
        let mut folder_row = tab
            .rows(Side::Remote)
            .into_iter()
            .find(|r| r.name == "drag.txt")
            .unwrap();
        folder_row.is_dir = true;
        let id = tab.begin_drag(Side::Remote, vec![folder_row.clone()]);
        tab.drop_drag(&id, Side::Local, Some(folder.display().to_string()));
        let job = tab.queue.jobs().pop().unwrap();
        assert!(job.folder.is_some() && tab.dialog.is_none(), "a folder is one transfer");
        assert_eq!((job.local, job.remote), (folder.join("drag.txt"), folder_row.path.clone()));
        folder_row.name = "..\\outside".into();
        let id = tab.begin_drag(Side::Remote, vec![folder_row]);
        tab.drop_drag(&id, Side::Local, None);
        let job = tab.queue.jobs().pop().unwrap();
        assert_eq!(job.local, tab.local_dir.join(".._outside"), "a name from the server cannot lead out of the folder");
    }

    #[test]
    fn a_copied_folder_tells_its_size_the_free_space_and_changed_names() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|home| {
            std::fs::create_dir(home.join("site")).unwrap();
            std::fs::write(home.join("site/one"), vec![1; 2048]).unwrap();
            std::fs::write(home.join("site/two"), vec![1; 1024]).unwrap();
        });
        let (local, remote) = { let tab = sftp_tab(&mut c.harness); (tab.local_dir.clone(), tab.rows(Side::Remote).into_iter().find(|r| r.name == "site").unwrap()) };
        let id = { let tab = sftp_tab(&mut c.harness); tab.begin_drag(Side::Remote, vec![remote]) };
        sftp_tab(&mut c.harness).drop_drag(&id, Side::Local, None);
        wait_for(&mut c.harness, "the folder", &|tab| tab.queue.jobs().iter().all(|j| j.state.finished()));
        assert!(local.join("site/one").exists());
        let tab = sftp_tab(&mut c.harness);
        tab.queue_sel = Some(tab.queue.jobs()[0].id);
        c.harness.run_steps(3);
        c.harness.get_by_label_contains("site/: 2 files, 3");
        c.harness.get_by_label_contains("free on this computer");
        assert!(c.harness.query_by_label_contains("changed for Windows").is_none());

        sftp_tab(&mut c.harness).dialog = Some(super::Dialog::ChangedNames { folder: "site".into(), names: vec![("api:01.log".into(), "api_01.log".into())] });
        c.harness.run_steps(3);
        c.harness.get_by_label("api:01.log  →  api_01.log");
        c.harness.get_by_label("Copy the list").click();
        c.harness.step();
        let copied = c.harness.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "site/api:01.log\tsite/api_01.log"));
        assert!(copied);
    }

    #[test]
    fn files_and_folders_dropped_on_the_window_are_uploaded() {
        #[derive(Debug)]
        struct Dropped(std::path::PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &std::path::Path { &self.0 }
            fn bytes(&self) -> Result<Vec<u8>, String> { std::fs::read(&self.0).map_err(|e| e.to_string()) }
        }
        let mut c = connected(|_| {});
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(outside.path().join("pictures/2026")).unwrap();
        std::fs::write(outside.path().join("pictures/2026/one.jpg"), b"one").unwrap();
        std::fs::write(outside.path().join("letter.txt"), b"dear").unwrap();
        for name in ["pictures", "letter.txt"] {
            c.harness.input_mut().dropped_files.push(Arc::new(Dropped(outside.path().join(name))));
        }
        let queue = sftp_tab(&mut c.harness).queue.clone();
        wait_for(&mut c.harness, "both uploads", &|_| queue.jobs().len() == 2 && queue.jobs().iter().all(|j| j.state == JobState::Done));
        assert_eq!(std::fs::read(c.root.join("pictures/2026/one.jpg")).unwrap(), b"one");
        assert_eq!(std::fs::read(c.root.join("letter.txt")).unwrap(), b"dear");
        wait_for(&mut c.harness, "the new folder in the list", &|tab| lock(&tab.shared).remote.iter().any(|e| e.name == "pictures"));
    }

    #[test]
    fn drag_payload_survives_a_listing_refresh() {
        let mut c = connected(|p| {
            std::fs::write(p.join("drag.txt"), b"drag content").unwrap();
        });
        let tab = sftp_tab(&mut c.harness);
        tab.enqueue_paused[1] = true;
        let row = tab
            .rows(Side::Remote)
            .into_iter()
            .find(|r| r.name == "drag.txt")
            .unwrap();
        let id = tab.begin_drag(Side::Remote, vec![row.clone()]);

        {
            let mut s = lock(&tab.shared);
            Arc::make_mut(&mut s.remote).clear();
            s.remote_dir = "/different".into();
        }
        tab.drop_drag(&id, Side::Local, None);
        assert_eq!(tab.queue.jobs().last().unwrap().remote, row.path);
        assert!(tab.drag_rows.is_empty());
    }




    #[test]
    fn a_slow_listing_can_be_stopped_and_the_session_stays_usable() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut c = connected(|p| {
            std::fs::create_dir(p.join("slow")).unwrap();
            std::fs::write(p.join("here.txt"), b"x").unwrap();
        });
        let before = lock(&sftp_tab(&mut c.harness).shared).remote_dir.clone();
        let slow = format!("{before}/slow");
        let live_stops = |h: &egui_kittest::Harness<'static, Window>| {
            h.query_all_by_label("Stop listing")
                .filter(|n| !n.accesskit_node().is_disabled())
                .count()
        };
        assert_eq!(live_stops(&c.harness), 0, "nothing to stop yet");
        sftp_tab(&mut c.harness).remote_op(Some(slow), |_| async {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            Ok(())
        });
        c.harness.run_steps(2);
        assert_eq!(
            live_stops(&c.harness),
            1,
            "the remote pane's stop is live while listing"
        );
        click_button(&mut c.harness, "Stop listing");
        c.harness.run_steps(2);
        {
            let s = lock(&sftp_tab(&mut c.harness).shared);
            assert!(!s.loading, "listing still running after Stop");
            assert_eq!(s.remote_dir, before);
            assert!(
                s.error
                    .as_deref()
                    .is_some_and(|e| e.starts_with("Listing stopped.")),
                "{:?}",
                s.error
            );
        }

        std::thread::sleep(std::time::Duration::from_millis(2000));
        c.harness.run_steps(2);
        assert_eq!(lock(&sftp_tab(&mut c.harness).shared).remote_dir, before);
        sftp_tab(&mut c.harness).refresh(Side::Remote);
        wait_for(&mut c.harness, "a listing after Stop", &|t| {
            let s = lock(&t.shared);
            !s.loading && s.remote.iter().any(|e| e.name == "here.txt")
        });
    }

    #[test]
    fn local_listing_sorts_directories_first() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("b.txt"), b"12345").expect("write");
        std::fs::write(dir.path().join("a.txt"), b"").expect("write");
        std::fs::create_dir(dir.path().join("zdir")).expect("mkdir");
        let v = list_local(dir.path()).expect("list");
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["zdir", "a.txt", "b.txt"]);
        assert_eq!(v[2].size, 5);
        assert!(list_local(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn names_must_be_single_components() {
        assert_eq!(valid_name(" notes.txt "), Ok("notes.txt"));
        for bad in ["", " ", ".", "..", "a/b", "x\0"] {
            assert!(valid_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn move_keeps_the_name_and_refuses_the_same_folder() {
        assert_eq!(
            move_destination("/home/u/a.txt", " /srv/drop/ "),
            Ok("/srv/drop/a.txt".into())
        );
        assert_eq!(
            move_destination("/home/u/dir", "/srv/"),
            Ok("/srv/dir".into())
        );
        for bad in ["", "  ", "/home/u", "/home/u/", "x\0"] {
            assert!(move_destination("/home/u/a.txt", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn columns_format_like_the_reference() {
        assert_eq!(group_digits(80_781), "80 781");
        assert_eq!(group_digits(293_775), "293 775");
        assert_eq!(group_digits(21), "21");
        assert_eq!(group_digits(1_234_567), "1 234 567");
        assert_eq!(type_label("3.png", false), ".png file");
        assert_eq!(type_label(".bashrc", false), ".bashrc file");
        assert_eq!(type_label("README", false), "File");
        assert_eq!(type_label("dir", true), "Folder");
    }




    #[test]
    fn remote_file_actions_go_through_core_and_relist() {
        remote_file_actions_body();
    }







    #[test]
    fn sftp_file_action_test_is_order_independent() {
        remote_file_actions_body();
        let mut c = connected(|p| {
            std::fs::write(p.join("drag.txt"), b"drag content").unwrap();
        });
        let tab = sftp_tab(&mut c.harness);
        tab.enqueue_paused[1] = true;
        let row = tab
            .rows(Side::Remote)
            .into_iter()
            .find(|r| r.name == "drag.txt")
            .unwrap();
        let id = tab.begin_drag(Side::Remote, vec![row]);
        tab.drop_drag(&id, Side::Local, None);
        assert_eq!(tab.queue.jobs().len(), 1);
        drop(c);
        remote_file_actions_body();
    }

    fn remote_file_actions_body() {
        use egui_kittest::{kittest::Queryable, Harness};
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let dir = tempfile::tempdir().expect("tempdir");
        let core = Core::new(
            crate::paths::Paths::under(&dir.path().join("cfg")),
            rt.handle().clone(),
            std::sync::mpsc::channel().0,
        )
        .expect("core");
        core.unlock(b"correct horse").expect("vault");
        let port = rt.block_on(ssh_transport::testing::spawn_server());
        core.save_profile(
            vault_core::Profile {
                certificate: None,
                name: "files".into(),
                host: "127.0.0.1".into(),
                port,
                user: "u".into(),
                auth_method: vault_core::AuthMethod::Password,
                secret_id: None,
                forwarding: vec![],
                terminal: Default::default(),
            },
            Some(ssh_transport::testing::PASSWORD),
            None,
        )
        .expect("profile");
        let live = rt.block_on(core.login("files", None)).expect("login");
        let root = dir.path().join("remote");
        std::fs::create_dir_all(root.join("drop")).expect("folders");
        std::fs::write(root.join("a.txt"), b"moved").expect("file");
        let mut sftp = SftpTab::open(
            core.clone(),
            rt.handle(),
            egui::Context::default(),
            live.session.clone(),
            live.id,
            "files".into(),
            remote_path(&root),
            core.transfers().clone(),
            Box::new(|_| {}),
        );


        sftp.go_local(dir.path().to_path_buf(), false);
        let window = crate::session_windows::SessionWindow::new(
            live.id,
            "u@127.0.0.1".into(),
            crate::session_windows::SessionView::Sftp(Box::new(sftp)),
        );
        let mut harness = Harness::builder()
            .with_size([1100.0, 680.0])
            .build_ui_state(
                |ui, window: &mut crate::session_windows::SessionWindow| {
                    crate::theme::install_fonts(ui.ctx());
                    let _ = window.show(ui.ctx(), &egui::FontId::monospace(14.0));
                },
                window,
            );
        type H<'a> = Harness<'a, crate::session_windows::SessionWindow>;
        fn tab<'h>(h: &'h mut H<'_>) -> &'h mut SftpTab {
            match &mut h.state_mut().view {
                crate::session_windows::SessionView::Sftp(tab) => tab,
                crate::session_windows::SessionView::Terminal(_) => panic!("SFTP window expected"),
                crate::session_windows::SessionView::Rdp(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Vnc(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Discovery(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::System(_) => panic!("SFTP window expected"),
            }
        }
        fn wait(h: &mut H<'_>, what: &str, done: &dyn Fn(&mut SftpTab) -> bool) {
            for _ in 0..100 {
                h.run_steps(1);
                if done(tab(h)) {



                    h.run_steps(2);
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            panic!("timed out waiting for {what}");
        }
        fn listed(t: &mut SftpTab, n: &str) -> bool {
            let s = lock(&t.shared);
            !s.loading && s.remote.iter().any(|e| e.name == n)
        }
        wait(&mut harness, "the remote listing", &|t| listed(t, "a.txt"));

        tab(&mut harness).panes[1].selected = Some("a.txt".into());
        tab(&mut harness).move_dialog();
        harness.run_steps(2);
        harness.get_by_label("Destination folder");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Move")
            .click();
        harness.run_steps(2);
        harness.get_by_label_contains("is already in");
        if let Some(Dialog::MoveTo { folder, .. }) = &mut tab(&mut harness).dialog {
            *folder = remote_path(&root.join("drop"));
        }
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Move")
            .click();
        wait(&mut harness, "the moved file to leave the listing", &|t| {
            let s = lock(&t.shared);
            !s.loading && !s.remote.iter().any(|e| e.name == "a.txt")
        });
        assert!(tab(&mut harness).dialog.is_none(), "Move closes the dialog");
        assert_eq!(
            std::fs::read(root.join("drop/a.txt")).expect("moved by Core"),
            b"moved"
        );

        let link = remote_path(&root.join("drop-link"));
        let target = remote_path(&root.join("drop"));
        tab(&mut harness).submit_create_link(Side::Remote, link, target);
        wait(&mut harness, "the new link in the listing", &|t| {
            listed(t, "drop-link")
        });
        assert_eq!(
            std::fs::read_link(root.join("drop-link")).expect("remote link"),
            root.join("drop")
        );


        std::fs::write(root.join("abc.txt"), b"abc").expect("hash input");
        tab(&mut harness).refresh(Side::Remote);
        wait(&mut harness, "abc.txt in the listing", &|t| {
            listed(t, "abc.txt")
        });
        harness.get_by_label("abc.txt").click_secondary();
        harness.run_steps(2);
        harness.get_by_label("Tools").hover();
        harness.run_steps(2);
        harness.get_by_label("Calculate hashes").hover();
        harness.run_steps(2);
        harness.get_by_label("SHA-256").click();
        wait(
            &mut harness,
            "the digest",
            &|t| matches!(&t.dialog, Some(Dialog::Hash { result, .. }) if lock(result).is_some()),
        );
        harness.run_steps(2);
        harness.get_by_label_contains("SHA-256 of ");
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(
            harness.query_all_by_value(sha256).count() >= 1,
            "digest shown"
        );
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Close")
            .click();
        harness.run_steps(2);
        assert!(
            tab(&mut harness).dialog.is_none(),
            "Close dismisses the digest"
        );


        harness.get_by_label("abc.txt").click_secondary();
        harness.run_steps(2);
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Edit")
            .click();
        let abc = remote_path(&root.join("abc.txt"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let copy = loop {
            harness.run_steps(1);
            let found = lock(&live.working_copies)
                .iter()
                .find(|c| c.remote_path == abc && c.edit)
                .map(|c| c.local_path.clone());
            if let Some(copy) = found {
                break copy;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Edit made a working copy"
            );
            std::thread::sleep(std::time::Duration::from_millis(30));
        };
        std::fs::write(&copy, b"edited in the GUI").expect("save the copy");
        // Windows refuses to read the file while the server is writing it.
        while std::fs::read(root.join("abc.txt")).unwrap_or_default() != b"edited in the GUI" {
            assert!(
                std::time::Instant::now() < deadline,
                "the save was uploaded"
            );
            std::thread::sleep(std::time::Duration::from_millis(30));
        }



        let in_dir = |t: &mut SftpTab, dir: &Path, n: &str| {
            lock(&t.shared).remote_dir == remote_path(&dir) && listed(t, n)
        };


        let menu_paste = |h: &mut H<'_>| {
            h.event(egui::Event::Paste("/clipboard/text".into()));
            h.run_steps(1);
        };
        harness.get_by_label("abc.txt").click_secondary();
        harness.run_steps(2);
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Copy")
            .click();
        harness.run_steps(2);
        let drop = root.join("drop");
        tab(&mut harness).go_remote(remote_path(&drop), true);
        wait(&mut harness, "drop/", &|t| in_dir(t, &drop, "a.txt"));
        menu_paste(&mut harness);
        wait(&mut harness, "the pasted copy", &|t| {
            in_dir(t, &drop, "abc.txt")
        });
        assert_eq!(
            std::fs::read(drop.join("abc.txt")).expect("copy"),
            b"edited in the GUI"
        );
        assert!(root.join("abc.txt").exists(), "Copy leaves the original");

        harness.get_by_label("a.txt").click_secondary();
        harness.run_steps(2);
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Cut")
            .click();
        harness.run_steps(2);
        tab(&mut harness).go_remote(remote_path(&root), true);
        wait(&mut harness, "the root folder", &|t| {
            in_dir(t, &root, "abc.txt")
        });
        menu_paste(&mut harness);
        wait(&mut harness, "the moved file", &|t| {
            in_dir(t, &root, "a.txt")
        });
        assert!(!drop.join("a.txt").exists(), "Cut, Paste moves");
        assert!(tab(&mut harness).clip.is_none(), "a pasted cut is used up");




        tab(&mut harness).go_remote(remote_path(&drop), true);
        wait(&mut harness, "drop/ again", &|t| {
            in_dir(t, &drop, "abc.txt")
        });
        tab(&mut harness).go_remote(remote_path(&root), true);
        std::fs::write(root.join("fresh.txt"), b"").expect("change behind the window");
        harness.run_steps(2);
        assert!(
            in_dir(tab(&mut harness), &root, "a.txt") && !listed(tab(&mut harness), "fresh.txt"),
            "the root listing came from the cache"
        );
        lock(&tab(&mut harness).shared).cache.clear();
        tab(&mut harness).go_remote(remote_path(&drop), true);
        wait(&mut harness, "drop/ after clearing", &|t| {
            in_dir(t, &drop, "abc.txt")
        });
        tab(&mut harness).go_remote(remote_path(&root), true);
        wait(&mut harness, "root re-listed", &|t| {
            in_dir(t, &root, "fresh.txt")
        });
        tab(&mut harness).set_cache_folders(false);
        assert!(lock(&tab(&mut harness).shared).cache.is_empty());
        std::fs::remove_file(root.join("fresh.txt")).expect("cleanup");
        tab(&mut harness).go_remote(remote_path(&drop), true);
        wait(&mut harness, "drop/ uncached", &|t| {
            in_dir(t, &drop, "abc.txt")
        });
        tab(&mut harness).go_remote(remote_path(&root), true);
        wait(&mut harness, "root listed fresh", &|t| {
            in_dir(t, &root, "a.txt") && !listed(t, "fresh.txt")
        });
        assert!(
            lock(&tab(&mut harness).shared).cache.is_empty(),
            "nothing cached when off"
        );



        let localside = dir.path().join("localside");
        std::fs::create_dir(&localside).expect("local side");
        tab(&mut harness).go_local(localside.clone(), true);
        harness.get_by_label("drop").click_secondary();
        harness.run_steps(2);
        harness.get_by_label("Tools").hover();
        harness.run_steps(2);
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Mirror to local...")
            .click();
        harness.run_steps(2);
        harness.get_by_label("Source folder:");
        fn mirrored(t: &mut SftpTab) -> bool {
            matches!(&t.dialog, Some(Dialog::Mirror { result: Some(r), .. }) if lock(r).is_some())
        }
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Preview")
            .click();
        wait(&mut harness, "the preview", &mirrored);
        harness.run_steps(2);
        harness.get_by_label_contains("Would copy 1 file(s)");
        assert!(!localside.join("drop").exists(), "Preview changes nothing");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Mirror")
            .click();
        wait(&mut harness, "the mirror", &mirrored);
        harness.run_steps(2);
        harness.get_by_label_contains("Copied 1 file(s)");
        assert_eq!(
            std::fs::read(localside.join("drop/abc.txt")).expect("mirrored down"),
            b"edited in the GUI"
        );
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Close")
            .click();
        harness.run_steps(2);
        assert!(tab(&mut harness).dialog.is_none());
        assert!(
            tab(&mut harness).local.iter().any(|e| e.name == "drop"),
            "the local pane re-listed after the mirror"
        );
    }

    #[test]
    fn the_window_goes_where_the_terminal_goes_until_one_looks_around() {
        let mut c = connected(|root| { std::fs::create_dir(root.join("one")).unwrap(); std::fs::create_dir(root.join("two")).unwrap(); });
        let (id, core) = { let tab = sftp_tab(&mut c.harness); (tab.session_id, tab.core.clone()) };
        let folder: Arc<Mutex<Option<String>>> = Arc::default();
        core.register_terminal(crate::terminal::TerminalHandle {
            id: "term-1".into(), session_id: id, profile: "x".into(), title: Arc::default(), size: Arc::new(Mutex::new((80, 24))),
            closed: Arc::default(), input: tokio::sync::mpsc::unbounded_channel().0, agent: Default::default(), screen: Arc::default(),
            recorder: Arc::default(), folder: folder.clone(),
        });
        let at = |name: &str| remote_path(&c.root.join(name));
        *lock(&folder) = Some(at("one"));
        sftp_tab(&mut c.harness).follow_terminal = true;
        fn shows(h: &mut egui_kittest::Harness<'static, Window>, folder: &str) {
            for _ in 0..200 {
                h.step();
                let tab = sftp_tab(h);
                let s = lock(&tab.shared);
                if !s.loading && s.remote_dir == folder { return; }
                drop(s);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("{folder} is not shown");
        }
        shows(&mut c.harness, &at("one"));
        let elsewhere = remote_path(&c.root);
        sftp_tab(&mut c.harness).go_remote(elsewhere.clone(), true);
        shows(&mut c.harness, &elsewhere);
        c.harness.run_steps(3);
        assert_eq!(lock(&sftp_tab(&mut c.harness).shared).remote_dir, elsewhere);
        *lock(&folder) = Some(at("two"));
        shows(&mut c.harness, &at("two"));
    }

    /// Takes a drive letter of this computer for a moment and starts the WebClient service.
    #[cfg(windows)]
    #[test]
    #[ignore = "connects a real Windows drive"]
    fn a_folder_becomes_a_drive_and_goes_with_the_connection() {
        let mut c = connected(|root| std::fs::write(root.join("a.txt"), b"over the drive").unwrap());
        let (id, core) = { let tab = sftp_tab(&mut c.harness); (tab.session_id, tab.core.clone()) };
        let wish = crate::core::drives::DriveWish { folder: remote_path(&c.root), letter: None, read_only: false };
        let letter = c._rt.block_on(core.connect_drive(id, wish)).unwrap();
        assert_eq!(std::fs::read(format!("{letter}:\\a.txt")).unwrap(), b"over the drive");
        std::fs::write(format!("{letter}:\\b.txt"), b"back").unwrap();
        assert_eq!(std::fs::read(c.root.join("b.txt")).unwrap(), b"back");
        c.harness.run_steps(2);
        assert_eq!(core.drives()[0].letter, letter);
        c._rt.block_on(core.close_session(id)).unwrap();
        assert!(!Path::new(&format!("{letter}:\\")).exists(), "the drive went with the connection");
    }

    #[test]
    fn the_end_of_a_file_starts_with_a_whole_line() {
        use super::{background::Progress, tail::{copy_end, target}};
        let text: String = (0..40_000).map(|n| format!("line {n:06}\n")).collect();
        // Each line is longer than the first answer of the server.
        let long: String = (0..8).map(|n| format!("line {n}{}\n", "-".repeat(90_000))).collect();
        let mut c = connected(|root| {
            std::fs::write(root.join("app.log"), &text).unwrap();
            std::fs::write(root.join("long.log"), &long).unwrap();
            std::fs::write(root.join("one.bin"), vec![b'x'; 1000]).unwrap();
        });
        let sftp = sftp_tab(&mut c.harness).sftp_client().unwrap();
        let there = |name: &str| remote_path(&c.root.join(name));
        c._rt.block_on(async {
            let (local, progress) = (tempfile::tempdir().unwrap(), Progress::new("", 0));
            let names = |name: &'static str| { let folder = local.path().to_owned(); (1..).map(move |number| target(&folder, name, "1 MB", number)) };
            // In the middle of a line, exactly at the start of one, and everything.
            for (name, text, bytes, lines) in [("app.log", &text, 300_005, 25_000), ("app.log", &text, 12 * 100, 100), ("app.log", &text, 12 * 40_000, 40_000), ("long.log", &long, 250_000, 2)] {
                let path = copy_end(&sftp, &there(name), bytes, names(name), &progress).await.unwrap();
                let got = std::fs::read_to_string(&path).unwrap();
                assert_eq!(got.lines().count(), lines);
                assert!(got.starts_with("line ") && text.ends_with(&got));
                std::fs::remove_file(&path).unwrap();
            }
            copy_end(&sftp, &there("nothing"), 100, names("app.log"), &progress).await.expect_err("there is no such file");
            // Twice at the same time: each has a file of its own.
            let log = there("app.log");
            let (one, two) = futures::join!(copy_end(&sftp, &log, 1200, names("app.log"), &progress), copy_end(&sftp, &log, 1200, names("app.log"), &progress));
            let mut both = [one.unwrap(), two.unwrap()];
            both.sort();
            assert_eq!(both.each_ref().map(|path| path.file_name().unwrap().to_str().unwrap()), ["app (last 1 MB).log", "app (last 1 MB, 2).log"]);
            for path in both { assert!(text.ends_with(&std::fs::read_to_string(path).unwrap())); }
            let path = copy_end(&sftp, &there("one.bin"), 100, names("one.bin"), &progress).await.unwrap();
            assert_eq!(std::fs::metadata(path).unwrap().len(), 100, "a file without lines");
        });
    }

    #[test]
    fn mode_reads_like_ls() {
        assert_eq!(mode_string(0o755), "rwxr-xr-x");
        assert_eq!(mode_string(0o640), "rw-r-----");
        assert_eq!(mode_string(0o4755), "rwsr-xr-x");
        assert_eq!(mode_string(0o1777), "rwxrwxrwt");
        assert_eq!(mode_string(0o2644), "rw-r-Sr--");
        assert_eq!(name_stem_chars("report.tar.gz"), 10);
        assert_eq!(name_stem_chars(".bashrc"), 7);
        assert_eq!(name_stem_chars("README"), 6);
        assert_eq!(name_stem_chars("пример.txt"), 6);
    }

    pub(super) type Window = crate::session_windows::SessionWindow;



    pub(super) struct Connected {
        pub harness: egui_kittest::Harness<'static, Window>,
        pub root: PathBuf,
        pub _rt: tokio::runtime::Runtime,
        pub _dir: ssh_transport::testing::Folder,
    }

    /// The local file behind a path of the test server.
    fn local_of(remote: &str) -> PathBuf {
        PathBuf::from(if cfg!(windows) { remote.trim_start_matches('/').replace('/', "\\") } else { remote.into() })
    }

    pub(super) fn connected(prepare: impl FnOnce(&Path)) -> Connected { connected_to(None, None, prepare) }

    /// `name` is what the server calls itself, and so many bytes a second get through.
    pub(super) fn connected_to(name: Option<&'static str>, rate: Option<f64>, prepare: impl FnOnce(&Path)) -> Connected {
        use ssh_transport::testing;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let dir = testing::Folder::new();
        let core = Core::new(
            crate::paths::Paths::under(&dir.path().join("cfg")),
            rt.handle().clone(),
            std::sync::mpsc::channel().0,
        )
        .expect("core");
        core.unlock(b"correct horse").expect("vault");
        let port = rt.block_on(testing::spawn_server_as(name));
        let port = if rate.is_some() { testing::relay(port, testing::Line { rate, ..testing::Line::of(0) }).port } else { port };
        core.save_profile(
            vault_core::Profile {
                certificate: None,
                name: "props".into(),
                host: "127.0.0.1".into(),
                port,
                user: "u".into(),
                auth_method: vault_core::AuthMethod::Password,
                secret_id: None,
                forwarding: vec![],
                terminal: Default::default(),
            },
            Some(ssh_transport::testing::PASSWORD),
            None,
        )
        .expect("profile");
        let live = rt.block_on(core.login("props", None)).expect("login");
        let root = dir.path().join("remote");
        std::fs::create_dir_all(&root).expect("remote root");
        prepare(&root);
        let mut sftp = SftpTab::open(
            core.clone(),
            rt.handle(),
            egui::Context::default(),
            live.session.clone(),
            live.id,
            "props".into(),
            remote_path(&root),
            core.transfers().clone(),
            Box::new(|_| {}),
        );
        sftp.go_local(dir.path().to_path_buf(), false);
        let window = Window::new(
            live.id,
            "u@127.0.0.1".into(),
            crate::session_windows::SessionView::Sftp(Box::new(sftp)),
        );
        let harness = egui_kittest::Harness::builder()
            .with_size([1100.0, 680.0])
            .build_ui_state(
                |ui, window: &mut Window| {
                    crate::theme::install_fonts(ui.ctx());
                    let _ = window.show(ui.ctx(), &egui::FontId::monospace(14.0));
                },
                window,
            );
        let mut c = Connected {
            harness,
            root,
            _dir: dir,
            _rt: rt,
        };
        wait_for(&mut c.harness, "the first listing", &|t| {
            let s = lock(&t.shared);
            s.client.is_some() && !s.loading
        });
        c
    }

    #[test]
    fn changes_in_a_project_folder_are_uploaded_from_the_window() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|_| {});
        let project = c.root.parent().unwrap().join("project");
        std::fs::create_dir(&project).unwrap();
        let remote = remote_path(&c.root);
        let ask = |h: &mut egui_kittest::Harness<'static, Window>, local: &Path| {
            sftp_tab(h).dialog = Some(Dialog::Sync { local: local.display().to_string(), remote: remote.clone(), skip: String::new() });
            h.run_steps(4);
        };
        ask(&mut c.harness, &platform::dirs::home().unwrap());
        click_button(&mut c.harness, "Start");
        assert!(sftp_tab(&mut c.harness).sync.is_none(), "the home folder is not uploaded");
        ask(&mut c.harness, &project);
        click_button(&mut c.harness, "Start");
        wait_for(&mut c.harness, "the first look at the folder", &|t| t.sync.is_some());
        std::thread::sleep(std::time::Duration::from_millis(2500));
        // A colleague works on the server after the start.
        std::fs::write(c.root.join("theirs.txt"), "theirs").unwrap();
        std::fs::write(project.join("index.html"), "new").unwrap();
        std::fs::write(project.join("theirs.txt"), "mine").unwrap();
        wait_for(&mut c.harness, "the upload", &|t| t.sync.as_ref().is_some_and(|s| { let s = s.status(); s.uploaded == 1 && !s.conflicts.is_empty() }));
        c.harness.get_by_label("1 uploaded");
        c.harness.get_by_label("theirs.txt was changed on the server, so it was not replaced.");
        assert_eq!(std::fs::read_to_string(c.root.join("theirs.txt")).unwrap(), "theirs");
        assert_eq!(std::fs::read_to_string(c.root.join("index.html")).unwrap(), "new");
        click_button(&mut c.harness, "Replace with mine");
        wait_for(&mut c.harness, "the replaced file", &|t| t.sync.as_ref().is_some_and(|s| s.status().uploaded == 2));
        assert_eq!(std::fs::read_to_string(c.root.join("theirs.txt")).unwrap(), "mine");
        click_button(&mut c.harness, "Stop");
        assert!(sftp_tab(&mut c.harness).sync.is_none());
    }

    #[test]
    fn an_earlier_version_is_compared_and_restored_from_the_window() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|root| std::fs::write(root.join("app.conf"), "port = 80\n").unwrap());
        let file = c.root.join("app.conf");
        let path = remote_path(&file);
        let copies = c.root.parent().unwrap().join("copies");
        let live = { let tab = sftp_tab(&mut c.harness); tab.core.session(tab.session_id).unwrap() };
        let copy = c._rt.block_on(crate::remote_edit::open(&live.session, &copies, 1, &path, "identity", true, Arc::new(|_| {}))).unwrap();
        let local = copy.local_path.clone();
        lock(&live.working_copies).push(copy);
        std::fs::write(&local, "port = 8080\n").unwrap();
        let place = path.clone();
        wait_for(&mut c.harness, "the second version", &move |t| t.file_versions(&place).len() == 2);
        c.harness.run_steps(3);
        right_click(&mut c.harness, "app.conf");
        c.harness.get_by_label("Earlier versions...").click();
        c.harness.run_steps(4);
        c.harness.get_by_label_contains("as it was when opened").click();
        c.harness.run_steps(4);
        c.harness.get_by_label("What was changed since this version:");
        click_button(&mut c.harness, "Restore this version");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::fs::read_to_string(&file).unwrap_or_default() != "port = 80\n" {
            assert!(std::time::Instant::now() < end, "not restored");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn webdav_window_browses_without_an_ssh_session() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for index in 0..3 {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let header_end = loop {
                    let mut bytes = [0; 4096];
                    let n = socket.read(&mut bytes).unwrap();
                    assert_ne!(n, 0);
                    request.extend_from_slice(&bytes[..n]);
                    if let Some(i) = request.windows(4).position(|w| w == b"\r\n\r\n") { break i + 4; }
                };
                let headers = String::from_utf8_lossy(&request[..header_end]).to_lowercase();
                assert!(headers.starts_with("propfind "));
                let length = headers.lines().find_map(|line| line.strip_prefix("content-length:").and_then(|n| n.trim().parse::<usize>().ok())).unwrap_or(0);
                while request.len() < header_end + length {
                    let mut bytes = [0; 4096];
                    let n = socket.read(&mut bytes).unwrap();
                    assert_ne!(n, 0);
                    request.extend_from_slice(&bytes[..n]);
                }
                let child = if index == 2 { "<D:response><D:href>/report.txt</D:href><D:propstat><D:prop><D:getcontentlength>4</D:getcontentlength></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>" } else { "" };
                let body = format!("<D:multistatus xmlns:D=\"DAV:\"><D:response><D:href>/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>{child}</D:multistatus>");
                write!(socket, "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            }
        });
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let core = Core::new(crate::paths::Paths::under(dir.path()), rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
        let tab = SftpTab::open_webdav(core, rt.handle(), egui::Context::default(), format!("http://{address}"), "user".into(), "password".into(), Box::new(|r| assert!(r.is_ok(), "{r:?}")));
        assert!(tab.is_webdav());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let state = lock(&tab.shared);
            if !state.loading {
                assert!(state.error.is_none(), "{:?}", state.error);
                assert_eq!(state.remote.len(), 1);
                assert_eq!(state.remote[0].name, "report.txt");
                break;
            }
            drop(state);
            assert!(std::time::Instant::now() < deadline, "WebDAV listing timed out");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(tab);
        server.join().unwrap();
    }

    #[test]
    #[ignore = "requires local writable WebDAV stand on port 38765"]
    fn webdav_live_gui_transfers_and_remote_actions() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let core = Core::new(crate::paths::Paths::under(&temp.path().join("config")), rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
        let backend = || crate::remote_fs::Backend::Webdav { url: "http://127.0.0.1:38765".into(), username: String::new(), password: String::new() };
        let fs = rt.block_on(RemoteFilesystem::connect(backend())).unwrap();
        let remote_dir = format!("/gui-test-{}", std::process::id());
        rt.block_on(fs.create_dir(&remote_dir)).unwrap();
        let mut tab = SftpTab::open_network(core, rt.handle(), egui::Context::default(), crate::remote_fs::Place { title: "test".into(), backend: backend(), saved: None }, Box::new(|r| assert!(r.is_ok(), "{r:?}")));
        let wait = |predicate: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !predicate() {
                assert!(std::time::Instant::now() < deadline, "timed out");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait(&|| !lock(&tab.shared).loading);
        assert!(lock(&tab.shared).error.is_none());
        tab.go_remote(remote_dir.clone(), false);
        wait(&|| { let state = lock(&tab.shared); !state.loading && state.remote_dir == remote_dir });
        let upload_dir = temp.path().join("upload");
        std::fs::create_dir(&upload_dir).unwrap();
        std::fs::write(upload_dir.join("sample.txt"), b"hello via GUI").unwrap();
        tab.go_local(upload_dir, false);
        let row = tab.rows(Side::Local).into_iter().find(|row| row.name == "sample.txt").unwrap();
        tab.transfer_row(Side::Local, row, None);
        let stand_file = std::path::Path::new("/tmp/brossh-webdav-stand").join(remote_dir.trim_start_matches('/')).join("sample.txt");
        wait(&|| stand_file.exists());
        wait(&|| std::fs::read(&stand_file).is_ok_and(|b| b == b"hello via GUI"));
        tab.refresh(Side::Remote);
        wait(&|| { let state = lock(&tab.shared); !state.loading && state.remote.iter().any(|e| e.name == "sample.txt") });
        let download_dir = temp.path().join("download");
        std::fs::create_dir(&download_dir).unwrap();
        tab.go_local(download_dir.clone(), false);
        let row = tab.rows(Side::Remote).into_iter().find(|row| row.name == "sample.txt").unwrap();
        tab.transfer_row(Side::Remote, row, None);
        wait(&|| std::fs::read(download_dir.join("sample.txt")).is_ok_and(|b| b == b"hello via GUI"));
        let remote_path = format!("{remote_dir}/sample.txt");
        tab.core_remote_op(Command::SftpRemoveFile { profile: String::new(), path: remote_path });
        wait(&|| !stand_file.exists());
        rt.block_on(fs.remove_dir(&remote_dir)).unwrap();
    }

    #[test]
    fn sftp_remotefs_adapter_preserves_authenticated_channel() {
        let mut c = connected(|root| { std::fs::write(root.join("source"), b"hello").unwrap(); });
        let client = lock(&sftp_tab(&mut c.harness).shared).client.clone().unwrap();
        let source = c.root.join("source").to_string_lossy().into_owned();
        let target = c.root.join("target").to_string_lossy().into_owned();
        c._rt.block_on(async {
            assert_eq!(client.read_file(&source).await.unwrap(), b"hello");
            client.write_file(&target, b"new contents").await.unwrap();
            assert_eq!(client.read_file(&target).await.unwrap(), b"new contents");
            client.remove_file(&target).await.unwrap();
        });
        assert!(!c.root.join("target").exists());
    }

    #[test]
    fn transfer_conflicts_keep_both_with_an_automatic_timestamp() {
        use egui_kittest::kittest::Queryable;

        let mut c = connected(|root| {
            std::fs::write(root.join("upload.bin"), b"existing upload").unwrap();
            std::fs::write(root.join("download.bin"), b"incoming download").unwrap();
        });
        let upload_source = c._dir.path().join("upload.bin");
        let download_target = c._dir.path().join("download.bin");
        std::fs::write(&upload_source, b"incoming upload").unwrap();
        std::fs::write(&download_target, b"existing download").unwrap();
        for (direction, local, remote, original, incoming) in [
            (Direction::Upload, upload_source, c.root.join("upload.bin"), b"existing upload".as_slice(), b"incoming upload".as_slice()),
            (Direction::Download, download_target, c.root.join("download.bin"), b"existing download".as_slice(), b"incoming download".as_slice()),
        ] {
            let tab = sftp_tab(&mut c.harness);
            let queue = tab.queue.clone();
            tab.panes[1].selected = Some("upload.bin".into());
            let id = queue.enqueue(tab.session_id, direction, local.clone(), remote_path(&remote), IfExists::Ask, false);
            wait_for(&mut c.harness, "destination conflict", &|_| queue.jobs().iter().any(|j| j.id == id && j.state == JobState::TargetExists));
            assert!(c.harness.ctx.memory(|m| m.top_modal_layer().is_some()), "conflict is a modal dialog");
            c.harness.get_by_label("File already exists");
            let keep = c.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Keep both").rect();
            let replace = c.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Replace file").rect();
            let skip = c.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Skip file").rect();
            assert!(keep.width() >= 350.0 && keep.height() >= crate::dialogs::CONTROL_HEIGHT);
            assert!(keep.bottom() < replace.top() && replace.bottom() < skip.top());
            assert!((keep.center().x - 550.0).abs() < 30.0, "choices are centered in the viewport");
            let count = queue.jobs().len();
            c.harness.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::T);
            c.harness.run_steps(2);
            assert_eq!(queue.jobs().len(), count, "no key starts a transfer");
            c.harness.key_press(egui::Key::Escape);
            c.harness.run_steps(2);
            assert!(queue.jobs().iter().any(|j| j.id == id && j.state == JobState::TargetExists), "Escape leaves the waiting transfer intact");
            assert!(c.harness.query_by_label("File already exists").is_none());
            click_button(&mut c.harness, "Resolve conflict");
            c.harness.get_by_label("File already exists");
            if direction == Direction::Upload {
                c.harness.key_press(egui::Key::Enter);
                c.harness.run_steps(2);
            } else {
                click_button(&mut c.harness, "Keep both");
            }
            wait_for(&mut c.harness, "renamed transfer", &|_| queue.jobs().iter().any(|j| j.id == id && j.state == JobState::Done));

            let job = queue.jobs().into_iter().find(|j| j.id == id).unwrap();
            let (old_target, new_target) = match direction {
                Direction::Upload => { assert_eq!(job.local, local); (remote, local_of(&job.remote)) }
                Direction::Download => { assert_eq!(job.remote, remote_path(&remote)); (local, job.local) }
            };
            assert_eq!(new_target.parent(), old_target.parent());
            let name = new_target.file_name().unwrap().to_string_lossy().into_owned();
            assert!(regex::Regex::new(r"^\d{4}-\d{2}-\d{2}_\d{2}-\d{2}-\d{2}-\d{3}_").unwrap().is_match(&name));
            assert!(name.ends_with(&format!("_{}", old_target.file_name().unwrap().to_string_lossy())));
            assert_eq!(std::fs::read(old_target).unwrap(), original);
            assert_eq!(std::fs::read(new_target).unwrap(), incoming);
            let queue_top = c.harness.get_by_label("Transfers").rect().top();
            assert!(c.harness.get_all_by_label(&name).any(|node| node.rect().top() > queue_top), "queue shows the new destination name");
        }
    }

    #[test]
    fn conflict_dialog_skip_and_replace_apply_to_the_chosen_file() {
        let mut c = connected(|root| {
            std::fs::write(root.join("skip.bin"), b"existing skip").unwrap();
            std::fs::write(root.join("replace.bin"), b"existing replace").unwrap();
        });
        let tab = sftp_tab(&mut c.harness);
        let queue = tab.queue.clone();
        let session = tab.session_id;
        let mut ids = Vec::new();
        for name in ["skip.bin", "replace.bin"] {
            let source = c._dir.path().join(name);
            std::fs::write(&source, b"incoming").unwrap();
            let id = queue.enqueue(session, Direction::Upload, source, remote_path(&c.root.join(name)), IfExists::Ask, false);
            ids.push(id);
            // The question that comes first is asked first.
            wait_for(&mut c.harness, "the conflict", &|_| queue.jobs().iter().any(|job| job.id == id && job.state == JobState::TargetExists));
        }
        click_button(&mut c.harness, "Skip file");
        assert!(!queue.jobs().iter().any(|job| job.id == ids[0]));
        assert_eq!(std::fs::read(c.root.join("skip.bin")).unwrap(), b"existing skip");
        assert_eq!(queue.jobs()[0].state, JobState::TargetExists);
        // The next dialog starts on Keep both; Tab explicitly chooses Replace file.
        c.harness.key_press(egui::Key::Tab);
        c.harness.run_steps(2);
        c.harness.key_press(egui::Key::Enter);
        wait_for(&mut c.harness, "replacement", &|_| queue.jobs().iter().any(|job| job.id == ids[1] && job.state == JobState::Done));
        assert_eq!(std::fs::read(c.root.join("replace.bin")).unwrap(), b"incoming");
        assert_eq!(queue.jobs().len(), 1);
    }

    #[test]
    fn repeated_transfers_allow_a_different_conflict_choice_each_time() {
        use egui_kittest::kittest::Queryable;

        let mut c = connected(|root| {
            std::fs::write(root.join("report.txt"), b"remote report").unwrap();
        });
        let local = c._dir.path().join("report.txt");
        let remote = c.root.join("report.txt");
        std::fs::write(&local, b"local report").unwrap();
        sftp_tab(&mut c.harness).refresh_local();
        for side in [Side::Local, Side::Remote] {
            for choice in ["Keep both", "Skip file", "Replace file"] {
                let original = std::fs::read(if side == Side::Local { &remote } else { &local }).unwrap();
                let incoming = std::fs::read(if side == Side::Local { &local } else { &remote }).unwrap();
                let tab = sftp_tab(&mut c.harness);
                let row = tab.rows(side).into_iter().find(|row| row.name == "report.txt").unwrap();
                let queue = tab.queue.clone();
                tab.transfer_row(side, row, None);
                let id = queue.jobs().last().unwrap().id;
                wait_for(&mut c.harness, "repeated transfer conflict", &|_| queue.jobs().iter().any(|j| j.id == id && j.state == JobState::TargetExists));
                c.harness.get_by_label("File already exists");
                click_button(&mut c.harness, choice);
                wait_for(&mut c.harness, "new conflict choice", &|_| {
                    if choice == "Skip file" { !queue.jobs().iter().any(|j| j.id == id) }
                    else { queue.jobs().iter().any(|j| j.id == id && j.state == JobState::Done) }
                });
                assert_eq!(std::fs::read(if side == Side::Local { &remote } else { &local }).unwrap(),
                    if choice == "Replace file" { incoming } else { original });
                assert_eq!(sftp_tab(&mut c.harness).if_exists, [IfExists::Ask; 2]);
            }
        }
    }

    #[test]
    fn deferred_conflicts_do_not_hide_choices_for_new_transfers() {
        use egui_kittest::kittest::Queryable;

        let mut c = connected(|root| {
            std::fs::write(root.join("report.txt"), b"existing report").unwrap();
        });
        let local = c._dir.path().join("report.txt");
        let remote = c.root.join("report.txt");
        std::fs::write(&local, b"incoming report").unwrap();
        let tab = sftp_tab(&mut c.harness);
        let queue = tab.queue.clone();
        let session = tab.session_id;
        let first = queue.enqueue(session, Direction::Upload, local.clone(), remote_path(&remote), IfExists::Ask, false);
        wait_for(&mut c.harness, "first conflict", &|_| queue.jobs().iter().any(|j| j.id == first && j.state == JobState::TargetExists));
        click_button(&mut c.harness, "Decide later");
        assert!(c.harness.query_by_label("File already exists").is_none());

        let second = queue.enqueue(session, Direction::Upload, local, remote_path(&remote), IfExists::Ask, false);
        wait_for(&mut c.harness, "new conflict", &|_| queue.jobs().iter().any(|j| j.id == second && j.state == JobState::TargetExists));
        c.harness.get_by_label("File already exists");
        assert_eq!(sftp_tab(&mut c.harness).queue_sel, Some(second));
        click_button(&mut c.harness, "Skip file");
        assert!(!queue.jobs().iter().any(|j| j.id == second));
        assert_eq!(queue.jobs()[0].state, JobState::TargetExists);
        assert!(c.harness.query_by_label("File already exists").is_none(), "the older conflict stays deferred");
        assert_eq!(std::fs::read(&remote).unwrap(), b"existing report");

        sftp_tab(&mut c.harness).queue_sel = Some(first);
        c.harness.run_steps(2);
        click_button(&mut c.harness, "Resolve conflict");
        click_button(&mut c.harness, "Replace file");
        wait_for(&mut c.harness, "explicitly reopened conflict", &|_| queue.jobs().iter().any(|j| j.id == first && j.state == JobState::Done));
        assert_eq!(std::fs::read(remote).unwrap(), b"incoming report");
    }

    #[test]
    fn unified_queue_stays_below_both_file_panes() {
        use egui_kittest::kittest::Queryable;

        let mut c = connected(|_| {});
        let tab = sftp_tab(&mut c.harness);
        tab.queue.enqueue(tab.session_id, Direction::Upload, "/local/upload.bin".into(), "/remote/upload.bin".into(), IfExists::Ask, true);
        tab.queue.enqueue(tab.session_id, Direction::Download, "/local/download.bin".into(), "/remote/download.bin".into(), IfExists::Ask, true);
        tab.queue.enqueue(999, Direction::Upload, "/other-session.bin".into(), "/other-session.bin".into(), IfExists::Ask, true);
        c.harness.run_steps(3);

        let queue_top = c.harness.get_by_label("Transfers").rect().top();
        for pane in ["Local files", "Remote files"] {
            assert!(c.harness.get_by_label(pane).rect().bottom() < queue_top);
        }
        for label in ["Upload", "Download"] {
            c.harness.get_by_role_and_label(egui::accesskit::Role::Label, label);
        }
        for file in ["upload.bin", "download.bin"] {
            c.harness.get_by_role_and_label(egui::accesskit::Role::ListItem, file);
        }
        assert!(c.harness.query_by_label("other-session.bin").is_none());
        assert!(c.harness.query_by_label("Upload queue").is_none());
        assert!(c.harness.query_by_label("Download queue").is_none());
    }

    #[test]
    fn unified_queue_controls_both_directions_without_touching_other_sessions() {
        use egui_kittest::kittest::Queryable;

        let mut c = connected(|root| {
            std::fs::write(root.join("download-source.bin"), b"download contents").unwrap();
        });
        let source = c._dir.path().join("upload-source.bin");
        let destination = c._dir.path().join("downloaded.bin");
        let remote_upload = c.root.join("uploaded.bin");
        std::fs::write(&source, b"upload contents").unwrap();
        let tab = sftp_tab(&mut c.harness);
        let queue = tab.queue.clone();
        let upload = queue.enqueue(tab.session_id, Direction::Upload, source.clone(), remote_path(&remote_upload), IfExists::Fail, true);
        queue.tag_origin(upload, "mcp:test".into());
        let download = queue.enqueue(tab.session_id, Direction::Download, destination.clone(), remote_path(&c.root.join("download-source.bin")), IfExists::Fail, true);
        let foreign_paused = queue.enqueue(999, Direction::Upload, "/foreign-paused".into(), "/foreign-paused".into(), IfExists::Fail, true);
        let foreign_failed = queue.enqueue(999, Direction::Download, "/foreign-failed".into(), "/foreign-failed".into(), IfExists::Fail, false);
        c.harness.run_steps(3);
        click_button(&mut c.harness, "Resume all");
        wait_for(&mut c.harness, "upload and download completion", &|_| {
            queue.jobs().iter().filter(|j| j.id == upload || j.id == download).all(|j| j.state == JobState::Done)
        });
        assert_eq!(std::fs::read(&remote_upload).unwrap(), b"upload contents");
        assert_eq!(std::fs::read(&destination).unwrap(), b"download contents");
        assert_eq!(queue.jobs().iter().find(|j| j.id == foreign_paused).unwrap().state, JobState::Paused);

        let queue_top = c.harness.get_by_label("Transfers").rect().top();
        c.harness.get_all_by_label("uploaded.bin").find(|node| node.rect().top() > queue_top).unwrap().click();
        c.harness.run_steps(2);
        assert_eq!(sftp_tab(&mut c.harness).queue_sel, Some(upload));
        assert!(!queue.jobs().iter().find(|j| j.id == upload).unwrap().unseen);
        let row = c.harness.get_all_by_label("uploaded.bin").find(|node| node.rect().top() > queue_top).unwrap().rect().center();
        right_click_at(&mut c.harness, row);
        click_button(&mut c.harness, "Remove");
        assert!(!queue.jobs().iter().any(|j| j.id == upload));
        click_button(&mut c.harness, "Clear finished");
        let remaining: Vec<_> = queue.jobs().iter().map(|j| j.id).collect();
        assert_eq!(remaining, [foreign_paused, foreign_failed]);
        c.harness.get_by_label("No transfers. Uploads and downloads will appear here.");
    }

    #[test]
    fn local_folder_and_file_columns_are_saved_per_profile() {
        let mut c = connected(|_| {});
        let expected_dir = c._dir.path().join("another-folder");
        std::fs::create_dir_all(&expected_dir).expect("folder");
        sftp_tab(&mut c.harness).go_local(expected_dir.clone(), false);
        let widths = [260, 90, 110, 130, 270, 95, 115, 135];
        sftp_tab(&mut c.harness).file_column_widths = widths;
        sftp_tab(&mut c.harness).persist_display_preferences();
        let preferences = sftp_tab(&mut c.harness)
            .core
            .get_profile_preferences("props")
            .expect("profile preferences")
            .1;
        assert_eq!(
            preferences.sftp.local_directory,
            expected_dir.display().to_string()
        );
        assert_eq!(preferences.sftp.file_column_widths, widths);
    }

    pub(super) fn sftp_tab<'h>(h: &'h mut egui_kittest::Harness<'static, Window>) -> &'h mut SftpTab {
        match &mut h.state_mut().view {
            crate::session_windows::SessionView::Sftp(tab) => tab,
            crate::session_windows::SessionView::Terminal(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Rdp(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Vnc(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Discovery(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::System(_) => panic!("SFTP window expected"),
        }
    }

    pub(super) fn wait_for(
        h: &mut egui_kittest::Harness<'static, Window>,
        what: &str,
        done: &dyn Fn(&mut SftpTab) -> bool,
    ) {
        for _ in 0..200 {
            h.run_steps(1);
            if done(sftp_tab(h)) {
                h.run_steps(2);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("timed out waiting for {what}");
    }

    pub(super) fn remote_listed(t: &mut SftpTab, name: &str) -> bool {
        let s = lock(&t.shared);
        !s.loading && s.remote.iter().any(|e| e.name == name)
    }



    fn right_click(h: &mut egui_kittest::Harness<'static, Window>, name: &str) {
        use egui_kittest::kittest::Queryable;
        h.get_by_label(name).click_secondary();
        h.run_steps(2);
    }

    pub(super) fn click_button(h: &mut egui_kittest::Harness<'static, Window>, label: &str) {
        use egui_kittest::kittest::Queryable;
        h.get_by_role_and_label(egui::accesskit::Role::Button, label)
            .click();
        h.run_steps(2);
    }

    fn right_click_at(h: &mut egui_kittest::Harness<'static, Window>, pos: egui::Pos2) {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.input_mut().events.push(egui::Event::PointerButton {
                pos, button: egui::PointerButton::Secondary, pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run_steps(2);
    }

    #[test]
    fn blank_file_list_context_creates_in_the_clicked_pane_even_when_empty() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|root| {
            std::fs::write(root.join("seed.txt"), b"keep me").unwrap();
        });
        let h = &mut c.harness;
        let blank = h.get_by_label("seed.txt").rect().center() + egui::vec2(0.0, 50.0);
        sftp_tab(h).panes[1].selected = Some("seed.txt".into());
        right_click_at(h, blank);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Create file");
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Create folder")
            .last().unwrap().click();
        h.run_steps(2);
        assert_eq!(sftp_tab(h).active, Side::Remote);
        assert!(sftp_tab(h).panes[1].selected.is_none());
        h.get_by_label("Folder name:").focus();
        h.get_by_label("Folder name:").type_text("mouse-folder");
        click_button(h, "Create");
        wait_for(h, "created folder", &|t| remote_listed(t, "mouse-folder"));
        assert!(c.root.join("mouse-folder").is_dir());

        let empty = c.root.join("empty");
        std::fs::create_dir(&empty).unwrap();
        sftp_tab(h).go_remote(remote_path(&empty), false);
        wait_for(h, "empty folder", &|t| !lock(&t.shared).loading);
        right_click_at(h, blank);
        click_button(h, "Create file");
        h.get_by_label("File name:").focus();
        h.get_by_label("File name:").type_text("empty.txt");
        click_button(h, "Create");
        wait_for(h, "created file", &|t| remote_listed(t, "empty.txt"));
        assert_eq!(std::fs::read(empty.join("empty.txt")).unwrap(), b"");
        assert_eq!(std::fs::read(c.root.join("seed.txt")).unwrap(), b"keep me");
    }

    #[test]
    fn blank_local_list_context_clears_the_remote_target_and_creates_locally() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|root| { std::fs::write(root.join("remote-only.txt"), b"remote").unwrap(); });
        let local = c._dir.path().join("local-mouse");
        std::fs::create_dir(&local).unwrap();
        std::fs::write(local.join("local-only.txt"), b"local").unwrap();
        let h = &mut c.harness;
        sftp_tab(h).go_local(local.clone(), false);
        h.run_steps(3);
        let blank = h.get_by_label("local-only.txt").rect().center() + egui::vec2(0.0, 50.0);
        sftp_tab(h).panes[0].selected = Some("local-only.txt".into());
        sftp_tab(h).active = Side::Remote;
        right_click_at(h, blank);
        click_button(h, "Create file");
        assert_eq!(sftp_tab(h).active, Side::Local);
        assert!(sftp_tab(h).panes[0].selected.is_none());
        h.get_by_label("File name:").focus();
        h.get_by_label("File name:").type_text("local-created.txt");
        click_button(h, "Create");
        assert_eq!(std::fs::read(local.join("local-created.txt")).unwrap(), b"");
        assert!(!c.root.join("local-created.txt").exists());
        std::fs::remove_file(local.join("local-only.txt")).unwrap();
        std::fs::remove_file(local.join("local-created.txt")).unwrap();
        sftp_tab(h).refresh_local(); h.run_steps(2);
        right_click_at(h, blank);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Create file");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Folder permissions…");
    }

    #[test]
    fn compact_file_area_keeps_rows_clickable_above_the_transfer_queue() {
        use egui_kittest::kittest::Queryable;
        let c = connected(|root| { std::fs::write(root.join("compact.txt"), b"content").unwrap(); });
        // The workspace header/footer leave this much space at the app's minimum size.
        // Render the workspace body, without a detached window's own minimum size.
        let mut harness = egui_kittest::Harness::builder().with_size([760.0, 420.0])
            .build_ui_state(|ui, window: &mut Window| {
                crate::theme::install_fonts(ui.ctx());
                window.body(ui, &egui::FontId::monospace(14.0));
            }, c.harness.into_state());
        let h = &mut harness;
        h.run_steps(4);
        let row_position = h.get_by_label("compact.txt").rect().center();
        right_click_at(h, row_position);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Permissions…");
        assert_eq!(sftp_tab(h).panes[1].selected.as_deref(), Some("compact.txt"));
        h.key_press(egui::Key::Escape); h.run_steps(2);
        sftp_tab(h).enqueue_paused[1] = true;
        sftp_tab(h).transfer_selected(Side::Remote);
        h.run_steps(3);
        right_click_at(h, row_position);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Permissions…");
    }

    #[cfg(unix)]
    #[test]
    fn mouse_permissions_cancel_validate_sync_and_apply_without_changing_file_content() {
        use egui_kittest::kittest::{NodeT, Queryable};
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mut c = connected(|root| {
            std::fs::write(root.join("remote-mode.txt"), b"remote content").unwrap();
            std::fs::set_permissions(root.join("remote-mode.txt"), std::fs::Permissions::from_mode(0o640)).unwrap();
        });
        let local = c._dir.path().join("local-mode"); std::fs::create_dir(&local).unwrap();
        std::fs::write(local.join("local-mode.txt"), b"local content").unwrap();
        std::fs::set_permissions(local.join("local-mode.txt"), std::fs::Permissions::from_mode(0o640)).unwrap();
        let h = &mut c.harness;
        sftp_tab(h).go_local(local.clone(), false); h.run_steps(3);
        for path in [local.join("local-mode.txt"), c.root.join("remote-mode.txt")] {
            let before = std::fs::metadata(&path).unwrap();
            let content = std::fs::read(&path).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap();
            for apply in [false, true] {
                right_click(h, name); click_button(h, "Permissions…");
                for _ in 0..100 {
                    h.run_steps(2);
                    if h.query_by_label("Octal mode").is_some() { break; }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                let field = h.get_by_label("Octal mode"); field.focus();
                h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
                field.type_text("8888"); h.run_steps(2);
                assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "Apply permissions").accesskit_node().is_disabled());
                h.get_by_label("Octal mode").focus(); h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
                h.get_by_label("Octal mode").type_text("0750"); h.run_steps(2);
                h.get_by_label("Owner execute").click(); h.run_steps(2);
                assert_eq!(h.get_by_label("Octal mode").accesskit_node().value().as_deref(), Some("0650"));
                click_button(h, if apply { "Apply permissions" } else { "Cancel" });
                wait_for(h, "permissions dialog dismissed", &|t| t.dialog.is_none());
                assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o7777, if apply { 0o650 } else { 0o640 });
            }
            let after = std::fs::metadata(&path).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), content);
            assert_eq!((after.uid(), after.gid(), after.mtime(), after.mtime_nsec()), (before.uid(), before.gid(), before.mtime(), before.mtime_nsec()));
        }
        let fs = lock(&sftp_tab(h).shared).client.clone().unwrap();
        let target = c.root.join("remote-mode.txt"); let link = c.root.join("mode-link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(c._rt.block_on(fs.set_permissions(link.to_str().unwrap(), 0o777)).is_err());
        assert!(c._rt.block_on(fs.set_permissions(target.to_str().unwrap(), 0o10000)).is_err());
        assert_eq!(std::fs::metadata(target).unwrap().mode() & 0o7777, 0o650);
    }

    #[cfg(unix)] // Windows files have no mode or uid
    #[test]
    fn properties_dialog_shows_mode_owner_and_size() {
        use egui_kittest::kittest::Queryable;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mut c = connected(|root| {
            std::fs::write(root.join("notes.txt"), vec![b'x'; 1536]).expect("file");
            std::fs::set_permissions(
                root.join("notes.txt"),
                std::fs::Permissions::from_mode(0o640),
            )
            .expect("chmod");
        });
        let meta = std::fs::metadata(c.root.join("notes.txt")).expect("stat");
        let h = &mut c.harness;
        wait_for(h, "notes.txt", &|t| remote_listed(t, "notes.txt"));
        let inputs = h
            .query_all_by_role(egui::accesskit::Role::TextInput)
            .count();
        right_click(h, "notes.txt");
        click_button(h, "Properties");
        assert!(
            matches!(sftp_tab(h).dialog, Some(Dialog::Properties { .. })),
            "Properties opened"
        );
        h.get_by_label(&remote_path(&c.root.join("notes.txt")));
        assert_eq!(
            h.get_all_by_label(".txt file").count(),
            2,
            "the type, in the table and in the dialog"
        );
        h.get_by_label("1 536 bytes (1.5 KiB)");
        h.get_by_label("rw-r----- (0640)");

        h.get_by_label(&format!("uid {}", meta.uid()));
        h.get_by_label(&format!("gid {}", meta.gid()));
        let when = chrono::DateTime::from_timestamp(meta.mtime(), 0)
            .expect("mtime")
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S (UTC%:z)")
            .to_string();
        h.get_by_label(&when);
        assert_eq!(
            h.query_all_by_role(egui::accesskit::Role::TextInput)
                .count(),
            inputs,
            "read-only: the dialog adds no editable field"
        );
        click_button(h, "Close");
        assert!(sftp_tab(h).dialog.is_none());
    }

    #[test]
    fn properties_folder_without_a_count_shows_a_dash() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|root| {
            std::fs::create_dir(root.join("stuff")).expect("folder");
            std::fs::write(root.join("stuff/inside.txt"), b"1").expect("item");
        });
        let h = &mut c.harness;
        wait_for(h, "stuff/", &|t| remote_listed(t, "stuff"));
        let folders = h.get_all_by_label("Folder").count();
        right_click(h, "stuff");
        click_button(h, "Properties");
        assert_eq!(
            h.get_all_by_label("Folder").count(),
            folders + 1,
            "the dialog names the type"
        );
        h.get_by_label("Items:");
        assert!(
            h.query_by_label("Size:").is_none(),
            "a folder has no byte size"
        );
        assert!(h.get_all_by_label("—").count() >= 1, "the count is a dash");
        assert!(
            matches!(&sftp_tab(h).dialog, Some(Dialog::Properties { row, .. }) if row.is_dir),
            "no listing of the folder was needed"
        );
    }

    #[test]
    fn properties_is_disabled_when_nothing_is_selected() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut c = connected(|root| {
            std::fs::write(root.join("a.txt"), b"a").expect("file");
        });
        let h = &mut c.harness;
        wait_for(h, "a.txt", &|t| remote_listed(t, "a.txt"));


        assert!(sftp_tab(h).panes[1].selected.is_none());
        sftp_tab(h).properties_dialog();
        h.run_steps(2);
        assert!(sftp_tab(h).dialog.is_none(), "nothing selected, no dialog");

        right_click(h, "a.txt");
        let row = h.get_by_role_and_label(egui::accesskit::Role::Button, "Properties");
        assert!(
            !row.accesskit_node().is_disabled(),
            "enabled for a selected row"
        );
        h.key_press(egui::Key::Escape);
        h.run_steps(2);


        let client = lock(&sftp_tab(h).shared).client.take();
        sftp_tab(h).panes[1].selected = None;
        right_click(h, "a.txt");

        for label in ["Properties", "Delete", "Rename", "Download", "Move to..."] {
            for node in h.get_all_by_role_and_label(egui::accesskit::Role::Button, label) {
                assert!(
                    node.accesskit_node().is_disabled(),
                    "{label} disabled when disconnected"
                );
            }
        }
        sftp_tab(h).properties_dialog();
        sftp_tab(h).erase_dialog(Side::Remote);
        sftp_tab(h).rename_dialog(Side::Remote);
        assert!(
            sftp_tab(h).dialog.is_none(),
            "no remote dialog without a channel"
        );
        lock(&sftp_tab(h).shared).client = client;
    }

    #[test]
    fn context_menu_and_pane_share_one_if_exists_value() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|root| {
            std::fs::write(root.join("a.txt"), b"a").expect("file");
        });
        let h = &mut c.harness;
        wait_for(h, "a.txt", &|t| remote_listed(t, "a.txt"));
        right_click(h, "a.txt");
        h.get_by_label("Transfer options").hover();
        h.run_steps(2);
        h.get_by_label("New downloads: Ask if file exists")
            .hover();
        h.run_steps(2);
        click_button(h, "Overwrite if file exists");
        assert_eq!(sftp_tab(h).if_exists[1], IfExists::Overwrite);

        assert_eq!(h.query_all_by_value("Overwrite if file exists").count(), 1);

        sftp_tab(h).if_exists[1] = IfExists::Fail;
        h.run_steps(2);
        right_click(h, "a.txt");
        h.get_by_label("Transfer options").hover();
        h.run_steps(2);
        h.get_by_label("New downloads: Fail if file exists");

        h.get_by_label("Enqueue new downloads paused").click();
        h.run_steps(2);
        assert!(sftp_tab(h).enqueue_paused[1]);
    }



    #[test]
    fn copy_full_path_copies_the_remote_path_without_a_channel() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut c = connected(|root| {
            std::fs::write(root.join("a.txt"), b"a").expect("file");
        });
        let path = remote_path(&c.root.join("a.txt"));
        let h = &mut c.harness;
        wait_for(h, "a.txt", &|t| remote_listed(t, "a.txt"));
        let _client = lock(&sftp_tab(h).shared).client.take();
        right_click(h, "a.txt");
        let row = h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy full path");
        assert!(!row.accesskit_node().is_disabled());
        assert!(h.ctx.content_rect().contains(row.rect().center()), "Copy full path is outside the viewport: {:?}, viewport {:?}", row.rect(), h.ctx.content_rect());
        row.click();
        h.step();
        let copied: Vec<_> = h
            .output()
            .platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(copied, [path]);
    }

    #[test]
    fn erase_asks_first_cancel_is_focused_and_enter_cancels() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|root| {
            std::fs::write(root.join("doomed.txt"), b"d").expect("file");
            std::fs::create_dir(root.join("full")).expect("folder");
            std::fs::write(root.join("full/one.txt"), b"1").expect("item");
            std::fs::create_dir(root.join("empty")).expect("empty folder");
        });
        let root = c.root.clone();
        let h = &mut c.harness;
        wait_for(h, "doomed.txt", &|t| remote_listed(t, "doomed.txt"));

        right_click(h, "doomed.txt");
        click_button(h, "Delete");
        let path = remote_path(&root.join("doomed.txt"));
        h.get_by_label(&format!("Delete the file {path}?"));
        assert!(
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
                .is_focused(),
            "Cancel has the default focus"
        );
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert!(sftp_tab(h).dialog.is_none(), "Enter cancelled");
        assert!(root.join("doomed.txt").exists(), "Enter did not erase");

        right_click(h, "doomed.txt");
        click_button(h, "Delete");
        click_button(h, "Delete");
        wait_for(h, "doomed.txt to go", &|t| {
            let s = lock(&t.shared);
            !s.loading && !s.remote.iter().any(|e| e.name == "doomed.txt")
        });
        assert!(
            !root.join("doomed.txt").exists(),
            "confirmed erase removed it"
        );

        fn counted(t: &SftpTab) -> bool { matches!(&t.dialog, Some(Dialog::Delete(d)) if d.question().1.is_none()) }
        right_click(h, "full");
        click_button(h, "Delete");
        wait_for(h, "the folder count", &|t| counted(t));
        h.get_by_label_contains("with everything in it? 1 file, 1 folder, 1 B");
        click_button(h, "Cancel");
        assert!(root.join("full/one.txt").exists());

        right_click(h, "empty");
        click_button(h, "Delete");
        wait_for(h, "the empty count", &|t| counted(t));
        h.get_by_label_contains("It is empty.");
        click_button(h, "Cancel");

        // Several at once: a click with Ctrl adds a name.
        h.get_by_label("full").click();
        h.run_steps(2);
        h.get_by_label("empty").click_modifiers(egui::Modifiers::COMMAND);
        h.run_steps(2);
        assert_eq!(sftp_tab(h).selected_rows(Side::Remote).len(), 2);
        right_click(h, "empty");
        click_button(h, "Delete");
        wait_for(h, "both counts", &|t| counted(t));
        click_button(h, "Delete");
        wait_for(h, "both folders to go", &|t| {
            let s = lock(&t.shared);
            !s.loading && !s.remote.iter().any(|e| e.name == "empty" || e.name == "full")
        });
        assert!(!root.join("full").exists());
        assert!(!root.join("empty").exists());
    }

    #[test]
    fn rename_selects_the_stem_and_goes_through_core() {
        let mut c = connected(|root| {
            std::fs::write(root.join("draft.txt"), b"d").expect("file");
        });
        let root = c.root.clone();
        let h = &mut c.harness;
        wait_for(h, "draft.txt", &|t| remote_listed(t, "draft.txt"));
        right_click(h, "draft.txt");
        click_button(h, "Rename");

        h.event(egui::Event::Text("final".into()));
        h.run_steps(2);
        assert!(
            matches!(&sftp_tab(h).dialog, Some(Dialog::Rename { to, .. }) if to == "final.txt"),
            "typing replaced the selected stem"
        );
        h.key_press(egui::Key::Enter);
        wait_for(h, "final.txt", &|t| remote_listed(t, "final.txt"));
        assert!(root.join("final.txt").exists() && !root.join("draft.txt").exists());
    }

    #[test]
    fn local_copy_and_cut_paste_operate_on_disk() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let dir = tempfile::tempdir().expect("local folder");
        let core = Core::new(
            crate::paths::Paths::under(dir.path()),
            rt.handle().clone(),
            std::sync::mpsc::channel().0,
        )
        .expect("core");
        let queue = TransferQueue::new(rt.handle(), Arc::new(|_| None));
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).expect("sub");
        std::fs::write(dir.path().join("one.txt"), b"hello").expect("file");
        let mut tab = SftpTab {
            pair: Default::default(),
            protected: false,
            sync: None,
            reconnecting: false,
            agent: None,
            follow_agent: true,
            follow_terminal: false,
            terminal_folder: None,
            webdav: false,
            protocol: "SFTP",
            title: "local clip".into(),
            session_id: 8,
            profile_name: "test".into(),
            core,
            rt: rt.handle().clone(),
            ctx: egui::Context::default(),
            shared: Arc::new(Mutex::new(Shared::default())),
            queue,
            view: View::Browse,
            local_dir: dir.path().to_path_buf(),
            file_column_widths: [0, 80, 100, 120, 0, 80, 100, 120],
            persisted_display: (String::new(), [0, 80, 100, 120, 0, 80, 100, 120]),
            local: list_local(dir.path()).expect("list local folder").into(),
            local_error: None,
            panes: [Pane::new(), Pane::new()],
            active: Side::Local,
            split: 0.5,
            drag_rows: Default::default(),
            enqueue_paused: [false; 2],
            if_exists: [IfExists::Ask; 2],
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
            smb_discovery: None,
            open_copies: Arc::new(Mutex::new(Vec::new())),
            shown: Default::default(),
            travel: Default::default(),
            transfers: Default::default(),
            display_unsaved: None,
            gate: None,
        };
        tab.panes[0].selected = Some("one.txt".into());
        tab.clip_selected(Side::Local, false);
        assert!(tab.clip.is_some(), "copy captured a clip");
        tab.go_local(sub.clone(), false);
        tab.paste(Side::Local);
        assert!(sub.join("one.txt").exists(), "copy pasted into subfolder");
        assert!(dir.path().join("one.txt").exists(), "copy leaves the original");

        std::fs::remove_file(dir.path().join("one.txt")).expect("remove original");
        tab.panes[0].selected = Some("one.txt".into());
        tab.clip_selected(Side::Local, true);
        tab.go_local(dir.path().to_path_buf(), false);
        tab.paste(Side::Local);
        assert!(dir.path().join("one.txt").exists(), "cut pasted back to root");
        assert!(!sub.join("one.txt").exists(), "cut removed it from sub");
        assert!(tab.clip.is_none(), "a pasted cut is used up");
    }

    #[test]
    fn shared_close_dismisses_repeated_sftp_drafts_without_creating_files() {
        use egui_kittest::kittest::Queryable;
        let mut c = connected(|_| {});
        let local = sftp_tab(&mut c.harness).local_dir.clone();
        for name in ["cancelled-first", "cancelled-second"] {
            sftp_tab(&mut c.harness).dialog = Some(Dialog::NewFolder {
                side: Side::Local, name: name.into(),
            });
            c.harness.run_steps(2);
            c.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog").click();
            c.harness.run_steps(2);
            assert!(sftp_tab(&mut c.harness).dialog.is_none());
            assert!(!local.join(name).exists(), "close must never submit a draft");
        }
    }

    #[test]
    fn session_window_renders_and_cancels_its_create_file_dialog() {
        use egui_kittest::{kittest::Queryable, Harness};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let dir = tempfile::tempdir().expect("local folder");
        let core = Core::new(
            crate::paths::Paths::under(dir.path()),
            rt.handle().clone(),
            std::sync::mpsc::channel().0,
        )
        .expect("core");
        let ctx = egui::Context::default();
        let queue = TransferQueue::new(rt.handle(), Arc::new(|_| None));
        let target_path = dir.path().join("target.txt");
        let link_path = dir.path().join("target-link");
        std::fs::write(&target_path, b"target").expect("create link target");
        let tab = SftpTab {
            pair: Default::default(),
            protected: false,
            sync: None,
            reconnecting: false,
            agent: None,
            follow_agent: true,
            follow_terminal: false,
            terminal_folder: None,
            webdav: false,
            protocol: "SFTP",
            title: "child test".into(),
            session_id: 7,
            profile_name: "test".into(),
            core,
            rt: rt.handle().clone(),
            ctx,
            shared: Arc::new(Mutex::new(Shared::default())),
            queue,
            view: View::Browse,
            local_dir: dir.path().to_path_buf(),
            file_column_widths: [0, 80, 100, 120, 0, 80, 100, 120],
            persisted_display: (String::new(), [0, 80, 100, 120, 0, 80, 100, 120]),
            local: list_local(dir.path()).expect("list local folder").into(),
            local_error: None,
            panes: [Pane::new(), Pane::new()],
            active: Side::Local,
            split: 0.5,
            drag_rows: Default::default(),
            enqueue_paused: [false; 2],
            if_exists: [IfExists::Ask; 2],
            auto_refresh: true,
            show_hidden: true,
            compare: false,
            cache_folders: true,
            follow: true,
            queue_sel: None,
            deferred_transfer_conflicts: HashSet::new(),
            log: Vec::new(),
            seen_finished: Default::default(),
            dialog: Some(Dialog::NewFile {
                side: Side::Local,
                name: String::new(),
            }),
            clip: None,
            action: WindowAction::None,
            smb_discovery: None,
            open_copies: Arc::new(Mutex::new(Vec::new())),
            shown: Default::default(),
            travel: Default::default(),
            transfers: Default::default(),
            display_unsaved: None,
            gate: None,
        };
        tab.submit_create_link(
            Side::Local,
            link_path.display().to_string(),
            target_path.display().to_string(),
        );
        rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(20)).await });
        assert_eq!(
            std::fs::read_link(&link_path).expect("Core created local link"),
            target_path
        );
        let window = crate::session_windows::SessionWindow::new(
            100,
            "tester@example.test:22".into(),
            crate::session_windows::SessionView::Sftp(Box::new(tab)),
        );
        let mut harness = Harness::builder()
            .with_size([1100.0, 680.0])
            .build_ui_state(
                |ui, window: &mut crate::session_windows::SessionWindow| {
                    crate::theme::install_fonts(ui.ctx());
                    let _ = window.show(ui.ctx(), &egui::FontId::monospace(14.0));
                },
                window,
            );
        harness.run_steps(2);
        harness.get_by_label("Create file");
        harness.get_by_label("File name:");
        harness.get_by_label("Create");
        harness.get_by_label("Cancel").click();
        harness.run_steps(2);
        assert!(
            harness.query_by_label("File name:").is_none(),
            "Cancel closes the child dialog"
        );
        match &mut harness.state_mut().view {
            crate::session_windows::SessionView::Sftp(tab) => {
                tab.create_link_dialog(Side::Local, None);
            }
            crate::session_windows::SessionView::Terminal(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Rdp(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Vnc(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Discovery(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::System(_) => panic!("SFTP window expected"),
        }
        harness.run_steps(2);
        harness.get_by_label("Link path:");
        harness.get_by_label("Target path:");
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Create link");
        harness.get_by_label("Cancel").click();
        harness.run_steps(2);
        assert!(harness.query_by_label("Link path:").is_none());
        for (view, label) in [
            (View::Log, "Log"),
            (View::Browse, "Local files"),
        ] {
            match &mut harness.state_mut().view {
                crate::session_windows::SessionView::Sftp(tab) => tab.view = view,
                crate::session_windows::SessionView::Terminal(_) => panic!("SFTP window expected"),
                crate::session_windows::SessionView::Rdp(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Vnc(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::Discovery(_) => panic!("SFTP window expected"),
            crate::session_windows::SessionView::System(_) => panic!("SFTP window expected"),
            }
            harness.run_steps(2);
            assert!(
                harness.get_all_by_label(label).count() >= 1,
                "view renders {label}"
            );
            if view == View::Log {
                harness.get_by_label("Browse").click();
                harness.run_steps(2);
                harness.get_by_label("Local files");
                harness.get_by_label("Remote files");
            }
        }
    }
}

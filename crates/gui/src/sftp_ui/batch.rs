//! Turning a selection into transfers. The names are worked out once for all of
//! it, and everything goes to the queue as one batch with one line in the log.

use crate::i18n::tr;
use super::rows::{Chosen, List};
use super::*;
use crate::transfers::{look_here, plain_name, Here, NewJob};
use futures::StreamExt;
use std::collections::HashMap;

/// More names than this are worked through on another thread.
const INLINE: usize = 4_000;
/// So many remarks about names go to the log one by one.
const REMARKS: usize = 20;

/// Chosen rows and where they go.
struct Batch {
    session_id: u64,
    direction: Direction,
    rows: Chosen,
    /// The list a download comes from: names in it that differ only in upper and lower case need two files here.
    beside: List,
    local_dir: PathBuf,
    remote_dir: String,
    /// The other server that takes the place of this computer, and the folder there.
    far: Option<(u64, String)>,
    /// The other server stores files as Windows does.
    windows: bool,
    if_exists: IfExists,
    paused: bool,
    /// Folders can be copied as well.
    folders: bool,
}

/// The transfers that come out of it.
#[derive(Default)]
struct Plan {
    jobs: Vec<NewJob>,
    /// The first name, for the log.
    name: String,
    /// Folders that cannot be copied here.
    left: usize,
    remarks: Vec<String>,
}

impl Batch {
    fn size(&self) -> usize { self.rows.len() + if self.far.is_none() && self.direction == Direction::Download { self.beside.len() } else { 0 } }

    fn plan(self) -> Plan {
        let mut plan = Plan::default();
        let rows = self.rows.into_rows();
        let names = if !self.windows && (self.far.is_some() || self.direction == Direction::Upload) { HashMap::new() } else {
            crate::mirror::local_names(self.beside.names().into_iter().chain(rows.iter().map(|row| row.name.clone())))
        };
        let mut remarks = 0;
        let mut remark = |plan: &mut Plan, text: String| {
            remarks += 1;
            if remarks <= REMARKS { plan.remarks.push(text); }
        };
        for row in rows {
            if row.is_dir && !self.folders { plan.left += 1; continue; }
            let mut if_exists = self.if_exists;
            if let Some((session, folder)) = &self.far {
                let to = if self.direction == Direction::Upload { &self.remote_dir } else { folder };
                let name = if self.windows { names.get(&row.name).map_or("", String::as_str) } else { &row.name };
                let target = join_remote(to, name);
                if !plain_name(&row.name) || name.is_empty() { remark(&mut plan, tr!("The name \"{}\" cannot be used on another server.", row.name)); continue; }
                if name != row.name {
                    remark(&mut plan, tr!("Windows cannot store the name {}; it becomes {name}.", row.name, name));
                    if if_exists == IfExists::Overwrite { if_exists = IfExists::Ask; }
                }
                if *session == self.session_id {
                    if target == row.path { remark(&mut plan, tr!("{} is already in this folder.", row.name)); continue; }
                    if row.is_dir && format!("{target}/").starts_with(&format!("{}/", row.path)) { remark(&mut plan, tr!("{} cannot be copied into itself.", row.name)); continue; }
                }
                let (there, remote) = if self.direction == Direction::Upload { (row.path, target) } else { (target, row.path) };
                if plan.jobs.is_empty() { plan.name = row.name; }
                plan.jobs.push(NewJob {
                    session_id: self.session_id, direction: self.direction, local: PathBuf::new(), far: Some(crate::transfers::Far::new(*session, there)), remote, if_exists,
                    paused: self.paused, folder: row.is_dir, size: (!row.is_dir).then_some(row.size), origin: None,
                });
                continue;
            }
            let (local, remote) = match self.direction {
                Direction::Upload => (PathBuf::from(&row.path), join_remote(&self.remote_dir, &row.name)),
                Direction::Download => {
                    // The server chooses this name; it must not lead out of the chosen folder.
                    let Some(name) = names.get(&row.name) else {
                        remark(&mut plan, tr!("Windows cannot store a file with the name \"{}\".", row.name));
                        continue;
                    };
                    if *name != row.name {
                        remark(&mut plan, tr!("Windows cannot store the name {}; it becomes {name}.", row.name, name));
                        // Behind a changed name may be quite another file: that is asked in any case.
                        if if_exists == IfExists::Overwrite { if_exists = IfExists::Ask; }
                    }
                    (self.local_dir.join(name), row.path)
                }
            };
            if plan.jobs.is_empty() { plan.name = row.name; }
            plan.jobs.push(NewJob {
                session_id: self.session_id, direction: self.direction, far: None, local, remote, if_exists,
                paused: self.paused, folder: row.is_dir, size: (!row.is_dir).then_some(row.size), origin: None,
            });
        }
        if remarks > REMARKS { plan.remarks.push(tr!("… and {} more names like that.", group_digits((remarks - REMARKS) as u64))); }
        plan
    }
}

impl Plan {
    /// "report.pdf", or how much it is.
    fn what(&self) -> String {
        let folders = self.jobs.iter().filter(|job| job.folder).count();
        if self.jobs.len() == 1 { self.name.clone() } else { amount(self.jobs.len() - folders, folders) }
    }
}

/// Copy one file with a server that has no place in the queue.
async fn copy_file(fs: &RemoteFilesystem, job: &NewJob) -> Result<(), String> {
    let replace = job.if_exists == IfExists::Overwrite;
    if job.direction == Direction::Upload {
        let source = crate::line_endings::for_upload(&job.local, &job.remote, false).await?;
        let input = tokio::fs::File::open(source.path()).await.map_err(|e| e.to_string())?;
        return fs.upload_from(&job.remote, input, replace).await.map_err(|e| e.to_string());
    }
    let Here { target, exists } = look_here(&job.local)?;
    if !replace && exists { return Err(format!("{} already exists", job.local.display())); }
    // The file that is there stays until the whole new one has arrived.
    let folder = target.parent().ok_or("there is no folder to download into")?;
    let mut new = tempfile::Builder::new();
    new.prefix(".brossh-");
    #[cfg(unix)]
    new.permissions(match target.metadata() { Ok(old) => old.permissions(), Err(_) => std::os::unix::fs::PermissionsExt::from_mode(0o666) });
    let (file, part) = new.tempfile_in(folder).map_err(|e| format!("{}: {e}", folder.display()))?.into_parts();
    let mut output = tokio::fs::File::from_std(file);
    fs.download_to(&job.remote, &mut output).await.map_err(|e| e.to_string())?;
    tokio::io::AsyncWriteExt::flush(&mut output).await.map_err(|e| e.to_string())?;
    // Windows does not rename a file that is open.
    drop(output.into_std().await);
    if replace { part.persist(&target) } else { part.persist_noclobber(&target) }.map_err(|e| format!("{}: {}", target.display(), e.error))
}

impl SftpTab {
    pub(super) fn transfer_selected(&mut self, side: Side) {
        let rows = self.chosen(side);
        self.transfer(side, rows, None);
    }

    #[cfg(test)]
    pub(super) fn transfer_row(&mut self, side: Side, row: Row, folder: Option<String>) { self.transfer(side, vec![row], folder); }

    /// Whether a folder can be copied from this side with everything in it.
    pub(super) fn folders_can_move(&self, side: Side) -> bool {
        if self.pair.toward.is_some() { return true; }
        if self.protocol == "SMB" { side == Side::Remote } else { !self.webdav || self.protocol == "FTPS" }
    }

    /// Copy rows to the other side, or into the given folder there.
    pub(super) fn transfer(&mut self, side: Side, rows: impl Into<Chosen>, folder: Option<String>) {
        let rows = rows.into();
        if self.pair.is_left { return self.hand_over(rows, folder); }
        if side == Side::Remote && self.has_left() { return self.transfer_between(side, rows, folder); }
        let beside = match &rows {
            Chosen::Places(view, _) => view.list().clone(),
            Chosen::Rows(_) => List::Remote(lock(&self.shared).remote.clone()),
        };
        let direction = if side == Side::Local { Direction::Upload } else { Direction::Download };
        let batch = Batch {
            session_id: self.session_id, direction, rows, beside,
            local_dir: folder.as_ref().map(PathBuf::from).unwrap_or_else(|| self.local_dir.clone()),
            remote_dir: folder.unwrap_or_else(|| self.folder_of(Side::Remote)), far: None, windows: false,
            if_exists: self.if_exists[side.index()], paused: self.enqueue_paused[side.index()], folders: self.folders_can_move(side),
        };
        // WebDAV and S3 have no place in the queue, and a folder of a Windows share is first looked through.
        let in_queue = !self.webdav || matches!(self.protocol, "SMB" | "FTPS");
        let ahead = self.protocol == "SMB" && direction == Direction::Download;
        let queue = self.queue.clone();
        let long = batch.size() > INLINE;
        let work = move || {
            let plan = batch.plan();
            let jobs: Vec<NewJob> = plan.jobs.iter().filter(|job| in_queue && !(ahead && job.folder)).cloned().collect();
            let queued = !jobs.is_empty();
            if queued { queue.enqueue_many(jobs); }
            (plan, queued)
        };
        let then = move |tab: &mut SftpTab, (plan, queued): (Plan, bool)| {
            if plan.left > 0 { tab.note(tr("Folders cannot be copied here.")); }
            for remark in &plan.remarks { tab.note(remark.as_str()); }
            if queued || !in_queue && !plan.jobs.is_empty() {
                let verb = match (in_queue, direction) { (false, _) => tr("Transferring"), (_, Direction::Upload) => tr("Queued upload of"), _ => tr("Queued download of") };
                tab.note(format!("{verb} {}.", plan.what()));
            }
            let rest: Vec<NewJob> = plan.jobs.into_iter().filter(|job| !in_queue || ahead && job.folder).collect();
            if in_queue { tab.copy_shared_folders(rest); } else { tab.copy_here(rest); }
        };
        if long { self.elsewhere(work, then); } else { let done = work(); then(self, done); }
    }

    /// Copy rows of one panel to the server in the other one, or into the given folder there.
    pub(super) fn transfer_between(&mut self, from: Side, rows: impl Into<Chosen>, folder: Option<String>) {
        let rows = rows.into();
        if rows.len() == 0 { return; }
        let Some((session, there, name)) = self.left_tab().filter(|tab| tab.connected()).map(|tab| (tab.session_id, tab.folder_of(Side::Remote), tab.server_name())) else {
            return self.note(tr("The server in the left panel is not connected yet."));
        };
        if !self.connected() { return self.note(tr("Not connected.")); }
        let (direction, target) = if from == Side::Local { (Direction::Upload, self.server_name()) } else { (Direction::Download, name) };
        let windows = if from == Side::Local { self.protocol == "SMB" } else { self.left_tab().is_some_and(|tab| tab.protocol == "SMB") };
        let (remote_dir, far) = match (from, folder) {
            (Side::Local, folder) => (folder.unwrap_or_else(|| self.folder_of(Side::Remote)), there),
            (Side::Remote, folder) => (String::new(), folder.unwrap_or(there)),
        };
        let batch = Batch {
            session_id: self.session_id, direction, rows, beside: List::Remote(Arc::default()), local_dir: PathBuf::new(), remote_dir, far: Some((session, far)), windows,
            if_exists: self.if_exists[from.index()], paused: self.enqueue_paused[from.index()], folders: true,
        };
        let queue = self.queue.clone();
        let long = batch.size() > INLINE;
        let work = move || {
            let plan = batch.plan();
            if !plan.jobs.is_empty() { queue.enqueue_many(plan.jobs.clone()); }
            plan
        };
        let then = move |tab: &mut SftpTab, plan: Plan| {
            for remark in &plan.remarks { tab.note(remark.as_str()); }
            if !plan.jobs.is_empty() { tab.note(tr!("Queued the copy of {} to {target}.", plan.what(), target)); }
            else if let Some(remark) = plan.remarks.first() { tab.core.notify(UiEvent::Notice { text: remark.clone(), error: true }); }
        };
        if long { self.elsewhere(work, then); } else { let done = work(); then(self, done); }
    }

    /// Folders of a Windows share are looked through first; then their files are queued.
    #[cfg(feature = "smb")]
    fn copy_shared_folders(&mut self, folders: Vec<NewJob>) {
        for job in folders {
            let name = job.remote.rsplit('/').next().unwrap_or_default().to_owned();
            if !crate::smb_folder::safe_name(&name) {
                self.note(tr("Cannot download a folder with an unsafe name."));
                continue;
            }
            let Some(fs) = lock(&self.shared).client.clone() else { return; };
            let (queue, core, weak) = (self.queue.clone(), self.core.clone(), Arc::downgrade(&self.shared));
            self.note(tr!("Preparing folder download: {name}.", name));
            self.rt.spawn(async move {
                let alive = Arc::new(move || weak.upgrade().is_some_and(|shared| !lock(&shared).closed));
                let result = crate::smb_folder::download(fs, queue, job.session_id, job.remote, job.local, job.if_exists, job.paused, alive).await;
                let (text, error) = match result {
                    Ok((files, skipped)) => (tr!("Queued {files} files; skipped {skipped} links or special entries", files, skipped), false),
                    Err(error) => (tr!("Folder download: {error}", error), true),
                };
                core.notify(UiEvent::Notice { text, error });
            });
        }
    }

    #[cfg(not(feature = "smb"))]
    fn copy_shared_folders(&mut self, _: Vec<NewJob>) {}

    /// Copy files with the connection of this window, a few at a time.
    fn copy_here(&mut self, jobs: Vec<NewJob>) {
        let Some(fs) = lock(&self.shared).client.clone().filter(|_| !jobs.is_empty()) else { return; };
        let (shared, ctx, all) = (self.shared.clone(), self.ctx.clone(), jobs.len());
        self.rt.spawn(async move {
            let failures: Mutex<Vec<String>> = Mutex::default();
            let (fs, shared, ctx, failed) = (&fs, &shared, &ctx, &failures);
            futures::stream::iter(jobs).for_each_concurrent(4, |job| async move {
                if lock(shared).closed { return; }
                match copy_file(fs, &job).await {
                    Ok(()) if job.direction == Direction::Upload => lock(shared).touch(&job.remote),
                    Ok(()) => lock(shared).local_stale = true,
                    Err(error) => lock(failed).push(format!("{}: {error}", job.remote)),
                }
                ctx.request_repaint();
            }).await;
            let failures = failures.into_inner().unwrap_or_else(|e| e.into_inner());
            let text = match failures.first() {
                None => tr!("Transferred {}.", plural(all, "file")),
                Some(first) if all == 1 => tr!("Not transferred: {first}", first),
                Some(first) => tr!("{} of {} were not transferred. {first}", group_digits(failures.len() as u64), plural(all, "file"), first),
            };
            let mut s = lock(shared);
            s.look_now();
            if !failures.is_empty() { s.error = Some(text.clone()); }
            s.answers.push(Box::new(move |tab| tab.note(text)));
            ctx.request_repaint();
        });
    }

    /// Files and folders dropped on the window from outside go to the remote folder.
    pub(super) fn take_dropped(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || self.view != View::Browse || !self.connected() { return; }
        let dropped: Vec<PathBuf> = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files)).iter().map(|file| file.path().to_path_buf()).collect();
        if dropped.is_empty() { return; }
        let folder = self.folder_of(Side::Remote);
        // A slow drive takes its time to say what these are.
        self.elsewhere(move || {
            let all = dropped.len();
            let rows: Vec<Row> = dropped.into_iter().filter_map(|path| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                let meta = std::fs::metadata(&path).ok();
                let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
                Some(Row { name, path: path.display().to_string(), is_dir, size: meta.map_or(0, |m| m.len()), ..Row::default() })
            }).collect();
            (all - rows.len(), rows)
        }, move |tab, (left, rows)| {
            if left > 0 { tab.note(tr!("{left} dropped items cannot be uploaded here.", left)); }
            if !rows.is_empty() { tab.transfer(Side::Local, rows, Some(folder)); }
        });
    }

    pub(super) fn begin_drag(&mut self, side: Side, rows: impl Into<Chosen>) -> String {
        self.drag_rows.clear();
        static NEXT_DRAG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = format!("sftp-{}-{}", self.session_id, NEXT_DRAG.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        self.drag_rows.insert(id.clone(), (side, rows.into()));
        id
    }

    pub(super) fn drop_drag(&mut self, id: &str, target: Side, folder: Option<String>) {
        let Some((source, rows)) = self.drag_rows.remove(id).filter(|(source, _)| *source != target) else { return; };
        self.transfer(source, rows, folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(rows: Vec<Row>, if_exists: IfExists) -> Batch {
        let beside = rows.iter().map(|row| RemoteEntry {
            name: row.name.clone(), path: row.path.clone(),
            stat: RemoteStat { kind: EntryKind::File, size: row.size, permissions: None, modified: None, modified_nanos: None, created: None, owner: None, group: None, uid: None, gid: None },
        }).collect();
        Batch {
            session_id: 7, direction: Direction::Download, rows: rows.into(), beside: List::Remote(Arc::new(beside)),
            local_dir: PathBuf::from("here"), remote_dir: "/srv".into(), far: None, windows: false, if_exists, paused: true, folders: false,
        }
    }

    fn row(name: &str) -> Row { Row { name: name.into(), path: format!("/srv/{name}"), size: 5, ..Row::default() } }

    #[test]
    fn a_name_that_had_to_change_never_replaces_another_file_unasked() {
        let mut rows: Vec<Row> = ["plain.txt", "..\\outside", ".."].map(row).into();
        rows.push(Row { is_dir: true, ..row("folder") });
        let plan = batch(rows, IfExists::Overwrite).plan();
        let jobs: Vec<_> = plan.jobs.iter().map(|job| (job.local.clone(), job.remote.as_str(), job.if_exists, job.size)).collect();
        assert_eq!(jobs[0], (Path::new("here").join("plain.txt"), "/srv/plain.txt", IfExists::Overwrite, Some(5)));
        if cfg!(windows) { assert_eq!(jobs[1], (Path::new("here").join(".._outside"), "/srv/..\\outside", IfExists::Ask, Some(5))); }
        assert!(jobs.iter().all(|job| job.0.parent() == Some(Path::new("here"))), "nothing leads out of the folder");
        assert_eq!(plan.left, 1, "this server cannot copy folders");
        assert!(plan.jobs.iter().all(|job| job.paused && job.session_id == 7));
    }

    #[test]
    fn names_of_one_server_stay_in_the_folder_of_the_other() {
        let mut rows: Vec<Row> = ["plain.txt", "..\\outside", "..", "a\\x2dunit.device"].map(row).into();
        rows.push(Row { path: "/x/../etc".into(), name: "../etc".into(), ..Row::default() });
        rows.push(Row { is_dir: true, ..row("folder") });
        let to = |session, folder: &str, rows: &[Row]| {
            let batch = Batch { far: Some((session, folder.into())), folders: true, ..batch(rows.to_vec(), IfExists::Ask) };
            let plan = batch.plan();
            (plan.jobs.iter().map(|job| job.far.clone().unwrap().path).collect::<Vec<_>>(), plan.remarks)
        };
        let (paths, remarks) = to(8, "/srv", &rows);
        assert_eq!(paths, ["/srv/plain.txt", "/srv/a\\x2dunit.device", "/srv/folder"]);
        assert_eq!(remarks.len(), 3);
        // Two folders of one server.
        let (paths, remarks) = to(7, "/srv/folder", &[row("plain.txt"), Row { is_dir: true, ..row("folder") }]);
        assert_eq!(paths, ["/srv/folder/plain.txt"]);
        assert_eq!(remarks, ["folder cannot be copied into itself."]);
        assert_eq!(to(7, "/srv", &[row("plain.txt")]), (vec![], vec!["plain.txt is already in this folder.".to_owned()]));
    }

    #[test]
    fn many_changed_names_do_not_flood_the_log() {
        let rows = (0..500).map(|n| row(&format!("api:{n}.log"))).collect();
        let plan = batch(rows, IfExists::Ask).plan();
        assert_eq!((plan.jobs.len(), plan.what().as_str()), (500, "500 files"));
        if cfg!(windows) {
            assert_eq!(plan.remarks.len(), REMARKS + 1);
            assert_eq!(plan.remarks.last().unwrap(), "… and 480 more names like that.");
        }
    }
}

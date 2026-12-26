//! Deleting files and folders, also folders with everything in them. What will
//! go is counted first and shown; links are removed and never followed.

use crate::automation::Area as _;
use crate::i18n::tr;
use super::background::{busy, deepest_first, walk, Progress};
use super::*;
use crate::junctions::Gone;
use futures::{StreamExt, TryStreamExt};

/// Names one deletion may touch.
const LIMIT: usize = 200_000;

/// What a deletion would remove.
#[derive(Debug, Clone, Default)]
pub(super) struct Found {
    pub files: usize,
    pub folders: usize,
    pub bytes: u64,
    /// Chosen items that only lead to something else.
    links: usize,
    /// Every path, and whether it is a folder.
    entries: Vec<(String, bool)>,
}

type Counted = Arc<Mutex<Option<Result<Found, String>>>>;

pub(super) struct Deletion {
    pub side: Side,
    rows: Vec<Row>,
    found: Counted,
    /// How much was found so far.
    counting: Arc<Progress>,
    pub focus: bool,
}

/// Nobody wants to know any more what is in the folders.
impl Drop for Deletion {
    fn drop(&mut self) { self.counting.stop(); }
}

impl Deletion {
    pub fn new(tab: &SftpTab, side: Side, rows: Vec<Row>) -> Self {
        let found: Counted = Arc::default();
        let counting = Arc::new(Progress::new(tr("Counting what is in it"), 0));
        let (slot, ctx, items, count) = (found.clone(), tab.ctx.clone(), rows.clone(), counting.clone());
        let at_once = tab.lists_at_once();
        if !rows.iter().any(|r| r.is_dir) {
            *lock(&found) = Some(Ok(Found {
                files: rows.len(), folders: 0, bytes: rows.iter().map(|r| r.size).sum(),
                links: rows.iter().filter(|r| r.stat.as_ref().is_some_and(|s| s.kind == EntryKind::Symlink)).count(),
                entries: rows.iter().map(|r| (r.path.clone(), false)).collect(),
            }));
        } else {
            let fs = lock(&tab.shared).client.clone();
            tab.rt.spawn(async move {
                let result = match (side, fs) {
                    (Side::Remote, Some(fs)) => count_remote(&fs, &items, at_once, &count).await,
                    (Side::Remote, None) => Err("not connected".into()),
                    (Side::Local, _) => tokio::task::spawn_blocking(move || count_local(&items, &count)).await.map_err(|e| e.to_string()).and_then(|r| r),
                };
                *lock(&slot) = Some(result);
                ctx.request_repaint();
            });
        }
        Self { side, rows, found, counting, focus: true }
    }

    /// The question, and why it cannot be answered with yes yet.
    pub fn question(&self) -> (String, Option<String>) {
        let what = match &self.rows[..] {
            [row] if row.is_dir => tr!("the folder {}", row.path),
            [row] => tr!("the file {}", row.path),
            rows => { let folders = rows.iter().filter(|r| r.is_dir).count(); amount(rows.len() - folders, folders) }
        };
        match &*lock(&self.found) {
            None => (tr!("Delete {what}?", what), Some(self.counting.line())),
            Some(Err(e)) => (tr!("Delete {what}?", what), Some(tr!("The folder could not be read: {e}", e))),
            Some(Ok(found)) => {
                let links = match (found.links, self.rows.len()) {
                    (0, _) => String::new(),
                    (1, 1) => tr(" It is only a link, and what it leads to stays.").into(),
                    (1, _) => tr(" One of them is only a link, and what it leads to stays.").into(),
                    (links, _) => tr!(" {links} of them are only links, and what they lead to stays.", links),
                };
                if found.files + found.folders == self.rows.len() {
                    let empty = if self.rows.len() == 1 && self.rows[0].is_dir && found.links == 0 { tr(" It is empty.") } else { "" };
                    (tr!("Delete {what}?{empty}{links}", what, empty, links), None)
                } else {
                    (tr!("Delete {what} with everything in {}? {}, {}, {}.{links}", if self.rows.len() == 1 { tr("it") } else { tr("them") }, plural(found.files, "file"), plural(found.folders, "folder"), crate::widgets::human_size(found.bytes), what, links), None)
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, protected: Option<&str>) -> Option<bool> {
        let t = Tokens::get(ui.ctx());
        let focus_cancel = std::mem::take(&mut self.focus);
        // Enter must not delete anything.
        let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let (question, blocked) = self.question();
        ui.add(egui::Label::new(question).wrap());
        if self.rows.len() > 1 {
            egui::ScrollArea::vertical().id_salt("delete-names").max_height(120.0).show(ui, |ui| {
                for row in self.rows.iter().take(200) { ui.weak(if row.is_dir { format!("{}/", row.name) } else { row.name.clone() }); }
                if self.rows.len() > 200 { ui.weak(tr!("… and {} more", self.rows.len() - 200)); }
            }).anchor(ui, "delete.list");
        }
        if let Some(why) = &blocked {
            let counting = lock(&self.found).is_none();
            ui.horizontal(|ui| {
                if counting { busy(ui); }
                ui.add(egui::Label::new(RichText::new(crate::i18n::shown(why)).weak()).wrap());
            });
        }
        else if self.side == Side::Local && cfg!(windows) { ui.weak(tr("It goes to the Recycle Bin, if this drive has one.")); }
        else { crate::automation::problem(&ui.colored_label(t.warning, tr("Deleted files cannot be brought back."))); }
        if let Some(name) = protected.filter(|_| self.side == Side::Remote) { crate::widgets::protected_line(ui, name); }
        let button = crate::dialogs::danger(ui, crate::icons::TRASH, tr("Delete"));
        let (delete, cancel) = crate::dialogs::confirm(ui, button, blocked.is_none() && !enter);
        if focus_cancel { cancel.request_focus(); }
        if cancel.clicked() || enter { return Some(false); }
        delete.on_disabled_hover_text(blocked.unwrap_or_default()).clicked().then_some(true)
    }

    fn entries(&self) -> Vec<(String, bool)> {
        lock(&self.found).as_mut().and_then(|found| found.as_mut().ok()).map(|found| std::mem::take(&mut found.entries)).unwrap_or_default()
    }
}

async fn count_remote(fs: &RemoteFilesystem, rows: &[Row], at_once: usize, progress: &Progress) -> Result<Found, String> {
    let mut found = Found::default();
    let mut open: Vec<String> = Vec::new();
    // A link to a folder is only a link, and what the list shows as a folder may be one by now.
    let listed: Vec<_> = rows.iter().map(|row| {
        let link = row.stat.as_ref().is_some_and(|s| s.kind == EntryKind::Symlink);
        (row.path.clone(), row.is_dir && !link, link)
    }).collect();
    let kinds: Vec<(bool, bool)> = futures::stream::iter(listed).map(|(path, folder, link)| async move {
        let RemoteFilesystem::Sftp(client, _) = fs else { return Ok((folder, link)); };
        if !folder { return Ok((false, link)); }
        let (now, junction) = futures::join!(client.lstat(&path), client.is_junction(&path));
        let now = now.map_err(|e| format!("{path}: {e}"))?;
        Ok::<_, String>((now.is_dir(), junction || now.kind == EntryKind::Symlink))
    }).buffered(at_once).try_collect().await?;
    for (row, (folder, link)) in rows.iter().zip(kinds) {
        found.add(row.path.clone(), folder, row.size);
        found.links += usize::from(link);
        if folder && !link { open.push(row.path.clone()); }
    }
    walk(fs, open, at_once, progress, |list| {
        progress.add(list.len() as u64);
        for entry in list { found.add(entry.path, entry.stat.kind == EntryKind::Directory, entry.stat.size); }
        if found.entries.len() > LIMIT { return Err(format!("more than {} names; use the terminal for this", group_digits(LIMIT as u64))); }
        Ok(())
    }).await?;
    Ok(found)
}

fn count_local(rows: &[Row], progress: &Progress) -> Result<Found, String> {
    let mut found = Found::default();
    let mut open: Vec<PathBuf> = Vec::new();
    let look = |path: PathBuf, chosen: bool, found: &mut Found, open: &mut Vec<PathBuf>| -> Result<(), String> {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if chosen { found.links += usize::from(meta.is_symlink()); }
        found.add(path.display().to_string(), meta.is_dir(), meta.len());
        progress.add(1);
        if meta.is_dir() { open.push(path); }
        if found.entries.len() > LIMIT { return Err("too many names; use Explorer for this".into()); }
        if progress.stopped() { return Err("stopped".into()); }
        Ok(())
    };
    for row in rows { look(PathBuf::from(&row.path), true, &mut found, &mut open)?; }
    while let Some(path) = open.pop() {
        for entry in std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
            look(entry.map_err(|e| e.to_string())?.path(), false, &mut found, &mut open)?;
        }
    }
    Ok(found)
}

impl Found {
    fn add(&mut self, path: String, folder: bool, size: u64) {
        if folder { self.folders += 1; } else { self.files += 1; self.bytes += size; }
        self.entries.push((path, folder));
    }
}

/// Files first, all together; then the folders, which are empty by then, from the deepest one up.
/// `strict` servers delete a folder only if it is empty.
async fn delete_remote(fs: Arc<RemoteFilesystem>, mut entries: Vec<(String, bool)>, at_once: usize, strict: bool, progress: Arc<Progress>) -> Result<(), String> {
    let all = entries.len();
    let failures: Mutex<Vec<String>> = Mutex::default();
    if strict {
        let folders: Vec<_> = entries.iter().filter(|(_, folder)| *folder).map(|(path, _)| path.clone()).collect();
        let (fs, progress) = (&fs, &progress);
        let gone = Gone::from(folders, at_once, |path| async move { !progress.stopped() && fs.remove_dir(&path).await.is_ok() }).await;
        entries.retain(|(path, _)| !gone.holds(path));
        progress.add((all - entries.len()) as u64);
    }
    let (folders, files): (Vec<_>, Vec<_>) = entries.into_iter().partition(|(_, folder)| *folder);
    for step in std::iter::once(files).chain(deepest_first(folders, |(path, _)| path)) {
        // A folder that still holds something cannot be deleted.
        if !lock(&failures).is_empty() || progress.stopped() { break; }
        let (fs, failures, progress) = (&fs, &failures, &progress);
        futures::stream::iter(step).for_each_concurrent(at_once, |(path, folder)| async move {
            if progress.stopped() { return; }
            match if folder { fs.remove_dir(&path).await } else { fs.remove_file(&path).await } {
                Ok(()) => progress.add(1),
                // For a Windows server a link to a folder is a folder.
                Err(_) if strict && !folder && fs.remove_dir(&path).await.is_ok() => progress.add(1),
                Err(e) => lock(failures).push(format!("{path}: {e}")),
            }
        }).await;
    }
    let failures = failures.into_inner().unwrap_or_else(|e| e.into_inner());
    match failures.len() {
        0 if progress.done() < all as u64 => Err(tr!("Deleting was stopped: {} of {} are gone.", group_digits(progress.done()), plural(all, "item"))),
        0 => Ok(()),
        1 => Err(tr!("Not deleted: {}", failures[0])),
        n => Err(tr!("{} were not deleted. {}", plural(n, "item"), failures[0])),
    }
}

fn delete_local(rows: &[Row]) -> Result<(), String> {
    // Tests must not fill the Recycle Bin of whoever runs them.
    #[cfg(all(windows, not(test)))]
    {
        let paths: Vec<PathBuf> = rows.iter().map(|row| PathBuf::from(&row.path)).collect();
        platform::shell::recycle(&paths).map_err(|e| tr!("Not deleted: {}", e))
    }
    #[cfg(not(all(windows, not(test))))]
    {
        for row in rows {
            let path = Path::new(&row.path);
            if row.is_dir { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }.map_err(|e| format!("{}: {e}", row.path))?;
        }
        Ok(())
    }
}

impl SftpTab {
    /// How many folders this server lists at the same time. An FTP server needs a connection for each.
    pub(super) fn lists_at_once(&self) -> usize { match self.protocol { "SFTP" => 16, "FTPS" => 4, _ => 1 } }

    /// How many small changes this server takes at the same time.
    pub(super) fn changes_at_once(&self) -> usize { match self.protocol { "SFTP" => 64, "FTPS" => 8, _ => 1 } }

    pub(super) fn delete_now(&mut self, deletion: &Deletion) {
        let paths: Vec<String> = deletion.rows.iter().map(|row| row.path.clone()).collect();
        self.panes[deletion.side.index()].selected = None;
        match deletion.side {
            Side::Remote => {
                let (entries, at_once, strict) = (deletion.entries(), self.changes_at_once(), matches!(self.protocol, "SFTP" | "FTPS"));
                self.note(tr!("Deleting {}…", plural(entries.len(), "item")));
                let progress = self.show_work(Progress::new(tr("Deleting"), entries.len() as u64));
                self.remote_work(paths, move |fs| delete_remote(fs, entries, at_once, strict, progress));
            }
            Side::Local => {
                self.note(tr!("Deleting {}…", plural(paths.len(), "item")));
                let progress = self.show_work(Progress::new(tr!("Deleting {}", plural(paths.len(), "item")), 0).unstoppable());
                let (rows, shared, ctx, core) = (deletion.rows.clone(), self.shared.clone(), self.ctx.clone(), self.core.clone());
                self.rt.spawn_blocking(move || {
                    if let Err(e) = delete_local(&rows) { core.error(e); }
                    drop(progress);
                    lock(&shared).changed_here();
                    ctx.request_repaint();
                });
            }
        }
    }
}

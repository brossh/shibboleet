use crate::i18n::{mark, tr};
use super::background::{busy, deepest_first, walk, Progress};
use super::*;
use futures::{StreamExt, TryStreamExt};
use std::collections::{BTreeSet, HashMap};

/// Names one change may touch.
const LIMIT: usize = 200_000;
const NO_MODE: &str = mark("The server did not report Unix permissions.");

impl SftpTab {
    pub(super) fn can_change_permissions(&self, side: Side) -> bool {
        match side {
            Side::Local => cfg!(unix),
            Side::Remote => lock(&self.shared)
                .client
                .as_ref()
                .is_some_and(|fs| fs.supports_permissions()),
        }
    }
    pub(super) fn permissions_dialog(&mut self, side: Side, rows: Vec<Row>) {
        let rows: Vec<Row> = rows.into_iter().filter(|r| r.stat.as_ref().is_none_or(|s| s.kind != EntryKind::Symlink)).collect();
        if self.can_change_permissions(side) && !rows.is_empty() {
            self.dialog = Some(Dialog::Permissions(Editor::new(self, side, rows)));
        }
    }
}

pub(super) fn parse_mode(text: &str) -> Result<u32, &'static str> {
    let text = text.trim();
    if !(3..=4).contains(&text.len()) || !text.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return Err("Enter 3 or 4 octal digits, for example 0644 or 0755.");
    }
    u32::from_str_radix(text, 8).map_err(|_| "Invalid permission mode.")
}

/// Which bits to switch on and which to switch off; every other bit stays as it is in each file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Change { on: u32, off: u32 }

impl Change {
    fn between(before: u32, after: u32) -> Self { Self { on: after & !before, off: before & !after } }

    fn apply(self, mode: u32) -> u32 { mode & 0o7777 & !self.off | self.on }

    /// For something inside a chosen folder: a file that cannot be run does not become a program.
    fn inside(self, mode: u32, folder: bool) -> u32 {
        let on = if folder || mode & 0o111 != 0 { self.on } else { self.on & !0o111 };
        Self { on, ..self }.apply(mode)
    }

    fn is_none(self) -> bool { self.on == 0 && self.off == 0 }

    fn set(&mut self, mask: u32, on: bool) {
        if on { self.on |= mask; self.off &= !mask; } else { self.off |= mask; self.on &= !mask; }
    }
}

type Loaded = Arc<Mutex<Option<Result<Vec<u32>, String>>>>;
type Saved = Arc<Mutex<Option<Result<usize, String>>>>;

pub(super) struct Editor {
    pub side: Side,
    rows: Vec<Row>,
    /// Octal digits of a single item.
    input: Option<String>,
    /// For several items.
    change: Change,
    inside: bool,
    load: Loaded,
    save: Option<(Saved, Arc<Progress>)>,
    /// How many files and how many folders the server takes on at the same time.
    at_once: (usize, usize),
    rt: tokio::runtime::Handle,
    ctx: egui::Context,
    shared: std::sync::Weak<Mutex<Shared>>,
    fs: Option<Arc<RemoteFilesystem>>,
}

/// Closed in the middle of a long change, the window shows how far that is.
impl Drop for Editor {
    fn drop(&mut self) {
        let Some((_, progress)) = self.save.as_ref().filter(|(slot, _)| lock(slot).is_none()) else { return; };
        if let Some(shared) = self.shared.upgrade() { lock(&shared).works.push(Arc::downgrade(progress)); }
    }
}

fn outcome(saved: Result<usize, String>) -> String {
    match saved {
        Ok(0) => tr("The permissions were already like this.").into(),
        Ok(1) => tr("Permissions updated.").into(),
        Ok(count) => tr!("Permissions of {} items updated.", group_digits(count as u64)),
        Err(e) => e,
    }
}

async fn mode_of(side: Side, fs: Option<&RemoteFilesystem>, path: &str, mode: Option<u32>) -> Result<u32, String> {
    if side == Side::Local {
        let path = path.to_owned();
        return tokio::task::spawn_blocking(move || local_mode(&path, mode)).await.map_err(|e| e.to_string())?;
    }
    let fs = fs.ok_or("Not connected.")?;
    if !fs.supports_permissions() { return Err("Unix permissions require SFTP or FTP.".into()); }
    match mode {
        Some(mode) => fs.set_permissions(path, mode).await.map(|()| mode).map_err(|e| e.to_string()),
        None => fs.stat(path).await.map_err(|e| e.to_string())?.permissions.map(|mode| mode & 0o7777)
            .ok_or_else(|| tr(NO_MODE).into()),
    }
}

/// The modes of items as they are now, whatever a list from before says.
async fn modes_now(side: Side, fs: Option<&RemoteFilesystem>, paths: Vec<String>, at_once: usize) -> Result<Vec<u32>, String> {
    if let (Side::Remote, Some(ftp @ RemoteFilesystem::Ftp(_)), Some(first)) = (side, fs, paths.first()) {
        // Some FTP servers tell them only in their lists.
        if ftp.stat(first).await.is_ok_and(|stat| stat.permissions.is_none()) { return listed_modes(ftp, &paths).await; }
    }
    futures::stream::iter(paths).map(|path| async move { mode_of(side, fs, &path, None).await.map_err(|e| format!("{path}: {e}")) })
        .buffered(at_once).try_collect().await
}

async fn listed_modes(fs: &RemoteFilesystem, paths: &[String]) -> Result<Vec<u32>, String> {
    let mut modes = HashMap::new();
    // Normally all of them are in one folder.
    for folder in paths.iter().map(|path| parent_remote(path)).collect::<BTreeSet<_>>() {
        let list = fs.list_dir(&folder).await.map_err(|e| format!("{folder}: {e}"))?;
        modes.extend(list.into_iter().map(|entry| (entry.path, entry.stat.permissions)));
    }
    paths.iter().map(|path| match modes.get(path) {
        Some(Some(mode)) => Ok(mode & 0o7777),
        None if path != "/" => Err(format!("{path}: it is not there any more")),
        _ => Err(format!("{path}: {NO_MODE}")),
    }).collect()
}

/// Everything in a folder with its mode; links are left out.
async fn inside_of(fs: &RemoteFilesystem, root: &str, at_once: usize, progress: &Progress) -> Result<Vec<(String, u32, bool)>, String> {
    let mut found = Vec::new();
    walk(fs, vec![root.to_owned()], at_once, progress, |list| {
        for entry in list {
            let folder = entry.stat.kind == EntryKind::Directory;
            if !folder && entry.stat.kind != EntryKind::File { continue; }
            if let Some(mode) = entry.stat.permissions { found.push((entry.path, mode & 0o7777, folder)); }
        }
        if found.len() > LIMIT { return Err("The folder holds too many names; use chmod in the terminal.".into()); }
        Ok(())
    }).await?;
    Ok(found)
}

/// Give each of these its new mode, many at the same time.
async fn set_all(side: Side, fs: Option<&RemoteFilesystem>, items: Vec<(String, u32)>, at_once: usize, progress: &Progress) -> Result<(), String> {
    futures::stream::iter(items).map(Ok).try_for_each_concurrent(at_once, |(path, mode)| async move {
        if progress.stopped() { return Err("Stopped".to_owned()); }
        mode_of(side, fs, &path, Some(mode)).await.map_err(|e| format!("{path}: {e}"))?;
        progress.add(1);
        Ok(())
    }).await
}

impl Editor {
    pub fn new(tab: &SftpTab, side: Side, rows: Vec<Row>) -> Self {
        let listed = |row: &Row| Some(row.stat.as_ref()?.permissions? & 0o7777);
        // The list on screen shows the modes of many files; that of a single one is asked for, to be sure.
        let listed: Option<Vec<u32>> = if rows.len() < 2 { None } else { rows.iter().map(listed).collect() };
        let editor = Self {
            side, rows, input: None, change: Change::default(), inside: false, load: Arc::new(Mutex::new(listed.map(Ok))), save: None,
            at_once: (tab.changes_at_once(), tab.lists_at_once()),
            rt: tab.rt.clone(), ctx: tab.ctx.clone(), shared: Arc::downgrade(&tab.shared), fs: lock(&tab.shared).client.clone(),
        };
        if lock(&editor.load).is_some() { return editor; }
        let (slot, fs, ctx, at_once, paths) = (editor.load.clone(), editor.fs.clone(), editor.ctx.clone(), editor.at_once.0, editor.paths());
        editor.rt.spawn(async move {
            let modes = modes_now(side, fs.as_deref(), paths, at_once).await;
            *lock(&slot) = Some(modes);
            ctx.request_repaint();
        });
        editor
    }

    fn paths(&self) -> Vec<String> { self.rows.iter().map(|r| r.path.clone()).collect() }

    fn saved(&self) -> Option<Result<usize, String>> { self.save.as_ref().and_then(|(slot, _)| lock(slot).clone()) }

    pub fn summary(&self) -> String { self.saved().map_or(tr("Permissions updated.").into(), outcome) }

    fn save(&mut self, modes: Vec<u32>, change: Change, exact: Option<u32>) {
        let slot: Saved = Arc::default();
        let progress = Arc::new(Progress::new(tr("Changing the permissions"), 0));
        self.save = Some((slot.clone(), progress.clone()));
        let (side, fs, ctx, inside, (at_once, lists)) = (self.side, self.fs.clone(), self.ctx.clone(), self.inside, self.at_once);
        let (shared, paths) = (self.shared.clone(), self.paths());
        let mut chosen: Vec<_> = self.rows.iter().zip(modes).map(|(r, mode)| (r.path.clone(), mode, r.is_dir)).collect();
        self.rt.spawn(async move {
            let result = async {
                let fs = fs.as_deref();
                // Several get back what they had besides this change, and that may be less than the list shows.
                if exact.is_none() {
                    let now = modes_now(side, fs, paths.clone(), at_once).await?;
                    for (item, mode) in chosen.iter_mut().zip(now) { item.1 = mode; }
                }
                // What is inside goes first, and folders after what they hold: one may become closed by this very change.
                let (mut files, mut folders) = (Vec::new(), Vec::new());
                if let Some(fs) = fs.filter(|_| inside) {
                    for (root, _, _) in chosen.iter().filter(|item| item.2) {
                        for (path, mode, folder) in inside_of(fs, root, lists, &progress).await? {
                            let after = change.inside(mode, folder);
                            if after != mode { if folder { folders.push((path, after)); } else { files.push((path, after)); } }
                        }
                    }
                }
                let chosen: Vec<_> = chosen.into_iter().map(|(path, mode, _)| (path, exact.unwrap_or_else(|| change.apply(mode)), mode))
                    .filter(|(_, after, mode)| after != mode).map(|(path, after, _)| (path, after)).collect();
                progress.expect((files.len() + folders.len() + chosen.len()) as u64);
                for step in std::iter::once(files).chain(deepest_first(folders, |(path, _)| path)).chain([chosen]) {
                    set_all(side, fs, step, at_once, &progress).await?;
                }
                Ok(progress.done() as usize)
            }.await;
            let result = result.map_err(|e: String| tr!("{}. {} were changed before that.", e.trim_end_matches('.'), plural(progress.done() as usize, "item")));
            // Also what stands in lists of other folders has changed.
            if let Some(shared) = shared.upgrade().filter(|_| side == Side::Remote) {
                let mut s = lock(&shared);
                for path in &paths { s.touch(path); }
            }
            *lock(&slot) = Some(result.clone());
            // With the dialog closed nobody else would tell how it went.
            if let Some(shared) = shared.upgrade().filter(|_| Arc::strong_count(&slot) == 1) {
                lock(&shared).answers.push(Box::new(move |tab| { tab.note(outcome(result)); tab.refresh(side); }));
            }
            ctx.request_repaint();
        });
    }

    /// None: continue; false: cancel; true: saved and the pane needs refreshing.
    pub fn ui(&mut self, ui: &mut Ui) -> Option<bool> {
        let t = Tokens::get(ui.ctx());
        let single = self.rows.len() == 1;
        if single { ui.add(egui::Label::new(RichText::new(&self.rows[0].path).monospace()).wrap()); }
        else { ui.label(tr!("{n} item" | "{n} items" % self.rows.len())); }
        let loaded = lock(&self.load).clone();
        let modes = match loaded {
            Some(Ok(modes)) => modes,
            Some(Err(error)) => { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error))); Vec::new() }
            None => {
                ui.horizontal(|ui| { busy(ui); ui.label(tr("Reading permissions…")); });
                Vec::new()
            }
        };
        let saving = self.save.as_ref().filter(|(slot, _)| lock(slot).is_none()).map(|(_, progress)| progress.clone());
        match self.saved() {
            Some(Ok(_)) => return Some(true),
            Some(Err(error)) => { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error))); }
            None => {}
        }
        // The mode of one item, or the bits all or some of the items have.
        let mut exact = None;
        let mut valid = !modes.is_empty();
        ui.add_enabled_ui(saving.is_none() && valid, |ui| {
            let Some(first) = modes.first().copied() else { return; };
            let (mut all, mut any) = (modes.iter().fold(0o7777, |a, m| a & m), modes.iter().fold(0, |a, m| a | m));
            if single {
                let input = self.input.get_or_insert_with(|| format!("{first:04o}"));
                crate::dialogs::field(ui, tr("Octal mode"), |ui, label| crate::automation::field(ui.text_edit_singleline(input), "permissions.octal").labelled_by(label));
                match parse_mode(input) {
                    Err(error) => { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(error))); valid = false; return; }
                    Ok(mode) => { self.change = Change::between(first, mode); }
                }
            }
            all = self.change.apply(all);
            any = self.change.apply(any);
            let mut change = self.change;
            let mut bit = |ui: &mut Ui, mask: u32, text: &str, name: String| {
                let (mut on, mixed) = (all & mask != 0, all & mask != any & mask);
                let response = crate::classic::mixed_checkbox(ui, &mut on, mixed, text);
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), on, name.clone()));
            crate::automation::mark(&response, &format!("permissions.bit_{mask:o}"));
                if response.changed() { change.set(mask, on); }
                if mixed { response.on_hover_text(tr("Some of the items have this right. Left alone unless you click.")); }
            };
            egui::Grid::new("unix-permissions").spacing([16.0, 4.0]).show(ui, |ui| {
                ui.label("");
                for label in [tr("Read"), tr("Write"), tr("Execute")] { ui.label(label); }
                ui.end_row();
                for (who, shift) in [(tr("Owner"), 6), (tr("Group"), 3), (tr("Others"), 0)] {
                    ui.label(who);
                    for (action, value) in [("read", 4), ("write", 2), ("execute", 1)] { bit(ui, value << shift, "", format!("{who} {action}")); }
                    ui.end_row();
                }
            });
            ui.horizontal(|ui| {
                for (label, mask) in [("setuid", 0o4000), ("setgid", 0o2000), ("sticky", 0o1000)] { bit(ui, mask, label, label.into()); }
            });
            if single {
                // A bit switched on and off again is no change.
                let mode = change.apply(first);
                if change != self.change { self.input = Some(format!("{mode:04o}")); }
                self.change = Change::between(first, mode);
                exact = Some(mode);
                ui.label(super::view::mode_string(mode));
            } else {
                self.change = change;
                ui.weak(tr("Only the rights you click change; the others stay as they are in each item."));
            }
        });
        if self.side == Side::Remote && self.rows.iter().any(|r| r.is_dir) {
            crate::automation::check(crate::classic::checkbox(ui, &mut self.inside, tr("Also everything inside the folder")), "sftp_ui.permissions.inside");
            if self.inside { ui.weak(tr("The same rights are added and removed inside, nothing else. “Execute” goes to folders and to files that can already be run.")); }
        }
        let mut choice = None;
        if let Some(progress) = &saving { ui.horizontal(|ui| { busy(ui); ui.label(progress.line()); }); }
        crate::dialogs::footer(ui, |ui| {
            let nothing = self.change.is_none() && (!single || self.inside);
            if crate::automation::named(ui.add_enabled(valid && saving.is_none() && !nothing, crate::dialogs::primary(ui, crate::icons::SHIELD, tr("Apply permissions"))), "sftp_ui.permissions.apply_permissions")
                .on_disabled_hover_text(if nothing { tr("Change a right first.") } else { tr("Not ready.") }).clicked() {
                let change = self.change;
                self.save(modes, change, exact);
            }
            match &saving {
                Some(progress) => if crate::automation::named(ui.add_enabled(!progress.stopped(), crate::dialogs::secondary(tr("Stop"))), "sftp_ui.permissions.stop").clicked() { progress.stop(); },
                // Some of it may be changed even if not all of it could be.
                None => if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Cancel"))), "sftp_ui.permissions.cancel").clicked() { choice = Some(self.save.is_some()); },
            }
        });
        choice
    }
}

fn local_mode(path: &str, mode: Option<u32>) -> Result<u32, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if metadata.file_type().is_symlink() || !(metadata.is_file() || metadata.is_dir()) {
            return Err("Select a regular file or folder; symbolic links are not changed.".into());
        }
        if let Some(mode) = mode {
            if mode & !0o7777 != 0 {
                return Err("Invalid permission mode.".into());
            }
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                .map_err(|e| e.to_string())?;
            Ok(mode)
        } else {
            Ok(metadata.permissions().mode() & 0o7777)
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Err("Unix permissions are unavailable on this platform.".into())
    }
}

#[cfg(test)]
mod change_tests {
    use super::Change;

    #[test]
    fn only_the_difference_is_applied() {
        let change = Change::between(0o755, 0o775);
        assert_eq!(change, Change { on: 0o020, off: 0 });
        assert_eq!([0o640, 0o600, 0o775].map(|m| change.apply(m)), [0o660, 0o620, 0o775]);
        // Folders get "execute", plain files inside them do not.
        let open = Change { on: 0o055, off: 0 };
        assert_eq!((open.inside(0o700, true), open.inside(0o600, false), open.inside(0o700, false)), (0o755, 0o644, 0o755));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn octal_modes_are_strict_and_keep_special_bits() {
        for (text, mode) in [
            ("0000", 0),
            ("644", 0o644),
            ("4755", 0o4755),
            (" 1777 ", 0o1777),
        ] {
            assert_eq!(parse_mode(text), Ok(mode));
        }
        for text in ["", "64", "888", "10000", "-755", "0o644", "7 55"] {
            assert!(parse_mode(text).is_err());
        }
    }
    #[cfg(unix)]
    #[test]
    fn local_permissions_preserve_content_and_refuse_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, b"unchanged").unwrap();
        let file = file.to_str().unwrap();
        assert_eq!(local_mode(file, Some(0o640)), Ok(0o640));
        assert_eq!(local_mode(file, None), Ok(0o640));
        assert_eq!(std::fs::read(file).unwrap(), b"unchanged");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(file, &link).unwrap();
        assert!(local_mode(link.to_str().unwrap(), Some(0o777)).is_err());
        assert_eq!(local_mode(file, None), Ok(0o640));
    }
}

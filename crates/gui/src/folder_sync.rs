//! Keep a folder on the server up to date with a folder on this computer.
//!
//! Files that change here after the start are uploaded. Nothing is ever deleted on the
//! server, and a file that somebody changed there is not overwritten without asking.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use ssh_transport::{EntryKind, RemoteStat, SftpClient, SshSession};
use tokio_util::sync::CancellationToken;

use crate::core::lock;

pub const DEFAULT_SKIP: &str = ".git, .svn, node_modules, __pycache__, *.tmp, *.swp, *~, ~$*, .DS_Store, Thumbs.db";
const MOST_FILES: usize = 50_000;

/// Whether the folder is a whole drive or holds the home folder: everything
/// personal below it, keys included, would go to the server.
pub fn holds_home(local: &Path) -> bool {
    let home = platform::dirs::home();
    let full = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let local = full(local);
    local.parent().is_none() || home.is_some_and(|home| full(&home).starts_with(&local))
}

/// How long a file that could not be uploaded waits for the next attempt.
const RETRY: Duration = Duration::from_secs(10);
#[cfg(not(test))]
const POLL: Duration = Duration::from_millis(1500);
#[cfg(test)]
const POLL: Duration = Duration::from_millis(40);

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub uploaded: u64,
    pub last: Option<(String, chrono::DateTime<chrono::Local>)>,
    pub busy: Option<String>,
    /// Files that somebody changed on the server; they wait for a decision.
    pub conflicts: BTreeSet<String>,
    pub errors: BTreeMap<String, String>,
    /// Watching ended by itself.
    pub ended: Option<String>,
}

pub struct FolderSync {
    pub local: PathBuf,
    pub remote: String,
    status: Arc<Mutex<Status>>,
    forced: Arc<Mutex<BTreeSet<String>>>,
    stop: CancellationToken,
}

impl Drop for FolderSync {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

type Stamp = (u64, Option<SystemTime>);
type RemoteStamp = (u64, Option<u32>);

fn remote_stamp(stat: &RemoteStat) -> RemoteStamp {
    (stat.size, stat.modified)
}

/// `*` at either end of a pattern stands for anything; case does not matter on Windows.
fn skipped(name: &str, patterns: &[String]) -> bool {
    let name = name.to_lowercase();
    patterns.iter().any(|pattern| match (pattern.strip_prefix('*'), pattern.strip_suffix('*')) {
        (Some(end), _) if !end.contains('*') => name.ends_with(end),
        (_, Some(start)) if !start.contains('*') => name.starts_with(start),
        _ => name == *pattern,
    })
}

fn patterns(text: &str) -> Vec<String> {
    text.split(',').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect()
}

/// The files under `root` by their path with `/`, without links and skipped names.
fn scan(root: &Path, skip: &[String]) -> Result<HashMap<String, Stamp>, String> {
    let mut files = HashMap::new();
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = folders.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if rel.is_empty() => return Err(format!("{}: {e}", dir.display())),
            // The folder went away between two looks.
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue; };
            if skipped(&name, skip) { continue; }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue; };
            let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if meta.is_dir() {
                folders.push((entry.path(), path));
            } else if meta.is_file() {
                files.insert(path, (meta.len(), meta.modified().ok()));
                if files.len() > MOST_FILES { return Err(format!("the folder has more than {MOST_FILES} files; choose a smaller one or skip more names")); }
            }
        }
    }
    Ok(files)
}

impl FolderSync {
    pub fn start(rt: &tokio::runtime::Handle, session: SshSession, local: PathBuf, remote: String, skip: &str, changed: Arc<dyn Fn(bool) + Send + Sync>) -> Self {
        let sync = Self { local, remote, status: Arc::default(), forced: Arc::default(), stop: CancellationToken::new() };
        let worker = Worker {
            session, local: sync.local.clone(), remote: sync.remote.trim_end_matches('/').to_owned(), skip: patterns(skip),
            status: sync.status.clone(), forced: sync.forced.clone(), changed: changed.clone(), started: 0, seen_remote: HashMap::new(), folders: BTreeSet::new(),
        };
        let (stop, status) = (sync.stop.clone(), sync.status.clone());
        rt.spawn(async move {
            let ended = tokio::select! { ended = worker.run() => ended, _ = stop.cancelled() => return };
            let mut status = lock(&status);
            status.busy = None;
            status.ended = Some(ended);
            drop(status);
            changed(false);
        });
        sync
    }

    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    /// The person decided to replace what is on the server.
    pub fn overwrite(&self, path: &str) {
        lock(&self.status).conflicts.remove(path);
        lock(&self.forced).insert(path.to_owned());
    }

    /// The person decided to keep what is on the server until the file changes here again.
    pub fn leave(&self, path: &str) {
        lock(&self.status).conflicts.remove(path);
    }
}

struct Worker {
    session: SshSession,
    local: PathBuf,
    remote: String,
    skip: Vec<String>,
    status: Arc<Mutex<Status>>,
    forced: Arc<Mutex<BTreeSet<String>>>,
    /// Called when something changed; true: files on the server did.
    changed: Arc<dyn Fn(bool) + Send + Sync>,
    /// The clock of the server at the start.
    started: u32,
    seen_remote: HashMap<String, RemoteStamp>,
    folders: BTreeSet<String>,
}

enum Uploaded { Yes, Conflict }

impl Worker {
    async fn look(&self) -> Result<HashMap<String, Stamp>, String> {
        let (local, skip) = (self.local.clone(), self.skip.clone());
        tokio::task::spawn_blocking(move || scan(&local, &skip)).await.map_err(|e| e.to_string())?
    }

    /// Returns why it ended.
    async fn run(mut self) -> String {
        let mut known = match self.look().await { Ok(files) => files, Err(e) => return e };
        let here = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as u32;
        self.started = match tokio::time::timeout(Duration::from_secs(10), self.session.exec("date +%s")).await {
            Ok(Ok(out)) => out.stdout_lossy().trim().parse().unwrap_or(here),
            _ => here,
        };
        let mut sftp: Option<SftpClient> = None;
        let mut before = known.clone();
        let mut retry: HashMap<String, std::time::Instant> = HashMap::new();
        loop {
            tokio::time::sleep(POLL).await;
            if self.session.is_closed() { return "the connection is closed".into(); }
            let now = match self.look().await { Ok(files) => files, Err(e) => return e };
            known.retain(|path, _| now.contains_key(path));
            let forced = std::mem::take(&mut *lock(&self.forced));
            retry.retain(|_, at| *at > std::time::Instant::now());
            let mut paths: Vec<&String> = now.iter()
                // Two equal looks in a row: the program that saves it is done.
                .filter(|(path, stamp)| (known.get(*path) != Some(stamp) || forced.contains(*path)) && before.get(*path) == Some(stamp) && !retry.contains_key(*path))
                .map(|(path, _)| path).collect();
            paths.sort();
            for path in paths {
                if sftp.is_none() {
                    match self.session.sftp().await {
                        Ok(client) => sftp = Some(client),
                        Err(e) => { lock(&self.status).errors.insert("SFTP".into(), e.to_string()); break; }
                    }
                }
                let Some(client) = &sftp else { break; };
                lock(&self.status).busy = Some(path.clone());
                (self.changed)(false);
                let result = self.upload(client, path, forced.contains(path)).await;
                let mut status = lock(&self.status);
                status.busy = None;
                status.errors.remove("SFTP");
                match result {
                    Ok(done) => {
                        known.insert(path.clone(), now[path]);
                        status.errors.remove(path);
                        if let Uploaded::Yes = done {
                            status.uploaded += 1;
                            status.last = Some((path.clone(), chrono::Local::now()));
                            status.conflicts.remove(path);
                        } else { status.conflicts.insert(path.clone()); }
                    }
                    Err(e) => {
                        retry.insert(path.clone(), std::time::Instant::now() + RETRY);
                        status.errors.insert(path.clone(), e);
                        sftp = None;
                    }
                }
                drop(status);
                (self.changed)(true);
            }
            before = now;
        }
    }

    async fn upload(&mut self, sftp: &SftpClient, path: &str, forced: bool) -> Result<Uploaded, String> {
        let target = format!("{}/{path}", self.remote);
        if sftp.exists(&target).await.map_err(|e| e.to_string())? {
            let stat = sftp.stat(&target).await.map_err(|e| e.to_string())?;
            if stat.kind != EntryKind::File { return Err("on the server this name is not a file".into()); }
            let theirs = match self.seen_remote.get(path) {
                Some(seen) => *seen != remote_stamp(&stat),
                None => stat.modified.is_some_and(|time| time > self.started),
            };
            if theirs && !forced { return Ok(Uploaded::Conflict); }
        } else if let Some((folder, _)) = path.rsplit_once('/') {
            let mut whole = String::new();
            for part in folder.split('/') {
                if !whole.is_empty() { whole.push('/'); }
                whole.push_str(part);
                if self.folders.contains(&whole) { continue; }
                let dir = format!("{}/{whole}", self.remote);
                if !sftp.exists(&dir).await.map_err(|e| e.to_string())? { sftp.create_dir(&dir).await.map_err(|e| e.to_string())?; }
                self.folders.insert(whole.clone());
            }
        }
        let local = path.split('/').fold(self.local.clone(), |dir, part| dir.join(part));
        let source = crate::line_endings::for_upload(&local, &target, false).await?;
        sftp.upload(source.path(), &target, &mut |_, _| {}).await.map_err(|e| e.to_string())?;
        let stat = sftp.stat(&target).await.map_err(|e| e.to_string())?;
        self.seen_remote.insert(path.to_owned(), remote_stamp(&stat));
        Ok(Uploaded::Yes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_skipped_by_the_start_the_end_or_as_a_whole() {
        let list = patterns(DEFAULT_SKIP);
        for name in [".git", "node_modules", "a.tmp", "index.php~", "~$report.docx", "thumbs.db"] { assert!(skipped(name, &list), "{name}"); }
        for name in ["git", "index.php", "tmp", "my.gitignore", "a.tmpl"] { assert!(!skipped(name, &list), "{name}"); }
    }

    #[test]
    fn the_home_folder_and_whole_drives_are_refused() {
        let home = platform::dirs::home().unwrap();
        assert!(holds_home(&home));
        assert!(holds_home(home.parent().unwrap()));
        assert!(holds_home(home.ancestors().last().unwrap()));
        assert!(!holds_home(&home.join("projects")));
        assert!(!holds_home(tempfile::tempdir().unwrap().path()));
    }

    #[test]
    fn changed_files_are_uploaded_nothing_is_deleted_and_foreign_changes_are_kept() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (here, there) = (dir.path().join("here"), dir.path().join("there"));
        for d in [&here, &there] { std::fs::create_dir(d).unwrap(); std::fs::write(d.join("old.txt"), "old").unwrap(); }
        let core = crate::core::Core::new(crate::paths::Paths::under(dir.path()), rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
        core.unlock(b"test password").unwrap();
        let port = rt.block_on(ssh_transport::testing::spawn_server());
        core.save_profile(vault_core::Profile {
            certificate: None, name: "sync".into(), host: "127.0.0.1".into(), port, user: "u".into(),
            auth_method: vault_core::AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default(),
        }, Some(ssh_transport::testing::PASSWORD), None).unwrap();
        let session = rt.block_on(core.login("sync", None)).unwrap().session.clone();
        let sync = FolderSync::start(rt.handle(), session, here.clone(), ssh_transport::testing::remote_path(&there), DEFAULT_SKIP, Arc::new(|_| {}));
        let until = |what: &str, done: &dyn Fn(&Status) -> bool| {
            let end = std::time::Instant::now() + Duration::from_secs(20);
            while !done(&sync.status()) {
                assert!(std::time::Instant::now() < end, "{what}: {:?}", sync.status());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(sync.status().uploaded, 0, "what is there at the start is left alone");
        std::fs::create_dir_all(here.join("css/site")).unwrap();
        std::fs::write(here.join("css/site/main.css"), "body {}").unwrap();
        std::fs::write(here.join("draft.tmp"), "no").unwrap();
        until("a new file in new folders", &|s| s.uploaded == 1);
        assert_eq!(std::fs::read_to_string(there.join("css/site/main.css")).unwrap(), "body {}");
        std::fs::remove_file(here.join("old.txt")).unwrap();
        // Somebody edits the same file on the server.
        std::fs::write(there.join("css/site/main.css"), "changed by a colleague").unwrap();
        std::fs::write(here.join("css/site/main.css"), "body { color: red }").unwrap();
        until("the conflict", &|s| s.conflicts.contains("css/site/main.css"));
        assert_eq!(std::fs::read_to_string(there.join("css/site/main.css")).unwrap(), "changed by a colleague");
        sync.overwrite("css/site/main.css");
        until("the decision", &|s| s.uploaded == 2 && s.conflicts.is_empty());
        assert_eq!(std::fs::read_to_string(there.join("css/site/main.css")).unwrap(), "body { color: red }");
        assert!(there.join("old.txt").exists(), "nothing is deleted on the server");
        assert!(!there.join("draft.tmp").exists());
        std::fs::remove_dir_all(&here).unwrap();
        until("the end", &|s| s.ended.is_some());
    }
}

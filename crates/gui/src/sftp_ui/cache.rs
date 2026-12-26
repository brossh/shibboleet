//! Folders of the server that were listed before, so that going back shows them
//! at once. Only what changed is forgotten, and the memory has a limit.

use super::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(super) const FOLDERS: usize = 64;
pub(super) const ENTRIES: usize = 300_000;
/// An older list is shown too, but the server is asked again behind it.
pub(super) const FRESH: Duration = Duration::from_secs(10);

struct Folder {
    list: Arc<Vec<RemoteEntry>>,
    listed: Instant,
    used: u64,
}

#[derive(Default)]
pub(super) struct FolderCache {
    folders: HashMap<String, Folder>,
    entries: usize,
    /// Counts the uses, to know what was not wanted for the longest time.
    clock: u64,
}

/// Whether a change at `path` can be seen in the list of `dir`: `path` lies in
/// it, is this folder, or is a folder around it.
pub(super) fn concerns(path: &str, dir: &str) -> bool {
    let (path, dir) = (path.trim_end_matches('/'), dir.trim_end_matches('/'));
    dir == path || path.rfind('/').is_some_and(|at| dir == &path[..at]) || dir.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'))
}

impl FolderCache {
    /// The list of a folder, and how old it is.
    pub fn get(&mut self, dir: &str) -> Option<(Arc<Vec<RemoteEntry>>, Duration)> {
        self.clock += 1;
        let folder = self.folders.get_mut(dir)?;
        folder.used = self.clock;
        Some((folder.list.clone(), folder.listed.elapsed()))
    }

    /// Remember a list. What had to make room is handed back.
    pub fn keep(&mut self, dir: &str, list: Arc<Vec<RemoteEntry>>) -> Vec<Arc<Vec<RemoteEntry>>> {
        let mut gone: Vec<_> = self.remove(dir).into_iter().collect();
        // It would push out everything else and still not fit.
        if list.len() > ENTRIES { return gone; }
        self.clock += 1;
        self.entries += list.len();
        self.folders.insert(dir.to_owned(), Folder { list, listed: Instant::now(), used: self.clock });
        while self.folders.len() > FOLDERS || self.entries > ENTRIES {
            let Some(oldest) = self.folders.iter().min_by_key(|(_, folder)| folder.used).map(|(dir, _)| dir.clone()) else { break; };
            gone.extend(self.remove(&oldest));
        }
        gone
    }

    fn remove(&mut self, dir: &str) -> Option<Arc<Vec<RemoteEntry>>> {
        let folder = self.folders.remove(dir)?;
        self.entries -= folder.list.len();
        Some(folder.list)
    }

    /// Something was written, moved or deleted at `path`.
    pub fn forget(&mut self, path: &str) {
        let old: Vec<String> = self.folders.keys().filter(|dir| concerns(path, dir)).cloned().collect();
        for dir in old { self.remove(&dir); }
    }

    pub fn clear(&mut self) {
        self.folders.clear();
        self.entries = 0;
    }

    pub fn is_empty(&self) -> bool { self.folders.is_empty() }

    #[cfg(test)]
    pub fn make_older(&mut self, dir: &str, by: Duration) {
        if let Some(folder) = self.folders.get_mut(dir) { folder.listed = folder.listed.checked_sub(by).unwrap_or(folder.listed); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(count: usize) -> Arc<Vec<RemoteEntry>> {
        let stat = RemoteStat { kind: EntryKind::File, size: 0, permissions: None, modified: None, modified_nanos: None, created: None, owner: None, group: None, uid: None, gid: None };
        Arc::new(vec![RemoteEntry { name: String::new(), path: String::new(), stat }; count])
    }

    #[test]
    fn a_change_is_seen_in_its_folder_and_below_it_only() {
        for dir in ["/srv", "/srv/", "/srv/site", "/srv/site/img/big"] { assert!(concerns("/srv/site", dir), "{dir}"); }
        for dir in ["/", "/srv/site2", "/srv/other", "/home"] { assert!(!concerns("/srv/site", dir), "{dir}"); }
        assert!(concerns("/etc", "/") && concerns("/", "/") && concerns("/", "/etc"));
    }

    #[test]
    fn only_what_changed_is_forgotten() {
        let mut cache = FolderCache::default();
        for dir in ["/srv", "/srv/site", "/srv/site/img", "/srv/site2", "/home"] { cache.keep(dir, list(2)); }
        cache.forget("/srv/site");
        let mut left: Vec<_> = cache.folders.keys().map(String::as_str).collect();
        left.sort_unstable();
        assert_eq!((left, cache.entries), (vec!["/home", "/srv/site2"], 4));
        cache.clear();
        assert!(cache.is_empty() && cache.entries == 0);
    }

    #[test]
    fn the_folders_not_used_for_the_longest_time_make_room() {
        let mut cache = FolderCache::default();
        for n in 0..FOLDERS { cache.keep(&format!("/{n}"), list(1)); }
        cache.get("/0");
        cache.keep("/new", list(1));
        assert!(cache.get("/0").is_some() && cache.get("/1").is_none());
        assert_eq!((cache.folders.len(), cache.entries), (FOLDERS, FOLDERS));

        cache.keep("/big", list(ENTRIES - 1));
        assert!(cache.get("/big").is_some() && cache.entries <= ENTRIES);
        cache.keep("/too big", list(ENTRIES + 1));
        assert!(cache.get("/too big").is_none() && cache.get("/big").is_some());
        // The same folder again takes the place of its older list.
        cache.keep("/big", list(5));
        assert!(cache.entries < 10);
    }
}

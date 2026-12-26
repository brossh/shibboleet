//! A Windows server lists a junction, a folder that leads to another place, like an
//! ordinary folder. Whoever deletes what is in it deletes files somewhere else. But if it
//! is deleted like an empty folder, only the junction goes. So every folder is first tried
//! like that, from the top down, before anything in it is touched.

use std::collections::{BTreeMap, HashSet};
use std::future::Future;

use futures::StreamExt;

/// The folders that went like this: junctions, and those that were empty.
#[derive(Debug, Default)]
pub struct Gone(HashSet<String>);

impl Gone {
    /// `remove` must delete only an empty folder. True if it did.
    pub async fn from<F: Future<Output = bool>>(folders: impl IntoIterator<Item = String>, at_once: usize, remove: impl Fn(String) -> F) -> Self {
        let mut levels: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for folder in folders { levels.entry(folder.matches('/').count()).or_default().push(folder); }
        let (mut gone, remove) = (Self::default(), &remove);
        for mut level in levels.into_values() {
            level.retain(|folder| !gone.holds(folder));
            let tried = futures::stream::iter(level).map(|folder| async move { remove(folder.clone()).await.then_some(folder) });
            let went: Vec<Option<String>> = tried.buffer_unordered(at_once.max(1)).collect().await;
            gone.0.extend(went.into_iter().flatten());
        }
        gone
    }

    /// Whether this is one of them, or was listed in one of them.
    pub fn holds(&self, path: &str) -> bool {
        let folders = std::iter::successors(Some(path), |path| path.rsplit_once('/').map(|(folder, _)| folder));
        !self.0.is_empty() && folders.into_iter().any(|folder| self.0.contains(folder))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Make a junction, as `mklink /J` does.
    #[cfg(windows)]
    pub fn junction(link: &std::path::Path, target: &std::path::Path) {
        // For cmd a slash begins a switch.
        let [link, target] = [link, target].map(|path| path.components().collect::<std::path::PathBuf>());
        let done = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().expect("cmd");
        assert!(done.status.success(), "{done:?}");
    }

    #[tokio::test]
    async fn what_is_behind_a_junction_is_not_even_asked_for() {
        let folders = ["/w/a", "/w/a/deep", "/w/link", "/w/link/theirs", "/w/link/theirs/more", "/w/linked"].map(str::to_owned);
        let asked = std::sync::Mutex::new(Vec::new());
        let gone = Gone::from(folders, 8, |folder| {
            asked.lock().expect("lock").push(folder.clone());
            async move { matches!(folder.as_str(), "/w/link" | "/w/a/deep") }
        }).await;
        let mut asked = asked.into_inner().expect("lock");
        asked.sort();
        assert_eq!(asked, ["/w/a", "/w/a/deep", "/w/link", "/w/linked"]);
        for there in ["/w", "/w/a", "/w/linked", "/w/a/deeper", "/"] { assert!(!gone.holds(there), "{there}"); }
        for went in ["/w/link", "/w/link/file", "/w/link/theirs/more", "/w/a/deep"] { assert!(gone.holds(went), "{went}"); }
        assert!(!Gone::default().holds("/w/link"));
    }
}

//! What a set of open tabs looks like when it is put away: enough to open the
//! same servers, folders and panes again. No output, commands or passwords.

use crate::i18n::tr;
use crate::pane_layout::{PaneLayout, SplitAxis};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workplace {
    pub tabs: Vec<SavedTab>,
    /// Which of the tabs was on the screen; none is the profile editor.
    pub active: Option<usize>,
    pub profiles_hidden: bool,
}

/// A set of tabs that was saved under a name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NamedWorkplace {
    pub name: String,
    pub place: Workplace,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub profile: String,
    pub view: SavedView,
    /// It had a window of its own.
    #[serde(default)]
    pub detached: bool,
    /// How many starts in a row its server could not be reached.
    #[serde(default)]
    pub missed: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedView {
    /// Terminal panes. `folders` holds the folder of each pane, in the order of the tree.
    Terminal {
        layout: SavedLayout,
        #[serde(default)]
        folders: Vec<Option<String>>,
        #[serde(default)]
        active: usize,
    },
    Files { local: String, remote: String },
    System,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedLayout {
    Pane,
    Split { axis: SplitAxis, ratio: f32, a: Box<SavedLayout>, b: Box<SavedLayout> },
}

/// More panes than this do not fit on any screen; the file may have been edited.
const MOST_PANES: usize = 32;

impl SavedLayout {
    /// The tree without the pane numbers, and the numbers in the order of the tree.
    pub(crate) fn of(layout: &PaneLayout) -> (Self, Vec<u64>) {
        let mut ids = Vec::new();
        (Self::walk(layout, &mut ids), ids)
    }

    fn walk(layout: &PaneLayout, ids: &mut Vec<u64>) -> Self {
        match layout {
            PaneLayout::Pane(id) => { ids.push(*id); Self::Pane }
            PaneLayout::Split { axis, ratio, a, b } => {
                let a = Box::new(Self::walk(a, ids));
                Self::Split { axis: *axis, ratio: *ratio, a, b: Box::new(Self::walk(b, ids)) }
            }
        }
    }

    pub fn count(&self) -> usize {
        match self {
            Self::Pane => 1,
            Self::Split { a, b, .. } => a.count() + b.count(),
        }
    }

    pub fn fits(&self) -> bool { self.count() <= MOST_PANES }

    /// The tree with panes numbered from 0 in the order of the tree.
    pub(crate) fn numbered(&self) -> PaneLayout { self.number(&mut 0) }

    fn number(&self, next: &mut u64) -> PaneLayout {
        match self {
            Self::Pane => { *next += 1; PaneLayout::Pane(*next - 1) }
            Self::Split { axis, ratio, a, b } => {
                let a = Box::new(a.number(next));
                let ratio = if ratio.is_finite() { ratio.clamp(0.02, 0.98) } else { 0.5 };
                PaneLayout::Split { axis: *axis, ratio, a, b: Box::new(b.number(next)) }
            }
        }
    }
}

impl Workplace {
    pub fn profiles(&self) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        for tab in &self.tabs {
            if !names.contains(&tab.profile.as_str()) { names.push(&tab.profile); }
        }
        names
    }

    /// For a list: "3 tabs: shop, db".
    pub fn summary(&self) -> String {
        let count = tr!("{n} tab" | "{n} tabs" % self.tabs.len());
        format!("{count}: {}", self.profiles().join(", "))
    }

    pub fn rename_profile(&mut self, old: &str, new: &str) {
        for tab in self.tabs.iter_mut().filter(|tab| tab.profile == old) { tab.profile = new.to_owned(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_tree_comes_back_with_its_sizes() {
        let mut layout = PaneLayout::Pane(4);
        assert!(layout.split(4, 9, SplitAxis::Right) && layout.split(9, 2, SplitAxis::Down));
        if let PaneLayout::Split { ratio, .. } = &mut layout { *ratio = 0.3; }
        let (saved, ids) = SavedLayout::of(&layout);
        assert_eq!((ids, saved.count()), (vec![4, 9, 2], 3));
        let text = serde_json::to_string(&saved).unwrap();
        let read: SavedLayout = serde_json::from_str(&text).unwrap();
        assert_eq!(read, saved);
        assert_eq!(SavedLayout::of(&read.numbered()), (saved, vec![0, 1, 2]));
    }

    #[test]
    fn a_damaged_size_does_no_harm() {
        let layout = SavedLayout::Split { axis: SplitAxis::Down, ratio: f32::NAN, a: Box::new(SavedLayout::Pane), b: Box::new(SavedLayout::Pane) };
        assert!(matches!(layout.numbered(), PaneLayout::Split { ratio, .. } if ratio == 0.5));
    }
}

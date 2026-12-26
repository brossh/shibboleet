//! What a pane shows: the list of a folder behind the filter and in the chosen
//! order, what is chosen in it, and how it compares with the other side. All of
//! this is worked out once for each change and kept, because a frame has a few
//! milliseconds and a folder may hold a hundred thousand names.

use crate::i18n::tr;
use super::*;
use std::cmp::Reverse;
use std::collections::HashMap;

/// A longer list is worked through on another thread.
pub(super) const INLINE: usize = 20_000;

/// Something on screen that takes time to work out.
pub(super) trait Work: Clone + Send + 'static {
    type Out: Send + Sync + 'static;
    /// Nothing the result depends on is different.
    fn same(&self, other: &Self) -> bool;
    /// Close enough to be shown until the right one is ready.
    fn near(&self, _: &Self) -> bool { true }
    /// How many names have to be looked at.
    fn size(&self) -> usize;
    fn run(&self) -> Self::Out;
}

type Answer<W> = Arc<Mutex<Option<(W, <W as Work>::Out)>>>;

/// The last result of some work. It stays on screen until a newer one is ready.
pub(super) struct Kept<W: Work> {
    ready: Option<(W, Arc<W::Out>)>,
    /// Another thread is working on something.
    asked: bool,
    answer: Answer<W>,
    /// How often something was worked out. A frame without a change adds nothing.
    pub runs: usize,
}

impl<W: Work> Default for Kept<W> {
    fn default() -> Self { Self { ready: None, asked: false, answer: Arc::default(), runs: 0 } }
}

impl<W: Work> Kept<W> {
    /// The result of `work`, or the one before while another thread is busy with it.
    pub fn get(&mut self, work: W, rt: &tokio::runtime::Handle, ctx: &egui::Context) -> Option<Arc<W::Out>> {
        let answer = if self.asked { lock(&self.answer).take() } else { None };
        if let Some((done, out)) = answer {
            self.asked = false;
            // Something short that came later has its result already.
            if !self.fits(&work) && done.near(&work) { self.ready = Some((done, Arc::new(out))); }
        }
        if !self.fits(&work) {
            if work.size() <= INLINE {
                self.runs += 1;
                let out = Arc::new(work.run());
                self.ready = Some((work, out));
            } else if !self.asked {
                // One at a time: whoever types into the filter gets the newest text next.
                self.runs += 1;
                self.asked = true;
                let (answer, ctx) = (self.answer.clone(), ctx.clone());
                rt.spawn_blocking(move || {
                    let out = work.run();
                    *lock(&answer) = Some((work, out));
                    ctx.request_repaint();
                });
            }
        }
        self.ready.as_ref().map(|(_, out)| out.clone())
    }

    /// Whether the kept result is the one for `work`.
    pub fn fits(&self, work: &W) -> bool { self.ready.as_ref().is_some_and(|(of, _)| of.same(work)) }

    /// Whether it can stand in for the result of `work` until that is ready.
    fn near(&self, work: &W) -> bool { self.ready.as_ref().is_some_and(|(of, _)| of.near(work)) }
}

/// The list of one side, shared by everybody who reads it.
#[derive(Clone)]
pub(super) enum List {
    Local(Arc<Vec<LocalEntry>>),
    Remote(Arc<Vec<RemoteEntry>>),
}

/// One entry as the table and the sorting see it, without a copy.
pub(super) struct Item<'a> {
    pub name: &'a str,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<u64>,
}

impl List {
    pub fn len(&self) -> usize { match self { Self::Local(list) => list.len(), Self::Remote(list) => list.len() } }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local(a), Self::Local(b)) => Arc::ptr_eq(a, b),
            (Self::Remote(a), Self::Remote(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn item(&self, at: u32) -> Item<'_> {
        match self {
            Self::Local(list) => { let e = &list[at as usize]; Item { name: &e.name, is_dir: e.is_dir, size: e.size, modified: e.modified } }
            Self::Remote(list) => { let e = &list[at as usize]; Item { name: &e.name, is_dir: e.stat.is_dir(), size: e.stat.size, modified: e.stat.modified.map(u64::from) } }
        }
    }

    fn row(&self, at: u32) -> Row {
        let Item { name, is_dir, size, modified } = self.item(at);
        let (path, stat) = match self {
            Self::Local(list) => (list[at as usize].path.display().to_string(), None),
            Self::Remote(list) => (list[at as usize].path.clone(), Some(list[at as usize].stat.clone())),
        };
        Row { name: name.to_owned(), path, is_dir, size, modified, stat }
    }

    /// Every name of the folder, also those a filter hides.
    pub fn names(&self) -> Vec<String> { (0..self.len() as u32).map(|at| self.item(at).name.to_owned()).collect() }
}

/// What decides how a list looks in its pane.
#[derive(Clone)]
pub(super) struct Arrange {
    /// The folder the list belongs to.
    pub folder: String,
    pub list: List,
    /// In lower case.
    pub filter: String,
    pub sort: (SortKey, bool),
    pub hidden: bool,
}

impl Arrange {
    fn wants(&self, name: &str) -> bool {
        (self.hidden || !name.starts_with('.')) && (self.filter.is_empty() || name.to_lowercase().contains(&self.filter))
    }

    /// Folders stay above the files in both directions, and what is equal stays as it was listed.
    fn put_in_order<K: Ord>(&self, order: &mut [u32], key: impl Fn(Item<'_>) -> K) {
        let place = |at: u32| { let item = self.list.item(at); (!item.is_dir, key(item)) };
        if self.sort.1 {
            order.sort_by_cached_key(|at| place(*at));
        } else {
            order.sort_by_cached_key(|at| { let (file, key) = place(*at); (file, Reverse(key)) });
        }
    }
}

impl Work for Arrange {
    type Out = PaneView;

    fn same(&self, other: &Self) -> bool {
        self.list.same(&other.list) && self.sort == other.sort && self.hidden == other.hidden && self.filter == other.filter && self.folder == other.folder
    }

    fn near(&self, other: &Self) -> bool { self.folder == other.folder }

    fn size(&self) -> usize { self.list.len() }

    fn run(&self) -> PaneView {
        let mut names: Vec<u32> = (0..self.list.len() as u32).filter(|at| self.wants(self.list.item(*at).name)).collect();
        let mut order = names.clone();
        match self.sort.0 {
            SortKey::Name => self.put_in_order(&mut order, |item| item.name.to_lowercase()),
            SortKey::Size => self.put_in_order(&mut order, |item| item.size),
            SortKey::Type => self.put_in_order(&mut order, |item| type_label(item.name, item.is_dir)),
            SortKey::Modified => self.put_in_order(&mut order, |item| item.modified),
        }
        let mut row_of = vec![0; self.list.len()];
        for (row, at) in order.iter().enumerate() { row_of[*at as usize] = row as u32; }
        names.sort_by(|a, b| self.list.item(*a).name.cmp(self.list.item(*b).name));
        PaneView { of: self.clone(), order, names, row_of }
    }
}

/// The rows of a pane. It keeps its list, so it stays right when a newer one arrives.
pub(super) struct PaneView {
    of: Arrange,
    /// Places in the list, in the order on screen.
    order: Vec<u32>,
    /// The same places ordered by name: this finds a name without a copy of all names.
    names: Vec<u32>,
    /// The row of every place that is shown.
    row_of: Vec<u32>,
}

impl PaneView {
    pub fn len(&self) -> usize { self.order.len() }
    pub fn folder(&self) -> &str { &self.of.folder }
    pub fn list(&self) -> &List { &self.of.list }
    pub fn item(&self, row: usize) -> Item<'_> { self.of.list.item(self.order[row]) }
    pub fn row(&self, row: usize) -> Row { self.of.list.row(self.order[row]) }

    pub fn find(&self, name: &str) -> Option<usize> {
        let at = self.names.binary_search_by(|at| self.of.list.item(*at).name.cmp(name)).ok()?;
        Some(self.row_of[self.names[at] as usize] as usize)
    }

    /// The same folder in the same order, only read again.
    pub fn is_newer(&self, before: &PaneView) -> bool {
        let (a, b) = (&self.of, &before.of);
        a.folder == b.folder && a.sort == b.sort && a.filter == b.filter && a.hidden == b.hidden
    }
}

/// Several chosen names and the folder they are in.
#[derive(Debug, Default, Clone)]
pub(super) struct Marks {
    pub folder: String,
    pub names: HashSet<String>,
}

/// What is chosen in a pane: one name, or several.
#[derive(Clone)]
pub(super) struct Choice {
    name: Option<String>,
    marks: Option<Arc<Marks>>,
}

impl Choice {
    pub fn has(&self, name: &str) -> bool {
        match &self.marks {
            Some(marks) => marks.names.contains(name),
            None => self.name.as_deref() == Some(name),
        }
    }

    /// The chosen rows, from top to bottom.
    pub fn rows(&self, view: &PaneView) -> Vec<u32> {
        let Some(name) = &self.name else { return Vec::new(); };
        let Some(marks) = &self.marks else { return view.find(name).map(|row| row as u32).into_iter().collect(); };
        if marks.names.len() > view.len() / 16 {
            return (0..view.len()).filter(|row| marks.names.contains(view.item(*row).name)).map(|row| row as u32).collect();
        }
        let mut rows: Vec<u32> = marks.names.iter().filter_map(|name| view.find(name)).map(|row| row as u32).collect();
        rows.sort_unstable();
        rows
    }
}

/// Rows to work with later. A big selection stays what it is, places in a list.
pub(super) enum Chosen {
    Rows(Vec<Row>),
    Places(Arc<PaneView>, Vec<u32>),
}

impl From<Vec<Row>> for Chosen {
    fn from(rows: Vec<Row>) -> Self { Self::Rows(rows) }
}

impl Chosen {
    pub fn len(&self) -> usize { match self { Self::Rows(rows) => rows.len(), Self::Places(_, rows) => rows.len() } }

    pub fn into_rows(self) -> Vec<Row> {
        match self { Self::Rows(rows) => rows, Self::Places(view, rows) => rows.into_iter().map(|row| view.row(row as usize)).collect() }
    }
}

/// Where a list was scrolled to when it was drawn last.
#[derive(Default)]
pub(super) struct Place {
    view: Option<Arc<PaneView>>,
    offset: f32,
    /// Where the folders seen before were left.
    left: HashMap<String, f32>,
}

impl Place {
    /// Where the list has to be scrolled to, if not to where it is. A folder
    /// that was read again keeps the same rows on screen, whatever came or went
    /// above them; another folder starts at the top, or where it was left.
    pub fn start(&self, view: &Arc<PaneView>, row_height: f32) -> Option<f32> {
        let before = self.view.as_ref().filter(|before| !Arc::ptr_eq(before, view))?;
        if before.folder() != view.folder() { return Some(self.left.get(view.folder()).copied().unwrap_or_default()); }
        if !view.is_newer(before) || self.offset < 1.0 { return None; }
        let top = (self.offset / row_height) as usize;
        let (was, is) = (top..before.len()).take(500).find_map(|row| Some((row, view.find(before.item(row).name)?)))?;
        Some((self.offset + (is as f32 - was as f32) * row_height).max(0.0))
    }

    /// Remember what was drawn. The view from before is handed back: the last
    /// owner of a long list has to give back a lot of memory.
    pub fn drawn(&mut self, view: &Arc<PaneView>, offset: f32) -> Option<Arc<PaneView>> {
        let before = self.view.replace(view.clone()).filter(|before| !Arc::ptr_eq(before, view));
        if let Some(before) = before.as_ref().filter(|before| before.folder() != view.folder()) {
            if self.left.len() > 200 { self.left.clear(); }
            self.left.insert(before.folder().to_owned(), self.offset);
        }
        self.offset = offset;
        before
    }
}

/// What the two panes show, kept from frame to frame.
#[derive(Default)]
pub(super) struct Shown {
    pub views: [Kept<Arrange>; 2],
    pub compared: Kept<Compare>,
    /// The folder in the dialog for uploading changes.
    pub watched: Kept<WatchedFolder>,
    counted: [Kept<Count>; 2],
    pub places: [Place; 2],
}

#[cfg(test)]
impl Shown {
    /// How often the rows of each side, what is chosen in them, and the differences were worked out.
    pub fn work(&self) -> [usize; 5] {
        [self.views[0].runs, self.views[1].runs, self.counted[0].runs, self.counted[1].runs, self.compared.runs]
    }
}

/// Adds up what is chosen.
#[derive(Clone)]
pub(super) struct Count {
    view: Arc<PaneView>,
    choice: Choice,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Counted {
    pub files: usize,
    pub folders: usize,
    pub bytes: u64,
}

impl Counted {
    pub fn all(&self) -> usize { self.files + self.folders }
}

impl Work for Count {
    type Out = Counted;

    fn same(&self, other: &Self) -> bool {
        let marks = match (&self.choice.marks, &other.choice.marks) { (Some(a), Some(b)) => Arc::ptr_eq(a, b), (None, None) => true, _ => false };
        marks && self.choice.name == other.choice.name && Arc::ptr_eq(&self.view, &other.view)
    }

    /// Needed at once: the buttons depend on it, and looking up a name is quick.
    fn size(&self) -> usize { 0 }

    fn run(&self) -> Counted {
        let mut sum = Counted::default();
        for row in self.choice.rows(&self.view) {
            let item = self.view.item(row as usize);
            // The size a server reports for a folder says nothing about its contents.
            if item.is_dir { sum.folders += 1; } else { sum.files += 1; sum.bytes += item.size; }
        }
        sum
    }
}

/// Looks whether a folder of this computer can be watched for changes.
#[derive(Clone)]
pub(super) struct WatchedFolder(pub PathBuf);

impl Work for WatchedFolder {
    type Out = Result<(), &'static str>;

    fn same(&self, other: &Self) -> bool { self.0 == other.0 }

    /// A name of a network drive can take its time.
    fn size(&self) -> usize { usize::MAX }

    fn run(&self) -> Self::Out {
        if !self.0.is_dir() { return Err(tr("There is no such folder on this computer.")); }
        if crate::folder_sync::holds_home(&self.0) { return Err(tr("Choose the folder of one project. Your whole home folder or drive also holds private files and keys.")); }
        Ok(())
    }
}

/// Looks for differences between the two lists.
#[derive(Clone)]
pub(super) struct Compare {
    folders: [String; 2],
    lists: [List; 2],
    hidden: bool,
}

impl Work for Compare {
    type Out = DirComparison;

    fn same(&self, other: &Self) -> bool {
        self.lists[0].same(&other.lists[0]) && self.lists[1].same(&other.lists[1]) && self.hidden == other.hidden
    }

    fn near(&self, other: &Self) -> bool { self.folders == other.folders }

    fn size(&self) -> usize { self.lists[0].len() + self.lists[1].len() }

    fn run(&self) -> DirComparison {
        let keep = |name: &str| self.hidden || !name.starts_with('.');
        let [left, right] = self.lists.each_ref().map(|list| -> HashMap<&str, u64> {
            (0..list.len() as u32).map(|at| list.item(at)).filter(|e| keep(e.name)).map(|e| (e.name, if e.is_dir { 0 } else { e.size })).collect()
        });
        compare_listings(&left, &right)
    }
}

impl SftpTab {
    fn arrange(&self, side: Side) -> Arrange {
        let (folder, list) = match side {
            Side::Local => (self.listed_local(), List::Local(self.local.clone())),
            Side::Remote => { let s = lock(&self.shared); (s.remote_dir.clone(), List::Remote(s.remote.clone())) }
        };
        let pane = &self.panes[side.index()];
        Arrange { folder, list, filter: pane.filter.trim().to_lowercase(), sort: pane.sort, hidden: self.show_hidden }
    }

    /// The rows of a pane. While a long list is put in order these are still the rows before.
    pub(super) fn view(&mut self, side: Side) -> Arc<PaneView> {
        let arrange = self.arrange(side);
        self.shown.views[side.index()].get(arrange, &self.rt, &self.ctx).unwrap_or_else(|| {
            let nothing = match side { Side::Local => List::Local(Arc::default()), Side::Remote => List::Remote(Arc::default()) };
            Arc::new(Arrange { folder: String::new(), list: nothing, filter: String::new(), sort: (SortKey::Name, true), hidden: true }.run())
        })
    }

    /// How the two folders differ. None if nobody asked, and until it is known.
    pub(super) fn comparison(&mut self) -> Option<Arc<DirComparison>> {
        // The left panel gets it from the window it belongs to.
        if self.pair.is_left { return self.pair.differences.clone(); }
        if !self.compare {
            // It would keep two lists alive that nobody looks at.
            if self.shown.compared.runs > 0 { self.shown.compared = Kept::default(); }
            return None;
        }
        let listed = |tab: &Self| { let s = lock(&tab.shared); (s.remote_dir.clone(), List::Remote(s.remote.clone())) };
        let (left, right) = (self.left_tab().map_or_else(|| (self.listed_local(), List::Local(self.local.clone())), listed), listed(self));
        let compare = Compare { folders: [left.0, right.0], lists: [left.1, right.1], hidden: self.show_hidden };
        let found = self.shown.compared.get(compare.clone(), &self.rt, &self.ctx)?;
        self.shown.compared.near(&compare).then_some(found)
    }

    /// The folder the local list is from.
    fn listed_local(&self) -> String { self.travel.local_from.as_ref().unwrap_or(&self.local_dir).display().to_string() }

    /// The rows of the folder the pane is in. None while it still shows the one before.
    fn view_here(&mut self, side: Side) -> Option<Arc<PaneView>> {
        let view = self.view(side);
        (view.folder() == self.folder_of(side)).then_some(view)
    }

    /// The folder a pane is in. Its list may still be on the way.
    pub(super) fn folder_of(&self, side: Side) -> String {
        match side {
            Side::Local => self.local_dir.display().to_string(),
            Side::Remote => lock(&self.shared).remote_dir.clone(),
        }
    }

    /// What is chosen in the folder the pane is in.
    pub(super) fn choice(&self, side: Side) -> Choice {
        let pane = &self.panes[side.index()];
        let marks = &pane.marked;
        // Marks from another folder, or from before the last plain click, do not count.
        let several = pane.selected.as_ref().is_some_and(|name| marks.names.contains(name)) && marks.folder == self.folder_of(side);
        Choice { name: pane.selected.clone(), marks: several.then(|| marks.clone()) }
    }

    /// Size and number of the chosen rows.
    pub(super) fn counted(&mut self, side: Side) -> Counted {
        let Some(view) = self.view_here(side) else { return Counted::default(); };
        let count = Count { view, choice: self.choice(side) };
        self.shown.counted[side.index()].get(count, &self.rt, &self.ctx).map(|sum| *sum).unwrap_or_default()
    }

    pub(super) fn selected_row(&mut self, side: Side) -> Option<Row> {
        let name = self.panes[side.index()].selected.clone()?;
        let view = self.view_here(side)?;
        view.find(&name).map(|row| view.row(row))
    }

    /// The chosen rows, one when nothing else was added to it.
    pub(super) fn chosen(&mut self, side: Side) -> Chosen {
        let Some(view) = self.view_here(side) else { return Vec::new().into(); };
        let rows = self.choice(side).rows(&view);
        Chosen::Places(view, rows)
    }

    pub(super) fn selected_rows(&mut self, side: Side) -> Vec<Row> { self.chosen(side).into_rows() }

    pub(super) fn mark_all(&mut self, side: Side) {
        // The rows of the folder from before are no choice in the next one.
        let Some(view) = self.view_here(side) else { return; };
        let names = (0..view.len()).map(|row| view.item(row).name.to_owned()).collect();
        let folder = self.folder_of(side);
        let pane = &mut self.panes[side.index()];
        pane.selected = (view.len() > 0).then(|| view.item(0).name.to_owned());
        pane.marked = Arc::new(Marks { folder, names });
    }

    /// A click on a row: alone, added with Ctrl, or everything up to it with Shift.
    pub(super) fn click_row(&mut self, side: Side, name: String, keys: egui::Modifiers) {
        let view = self.view(side);
        let choice = self.choice(side);
        let last = choice.name.clone();
        let folder = self.folder_of(side);
        let i = side.index();
        if !keys.shift && !keys.command {
            self.panes[i].selected = Some(name);
            self.panes[i].marked = Arc::default();
            return;
        }
        // With nobody else holding them, the names of a big selection stay where they are.
        self.shown.counted[i] = Kept::default();
        let mut marks = match choice.marks {
            Some(marks) => { self.panes[i].marked = Arc::default(); Arc::unwrap_or_clone(marks) }
            None => Marks { folder, names: last.iter().cloned().collect() },
        };
        let names = &mut marks.names;
        let mut current = Some(name.clone());
        let range = last.as_deref().filter(|_| keys.shift).and_then(|last| Some((view.find(last)?, view.find(&name)?)));
        if let Some((a, b)) = range {
            if !keys.command { names.clear(); }
            names.extend((a.min(b)..=a.max(b)).map(|row| view.item(row).name.to_owned()));
            // The next Shift+click starts from the same row.
            current = last;
        } else if keys.shift {
            names.clear();
            names.insert(name);
        } else if names.remove(&name) {
            // The next chosen one below becomes the current one, or else the last above.
            let row = view.find(&name).unwrap_or(0);
            let next = (row..view.len()).chain((0..row).rev()).find(|row| names.contains(view.item(*row).name));
            current = next.map(|row| view.item(row).name.to_owned());
        } else {
            names.insert(name);
        }
        self.panes[i].selected = current;
        self.panes[i].marked = Arc::new(marks);
    }

    /// Every row of a pane, in the order on screen.
    #[cfg(test)]
    pub(super) fn rows(&mut self, side: Side) -> Vec<Row> {
        self.settle(side);
        let view = self.view(side);
        (0..view.len()).map(|row| view.row(row)).collect()
    }

    /// Wait until a long list is in order.
    #[cfg(test)]
    pub(super) fn settle(&mut self, side: Side) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            self.view(side);
            if self.shown.views[side.index()].fits(&self.arrange(side)) { return; }
            assert!(std::time::Instant::now() < end, "the list was not put in order");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, folder: bool, size: u64, modified: u32) -> RemoteEntry {
        let kind = if folder { EntryKind::Directory } else { EntryKind::File };
        RemoteEntry {
            name: name.into(), path: format!("/srv/{name}"),
            stat: RemoteStat { kind, size, permissions: None, modified: Some(modified), modified_nanos: None, created: None, owner: None, group: None, uid: None, gid: None },
        }
    }

    fn arrange(filter: &str, sort: (SortKey, bool), hidden: bool) -> Arrange {
        // As a server lists it: folders first, then by bytes.
        let list = vec![entry("Zoo", true, 4096, 5), entry("apps", true, 9, 7), entry(".env", false, 3, 1), entry("B.txt", false, 30, 9), entry("a.log", false, 10, 2), entry("b.txt", false, 20, 3)];
        Arrange { folder: "/srv".into(), list: List::Remote(Arc::new(list)), filter: filter.into(), sort, hidden }
    }

    fn names(view: &PaneView) -> Vec<&str> { (0..view.len()).map(|row| view.item(row).name).collect() }

    #[test]
    fn folders_stay_above_the_files_in_both_directions() {
        for (sort, expected) in [
            ((SortKey::Name, true), ["apps", "Zoo", ".env", "a.log", "B.txt", "b.txt"]),
            ((SortKey::Name, false), ["Zoo", "apps", "B.txt", "b.txt", "a.log", ".env"]),
            ((SortKey::Size, true), ["apps", "Zoo", ".env", "a.log", "b.txt", "B.txt"]),
            ((SortKey::Size, false), ["Zoo", "apps", "B.txt", "b.txt", "a.log", ".env"]),
            ((SortKey::Type, true), ["Zoo", "apps", ".env", "a.log", "B.txt", "b.txt"]),
            ((SortKey::Modified, false), ["apps", "Zoo", "B.txt", "b.txt", "a.log", ".env"]),
        ] {
            assert_eq!(names(&arrange("", sort, true).run()), expected, "{sort:?}");
        }
    }

    #[test]
    fn a_name_is_found_behind_the_filter_and_only_when_it_is_shown() {
        let view = arrange("tx", (SortKey::Size, true), true).run();
        assert_eq!(names(&view), ["b.txt", "B.txt"]);
        assert_eq!((view.find("b.txt"), view.find("B.txt")), (Some(0), Some(1)));
        assert_eq!(view.row(1).path, "/srv/B.txt");
        assert_eq!((view.find("a.log"), view.find("b"), view.find("")), (None, None, None));
        let hidden = arrange("", (SortKey::Name, true), false).run();
        assert_eq!((hidden.len(), hidden.find(".env")), (5, None));
        assert_eq!(hidden.list().names().len(), 6, "the list still knows every name of the folder");
    }

    #[test]
    fn a_folder_read_again_keeps_its_rows_on_screen_and_one_seen_before_opens_where_it_was_left() {
        let list = |folder: &str, names: &[&str], up: bool| {
            let list = names.iter().map(|name| entry(name, false, 1, 1)).collect();
            Arc::new(Arrange { folder: folder.into(), list: List::Remote(Arc::new(list)), filter: String::new(), sort: (SortKey::Name, up), hidden: true }.run())
        };
        let mut place = Place::default();
        let first = list("/srv", &["a", "b", "c", "d", "e"], true);
        assert_eq!(place.start(&first, 20.0), None);
        // "c" is the first row on screen, a quarter of it is out of sight.
        assert!(place.drawn(&first, 45.0).is_none());
        assert_eq!(place.start(&first, 20.0), None, "nothing has changed");
        assert_eq!(place.start(&list("/srv", &["0", "1", "b", "c", "d", "e"], true), 20.0), Some(65.0));
        assert_eq!(place.start(&list("/srv", &["a", "b", "d", "e"], true), 20.0), Some(25.0), "the row below takes the place of one that is gone");
        assert_eq!(place.start(&list("/srv", &["x"], true), 20.0), None, "nothing of it is left");
        assert_eq!(place.start(&list("/srv", &["a", "b", "c", "d", "e"], false), 20.0), None, "another order is no newer list");
        let other = list("/srv/docs", &["x"], true);
        assert_eq!(place.start(&other, 20.0), Some(0.0));
        assert!(place.drawn(&other, 0.0).is_some_and(|before| Arc::ptr_eq(&before, &first)));
        assert_eq!(place.start(&first, 20.0), Some(45.0));
    }

    #[test]
    fn a_choice_counts_only_what_is_on_screen() {
        let view = Arc::new(arrange("", (SortKey::Name, true), true).run());
        let marks = |names: &[&str]| Some(Arc::new(Marks { folder: "/srv".into(), names: names.iter().map(|n| n.to_string()).collect() }));
        let one = Choice { name: Some("a.log".into()), marks: None };
        assert_eq!(Count { view: view.clone(), choice: one }.run(), Counted { files: 1, folders: 0, bytes: 10 });
        let several = Choice { name: Some("apps".into()), marks: marks(&["apps", "b.txt", "B.txt", "gone"]) };
        assert!(several.has("b.txt") && !several.has("a.log"));
        assert_eq!(several.rows(&view), [0, 4, 5]);
        assert_eq!(Count { view: view.clone(), choice: several }.run(), Counted { files: 2, folders: 1, bytes: 50 });
        let nothing = Choice { name: None, marks: None };
        assert_eq!(Count { view, choice: nothing }.run(), Counted::default());
    }

    #[test]
    fn a_long_list_is_worked_out_elsewhere_and_the_one_before_stays_meanwhile() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ctx = egui::Context::default();
        let mut kept = Kept::<Arrange>::default();
        let short = arrange("", (SortKey::Name, true), true);
        let long = Arrange { list: List::Remote(Arc::new((0..INLINE + 1).map(|n| entry(&format!("{n:05}"), false, 1, 1)).collect())), ..short.clone() };
        assert_eq!(kept.get(short.clone(), rt.handle(), &ctx).unwrap().len(), 6);
        assert_eq!(kept.get(long.clone(), rt.handle(), &ctx).unwrap().len(), 6, "the short list is still shown");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !kept.fits(&long) {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(std::time::Duration::from_millis(1));
            kept.get(long.clone(), rt.handle(), &ctx);
        }
        assert_eq!(kept.get(long.clone(), rt.handle(), &ctx).unwrap().len(), INLINE + 1);
        assert_eq!(kept.runs, 2, "asking again is no work");

        // An answer that comes after a short list was opened does not replace it.
        let filtered = Arrange { filter: "9".into(), ..long };
        kept.get(filtered, rt.handle(), &ctx);
        assert_eq!(kept.get(short.clone(), rt.handle(), &ctx).unwrap().len(), 6);
        while lock(&kept.answer).is_none() {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(kept.get(short, rt.handle(), &ctx).unwrap().len(), 6);
    }
}

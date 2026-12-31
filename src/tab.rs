//! One tab with its folder, history and selection.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use rlibadwaita::widgets::ScrollArea;
use rtk::{Point, window::Waker};

use crate::{
    entry::{Arrangement, Entry},
    filter::Shown,
    loader::{Effort, Loader, Wanted},
    places::Location,
    query::Query,
};

/// How the keyboard moves through the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// By a number of files.
    By(isize),
    First,
    Last,
}

pub struct Tab {
    pub location: Location,
    back: Vec<Location>,
    forward: Vec<Location>,
    /// What the user looks for, while the search is open.
    pub search: Option<Query>,
    /// Everything in the folder, in order.
    all: Vec<Entry>,
    /// Which files can be used here.
    pub shown: Shown,
    /// How much work the user wants for a list.
    pub effort: Effort,
    /// How many lines each name needs at a width.
    pub name_lines: Option<(f32, Vec<usize>)>,
    /// Whether only one file can be selected.
    pub takes_one: bool,
    /// Whether files can be dropped here.
    pub takes_drops: bool,
    /// The selected file that was pressed, which is left as the only one unless it is dragged.
    pub narrows_to: Option<usize>,
    /// The files that are shown.
    pub entries: Vec<Entry>,
    pub problem: Option<String>,
    pub is_loading: bool,
    /// Whether the files are on another computer.
    pub is_far: bool,
    selected: HashSet<PathBuf>,
    /// The file the keyboard is at.
    pub cursor: Option<PathBuf>,
    /// Where a selection of several files began.
    anchor: Option<PathBuf>,
    /// Where the pointer began to draw a frame around files, and what was selected before.
    pub band: Option<(Point, HashSet<PathBuf>)>,
    pub scroll: ScrollArea,
    /// Whether the cursor has to be made visible.
    pub reveals_cursor: bool,
    loader: Loader,
}

impl Tab {
    pub fn new(location: Location, effort: Effort, waker: Waker) -> Self {
        let mut tab = Self {
            location,
            back: Vec::new(),
            forward: Vec::new(),
            search: None,
            all: Vec::new(),
            shown: Shown::Everything,
            effort,
            name_lines: None,
            takes_one: false,
            takes_drops: true,
            narrows_to: None,
            entries: Vec::new(),
            problem: None,
            is_loading: false,
            is_far: false,
            selected: HashSet::new(),
            cursor: None,
            anchor: None,
            band: None,
            scroll: ScrollArea::default(),
            reveals_cursor: false,
            loader: Loader::new(waker),
        };
        tab.reload();
        tab
    }

    /// Reads the folder again and keeps the selection.
    pub fn reload(&mut self) {
        self.is_loading = true;
        self.loader.load(Wanted {
            location: self.location.clone(),
            search: self.search.clone().unwrap_or_default(),
            effort: self.effort,
        });
    }

    /// Shows these files, whose names have to be measured again.
    fn set_entries(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        self.name_lines = None;
    }

    fn show(&mut self, location: Location) {
        // Going up leaves the folder selected that the user comes from.
        let from = self.location.folder().map(Path::to_owned);
        let is_above = from.as_deref().and_then(Path::parent) == location.folder();
        let origin = from.filter(|_| is_above && location.folder().is_some());
        self.location = location;
        self.search = None;
        self.all.clear();
        self.set_entries(Vec::new());
        self.problem = None;
        self.scroll = ScrollArea::default();
        self.select_only(origin);
        self.reload();
    }

    pub fn go_to(&mut self, location: Location) {
        if location == self.location {
            self.set_search(None);
            return;
        }
        self.back.push(self.location.clone());
        self.forward.clear();
        self.show(location);
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn go_back(&mut self) {
        if let Some(location) = self.back.pop() {
            self.forward.push(self.location.clone());
            self.show(location);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(location) = self.forward.pop() {
            self.back.push(self.location.clone());
            self.show(location);
        }
    }

    pub fn go_up(&mut self) {
        if let Some(parent) = self.location.folder().and_then(Path::parent) {
            self.go_to(Location::Folder(parent.to_owned()));
        }
    }

    /// Returns whether the tab shows hits instead of the folder.
    pub fn is_searching(&self) -> bool {
        self.search.as_ref().is_some_and(|query| !query.is_empty())
    }

    pub fn set_search(&mut self, search: Option<Query>) {
        if self.search != search {
            let was_searching = self.is_searching();
            self.search = search;
            if was_searching || self.is_searching() {
                self.reload();
            }
        }
    }

    /// Changes what the open search looks for.
    pub fn change_search(&mut self, change: impl FnOnce(&mut Query)) {
        let mut query = self.search.clone().unwrap_or_default();
        change(&mut query);
        self.set_search(Some(query));
    }

    /// Takes the files that were read in the background.
    pub fn update(&mut self, arrangement: Arrangement) {
        let Some(listing) = self.loader.take_result() else {
            return;
        };
        self.is_loading = false;
        if listing.wanted.location != self.location {
            return;
        }
        self.is_far = listing.is_far;
        match listing.entries {
            Ok(entries) => {
                self.all = entries;
                self.problem = None;
            }
            Err(problem) => {
                self.all.clear();
                self.problem = Some(problem);
            }
        }
        self.arrange(arrangement);
    }

    /// Puts the files in order and leaves the hidden ones out.
    pub fn arrange(&mut self, arrangement: Arrangement) {
        // The files used last stay in that order.
        if self.location != Location::Recent {
            arrangement.order.sort(&mut self.all, arrangement.has_folders_first);
        }
        let is_shown = |entry: &&Entry| (arrangement.shows_hidden || !entry.is_hidden) && self.shown.contains(entry);
        self.set_entries(self.all.iter().filter(is_shown).cloned().collect());
        let paths: HashSet<&PathBuf> = self.entries.iter().map(|entry| &entry.path).collect();
        self.selected.retain(|path| paths.contains(path));
        self.cursor.take_if(|path| !paths.contains(path));
        self.anchor.take_if(|path| !paths.contains(path));
    }

    pub fn is_selected(&self, entry: &Entry) -> bool {
        self.selected.contains(&entry.path)
    }

    pub fn selection(&self) -> Vec<&Entry> {
        self.entries.iter().filter(|entry| self.is_selected(entry)).collect()
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selection().into_iter().map(|entry| entry.path.clone()).collect()
    }

    pub fn select_only(&mut self, path: Option<PathBuf>) {
        self.selected = path.iter().cloned().collect();
        self.cursor.clone_from(&path);
        self.anchor = path;
        self.reveals_cursor = true;
    }

    /// Selects files that were just made, which appear when the folder is read again.
    pub fn select_new(&mut self, paths: &[PathBuf]) {
        self.select_only(paths.first().cloned());
        self.selected.extend(paths.iter().cloned());
    }

    pub fn select_all(&mut self) {
        if self.takes_one {
            return;
        }
        self.selected = self.entries.iter().map(|entry| entry.path.clone()).collect();
    }

    /// Selects what was not selected before.
    pub fn select_others(&mut self) {
        if self.takes_one {
            return;
        }
        let others = self.entries.iter().filter(|entry| !self.selected.contains(&entry.path));
        self.selected = others.map(|entry| entry.path.clone()).collect();
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    fn position(&self, path: Option<&PathBuf>) -> Option<usize> {
        self.entries.iter().position(|entry| Some(&entry.path) == path)
    }

    /// Selects a file, and with the right keys held also others.
    pub fn select(&mut self, index: usize, is_adding: bool, is_range: bool) {
        let path = self.entries[index].path.clone();
        if self.takes_one {
            self.select_only(Some(path));
        } else if is_range && let Some(start) = self.position(self.anchor.as_ref()) {
            let range = start.min(index)..=start.max(index);
            if !is_adding {
                self.selected.clear();
            }
            self.selected
                .extend(self.entries[range].iter().map(|entry| entry.path.clone()));
            self.cursor = Some(path);
        } else if is_adding {
            if !self.selected.remove(&path) {
                self.selected.insert(path.clone());
            }
            self.anchor = Some(path.clone());
            self.cursor = Some(path);
        } else {
            self.select_only(Some(path));
        }
    }

    pub fn step(&mut self, step: Step, is_range: bool) {
        let Some(last) = self.entries.len().checked_sub(1) else {
            return;
        };
        let index = match (step, self.position(self.cursor.as_ref())) {
            (Step::First, _) => 0,
            (Step::Last, _) => last,
            (Step::By(_), None) => 0,
            (Step::By(count), Some(index)) => {
                let wanted = index.saturating_add_signed(count);
                // A step that leads nowhere keeps the column.
                if wanted > last || (count < -1 && index < count.unsigned_abs()) {
                    index
                } else {
                    wanted
                }
            }
        };
        self.select(index, false, is_range);
        self.reveals_cursor = true;
    }

    /// Selects the files inside a frame with those selected before, and returns whether that changed anything.
    pub fn select_band(&mut self, indexes: impl Iterator<Item = usize>) -> bool {
        let Some((_, before)) = self.band.as_ref().filter(|_| !self.takes_one) else {
            return false;
        };
        let inside = indexes.map(|index| self.entries[index].path.clone());
        let selected = before.iter().cloned().chain(inside).collect();
        let has_changed = self.selected != selected;
        self.selected = selected;
        has_changed
    }

    pub fn start_band(&mut self, at: Point, is_adding: bool) {
        if !is_adding {
            self.selected.clear();
        }
        self.band = Some((at, self.selected.clone()));
    }

    /// Returns the file the user just used, if only one is selected.
    pub fn only_selected(&self) -> Option<&Entry> {
        match self.selection()[..] {
            [entry] => Some(entry),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TestFolder;

    #[test]
    fn an_opened_folder_forgets_the_names_of_the_last_one() {
        let folder = TestFolder::new("tab-names");
        folder.file("a", "x");
        let entry = Entry::read(folder.path().join("a")).expect("the file exists");
        let effort = crate::choices::Choices::default().effort();
        let waker = Waker::without_window().expect("the system has pipes");
        let mut tab = Tab::new(Location::Folder(folder.path().to_owned()), effort, waker);
        tab.set_entries(vec![entry]);
        tab.name_lines = Some((100.0, vec![1]));
        tab.go_to(Location::Trash);
        assert!(tab.entries.is_empty() && tab.name_lines.is_none());
    }
}

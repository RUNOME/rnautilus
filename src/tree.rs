//! Folders that are open inside a list, with their files below them.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use crate::entry::Entry;

/// The folders of a list whose files are shown too, where a folder comes before those in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenFolders(BTreeSet<PathBuf>);

impl OpenFolders {
    pub fn contains(&self, folder: &Path) -> bool {
        self.0.contains(folder)
    }

    pub fn iter(&self) -> impl Iterator<Item = &PathBuf> {
        self.0.iter()
    }

    pub fn open(&mut self, folder: PathBuf) {
        self.0.insert(folder);
    }

    /// Closes a folder with all that are open inside it.
    pub fn close(&mut self, folder: &Path) {
        self.0.retain(|open| !open.starts_with(folder));
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Puts the files of open folders below them and leaves out what is in closed ones.
    pub fn nest(&self, root: &Path, entries: impl Iterator<Item = Entry>) -> Vec<Entry> {
        let mut by_folder: HashMap<PathBuf, Vec<Entry>> = HashMap::new();
        for entry in entries {
            let folder = entry.path.parent().unwrap_or(root).to_owned();
            by_folder.entry(folder).or_default().push(entry);
        }
        let mut nested = Vec::new();
        let mut waiting = by_folder.remove(root).unwrap_or_default();
        waiting.reverse();
        while let Some(entry) = waiting.pop() {
            if self.contains(&entry.path) {
                let inner = by_folder.remove(&entry.path).unwrap_or_default();
                waiting.extend(inner.into_iter().rev());
            }
            nested.push(entry);
        }
        nested
    }
}

/// Returns how many folders of the list a file is in.
pub fn depth(root: &Path, file: &Path) -> usize {
    let inner = file.strip_prefix(root).map_or(0, |inner| inner.components().count());
    inner.saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::files::tests::TestFolder;

    #[test]
    fn files_stand_below_their_open_folder() {
        let folder = TestFolder::new("tree");
        let root = folder.path();
        fs::create_dir_all(root.join("b/c")).expect("the folder is writable");
        let files = ["a", "b", "b/c", "b/c/deep", "b/x", "z"];
        for file in ["a", "b/c/deep", "b/x", "z"] {
            folder.file(file, "");
        }
        let read = |name: &&str| Entry::read(root.join(name)).expect("the file exists");
        let mut open = OpenFolders::default();
        let names = |open: &OpenFolders| {
            let nested = open.nest(root, files.iter().map(read));
            let names = nested
                .iter()
                .map(|entry| format!("{}{}", depth(root, &entry.path), entry.name));
            names.collect::<Vec<_>>()
        };
        assert_eq!(names(&open), ["0a", "0b", "0z"]);
        open.open(root.join("b"));
        assert_eq!(names(&open), ["0a", "0b", "1c", "1x", "0z"]);
        open.open(root.join("b/c"));
        assert_eq!(names(&open), ["0a", "0b", "1c", "2deep", "1x", "0z"]);
        open.close(&root.join("b"));
        assert_eq!(open, OpenFolders::default());
    }
}

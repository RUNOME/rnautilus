//! Makes new names for many files at once.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use jiff::{Timestamp, tz::TimeZone};

use crate::entry::Entry;

/// The longest name disks can keep.
const MAX_NAME_BYTES: usize = 255;
pub const ORIGINAL: &str = "[Original file name]";

/// What a mark in a template stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Original,
    /// The place of the file with at least this many digits.
    Number(usize),
    Created,
    Modified,
}

/// The marks of a template with what the menu calls them.
const MARKS: [(&str, &str, Part); 6] = [
    (ORIGINAL, "Original File Name", Part::Original),
    ("[1, 2, 3]", "1, 2, 3, 4", Part::Number(1)),
    ("[01, 02, 03]", "01, 02, 03, 04", Part::Number(2)),
    ("[001, 002, 003]", "001, 002, 003, 004", Part::Number(3)),
    ("[Creation date]", "Creation Date", Part::Created),
    ("[Modification date]", "Modification Date", Part::Modified),
];

/// Returns the marks with what the menu calls them.
pub fn marks() -> impl Iterator<Item = (&'static str, &'static str)> {
    MARKS.iter().map(|(mark, name, _)| (*mark, *name))
}

/// How new names come from the old ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way<'a> {
    Template(&'a str),
    Replace { old: &'a str, new: &'a str },
}

/// Splits a name into the part that changes and its ending.
fn split(entry: &Entry) -> (&str, &str) {
    if entry.is_folder() {
        return (&entry.name, "");
    }
    let stem = Path::new(&entry.name).file_stem().map_or(0, |stem| stem.len());
    entry.name.split_at(stem)
}

fn part_text(part: Part, entry: &Entry, place: usize) -> String {
    let date = |time: Option<std::time::SystemTime>| {
        let time = time.and_then(|time| Timestamp::try_from(time).ok());
        time.map(|time| {
            time.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
    };
    match part {
        Part::Original => split(entry).0.to_owned(),
        Part::Number(digits) => format!("{:0digits$}", place + 1),
        Part::Created => date(entry.created_at.or(entry.modified_at)),
        Part::Modified => date(entry.modified_at),
    }
}

/// Fills the marks of a template for one file, without looking for marks in what is filled in.
fn fill(template: &str, entry: &Entry, place: usize) -> String {
    let mut name = String::new();
    let mut rest = template;
    while !rest.is_empty() {
        let mark = MARKS.iter().find(|(mark, ..)| rest.starts_with(mark));
        if let Some((mark, _, part)) = mark {
            name += &part_text(*part, entry, place);
            rest = &rest[mark.len()..];
            continue;
        }
        let next = rest.chars().next().map_or(rest.len(), char::len_utf8);
        name += &rest[..next];
        rest = &rest[next..];
    }
    name
}

/// Returns the new name of each file.
pub fn new_names(entries: &[Entry], way: Way) -> Vec<String> {
    let names = entries.iter().enumerate();
    names
        .map(|(place, entry)| match way {
            Way::Template(template) => fill(template, entry, place) + split(entry).1,
            Way::Replace { old: "", .. } => entry.name.clone(),
            Way::Replace { old, new } => entry.name.replace(old, new),
        })
        .collect()
}

/// Returns the old and new paths of the files whose names change.
pub fn changes(entries: &[Entry], names: &[String]) -> Vec<(PathBuf, PathBuf)> {
    let pairs = entries.iter().zip(names).filter(|(entry, name)| entry.name != **name);
    pairs
        .map(|(entry, name)| (entry.path.clone(), entry.path.with_file_name(name)))
        .collect()
}

/// Says why some new names cannot be used.
pub fn problem_with(entries: &[Entry], names: &[String]) -> Option<String> {
    let mut targets = HashSet::new();
    let sources: HashSet<&PathBuf> = entries.iter().map(|entry| &entry.path).collect();
    for (entry, name) in entries.iter().zip(names) {
        if name.is_empty() || name == "." || name == ".." {
            return Some(format!("“{}” would have no name.", entry.name));
        }
        if name.contains('/') {
            return Some("Names cannot contain “/”.".to_owned());
        }
        if name.len() > MAX_NAME_BYTES {
            return Some(format!("“{name}” is too long."));
        }
        let target = entry.path.parent().unwrap_or(Path::new("/")).join(name);
        if !sources.contains(&target) && target.symlink_metadata().is_ok() {
            return Some(format!("“{name}” would conflict with an existing file."));
        }
        if !targets.insert(target) {
            return Some(format!("“{name}” would not be a unique new name."));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{entry::read_folder, files::tests::TestFolder};

    /// Returns the files of a folder in the order of their names.
    fn entries(folder: &TestFolder) -> Vec<Entry> {
        let mut entries = read_folder(folder.path()).expect("the folder is readable");
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        entries
    }

    #[test]
    fn templates_keep_the_ending_and_count() {
        let folder = TestFolder::new("names-template");
        for name in ["a.txt", "b.tar", "[1, 2, 3]"] {
            folder.file(name, "");
        }
        let entries = entries(&folder);
        let names = new_names(&entries, Way::Template("[01, 02, 03] é [Original file name]"));
        assert_eq!(names, ["01 é [1, 2, 3]", "02 é a.txt", "03 é b.tar"]);
        assert_eq!(problem_with(&entries, &names), None);
    }

    #[test]
    fn text_is_replaced_and_nothing_happens_without_text() {
        let folder = TestFolder::new("names-replace");
        folder.file("one one.txt", "");
        let entries = entries(&folder);
        let way = Way::Replace { old: "one", new: "1" };
        assert_eq!(new_names(&entries, way), ["1 1.txt"]);
        let way = Way::Replace { old: "", new: "1" };
        let same = new_names(&entries, way);
        assert_eq!(same, ["one one.txt"]);
        assert!(changes(&entries, &same).is_empty());
    }

    #[test]
    fn names_that_would_clash_are_refused() {
        let folder = TestFolder::new("names-clash");
        for name in ["a", "b", "taken"] {
            folder.file(name, "");
        }
        let some = &entries(&folder)[..2];
        let names = |names: [&str; 2]| names.map(str::to_owned);
        assert!(problem_with(some, &names(["c", "c"])).is_some());
        assert!(problem_with(some, &names(["taken", "c"])).is_some());
        assert!(problem_with(some, &names(["", "c"])).is_some());
        assert_eq!(problem_with(some, &names(["b", "a"])), None);
    }
}

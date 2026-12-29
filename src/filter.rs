//! Decides which files a program can use.

use std::path::Path;

use mime_guess::{Mime, mime};
use serde::{Deserialize, Serialize};
use zbus::Type;

use crate::entry::Entry;

/// How the desktop portal marks a rule for names and one for types.
const NAME_RULE: u32 = 0;
const TYPE_RULE: u32 = 1;

/// A named group of rules, where a file has to follow only one of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FileFilter {
    pub name: String,
    pub rules: Vec<(u32, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Everything,
    Folders,
    /// Folders and the files that follow the rules.
    Matching(FileFilter),
}

impl Shown {
    pub fn contains(&self, entry: &Entry) -> bool {
        match self {
            Shown::Everything => true,
            Shown::Folders => entry.is_folder(),
            Shown::Matching(filter) => entry.is_folder() || filter.matches(&entry.path),
        }
    }
}

impl FileFilter {
    fn matches(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let guess = mime_guess::from_path(path);
        self.rules.iter().any(|(kind, rule)| match *kind {
            NAME_RULE => matches_pattern(rule, &name),
            TYPE_RULE => {
                let is_anything = matches!(rule.as_str(), "*/*" | "application/octet-stream");
                is_anything || guess.iter().any(|found| is_of_type(&found, rule))
            }
            _ => false,
        })
    }
}

fn is_of_type(found: &Mime, wanted: &str) -> bool {
    let Some((group, kind)) = wanted.split_once('/') else {
        return false;
    };
    // Every kind of text can be read as plain text.
    let is_whole_group = kind == "*" || (found.type_() == mime::TEXT && kind == "plain");
    found.type_() == group && (is_whole_group || found.essence_str() == wanted)
}

#[derive(Debug, PartialEq)]
enum Part {
    /// Any number of letters.
    Many,
    One,
    Letter(char),
    /// One of the letters in the ranges, or none of them.
    Set {
        ranges: Vec<(char, char)>,
        is_inverted: bool,
    },
}

impl Part {
    fn accepts(&self, letter: char) -> bool {
        match self {
            Part::Many | Part::One => true,
            Part::Letter(wanted) => *wanted == letter,
            Part::Set { ranges, is_inverted } => {
                let is_inside = ranges.iter().any(|(first, last)| (*first..=*last).contains(&letter));
                is_inside != *is_inverted
            }
        }
    }
}

/// Reads what stands between brackets, and returns how many letters that took.
fn read_set(letters: &[char]) -> Option<(Part, usize)> {
    let is_inverted = matches!(letters.first(), Some('!' | '^'));
    let start = usize::from(is_inverted);
    // A bracket right at the start is an ordinary letter.
    let length = letters.get(start + 1..)?.iter().position(|letter| *letter == ']')? + 1;
    let mut inside = &letters[start..start + length];
    let mut ranges = Vec::new();
    while let Some((&first, rest)) = inside.split_first() {
        if let ['-', last, after @ ..] = rest {
            ranges.push((first, *last));
            inside = after;
        } else {
            ranges.push((first, first));
            inside = rest;
        }
    }
    Some((Part::Set { ranges, is_inverted }, start + length + 1))
}

fn parts_of(pattern: &str) -> Vec<Part> {
    let letters: Vec<char> = pattern.to_lowercase().chars().collect();
    let mut parts = Vec::new();
    let mut rest = letters.as_slice();
    while let Some((&letter, after)) = rest.split_first() {
        rest = after;
        let part = match letter {
            '*' => Part::Many,
            '?' => Part::One,
            '[' => match read_set(after) {
                Some((set, count)) => {
                    rest = &after[count..];
                    set
                }
                None => Part::Letter('['),
            },
            other => Part::Letter(other),
        };
        parts.push(part);
    }
    parts
}

/// Compares a name with a pattern such as "*.tar.?z" without regard to capital letters.
fn matches_pattern(pattern: &str, name: &str) -> bool {
    let parts = parts_of(pattern);
    let letters: Vec<char> = name.to_lowercase().chars().collect();
    let (mut part, mut letter) = (0, 0);
    // Where to go on when the letters after the last star do not fit.
    let mut retry: Option<(usize, usize)> = None;
    while letter < letters.len() {
        match parts.get(part) {
            Some(Part::Many) => {
                retry = Some((part + 1, letter));
                part += 1;
            }
            Some(wanted) if wanted.accepts(letters[letter]) => {
                part += 1;
                letter += 1;
            }
            _ => {
                let Some((after_star, taken)) = retry else {
                    return false;
                };
                retry = Some((after_star, taken + 1));
                (part, letter) = (after_star, taken + 1);
            }
        }
    }
    parts[part..].iter().all(|part| *part == Part::Many)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_patterns() {
        for (pattern, name) in [
            ("*", ""),
            ("*.png", "Photo.PNG"),
            ("*.tar.?z", "a.tar.tar.gz"),
            ("*.[pP][nN][gG]", "x.png"),
            ("[!a-c]*", "dog"),
            ("[]]", "]"),
            ("a[b", "a[b"),
            ("*ab*ab", "ababxab"),
        ] {
            assert!(matches_pattern(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("*.png", "png"),
            ("*.png", "a.png.txt"),
            ("[!a-c]*", "bird"),
            ("?", ""),
            ("", "a"),
        ] {
            assert!(!matches_pattern(pattern, name), "{pattern} {name}");
        }
    }

    #[test]
    fn a_pattern_with_many_stars_is_still_quick() {
        let pattern = "*a".repeat(50) + "b";
        assert!(!matches_pattern(&pattern, &"a".repeat(255)));
    }

    #[test]
    fn types_are_recognized_by_the_ending() {
        let filter = |rule: &str| FileFilter {
            name: String::new(),
            rules: vec![(TYPE_RULE, rule.to_owned())],
        };
        assert!(filter("image/*").matches(Path::new("a.jpg")));
        assert!(filter("image/png").matches(Path::new("a.png")));
        assert!(filter("text/plain").matches(Path::new("a.html")));
        assert!(filter("application/octet-stream").matches(Path::new("unknown")));
        assert!(!filter("image/png").matches(Path::new("a.jpg")));
        assert!(!filter("image/*").matches(Path::new("a")));
    }
}

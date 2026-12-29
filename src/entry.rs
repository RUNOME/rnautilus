//! What a folder contains, and how it is described and put in order.

use std::{
    cmp::Ordering,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use mime_guess::mime;

use crate::trash::TrashItem;

const ANY_EXECUTE_BIT: u32 = 0o111;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Picture,
    Audio,
    Video,
    Font,
    Archive,
    Text,
    Script,
    Page,
    Document,
    Sheet,
    Slides,
    Program,
    Other,
    BrokenLink,
}

const ARCHIVES: [&str; 14] = [
    "7z", "bz2", "deb", "gz", "iso", "jar", "rar", "rpm", "tar", "tgz", "txz", "xz", "zip", "zst",
];
const SCRIPTS: [&str; 6] = ["bash", "fish", "js", "py", "rb", "sh"];
const DOCUMENTS: [&str; 6] = ["doc", "docx", "epub", "odt", "pdf", "rtf"];
const SHEETS: [&str; 4] = ["csv", "ods", "xls", "xlsx"];
const SLIDES: [&str; 3] = ["odp", "ppt", "pptx"];
const SOURCES: [&str; 6] = ["conf", "ini", "json", "lock", "log", "toml"];

impl Kind {
    /// Recognizes a file by its name.
    fn from_name(path: &Path) -> Self {
        let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let groups: [(&[&str], Kind); 6] = [
            (&ARCHIVES, Kind::Archive),
            (&SCRIPTS, Kind::Script),
            (&DOCUMENTS, Kind::Document),
            (&SHEETS, Kind::Sheet),
            (&SLIDES, Kind::Slides),
            (&SOURCES, Kind::Text),
        ];
        let known = groups.iter().find(|(names, _)| names.contains(&extension.as_str()));
        if let Some((_, kind)) = known {
            return *kind;
        }
        let guess = mime_guess::from_path(path).first();
        let Some(guess) = guess else {
            return Kind::Other;
        };
        match guess.type_() {
            mime::IMAGE => Kind::Picture,
            mime::AUDIO => Kind::Audio,
            mime::VIDEO => Kind::Video,
            mime::FONT => Kind::Font,
            mime::TEXT if guess.subtype() == mime::HTML => Kind::Page,
            mime::TEXT => Kind::Text,
            _ => Kind::Other,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Kind::Folder => "folder",
            Kind::Picture => "image-x-generic",
            Kind::Audio => "audio-x-generic",
            Kind::Video => "video-x-generic",
            Kind::Font => "font-x-generic",
            Kind::Archive => "package-x-generic",
            Kind::Text => "text-x-generic",
            Kind::Script => "text-x-script",
            Kind::Page => "text-html",
            Kind::Document => "x-office-document",
            Kind::Sheet => "x-office-spreadsheet",
            Kind::Slides => "x-office-presentation",
            Kind::Program => "application-x-executable",
            Kind::Other => "application-x-generic",
            Kind::BrokenLink => "inode-symlink",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Folder => "Folder",
            Kind::Picture => "Picture",
            Kind::Audio => "Audio",
            Kind::Video => "Video",
            Kind::Font => "Font",
            Kind::Archive => "Archive",
            Kind::Text => "Text",
            Kind::Script => "Script",
            Kind::Page => "Web page",
            Kind::Document => "Document",
            Kind::Sheet => "Spreadsheet",
            Kind::Slides => "Presentation",
            Kind::Program => "Program",
            Kind::Other => "File",
            Kind::BrokenLink => "Broken link",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub kind: Kind,
    pub is_link: bool,
    pub is_hidden: bool,
    pub size_bytes: u64,
    pub modified_at: Option<SystemTime>,
    pub mode: u32,
    /// Where the file came from if it is in the trash.
    pub trashed: Option<TrashItem>,
}

impl Entry {
    pub fn read(path: PathBuf) -> io::Result<Self> {
        let own = fs::symlink_metadata(&path)?;
        // A link is shown as what it leads to.
        let target = fs::metadata(&path).ok();
        let data = target.as_ref().unwrap_or(&own);
        let mode = data.permissions().mode();
        let mut kind = Kind::from_name(&path);
        if own.is_symlink()
            && kind == Kind::Other
            && let Ok(target) = fs::canonicalize(&path)
        {
            kind = Kind::from_name(&target);
        }
        if target.is_none() {
            kind = Kind::BrokenLink;
        } else if data.is_dir() {
            kind = Kind::Folder;
        } else if kind == Kind::Other && data.is_file() && mode & ANY_EXECUTE_BIT != 0 {
            kind = Kind::Program;
        }
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            is_hidden: name.starts_with('.'),
            name,
            kind,
            is_link: own.is_symlink(),
            size_bytes: if data.is_file() { data.len() } else { 0 },
            modified_at: data.modified().ok(),
            mode,
            trashed: None,
            path,
        })
    }

    pub fn is_folder(&self) -> bool {
        self.kind == Kind::Folder
    }

    pub fn size_text(&self) -> String {
        if self.is_folder() {
            String::new()
        } else {
            size_text(self.size_bytes)
        }
    }

    pub fn modified_text(&self) -> String {
        let time = self.modified_at.and_then(|time| Timestamp::try_from(time).ok());
        time.map(|time| time_text(&time.to_zoned_datetime(TimeZone::system()), &ZonedDateTime::now()))
            .unwrap_or_default()
    }
}

/// Lists a folder in the order the disk has it.
pub fn read_folder(folder: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for found in fs::read_dir(folder)? {
        match Entry::read(found?.path()) {
            Ok(entry) => entries.push(entry),
            // Another program can delete a file while the folder is read.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(%error, "A file cannot be shown"),
        }
    }
    Ok(entries)
}

/// Writes a size with three digits, as in 1.25 MB.
pub fn size_text(bytes: u64) -> String {
    const STEP: f64 = 1000.0;
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if bytes == 1 {
        return "1 byte".to_owned();
    }
    let mut size = bytes as f64;
    if size < STEP {
        return format!("{bytes} bytes");
    }
    let mut unit = "";
    for name in UNITS {
        size /= STEP;
        unit = name;
        if size < STEP {
            break;
        }
    }
    format!("{size:.1} {unit}")
}

fn time_text(time: &ZonedDateTime, now: &ZonedDateTime) -> String {
    let yesterday = now.date().yesterday().ok();
    if time.date() == now.date() {
        time.strftime("Today %H:%M").to_string()
    } else if Some(time.date()) == yesterday {
        time.strftime("Yesterday %H:%M").to_string()
    } else if time.year() == now.year() {
        time.strftime("%b %-d %H:%M").to_string()
    } else {
        time.strftime("%b %-d, %Y").to_string()
    }
}

/// Writes permissions the way the ls command does.
pub fn permissions_text(mode: u32) -> String {
    const BITS: [char; 9] = ['r', 'w', 'x', 'r', 'w', 'x', 'r', 'w', 'x'];
    let last = BITS.len() - 1;
    let is_set = |index: usize| mode >> (last - index) & 1 == 1;
    let letters = BITS.iter().enumerate();
    letters
        .map(|(index, letter)| if is_set(index) { *letter } else { '-' })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    #[default]
    Name,
    Modified,
    Size,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Order {
    pub by: SortBy,
    pub is_reversed: bool,
}

impl Order {
    /// Sorts by a column, and the other way around if it is used already.
    pub fn choose(&mut self, by: SortBy) {
        self.is_reversed = self.by == by && !self.is_reversed;
        self.by = by;
    }

    /// Puts folders first and then follows the chosen column.
    pub fn sort(self, entries: &mut [Entry]) {
        entries.sort_by(|a, b| {
            let by_column = match self.by {
                SortBy::Name => Ordering::Equal,
                // The newest and the largest are what a user looks for first.
                SortBy::Modified => b.modified_at.cmp(&a.modified_at),
                SortBy::Size => b.size_bytes.cmp(&a.size_bytes),
            };
            let order = by_column.then_with(|| compare_names(&a.name, &b.name));
            let order = if self.is_reversed { order.reverse() } else { order };
            b.is_folder().cmp(&a.is_folder()).then(order)
        });
    }
}

/// Takes the digits at the start of a text and returns them without leading zeros.
fn take_number<'a>(text: &mut &'a str) -> &'a str {
    let end = text.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(text.len());
    let (number, rest) = text.split_at(end);
    *text = rest;
    number.trim_start_matches('0')
}

/// Compares names so that file 2 comes before file 10.
fn compare_names(first: &str, second: &str) -> Ordering {
    let (first_folded, second_folded) = (first.to_lowercase(), second.to_lowercase());
    let (mut a, mut b) = (first_folded.as_str(), second_folded.as_str());
    loop {
        let (Some(letter_a), Some(letter_b)) = (a.chars().next(), b.chars().next()) else {
            return a.len().cmp(&b.len()).then_with(|| first.cmp(second));
        };
        let order = if letter_a.is_ascii_digit() && letter_b.is_ascii_digit() {
            let (number_a, number_b) = (take_number(&mut a), take_number(&mut b));
            number_a.len().cmp(&number_b.len()).then_with(|| number_a.cmp(number_b))
        } else {
            a = &a[letter_a.len_utf8()..];
            b = &b[letter_b.len_utf8()..];
            letter_a.cmp(&letter_b)
        };
        if order.is_ne() {
            return order;
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn names_with_numbers_are_in_the_order_people_expect() {
        let mut names = ["b", "File 10", "file 2", "file 02", "É", "file", "10", "9"];
        names.sort_by(|a, b| compare_names(a, b));
        assert_eq!(names, ["9", "10", "b", "file", "file 02", "file 2", "File 10", "É"]);
    }

    #[test]
    fn folders_stay_first_in_every_order() {
        let entry = |name: &str, kind: Kind, size_bytes: u64| Entry {
            path: PathBuf::from(name),
            name: name.to_owned(),
            kind,
            is_link: false,
            is_hidden: false,
            size_bytes,
            modified_at: None,
            mode: 0,
            trashed: None,
        };
        let mut entries = [
            entry("a", Kind::Text, 1),
            entry("b", Kind::Text, 9),
            entry("z", Kind::Folder, 0),
        ];
        let mut order = Order::default();
        order.choose(SortBy::Size);
        order.sort(&mut entries);
        assert_eq!(entries.each_ref().map(|entry| entry.name.as_str()), ["z", "b", "a"]);
        order.choose(SortBy::Size);
        order.sort(&mut entries);
        assert_eq!(entries.each_ref().map(|entry| entry.name.as_str()), ["z", "a", "b"]);
    }

    #[test]
    fn sizes_times_and_permissions_are_easy_to_read() {
        assert_eq!(size_text(1), "1 byte");
        assert_eq!(size_text(999), "999 bytes");
        assert_eq!(size_text(1_250_000), "1.2 MB");
        assert_eq!(permissions_text(0o100_754), "rwxr-xr--");
        let at = |day: jiff::civil::Date| {
            day.at(9, 5, 0, 0)
                .to_zoned_datetime(TimeZone::UTC)
                .expect("the date is right")
        };
        let now = at(date(2026, 1, 1));
        assert_eq!(time_text(&now, &now), "Today 09:05");
        assert_eq!(time_text(&at(date(2025, 12, 31)), &now), "Yesterday 09:05");
        assert_eq!(time_text(&at(date(2025, 12, 3)), &now), "Dec 3, 2025");
    }

    #[test]
    fn files_are_recognized_by_their_name() {
        let kinds = [
            ("photo.JPG", Kind::Picture),
            ("notes.txt", Kind::Text),
            ("a.tar.gz", Kind::Archive),
            ("page.html", Kind::Page),
            ("paper.pdf", Kind::Document),
            ("unknown", Kind::Other),
        ];
        for (name, kind) in kinds {
            assert_eq!(Kind::from_name(Path::new(name)), kind, "{name}");
        }
    }
}

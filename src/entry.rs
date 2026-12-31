//! What a folder contains, and how it is described and put in order.

use std::{
    cmp::Ordering,
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use mime_guess::mime;
use serde::{Deserialize, Serialize};

use crate::{columns::Column, trash::TrashItem};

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
    /// How many files a folder has, once somebody counted them.
    pub item_count: Option<usize>,
    pub modified_at: Option<SystemTime>,
    pub accessed_at: Option<SystemTime>,
    pub created_at: Option<SystemTime>,
    pub mode: u32,
    pub user_id: u32,
    pub group_id: u32,
    /// When the file came into the trash or was used, in the lists of such files.
    pub listed_at: Option<SystemTime>,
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
            item_count: None,
            modified_at: data.modified().ok(),
            accessed_at: data.accessed().ok(),
            created_at: data.created().ok(),
            mode,
            user_id: data.uid(),
            group_id: data.gid(),
            listed_at: None,
            trashed: None,
            path,
        })
    }

    pub fn is_folder(&self) -> bool {
        self.kind == Kind::Folder
    }

    /// Writes the size of a file or how many files are in a folder.
    pub fn size_text(&self) -> String {
        if self.is_folder() {
            self.item_count.map(items_text).unwrap_or_default()
        } else {
            size_text(self.size_bytes)
        }
    }
}

pub fn items_text(count: usize) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    }
}

impl Entry {
    /// Returns the name programs use for the kind of file.
    pub fn detailed_kind(&self) -> String {
        if self.is_folder() {
            return "inode/directory".to_owned();
        }
        let guess = mime_guess::from_path(&self.path).first();
        guess.map_or_else(|| "application/octet-stream".to_owned(), |kind| kind.to_string())
    }
}

/// Counts what the folders of a list hold as long as that is wanted, and returns whether all are counted.
pub fn count_items(entries: &mut [Entry], is_wanted: &dyn Fn() -> bool) -> bool {
    for entry in entries.iter_mut().filter(|entry| entry.is_folder()) {
        if entry.item_count.is_some() {
            continue;
        }
        if !is_wanted() {
            return false;
        }
        entry.item_count = fs::read_dir(&entry.path).ok().map(Iterator::count);
    }
    true
}

/// How dates and times are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeStyle {
    pub is_clock_24h: bool,
    /// Whether the date is always written in full.
    pub is_exact: bool,
}

impl TimeStyle {
    pub fn text(self, time: Option<SystemTime>) -> String {
        let time = time.and_then(|time| Timestamp::try_from(time).ok());
        time.map(|time| self.format(&time.to_zoned_datetime(TimeZone::system()), &ZonedDateTime::now()))
            .unwrap_or_default()
    }

    /// Writes a time with its seconds.
    pub fn full_text(self, time: Option<SystemTime>) -> String {
        let time = time.and_then(|time| Timestamp::try_from(time).ok());
        let clock = if self.is_clock_24h {
            "%H:%M:%S"
        } else {
            "%-I:%M:%S\u{202f}%p"
        };
        time.map(|time| {
            let time = time.to_zoned_datetime(TimeZone::system());
            time.strftime(&format!("%-m/%-d/%Y, {clock}")).to_string()
        })
        .unwrap_or_default()
    }

    fn format(self, time: &ZonedDateTime, now: &ZonedDateTime) -> String {
        const DAYS_WITH_NAME: i32 = 7;
        let clock = if self.is_clock_24h { "%H:%M" } else { "%-I:%M\u{202f}%p" };
        let days = now
            .date()
            .since(time.date())
            .map_or(DAYS_WITH_NAME, |span| span.get_days());
        let format = match days {
            _ if self.is_exact => format!("%-m/%-d/%Y, {clock}"),
            0 => format!("Today, {clock}"),
            1 => format!("Yesterday, {clock}"),
            2..DAYS_WITH_NAME => return format!("{days} days ago"),
            _ if time.year() == now.year() => "%b %-d".to_owned(),
            _ => "%b %-d, %Y".to_owned(),
        };
        time.strftime(&format).to_string()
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

/// Writes permissions the way the ls command does.
pub fn permissions_text(mode: u32) -> String {
    /// The parts of a mode that say what kind of file it is.
    const KIND_BITS: u32 = 0o170_000;
    const FOLDER: u32 = 0o040_000;
    const BITS: [char; 9] = ['r', 'w', 'x', 'r', 'w', 'x', 'r', 'w', 'x'];
    let last = BITS.len() - 1;
    let is_set = |index: usize| mode >> (last - index) & 1 == 1;
    let letters = BITS.iter().enumerate();
    let kind = if mode & KIND_BITS == FOLDER { 'd' } else { '-' };
    let letters = letters.map(|(index, letter)| if is_set(index) { *letter } else { '-' });
    std::iter::once(kind).chain(letters).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Order {
    pub by: Column,
    pub is_reversed: bool,
}

/// Which files of a folder are shown, and in what order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Arrangement {
    pub order: Order,
    pub shows_hidden: bool,
    pub has_folders_first: bool,
    /// Whether folders open inside the list.
    pub is_tree: bool,
}

impl Order {
    /// Sorts by a column, and the other way around if it is used already.
    pub fn choose(&mut self, by: Column) {
        self.is_reversed = self.by == by && !self.is_reversed;
        self.by = by;
    }

    pub fn sort(self, entries: &mut [Entry], has_folders_first: bool) {
        entries.sort_by(|a, b| {
            let order = self.by.compare(a, b).then_with(|| compare_names(&a.name, &b.name));
            let order = if self.is_reversed { order.reverse() } else { order };
            let by_folder = b.is_folder().cmp(&a.is_folder());
            if has_folders_first {
                by_folder.then(order)
            } else {
                order
            }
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
    fn folders_stay_first_in_every_order_if_the_user_wants_that() {
        let entry = |name: &str, kind: Kind, size_bytes: u64| Entry {
            path: PathBuf::from(name),
            name: name.to_owned(),
            kind,
            is_link: false,
            is_hidden: false,
            size_bytes,
            item_count: None,
            modified_at: None,
            accessed_at: None,
            created_at: None,
            mode: 0,
            user_id: 0,
            group_id: 0,
            listed_at: None,
            trashed: None,
        };
        let mut entries = [
            entry("a", Kind::Text, 1),
            entry("b", Kind::Text, 9),
            entry("z", Kind::Folder, 0),
        ];
        let mut order = Order::default();
        order.choose(Column::Size);
        order.sort(&mut entries, true);
        assert_eq!(entries.each_ref().map(|entry| entry.name.as_str()), ["z", "b", "a"]);
        order.choose(Column::Size);
        order.sort(&mut entries, true);
        assert_eq!(entries.each_ref().map(|entry| entry.name.as_str()), ["z", "a", "b"]);
        Order::default().sort(&mut entries, false);
        assert_eq!(entries.each_ref().map(|entry| entry.name.as_str()), ["a", "b", "z"]);
    }

    #[test]
    fn sizes_times_and_permissions_are_easy_to_read() {
        assert_eq!(size_text(1), "1 byte");
        assert_eq!(size_text(999), "999 bytes");
        assert_eq!(size_text(1_250_000), "1.2 MB");
        assert_eq!(permissions_text(0o100_754), "-rwxr-xr--");
        assert_eq!(permissions_text(0o040_700), "drwx------");
        let at = |day: jiff::civil::Date| {
            day.at(9, 5, 0, 0)
                .to_zoned_datetime(TimeZone::UTC)
                .expect("the date is right")
        };
        let now = at(date(2026, 1, 1));
        let style = TimeStyle::default();
        assert_eq!(style.format(&now, &now), "Today, 9:05\u{202f}AM");
        assert_eq!(style.format(&at(date(2025, 12, 31)), &now), "Yesterday, 9:05\u{202f}AM");
        assert_eq!(style.format(&at(date(2025, 12, 29)), &now), "3 days ago");
        assert_eq!(style.format(&at(date(2025, 12, 3)), &now), "Dec 3, 2025");
        let exact = TimeStyle {
            is_clock_24h: true,
            is_exact: true,
        };
        assert_eq!(exact.format(&now, &now), "1/1/2026, 09:05");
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

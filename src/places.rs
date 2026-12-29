//! The folders on the side of the window.

use std::{
    env,
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Where disks appear that the user plugged in.
const DRIVE_FOLDERS: [&str; 3] = ["/run/media", "/media", "/mnt"];
/// File systems without files of the user.
const SYSTEM_KINDS: [&str; 19] = [
    "autofs",
    "binfmt_misc",
    "bpf",
    "cgroup2",
    "configfs",
    "debugfs",
    "devpts",
    "devtmpfs",
    "efivarfs",
    "fuse.portal",
    "fusectl",
    "hugetlbfs",
    "mqueue",
    "nsfs",
    "proc",
    "pstore",
    "securityfs",
    "sysfs",
    "tracefs",
];
/// The user's folders by their key in the settings file.
const USER_FOLDERS: [(&str, &str); 6] = [
    ("DESKTOP", "user-desktop-symbolic"),
    ("DOCUMENTS", "folder-documents-symbolic"),
    ("DOWNLOAD", "folder-download-symbolic"),
    ("MUSIC", "folder-music-symbolic"),
    ("PICTURES", "folder-pictures-symbolic"),
    ("VIDEOS", "folder-videos-symbolic"),
];

/// What a tab shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Location {
    Folder(PathBuf),
    Trash,
}

impl Location {
    pub fn name(&self) -> String {
        match self {
            Location::Trash => "Trash".to_owned(),
            Location::Folder(path) if Some(path) == env::home_dir().as_ref() => "Home".to_owned(),
            Location::Folder(path) => {
                let name = path.file_name();
                name.map_or_else(|| "Computer".to_owned(), |name| name.to_string_lossy().into_owned())
            }
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        match self {
            Location::Folder(path) => Some(path),
            Location::Trash => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub symbol: &'static str,
    pub location: Location,
    pub is_drive: bool,
}

/// Finds a folder in the text of the settings file for user folders.
fn user_folder(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let name = format!("XDG_{key}_DIR=");
    let line = text.lines().find_map(|line| line.trim().strip_prefix(&name))?;
    let value = line.trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // A key that leads to the home folder means the user does not have this folder.
    (path != home && path.is_dir()).then_some(path)
}

/// Turns the escapes in the system's list of disks back into letters.
fn unescape(text: &str) -> PathBuf {
    const OCTAL_DIGITS: usize = 3;
    const OCTAL: u32 = 8;
    let mut bytes = Vec::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('\\') {
        bytes.extend(before.as_bytes());
        let number = after
            .get(..OCTAL_DIGITS)
            .and_then(|digits| u8::from_str_radix(digits, OCTAL).ok());
        match number {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[OCTAL_DIGITS..];
            }
            None => {
                bytes.push(b'\\');
                rest = after;
            }
        }
    }
    bytes.extend(rest.as_bytes());
    PathBuf::from(OsStr::from_bytes(&bytes))
}

/// Reads the folders of disks from the system's list.
fn read_mounts(text: &str) -> Vec<PathBuf> {
    const FOLDER_FIELD: usize = 4;
    let folder = |line: &str| {
        let (start, end) = line.split_once(" - ")?;
        let kind = end.split(' ').next()?;
        let folder = unescape(start.split(' ').nth(FOLDER_FIELD)?);
        (!SYSTEM_KINDS.contains(&kind)).then_some(folder)
    };
    let mut folders: Vec<PathBuf> = text.lines().filter_map(folder).collect();
    folders.sort();
    folders.dedup();
    folders
}

/// Returns the folders where disks are attached.
pub fn mounted_folders() -> Vec<PathBuf> {
    match fs::read_to_string("/proc/self/mountinfo") {
        Ok(text) => read_mounts(&text),
        Err(error) => {
            tracing::warn!(%error, "The disks are not known");
            Vec::new()
        }
    }
}

pub fn places() -> Vec<Place> {
    let place = |name: String, symbol: &'static str, location: Location| Place {
        name,
        symbol,
        location,
        is_drive: false,
    };
    let mut places = Vec::new();
    if let Some(home) = env::home_dir() {
        let config = env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
        let text = fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
        places.push(place(
            "Home".to_owned(),
            "user-home-symbolic",
            Location::Folder(home.clone()),
        ));
        for (key, symbol) in USER_FOLDERS {
            if let Some(path) = user_folder(&text, key, &home) {
                let location = Location::Folder(path);
                places.push(place(location.name(), symbol, location));
            }
        }
    }
    places.push(place("Trash".to_owned(), "user-trash-symbolic", Location::Trash));
    let root = Location::Folder(PathBuf::from("/"));
    places.push(place("Computer".to_owned(), "drive-harddisk-symbolic", root));
    let is_drive = |folder: &PathBuf| DRIVE_FOLDERS.iter().any(|parent| folder.starts_with(parent));
    for folder in mounted_folders().into_iter().filter(is_drive) {
        let location = Location::Folder(folder);
        places.push(Place {
            is_drive: true,
            ..place(location.name(), "drive-removable-media-symbolic", location)
        });
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_disks_with_files_are_found() {
        let text = "\
            24 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw\n\
            25 24 0:22 / /proc rw - proc proc rw\n\
            90 24 8:17 / /run/media/me/My\\040Stick rw - vfat /dev/sdb1 rw\n\
            91 24 8:17 / /run/media/me/My\\040Stick rw - vfat /dev/sdb1 rw\n";
        assert_eq!(
            read_mounts(text),
            [PathBuf::from("/"), PathBuf::from("/run/media/me/My Stick")]
        );
        assert_eq!(unescape("a\\b\\134"), PathBuf::from("a\\b\\"));
    }

    #[test]
    fn user_folders_come_from_the_settings_file() {
        let text = "# comment\nXDG_MUSIC_DIR=\"$HOME/\"\nXDG_VIDEOS_DIR=\"/usr\"\nXDG_DESKTOP_DIR=\"$HOME/share\"\n";
        let home = Path::new("/usr");
        assert_eq!(user_folder(text, "DESKTOP", home), Some(PathBuf::from("/usr/share")));
        assert_eq!(
            user_folder(text, "VIDEOS", Path::new("/etc")),
            Some(PathBuf::from("/usr"))
        );
        assert_eq!(user_folder(text, "MUSIC", home), None);
        assert_eq!(user_folder(text, "PICTURES", home), None);
    }
}

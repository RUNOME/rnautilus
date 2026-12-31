//! The folders on the side of the window.

use std::{
    env,
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use runome_settings_daemon::client::drives::{DRIVE_FOLDERS, Drive, is_on};

use crate::{
    bookmarks::{self, Bookmark, Target},
    servers::{Address, Server, connection_name},
};

/// File systems without files of the user.
const SYSTEM_KINDS: &[&str] = &[
    "autofs",
    "binfmt_misc",
    "bpf",
    "cgroup2",
    "configfs",
    "debugfs",
    "devpts",
    "devtmpfs",
    "efivarfs",
    "fuse.gvfsd-fuse",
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
    /// The files that were used last.
    Recent,
    Starred,
    /// The servers with files.
    Network,
    Trash,
}

impl Location {
    pub fn name(&self) -> String {
        match self {
            Location::Trash => "Trash".to_owned(),
            Location::Recent => "Recent".to_owned(),
            Location::Starred => "Starred".to_owned(),
            Location::Network => "Network".to_owned(),
            Location::Folder(path) if Some(path) == env::home_dir().as_ref() => "Home".to_owned(),
            Location::Folder(path) => {
                if let Some(name) = connection_name(path) {
                    return name;
                }
                let name = path.file_name();
                name.map_or_else(|| "Computer".to_owned(), |name| name.to_string_lossy().into_owned())
            }
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        match self {
            Location::Folder(path) => Some(path),
            Location::Recent | Location::Starred | Location::Network | Location::Trash => None,
        }
    }

    /// Returns whether files can be put here.
    pub fn takes_files(&self) -> bool {
        matches!(self, Location::Folder(_) | Location::Trash)
    }
}

/// Something with files that can go away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Device {
    Drive(Drive),
    Server(Server),
}

impl Device {
    /// Returns whether there is something to take out or to leave.
    pub fn is_open(&self) -> bool {
        match self {
            Self::Drive(drive) => drive.folder.is_some(),
            Self::Server(_) => true,
        }
    }

    /// Returns whether a folder is on it.
    pub fn holds(&self, folder: &Path) -> bool {
        match self {
            Self::Drive(drive) => is_on(folder, drive),
            Self::Server(server) => server.holds(folder),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub symbol: &'static str,
    /// What the place shows, or nothing for a disk or a server that is not opened yet.
    pub location: Option<Location>,
    /// Where a folder on another computer is.
    pub address: Option<Address>,
    pub device: Option<Device>,
    /// Whether a line separates the place from those above.
    pub starts_section: bool,
    pub is_bookmark: bool,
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

/// Returns the text of the settings file for user folders.
fn user_folders(home: &Path) -> String {
    let settings = env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    fs::read_to_string(settings.join("user-dirs.dirs")).unwrap_or_default()
}

/// Returns the folder with the files that new documents can start from.
pub fn templates_folder() -> Option<PathBuf> {
    let home = env::home_dir()?;
    user_folder(&user_folders(&home), "TEMPLATES", &home)
        .or_else(|| Some(home.join("Templates")).filter(|folder| folder.is_dir()))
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

/// Returns the place of a bookmark, which is known here only while its server is connected.
fn bookmark_place(bookmark: Bookmark, servers: &[Server]) -> Place {
    let (own_name, symbol, location, address) = match bookmark.target {
        Target::Folder(folder) => {
            let location = Location::Folder(folder);
            (location.name(), "folder-symbolic", Some(location), None)
        }
        Target::Server(address) => {
            let folder = servers.iter().find_map(|server| server.folder_of(&address));
            let name = address.short_name().to_owned();
            (
                name,
                "folder-remote-symbolic",
                folder.map(Location::Folder),
                Some(address),
            )
        }
    };
    let name = if bookmark.name.is_empty() {
        own_name
    } else {
        bookmark.name
    };
    Place {
        name,
        symbol,
        location,
        address,
        device: None,
        starts_section: false,
        is_bookmark: true,
    }
}

/// Lists the folders of the user and the disks.
pub fn places(drives: &[Drive], servers: &[Server]) -> Vec<Place> {
    let place = |name: String, symbol: &'static str, location: Location| Place {
        name,
        symbol,
        location: Some(location),
        address: None,
        device: None,
        starts_section: false,
        is_bookmark: false,
    };
    let mut places = Vec::new();
    let mut folders = Vec::new();
    if let Some(home) = env::home_dir() {
        let text = user_folders(&home);
        places.push(place(
            "Home".to_owned(),
            "user-home-symbolic",
            Location::Folder(home.clone()),
        ));
        places.push(place(
            "Recent".to_owned(),
            "document-open-recent-symbolic",
            Location::Recent,
        ));
        places.push(place("Starred".to_owned(), "starred-symbolic", Location::Starred));
        for (key, symbol) in USER_FOLDERS {
            if let Some(path) = user_folder(&text, key, &home) {
                let location = Location::Folder(path);
                folders.push(place(location.name(), symbol, location));
            }
        }
    }
    places.push(place(
        "Network".to_owned(),
        "network-server-symbolic",
        Location::Network,
    ));
    places.push(place("Trash".to_owned(), "user-trash-symbolic", Location::Trash));
    let is_known = |folder: &Path| {
        let known = places.iter().chain(&folders);
        known
            .filter_map(|place| place.location.as_ref()?.folder())
            .any(|known| known == folder)
    };
    let own: Vec<Place> = bookmarks::all()
        .into_iter()
        .filter(|bookmark| match &bookmark.target {
            Target::Folder(folder) => folder.is_dir() && !is_known(folder),
            Target::Server(_) => true,
        })
        .map(|bookmark| bookmark_place(bookmark, servers))
        .collect();
    folders.extend(own);
    if let Some(first) = folders.first_mut() {
        first.starts_section = true;
    }
    places.append(&mut folders);
    let root = Location::Folder(PathBuf::from("/"));
    places.push(Place {
        starts_section: true,
        ..place("Computer".to_owned(), "drive-harddisk-symbolic", root)
    });
    places.extend(drives.iter().map(|drive| Place {
        name: drive.name.clone(),
        symbol: if drive.is_disc {
            "media-optical-symbolic"
        } else {
            "drive-removable-media-symbolic"
        },
        location: drive.folder.clone().map(Location::Folder),
        address: None,
        device: Some(Device::Drive(drive.clone())),
        starts_section: false,
        is_bookmark: false,
    }));
    // Folders of other computers and programs are no disks, so only the system's list has them.
    let is_other = |folder: &PathBuf| {
        DRIVE_FOLDERS.iter().any(|parent| folder.starts_with(parent))
            && !drives.iter().any(|drive| drive.folder.as_ref() == Some(folder))
    };
    for folder in mounted_folders().into_iter().filter(is_other) {
        let location = Location::Folder(folder);
        places.push(place(location.name(), "folder-remote-symbolic", location));
    }
    places.extend(servers.iter().map(|server| Place {
        device: Some(Device::Server(server.clone())),
        ..place(
            server.name.clone(),
            "folder-remote-symbolic",
            Location::Folder(server.folder.clone()),
        )
    }));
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

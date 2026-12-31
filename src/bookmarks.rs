//! The folders the user keeps on the side, in the list that GTK programs share.

use std::{fs, io, path::PathBuf};

use rtk::{
    file_apps::config_home,
    uri::{file_uri, path_from_uri},
};

use crate::servers::Address;

const LIST: &str = "gtk-3.0/bookmarks";

/// What a bookmark leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Folder(PathBuf),
    /// A folder on another computer, whether it is connected or not.
    Server(Address),
}

impl Target {
    fn read(address: &str) -> Option<Self> {
        path_from_uri(address)
            .map(Self::Folder)
            .or_else(|| Address::parse(address).ok().map(Self::Server))
    }

    fn address(&self) -> String {
        match self {
            Self::Folder(folder) => file_uri(folder),
            Self::Server(address) => address.to_string(),
        }
    }

    /// Returns whether both lead to the same folder, however they are written.
    fn is_same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Server(address), Self::Server(other)) => {
                address.path_from(other).is_some_and(|path| path.as_os_str().is_empty())
            }
            _ => self == other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub target: Target,
    /// Is empty as long as the user gave it no other name.
    pub name: String,
}

fn list() -> io::Result<PathBuf> {
    let home = config_home().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the user has no home folder"))?;
    Ok(home.join(LIST))
}

/// Reads one line, which is an address and maybe a name.
fn read_line(line: &str) -> Option<Bookmark> {
    let (address, name) = line.split_once(' ').unwrap_or((line, ""));
    Some(Bookmark {
        target: Target::read(address)?,
        name: name.trim().to_owned(),
    })
}

fn read_text() -> io::Result<String> {
    match fs::read_to_string(list()?) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

/// Returns the folders of the list, of which those with an unknown kind of address are left out.
pub fn all() -> Vec<Bookmark> {
    let text = read_text().unwrap_or_else(|error| {
        tracing::warn!(%error, "The bookmarks cannot be read");
        String::new()
    });
    text.lines().filter_map(read_line).collect()
}

/// Returns the list with a folder at its end or without it, where all other lines stay as they are.
fn with_change(text: &str, target: &Target, is_wanted: bool) -> String {
    let is_other = |line: &&str| read_line(line).is_none_or(|bookmark| !bookmark.target.is_same_as(target));
    let mut lines: Vec<String> = text.lines().filter(is_other).map(str::to_owned).collect();
    if is_wanted {
        lines.push(target.address());
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// Puts a folder into the list or takes it out.
pub fn change(target: &Target, is_wanted: bool) -> io::Result<()> {
    let list = list()?;
    let text = with_change(&read_text()?, target, is_wanted);
    if let Some(parent) = list.parent() {
        fs::create_dir_all(parent)?;
    }
    let new = list.with_extension("new");
    fs::write(&new, text)?;
    fs::rename(new, list)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "file:///home/zoe/My%20Work Office\nsftp://server/files\nfile:///srv\n";

    fn folder(path: &str) -> Target {
        Target::Folder(PathBuf::from(path))
    }

    fn on_server(address: &str) -> Target {
        Target::Server(Address::parse(address).expect("the address is valid"))
    }

    #[test]
    fn folders_have_their_own_or_a_chosen_name() {
        let bookmarks: Vec<Bookmark> = TEXT.lines().filter_map(read_line).collect();
        assert_eq!(bookmarks[0].target, folder("/home/zoe/My Work"));
        assert_eq!(bookmarks[1].target, on_server("sftp://server/files"));
        assert_eq!((bookmarks[0].name.as_str(), bookmarks[1].name.as_str()), ("Office", ""));
        assert_eq!(bookmarks.len(), 3);
    }

    #[test]
    fn other_lines_stay_when_a_folder_comes_or_goes() {
        let without = with_change(TEXT, &folder("/srv"), false);
        assert_eq!(without, "file:///home/zoe/My%20Work Office\nsftp://server/files\n");
        assert_eq!(with_change(&without, &folder("/srv"), true), TEXT);
        assert_eq!(with_change(TEXT, &folder("/srv"), true), TEXT);
        let unknown = "gopher://old/files\n";
        assert_eq!(with_change(unknown, &folder("/srv"), false), unknown);
    }

    #[test]
    fn a_folder_on_a_server_is_found_however_it_is_written() {
        let text = "sftp://server:22/files/\nsmb://nas/Music/New%20Songs\n";
        let without = with_change(text, &on_server("sftp://server/files"), false);
        assert_eq!(without, "smb://nas/Music/New%20Songs\n");
        assert_eq!(
            with_change(&without, &on_server("smb://nas/music/New Songs"), false),
            ""
        );
        assert_eq!(with_change(text, &on_server("sftp://me@server/files"), false), text);
    }
}

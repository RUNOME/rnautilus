//! The folders the user keeps on the side, in the list that GTK programs share.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use rtk::{
    file_apps::config_home,
    uri::{file_uri, path_from_uri},
};

const LIST: &str = "gtk-3.0/bookmarks";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub folder: PathBuf,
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
        folder: path_from_uri(address)?,
        name: name.trim().to_owned(),
    })
}

fn read_text() -> io::Result<String> {
    match fs::read_to_string(list()?) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

/// Returns the folders of the list, of which those on other computers are left out.
pub fn all() -> Vec<Bookmark> {
    let text = read_text().unwrap_or_else(|error| {
        tracing::warn!(%error, "The bookmarks cannot be read");
        String::new()
    });
    text.lines().filter_map(read_line).collect()
}

/// Returns the list with a folder at its end or without it, where all other lines stay as they are.
fn with_change(text: &str, folder: &Path, is_wanted: bool) -> String {
    let is_other = |line: &&str| read_line(line).is_none_or(|bookmark| bookmark.folder != folder);
    let mut lines: Vec<String> = text.lines().filter(is_other).map(str::to_owned).collect();
    if is_wanted {
        lines.push(file_uri(folder));
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// Puts a folder into the list or takes it out.
pub fn change(folder: &Path, is_wanted: bool) -> io::Result<()> {
    let list = list()?;
    let text = with_change(&read_text()?, folder, is_wanted);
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

    #[test]
    fn folders_have_their_own_or_a_chosen_name() {
        let bookmarks: Vec<Bookmark> = TEXT.lines().filter_map(read_line).collect();
        assert_eq!(bookmarks[0].folder, Path::new("/home/zoe/My Work"));
        assert_eq!((bookmarks[0].name.as_str(), bookmarks[1].name.as_str()), ("Office", ""));
        assert_eq!(bookmarks.len(), 2);
    }

    #[test]
    fn other_lines_stay_when_a_folder_comes_or_goes() {
        let without = with_change(TEXT, Path::new("/srv"), false);
        assert_eq!(without, "file:///home/zoe/My%20Work Office\nsftp://server/files\n");
        assert_eq!(with_change(&without, Path::new("/srv"), true), TEXT);
        assert_eq!(with_change(TEXT, Path::new("/srv"), true), TEXT);
    }
}

//! The files with a star, which can be in many folders.

use std::{io, path::PathBuf};

use rtk::{
    recent::{data_folder, read, write},
    uri::{file_uri, path_from_uri},
};

pub fn starred_list() -> Option<PathBuf> {
    data_folder().map(|folder| folder.join("runome/starred"))
}

/// Returns the files with a star, in the order they got it.
pub fn starred() -> io::Result<Vec<PathBuf>> {
    let text = read(starred_list())?;
    Ok(text.lines().filter_map(path_from_uri).collect())
}

/// Gives files a star or takes it away.
pub fn set_starred(files: &[PathBuf], has_star: bool) -> io::Result<()> {
    let Some(list) = starred_list() else {
        return Ok(());
    };
    let mut starred = starred()?;
    starred.retain(|path| !files.contains(path));
    if has_star {
        starred.extend(files.iter().cloned());
    }
    let lines: Vec<String> = starred.iter().map(|path| file_uri(path) + "\n").collect();
    write(&list, &lines.concat())
}

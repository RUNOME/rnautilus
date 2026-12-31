//! The file manager of the RUNOME desktop.

mod app;
mod archive;
mod bookmarks;
mod choices;
mod chooser;
mod chrome;
mod columns;
mod config;
mod dialogs;
mod drives;
mod entry;
mod file_manager;
mod file_search;
mod files;
mod filter;
mod folder_looks;
mod job;
mod launch;
mod loader;
mod new_names;
mod owners;
mod permissions;
mod places;
mod portal;
mod query;
mod servers;
mod starred;
mod tab;
mod templates;
mod tidy;
mod trash;
mod tree;
mod view;

use std::{
    env,
    ffi::OsString,
    io,
    path::{self, PathBuf},
    process::ExitCode,
};

use rtk::{
    Size,
    uri::path_from_uri,
    window::{WindowOptions, run},
};
use tracing::error;
use tracing_subscriber::EnvFilter;

use crate::{app::Files, archive::Format, file_manager::SELECT_OPTION, places::Location};

/// Understands a path or address from the command line.
fn location_from(argument: OsString) -> Location {
    let text = argument.to_string_lossy();
    if text.starts_with("trash:") {
        return Location::Trash;
    }
    if text.starts_with("recent:") {
        return Location::Recent;
    }
    if text.starts_with("starred:") {
        return Location::Starred;
    }
    if text.starts_with("network:") {
        return Location::Network;
    }
    let path = path_from_uri(&text).unwrap_or_else(|| PathBuf::from(&argument));
    Location::Folder(path::absolute(&path).unwrap_or(path))
}

/// Shows the folder of an archive in its place and returns the archive.
fn take_archive(location: &mut Location) -> Option<PathBuf> {
    let path = location.folder()?.to_owned();
    if !path.is_file() || Format::of(&path).is_none() {
        return None;
    }
    *location = Location::Folder(path.parent()?.to_owned());
    Some(path)
}

const APP_ID: &str = "org.runome.Nautilus";
const WINDOW: WindowOptions = WindowOptions {
    app_id: APP_ID,
    size: Size::new(890.0, 550.0),
    min_size: Size::new(380.0, 260.0),
};
/// Answers programs that want the user to choose files.
const PORTAL_OPTION: &str = "--portal";
/// Follows the settings for old files.
const TIDY_OPTION: &str = "--tidy";
const EMPTY_TRASH_OPTION: &str = "--empty-trash";
/// Answers the search of the overview.
const SEARCH_PROVIDER_OPTION: &str = "--search-provider";
/// Looks for files in a new window.
const SEARCH_OPTION: &str = "--search";
/// Shows the window for one such request, which comes from the input.
const CHOOSER_OPTION: &str = "--choose";

const HELP_OPTION: &str = "--help";
const HELP: &str = "rnautilus, the file manager of the RUNOME desktop

Usage: rnautilus [FOLDER | ARCHIVE | ADDRESS]...
       rnautilus --select FILE...
       rnautilus --search TEXT

  --select       Show the folder of the files with the files selected
  --search       Look for files in a new window
  --tidy         Delete old files from the trash as the settings say
  --empty-trash  Delete everything in the trash
  --help         Show this text";

fn main() -> ExitCode {
    let filter = EnvFilter::try_from_env("RUNOME_LOG").unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    let result = match env::args_os().nth(1) {
        Some(option) if option == HELP_OPTION => {
            println!("{HELP}");
            Ok(())
        }
        Some(option) if option == PORTAL_OPTION => portal::run(),
        Some(option) if option == CHOOSER_OPTION => chooser::run(),
        Some(option) if option == SEARCH_PROVIDER_OPTION => file_search::serve(),
        Some(option) if option == SEARCH_OPTION => show_search(env::args().skip(2).collect::<Vec<_>>().join(" ")),
        Some(option) if option == TIDY_OPTION => tidy::tidy(),
        Some(option) if option == EMPTY_TRASH_OPTION => tidy::empty_trash(),
        Some(option) if option == SELECT_OPTION => show_selected(env::args_os().skip(2).map(PathBuf::from)),
        _ => show_files(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!(%error, "The file manager could not go on");
            ExitCode::FAILURE
        }
    }
}

fn home() -> Location {
    Location::Folder(env::home_dir().unwrap_or_else(|| PathBuf::from("/")))
}

fn show_search(text: String) -> Result<(), Box<dyn std::error::Error>> {
    run(WINDOW, |waker| {
        let mut window = Files::new(waker, vec![home()], None)?;
        window.search_for(text);
        Ok::<_, io::Error>(window)
    })?;
    Ok(())
}

fn show_files() -> Result<(), Box<dyn std::error::Error>> {
    let mut locations: Vec<Location> = env::args_os().skip(1).map(location_from).collect();
    if locations.is_empty() {
        locations.push(home());
    }
    let archive = locations.iter_mut().find_map(take_archive);
    run(WINDOW, |waker| Files::new(waker, locations, archive))?;
    Ok(())
}

/// Puts files that are in the same folder together.
fn by_folder(files: impl Iterator<Item = PathBuf>) -> Vec<(PathBuf, Vec<PathBuf>)> {
    let mut folders: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for file in files {
        let folder = file.parent().unwrap_or(&file).to_owned();
        match folders.iter_mut().find(|(known, _)| *known == folder) {
            Some((_, files)) => files.push(file),
            None => folders.push((folder, vec![file])),
        }
    }
    folders
}

/// Shows files in their folders, with one tab for each folder.
fn show_selected(files: impl Iterator<Item = PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let folders = by_folder(files);
    if folders.is_empty() {
        return Err(format!("{SELECT_OPTION} needs a file").into());
    }
    run(WINDOW, |waker| {
        let locations = folders.iter().map(|(folder, _)| Location::Folder(folder.clone()));
        let mut window = Files::new(waker, locations.collect(), None)?;
        window.select_in_tabs(folders.iter().map(|(_, files)| files.as_slice()));
        Ok::<_, io::Error>(window)
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_a_folder_share_a_tab() {
        let files = ["/a/1", "/b/2", "/a/3"].map(PathBuf::from);
        let folders = by_folder(files.into_iter());
        let counts: Vec<_> = folders
            .iter()
            .map(|(folder, files)| (folder.to_str(), files.len()))
            .collect();
        assert_eq!(counts, [(Some("/a"), 2), (Some("/b"), 1)]);
    }

    #[test]
    fn paths_and_addresses_are_understood() {
        let folder = |path: &str| Location::Folder(PathBuf::from(path));
        assert_eq!(location_from("file:///tmp/a%20b".into()), folder("/tmp/a b"));
        assert_eq!(location_from("/tmp".into()), folder("/tmp"));
        assert_eq!(location_from("trash:///".into()), Location::Trash);
    }
}

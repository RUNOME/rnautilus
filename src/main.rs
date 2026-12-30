//! The file manager of the RUNOME desktop.

mod app;
mod archive;
mod archive_dialogs;
mod chooser;
mod chrome;
mod collections;
mod dialog;
mod drives;
mod entry;
mod files;
mod filter;
mod job;
mod launch;
mod loader;
mod name_dialog;
mod open_with;
mod places;
mod portal;
mod tab;
mod templates;
mod trash;
mod view;

use std::{
    env,
    ffi::OsString,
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

use crate::{app::Files, archive::Format, places::Location};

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
/// Answers programs that want the user to choose files.
const PORTAL_OPTION: &str = "--portal";
/// Shows the window for one such request, which comes from the input.
const CHOOSER_OPTION: &str = "--choose";

fn main() -> ExitCode {
    let filter = EnvFilter::try_from_env("RUNOME_LOG").unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    let result = match env::args_os().nth(1) {
        Some(option) if option == PORTAL_OPTION => portal::run(),
        Some(option) if option == CHOOSER_OPTION => chooser::run(),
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

fn show_files() -> Result<(), Box<dyn std::error::Error>> {
    let mut locations: Vec<Location> = env::args_os().skip(1).map(location_from).collect();
    if locations.is_empty() {
        let home = env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        locations.push(Location::Folder(home));
    }
    let options = WindowOptions {
        app_id: APP_ID,
        size: Size::new(920.0, 600.0),
        min_size: Size::new(380.0, 260.0),
    };
    let archive = locations.iter_mut().find_map(take_archive);
    run(options, |waker| Files::new(waker, locations, archive))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_addresses_are_understood() {
        let folder = |path: &str| Location::Folder(PathBuf::from(path));
        assert_eq!(location_from("file:///tmp/a%20b".into()), folder("/tmp/a b"));
        assert_eq!(location_from("/tmp".into()), folder("/tmp"));
        assert_eq!(location_from("trash:///".into()), Location::Trash);
    }
}

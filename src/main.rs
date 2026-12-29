//! The file manager of the RNOME desktop.

mod app;
mod chrome;
mod entry;
mod files;
mod job;
mod launch;
mod loader;
mod name_dialog;
mod places;
mod tab;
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
    window::{WindowOptions, path_from_uri, run},
};
use tracing::error;
use tracing_subscriber::EnvFilter;

use crate::{app::Files, places::Location};

/// Understands a path or address from the command line.
fn location_from(argument: OsString) -> Location {
    let text = argument.to_string_lossy();
    if text.starts_with("trash:") {
        return Location::Trash;
    }
    let path = path_from_uri(&text).unwrap_or_else(|| PathBuf::from(&argument));
    Location::Folder(path::absolute(&path).unwrap_or(path))
}

fn main() -> ExitCode {
    let filter = EnvFilter::try_from_env("RNOME_LOG").unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    let mut locations: Vec<Location> = env::args_os().skip(1).map(location_from).collect();
    if locations.is_empty() {
        let home = env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        locations.push(Location::Folder(home));
    }
    let options = WindowOptions {
        app_id: "org.rnome.Nautilus",
        size: Size::new(920.0, 600.0),
        min_size: Size::new(380.0, 260.0),
    };
    match run(options, |waker| Files::new(waker, locations)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!(%error, "The file manager could not open");
            ExitCode::FAILURE
        }
    }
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

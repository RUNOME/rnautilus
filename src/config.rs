//! Files with what the user chose, which all windows share.

use std::{fs, io, path::PathBuf};

use rtk::file_apps::config_home;
use serde::{Serialize, de::DeserializeOwned};
use tracing::warn;

fn path_of(name: &str) -> io::Result<PathBuf> {
    let folder = config_home().map(|home| home.join("runome"));
    folder
        .map(|folder| folder.join(name))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the user has no home folder"))
}

/// Reads a file, which has the usual content as long as the user chose nothing.
pub fn load<T: Default + DeserializeOwned>(name: &str) -> T {
    let text = match path_of(name).and_then(fs::read_to_string) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return T::default(),
        Err(error) => {
            warn!(%error, name, "The choices of the file manager cannot be read");
            return T::default();
        }
    };
    toml::from_str(&text).unwrap_or_else(|error| {
        warn!(%error, name, "The choices of the file manager are not understood");
        T::default()
    })
}

fn write(name: &str, content: &impl Serialize) -> io::Result<()> {
    let file = path_of(name)?;
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new_file = file.with_extension("toml.new");
    fs::write(&new_file, toml::to_string(content).map_err(io::Error::other)?)?;
    fs::rename(new_file, file)
}

pub fn save(name: &str, content: &impl Serialize) {
    if let Err(error) = write(name, content) {
        warn!(%error, name, "The choices of the file manager count only for this window");
    }
}

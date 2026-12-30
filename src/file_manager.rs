//! Shows files for other programs, such as a browser that downloaded one.

use std::{env, io, path::PathBuf, process::Command, thread};

use tracing::{info, warn};
use zbus::{Connection, fdo};

use rtk::uri::path_from_uri;

const NAME: &str = "org.freedesktop.FileManager1";
const PATH: &str = "/org/freedesktop/FileManager1";
/// Selects the files that follow instead of opening them.
pub const SELECT_OPTION: &str = "--select";

struct FileManager;

/// Opens a window of the file manager and returns before the user closes it.
fn open_window(uris: &[String], is_selecting: bool) -> io::Result<()> {
    let paths: Vec<PathBuf> = uris.iter().filter_map(|uri| path_from_uri(uri)).collect();
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "these are not files of this computer",
        ));
    }
    let mut command = Command::new(env::current_exe()?);
    if is_selecting {
        command.arg(SELECT_OPTION);
    }
    let mut window = command.args(paths).spawn()?;
    thread::Builder::new()
        .name("file window".to_owned())
        .spawn(move || match window.wait() {
            Ok(status) if status.success() => {}
            Ok(status) => warn!(%status, "A window did not end well"),
            Err(error) => warn!(%error, "A window is not followed"),
        })?;
    Ok(())
}

fn opened(uris: &[String], is_selecting: bool) -> fdo::Result<()> {
    open_window(uris, is_selecting).map_err(|error| fdo::Error::Failed(error.to_string()))
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl FileManager {
    fn show_folders(&self, uris: Vec<String>, _startup_id: &str) -> fdo::Result<()> {
        opened(&uris, false)
    }

    fn show_items(&self, uris: Vec<String>, _startup_id: &str) -> fdo::Result<()> {
        opened(&uris, true)
    }

    fn show_item_properties(&self, uris: Vec<String>, _startup_id: &str) -> fdo::Result<()> {
        opened(&uris, true)
    }
}

/// Starts to answer programs, unless another file manager does that already.
pub async fn serve(bus: &Connection) -> zbus::Result<()> {
    bus.object_server().at(PATH, FileManager).await?;
    match bus.request_name(NAME).await {
        Ok(()) => info!("Programs can show files"),
        Err(error) => warn!(%error, "Another file manager shows the files of programs"),
    }
    Ok(())
}

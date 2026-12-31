//! The dialogs that lie over the window until the user is done with them.

mod archive_view;
mod captions;
mod compress;
mod name;
mod open_with;
mod password;
mod preferences;
mod properties;
mod rename_many;
mod server;
mod visible_columns;

use std::path::{Path, PathBuf};

use rlibadwaita::widgets::{About, AboutSheet, ShortcutGroup, ShortcutSheet, Style};
use rtk::{apps::App, window::Ui};

pub use archive_view::ArchiveView;
pub use captions::Captions;
pub use compress::CompressDialog;
pub use name::{NameDialog, Purpose};
pub use open_with::OpenWith;
pub use password::PasswordDialog;
pub use preferences::Preferences;
pub use properties::Properties;
pub use rename_many::RenameMany;
pub use server::{LoginDialog, Protocols, TrustDialog};
pub use visible_columns::{ColumnReach, VisibleColumns};

use crate::{
    archive::{Password, Recipe},
    choices::Choices,
    columns::Columns,
};

/// What the user decided in a dialog.
#[derive(Debug)]
pub enum Decision {
    Closed,
    Pack(Recipe),
    /// Shows what is in an archive.
    LookInside(PathBuf, Option<Password>),
    /// The names in an archive are protected, maybe with another password than the one given.
    Locked(PathBuf, Option<Password>),
    Unpack {
        archive: PathBuf,
        to: PathBuf,
        password: Option<Password>,
    },
    /// Unpacks an archive in a folder that the user picks next.
    UnpackElsewhere(PathBuf, Option<Password>),
    Named(Purpose, PathBuf),
    /// Gives each first path the second one.
    Rename(Vec<(PathBuf, PathBuf)>),
    OpenWith {
        app: Box<App>,
        files: Vec<PathBuf>,
        /// The kind of file that the program always opens from now on.
        always: Option<String>,
    },
    /// The columns of lists, and whether they count only for the open folder. The dialog stays open.
    Columns(Columns, bool),
    /// Counts at once while the dialog stays open.
    Choices(Box<Choices>),
    /// Gives files a star or takes it away while the dialog stays open.
    Star(Vec<PathBuf>, bool),
    /// Gives everything in folders the rights of the folders while the dialog stays open.
    Spread(Vec<PathBuf>),
    /// Shows a file in its folder.
    Reveal(PathBuf),
}

impl Decision {
    /// Returns whether the dialog is no longer needed.
    pub fn is_last(&self) -> bool {
        !matches!(
            self,
            Self::Choices(_) | Self::Columns(..) | Self::Star(..) | Self::Spread(_)
        )
    }
}

pub trait FileDialog {
    /// Draws the dialog last, over everything else.
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision>;
}

/// Returns the name of a file as it is shown.
fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

const SHORTCUTS: [ShortcutGroup; 6] = [
    (
        "General",
        &[
            ("New Window", "Ctrl+N"),
            ("New Tab", "Ctrl+T"),
            ("Close Tab or Window", "Ctrl+W"),
            ("Reopen Closed Tab", "Shift+Ctrl+T"),
            ("Search Current Folder", "Ctrl+F"),
            ("Search Everywhere", "Shift+Ctrl+F"),
            ("Undo", "Ctrl+Z"),
            ("Redo", "Shift+Ctrl+Z"),
            ("Preferences", "Ctrl+,"),
            ("Keyboard Shortcuts", "Ctrl+?"),
        ],
    ),
    (
        "Opening",
        &[
            ("Open", "Return"),
            ("Open in New Tab", "Ctrl+Return"),
            ("Open in New Window", "Shift+Return"),
            ("Properties", "Alt+Return"),
        ],
    ),
    (
        "Navigation",
        &[
            ("Go Back", "Alt+Left"),
            ("Go Forward", "Alt+Right"),
            ("Go Up", "Alt+Up"),
            ("Go to Home Folder", "Alt+Home"),
            ("Enter Location", "Ctrl+L"),
            ("Bookmark Current Location", "Ctrl+D"),
        ],
    ),
    (
        "Tabs",
        &[
            ("Go to Previous Tab", "Ctrl+PgUp"),
            ("Go to Next Tab", "Ctrl+PgDown"),
            ("Move Tab Left", "Shift+Ctrl+PgUp"),
            ("Move Tab Right", "Shift+Ctrl+PgDown"),
            ("Open a Tab by Its Place", "Alt+1…9"),
        ],
    ),
    (
        "View",
        &[
            ("Zoom In", "Ctrl++"),
            ("Zoom Out", "Ctrl+−"),
            ("Reset Zoom", "Ctrl+0"),
            ("Refresh View", "F5"),
            ("Show or Hide Hidden Files", "Ctrl+H"),
            ("List View", "Ctrl+1"),
            ("Grid View", "Ctrl+2"),
        ],
    ),
    (
        "Editing",
        &[
            ("New Folder", "Shift+Ctrl+N"),
            ("Rename", "F2"),
            ("Move to Trash", "Delete"),
            ("Delete Permanently", "Shift+Delete"),
            ("Cut", "Ctrl+X"),
            ("Copy", "Ctrl+C"),
            ("Paste", "Ctrl+V"),
            ("Create Link to Copied Item", "Ctrl+M"),
            ("Create Link to Selected Item", "Shift+Ctrl+M"),
            ("Select All", "Ctrl+A"),
            ("Invert Selection", "Shift+Ctrl+I"),
        ],
    ),
];

impl FileDialog for ShortcutSheet {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        ShortcutSheet::show(self, ui, style, &SHORTCUTS).then_some(Decision::Closed)
    }
}

impl FileDialog for AboutSheet {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let about = About {
            name: "Files",
            icon: "org.gnome.Nautilus",
            version: env!("CARGO_PKG_VERSION"),
            summary: "Access and organize files",
        };
        AboutSheet::show(self, ui, style, about).then_some(Decision::Closed)
    }
}

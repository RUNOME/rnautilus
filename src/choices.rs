//! What the user chose for all windows, which stays for the next start.

use std::{fs, io, path::PathBuf};

use rtk::file_apps::config_home;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    archive::Level,
    entry::{Arrangement, Order},
    loader::Effort,
    view::ViewKind,
};

const FILE_NAME: &str = "files.toml";
/// How large the icons can be, from the smallest to the largest.
pub const ICON_SIZES: [f32; 5] = [48.0, 64.0, 96.0, 168.0, 256.0];
const USUAL_ICON_SIZE: usize = 2;
pub const ROW_ICON_SIZES: [f32; 3] = [16.0, 32.0, 64.0];
const USUAL_ROW_ICON_SIZE: usize = 1;
pub const CAPTION_COUNT: usize = 3;

/// Where something is done that takes long on slow disks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reach {
    #[default]
    ThisDevice,
    Everywhere,
    Never,
}

impl Reach {
    pub const ALL: [(Self, &str); 3] = [
        (Self::ThisDevice, "On This Device Only"),
        (Self::Everywhere, "All Locations"),
        (Self::Never, "Never"),
    ];

    pub fn name(self) -> &'static str {
        let own = Self::ALL.iter().find(|(reach, _)| *reach == self);
        own.map_or("", |(_, name)| name)
    }

    /// Returns whether files are reached that are on this computer or on another one.
    pub fn covers(self, is_far: bool) -> bool {
        match self {
            Self::ThisDevice => !is_far,
            Self::Everywhere => true,
            Self::Never => false,
        }
    }
}

/// What can stand below the name of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Caption {
    #[default]
    None,
    Size,
    Kind,
    Modified,
    Accessed,
    Created,
    Owner,
    Permissions,
}

impl Caption {
    pub const ALL: [(Self, &str); 8] = [
        (Self::None, "None"),
        (Self::Size, "Size"),
        (Self::Kind, "Type"),
        (Self::Modified, "Modified"),
        (Self::Accessed, "Accessed"),
        (Self::Created, "Created"),
        (Self::Owner, "Owner"),
        (Self::Permissions, "Permissions"),
    ];

    pub fn name(self) -> &'static str {
        let own = Self::ALL.iter().find(|(caption, _)| *caption == self);
        own.map_or("", |(_, name)| name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Choices {
    pub view: ViewKind,
    pub order: Order,
    /// Positions in the lists of sizes.
    pub icon_size: usize,
    pub row_icon_size: usize,
    pub shows_hidden: bool,
    pub has_folders_first: bool,
    pub opens_with_one_click: bool,
    pub can_link: bool,
    pub can_delete: bool,
    pub search_below: Reach,
    pub thumbnails: Reach,
    pub counts: Reach,
    pub has_exact_times: bool,
    pub captions: [Caption; CAPTION_COUNT],
    /// The ending of the kind of archive that was made last.
    pub archive_ending: String,
    pub archive_level: Level,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            view: ViewKind::default(),
            order: Order::default(),
            icon_size: USUAL_ICON_SIZE,
            row_icon_size: USUAL_ROW_ICON_SIZE,
            shows_hidden: false,
            has_folders_first: false,
            opens_with_one_click: false,
            can_link: false,
            can_delete: false,
            search_below: Reach::default(),
            thumbnails: Reach::default(),
            counts: Reach::default(),
            has_exact_times: false,
            captions: [Caption::None; CAPTION_COUNT],
            archive_ending: ".zip".to_owned(),
            archive_level: Level::default(),
        }
    }
}

fn file() -> io::Result<PathBuf> {
    let folder = config_home().map(|home| home.join("runome"));
    folder
        .map(|folder| folder.join(FILE_NAME))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the user has no home folder"))
}

impl Choices {
    pub fn arrangement(&self) -> Arrangement {
        Arrangement {
            order: self.order,
            shows_hidden: self.shows_hidden,
            has_folders_first: self.has_folders_first,
        }
    }

    pub fn effort(&self) -> Effort {
        Effort {
            search_below: self.search_below,
            counts: self.counts,
        }
    }

    /// Reads the choices, which are the usual ones as long as the user made none.
    pub fn load() -> Self {
        let text = match file().and_then(fs::read_to_string) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Self::default(),
            Err(error) => {
                warn!(%error, "The choices of the file manager cannot be read");
                return Self::default();
            }
        };
        toml::from_str(&text).unwrap_or_else(|error| {
            warn!(%error, "The choices of the file manager are not understood");
            Self::default()
        })
    }

    fn write(&self) -> io::Result<()> {
        let file = file()?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let new_file = file.with_extension("toml.new");
        fs::write(&new_file, toml::to_string(self).map_err(io::Error::other)?)?;
        fs::rename(new_file, file)
    }

    pub fn save(&self) {
        if let Err(error) = self.write() {
            warn!(%error, "The choices of the file manager count only for this window");
        }
    }

    /// Returns the position of the used icon size with the list it is in.
    fn size_in_use(&mut self) -> (&mut usize, usize) {
        match self.view {
            ViewKind::Icons => (&mut self.icon_size, ICON_SIZES.len()),
            ViewKind::List => (&mut self.row_icon_size, ROW_ICON_SIZES.len()),
        }
    }

    /// Returns whether the icons can become one step larger or smaller.
    pub fn can_resize(&self, is_larger: bool) -> bool {
        let mut copy = self.clone();
        copy.resize(is_larger);
        copy != *self
    }

    pub fn resize(&mut self, is_larger: bool) {
        let (size, count) = self.size_in_use();
        *size = if is_larger {
            (*size + 1).min(count - 1)
        } else {
            size.saturating_sub(1)
        };
    }

    pub fn use_normal_size(&mut self) {
        let usual = Self::default();
        match self.view {
            ViewKind::Icons => self.icon_size = usual.icon_size,
            ViewKind::List => self.row_icon_size = usual.row_icon_size,
        }
    }

    /// Returns the size of the icons in the view that is used.
    pub fn icon_px(&self, view: ViewKind) -> f32 {
        // The file may hold a size that does not exist.
        match view {
            ViewKind::Icons => ICON_SIZES[self.icon_size.min(ICON_SIZES.len() - 1)],
            ViewKind::List => ROW_ICON_SIZES[self.row_icon_size.min(ROW_ICON_SIZES.len() - 1)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::SortBy;

    #[test]
    fn choices_come_back_and_missing_ones_are_the_usual() {
        let mut chosen = Choices {
            view: ViewKind::List,
            has_folders_first: true,
            counts: Reach::Never,
            captions: [Caption::Size, Caption::None, Caption::Owner],
            ..Choices::default()
        };
        chosen.order.by = SortBy::Modified;
        let text = toml::to_string(&chosen).expect("the choices have a form");
        assert_eq!(toml::from_str::<Choices>(&text), Ok(chosen));
        assert_eq!(toml::from_str::<Choices>(""), Ok(Choices::default()));
    }

    #[test]
    fn icons_stop_at_the_smallest_and_the_largest_size() {
        let mut choices = Choices::default();
        for _ in ICON_SIZES {
            choices.resize(true);
        }
        assert_eq!(choices.icon_px(ViewKind::Icons), ICON_SIZES[ICON_SIZES.len() - 1]);
        assert!(!choices.can_resize(true) && choices.can_resize(false));
        choices.use_normal_size();
        assert_eq!(choices, Choices::default());
    }

    #[test]
    fn slow_work_stays_on_this_computer_unless_the_user_wants_more() {
        assert!(Reach::ThisDevice.covers(false) && !Reach::ThisDevice.covers(true));
        assert!(Reach::Everywhere.covers(true) && !Reach::Never.covers(false));
    }
}

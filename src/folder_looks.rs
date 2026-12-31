//! How the user wants the files of single folders.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    columns::{Column, Columns},
    config,
    entry::Order,
    places::Location,
};

const FILE_NAME: &str = "folders.toml";

/// What differs in one folder from what counts everywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct FolderLook {
    pub order: Option<Order>,
    pub columns: Option<Columns>,
}

impl FolderLook {
    /// Returns how a place looks as long as the user changes nothing there.
    pub fn usual_in(location: &Location) -> Self {
        let by = match location {
            Location::Recent => Some(Column::Recency),
            Location::Trash => Some(Column::TrashedOn),
            Location::Folder(_) | Location::Starred | Location::Network => None,
        };
        let newest_first = |by| Order { by, is_reversed: false };
        Self {
            order: by.map(newest_first),
            columns: Columns::usual_in(location),
        }
    }
}

/// The looks of all folders that have their own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub struct FolderLooks(BTreeMap<String, FolderLook>);

fn key(location: &Location) -> String {
    match location.folder() {
        Some(folder) => folder.to_string_lossy().into_owned(),
        None => location.name(),
    }
}

impl FolderLooks {
    pub fn load() -> Self {
        config::load(FILE_NAME)
    }

    pub fn of(&self, location: &Location) -> FolderLook {
        let usual = FolderLook::usual_in(location);
        match self.0.get(&key(location)).cloned() {
            Some(own) => FolderLook {
                order: own.order.or(usual.order),
                columns: own.columns.or(usual.columns),
            },
            None => usual,
        }
    }

    /// Changes how a folder looks.
    pub fn change(&mut self, location: &Location, change: impl FnOnce(&mut FolderLook)) {
        // Another window may have changed the look of another folder.
        *self = Self::load();
        let mut look = self.0.remove(&key(location)).unwrap_or_default();
        change(&mut look);
        if look != FolderLook::default() {
            self.0.insert(key(location), look);
        }
        config::save(FILE_NAME, self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_of_a_folder_survives_in_its_file() {
        let look = FolderLook {
            order: Some(Order {
                by: Column::Modified,
                is_reversed: true,
            }),
            columns: Some(Columns::default()),
        };
        let only_sorted = FolderLook {
            columns: None,
            ..look.clone()
        };
        let looks = [
            ("/home/zoe/My \"Files\"".to_owned(), look),
            ("Trash".to_owned(), only_sorted),
        ];
        let looks = FolderLooks(BTreeMap::from(looks));
        let text = toml::to_string(&looks).expect("the looks have a form");
        assert_eq!(toml::from_str::<FolderLooks>(&text), Ok(looks));
    }
}

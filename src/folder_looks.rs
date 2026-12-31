//! How the user wants the files of single folders.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{columns::Columns, config, entry::Order, places::Location};

const FILE_NAME: &str = "folders.toml";

/// What differs in one folder from what counts everywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct FolderLook {
    pub order: Option<Order>,
    pub columns: Option<Columns>,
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

    pub fn of(&self, location: &Location) -> Option<&FolderLook> {
        self.0.get(&key(location))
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
    use crate::columns::Column;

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

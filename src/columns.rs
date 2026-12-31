//! What a list shows about files, in columns that the user picks.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::{
    entry::{Entry, TimeStyle, permissions_text},
    owners,
    places::Location,
};

const SIZE_WIDTH: f32 = 84.0;
const KIND_WIDTH: f32 = 104.0;
const PERSON_WIDTH: f32 = 96.0;
const PERMISSIONS_WIDTH: f32 = 108.0;
const EXACT_TIME_WIDTH: f32 = 176.0;
const TIME_WIDTH: f32 = 148.0;
const DETAILED_KIND_WIDTH: f32 = 216.0;
const ORIGIN_WIDTH: f32 = 216.0;

/// Something a list shows about files, which they can be sorted by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Column {
    #[default]
    Name,
    Size,
    Kind,
    Owner,
    Group,
    Permissions,
    Modified,
    Accessed,
    Created,
    DetailedKind,
    /// When a file in the list of recent ones was used.
    Recency,
    TrashedOn,
    /// The folder that a file in the trash comes from.
    Origin,
}

/// Returns the folder that a file in the trash comes from.
fn origin_text(entry: &Entry) -> String {
    let folder = entry.trashed.as_ref().and_then(|item| item.origin.parent());
    folder.map(|folder| folder.display().to_string()).unwrap_or_default()
}

impl Column {
    /// Everything the user can add next to the name, in the usual order.
    const OPTIONAL: [Self; 9] = [
        Self::Size,
        Self::Kind,
        Self::Owner,
        Self::Group,
        Self::Permissions,
        Self::Modified,
        Self::Accessed,
        Self::Created,
        Self::DetailedKind,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Kind => "Type",
            Self::Owner => "Owner",
            Self::Group => "Group",
            Self::Permissions => "Permissions",
            Self::Modified => "Modified",
            Self::Accessed => "Accessed",
            Self::Created => "Created",
            Self::DetailedKind => "Detailed Type",
            Self::Recency => "Recency",
            Self::TrashedOn => "Trashed On",
            Self::Origin => "Original Location",
        }
    }

    pub fn text(self, entry: &Entry, times: TimeStyle) -> String {
        match self {
            Self::Name => entry.name.clone(),
            Self::Size => entry.size_text(),
            Self::Kind => entry.kind.name().to_owned(),
            Self::Owner => owners::owner_text(entry.user_id),
            Self::Group => owners::group_name(entry.group_id),
            Self::Permissions => permissions_text(entry.mode),
            Self::Modified => times.text(entry.modified_at),
            Self::Accessed => times.text(entry.accessed_at),
            Self::Created => times.text(entry.created_at),
            Self::DetailedKind => entry.detailed_kind(),
            Self::Recency | Self::TrashedOn => times.text(entry.listed_at),
            Self::Origin => origin_text(entry),
        }
    }

    pub fn width(self, times: TimeStyle) -> f32 {
        match self {
            Self::Name => 0.0,
            Self::Size => SIZE_WIDTH,
            Self::Kind => KIND_WIDTH,
            Self::Owner | Self::Group => PERSON_WIDTH,
            Self::Permissions => PERMISSIONS_WIDTH,
            Self::Modified | Self::Accessed | Self::Created | Self::Recency | Self::TrashedOn => {
                if times.is_exact {
                    EXACT_TIME_WIDTH
                } else {
                    TIME_WIDTH
                }
            }
            Self::DetailedKind => DETAILED_KIND_WIDTH,
            Self::Origin => ORIGIN_WIDTH,
        }
    }

    /// Returns whether the largest come first, since a user looks for new and large files.
    pub fn starts_with_largest(self) -> bool {
        matches!(
            self,
            Self::Size | Self::Modified | Self::Accessed | Self::Created | Self::Recency | Self::TrashedOn
        )
    }

    pub fn compare(self, a: &Entry, b: &Entry) -> Ordering {
        match self {
            Self::Name => Ordering::Equal,
            Self::Size => b.size_bytes.cmp(&a.size_bytes),
            Self::Kind => a.kind.name().cmp(b.kind.name()),
            Self::Owner => owners::user_name(a.user_id).cmp(&owners::user_name(b.user_id)),
            Self::Group => owners::group_name(a.group_id).cmp(&owners::group_name(b.group_id)),
            Self::Permissions => permissions_text(a.mode).cmp(&permissions_text(b.mode)),
            Self::Modified => b.modified_at.cmp(&a.modified_at),
            Self::Accessed => b.accessed_at.cmp(&a.accessed_at),
            Self::Created => b.created_at.cmp(&a.created_at),
            Self::DetailedKind => a.detailed_kind().cmp(&b.detailed_kind()),
            Self::Recency | Self::TrashedOn => b.listed_at.cmp(&a.listed_at),
            Self::Origin => origin_text(a).cmp(&origin_text(b)),
        }
    }
}

/// The columns next to the names, in the order the user gave them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Columns {
    order: Vec<Column>,
    shown: Vec<Column>,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            order: Column::OPTIONAL.to_vec(),
            shown: vec![Column::Size, Column::Modified],
        }
    }
}

impl Columns {
    /// Returns the columns of a place that knows more about its files than a folder.
    pub fn usual_in(location: &Location) -> Option<Self> {
        let own: &[Column] = match location {
            Location::Recent => &[Column::Recency],
            // The wide column comes last, because the last one goes first in a small window.
            Location::Trash => &[Column::TrashedOn, Column::Origin],
            Location::Folder(_) | Location::Starred | Location::Network => return None,
        };
        let (size, others) = Column::OPTIONAL.split_first()?;
        Some(Self {
            order: [std::slice::from_ref(size), own, others].concat(),
            shown: [std::slice::from_ref(size), own].concat(),
        })
    }

    /// Returns every column with whether it is shown.
    pub fn all(&self) -> Vec<(Column, bool)> {
        let mut columns: Vec<Column> = Vec::new();
        // The file may name a column twice or not at all.
        for column in self.order.iter().chain(&Column::OPTIONAL) {
            if *column != Column::Name && !columns.contains(column) {
                columns.push(*column);
            }
        }
        columns
            .into_iter()
            .map(|column| (column, self.shown.contains(&column)))
            .collect()
    }

    pub fn shown(&self) -> impl Iterator<Item = Column> {
        self.all()
            .into_iter()
            .filter_map(|(column, is_shown)| is_shown.then_some(column))
    }

    pub fn toggle(&mut self, column: Column) {
        let before = self.shown.len();
        self.shown.retain(|shown| *shown != column);
        if self.shown.len() == before {
            self.shown.push(column);
        }
    }

    /// Moves a column to the place of another one.
    pub fn move_to(&mut self, column: Column, place: usize) {
        let mut order: Vec<Column> = self.all().into_iter().map(|(column, _)| column).collect();
        order.retain(|other| *other != column);
        order.insert(place.min(order.len()), column);
        self.order = order;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_keep_the_order_and_the_choice_of_the_user() {
        let mut columns = Columns::default();
        columns.toggle(Column::Kind);
        columns.toggle(Column::Size);
        columns.move_to(Column::Kind, Column::OPTIONAL.len());
        assert_eq!(columns.shown().collect::<Vec<_>>(), [Column::Modified, Column::Kind]);
        columns.move_to(Column::Kind, 0);
        assert_eq!(columns.shown().collect::<Vec<_>>(), [Column::Kind, Column::Modified]);
    }

    #[test]
    fn recent_and_deleted_files_have_columns_of_their_own() {
        let shown = |location| Columns::usual_in(&location).map(|columns| columns.shown().collect::<Vec<_>>());
        assert_eq!(shown(Location::Recent), Some(vec![Column::Size, Column::Recency]));
        let in_trash = vec![Column::Size, Column::TrashedOn, Column::Origin];
        assert_eq!(shown(Location::Trash), Some(in_trash));
        assert_eq!(shown(Location::Starred), None);
        assert_eq!(Columns::default().all().len(), Column::OPTIONAL.len());
    }

    #[test]
    fn a_file_with_odd_columns_still_shows_all_of_them_once() {
        let columns = Columns {
            order: vec![Column::Group, Column::Name, Column::Group],
            shown: vec![Column::Name, Column::Group],
        };
        let all = columns.all();
        assert_eq!(all.len(), Column::OPTIONAL.len());
        assert_eq!(all[0], (Column::Group, true));
        assert_eq!(columns.shown().count(), 1);
    }
}

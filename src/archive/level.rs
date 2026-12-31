//! How hard to work for a small archive.

use serde::{Deserialize, Serialize};

use super::{Format, Packing};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    /// Only puts the files together.
    Store,
    Fastest,
    Fast,
    #[default]
    Normal,
    Maximum,
    Ultra,
}

impl Level {
    pub const ALL: [Self; 6] = [
        Self::Store,
        Self::Fastest,
        Self::Fast,
        Self::Normal,
        Self::Maximum,
        Self::Ultra,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Store => "Store",
            Self::Fastest => "Fastest",
            Self::Fast => "Fast",
            Self::Normal => "Normal",
            Self::Maximum => "Maximum",
            Self::Ultra => "Ultra",
        }
    }

    /// Returns what the level means for the user.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Store => "Does not make the files smaller",
            Self::Fastest => "Takes the least time",
            Self::Fast => "Takes little time",
            Self::Normal => "A good balance of size and time",
            Self::Maximum => "Smaller, and takes longer",
            Self::Ultra => "Smallest, and takes the most time and memory",
        }
    }

    /// Returns the level on the scale from 0 to 9 that most kinds of archives share.
    pub fn step(self) -> u32 {
        match self {
            Self::Store => 0,
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Maximum => 8,
            Self::Ultra => 9,
        }
    }

    /// Returns the level on the longer scale of Zstandard.
    pub fn zstd_step(self) -> i32 {
        match self {
            Self::Store | Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Maximum => 12,
            Self::Ultra => 19,
        }
    }
}

impl Format {
    /// Returns the levels that make a difference for this kind of archive.
    pub fn levels(self) -> &'static [Level] {
        match self {
            // These kinds always pack what is in them.
            Self::Tar(Packing::Xz | Packing::Zstd) => &Level::ALL[1..],
            Self::Zip | Self::SevenZip | Self::Tar(Packing::Gzip) => &Level::ALL,
            Self::Tar(Packing::Plain | Packing::Bzip2) | Self::Single(_) | Self::Other => &[],
        }
    }

    /// Returns the wanted level, or the one closest to it that this kind knows.
    pub fn closest_level(self, wanted: Level) -> Level {
        self.levels().first().map_or(wanted, |lowest| wanted.max(*lowest))
    }
}

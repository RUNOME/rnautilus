//! What the user looks for in a folder.

use std::time::SystemTime;

use jiff::{Timestamp, ToSpan, ZonedDateTime, tz::TimeZone};

use crate::entry::{Entry, Kind};

/// When a file was changed last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Age {
    #[default]
    Any,
    Today,
    Week,
    Month,
    Year,
}

/// Kinds of files that people look for together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Group {
    #[default]
    Any,
    Folders,
    Documents,
    Pictures,
    Audio,
    Videos,
    Archives,
    Others,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub age: Age,
    pub group: Group,
}

/// One choice in the menu of the search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Narrowing {
    Age(Age),
    Group(Group),
}

impl Age {
    pub const ALL: [Self; 5] = [Self::Any, Self::Today, Self::Week, Self::Month, Self::Year];

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any Time",
            Self::Today => "Today",
            Self::Week => "Last 7 Days",
            Self::Month => "Last 30 Days",
            Self::Year => "Last 365 Days",
        }
    }

    /// Returns the start of the first day that counts.
    fn start(self, now: &ZonedDateTime) -> Option<Timestamp> {
        const WEEK_DAYS: i64 = 7;
        const MONTH_DAYS: i64 = 30;
        const YEAR_DAYS: i64 = 365;
        let days_back = match self {
            Self::Any => return None,
            Self::Today => 0,
            Self::Week => WEEK_DAYS,
            Self::Month => MONTH_DAYS,
            Self::Year => YEAR_DAYS,
        };
        let day = now.checked_sub(days_back.days()).ok()?;
        Some(day.start_of_day().ok()?.timestamp())
    }
}

impl Group {
    pub const ALL: [Self; 8] = [
        Self::Any,
        Self::Folders,
        Self::Documents,
        Self::Pictures,
        Self::Audio,
        Self::Videos,
        Self::Archives,
        Self::Others,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Anything",
            Self::Folders => "Folders",
            Self::Documents => "Documents",
            Self::Pictures => "Pictures",
            Self::Audio => "Audio",
            Self::Videos => "Videos",
            Self::Archives => "Archives",
            Self::Others => "Other Files",
        }
    }

    fn of(kind: Kind) -> Self {
        match kind {
            Kind::Folder => Self::Folders,
            Kind::Text | Kind::Page | Kind::Document | Kind::Sheet | Kind::Slides => Self::Documents,
            Kind::Picture => Self::Pictures,
            Kind::Audio => Self::Audio,
            Kind::Video => Self::Videos,
            Kind::Archive => Self::Archives,
            Kind::Font | Kind::Script | Kind::Program | Kind::Other | Kind::BrokenLink => Self::Others,
        }
    }
}

impl Query {
    pub fn has_filters(&self) -> bool {
        self.age != Age::Any || self.group != Group::Any
    }

    /// Returns whether every file is a hit.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && !self.has_filters()
    }

    pub fn narrow(&mut self, narrowing: Narrowing) {
        match narrowing {
            Narrowing::Age(age) => self.age = age,
            Narrowing::Group(group) => self.group = group,
        }
    }

    pub fn finder(&self) -> Finder {
        let now = Timestamp::now().to_zoned_datetime(TimeZone::system());
        self.finder_at(&now)
    }

    fn finder_at(&self, now: &ZonedDateTime) -> Finder {
        Finder {
            text: self.text.to_lowercase(),
            since: self.age.start(now).and_then(|start| SystemTime::try_from(start).ok()),
            group: self.group,
        }
    }
}

/// Compares files with what the user looks for.
#[derive(Clone, Debug)]
pub struct Finder {
    text: String,
    since: Option<SystemTime>,
    group: Group,
}

impl Finder {
    pub fn finds(&self, entry: &Entry) -> bool {
        let is_new = self
            .since
            .is_none_or(|since| entry.modified_at.is_some_and(|time| time >= since));
        let has_kind = self.group == Group::Any || self.group == Group::of(entry.kind);
        is_new && has_kind && entry.name.to_lowercase().contains(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use jiff::civil::date;

    use super::*;
    use crate::files::tests::TestFolder;

    fn query(text: &str, age: Age, group: Group) -> Query {
        Query {
            text: text.to_owned(),
            age,
            group,
        }
    }

    #[test]
    fn a_query_finds_by_name_age_and_kind_together() {
        let now = date(2026, 3, 9)
            .at(1, 30, 0, 0)
            .to_zoned_datetime(TimeZone::UTC)
            .expect("the date exists");
        let folder = TestFolder::new("query");
        folder.file("Trip.jpg", "");
        let changed = now.checked_sub(2.hours()).expect("the date exists").timestamp();
        let file = File::options().write(true).open(folder.path().join("Trip.jpg"));
        let file = file.expect("the file exists");
        let changed = SystemTime::try_from(changed).expect("the time fits");
        file.set_modified(changed).expect("the file is ours");
        let picture = Entry::read(folder.path().join("Trip.jpg")).expect("the file exists");
        let finds = |text, age, group| query(text, age, group).finder_at(&now).finds(&picture);
        assert!(finds("trip", Age::Any, Group::Any));
        assert!(!finds("tour", Age::Any, Group::Any));
        // The file was changed before midnight, two hours ago.
        assert!(!finds("", Age::Today, Group::Any));
        assert!(finds("", Age::Week, Group::Pictures));
        assert!(!finds("", Age::Week, Group::Videos));
    }

    #[test]
    fn a_query_without_text_and_filters_is_empty() {
        assert!(query("", Age::Any, Group::Any).is_empty());
        assert!(!query("a", Age::Any, Group::Any).is_empty());
        assert!(!query("", Age::Any, Group::Folders).is_empty());
        assert!(!query("a", Age::Any, Group::Any).has_filters());
    }
}

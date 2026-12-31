//! Deletes what the user does not want to keep any longer.

use std::{error::Error, io};

use jiff::{SignedDuration, Timestamp, ZonedDateTime, civil::DateTime};
use rtk::recent;
use runome_settings_daemon::settings::{Settings, settings_file};
use tracing::warn;

use crate::trash::{self, TrashItem};

const HOURS_PER_DAY: i64 = 24;

fn days(count: u32) -> SignedDuration {
    SignedDuration::from_hours(i64::from(count) * HOURS_PER_DAY)
}

/// Returns whether a file is in the trash for too long, where one without a date stays.
fn is_old(deleted_at: Option<DateTime>, oldest: DateTime) -> bool {
    deleted_at.is_some_and(|time| time < oldest)
}

/// Deletes files for good and goes on when one of them cannot be deleted.
fn purge(items: impl Iterator<Item = TrashItem>) -> io::Result<()> {
    let mut result = Ok(());
    for item in items {
        if let Err(error) = item.purge() {
            warn!(%error, file = %item.file.display(), "A file stays in the trash");
            result = Err(error);
        }
    }
    result
}

pub fn empty_trash() -> Result<(), Box<dyn Error>> {
    Ok(purge(trash::list().into_iter())?)
}

/// Follows the settings for the trash and the recent files.
pub fn tidy() -> Result<(), Box<dyn Error>> {
    let settings = Settings::load(&settings_file()?)?;
    if settings.history_days > 0 {
        recent::forget_older(Timestamp::now() - days(settings.history_days))?;
    }
    if settings.empties_trash {
        let oldest = (ZonedDateTime::now() - days(settings.trash_days)).datetime();
        purge(trash::list().into_iter().filter(|item| is_old(item.deleted_at, oldest)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn only_files_with_an_old_date_are_deleted() {
        let day = |number| date(2026, 5, number).at(12, 0, 0, 0);
        assert!(is_old(Some(day(1)), day(2)));
        assert!(!is_old(Some(day(3)), day(2)));
        assert!(!is_old(None, day(2)));
    }
}

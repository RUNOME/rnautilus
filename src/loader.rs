//! Reads folders in the background, so a slow disk never stops the window.

use std::{
    io,
    mem::MaybeUninit,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use rtk::{recent, window::Waker};
use rustix::fs::{
    inotify::{self, CreateFlags, Reader, WatchFlags},
    statfs,
};

use crate::{
    choices::Reach,
    entry::{Entry, count_items, read_folder},
    files::reason,
    places::Location,
    query::{Finder, Query},
    starred, trash,
    tree::OpenFolders,
};

/// Counting what is in folders may hold back the list for this long.
const COUNT_PATIENCE: Duration = Duration::from_millis(40);
/// More hits than this help nobody.
const MAX_HITS: usize = 1000;
/// Changes that come close together lead to one new look at the folder.
const CHANGE_PAUSE: Duration = Duration::from_millis(200);
const CHANGE_BUFFER_BYTES: usize = 4096;

/// How much work the user wants for a list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effort {
    pub search_below: Reach,
    pub counts: Reach,
}

/// What to look for and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub location: Location,
    pub search: Query,
    pub effort: Effort,
    /// Folders whose files are shown below them.
    pub open_folders: OpenFolders,
}

/// Returns whether a folder is on another computer, where everything takes longer.
pub fn is_far(folder: &Path) -> bool {
    const NFS: u32 = 0x6969;
    const SMB: u32 = 0x517B;
    const SMB2: u32 = 0xFE53_4D42;
    const CIFS: u32 = 0xFF53_4D42;
    /// Programs that stand for a disk, which mostly reach other computers.
    const FUSE: u32 = 0x6573_5546;
    // The numbers have 32 bits, but the system gives them with more.
    let kind = statfs(folder).map(|system| system.f_type as u32);
    kind.is_ok_and(|kind| [NFS, SMB, SMB2, CIFS, FUSE].contains(&kind))
}

pub struct Listing {
    pub wanted: Wanted,
    /// Whether the folder is on another computer.
    pub is_far: bool,
    pub entries: Result<Vec<Entry>, String>,
}

/// Reads one folder after the other for a tab, of which only the last matters.
pub struct Loader {
    waker: Waker,
    latest: Arc<AtomicU64>,
    sender: Sender<(u64, Listing)>,
    results: Receiver<(u64, Listing)>,
}

/// Returns the moment of a time on the clock of this computer.
fn system_time(time: DateTime) -> Option<SystemTime> {
    let moment = TimeZone::system().to_timestamp(time).ok()?;
    moment.try_into().ok()
}

fn trashed_entries() -> Vec<Entry> {
    let items = trash::list().into_iter();
    items
        .filter_map(|item| {
            let mut entry = Entry::read(item.file.clone()).ok()?;
            let name = item.origin.file_name()?;
            entry.name = name.to_string_lossy().into_owned();
            entry.is_hidden = false;
            entry.listed_at = item.deleted_at.and_then(system_time);
            entry.trashed = Some(item);
            Some(entry)
        })
        .collect()
}

/// Reads the files of a list that still exist and are looked for.
fn known_entries(files: Vec<PathBuf>, finder: &Finder) -> Vec<Entry> {
    let entries = files.into_iter().filter_map(|file| Entry::read(file).ok());
    entries.filter(|entry| finder.finds(entry)).take(MAX_HITS).collect()
}

/// Reads the files that were used last and are looked for.
fn recent_entries(files: Vec<(Timestamp, PathBuf)>, finder: &Finder) -> Vec<Entry> {
    let entries = files.into_iter().filter_map(|(used_at, file)| {
        let mut entry = Entry::read(file).ok()?;
        entry.listed_at = used_at.try_into().ok();
        Some(entry)
    });
    entries.filter(|entry| finder.finds(entry)).take(MAX_HITS).collect()
}

/// A search that goes on while somebody still wants the hits.
struct Search<'a> {
    finder: &'a Finder,
    is_wanted: &'a dyn Fn() -> bool,
    looks_below: bool,
}

/// Looks for files in a folder and everything below it.
fn search_folder(folder: &Path, search: &Search, hits: &mut Vec<Entry>) {
    let Ok(entries) = read_folder(folder) else {
        return;
    };
    let mut folders = Vec::new();
    for entry in entries.into_iter().filter(|entry| !entry.is_hidden) {
        if entry.is_folder() && !entry.is_link {
            folders.push(entry.path.clone());
        }
        if search.finder.finds(&entry) {
            hits.push(entry);
        }
    }
    for folder in folders.into_iter().filter(|_| search.looks_below) {
        if hits.len() >= MAX_HITS || !(search.is_wanted)() {
            break;
        }
        search_folder(&folder, search, hits);
    }
    hits.truncate(MAX_HITS);
}

fn load(wanted: &Wanted, is_wanted: &dyn Fn() -> bool) -> Result<Vec<Entry>, String> {
    let finder = wanted.search.finder();
    match &wanted.location {
        // Servers are no files, so the window lists them itself.
        Location::Network => Ok(Vec::new()),
        Location::Trash => {
            let mut entries = trashed_entries();
            entries.retain(|entry| finder.finds(entry));
            Ok(entries)
        }
        Location::Recent => recent::recent_with_times()
            .map(|files| recent_entries(files, &finder))
            .map_err(|error| reason(&error)),
        Location::Starred => starred::starred()
            .map(|files| known_entries(files, &finder))
            .map_err(|error| reason(&error)),
        Location::Folder(folder) if wanted.search.is_empty() => {
            let mut entries = read_folder(folder).map_err(|error| reason(&error))?;
            for open in wanted.open_folders.iter() {
                match read_folder(open) {
                    Ok(inner) => entries.extend(inner),
                    Err(error) => tracing::debug!(%error, folder = ?open, "An open folder cannot be read"),
                }
            }
            Ok(entries)
        }
        Location::Folder(folder) => {
            let mut hits = Vec::new();
            let search = Search {
                finder: &finder,
                is_wanted,
                looks_below: wanted.effort.search_below.covers(is_far(folder)),
            };
            search_folder(folder, &search, &mut hits);
            Ok(hits)
        }
    }
}

impl Loader {
    pub fn new(waker: Waker) -> Self {
        let (sender, results) = channel();
        Self {
            waker,
            latest: Arc::default(),
            sender,
            results,
        }
    }

    pub fn load(&self, wanted: Wanted) {
        let number = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        let (latest, sender, waker) = (Arc::clone(&self.latest), self.sender.clone(), self.waker.clone());
        let work = move || {
            let is_wanted = || latest.load(Ordering::Relaxed) == number;
            let mut entries = load(&wanted, &is_wanted);
            let is_far = wanted.location.folder().is_some_and(is_far);
            let hand_over = |entries| {
                let wanted = wanted.clone();
                // The tab may be closed by now, and then nobody needs the result.
                if sender
                    .send((
                        number,
                        Listing {
                            wanted,
                            is_far,
                            entries,
                        },
                    ))
                    .is_ok()
                {
                    waker.wake();
                }
            };
            let has_counts = wanted.effort.counts.covers(is_far);
            if let (true, Ok(list)) = (has_counts, &mut entries) {
                let started = Instant::now();
                let is_quick = || is_wanted() && started.elapsed() < COUNT_PATIENCE;
                if !count_items(list, &is_quick) {
                    hand_over(Ok(list.clone()));
                    count_items(list, &is_wanted);
                }
            }
            hand_over(entries);
        };
        if let Err(error) = thread::Builder::new().name("folder".to_owned()).spawn(work) {
            tracing::error!(%error, "A folder cannot be read");
        }
    }

    /// Returns the last wanted folder once it is read.
    pub fn take_result(&self) -> Option<Listing> {
        let latest = self.latest.load(Ordering::Relaxed);
        let mut results = self.results.try_iter();
        results.find_map(|(number, listing)| (number == latest).then_some(listing))
    }
}

/// Notices changes in the folders that are shown.
pub struct FolderWatch {
    queue: Arc<OwnedFd>,
    /// Folders with the number of their watch, if the system gave them one.
    watched: Vec<(PathBuf, Option<i32>)>,
    has_changed: Arc<AtomicBool>,
}

fn follow_changes(queue: &OwnedFd, has_changed: &AtomicBool, waker: &Waker) -> io::Result<()> {
    let mut buffer = [MaybeUninit::uninit(); CHANGE_BUFFER_BYTES];
    let mut reader = Reader::new(queue, &mut buffer);
    loop {
        reader.next()?;
        if !has_changed.swap(true, Ordering::Relaxed) {
            thread::sleep(CHANGE_PAUSE);
            waker.wake();
        }
    }
}

impl FolderWatch {
    pub fn start(waker: Waker) -> io::Result<Self> {
        let queue = Arc::new(inotify::init(CreateFlags::CLOEXEC)?);
        let has_changed = Arc::new(AtomicBool::new(false));
        let (own_queue, own_flag) = (Arc::clone(&queue), Arc::clone(&has_changed));
        thread::Builder::new().name("changes".to_owned()).spawn(move || {
            if let Err(error) = follow_changes(&own_queue, &own_flag, &waker) {
                tracing::error!(%error, "Changes by other programs are not shown anymore");
            }
        })?;
        Ok(Self {
            queue,
            watched: Vec::new(),
            has_changed,
        })
    }

    fn add(&self, folder: &Path) -> Option<i32> {
        let flags = WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVE
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::DELETE_SELF
            | WatchFlags::ONLYDIR;
        inotify::add_watch(&self.queue, folder, flags)
            .inspect_err(|error| tracing::debug!(%error, ?folder, "Changes in a folder are not noticed"))
            .ok()
    }

    /// Follows these folders and no others.
    pub fn watch(&mut self, folders: &[PathBuf]) {
        let watched = std::mem::take(&mut self.watched);
        let (kept, left): (Vec<_>, Vec<_>) = watched.into_iter().partition(|(path, _)| folders.contains(path));
        self.watched = kept;
        for (path, watch) in left {
            // Two paths to one folder share a watch.
            let is_shared = self.watched.iter().any(|(_, other)| *other == watch);
            let Some(watch) = watch.filter(|_| !is_shared) else {
                continue;
            };
            if let Err(error) = inotify::remove_watch(&self.queue, watch) {
                tracing::debug!(%error, ?path, "The folder was not watched anymore");
            }
        }
        for folder in folders {
            if !self.watched.iter().any(|(path, _)| path == folder) {
                let watch = self.add(folder);
                self.watched.push((folder.clone(), watch));
            }
        }
    }

    pub fn take_change(&self) -> bool {
        self.has_changed.swap(false, Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::files::tests::TestFolder;

    #[test]
    fn a_search_looks_below_but_not_into_hidden_folders_or_links() {
        let folder = TestFolder::new("search");
        for sub in ["one/two", ".secret"] {
            fs::create_dir_all(folder.path().join(sub)).expect("the folder is writable");
        }
        for name in ["Note.txt", "one/two/my note", ".secret/note", "other"] {
            folder.file(name, "");
        }
        std::os::unix::fs::symlink(folder.path(), folder.path().join("one/loop")).expect("the folder is writable");
        let mut hits = Vec::new();
        let query = Query {
            text: "note".to_owned(),
            ..Query::default()
        };
        let finder = query.finder();
        let mut search = Search {
            finder: &finder,
            is_wanted: &|| true,
            looks_below: true,
        };
        search_folder(folder.path(), &search, &mut hits);
        let mut names: Vec<&str> = hits.iter().map(|hit| hit.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Note.txt", "my note"]);
        search.looks_below = false;
        let mut hits = Vec::new();
        search_folder(folder.path(), &search, &mut hits);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn a_folder_that_cannot_be_read_says_why() {
        let wanted = Wanted {
            location: Location::Folder(PathBuf::from("/no/such/folder")),
            search: Query::default(),
            effort: Effort::default(),
            open_folders: OpenFolders::default(),
        };
        assert!(load(&wanted, &|| true).is_err());
    }
}

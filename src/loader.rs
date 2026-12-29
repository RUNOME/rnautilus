//! Reads folders and pictures in the background, so a slow disk never stops the window.

use std::{
    collections::HashMap,
    io,
    mem::MaybeUninit,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, SystemTime},
};

use rtk::{Pixmap, icons::load_thumbnail, window::Waker};
use rustix::fs::inotify::{self, CreateFlags, Reader, WatchFlags};

use crate::{
    entry::{Entry, Kind, read_folder},
    files::reason,
    places::Location,
    trash,
};

/// More hits than this help nobody.
const MAX_HITS: usize = 1000;
/// Changes that come close together lead to one new look at the folder.
const CHANGE_PAUSE: Duration = Duration::from_millis(200);
const CHANGE_BUFFER_BYTES: usize = 4096;
const MAX_PICTURE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_THUMBNAILS: usize = 600;

/// What to look for and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub location: Location,
    pub search: String,
}

pub struct Listing {
    pub wanted: Wanted,
    pub entries: Result<Vec<Entry>, String>,
}

/// Reads one folder after the other for a tab, of which only the last matters.
pub struct Loader {
    waker: Waker,
    latest: Arc<AtomicU64>,
    sender: Sender<(u64, Listing)>,
    results: Receiver<(u64, Listing)>,
}

fn trashed_entries() -> Vec<Entry> {
    let items = trash::list().into_iter();
    items
        .filter_map(|item| {
            let mut entry = Entry::read(item.file.clone()).ok()?;
            let name = item.origin.file_name()?;
            entry.name = name.to_string_lossy().into_owned();
            entry.is_hidden = false;
            entry.trashed = Some(item);
            Some(entry)
        })
        .collect()
}

/// Looks for a name in a folder and everything below it.
fn search_folder(folder: &Path, text: &str, is_wanted: &dyn Fn() -> bool, hits: &mut Vec<Entry>) {
    let Ok(entries) = read_folder(folder) else {
        return;
    };
    let mut folders = Vec::new();
    for entry in entries.into_iter().filter(|entry| !entry.is_hidden) {
        if entry.is_folder() && !entry.is_link {
            folders.push(entry.path.clone());
        }
        if entry.name.to_lowercase().contains(text) {
            hits.push(entry);
        }
    }
    for folder in folders {
        if hits.len() >= MAX_HITS || !is_wanted() {
            break;
        }
        search_folder(&folder, text, is_wanted, hits);
    }
    hits.truncate(MAX_HITS);
}

fn load(wanted: &Wanted, is_wanted: &dyn Fn() -> bool) -> Result<Vec<Entry>, String> {
    let text = wanted.search.to_lowercase();
    match &wanted.location {
        Location::Trash => {
            let mut entries = trashed_entries();
            entries.retain(|entry| entry.name.to_lowercase().contains(&text));
            Ok(entries)
        }
        Location::Folder(folder) if text.is_empty() => read_folder(folder).map_err(|error| reason(&error)),
        Location::Folder(folder) => {
            let mut hits = Vec::new();
            search_folder(folder, &text, is_wanted, &mut hits);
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
            let entries = load(&wanted, &is_wanted);
            // The tab may be closed by now, and then nobody needs the result.
            if sender.send((number, Listing { wanted, entries })).is_ok() {
                waker.wake();
            }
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

/// Notices changes in the folder that is shown.
pub struct FolderWatch {
    queue: Arc<OwnedFd>,
    watched: Option<(PathBuf, i32)>,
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
            watched: None,
            has_changed,
        })
    }

    pub fn watch(&mut self, folder: Option<PathBuf>) {
        if self.watched.as_ref().map(|(path, _)| path) == folder.as_ref() {
            return;
        }
        if let Some((path, watch)) = self.watched.take()
            && let Err(error) = inotify::remove_watch(&self.queue, watch)
        {
            tracing::debug!(%error, ?path, "The folder was not watched anymore");
        }
        let flags = WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVE
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::DELETE_SELF
            | WatchFlags::ONLYDIR;
        self.watched = folder.and_then(|path| {
            let watch = inotify::add_watch(&self.queue, &path, flags)
                .inspect_err(|error| tracing::debug!(%error, ?path, "Changes in a folder are not noticed"))
                .ok()?;
            Some((path, watch))
        });
    }

    pub fn take_change(&self) -> bool {
        self.has_changed.swap(false, Ordering::Relaxed)
    }
}

type PictureKey = (PathBuf, Option<SystemTime>, u32);

/// Small versions of the user's pictures.
pub struct Thumbnails {
    /// Pictures that are being read or cannot be read are empty.
    pictures: HashMap<PictureKey, Option<Rc<Pixmap>>>,
    wanted: Sender<PictureKey>,
    results: Receiver<(PictureKey, Option<Pixmap>)>,
}

impl Thumbnails {
    pub fn start(waker: Waker) -> io::Result<Self> {
        let (wanted, requests) = channel::<PictureKey>();
        let (sender, results) = channel();
        thread::Builder::new().name("pictures".to_owned()).spawn(move || {
            for key in requests {
                let picture = load_thumbnail(&key.0, key.2);
                if sender.send((key, picture)).is_err() {
                    break;
                }
                waker.wake();
            }
        })?;
        Ok(Self {
            pictures: HashMap::new(),
            wanted,
            results,
        })
    }

    pub fn update(&mut self) {
        for (key, picture) in self.results.try_iter() {
            self.pictures.insert(key, picture.map(Rc::new));
        }
        if self.pictures.len() > MAX_THUMBNAILS {
            self.pictures.clear();
        }
    }

    /// Returns a small picture of a file, or nothing until it is ready.
    pub fn get(&mut self, entry: &Entry, longest_px: u32) -> Option<Rc<Pixmap>> {
        if entry.kind != Kind::Picture || entry.size_bytes > MAX_PICTURE_BYTES {
            return None;
        }
        let key = (entry.path.clone(), entry.modified_at, longest_px);
        if let Some(picture) = self.pictures.get(&key) {
            return picture.clone();
        }
        if self.wanted.send(key.clone()).is_ok() {
            self.pictures.insert(key, None);
        }
        None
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
        search_folder(folder.path(), "note", &|| true, &mut hits);
        let mut names: Vec<&str> = hits.iter().map(|hit| hit.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Note.txt", "my note"]);
    }

    #[test]
    fn a_folder_that_cannot_be_read_says_why() {
        let wanted = Wanted {
            location: Location::Folder(PathBuf::from("/no/such/folder")),
            search: String::new(),
        };
        assert!(load(&wanted, &|| true).is_err());
    }
}

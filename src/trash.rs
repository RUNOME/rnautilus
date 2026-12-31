//! Keeps deleted files so they can come back, in the places all desktops use.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder, File},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

use jiff::civil::DateTime;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, percent_encode};
use rtk::folders::data_folders;
use rustix::process::geteuid;

use crate::{files, places::mounted_folders};

/// Only the user may look into their trash.
const PRIVATE_FOLDER: u32 = 0o700;
const INFO_ENDING: &str = ".trashinfo";
const DATE_FORMAT: &str = "%Y-%m-%dT%H:%M:%S";
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// A file in the trash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashItem {
    pub file: PathBuf,
    info: PathBuf,
    pub origin: PathBuf,
    pub deleted_at: Option<DateTime>,
}

/// One of the folders for deleted files, since every disk has its own.
#[derive(Clone, Debug)]
pub struct Trash {
    root: PathBuf,
    /// Paths in this trash start here.
    top: PathBuf,
}

/// Returns the topmost folder that is on the same disk as a folder.
fn top_of_disk(folder: &Path) -> io::Result<PathBuf> {
    let disk = fs::metadata(folder)?.dev();
    let mut top = folder;
    while let Some(parent) = top.parent() {
        if fs::metadata(parent)?.dev() != disk {
            break;
        }
        top = parent;
    }
    Ok(top.to_owned())
}

/// Returns the closest existing folder of a path that may not exist yet.
fn existing_parent(path: &Path) -> &Path {
    path.ancestors()
        .find(|folder| folder.is_dir())
        .unwrap_or(Path::new("/"))
}

impl Trash {
    fn home() -> Option<Self> {
        let data = data_folders().into_iter().next()?;
        Some(Self {
            root: data.join("Trash"),
            top: PathBuf::from("/"),
        })
    }

    fn of_disk(top: PathBuf) -> Self {
        let root = top.join(format!(".Trash-{}", geteuid().as_raw()));
        Self { root, top }
    }

    /// Finds the trash that takes a file without copying it.
    fn for_file(path: &Path) -> io::Result<Self> {
        let folder = path.parent().unwrap_or(path);
        let disk = fs::metadata(folder)?.dev();
        if let Some(home) = Self::home()
            && fs::metadata(existing_parent(&home.root))?.dev() == disk
        {
            return Ok(home);
        }
        Ok(Self::of_disk(top_of_disk(folder)?))
    }

    fn make(&self) -> io::Result<()> {
        for folder in [self.root.clone(), self.files(), self.infos()] {
            DirBuilder::new().recursive(true).mode(PRIVATE_FOLDER).create(folder)?;
        }
        if self.is_safe() {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the trash of this disk belongs to somebody else",
        ))
    }

    /// Returns whether nobody else can lead the user's files somewhere else.
    fn is_safe(&self) -> bool {
        let data = fs::symlink_metadata(&self.root);
        let is_home = self.top == Path::new("/");
        data.is_ok_and(|data| is_home || (data.is_dir() && data.uid() == geteuid().as_raw()))
    }

    fn files(&self) -> PathBuf {
        self.root.join("files")
    }

    fn infos(&self) -> PathBuf {
        self.root.join("info")
    }

    /// Claims a free name by creating its description.
    fn claim(&self, name: &OsStr) -> io::Result<(File, PathBuf, PathBuf)> {
        let mut number = 1;
        loop {
            let mut unique = name.to_owned();
            if number > 1 {
                unique.push(format!(".{number}"));
            }
            let file = self.files().join(&unique);
            let mut info_name: OsString = unique;
            info_name.push(INFO_ENDING);
            let info = self.infos().join(info_name);
            match File::create_new(&info) {
                Ok(created) if fs::symlink_metadata(&file).is_err() => return Ok((created, info, file)),
                // A file without a description is in the way, and it keeps its place.
                Ok(_) => fs::remove_file(&info)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            number += 1;
        }
    }

    fn put(&self, path: &Path) -> io::Result<TrashItem> {
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        self.make()?;
        let (mut created, info, file) = self.claim(name)?;
        let now = jiff::ZonedDateTime::now().datetime();
        let shown = path.strip_prefix(&self.top).unwrap_or(path);
        // The trash in the home folder keeps whole paths.
        let kept = if self.top == Path::new("/") { path } else { shown };
        let escaped = percent_encode(kept.as_os_str().as_bytes(), ESCAPED);
        let text = format!(
            "[Trash Info]\nPath={escaped}\nDeletionDate={}\n",
            now.strftime(DATE_FORMAT)
        );
        let moved = created
            .write_all(text.as_bytes())
            .and_then(|()| created.sync_all())
            .and_then(|()| files::rename_new(path, &file));
        if let Err(error) = moved {
            fs::remove_file(&info)?;
            return Err(error);
        }
        Ok(TrashItem {
            file,
            info,
            origin: path.to_owned(),
            deleted_at: Some(now),
        })
    }

    fn read_info(&self, info: PathBuf) -> Option<TrashItem> {
        let text = fs::read_to_string(&info).ok()?;
        let value = |key: &str| {
            let mut lines = text.lines();
            lines.find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
        };
        let bytes: Vec<u8> = percent_decode_str(value("Path")?).collect();
        let name = info.file_name()?.as_bytes().strip_suffix(INFO_ENDING.as_bytes())?;
        let file = self.files().join(OsStr::from_bytes(name));
        // A description without a file is left over from another program.
        fs::symlink_metadata(&file).ok()?;
        Some(TrashItem {
            file,
            origin: self.top.join(OsStr::from_bytes(&bytes)),
            deleted_at: value("DeletionDate").and_then(|date| date.parse().ok()),
            info,
        })
    }

    fn items(&self) -> Vec<TrashItem> {
        if !self.is_safe() {
            return Vec::new();
        }
        let Ok(infos) = fs::read_dir(self.infos()) else {
            return Vec::new();
        };
        infos.filter_map(|info| self.read_info(info.ok()?.path())).collect()
    }
}

/// Why a file did not go to the trash.
#[derive(Debug)]
pub enum PutError {
    /// The place where the file is has no trash, as most servers.
    NoTrash,
    Failed(io::Error),
}

impl From<io::Error> for PutError {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<PutError> for io::Error {
    fn from(error: PutError) -> Self {
        match error {
            PutError::NoTrash => Self::new(io::ErrorKind::Unsupported, "there is no trash in this place"),
            PutError::Failed(error) => error,
        }
    }
}

/// Returns whether files in a folder can go to the trash, which is made for that if it is missing.
pub fn is_available(folder: &Path) -> bool {
    // Servers claim that everything can be written, so only an attempt tells the truth.
    Trash::for_file(&folder.join("file")).is_ok_and(|trash| trash.make().is_ok())
}

/// Moves a file to the trash of its disk.
pub fn put(path: &Path) -> Result<TrashItem, PutError> {
    // A link itself goes to the trash, so only its folder is resolved.
    let folder = fs::canonicalize(path.parent().unwrap_or(Path::new("/")))?;
    let name = path.file_name();
    let path = folder.join(name.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?);
    let trash = Trash::for_file(&path)?;
    let holds_trash = trash.root.starts_with(&path);
    if holds_trash || path.starts_with(&trash.root) {
        let reason = "it belongs to the trash itself";
        return Err(io::Error::new(io::ErrorKind::InvalidInput, reason).into());
    }
    if let Err(error) = trash.make() {
        tracing::warn!(%error, root = ?trash.root, "There is no trash for a file");
        return Err(PutError::NoTrash);
    }
    Ok(trash.put(&path)?)
}

/// Lists what is in the trash of all disks.
pub fn list() -> Vec<TrashItem> {
    let disks = mounted_folders().into_iter().map(Trash::of_disk);
    let all = Trash::home().into_iter().chain(disks);
    all.flat_map(|trash| trash.items()).collect()
}

/// Returns the folder to watch for changes of the trash.
pub fn watched_folder() -> Option<PathBuf> {
    Trash::home().map(|trash| trash.files())
}

impl TrashItem {
    /// Puts a file back where it was and returns that place.
    pub fn restore(&self) -> io::Result<PathBuf> {
        if let Some(parent) = self.origin.parent() {
            fs::create_dir_all(parent)?;
        }
        files::rename_new(&self.file, &self.origin)?;
        fs::remove_file(&self.info)?;
        Ok(self.origin.clone())
    }

    /// Deletes a file for good.
    pub fn purge(&self) -> io::Result<()> {
        files::delete(&self.file)?;
        fs::remove_file(&self.info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TestFolder;

    fn trash_in(folder: &TestFolder) -> Trash {
        Trash {
            root: folder.path().join("Trash"),
            top: PathBuf::from("/"),
        }
    }

    #[test]
    fn files_come_back_with_their_strange_names() {
        let folder = TestFolder::new("trash-restore");
        let trash = trash_in(&folder);
        let name = OsStr::from_bytes(b"50% \n\xff.txt");
        let path = folder.path().join("sub").join(name);
        fs::create_dir(folder.path().join("sub")).expect("the folder is writable");
        for content in ["first", "second"] {
            fs::write(&path, content).expect("the folder is writable");
            trash.put(&path).expect("the trash is writable");
            assert!(!path.exists());
        }
        fs::remove_dir(folder.path().join("sub")).expect("the folder is empty");
        let items = trash.items();
        assert_eq!(items.len(), 2);
        assert!(
            items
                .iter()
                .all(|item| item.origin == path && item.deleted_at.is_some())
        );
        assert_eq!(items[0].restore().expect("the place is free"), path);
        assert!(items[1].restore().is_err(), "the restored file must not be replaced");
        assert_eq!(trash.items().len(), 1);
        items[1].purge().expect("the file is ours");
        assert!(trash.items().is_empty() && path.exists());
    }

    #[test]
    fn a_disk_keeps_paths_from_its_top() {
        let folder = TestFolder::new("trash-disk");
        let trash = Trash::of_disk(folder.path().to_owned());
        let path = folder.file("a b.txt", "x");
        let item = trash.put(&path).expect("the trash is writable");
        let info = fs::read_to_string(&item.info).expect("the description exists");
        assert!(info.contains("\nPath=a%20b.txt\n"), "{info}");
        assert_eq!(trash.items()[0].origin, path);
    }

    #[test]
    fn a_place_where_nobody_can_write_has_no_trash() {
        assert!(!is_available(Path::new("/sys/kernel")));
        assert!(matches!(put(Path::new("/sys/kernel/notes")), Err(PutError::NoTrash)));
    }

    #[test]
    fn a_trash_that_leads_elsewhere_is_refused() {
        let folder = TestFolder::new("trash-link");
        let trash = Trash::of_disk(folder.path().to_owned());
        fs::create_dir(folder.path().join("other")).expect("the folder is writable");
        std::os::unix::fs::symlink(folder.path().join("other"), &trash.root).expect("the folder is writable");
        let path = folder.file("a.txt", "x");
        assert!(trash.put(&path).is_err());
        assert!(path.exists());
    }
}

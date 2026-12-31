//! Copies, moves and deletes files without ever writing over another one.

use std::{
    collections::HashSet,
    fs::{self, File, FileTimes, Metadata},
    io::{self, Read},
    os::unix::fs::{MetadataExt, symlink},
    path::{Path, PathBuf},
};

use rustix::{
    fs::{CWD, RenameFlags, renameat_with},
    io::Errno,
};

/// How much is copied between two looks at whether the user stopped it.
const PART_BYTES: u64 = 16 * 1024 * 1024;

/// Follows a copy and can stop it.
pub trait Watcher {
    /// Hears about copied bytes and returns whether the work goes on.
    fn copied(&mut self, bytes: u64) -> bool;

    /// Hears how many bytes there will be, once that is known.
    fn expect(&mut self, _total: u64) {}
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "the work was stopped")
}

fn taken() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, "there is a file with this name already")
}

/// Says why something failed, without the number programmers use.
pub fn reason(error: &io::Error) -> String {
    let text = error.to_string();
    let end = text.find(" (os error").unwrap_or(text.len());
    text[..end].to_owned()
}

/// Renames a file unless the new name is taken.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(Errno::EXIST) => Err(taken()),
        // Some disks cannot check the name themselves.
        Err(Errno::INVAL | Errno::NOSYS) if fs::symlink_metadata(to).is_err() => fs::rename(from, to),
        Err(error) => Err(error.into()),
    }
}

/// Gives files new names at once, where a new name may still belong to another one of them.
pub fn rename_all(pairs: &[(PathBuf, PathBuf)]) -> Vec<io::Result<()>> {
    let wanted: HashSet<&PathBuf> = pairs.iter().map(|(_, to)| to).collect();
    let make_room = |(from, to): &(PathBuf, PathBuf)| {
        if from == to || !wanted.contains(from) {
            return Ok(from.clone());
        }
        let folder = from.parent().unwrap_or(Path::new("/"));
        let waiting = free_path(folder, &format!(".{}.renaming", std::process::id()));
        rename_new(from, &waiting).map(|()| waiting)
    };
    let waiting: Vec<io::Result<PathBuf>> = pairs.iter().map(make_room).collect();
    let finish = |(place, (from, to)): (io::Result<PathBuf>, &(PathBuf, PathBuf))| {
        let place = place?;
        if place == *to {
            return Ok(());
        }
        rename_new(&place, to).inspect_err(|_| {
            if place != *from
                && let Err(error) = rename_new(&place, from)
            {
                tracing::error!(%error, file = %place.display(), "A file cannot get its old name back");
            }
        })
    };
    waiting.into_iter().zip(pairs).map(finish).collect()
}

/// Makes a link to a file, with a name of its own if it is beside the file.
pub fn link(file: &Path, folder: &Path) -> io::Result<PathBuf> {
    let name = file.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_string_lossy();
    let name = if file.parent() == Some(folder) {
        format!("Link to {name}")
    } else {
        name.into_owned()
    };
    let link = free_path(folder, &name);
    symlink(file, &link)?;
    Ok(link)
}

/// Deletes a file, a link or a folder with everything in it.
pub fn delete(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Adds up the sizes of files, without following links.
pub fn total_bytes(path: &Path) -> u64 {
    let Ok(data) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !data.is_dir() {
        return data.len();
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries.flatten().map(|entry| total_bytes(&entry.path())).sum()
}

/// Goes on when a place has no room for a fact about a file, which servers often lack.
pub fn if_possible(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied
            ) =>
        {
            tracing::debug!(%error, "A copy does not keep everything about its file");
            Ok(())
        }
        result => result,
    }
}

/// Gives a copy the permissions and the time of its file.
fn keep_facts(copy: &File, data: &Metadata) -> io::Result<()> {
    if_possible(copy.set_permissions(data.permissions()))?;
    if_possible(copy.set_times(FileTimes::new().set_modified(data.modified()?)))
}

fn copy_file(from: &Path, to: &Path, watcher: &mut dyn Watcher) -> io::Result<()> {
    let source = File::open(from)?;
    let data = source.metadata()?;
    let mut target = File::create_new(to)?;
    let mut copy_all = || {
        loop {
            let bytes = io::copy(&mut (&source).take(PART_BYTES), &mut target)?;
            if bytes == 0 {
                break;
            }
            if !watcher.copied(bytes) {
                return Err(stopped());
            }
        }
        keep_facts(&target, &data)
    };
    // Half a file is worse than none.
    copy_all().inspect_err(|_| {
        if let Err(error) = fs::remove_file(to) {
            tracing::warn!(%error, "An unfinished copy stays");
        }
    })
}

/// Copies a file, a link or a whole folder to a place that is free.
pub fn copy(from: &Path, to: &Path, watcher: &mut dyn Watcher) -> io::Result<()> {
    let data = fs::symlink_metadata(from)?;
    if data.is_symlink() {
        return symlink(fs::read_link(from)?, to).map_err(|error| match error.kind() {
            io::ErrorKind::Unsupported => io::Error::new(error.kind(), "this place cannot hold links"),
            _ => error,
        });
    }
    if data.is_file() {
        return copy_file(from, to, watcher);
    }
    if !data.is_dir() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "it is not a file or folder"));
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let name = entry?.file_name();
        copy(&from.join(&name), &to.join(&name), watcher)?;
    }
    // A folder that cannot be written becomes so only after it is full.
    keep_facts(&File::open(to)?, &data)
}

/// Moves a file, and copies it first if it goes to another disk.
pub fn move_to(from: &Path, to: &Path, watcher: &mut dyn Watcher) -> io::Result<()> {
    match rename_new(from, to) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(taken());
            }
            if let Err(error) = copy(from, to, watcher) {
                if fs::symlink_metadata(to).is_ok() {
                    delete(to)?;
                }
                return Err(error);
            }
            delete(from)
        }
        result => result,
    }
}

/// Returns whether a folder would end up inside itself.
pub fn is_inside(folder: &Path, inner: &Path) -> bool {
    let is_link = fs::symlink_metadata(folder).is_ok_and(|data| data.is_symlink());
    match (fs::canonicalize(folder), fs::canonicalize(inner)) {
        (Ok(folder), Ok(inner)) => !is_link && inner.starts_with(folder),
        _ => false,
    }
}

/// Returns a path that is free, with a number before the ending if needed.
pub fn free_path(folder: &Path, name: &str) -> PathBuf {
    let whole = Path::new(name);
    let mut ending = whole.extension().map(|ending| format!(".{}", ending.to_string_lossy()));
    let mut stem = whole.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    if let Some(shorter) = stem.strip_suffix(".tar").map(str::to_owned) {
        ending = ending.map(|ending| format!(".tar{ending}"));
        stem = shorter;
    }
    let ending = ending.unwrap_or_default();
    let mut path = folder.join(name);
    let mut number = 1;
    while fs::symlink_metadata(&path).is_ok() {
        number += 1;
        path = folder.join(format!("{stem} ({number}){ending}"));
    }
    path
}

/// Returns whether files reach a folder without being copied, since they are on the same disk.
pub fn are_on_disk_of(files: &[PathBuf], folder: &Path) -> bool {
    let Ok(disk) = folder.metadata().map(|data| data.dev()) else {
        return false;
    };
    files
        .iter()
        .all(|file| file.symlink_metadata().is_ok_and(|data| data.dev() == disk))
}

#[cfg(test)]
pub mod tests {
    use std::{env, os::unix::fs::PermissionsExt};

    use super::*;

    /// A folder that is gone after the test.
    pub struct TestFolder(PathBuf);

    impl TestFolder {
        pub fn new(name: &str) -> Self {
            let folder = env::temp_dir().join(format!("rnautilus-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).expect("the folder is writable");
            Self(fs::canonicalize(folder).expect("the folder exists"))
        }

        pub fn path(&self) -> &Path {
            &self.0
        }

        pub fn file(&self, name: &str, content: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, content).expect("the folder is writable");
            path
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("The test folder stays: {error}");
            }
        }
    }

    /// Stops after a number of copied files.
    struct StopAfter(u32);

    impl Watcher for StopAfter {
        fn copied(&mut self, _bytes: u64) -> bool {
            self.0 = self.0.saturating_sub(1);
            self.0 > 0
        }
    }

    const NEVER: StopAfter = StopAfter(u32::MAX);

    #[test]
    fn a_copy_goes_on_when_the_place_keeps_no_permissions() {
        let error = |kind| Err(io::Error::from(kind));
        assert!(if_possible(error(io::ErrorKind::Unsupported)).is_ok());
        assert!(if_possible(error(io::ErrorKind::PermissionDenied)).is_ok());
        assert!(if_possible(error(io::ErrorKind::StorageFull)).is_err());
    }

    #[test]
    fn a_folder_is_copied_with_links_and_permissions() {
        const READ_ONLY: u32 = 0o444;
        let folder = TestFolder::new("copy");
        let from = folder.path().join("from");
        fs::create_dir(&from).expect("the folder is writable");
        let file = folder.file("from/a.txt", "hello");
        fs::set_permissions(&file, fs::Permissions::from_mode(READ_ONLY)).expect("the file is ours");
        symlink("a.txt", from.join("link")).expect("the folder is writable");
        symlink("/no/such/file", from.join("broken")).expect("the folder is writable");
        let to = folder.path().join("to");
        copy(&from, &to, &mut { NEVER }).expect("the folder is readable");
        assert_eq!(fs::read_to_string(to.join("link")).expect("the link works"), "hello");
        assert_eq!(
            fs::read_link(to.join("link")).expect("it is a link"),
            Path::new("a.txt")
        );
        assert!(to.join("broken").is_symlink());
        let copied = fs::metadata(to.join("a.txt")).expect("the copy exists");
        assert_eq!(copied.permissions().mode() & 0o777, READ_ONLY);
        let original = fs::metadata(&file).expect("the file exists");
        assert_eq!(copied.modified().ok(), original.modified().ok());
        assert_eq!(total_bytes(&to), total_bytes(&from));
    }

    #[test]
    fn reasons_have_no_numbers() {
        let error = fs::read("/no/such/file").expect_err("the file does not exist");
        assert_eq!(reason(&error), "No such file or directory");
        assert_eq!(reason(&stopped()), "the work was stopped");
    }

    #[test]
    fn nothing_is_ever_written_over() {
        let folder = TestFolder::new("taken");
        let (from, to) = (folder.file("from", "new"), folder.file("to", "old"));
        assert!(copy(&from, &to, &mut { NEVER }).is_err());
        assert!(move_to(&from, &to, &mut { NEVER }).is_err());
        assert_eq!(fs::read_to_string(&to).expect("the file exists"), "old");
        assert!(from.exists());
    }

    #[test]
    fn a_stopped_copy_leaves_no_half_file() {
        let folder = TestFolder::new("stopped");
        let from = folder.file("from", "content");
        let to = folder.path().join("to");
        assert!(copy(&from, &to, &mut StopAfter(1)).is_err());
        assert!(from.exists() && !to.exists());
    }

    #[test]
    fn deleting_a_link_keeps_what_it_leads_to() {
        let folder = TestFolder::new("delete");
        fs::create_dir(folder.path().join("real")).expect("the folder is writable");
        let file = folder.file("real/a", "x");
        let link = folder.path().join("link");
        symlink(folder.path().join("real"), &link).expect("the folder is writable");
        delete(&link).expect("the link is ours");
        assert!(file.exists() && !link.is_symlink());
    }

    #[test]
    fn a_second_file_with_the_same_name_gets_a_number() {
        let folder = TestFolder::new("free");
        assert_eq!(free_path(folder.path(), "a.txt"), folder.path().join("a.txt"));
        folder.file("a.txt", "");
        folder.file("a (2).txt", "");
        folder.file("b.tar.gz", "");
        folder.file(".hidden", "");
        assert_eq!(free_path(folder.path(), "a.txt"), folder.path().join("a (3).txt"));
        assert_eq!(free_path(folder.path(), "b.tar.gz"), folder.path().join("b (2).tar.gz"));
        assert_eq!(free_path(folder.path(), ".hidden"), folder.path().join(".hidden (2)"));
    }

    #[test]
    fn a_folder_is_not_put_inside_itself() {
        let folder = TestFolder::new("inside");
        let inner = folder.path().join("inner");
        fs::create_dir(&inner).expect("the folder is writable");
        assert!(is_inside(folder.path(), &inner) && is_inside(&inner, &inner));
        assert!(!is_inside(&inner, folder.path()));
    }

    #[test]
    fn files_can_swap_their_names() {
        let folder = TestFolder::new("swap");
        let (a, b, c) = (folder.file("a", "1"), folder.file("b", "2"), folder.path().join("c"));
        let read = |path: &Path| fs::read_to_string(path).expect("the file exists");
        let results = rename_all(&[(a.clone(), b.clone()), (b.clone(), a.clone())]);
        assert!(results.iter().all(Result::is_ok));
        assert_eq!((read(&a), read(&b)), ("2".to_owned(), "1".to_owned()));
        let results = rename_all(&[(a.clone(), b.clone()), (b.clone(), c.clone())]);
        assert!(results.iter().all(Result::is_ok));
        assert_eq!((read(&b), read(&c)), ("2".to_owned(), "1".to_owned()));
    }

    #[test]
    fn a_file_keeps_its_name_when_the_new_one_is_taken() {
        let folder = TestFolder::new("rename-taken");
        let (a, b) = (folder.file("a", "1"), folder.file("b", "2"));
        let c = folder.file("c", "3");
        let results = rename_all(&[(a.clone(), b.clone()), (b.clone(), c.clone())]);
        assert!(results[0].is_ok() && results[1].is_err());
        assert_eq!(fs::read_to_string(&c).expect("the file exists"), "3");
        assert_eq!(fs::read_dir(folder.path()).expect("it is readable").count(), 3);
    }

    #[test]
    fn a_link_beside_its_file_has_its_own_name() {
        let folder = TestFolder::new("link");
        let file = folder.file("a.txt", "x");
        let made = link(&file, folder.path()).expect("the folder is writable");
        assert_eq!(made, folder.path().join("Link to a.txt"));
        assert_eq!(fs::read_link(made).expect("it is a link"), file);
    }
}

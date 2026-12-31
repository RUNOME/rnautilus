//! Writes the content of an archive without letting it leave its folder.

use std::{
    cell::Cell,
    fs::{self, File, FileTimes, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Component, Path, PathBuf},
    rc::Rc,
    time::SystemTime,
};

use super::{damaged, stopped};
use crate::files::{Watcher, if_possible};

const PART_BYTES: usize = 128 * 1024;
/// The parts of a mode that say who can read, write and run a file.
const ACCESS_BITS: u32 = 0o777;
/// The user can always change what they unpacked.
pub const OWN_FILE_BITS: u32 = 0o600;
pub const OWN_FOLDER_BITS: u32 = 0o700;

/// What an archive says about a file besides its content.
#[derive(Clone, Copy, Debug, Default)]
pub struct Details {
    pub mode: Option<u32>,
    pub modified: Option<SystemTime>,
}

/// Counts what is read from an archive.
pub struct CountingReader<R> {
    inner: R,
    position: Rc<Cell<u64>>,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.position.set(self.position.get() + count as u64);
        Ok(count)
    }
}

pub struct Unpacker<'a> {
    root: &'a Path,
    watcher: &'a mut dyn Watcher,
    /// Where the reader of the archive is, if that says more about the progress than what is written.
    source: Option<Rc<Cell<u64>>>,
    seen_bytes: u64,
    folders: Vec<(PathBuf, Details)>,
    symlinks: Vec<(PathBuf, PathBuf)>,
    hard_links: Vec<(PathBuf, PathBuf)>,
}

/// Returns a name as a path that stays inside a folder.
fn inner_path(name: &Path) -> io::Result<PathBuf> {
    let mut path = PathBuf::new();
    for component in name.components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::RootDir | Component::ParentDir | Component::Prefix(_) => {
                return Err(damaged("it wants to write outside its folder"));
            }
        }
    }
    Ok(path)
}

fn apply(file: &File, details: Details, own_bits: u32) -> io::Result<()> {
    if let Some(mode) = details.mode {
        let permissions = Permissions::from_mode(mode & ACCESS_BITS | own_bits);
        if_possible(file.set_permissions(permissions))?;
    }
    match details.modified {
        Some(modified) => file.set_times(FileTimes::new().set_modified(modified)),
        None => Ok(()),
    }
}

impl<'a> Unpacker<'a> {
    pub fn new(root: &'a Path, watcher: &'a mut dyn Watcher) -> Self {
        Self {
            root,
            watcher,
            source: None,
            seen_bytes: 0,
            folders: Vec::new(),
            symlinks: Vec::new(),
            hard_links: Vec::new(),
        }
    }

    pub fn root(&self) -> &Path {
        self.root
    }

    /// Measures the progress by how much of the archive was read.
    pub fn follow_source<R: Read>(&mut self, inner: R) -> CountingReader<R> {
        let position = Rc::new(Cell::new(0));
        self.source = Some(position.clone());
        CountingReader { inner, position }
    }

    pub fn expect_bytes(&mut self, total: u64) {
        self.watcher.expect(total);
    }

    /// Tells how far the work is and fails once the user stopped it.
    pub fn report(&mut self, written: u64) -> io::Result<()> {
        let bytes = match &self.source {
            Some(position) => {
                let new = position.get() - self.seen_bytes;
                self.seen_bytes = position.get();
                new
            }
            None => written,
        };
        if self.watcher.copied(bytes) {
            Ok(())
        } else {
            Err(stopped())
        }
    }

    /// Returns the place for a file and makes the folders it is in.
    fn place(&self, name: &Path) -> io::Result<PathBuf> {
        let inner = inner_path(name)?;
        if inner.as_os_str().is_empty() {
            return Err(damaged("a file has no name"));
        }
        let path = self.root.join(inner);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        Ok(path)
    }

    pub fn folder(&mut self, name: &Path, details: Details) -> io::Result<()> {
        let path = self.root.join(inner_path(name)?);
        fs::create_dir_all(&path)?;
        if path != self.root {
            self.folders.push((path, details));
        }
        Ok(())
    }

    pub fn file(&mut self, name: &Path, content: &mut dyn Read, details: Details) -> io::Result<()> {
        let path = self.place(name)?;
        // A name that comes twice means the later one.
        if fs::symlink_metadata(&path).is_ok_and(|data| data.is_file()) {
            fs::remove_file(&path)?;
        }
        let mut file = File::create_new(&path)?;
        let mut part = vec![0; PART_BYTES];
        loop {
            let count = match content.read(&mut part) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            file.write_all(&part[..count])?;
            self.report(count as u64)?;
        }
        apply(&file, details, OWN_FILE_BITS)
    }

    /// Remembers a link, which is made last so that no file is written through it.
    pub fn symlink(&mut self, name: &Path, target: &Path) -> io::Result<()> {
        let path = self.place(name)?;
        self.symlinks.push((path, target.to_owned()));
        Ok(())
    }

    /// Remembers a second name for a file in the same archive.
    pub fn hard_link(&mut self, name: &Path, target: &Path) -> io::Result<()> {
        let path = self.place(name)?;
        self.hard_links.push((path, self.root.join(inner_path(target)?)));
        Ok(())
    }

    pub fn finish(self) -> io::Result<()> {
        for (path, target) in self.hard_links {
            fs::hard_link(target, path)?;
        }
        for (path, target) in self.symlinks {
            symlink(target, path)?;
        }
        // Inner folders come first, because changing them changes the time of the outer ones.
        for (path, details) in self.folders.into_iter().rev() {
            apply(&File::open(path)?, details, OWN_FOLDER_BITS)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TestFolder;

    struct Free;

    impl Watcher for Free {
        fn copied(&mut self, _bytes: u64) -> bool {
            true
        }
    }

    #[test]
    fn nothing_is_written_outside_the_folder() {
        let folder = TestFolder::new("unpack-outside");
        let mut free = Free;
        let mut unpacker = Unpacker::new(folder.path(), &mut free);
        for name in ["../evil", "/etc/evil", "a/../../evil", "", "."] {
            let result = unpacker.file(Path::new(name), &mut &b"x"[..], Details::default());
            assert!(result.is_err(), "{name}");
        }
        unpacker
            .file(Path::new("./a/good"), &mut &b"x"[..], Details::default())
            .expect("the name is fine");
        assert!(folder.path().join("a/good").exists());
        assert!(unpacker.hard_link(Path::new("b"), Path::new("/etc/passwd")).is_err());
    }

    #[test]
    fn files_are_not_written_through_links() {
        let folder = TestFolder::new("unpack-link");
        let (root, outside) = (folder.path().join("root"), folder.path().join("outside"));
        fs::create_dir(&root).expect("the folder is writable");
        fs::create_dir(&outside).expect("the folder is writable");
        let mut free = Free;
        let mut unpacker = Unpacker::new(&root, &mut free);
        unpacker.symlink(Path::new("way"), &outside).expect("links are allowed");
        unpacker
            .file(Path::new("way/evil"), &mut &b"x"[..], Details::default())
            .expect("it lands in a folder");
        assert!(unpacker.finish().is_err(), "the name of the link is taken");
        assert!(!outside.join("evil").exists());
    }

    #[test]
    fn programs_do_not_get_the_rights_of_their_owner() {
        let folder = TestFolder::new("unpack-mode");
        let mut free = Free;
        let mut unpacker = Unpacker::new(folder.path(), &mut free);
        let details = Details {
            mode: Some(0o104_111),
            modified: Some(SystemTime::UNIX_EPOCH),
        };
        unpacker
            .file(Path::new("tool"), &mut &b"x"[..], details)
            .expect("the folder is writable");
        let data = folder.path().join("tool").metadata().expect("the file exists");
        assert_eq!(data.permissions().mode() & 0o7777, 0o711);
        assert_eq!(data.modified().expect("times are known"), SystemTime::UNIX_EPOCH);
    }
}

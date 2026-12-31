//! Collects the files for a new archive.

use std::{
    cell::RefCell,
    fs::{self, File, Metadata},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
};

use super::{Format, Level, Password, seven_zip, stopped, tar, zip};
use crate::files::{self, Watcher};

/// What to pack and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub files: Vec<PathBuf>,
    pub target: PathBuf,
    pub format: Format,
    pub level: Level,
    pub password: Option<Password>,
    pub hides_names: bool,
}

/// One file, folder or link for the archive.
pub struct Source {
    pub path: PathBuf,
    /// Its path inside the archive, with a slash between folders.
    pub name: String,
    pub data: Metadata,
}

/// The work as the readers of all files see it.
pub type SharedWatcher<'a> = Rc<RefCell<&'a mut dyn Watcher>>;

/// Opens a file when it is needed, because only so many can be open at once.
pub struct SourceFile<'a> {
    path: PathBuf,
    file: Option<File>,
    watcher: SharedWatcher<'a>,
}

impl<'a> SourceFile<'a> {
    pub fn new(source: &Source, watcher: &SharedWatcher<'a>) -> Self {
        Self {
            path: source.path.clone(),
            file: None,
            watcher: watcher.clone(),
        }
    }
}

impl Read for SourceFile<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let file = match &mut self.file {
            Some(file) => file,
            None => self.file.insert(File::open(&self.path)?),
        };
        let count = file.read(buffer)?;
        if count == 0 {
            // The file is not needed any more, and an empty one takes its place.
            self.file = None;
            self.path = PathBuf::from("/dev/null");
        }
        if self.watcher.borrow_mut().copied(count as u64) {
            Ok(count)
        } else {
            Err(stopped())
        }
    }
}

/// Adds a file and everything in it to a list.
fn collect(path: &Path, name: String, sources: &mut Vec<Source>) -> io::Result<()> {
    let data = fs::symlink_metadata(path)?;
    let is_folder = data.is_dir();
    if !is_folder && !data.is_file() && !data.is_symlink() {
        // Things such as sockets have no content to keep.
        return Ok(());
    }
    let inner_name = name.clone();
    sources.push(Source {
        path: path.to_owned(),
        name,
        data,
    });
    if is_folder {
        let mut names: Vec<_> = fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<_, _>>()?;
        names.sort();
        for file in names {
            let name = format!("{inner_name}/{}", file.to_string_lossy());
            collect(&path.join(file), name, sources)?;
        }
    }
    Ok(())
}

impl Recipe {
    /// Writes the archive and gives it its name once it is complete.
    pub fn pack(&self, watcher: &mut dyn Watcher) -> io::Result<()> {
        let mut sources = Vec::new();
        for file in &self.files {
            let name = file.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            collect(file, name.to_string_lossy().into_owned(), &mut sources)?;
        }
        let sizes = sources.iter().filter(|source| source.data.is_file());
        watcher.expect(sizes.map(|source| source.data.len()).sum());

        let folder = self.target.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let name = self.target.file_name().unwrap_or_default().to_string_lossy();
        let work = files::free_path(folder, &format!(".{name}.packing"));
        let result = self.write(&work, &sources, watcher);
        let result = result.and_then(|()| files::rename_new(&work, &self.target));
        if fs::symlink_metadata(&work).is_ok()
            && let Err(error) = fs::remove_file(&work)
        {
            tracing::warn!(%error, file = %work.display(), "An unfinished archive stays");
        }
        result
    }

    fn write(&self, work: &Path, sources: &[Source], watcher: &mut dyn Watcher) -> io::Result<()> {
        let watcher = Rc::new(RefCell::new(watcher));
        let output = BufWriter::new(File::create_new(work)?);
        let mut output = match self.format {
            Format::Zip => zip::pack(output, sources, self, &watcher),
            Format::SevenZip => seven_zip::pack(output, sources, self, &watcher),
            Format::Tar(packing) => tar::pack(output, sources, packing, self.level, &watcher),
            Format::Single(_) | Format::Other => Err(super::unknown()),
        }?;
        output.flush()?;
        // An empty message still says that the last bytes were written.
        if watcher.borrow_mut().copied(0) {
            Ok(())
        } else {
            Err(stopped())
        }
    }
}

//! Packs files into archives and takes them out again.

mod level;
mod other;
mod pack;
mod seven_zip;
mod tar;
mod unpack;
mod zip;

use std::{
    ffi::OsStr,
    fmt, fs, io,
    path::{Path, PathBuf},
};

pub use level::Level;
pub use pack::Recipe;

use crate::files::{self, Watcher};
use unpack::Unpacker;

/// How the bytes of a file are made smaller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packing {
    Plain,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZip,
    Tar(Packing),
    /// One packed file without a name of its own.
    Single(Packing),
    /// Kinds that another program reads.
    Other,
}

/// The endings of archives, where longer ones come before those they end with.
const ENDINGS: [(&str, Format); 31] = [
    (".tar.gz", Format::Tar(Packing::Gzip)),
    (".tar.bz2", Format::Tar(Packing::Bzip2)),
    (".tar.xz", Format::Tar(Packing::Xz)),
    (".tar.zst", Format::Tar(Packing::Zstd)),
    (".tgz", Format::Tar(Packing::Gzip)),
    (".tbz2", Format::Tar(Packing::Bzip2)),
    (".tbz", Format::Tar(Packing::Bzip2)),
    (".txz", Format::Tar(Packing::Xz)),
    (".tzst", Format::Tar(Packing::Zstd)),
    (".tar", Format::Tar(Packing::Plain)),
    (".zip", Format::Zip),
    (".jar", Format::Zip),
    (".cbz", Format::Zip),
    (".7z", Format::SevenZip),
    (".cb7", Format::SevenZip),
    (".gz", Format::Single(Packing::Gzip)),
    (".bz2", Format::Single(Packing::Bzip2)),
    (".xz", Format::Single(Packing::Xz)),
    (".zst", Format::Single(Packing::Zstd)),
    (".rar", Format::Other),
    (".cbr", Format::Other),
    (".iso", Format::Other),
    (".cab", Format::Other),
    (".lha", Format::Other),
    (".lzh", Format::Other),
    (".cpio", Format::Other),
    (".rpm", Format::Other),
    (".deb", Format::Other),
    (".xar", Format::Other),
    (".pkg", Format::Other),
    (".ar", Format::Other),
];

impl Format {
    /// Returns the kind of an archive by its name with the name without its ending.
    fn split(name: &str) -> Option<(Self, &str)> {
        let small = name.to_ascii_lowercase();
        let (ending, format) = ENDINGS.iter().find(|(ending, _)| small.ends_with(ending))?;
        let stem = &name[..name.len() - ending.len()];
        (!stem.is_empty()).then_some((*format, stem))
    }

    /// Returns the kind of an archive, or nothing for other files.
    pub fn of(path: &Path) -> Option<Self> {
        let name = path.file_name().and_then(OsStr::to_str)?;
        Self::split(name).map(|(format, _)| format)
    }

    /// Returns the ending new archives get.
    pub fn ending(self) -> &'static str {
        let own = ENDINGS.iter().find(|(_, format)| *format == self);
        own.map_or("", |(ending, _)| ending)
    }

    pub fn has_passwords(self) -> bool {
        matches!(self, Self::Zip | Self::SevenZip)
    }

    /// Returns whether the names of the files can be hidden along with their content.
    pub fn can_hide_names(self) -> bool {
        self == Self::SevenZip
    }
}

/// A password that does not show up in messages.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    /// Returns nothing for an empty text, which means that there is no password.
    pub fn new(text: &str) -> Option<Self> {
        (!text.is_empty()).then(|| Self(text.to_owned()))
    }

    fn text(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Password(hidden)")
    }
}

/// Why an archive could not be read.
#[derive(Debug)]
pub enum Failure {
    /// It needs a password, or another one than the one given.
    Locked,
    Broken(io::Error),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Broken(error)
    }
}

/// A file or folder in an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    /// Is missing if the archive does not say it without being unpacked.
    pub size_bytes: Option<u64>,
    pub is_folder: bool,
}

fn damaged(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("the archive is damaged ({reason})"))
}

/// Unlike an interruption, this is not tried again by those who read or write.
fn stopped() -> io::Error {
    io::Error::other("the work was stopped")
}

fn unknown() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "this kind of archive is not known")
}

/// Lists what is in an archive.
pub fn list(archive: &Path, password: Option<&Password>) -> Result<Vec<Item>, Failure> {
    match Format::of(archive).ok_or_else(unknown)? {
        Format::Zip => zip::list(archive),
        Format::SevenZip => seven_zip::list(archive, password),
        Format::Tar(packing) => Ok(tar::list(archive, packing)?),
        Format::Single(_) => Ok(vec![Item {
            name: stem_of(archive),
            size_bytes: None,
            is_folder: false,
        }]),
        Format::Other => Ok(other::list(archive)?),
    }
}

/// Returns the name of an archive without its ending.
fn stem_of(archive: &Path) -> String {
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    Format::split(&name).map_or_else(|| name.to_string(), |(_, stem)| stem.to_owned())
}

/// Takes everything out of an archive and returns the new file or folder.
pub fn extract(
    archive: &Path,
    to: &Path,
    password: Option<&Password>,
    watcher: &mut dyn Watcher,
) -> Result<PathBuf, Failure> {
    let format = Format::of(archive).ok_or_else(unknown)?;
    let stem = stem_of(archive);
    // Nobody sees the files until all of them are complete.
    let work = files::free_path(to, &format!(".{stem}.unpacking"));
    fs::create_dir(&work)?;
    let mut unpacker = Unpacker::new(&work, watcher);
    let result = match format {
        Format::Zip => zip::extract(archive, password, &mut unpacker),
        Format::SevenZip => seven_zip::extract(archive, password, &mut unpacker),
        Format::Tar(packing) => tar::extract(archive, packing, &mut unpacker).map_err(Failure::from),
        Format::Single(packing) => tar::extract_single(archive, packing, &stem, &mut unpacker).map_err(Failure::from),
        Format::Other => other::extract(archive, &mut unpacker).map_err(Failure::from),
    };
    let result = result
        .and_then(|()| unpacker.finish().map_err(Failure::from))
        .and_then(|()| settle(&work, to, &stem).map_err(Failure::from));
    if fs::symlink_metadata(&work).is_ok()
        && let Err(error) = files::delete(&work)
    {
        tracing::warn!(%error, folder = %work.display(), "Unfinished files stay");
    }
    result
}

/// Gives unpacked files their place, in a folder of their own if there are several.
fn settle(work: &Path, to: &Path, stem: &str) -> io::Result<PathBuf> {
    let entries: Vec<_> = fs::read_dir(work)?.collect::<Result<_, _>>()?;
    let (from, name) = match &entries[..] {
        [only] => (only.path(), only.file_name().to_string_lossy().into_owned()),
        _ => (work.to_owned(), stem.to_owned()),
    };
    let target = files::free_path(to, &name);
    files::rename_new(&from, &target)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;
    use crate::files::tests::TestFolder;

    /// Counts bytes and never stops.
    #[derive(Default)]
    struct Count(u64);

    impl Watcher for Count {
        fn copied(&mut self, bytes: u64) -> bool {
            self.0 += bytes;
            true
        }
    }

    struct StopNow;

    impl Watcher for StopNow {
        fn copied(&mut self, _bytes: u64) -> bool {
            false
        }
    }

    const ALL: [Format; 7] = [
        Format::Zip,
        Format::SevenZip,
        Format::Tar(Packing::Plain),
        Format::Tar(Packing::Gzip),
        Format::Tar(Packing::Bzip2),
        Format::Tar(Packing::Xz),
        Format::Tar(Packing::Zstd),
    ];

    fn secret(text: &str) -> Option<Password> {
        Password::new(text)
    }

    /// Makes a folder with a program, an empty file, a link and a file in a folder.
    fn sample(folder: &TestFolder) -> PathBuf {
        let root = folder.path().join("thing");
        fs::create_dir_all(root.join("ünder")).expect("the folder is writable");
        let program = folder.file("thing/run.sh", "echo hello");
        fs::set_permissions(program, fs::Permissions::from_mode(0o755)).expect("the file exists");
        folder.file("thing/empty", "");
        folder.file("thing/ünder/data.txt", &"many words ".repeat(20_000));
        symlink("run.sh", root.join("link")).expect("the folder is writable");
        root
    }

    fn recipe(folder: &TestFolder, format: Format, password: Option<Password>, hides_names: bool) -> Recipe {
        Recipe {
            files: vec![sample(folder)],
            target: folder.path().join(format!("packed{}", format.ending())),
            format,
            level: Level::Normal,
            password,
            hides_names,
        }
    }

    fn out(folder: &TestFolder) -> PathBuf {
        let out = folder.path().join("out");
        fs::create_dir_all(&out).expect("the folder is writable");
        out
    }

    #[test]
    fn everything_comes_back_from_every_kind() {
        for format in ALL {
            let folder = TestFolder::new(&format!("archive-{}", format.ending()));
            let work = recipe(&folder, format, None, false);
            work.pack(&mut Count::default()).expect("the files can be packed");
            let names: Vec<String> = list(&work.target, None)
                .expect("the archive can be read")
                .into_iter()
                .map(|item| item.name)
                .collect();
            assert!(names.iter().any(|name| name.ends_with("ünder/data.txt")), "{names:?}");
            let mut count = Count::default();
            let made = extract(&work.target, &out(&folder), None, &mut count).expect("the archive is whole");
            assert_eq!(made, folder.path().join("out/thing"));
            assert!(count.0 > 0);
            let read = |name: &str| fs::read_to_string(made.join(name)).expect("the file exists");
            assert_eq!(read("ünder/data.txt").len(), "many words ".len() * 20_000);
            assert_eq!(read("link"), "echo hello");
            assert_eq!(read("empty"), "");
            let mode = made
                .join("run.sh")
                .metadata()
                .expect("the file exists")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755, "{format:?}");
            let left = fs::read_dir(out(&folder)).expect("the folder exists").count();
            assert_eq!(left, 1, "nothing unfinished stays");
        }
    }

    #[test]
    fn passwords_protect_the_content() {
        for (format, hides_names) in [
            (Format::Zip, false),
            (Format::SevenZip, false),
            (Format::SevenZip, true),
        ] {
            let folder = TestFolder::new(&format!("locked-{hides_names}-{}", format.ending()));
            let work = recipe(&folder, format, secret("rusty nail"), hides_names);
            work.pack(&mut Count::default()).expect("the files can be packed");
            let try_with = |password: Option<Password>| {
                extract(&work.target, &out(&folder), password.as_ref(), &mut Count::default())
            };
            assert!(matches!(try_with(None), Err(Failure::Locked)), "{format:?}");
            assert!(matches!(try_with(secret("wrong")), Err(Failure::Locked)), "{format:?}");
            assert_eq!(fs::read_dir(out(&folder)).expect("the folder exists").count(), 0);
            assert_eq!(matches!(list(&work.target, None), Err(Failure::Locked)), hides_names);
            let made = try_with(secret("rusty nail")).expect("the password is right");
            assert!(made.join("ünder/data.txt").exists());
            let bytes = fs::read(&work.target).expect("the archive exists");
            let shows_name = bytes.windows("run.sh".len()).any(|part| part == b"run.sh");
            assert!(!(shows_name && hides_names));
        }
    }

    #[test]
    fn stopping_leaves_nothing_behind() {
        for format in ALL {
            let folder = TestFolder::new(&format!("stop-{}", format.ending()));
            let work = recipe(&folder, format, None, false);
            assert!(work.pack(&mut StopNow).is_err());
            assert_eq!(fs::read_dir(folder.path()).expect("the folder exists").count(), 1);
            work.pack(&mut Count::default()).expect("the files can be packed");
            assert!(extract(&work.target, &out(&folder), None, &mut StopNow).is_err());
            assert_eq!(fs::read_dir(out(&folder)).expect("the folder exists").count(), 0);
        }
    }

    #[test]
    fn a_higher_level_makes_smaller_archives() {
        const WORDS: [&str; 8] = ["rust", "nail", "window", "folder", "paper", "gives", "takes", "never"];
        const WORD_COUNT: usize = 60_000;
        // The words follow each other like in a text that nobody planned.
        let mut state: u32 = 1;
        let text: String = (0..WORD_COUNT)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let digits = state >> 24;
                format!("{}{digits} ", WORDS[(state >> 16) as usize % WORDS.len()])
            })
            .collect();
        for format in ALL {
            let folder = TestFolder::new(&format!("level-{}", format.ending()));
            let file = folder.file("text.txt", &text);
            let sizes: Vec<u64> = format
                .levels()
                .iter()
                .map(|level| {
                    let target = folder.path().join(format!("{}{}", level.name(), format.ending()));
                    let work = Recipe {
                        files: vec![file.clone()],
                        target: target.clone(),
                        format,
                        level: *level,
                        password: None,
                        hides_names: false,
                    };
                    work.pack(&mut Count::default()).expect("the file can be packed");
                    let made = extract(&target, &out(&folder), None, &mut Count::default()).expect("it is whole");
                    assert_eq!(fs::read_to_string(made).expect("the file came back"), text);
                    fs::metadata(target).expect("the archive exists").len()
                })
                .collect();
            let is_stored = format.levels().first() == Some(&Level::Store);
            assert!(!is_stored || sizes[0] >= text.len() as u64, "{format:?} {sizes:?}");
            assert!(sizes.last() <= sizes.first(), "{format:?} {sizes:?}");
        }
    }

    #[test]
    fn several_files_get_a_folder_of_their_own() {
        let folder = TestFolder::new("archive-several");
        let work = Recipe {
            files: vec![folder.file("a.txt", "a"), folder.file("b.txt", "b")],
            target: folder.path().join("both.tar.gz"),
            format: Format::Tar(Packing::Gzip),
            level: Level::Normal,
            password: None,
            hides_names: false,
        };
        work.pack(&mut Count::default()).expect("the files can be packed");
        let made = extract(&work.target, folder.path(), None, &mut Count::default()).expect("the archive is whole");
        assert_eq!(made, folder.path().join("both"));
        assert!(made.join("a.txt").exists() && made.join("b.txt").exists());
    }

    #[test]
    fn a_damaged_archive_is_reported() {
        for ending in [".zip", ".7z", ".tar.gz", ".tar.xz", ".gz"] {
            let folder = TestFolder::new(&format!("damaged-{ending}"));
            let archive = folder.file(&format!("broken{ending}"), "this is not an archive at all, only text");
            let result = extract(&archive, &out(&folder), None, &mut Count::default());
            assert!(matches!(result, Err(Failure::Broken(_))), "{ending}");
            assert_eq!(fs::read_dir(out(&folder)).expect("the folder exists").count(), 0);
        }
    }

    #[test]
    fn archives_are_known_by_their_name() {
        assert_eq!(
            Format::of(Path::new("/a/Thing.TAR.GZ")),
            Some(Format::Tar(Packing::Gzip))
        );
        assert_eq!(Format::of(Path::new("notes.gz")), Some(Format::Single(Packing::Gzip)));
        assert_eq!(Format::of(Path::new(".zip")), None);
        assert_eq!(Format::of(Path::new("picture.png")), None);
        assert_eq!(stem_of(Path::new("/a/v1.2.tar.xz")), "v1.2");
        assert_eq!(Format::Tar(Packing::Xz).ending(), ".tar.xz");
    }
}

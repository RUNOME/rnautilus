//! Reads and writes 7z files.

use std::{
    fs::{self, File},
    io::{self, BufWriter, Cursor, Read},
    os::unix::ffi::OsStrExt,
    os::unix::fs::MetadataExt,
    path::Path,
    thread,
    time::SystemTime,
};

use lzma_rust2::LzmaOptions;
use sevenz_rust2::{
    ArchiveEntry, ArchiveReader, ArchiveWriter, EncoderConfiguration, EncoderMethod, Error, NtTime, SourceReader,
    encoder_options::{AesEncoderOptions, EncoderOptions, Lzma2Options},
};

use super::{
    Failure, Item, Level, Password, Recipe, damaged,
    pack::{SharedWatcher, Source, SourceFile},
    unpack::{Details, Unpacker},
};

/// Files are packed together up to this size, which makes many small ones much smaller.
const BLOCK_BYTES: u64 = 64 * 1024 * 1024;
const PART_BYTES: u64 = 16 * 1024 * 1024;
const MAX_THREADS: u32 = 4;
/// The highest level needs most of this for a single thread.
const MAX_MEMORY_KIB: u32 = 1024 * 1024;
/// Where 7-Zip keeps the mode of a file among the attributes that Windows uses.
const MODE_SHIFT: u32 = 16;
const HAS_MODE: u32 = 0x8000;
const FOLDER_ATTRIBUTE: u32 = 0x10;
const FILE_ATTRIBUTE: u32 = 0x20;
const KIND_BITS: u32 = 0o170_000;
const SYMLINK_KIND: u32 = 0o120_000;

fn io_error(error: Error) -> io::Error {
    match error {
        Error::Io(error, _) | Error::FileOpen(error, _) | Error::MaybeBadPassword(error) => error,
        Error::BadSignature(_) => damaged("it does not start like a 7z file"),
        Error::ChecksumVerificationFailed | Error::NextHeaderCrcMismatch => damaged("a checksum is wrong"),
        other => io::Error::other(other.to_string()),
    }
}

/// Tells a missing or wrong password from other problems.
fn failure(error: Error, has_password: bool) -> Failure {
    let is_senseless = match &error {
        Error::PasswordRequired => return Failure::Locked,
        // A wrong password turns the content into something that makes no sense.
        Error::ChecksumVerificationFailed | Error::NextHeaderCrcMismatch | Error::MaybeBadPassword(_) => true,
        Error::Io(error, _) => matches!(
            error.kind(),
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof
        ),
        _ => false,
    };
    if has_password && is_senseless {
        Failure::Locked
    } else {
        Failure::Broken(io_error(error))
    }
}

fn open(archive: &Path, password: Option<&Password>) -> Result<ArchiveReader<File>, Failure> {
    let key = password.map_or_else(sevenz_rust2::Password::empty, |password| password.text().into());
    ArchiveReader::open(archive, key).map_err(|error| failure(error, password.is_some()))
}

fn clean_name(name: &str) -> String {
    name.replace('\\', "/")
}

pub fn list(archive: &Path, password: Option<&Password>) -> Result<Vec<Item>, Failure> {
    let reader = open(archive, password)?;
    let items = reader.archive().files.iter().map(|entry| Item {
        name: clean_name(entry.name()),
        size_bytes: Some(entry.size()),
        is_folder: entry.is_directory(),
    });
    Ok(items.collect())
}

fn details(entry: &ArchiveEntry) -> Details {
    let attributes = entry.windows_attributes;
    let has_mode = entry.has_windows_attributes && attributes & HAS_MODE != 0;
    Details {
        mode: has_mode.then_some(attributes >> MODE_SHIFT),
        modified: entry
            .has_last_modified_date
            .then(|| SystemTime::from(entry.last_modified_date)),
    }
}

pub fn extract(archive: &Path, password: Option<&Password>, unpacker: &mut Unpacker) -> Result<(), Failure> {
    let mut reader = open(archive, password)?;
    unpacker.expect_bytes(reader.archive().files.iter().map(ArchiveEntry::size).sum());
    let result = reader.for_each_entries(|entry, content| {
        let name = clean_name(entry.name());
        let (name, details) = (Path::new(&name), details(entry));
        if entry.is_directory() {
            unpacker.folder(name, details)?;
        } else if details.mode.is_some_and(|mode| mode & KIND_BITS == SYMLINK_KIND) {
            let mut target = String::new();
            content.read_to_string(&mut target)?;
            unpacker.symlink(name, Path::new(&target))?;
        } else {
            unpacker.file(name, content, details)?;
        }
        Ok(true)
    });
    result.map_err(|error| failure(error, password.is_some()))
}

fn entry_of(source: &Source) -> ArchiveEntry {
    let mut entry = if source.data.is_dir() {
        ArchiveEntry::new_directory(&source.name)
    } else {
        ArchiveEntry::new_file(&source.name)
    };
    let kind = if source.data.is_dir() {
        FOLDER_ATTRIBUTE
    } else {
        FILE_ATTRIBUTE
    };
    entry.has_windows_attributes = true;
    entry.windows_attributes = kind | HAS_MODE | (source.data.mode() << MODE_SHIFT);
    let modified = source.data.modified().ok();
    if let Some(time) = modified.and_then(|time| NtTime::try_from(time).ok()) {
        entry.has_last_modified_date = true;
        entry.last_modified_date = time;
    }
    entry
}

fn packing_method(level: Level) -> EncoderConfiguration {
    if level == Level::Store {
        return EncoderConfiguration::new(EncoderMethod::COPY);
    }
    let thread_memory = LzmaOptions::with_preset(level.step()).get_memory_usage();
    let threads = thread::available_parallelism().map_or(1, |count| count.get() as u32);
    let threads = threads.min(MAX_THREADS).min(MAX_MEMORY_KIB / thread_memory).max(1);
    let packing = Lzma2Options::from_level_mt(level.step(), threads, PART_BYTES);
    EncoderConfiguration::new(EncoderMethod::LZMA2).with_options(EncoderOptions::Lzma2(packing))
}

pub fn pack(
    output: BufWriter<File>,
    sources: &[Source],
    recipe: &Recipe,
    watcher: &SharedWatcher,
) -> io::Result<BufWriter<File>> {
    let mut writer = ArchiveWriter::new(output).map_err(io_error)?;
    let mut methods = vec![packing_method(recipe.level)];
    if let Some(password) = &recipe.password {
        methods.insert(0, AesEncoderOptions::new(password.text().into()).into());
    }
    writer.set_content_methods(methods);
    writer.set_encrypt_header(recipe.hides_names && recipe.password.is_some());

    let (full, empty): (Vec<&Source>, Vec<&Source>) = sources
        .iter()
        .partition(|source| !source.data.is_dir() && (source.data.is_symlink() || source.data.len() > 0));
    for source in empty {
        writer
            .push_archive_entry(entry_of(source), None::<&[u8]>)
            .map_err(io_error)?;
    }
    let mut block: Vec<&Source> = Vec::new();
    let mut block_bytes = 0;
    for source in full {
        block_bytes += source.data.len();
        block.push(source);
        if block_bytes >= BLOCK_BYTES {
            push_block(&mut writer, &block, watcher)?;
            block.clear();
            block_bytes = 0;
        }
    }
    push_block(&mut writer, &block, watcher)?;
    writer.finish()
}

fn push_block(
    writer: &mut ArchiveWriter<BufWriter<File>>,
    block: &[&Source],
    watcher: &SharedWatcher,
) -> io::Result<()> {
    if block.is_empty() {
        return Ok(());
    }
    let mut readers: Vec<SourceReader<Box<dyn Read + '_>>> = Vec::new();
    for source in block {
        let content: Box<dyn Read> = if source.data.is_symlink() {
            let target = fs::read_link(&source.path)?;
            Box::new(Cursor::new(target.as_os_str().as_bytes().to_vec()))
        } else {
            Box::new(SourceFile::new(source, watcher))
        };
        readers.push(content.into());
    }
    let entries = block.iter().map(|source| entry_of(source)).collect();
    writer.push_archive_entries(entries, readers).map_err(io_error)?;
    Ok(())
}

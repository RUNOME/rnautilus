//! Reads and writes zip files.

use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read},
    path::Path,
    time::SystemTime,
};

use jiff::{Timestamp, tz::TimeZone};
use zip::{AesMode, CompressionMethod, DateTime, ZipArchive, ZipWriter, result::ZipError, write::SimpleFileOptions};

use super::{
    Failure, Item, Level, Password, Recipe, damaged,
    pack::{SharedWatcher, Source, SourceFile},
    unpack::{Details, Unpacker},
};

/// Files from this size on need a longer form of their entry.
const LARGE_FILE_BYTES: u64 = u32::MAX as u64;

fn io_error(error: ZipError) -> io::Error {
    match error {
        ZipError::Io(error) => error,
        ZipError::InvalidArchive(reason) => damaged(&reason),
        other => io::Error::other(other.to_string()),
    }
}

/// Tells a missing or wrong password from other problems.
fn failure(error: ZipError) -> Failure {
    match error {
        ZipError::InvalidPassword | ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => Failure::Locked,
        other => Failure::Broken(io_error(other)),
    }
}

/// Old programs on Windows wrote the names with the wrong kind of slash.
fn clean_name(name: &str) -> String {
    name.replace('\\', "/")
}

fn open(archive: &Path) -> Result<ZipArchive<BufReader<File>>, Failure> {
    ZipArchive::new(BufReader::new(File::open(archive)?)).map_err(failure)
}

pub fn list(archive: &Path) -> Result<Vec<Item>, Failure> {
    let mut archive = open(archive)?;
    let mut items = Vec::new();
    for index in 0..archive.len() {
        let file = archive.by_index_raw(index).map_err(failure)?;
        items.push(Item {
            name: clean_name(&file.name().map_err(failure)?),
            size_bytes: Some(file.size()),
            is_folder: file.is_dir(),
        });
    }
    Ok(items)
}

/// The format keeps the time on the clock of whoever made the archive.
fn system_time(time: DateTime) -> Option<SystemTime> {
    let time = jiff::civil::DateTime::try_from(time).ok()?;
    let zoned = time.to_zoned_datetime(TimeZone::system()).ok()?;
    SystemTime::try_from(zoned.timestamp()).ok()
}

fn clock_time(time: SystemTime) -> Option<DateTime> {
    let zoned = Timestamp::try_from(time).ok()?.to_zoned_datetime(TimeZone::system());
    DateTime::try_from(zoned.datetime()).ok()
}

pub fn extract(archive: &Path, password: Option<&Password>, unpacker: &mut Unpacker) -> Result<(), Failure> {
    let mut archive = open(archive)?;
    let mut total = 0;
    for index in 0..archive.len() {
        total += archive.by_index_raw(index).map_err(failure)?.size();
    }
    unpacker.expect_bytes(total);
    for index in 0..archive.len() {
        let is_locked = archive.by_index_raw(index).map_err(failure)?.encrypted();
        let file = match password.filter(|_| is_locked) {
            Some(password) => archive.by_index_decrypt(index, password.text().as_bytes()),
            None => archive.by_index(index),
        };
        let mut file = file.map_err(failure)?;
        let name = clean_name(&file.name().map_err(failure)?);
        let name = Path::new(&name);
        let details = Details {
            mode: file.unix_mode(),
            modified: file.last_modified().and_then(system_time),
        };
        let result = if file.is_dir() {
            unpacker.folder(name, details)
        } else if file.is_symlink() {
            let mut target = String::new();
            file.read_to_string(&mut target)
                .and_then(|_| unpacker.symlink(name, Path::new(&target)))
        } else {
            unpacker.file(name, &mut file, details)
        };
        // Some wrong passwords are found out only when the content makes no sense.
        result.map_err(|error| match error.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput if is_locked => Failure::Locked,
            _ => Failure::Broken(error),
        })?;
    }
    Ok(())
}

pub fn pack(
    output: BufWriter<File>,
    sources: &[Source],
    recipe: &Recipe,
    watcher: &SharedWatcher,
) -> io::Result<BufWriter<File>> {
    use std::os::unix::fs::MetadataExt;
    let mut writer = ZipWriter::new(output);
    let (method, level) = match recipe.level {
        Level::Store => (CompressionMethod::Stored, None),
        level => (CompressionMethod::Deflated, Some(level.step().into())),
    };
    for source in sources {
        let mut options = SimpleFileOptions::default()
            .compression_method(method)
            .compression_level(level)
            .unix_permissions(source.data.mode())
            .large_file(source.data.len() >= LARGE_FILE_BYTES);
        if let Some(time) = source.data.modified().ok().and_then(clock_time) {
            options = options.last_modified_time(time);
        }
        if source.data.is_dir() {
            writer.add_directory(source.name.as_str(), options).map_err(io_error)?;
            continue;
        }
        if let Some(password) = &recipe.password {
            options = options.with_aes_encryption(AesMode::Aes256, password.text());
        }
        if source.data.is_symlink() {
            let target = fs::read_link(&source.path)?;
            writer
                .add_symlink(source.name.as_str(), target.to_string_lossy(), options)
                .map_err(io_error)?;
        } else {
            writer.start_file(source.name.as_str(), options).map_err(io_error)?;
            io::copy(&mut SourceFile::new(source, watcher), &mut writer)?;
        }
    }
    writer.finish().map_err(io_error)
}

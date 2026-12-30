//! Reads and writes tar files and files that are packed on their own.

use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
    time::{Duration, SystemTime},
};

use bzip2::{read::MultiBzDecoder, write::BzEncoder};
use flate2::{read::MultiGzDecoder, write::GzEncoder};
use lzma_rust2::{XzOptions, XzReader, XzWriter};
use tar::{Archive, Builder, EntryType, Header};

use super::{
    Item, Packing,
    pack::{SharedWatcher, Source, SourceFile},
    unpack::{Details, Unpacker},
};

const XZ_LEVEL: u32 = 6;
/// Is about as small as gzip makes files, and many times as fast.
const ZSTD_LEVEL: i32 = 6;

fn unpacked<'a>(source: impl Read + 'a, packing: Packing) -> io::Result<Box<dyn Read + 'a>> {
    let source = BufReader::new(source);
    Ok(match packing {
        Packing::Plain => Box::new(source),
        Packing::Gzip => Box::new(MultiGzDecoder::new(source)),
        Packing::Bzip2 => Box::new(MultiBzDecoder::new(source)),
        Packing::Xz => Box::new(XzReader::new(source, true)),
        Packing::Zstd => Box::new(zstd::Decoder::with_buffer(source)?),
    })
}

pub fn list(archive: &Path, packing: Packing) -> io::Result<Vec<Item>> {
    let mut archive = Archive::new(unpacked(File::open(archive)?, packing)?);
    let mut items = Vec::new();
    for entry in archive.entries()? {
        let entry = entry?;
        items.push(Item {
            name: entry.path()?.to_string_lossy().into_owned(),
            size_bytes: Some(entry.size()),
            is_folder: entry.header().entry_type().is_dir(),
        });
    }
    Ok(items)
}

pub fn extract(archive: &Path, packing: Packing, unpacker: &mut Unpacker) -> io::Result<()> {
    let file = File::open(archive)?;
    unpacker.expect_bytes(file.metadata()?.len());
    let source = unpacker.follow_source(file);
    let mut archive = Archive::new(unpacked(source, packing)?);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.into_owned();
        let header = entry.header();
        let details = Details {
            mode: header.mode().ok(),
            modified: header
                .mtime()
                .ok()
                .and_then(|seconds| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))),
        };
        let link = |entry: &tar::Entry<_>| {
            let target = entry.link_name()?;
            let target = target.ok_or_else(|| super::damaged("a link leads nowhere"))?;
            io::Result::Ok(target.into_owned())
        };
        match header.entry_type() {
            EntryType::Directory => unpacker.folder(&name, details)?,
            EntryType::Symlink => unpacker.symlink(&name, &link(&entry)?)?,
            EntryType::Link => unpacker.hard_link(&name, &link(&entry)?)?,
            EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse => {
                unpacker.file(&name, &mut entry, details)?;
            }
            // Devices and notes of other programs are not files of the user.
            _ => {}
        }
        unpacker.report(0)?;
    }
    Ok(())
}

/// Unpacks a file that is not in an archive.
pub fn extract_single(archive: &Path, packing: Packing, name: &str, unpacker: &mut Unpacker) -> io::Result<()> {
    let file = File::open(archive)?;
    let data = file.metadata()?;
    unpacker.expect_bytes(data.len());
    let source = unpacker.follow_source(file);
    let details = Details {
        mode: None,
        modified: data.modified().ok(),
    };
    unpacker.file(Path::new(name), &mut unpacked(source, packing)?, details)
}

pub fn pack(
    output: BufWriter<File>,
    sources: &[Source],
    packing: Packing,
    watcher: &SharedWatcher,
) -> io::Result<BufWriter<File>> {
    match packing {
        Packing::Plain => write_all(output, sources, watcher),
        Packing::Gzip => {
            let packer = GzEncoder::new(output, flate2::Compression::default());
            write_all(packer, sources, watcher)?.finish()
        }
        Packing::Bzip2 => {
            let packer = BzEncoder::new(output, bzip2::Compression::default());
            write_all(packer, sources, watcher)?.finish()
        }
        Packing::Xz => {
            let packer = XzWriter::new(output, XzOptions::with_preset(XZ_LEVEL))?;
            write_all(packer, sources, watcher)?.finish()
        }
        Packing::Zstd => {
            let packer = zstd::Encoder::new(output, ZSTD_LEVEL)?;
            write_all(packer, sources, watcher)?.finish()
        }
    }
}

fn write_all<W: Write>(output: W, sources: &[Source], watcher: &SharedWatcher) -> io::Result<W> {
    let mut builder = Builder::new(output);
    for source in sources {
        let mut header = Header::new_gnu();
        header.set_metadata(&source.data);
        if source.data.is_symlink() {
            header.set_size(0);
            builder.append_link(&mut header, &source.name, fs::read_link(&source.path)?)?;
        } else if source.data.is_dir() {
            header.set_size(0);
            builder.append_data(&mut header, format!("{}/", source.name), io::empty())?;
        } else {
            // A file that grows in the meantime must not spill into the next one.
            let content = SourceFile::new(source, watcher).take(source.data.len());
            builder.append_data(&mut header, &source.name, content)?;
        }
    }
    builder.into_inner()
}

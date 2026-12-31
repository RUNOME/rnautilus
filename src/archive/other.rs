//! Reads rarer kinds of archives with the bsdtar program of libarchive.

use std::{
    fs::{self, Permissions},
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

use super::{
    Item,
    unpack::{OWN_FILE_BITS, OWN_FOLDER_BITS, Unpacker},
};
use crate::files::if_possible;

const PROGRAM: &str = "bsdtar";
/// How often the program is asked whether it is done.
const LOOK_TIME: Duration = Duration::from_millis(50);

fn start(command: &mut Command) -> io::Result<Child> {
    command.stdin(Stdio::null()).spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            let reason = "this kind of archive needs the program bsdtar, which comes with libarchive";
            return io::Error::new(io::ErrorKind::NotFound, reason);
        }
        error
    })
}

/// Turns the last message of the program into an error.
fn problem(messages: &[u8]) -> io::Error {
    let text = String::from_utf8_lossy(messages);
    let useful = text.lines().rfind(|line| !line.contains("Error exit delayed"));
    let reason = useful.map_or("the archive cannot be read", |line| {
        line.strip_prefix("bsdtar: ").unwrap_or(line)
    });
    io::Error::other(reason.trim().to_owned())
}

pub fn list(archive: &Path) -> io::Result<Vec<Item>> {
    let mut command = Command::new(PROGRAM);
    command.arg("-tf").arg(archive);
    let output = start(command.stdout(Stdio::piped()).stderr(Stdio::piped()))?.wait_with_output()?;
    if !output.status.success() {
        return Err(problem(&output.stderr));
    }
    let names = String::from_utf8_lossy(&output.stdout);
    let items = names.lines().map(|name| Item {
        name: name.to_owned(),
        size_bytes: None,
        is_folder: name.ends_with('/'),
    });
    Ok(items.collect())
}

/// Lets the user change unpacked files, because those of a disc image are only for reading.
fn unlock(path: &Path) -> io::Result<()> {
    let data = fs::symlink_metadata(path)?;
    if data.is_symlink() {
        return Ok(());
    }
    let own_bits = if data.is_dir() { OWN_FOLDER_BITS } else { OWN_FILE_BITS };
    let mode = data.permissions().mode();
    if mode & own_bits != own_bits {
        if_possible(fs::set_permissions(path, Permissions::from_mode(mode | own_bits)))?;
    }
    if data.is_dir() {
        for entry in fs::read_dir(path)? {
            unlock(&entry?.path())?;
        }
    }
    Ok(())
}

pub fn extract(archive: &Path, unpacker: &mut Unpacker) -> io::Result<()> {
    // Even unfinished files have to be unlocked, or they could not be removed.
    let result = run(archive, unpacker);
    unlock(unpacker.root()).and(result)
}

fn run(archive: &Path, unpacker: &mut Unpacker) -> io::Result<()> {
    let mut command = Command::new(PROGRAM);
    command.arg("-xf").arg(archive).arg("-C").arg(unpacker.root());
    command.args(["--no-same-owner", "--no-same-permissions"]);
    let mut child = start(command.stdout(Stdio::null()).stderr(Stdio::piped()))?;
    let mut messages = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
    // The program would wait forever if nobody read its messages.
    let reader = thread::Builder::new().name("messages".to_owned()).spawn(move || {
        let mut text = Vec::new();
        messages.read_to_end(&mut text).map(|_| text)
    })?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if let Err(error) = unpacker.report(0) {
            child.kill()?;
            child.wait()?;
            return Err(error);
        }
        thread::sleep(LOOK_TIME);
    };
    let text = reader
        .join()
        .map_err(|_| io::Error::other("the messages could not be read"))??;
    if status.success() { Ok(()) } else { Err(problem(&text)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{self, tests::TestFolder};

    #[test]
    fn files_that_are_only_for_reading_are_unlocked() {
        const READ_ONLY_FOLDER: u32 = 0o555;
        const READ_ONLY_FILE: u32 = 0o444;
        let folder = TestFolder::new("unlock");
        fs::create_dir_all(folder.path().join("disc/deep")).expect("the folder is writable");
        let file = folder.file("disc/deep/data", "x");
        fs::set_permissions(&file, Permissions::from_mode(READ_ONLY_FILE)).expect("the file exists");
        for name in ["disc/deep", "disc"] {
            let path = folder.path().join(name);
            fs::set_permissions(path, Permissions::from_mode(READ_ONLY_FOLDER)).expect("the folder exists");
        }
        unlock(&folder.path().join("disc")).expect("the files belong to the user");
        fs::write(&file, "y").expect("the file can be changed");
        files::delete(&folder.path().join("disc")).expect("the folder can be removed");
    }
}

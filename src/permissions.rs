//! Who may do what with files.

use std::{
    fs::{self, Permissions},
    io,
    os::unix::fs::PermissionsExt,
    path::Path,
};

use rustix::process::{getgroups, getuid};

use crate::entry::Entry;

const READ: u32 = 0o4;
const WRITE: u32 = 0o2;
const EXECUTE: u32 = 0o1;
const ALL: u32 = 0o7;
const EXECUTE_FOR_ALL: u32 = 0o111;
/// What people usually pick, as the bits of one kind of user.
const FILE_CHOICES: [(u32, &str); 3] = [(0, "None"), (READ, "Read-Only"), (READ | WRITE, "Read and Write")];
const FOLDER_CHOICES: [(u32, &str); 4] = [
    (0, "None"),
    (READ, "List Files Only"),
    (READ | EXECUTE, "Access Files"),
    (ALL, "Create and Delete Files"),
];

/// A kind of user with its own rights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Owner,
    Group,
    Others,
}

impl Who {
    pub const ALL: [Self; 3] = [Self::Owner, Self::Group, Self::Others];

    /// Returns where the bits of these users start.
    fn shift(self) -> u32 {
        match self {
            Self::Owner => 6,
            Self::Group => 3,
            Self::Others => 0,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Owner => "Owner",
            Self::Group => "Group",
            Self::Others => "Others",
        }
    }
}

/// Returns the rights to choose from.
pub fn choices(is_folder: bool) -> &'static [(u32, &'static str)] {
    if is_folder { &FOLDER_CHOICES } else { &FILE_CHOICES }
}

/// Returns the bits that matter for the choices.
pub fn access(mode: u32, who: Who, is_folder: bool) -> u32 {
    let bits = mode >> who.shift() & ALL;
    // Whether a file is a program has its own switch.
    if is_folder { bits } else { bits & !EXECUTE }
}

pub fn access_name(mode: u32, who: Who, is_folder: bool) -> &'static str {
    let bits = access(mode, who, is_folder);
    let known = choices(is_folder).iter().find(|(choice, _)| *choice == bits);
    known.map_or("Other", |(_, name)| name)
}

/// Changes the rights of some users and leaves everything else as it is.
pub fn with_access(mode: u32, who: Who, bits: u32, is_folder: bool) -> u32 {
    let kept = if is_folder { 0 } else { mode >> who.shift() & EXECUTE };
    mode & !(ALL << who.shift()) | (bits | kept) << who.shift()
}

pub fn is_program(mode: u32) -> bool {
    mode & EXECUTE_FOR_ALL != 0
}

/// Lets everybody start a file who may read it, or nobody.
pub fn with_program(mode: u32, is_program: bool) -> u32 {
    let readers = mode >> 2 & EXECUTE_FOR_ALL;
    let mode = mode & !EXECUTE_FOR_ALL;
    if is_program { mode | readers } else { mode }
}

/// Returns whether the user can change who may use a file.
pub fn can_change(entry: &Entry) -> bool {
    let user = getuid();
    user.is_root() || user.as_raw() == entry.user_id
}

/// Returns to which kind of user somebody belongs for a file.
fn kind_of(user: u32, groups: &[u32], entry: &Entry) -> Who {
    if user == entry.user_id {
        Who::Owner
    } else if groups.contains(&entry.group_id) {
        Who::Group
    } else {
        Who::Others
    }
}

/// Says what the user may do with a file.
pub fn own_access(entry: &Entry) -> &'static str {
    let groups: Vec<u32> = getgroups()
        .unwrap_or_default()
        .iter()
        .map(|group| group.as_raw())
        .collect();
    let who = kind_of(getuid().as_raw(), &groups, entry);
    access_name(entry.mode, who, entry.is_folder())
}

pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(mode))
}

/// Returns the rights of a file that match those of the folder it is in.
fn mode_below(folder_mode: u32, file_mode: u32) -> u32 {
    Who::ALL.into_iter().fold(file_mode, |mode, who| {
        with_access(mode, who, folder_mode >> who.shift() & (READ | WRITE), false)
    })
}

/// Gives everything in a folder the rights of the folder, without following links.
pub fn spread(folder: &Path) -> io::Result<()> {
    let folder_mode = fs::symlink_metadata(folder)?.permissions().mode();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let data = fs::symlink_metadata(&path)?;
        if data.is_dir() {
            set_mode(&path, folder_mode)?;
            spread(&path)?;
        } else if data.is_file() {
            set_mode(&path, mode_below(folder_mode, data.permissions().mode()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TestFolder;

    #[test]
    fn rights_change_only_for_the_chosen_users() {
        assert_eq!(with_access(0o755, Who::Group, READ | WRITE, false), 0o775);
        assert_eq!(with_access(0o644, Who::Others, 0, false), 0o640);
        assert_eq!(with_access(0o4755, Who::Others, 0, true), 0o4750);
    }

    #[test]
    fn only_those_who_read_a_program_can_start_it() {
        assert_eq!(with_program(0o640, true), 0o750);
        assert_eq!(with_program(0o755, false), 0o644);
        assert!(is_program(0o100) && !is_program(0o666));
    }

    #[test]
    fn rights_have_names() {
        assert_eq!(access_name(0o755, Who::Owner, true), "Create and Delete Files");
        assert_eq!(access_name(0o755, Who::Others, true), "Access Files");
        assert_eq!(access_name(0o755, Who::Others, false), "Read-Only");
        assert_eq!(access_name(0o200, Who::Owner, false), "Other");
    }

    #[test]
    fn a_folder_passes_on_its_rights_but_makes_no_programs() {
        let folder = TestFolder::new("spread");
        let file = folder.file("note", "x");
        let inner = folder.path().join("inner");
        fs::create_dir(&inner).expect("the folder is writable");
        set_mode(folder.path(), 0o750).expect("the folder is mine");
        set_mode(&file, 0o600).expect("the file is mine");
        spread(folder.path()).expect("everything is mine");
        let mode = |path: &Path| fs::metadata(path).expect("it exists").permissions().mode() & 0o777;
        assert_eq!((mode(&file), mode(&inner)), (0o640, 0o750));
    }
}

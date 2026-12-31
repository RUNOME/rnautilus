//! The names of the users and groups that files belong to.

use std::{cell::RefCell, collections::HashMap, fs};

use rustix::process::geteuid;

/// Reads the names with their numbers from a list such as the one of all users.
fn read_names(text: &str) -> HashMap<u32, String> {
    const NUMBER_FIELD: usize = 2;
    let line = |line: &str| {
        let mut parts = line.split(':');
        let name = parts.next()?.to_owned();
        Some((parts.nth(NUMBER_FIELD - 1)?.parse().ok()?, name))
    };
    text.lines().filter_map(line).collect()
}

fn names_in(list: &str) -> HashMap<u32, String> {
    let text = fs::read_to_string(list).unwrap_or_else(|error| {
        tracing::warn!(%error, list, "The names of owners are not known");
        String::new()
    });
    read_names(&text)
}

thread_local! {
    static USERS: RefCell<Option<HashMap<u32, String>>> = const { RefCell::new(None) };
    static GROUPS: RefCell<Option<HashMap<u32, String>>> = const { RefCell::new(None) };
}

fn name_or_number(names: &HashMap<u32, String>, id: u32) -> String {
    names.get(&id).cloned().unwrap_or_else(|| id.to_string())
}

pub fn user_name(id: u32) -> String {
    // Many files ask for the same few names.
    USERS.with_borrow_mut(|users| name_or_number(users.get_or_insert_with(|| names_in("/etc/passwd")), id))
}

/// Returns the name of a user, and says so if it is the one at the computer.
pub fn owner_text(id: u32) -> String {
    let name = user_name(id);
    if id == geteuid().as_raw() {
        format!("{name} (You)")
    } else {
        name
    }
}

pub fn group_name(id: u32) -> String {
    GROUPS.with_borrow_mut(|groups| name_or_number(groups.get_or_insert_with(|| names_in("/etc/group")), id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_have_names_or_else_numbers() {
        let names = read_names("root:x:0:0:root:/root:/bin/sh\nzoe:x:1000:1000::/home/zoe:/bin/sh\nbroken\n");
        assert_eq!(name_or_number(&names, 1000), "zoe");
        assert_eq!(name_or_number(&names, 7), "7");
    }
}

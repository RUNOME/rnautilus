//! The addresses that the user connected to before.

use std::{fs, io, path::PathBuf};

use rtk::file_apps::config_home;

use super::Address;

const LIST: &str = "runome/servers";
/// More than these make the list hard to read.
const MAX_SERVERS: usize = 12;

fn list() -> io::Result<PathBuf> {
    let home = config_home().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the user has no home folder"))?;
    Ok(home.join(LIST))
}

/// Has the server used last at its start.
#[derive(Debug, Default)]
pub struct KnownServers(Vec<Address>);

impl KnownServers {
    fn read(text: &str) -> Self {
        let addresses = text.lines().filter_map(|line| Address::parse(line).ok());
        Self(addresses.take(MAX_SERVERS).collect())
    }

    fn text(&self) -> String {
        self.0.iter().map(|address| format!("{address}\n")).collect()
    }

    pub fn load() -> Self {
        match list().and_then(fs::read_to_string) {
            Ok(text) => Self::read(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                tracing::warn!(%error, "The earlier servers cannot be read");
                Self::default()
            }
        }
    }

    fn write(&self) -> io::Result<()> {
        let list = list()?;
        if let Some(folder) = list.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = list.with_extension("new");
        fs::write(&new, self.text())?;
        fs::rename(new, list)
    }

    fn save(&self) {
        if let Err(error) = self.write() {
            tracing::warn!(%error, "The earlier servers count only for this window");
        }
    }

    pub fn all(&self) -> &[Address] {
        &self.0
    }

    fn put_first(&mut self, address: Address) {
        self.0.retain(|known| *known != address);
        self.0.insert(0, address);
        self.0.truncate(MAX_SERVERS);
    }

    pub fn add(&mut self, address: Address) {
        self.put_first(address);
        self.save();
    }

    pub fn forget(&mut self, address: &Address) {
        self.0.retain(|known| known != address);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_used_last_comes_first_and_only_once() {
        let mut known = KnownServers::read("sftp://a/\nnonsense\nsmb://b/x\n");
        known.put_first(Address::parse("smb://b/x").expect("the address is valid"));
        assert_eq!(known.text(), "smb://b/x\nsftp://a/\n");
        for number in 0..MAX_SERVERS {
            known.put_first(Address::parse(&format!("sftp://h{number}")).expect("the address is valid"));
        }
        assert_eq!(known.all().len(), MAX_SERVERS);
        assert_eq!(known.all()[0].host, format!("h{}", MAX_SERVERS - 1));
    }
}

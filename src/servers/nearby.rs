//! Finds servers in the network and the folders that they share.

use std::{
    process::Command,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
    time::Duration,
};

use rtk::{programs::output_within, window::Waker};

use super::Address;

const NAME: &str = "standard::display-name";
const TARGET: &str = "standard::target-uri";
/// The list of every computer that announces files.
const NETWORK: &str = "network:///";

/// Something that can be connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nearby {
    pub name: String,
    pub address: Address,
}

#[derive(Debug)]
struct Listing {
    /// The server whose shares these are, or nothing for the whole network.
    server: Option<Address>,
    found: Vec<Nearby>,
}

pub struct NearbyServers {
    waker: Waker,
    sender: Sender<Listing>,
    listings: Receiver<Listing>,
    pub servers: Vec<Nearby>,
    /// The server that was asked last with what it shares.
    pub shares: Option<(Address, Vec<Nearby>)>,
    has_looked: bool,
    waiting: usize,
}

/// Reads one line of a list, where each fact follows its name.
fn read_line(line: &str) -> Option<Nearby> {
    let (_, name) = line.split_once(&format!("{NAME}="))?;
    let (name, address) = name.split_once(&format!(" {TARGET}="))?;
    // Windows hides shares whose names end like this.
    let is_hidden = name.ends_with('$');
    let address = Address::parse(address)
        .inspect_err(|problem| tracing::debug!(line, problem, "A server is not shown"))
        .ok()?;
    (!is_hidden).then(|| Nearby {
        name: name.to_owned(),
        address,
    })
}

/// Reads a list, where the lines of a server leave out what is known about it.
fn read_list(text: &str, server: Option<&Address>) -> Vec<Nearby> {
    let mut found: Vec<Nearby> = text.lines().filter_map(read_line).collect();
    if let Some(server) = server {
        for share in &mut found {
            share.address = share.address.with_login_of(server);
        }
    }
    found.sort_by_key(|nearby| nearby.name.to_lowercase());
    found.dedup();
    found
}

fn list(server: Option<&Address>) -> Vec<Nearby> {
    /// A server that is off answers nothing at all.
    const LIMIT: Duration = Duration::from_mins(1);
    let place = server.map_or_else(|| NETWORK.to_owned(), ToString::to_string);
    let facts = format!("{NAME},{TARGET}");
    let output = output_within(Command::new("gio").args(["list", "-a", &facts, &place]), "", LIMIT);
    match output {
        Ok(output) => {
            if !output.status.success() {
                let problem = String::from_utf8_lossy(&output.stderr);
                tracing::warn!(place, problem = problem.trim(), "Servers cannot be listed");
            }
            read_list(&String::from_utf8_lossy(&output.stdout), server)
        }
        Err(error) => {
            tracing::warn!(%error, "The program that lists servers cannot start");
            Vec::new()
        }
    }
}

impl NearbyServers {
    pub fn new(waker: Waker) -> Self {
        let (sender, listings) = channel();
        Self {
            waker,
            sender,
            listings,
            servers: Vec::new(),
            shares: None,
            has_looked: false,
            waiting: 0,
        }
    }

    fn start(&mut self, server: Option<Address>) {
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        let work = move || {
            let found = list(server.as_ref());
            // The window may be closed by now, and then nobody needs the list.
            if sender.send(Listing { server, found }).is_ok() {
                waker.wake();
            }
        };
        match thread::Builder::new().name("nearby".to_owned()).spawn(work) {
            Ok(_) => self.waiting += 1,
            Err(error) => tracing::error!(%error, "Servers cannot be looked for"),
        }
    }

    /// Looks around in the network when somebody wants to see it for the first time.
    pub fn look_once(&mut self) {
        if !std::mem::replace(&mut self.has_looked, true) {
            self.start(None);
        }
    }

    pub fn look_again(&mut self) {
        self.has_looked = false;
        self.look_once();
    }

    pub fn list_shares(&mut self, server: Address) {
        self.start(Some(server));
    }

    pub fn is_looking(&self) -> bool {
        self.waiting > 0
    }

    /// Takes in what was found.
    pub fn update(&mut self) {
        for listing in self.listings.try_iter() {
            self.waiting = self.waiting.saturating_sub(1);
            match listing.server {
                Some(server) => self.shares = Some((server, listing.found)),
                None => self.servers = listing.found,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_read_with_their_names() {
        let text = "dnssd-server-Media._smb._tcp\t0\t(shortcut)\tstandard::display-name=Media \
                    standard::target-uri=smb://127.0.0.1:445/\n\
                    dnssd-server-Office._webdav._tcp\t0\t(shortcut)\tstandard::display-name=Office \
                    standard::target-uri=dav+sd://Office._webdav._tcp.local\n\
                    dnssd-server-Big%20Box._sftp-ssh._tcp\t0\t(shortcut)\tstandard::display-name=Big Box \
                    standard::target-uri=sftp://guest@127.0.0.1:22/srv\n";
        let found = read_list(text, None);
        let texts: Vec<_> = found
            .iter()
            .map(|near| (near.name.as_str(), near.address.to_string()))
            .collect();
        assert_eq!(
            texts,
            [
                ("Big Box", "sftp://guest@127.0.0.1/srv".to_owned()),
                ("Media", "smb://127.0.0.1:445/".to_owned()),
            ]
        );
    }

    #[test]
    fn shares_keep_the_port_and_user_of_their_server() {
        let text = "My Music\t0\t(mountable)\tstandard::display-name=My Music \
                    standard::target-uri=smb://127.0.0.1/My%20Music\n\
                    IPC$\t0\t(mountable)\tstandard::display-name=IPC$ standard::target-uri=smb://127.0.0.1/IPC$\n";
        let server = Address::parse("smb://me@127.0.0.1:4450/").expect("the address is valid");
        let found = read_list(text, Some(&server));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].address.to_string(), "smb://me@127.0.0.1:4450/My%20Music");
    }
}

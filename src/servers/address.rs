//! Addresses of folders on other computers.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use zbus::Variant;

/// What has to be escaped in a path or a name.
const RESERVED: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'`')
    .add(b'{')
    .add(b'}');

/// A path with facts that tell gvfs which server is meant.
pub type MountSpec = (Vec<u8>, HashMap<&'static str, Variant<'static>>);

/// How computers offer their files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Sftp,
    Ftp,
    Ftps,
    Smb,
    Nfs,
    Dav,
    Davs,
}

/// What people type before "://" for each protocol, where the first one is the usual one.
const SCHEMES: [(&str, Protocol); 8] = [
    ("sftp", Protocol::Sftp),
    ("ssh", Protocol::Sftp),
    ("ftp", Protocol::Ftp),
    ("ftps", Protocol::Ftps),
    ("smb", Protocol::Smb),
    ("nfs", Protocol::Nfs),
    ("dav", Protocol::Dav),
    ("davs", Protocol::Davs),
];

impl Protocol {
    fn scheme(self) -> &'static str {
        let own = SCHEMES.iter().find(|(_, protocol)| *protocol == self);
        own.map_or("", |(scheme, _)| scheme)
    }

    fn default_port(self) -> Option<u16> {
        const SFTP_PORT: u16 = 22;
        const FTP_PORT: u16 = 21;
        match self {
            Self::Sftp => Some(SFTP_PORT),
            Self::Ftp | Self::Ftps => Some(FTP_PORT),
            Self::Smb | Self::Nfs | Self::Dav | Self::Davs => None,
        }
    }

    /// Returns the package that brings the protocol when it is not part of gvfs itself.
    pub fn package(self) -> &'static str {
        match self {
            Self::Smb => "gvfs-smb",
            Self::Nfs => "gvfs-nfs",
            Self::Sftp | Self::Ftp | Self::Ftps | Self::Dav | Self::Davs => "gvfs",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub protocol: Protocol,
    user: Option<String>,
    pub host: String,
    port: Option<u16>,
    /// Starts with a slash.
    path: String,
}

fn decoded(text: &str) -> Option<String> {
    let text = percent_decode_str(text).decode_utf8().ok()?;
    // A line break or an empty byte would end the address early for others.
    (!text.contains(char::is_control)).then(|| text.into_owned())
}

/// Splits a server into its name and port, where the name can be in brackets.
fn split_port(server: &str) -> Option<(&str, Option<u16>)> {
    let name_end = server.rfind(']').map_or(0, |bracket| bracket + 1);
    match server[name_end..].rfind(':') {
        Some(colon) => {
            let (name, port) = server.split_at(name_end + colon);
            Some((name, Some(port[1..].parse().ok()?)))
        }
        None => Some((server, None)),
    }
}

impl Address {
    /// Understands an address such as sftp://me@server/folder or \\server\share.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const NO_PROTOCOL: &str = "Addresses start with a protocol, such as sftp:// or smb://.";
        const INVALID: &str = "This is not a valid address.";
        let text = text.trim();
        let windows = text
            .strip_prefix(r"\\")
            .map(|rest| format!("smb://{}", rest.replace('\\', "/")));
        let text = windows.as_deref().unwrap_or(text);
        let (scheme, rest) = text.split_once("://").ok_or(NO_PROTOCOL)?;
        let scheme = scheme.to_lowercase();
        let known = SCHEMES.iter().find(|(name, _)| *name == scheme);
        let (_, protocol) = *known.ok_or("This protocol is not known. Try sftp:// or smb://.")?;
        let (server, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (user, server) = match server.rsplit_once('@') {
            // A password in an address would be saved with it, so it is asked for later.
            Some((user, server)) => (Some(user.split(':').next().unwrap_or(user)), server),
            None => (None, server),
        };
        let (host, port) = split_port(server).ok_or(INVALID)?;
        if host.is_empty() || host.contains(char::is_whitespace) {
            return Err("The name of the server is missing.");
        }
        let user = user.map(|user| decoded(user).ok_or(INVALID)).transpose()?;
        let path = decoded(path).ok_or(INVALID)?;
        Ok(Self {
            protocol,
            user: user.filter(|user| !user.is_empty()),
            host: decoded(host).ok_or(INVALID)?.to_lowercase(),
            port: port.filter(|port| Some(*port) != protocol.default_port()),
            path: format!("/{}", path.trim_matches('/')),
        })
    }

    /// Returns the address of the folder where a connection starts, from the facts gvfs has about it.
    pub fn of_connection(facts: &HashMap<String, String>, start: &Path) -> Option<Self> {
        let fact = |name: &str| facts.get(name).cloned();
        let kind = fact("type")?;
        let (protocol, path) = match kind.as_str() {
            "smb-share" => (Protocol::Smb, fact("share")?),
            "dav" if fact("ssl").as_deref() == Some("true") => (Protocol::Davs, start.to_str()?.to_owned()),
            "dav" => (Protocol::Dav, start.to_str()?.to_owned()),
            _ => {
                let (_, protocol) = *SCHEMES.iter().find(|(name, _)| *name == kind)?;
                (protocol, start.to_str()?.to_owned())
            }
        };
        let user = match (fact("domain"), fact("user")) {
            (Some(domain), Some(user)) => Some(format!("{domain};{user}")),
            (_, user) => user,
        };
        Some(Self {
            protocol,
            user,
            host: fact("host").or_else(|| fact("server"))?.to_lowercase(),
            port: fact("port").and_then(|port| port.parse().ok()),
            path: format!("/{}", path.trim_matches('/')),
        })
    }

    /// Returns the address of a folder below this one, unless its name cannot be written.
    pub fn below(&self, folder: &Path) -> Option<Self> {
        let path = format!("{}/{}", self.path, folder.to_str()?);
        Some(Self {
            path: format!("/{}", path.trim_matches('/')),
            ..self.clone()
        })
    }

    /// Returns the path from another address to this one, if this one is below it on the same server.
    pub fn path_from(&self, start: &Self) -> Option<PathBuf> {
        let server = |address: &Self| {
            let user = address.user.clone();
            (address.protocol, user, address.host.clone(), address.port)
        };
        let below = Path::new(&self.compared_path())
            .strip_prefix(start.compared_path())
            .ok()?
            .to_owned();
        (server(self) == server(start)).then_some(below)
    }

    /// Returns the path in the way it is compared, since Windows servers ignore the case of what they share.
    fn compared_path(&self) -> String {
        match self.share() {
            Some((share, below)) => format!("/{}/{below}", share.to_lowercase()),
            None => self.path.clone(),
        }
    }

    /// Returns the last part of the path, or the server when there is none.
    pub fn short_name(&self) -> &str {
        let last = self.path.rsplit('/').next();
        last.filter(|name| !name.is_empty()).unwrap_or(&self.host)
    }

    /// Returns the shared folder of a Windows server with the path below it.
    fn share(&self) -> Option<(&str, &str)> {
        let path = self.path.trim_start_matches('/');
        let (share, below) = path.split_once('/').unwrap_or((path, ""));
        (self.protocol == Protocol::Smb && !share.is_empty()).then_some((share, below))
    }

    /// Adds how a server was reached, which lists of its folders leave out.
    pub fn with_login_of(&self, server: &Self) -> Self {
        Self {
            user: server.user.clone(),
            port: server.port,
            ..self.clone()
        }
    }

    /// Returns whether the address is a server that only lists what it shares.
    pub fn lists_shares(&self) -> bool {
        self.protocol == Protocol::Smb && self.share().is_none()
    }

    /// Describes the address the way gvfs does.
    pub fn spec(&self) -> MountSpec {
        let mut path = self.path.clone();
        let mut facts: Vec<(&'static str, String)> = Vec::new();
        let mut user = self.user.as_deref();
        match self.protocol {
            Protocol::Smb => {
                facts.push(("server", self.host.clone()));
                if let Some((domain, name)) = user.and_then(|user| user.split_once(';')) {
                    facts.push(("domain", domain.to_owned()));
                    user = Some(name);
                }
                let kind = match self.share() {
                    Some((share, below)) => {
                        facts.push(("share", share.to_lowercase()));
                        path = format!("/{below}");
                        "smb-share"
                    }
                    None => "smb-server",
                };
                facts.push(("type", kind.to_owned()));
            }
            Protocol::Dav | Protocol::Davs => {
                let is_encrypted = self.protocol == Protocol::Davs;
                facts.extend([
                    ("type", "dav".to_owned()),
                    ("ssl", is_encrypted.to_string()),
                    ("host", self.host.clone()),
                ]);
            }
            Protocol::Sftp | Protocol::Ftp | Protocol::Ftps | Protocol::Nfs => {
                facts.extend([("type", self.protocol.scheme().to_owned()), ("host", self.host.clone())]);
            }
        }
        facts.extend(user.map(|user| ("user", user.to_owned())));
        facts.extend(self.port.map(|port| ("port", port.to_string())));
        let facts = facts
            .into_iter()
            .map(|(name, value)| (name, Variant::from(ended(&value))));
        (ended(&path), facts.collect())
    }
}

/// Returns a text with the empty byte that ends it for programs in C.
fn ended(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

impl std::fmt::Display for Address {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let escaped = |text: &str| utf8_percent_encode(text, RESERVED).to_string();
        write!(formatter, "{}://", self.protocol.scheme())?;
        if let Some(user) = &self.user {
            write!(formatter, "{}@", escaped(user))?;
        }
        formatter.write_str(&self.host)?;
        if let Some(port) = self.port {
            write!(formatter, ":{port}")?;
        }
        formatter.write_str(&escaped(&self.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> Address {
        Address::parse(text).expect("the address is valid")
    }

    #[test]
    fn a_connection_has_the_address_it_came_from() {
        let connection = |facts: &[(&str, &str)], start: &str| {
            let facts = facts
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
            let address = Address::of_connection(&facts.collect(), Path::new(start));
            address.map(|address| address.to_string())
        };
        let sftp = [("type", "sftp"), ("host", "h"), ("user", "me"), ("port", "2222")];
        assert_eq!(connection(&sftp, "/").as_deref(), Some("sftp://me@h:2222/"));
        let smb = [("type", "smb-share"), ("server", "NAS"), ("share", "my music")];
        assert_eq!(connection(&smb, "/").as_deref(), Some("smb://nas/my%20music"));
        let dav = [("type", "dav"), ("ssl", "true"), ("host", "h")];
        assert_eq!(connection(&dav, "/dav").as_deref(), Some("davs://h/dav"));
        assert_eq!(connection(&[("type", "mtp"), ("host", "phone")], "/"), None);
    }

    #[test]
    fn folders_are_found_below_their_server() {
        let below = |start: &str, folder: &str| address(start).below(Path::new(folder)).map(|found| found.to_string());
        assert_eq!(below("sftp://h/", "srv/a b").as_deref(), Some("sftp://h/srv/a%20b"));
        assert_eq!(below("smb://nas/music", "").as_deref(), Some("smb://nas/music"));
        let path = |to: &str, from: &str| address(to).path_from(&address(from));
        assert_eq!(path("sftp://h/srv/a", "sftp://h/"), Some(PathBuf::from("srv/a")));
        assert_eq!(
            path("smb://nas/Music/Songs", "smb://nas/music"),
            Some(PathBuf::from("Songs"))
        );
        assert_eq!(path("sftp://h/srvice", "sftp://h/srv"), None);
        assert_eq!(path("sftp://other@h/srv", "sftp://h/"), None);
    }

    /// Returns the path and the facts in the order of their names.
    fn spec(text: &str) -> (String, String) {
        let clean = |bytes: &[u8]| {
            let (end, text) = bytes.split_last().expect("the text has an end");
            assert_eq!(*end, 0);
            String::from_utf8(text.to_vec()).expect("the text is readable")
        };
        let (path, facts) = address(text).spec();
        let mut facts: Vec<String> = facts
            .into_iter()
            .map(|(name, value)| {
                let value: Vec<u8> = value.try_into().expect("the value has bytes");
                format!("{name}={}", clean(&value))
            })
            .collect();
        facts.sort();
        (clean(&path), facts.join(" "))
    }

    #[test]
    fn addresses_are_described_as_by_other_programs() {
        for (text, path, facts) in [
            (
                "sftp://me@h1.invalid:2222/srv/x",
                "/srv/x",
                "host=h1.invalid port=2222 type=sftp user=me",
            ),
            ("ssh://H1.invalid:22", "/", "host=h1.invalid type=sftp"),
            ("ftp://127.0.0.1:1/pub", "/pub", "host=127.0.0.1 port=1 type=ftp"),
            ("ftps://127.0.0.1", "/", "host=127.0.0.1 type=ftps"),
            (
                "smb://127.0.0.1:1/Share/Sub%20dir",
                "/Sub dir",
                "port=1 server=127.0.0.1 share=share type=smb-share",
            ),
            ("smb://127.0.0.1/", "/", "server=127.0.0.1 type=smb-server"),
            (
                "smb://DOM;me@127.0.0.1/share",
                "/",
                "domain=DOM server=127.0.0.1 share=share type=smb-share user=me",
            ),
            ("nfs://127.0.0.1/export/a", "/export/a", "host=127.0.0.1 type=nfs"),
            (
                "dav://me@127.0.0.1:1/dav/x",
                "/dav/x",
                "host=127.0.0.1 port=1 ssl=false type=dav user=me",
            ),
            ("davs://127.0.0.1/", "/", "host=127.0.0.1 ssl=true type=dav"),
            ("dav://[::1]:1/", "/", "host=[::1] port=1 ssl=false type=dav"),
            (r"\\nas\Music\New", "/New", "server=nas share=music type=smb-share"),
        ] {
            assert_eq!(spec(text), (path.to_owned(), facts.to_owned()), "{text}");
        }
    }

    #[test]
    fn a_password_never_stays_in_an_address() {
        assert_eq!(address("ftp://me:secret@host/a b").to_string(), "ftp://me@host/a%20b");
        assert_eq!(address("sftp://me:se@cret@host/").to_string(), "sftp://me@host/");
    }

    #[test]
    fn an_address_that_cannot_work_is_refused() {
        for text in [
            "",
            "server",
            "http://server/",
            "sftp://",
            "sftp://me@/x",
            "sftp://my server/",
            "sftp://host:port/",
            "sftp://host:99999/",
            "sftp://host/a%0ab",
        ] {
            assert!(Address::parse(text).is_err(), "{text}");
        }
        assert!(address("smb://nas").lists_shares());
        assert!(!address("smb://nas/x").lists_shares() && !address("sftp://nas").lists_shares());
    }
}

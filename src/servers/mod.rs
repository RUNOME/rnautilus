//! Folders on other computers, which gvfs brings into the file system.

mod address;
mod connector;
mod known;
mod nearby;

use std::{
    collections::HashMap,
    env,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use rtk::window::Waker;
use runome_settings_daemon::client::{Bus, Service, ServiceLink};
use serde::Deserialize;
use zbus::{Connection as BusConnection, ObjectPath, OwnedObjectPath, OwnedVariant, Type};

pub use address::Address;
pub use connector::{ChoiceQuestion, ConnectEvent, Connecting, Login, LoginQuestion};
pub use known::KnownServers;
pub use nearby::{Nearby, NearbyServers};

use address::MountSpec;

const TRACKER_PATH: &str = "/org/gtk/vfs/mounttracker";

/// A connection as gvfs describes it.
#[derive(Debug, Deserialize, Type)]
struct MountFacts {
    owner: String,
    path: OwnedObjectPath,
    name: String,
    _stable_name: String,
    _content_types: String,
    _icon: String,
    _symbol: String,
    _encoding: String,
    is_visible: bool,
    folder: Vec<u8>,
    spec: (Vec<u8>, HashMap<String, OwnedVariant>),
    start: Vec<u8>,
}

#[zbus::proxy(
    interface = "org.gtk.vfs.MountTracker",
    default_service = "org.gtk.vfs.Daemon",
    default_path = "/org/gtk/vfs/mounttracker"
)]
trait Tracker {
    fn list_mounts2(&self, is_visible_only: bool) -> zbus::Result<Vec<MountFacts>>;
    fn lookup_mount(&self, spec: &MountSpec) -> zbus::Result<MountFacts>;
    fn mount_location(&self, spec: &MountSpec, asker: &(&str, ObjectPath<'_>)) -> zbus::Result<()>;
}

#[zbus::proxy(interface = "org.gtk.vfs.Mount")]
trait Mount {
    fn unmount(&self, asker: &str, asker_path: &ObjectPath<'_>, flags: u32) -> zbus::Result<()>;
}

/// Reads a path that ends with an empty byte.
fn path_from(bytes: &[u8]) -> PathBuf {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    PathBuf::from(OsStr::from_bytes(&bytes[..end]))
}

/// A server whose files are in a folder of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    owner: String,
    path: OwnedObjectPath,
    pub name: String,
    pub folder: PathBuf,
}

impl Server {
    fn from_facts(facts: MountFacts) -> Option<Self> {
        let folder = path_from(&facts.folder);
        let is_shown = facts.is_visible && !folder.as_os_str().is_empty();
        is_shown.then_some(Self {
            owner: facts.owner,
            path: facts.path,
            name: facts.name,
            folder,
        })
    }

    pub fn holds(&self, folder: &Path) -> bool {
        folder.starts_with(&self.folder)
    }
}

/// The servers that are connected now.
pub struct Servers;

impl Service for Servers {
    const BUS: Bus = Bus::Session;
    const BUS_NAME: &'static str = "org.gtk.vfs.Daemon";
    const WATCHED_PATH: Option<&'static str> = Some(TRACKER_PATH);
    type State = Vec<Server>;
    /// The server to leave.
    type Request = Server;

    async fn read(bus: &BusConnection) -> zbus::Result<Vec<Server>> {
        let mounts = TrackerProxy::new(bus).await?.list_mounts2(true).await?;
        let mut servers: Vec<Server> = mounts.into_iter().filter_map(Server::from_facts).collect();
        servers.sort_by_key(|server| (server.name.to_lowercase(), server.folder.clone()));
        Ok(servers)
    }

    async fn apply(bus: &BusConnection, server: &Server) -> zbus::Result<()> {
        /// Lets files that are in use keep the connection.
        const NO_FORCE: u32 = 0;
        let mount = MountProxy::builder(bus)
            .destination(server.owner.as_str())
            .path(&server.path)
            .build()
            .await?;
        let own_name = bus.unique_name().map(ToString::to_string).unwrap_or_default();
        let nobody = ObjectPath::try_from("/")?;
        mount.unmount(&own_name, &nobody, NO_FORCE).await
    }
}

/// Follows the connected servers for a window.
pub struct ServerList {
    /// None when the thread for it could not start.
    link: Option<ServiceLink<Servers>>,
}

impl ServerList {
    pub fn start(waker: Waker) -> Self {
        let link = ServiceLink::start(move || waker.wake())
            .inspect_err(|error| tracing::error!(%error, "Servers are not shown"))
            .ok();
        Self { link }
    }

    /// Takes in changes and returns whether there were any.
    pub fn has_changed(&mut self) -> bool {
        self.link.as_mut().is_some_and(ServiceLink::has_changed)
    }

    pub fn all(&self) -> &[Server] {
        self.link.as_ref().map_or(&[], |link| link.state())
    }

    pub fn leave(&mut self, server: Server) {
        if let Some(link) = &mut self.link {
            link.request(server);
        }
    }

    /// Returns once why a server could not be left.
    pub fn take_problem(&mut self) -> Option<String> {
        let problem = self.link.as_mut()?.take_problem()?;
        Some(format!("The server cannot be disconnected: {problem}"))
    }
}

/// Returns the name of the folder where a connection starts, such as "Music on nas".
pub fn connection_name(folder: &Path) -> Option<String> {
    let runtime_folder = env::var_os("XDG_RUNTIME_DIR")?;
    name_below(&Path::new(&runtime_folder).join("gvfs"), folder)
}

/// Reads the name of a connection from its folder below the one that has them all.
fn name_below(connections: &Path, folder: &Path) -> Option<String> {
    if folder.parent()? != connections {
        return None;
    }
    let text = folder.file_name()?.to_str()?;
    let (_, facts) = text.split_once(':')?;
    let fact = |wanted: &str| {
        let mut facts = facts.split(',').filter_map(|fact| fact.split_once('='));
        let (_, value) = facts.find(|(name, _)| *name == wanted)?;
        let value = percent_encoding::percent_decode_str(value).decode_utf8_lossy();
        Some(value.into_owned())
    };
    let server = fact("host").or_else(|| fact("server"))?;
    let what = fact("share").or_else(|| fact("user"));
    Some(what.map_or_else(|| server.clone(), |what| format!("{what} on {server}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_named_after_its_server() {
        for (name, wanted) in [
            ("sftp:host=server", Some("server")),
            ("sftp:host=server,port=2222,user=me", Some("me on server")),
            ("smb-share:server=nas,share=my%20music,user=me", Some("my music on nas")),
            ("dav:host=h,ssl=true,prefix=%2Fdav", Some("h")),
            ("strange", None),
        ] {
            let connections = Path::new("/run/user/1000/gvfs");
            let folder = connections.join(name);
            assert_eq!(name_below(connections, &folder).as_deref(), wanted);
            assert_eq!(name_below(connections, &folder.join("below")), None);
        }
    }

    #[test]
    fn paths_end_at_the_empty_byte() {
        assert_eq!(path_from(b"/a/b\0"), Path::new("/a/b"));
        assert_eq!(path_from(b""), Path::new(""));
    }
}

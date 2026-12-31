//! Connects to one server and brings its questions to the user.

use std::{
    io,
    path::PathBuf,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

use futures::channel::oneshot;
use rtk::window::Waker;
use zbus::{Connection, ObjectPath};

use super::{Address, MountFacts, TrackerProxy, path_from};

const ASKER_PATH: &str = "/org/runome/Files/Asker";

/// What a server wants to know before it lets the user in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub text: String,
    /// What the user name probably is, or nothing if it is not asked for.
    pub user: Option<String>,
    pub domain: Option<String>,
    pub has_password: bool,
    pub can_save: bool,
    pub may_be_anonymous: bool,
}

impl Wanted {
    fn from_flags(text: String, user: String, domain: String, flags: u32) -> Self {
        const PASSWORD: u32 = 1;
        const USER: u32 = 1 << 1;
        const DOMAIN: u32 = 1 << 2;
        const SAVING: u32 = 1 << 3;
        const ANONYMOUS: u32 = 1 << 4;
        let has = |flag: u32| flags & flag != 0;
        Self {
            text,
            user: has(USER).then_some(user),
            domain: has(DOMAIN).then_some(domain),
            has_password: has(PASSWORD),
            can_save: has(SAVING),
            may_be_anonymous: has(ANONYMOUS),
        }
    }
}

/// How the user signs in.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub domain: String,
    pub password: String,
    pub is_anonymous: bool,
    pub is_saved: bool,
}

/// A question about the login, which is refused when it is dropped.
#[derive(Debug)]
pub struct LoginQuestion {
    pub wanted: Wanted,
    answer: oneshot::Sender<Login>,
}

impl LoginQuestion {
    pub fn accept(self, login: Login) {
        // A server that gave up already needs no answer.
        self.answer.send(login).unwrap_or_default();
    }
}

/// A question with some answers to choose from, which is refused when it is dropped.
#[derive(Debug)]
pub struct ChoiceQuestion {
    pub text: String,
    pub choices: Vec<String>,
    answer: oneshot::Sender<u32>,
}

impl ChoiceQuestion {
    pub fn accept(self, choice: u32) {
        // A server that gave up already needs no answer.
        self.answer.send(choice).unwrap_or_default();
    }
}

#[derive(Debug)]
pub enum ConnectEvent {
    Login(LoginQuestion),
    Choice(ChoiceQuestion),
    /// The files are in this folder.
    Done(PathBuf),
    /// The server is known now and can say what it shares.
    ListsShares,
    /// Nothing happens anymore, and there is a reason unless the user stopped it.
    Failed(Option<String>),
}

/// Reports to the window that waits for a server.
#[derive(Clone)]
struct Desk {
    events: Sender<ConnectEvent>,
    waker: Waker,
}

impl Desk {
    fn tell(&self, event: ConnectEvent) {
        // A window that closed drops the question, which refuses it.
        self.events.send(event).unwrap_or_default();
        self.waker.wake();
    }
}

struct Asker {
    desk: Desk,
}

/// Whether a question was answered, whether the user stopped, and then the user, domain and password with choices.
type LoginReply = (bool, bool, String, String, String, bool, u32);

fn login_reply(login: Option<Login>) -> LoginReply {
    const NEVER_SAVED: u32 = 0;
    const SAVED: u32 = 2;
    let is_stopped = login.is_none();
    let login = login.unwrap_or_default();
    let saving = if login.is_saved { SAVED } else { NEVER_SAVED };
    (
        true,
        is_stopped,
        login.password,
        login.user,
        login.domain,
        login.is_anonymous,
        saving,
    )
}

#[zbus::interface(name = "org.gtk.vfs.MountOperation")]
impl Asker {
    async fn ask_password(&self, text: String, user: String, domain: String, flags: u32) -> LoginReply {
        let (answer, answered) = oneshot::channel();
        let wanted = Wanted::from_flags(text, user, domain, flags);
        self.desk.tell(ConnectEvent::Login(LoginQuestion { wanted, answer }));
        login_reply(answered.await.ok())
    }

    async fn ask_question(&self, text: String, choices: Vec<String>) -> (bool, bool, u32) {
        let (answer, answered) = oneshot::channel();
        self.desk
            .tell(ConnectEvent::Choice(ChoiceQuestion { text, choices, answer }));
        let choice = answered.await.ok();
        (true, choice.is_none(), choice.unwrap_or_default())
    }
}

/// Returns the number that GLib gives an error, which is the end of its name on the bus.
fn error_code(name: &str) -> Option<u32> {
    let (_, code) = name.rsplit_once("Code")?;
    code.parse().ok()
}

/// Says why there is no connection, or nothing if the user knows already.
fn problem_of(error: &zbus::Error, address: &Address) -> Option<String> {
    const NOT_SUPPORTED: u32 = 15;
    const NOT_MOUNTABLE: u32 = 8;
    const HANDLED: u32 = 30;
    const NO_SERVICE: &str = "org.freedesktop.DBus.Error.ServiceUnknown";
    let zbus::Error::MethodError(name, text, _) = error else {
        return Some(error.to_string());
    };
    let is_missing = name.as_str() == NO_SERVICE;
    match error_code(name.as_str()) {
        Some(HANDLED) => None,
        Some(NOT_SUPPORTED | NOT_MOUNTABLE) => Some(missing_text(address)),
        _ if is_missing => Some(missing_text(address)),
        _ => Some(text.clone().unwrap_or_else(|| "The server gave no reason.".to_owned())),
    }
}

fn missing_text(address: &Address) -> String {
    let package = address.protocol.package();
    format!("This computer cannot open such addresses yet. Install “{package}” and log in again.")
}

/// Returns the folder of an address inside of its connection.
fn folder_in(facts: &MountFacts, address: &Address) -> Option<PathBuf> {
    let root = path_from(&facts.folder);
    if root.as_os_str().is_empty() {
        return None;
    }
    let (wanted, _) = address.spec();
    let start = path_from(&facts.start);
    let mut wanted = path_from(&wanted);
    // Servers say where the files of a user are when the address names no folder.
    if wanted.parent().is_none() && start.is_absolute() {
        wanted = start;
    }
    let below = wanted.strip_prefix(path_from(&facts.spec.0)).unwrap_or(&wanted);
    Some(root.join(below.strip_prefix("/").unwrap_or(below)))
}

async fn connect(address: &Address, desk: &Desk) -> zbus::Result<ConnectEvent> {
    const ALREADY_THERE: u32 = 17;
    let bus = Connection::session().await?;
    let tracker = TrackerProxy::new(&bus).await?;
    let spec = address.spec();
    let is_known = tracker.lookup_mount(&spec).await.is_ok();
    if !is_known {
        let asker = Asker { desk: desk.clone() };
        bus.object_server().at(ASKER_PATH, asker).await?;
        let own_name = bus.unique_name().map(ToString::to_string).unwrap_or_default();
        let place = ObjectPath::try_from(ASKER_PATH)?;
        match tracker.mount_location(&spec, &(&own_name, place)).await {
            // Another program was faster.
            Err(zbus::Error::MethodError(name, ..)) if error_code(name.as_str()) == Some(ALREADY_THERE) => {}
            result => result?,
        }
    }
    if address.lists_shares() {
        return Ok(ConnectEvent::ListsShares);
    }
    let facts = tracker.lookup_mount(&spec).await?;
    let failed = || ConnectEvent::Failed(Some("The files cannot be shown, because FUSE does not run.".to_owned()));
    Ok(folder_in(&facts, address).map_or_else(failed, ConnectEvent::Done))
}

/// Work on a connection, which nobody waits for anymore once this is dropped.
pub struct Connecting {
    pub address: Address,
    events: Receiver<ConnectEvent>,
}

impl Connecting {
    pub fn start(address: Address, waker: Waker) -> io::Result<Self> {
        let (events, received) = channel();
        let desk = Desk { events, waker };
        let wanted = address.clone();
        thread::Builder::new().name("server".to_owned()).spawn(move || {
            let result = zbus::block_on(connect(&wanted, &desk));
            desk.tell(result.unwrap_or_else(|error| {
                tracing::warn!(%error, server = wanted.host, "There is no connection");
                ConnectEvent::Failed(problem_of(&error, &wanted))
            }));
        })?;
        Ok(Self {
            address,
            events: received,
        })
    }

    pub fn take_event(&self) -> Option<ConnectEvent> {
        self.events.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use zbus::OwnedObjectPath;

    use super::*;

    fn facts(prefix: &str, start: &str) -> MountFacts {
        let ended = |text: &str| format!("{text}\0").into_bytes();
        MountFacts {
            owner: String::new(),
            path: OwnedObjectPath::try_from("/").expect("the path is valid"),
            name: String::new(),
            _stable_name: String::new(),
            _content_types: String::new(),
            _icon: String::new(),
            _symbol: String::new(),
            _encoding: String::new(),
            is_visible: true,
            folder: ended("/run/user/1/gvfs/x"),
            spec: (ended(prefix), HashMap::new()),
            start: if start.is_empty() { Vec::new() } else { ended(start) },
        }
    }

    #[test]
    fn the_folder_of_an_address_is_found_in_its_connection() {
        let folder = |address: &str, prefix: &str, start: &str| {
            let address = Address::parse(address).expect("the address is valid");
            let folder = folder_in(&facts(prefix, start), &address).expect("there is a folder");
            folder.display().to_string()
        };
        assert_eq!(folder("sftp://h/srv/a", "/", "/home/me"), "/run/user/1/gvfs/x/srv/a");
        assert_eq!(folder("sftp://h", "/", "/home/me"), "/run/user/1/gvfs/x/home/me");
        assert_eq!(folder("sftp://h/", "/", ""), "/run/user/1/gvfs/x/");
        assert_eq!(folder("dav://h/dav/x", "/dav", ""), "/run/user/1/gvfs/x/x");
        assert_eq!(folder("smb://h/Share/x", "/", ""), "/run/user/1/gvfs/x/x");
    }

    #[test]
    fn only_what_a_server_wants_is_asked() {
        let wanted = |flags| Wanted::from_flags(String::new(), "me".to_owned(), "W".to_owned(), flags);
        assert_eq!(
            wanted(1),
            Wanted {
                has_password: true,
                ..Wanted::default()
            }
        );
        let all = wanted(31);
        assert_eq!((all.user.as_deref(), all.domain.as_deref()), (Some("me"), Some("W")));
        assert!(all.has_password && all.can_save && all.may_be_anonymous);
    }

    #[test]
    fn a_refused_question_stops_the_connection() {
        let (is_handled, is_stopped, ..) = login_reply(None);
        assert!(is_handled && is_stopped);
        let login = Login {
            password: "x".to_owned(),
            is_saved: true,
            ..Login::default()
        };
        let (_, is_stopped, password, .., saving) = login_reply(Some(login));
        assert_eq!((is_stopped, password.as_str(), saving), (false, "x", 2));
    }

    #[test]
    fn error_names_end_with_their_number() {
        let name = "org.gtk.GDBus.UnmappedGError.Quark._g_2dio_2derror_2dquark.Code30";
        assert_eq!(error_code(name), Some(30));
        assert_eq!(error_code("org.freedesktop.DBus.Error.Failed"), None);
    }
}

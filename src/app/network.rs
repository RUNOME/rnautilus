//! The page with the servers in the network, and the way to them.

use rlibadwaita::widgets::{
    ButtonKind, FieldEvent, Page, RowContent, ScrollArea, Style, TextField, button, disabled_button, symbol_button,
};
use rtk::{
    Rect,
    window::{Id, Ui, Waker},
};

use super::{Files, questions::Asking};
use crate::{
    dialogs::{LoginDialog, Protocols, TrustDialog},
    places::{Device, Location},
    servers::{Address, ConnectEvent, Connecting, KnownServers, Nearby, NearbyServers, Server},
    view,
};

const BAR_HEIGHT: f32 = 46.0;
const PADDING: f32 = 6.0;
const FIELD: &str = "server-address";

/// Returns whether the keys belong to the address of a server.
pub(super) fn is_typing_address(ui: &Ui) -> bool {
    ui.has_focus(Id::new(FIELD))
}

pub(super) fn focus_address(ui: &mut Ui) {
    ui.focus(Id::new(FIELD));
}

/// What the network page knows and does.
pub(super) struct Network {
    waker: Waker,
    address: TextField,
    scroll: ScrollArea,
    /// How high the rows were when they were drawn last.
    height: f32,
    known: KnownServers,
    nearby: NearbyServers,
    connecting: Option<Connecting>,
    /// How often the server asked for a login.
    login_count: usize,
}

/// What the user did on the page.
enum NetworkEvent {
    Open(Server),
    Leave(Server),
    Connect(Address),
    Forget(Address),
}

impl Network {
    pub fn new(waker: Waker) -> Self {
        Self {
            address: TextField::default(),
            scroll: ScrollArea::default(),
            height: 0.0,
            known: KnownServers::load(),
            nearby: NearbyServers::new(waker.clone()),
            connecting: None,
            login_count: 0,
            waker,
        }
    }

    pub fn look_again(&mut self) {
        self.nearby.look_again();
    }

    /// Says what the page waits for.
    pub fn status(&self) -> Option<String> {
        self.connecting
            .as_ref()
            .map(|connecting| format!("Connecting to “{}”…", connecting.address.host))
    }

    fn rows(&mut self, page: &mut Page, servers: &[Server], wanted: &str) -> Option<NetworkEvent> {
        let is_wanted = |name: &str| name.to_lowercase().contains(wanted);
        let mut event = None;
        let connected: Vec<&Server> = servers.iter().filter(|server| is_wanted(&server.name)).collect();
        if !connected.is_empty() {
            page.group("Connected", connected.len());
        }
        for server in connected {
            let name = format!("server {}", server.folder.display());
            let content = RowContent {
                symbol: Some("folder-remote-symbolic"),
                title: &server.name,
                ..RowContent::default()
            };
            let label = format!("Disconnect {}", server.name);
            let leave = Some(("media-eject-symbolic", label.as_str()));
            match page.button_with_end(&name, content, &[], leave) {
                (_, true) => event = Some(NetworkEvent::Leave(server.clone())),
                (true, _) => event = Some(NetworkEvent::Open(server.clone())),
                _ => {}
            }
        }
        if let Some((server, shares)) = &self.nearby.shares {
            let title = format!("Shared by “{}”", server.host);
            event = nearby_rows(page, &title, shares.iter().filter(|share| is_wanted(&share.name))).or(event);
        }
        let around = self.nearby.servers.iter().filter(|server| is_wanted(&server.name));
        event = nearby_rows(page, "In This Network", around).or(event);
        let known = self.known.all().iter().map(|address| (address, address.to_string()));
        let known: Vec<(&Address, String)> = known.filter(|(_, text)| is_wanted(text)).collect();
        if !known.is_empty() {
            page.group("Previous", known.len());
        }
        for (address, text) in known {
            let content = RowContent {
                symbol: Some("document-open-recent-symbolic"),
                title: &text,
                ..RowContent::default()
            };
            let label = format!("Forget {text}");
            let forget = Some(("window-close-symbolic", label.as_str()));
            match page.button_with_end(&text, content, &[], forget) {
                (_, true) => event = Some(NetworkEvent::Forget(address.clone())),
                (true, _) => event = Some(NetworkEvent::Connect(address.clone())),
                _ => {}
            }
        }
        event
    }

    fn is_empty(&self, servers: &[Server]) -> bool {
        let has_shares = self
            .nearby
            .shares
            .as_ref()
            .is_some_and(|(_, shares)| !shares.is_empty());
        servers.is_empty() && self.nearby.servers.is_empty() && self.known.all().is_empty() && !has_shares
    }
}

/// Draws rows for servers or folders that can be connected to.
fn nearby_rows<'a>(page: &mut Page, title: &str, rows: impl Iterator<Item = &'a Nearby>) -> Option<NetworkEvent> {
    let rows: Vec<&Nearby> = rows.collect();
    if rows.is_empty() {
        return None;
    }
    page.group(title, rows.len());
    let mut event = None;
    for nearby in rows {
        let text = nearby.address.to_string();
        let content = RowContent {
            symbol: Some("network-server-symbolic"),
            title: &nearby.name,
            subtitle: &text,
            ..RowContent::default()
        };
        if page.button_with_more(&text, content, &[], false).0 {
            event = Some(NetworkEvent::Connect(nearby.address.clone()));
        }
    }
    event
}

impl Files {
    /// Draws the servers with a field for an address below them.
    pub(super) fn show_network(&mut self, ui: &mut Ui, style: &Style, area: Rect) {
        self.network.nearby.look_once();
        self.network.nearby.update();
        let (above, bar) = area.split_top(area.height - BAR_HEIGHT);
        self.address_bar(ui, style, bar);
        let wanted = self.tabs[self.selected].search.as_ref();
        let wanted = wanted.map(|query| query.text.to_lowercase()).unwrap_or_default();
        let network = &mut self.network;
        if network.is_empty(self.servers.all()) {
            if network.nearby.is_looking() {
                let text = "Looking for servers in this network…";
                view::message(ui, style, above, "network-server-symbolic", text, "");
            } else {
                view::show_nothing(ui, style, above, &Location::Network, false);
            }
            return;
        }
        let mut scroll = std::mem::take(&mut network.scroll);
        let shown_height = network.height;
        let servers = self.servers.all();
        let (event, height) = scroll.show(ui, style, above, shown_height, |ui, content| {
            let mut page = Page::new(ui, style, content);
            let event = network.rows(&mut page, servers, &wanted);
            (event, page.height())
        });
        network.scroll = scroll;
        // The height is known only after drawing, so a change needs another look.
        if height != shown_height {
            network.height = height;
            ui.refresh();
        }
        match event {
            Some(NetworkEvent::Open(server)) => self.tab().go_to(Location::Folder(server.folder)),
            Some(NetworkEvent::Leave(server)) => self.eject(Device::Server(server)),
            Some(NetworkEvent::Connect(address)) => self.connect(address),
            Some(NetworkEvent::Forget(address)) => self.network.known.forget(&address),
            None => return,
        }
        ui.refresh();
    }

    fn address_bar(&mut self, ui: &mut Ui, style: &Style, bar: Rect) {
        const FIELD_WIDTH: f32 = 325.0;
        const BUTTON_WIDTH: f32 = 96.0;
        let bar = bar.inset(PADDING);
        let taken = BUTTON_WIDTH + bar.height + PADDING * 2.0;
        let (place, rest) = bar.split_left(FIELD_WIDTH.min(bar.width - taken));
        let event = self
            .network
            .address
            .show(ui, style, Id::new(FIELD), place, "Server address");
        let connect = Rect::new(rest.x + PADDING, rest.y, BUTTON_WIDTH, rest.height);
        let info = Rect::new(connect.right() + PADDING, rest.y, rest.height, rest.height);
        let is_connecting = self.network.connecting.is_some();
        let id = Id::new("connect");
        if is_connecting {
            if button(ui, style, id, connect, "Stop", ButtonKind::Normal).is_clicked {
                self.network.connecting = None;
                ui.refresh();
            }
        } else if self.network.address.text().trim().is_empty() {
            disabled_button(ui, style, id, connect, "Connect", ButtonKind::Normal);
        } else {
            let is_used = button(ui, style, id, connect, "Connect", ButtonKind::Normal).is_clicked;
            if is_used || event == Some(FieldEvent::Submitted) {
                let text = self.network.address.text().to_owned();
                self.connect_to_typed(&text);
                ui.refresh();
            }
        }
        ui.name_next("Available Protocols");
        if symbol_button(ui, style, Id::new("protocols"), info, "help-about-symbolic", false).is_clicked {
            self.open_dialog(Protocols::default());
            ui.refresh();
        }
    }

    pub(super) fn connect_to_typed(&mut self, text: &str) {
        match Address::parse(text) {
            Ok(address) => self.connect(address),
            Err(problem) => self.asking = Some(Asking::Problem(problem.to_owned())),
        }
    }

    pub(super) fn connect(&mut self, address: Address) {
        self.network.login_count = 0;
        match Connecting::start(address, self.network.waker.clone()) {
            Ok(connecting) => self.network.connecting = Some(connecting),
            Err(error) => self.report(Err(format!("The connection cannot start: {error}"))),
        }
    }

    /// Takes in what the servers say.
    pub(super) fn follow_servers(&mut self) {
        if self.servers.has_changed() {
            self.list_places();
        }
        if let Some(problem) = self.servers.take_problem() {
            self.report(Err(problem));
        }
        // A question waits until the user is done with the last one.
        if self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        let Some(event) = self.network.connecting.as_ref().and_then(Connecting::take_event) else {
            return;
        };
        match event {
            ConnectEvent::Login(question) => {
                self.network.login_count += 1;
                self.open_dialog(LoginDialog::new(question, self.network.login_count > 1));
                return;
            }
            ConnectEvent::Choice(question) => {
                self.open_dialog(TrustDialog::new(question));
                return;
            }
            ConnectEvent::Done(folder) => {
                self.remember_server();
                self.tab().go_to(Location::Folder(folder));
            }
            ConnectEvent::ListsShares => {
                if let Some(server) = self.remember_server() {
                    self.network.nearby.list_shares(server);
                }
                self.tab().go_to(Location::Network);
            }
            ConnectEvent::Failed(problem) => self.report(problem.map_or(Ok(()), Err)),
        }
        self.network.connecting = None;
    }

    /// Puts the server that was just reached first in the list of earlier ones.
    fn remember_server(&mut self) -> Option<Address> {
        let address = self.network.connecting.as_ref()?.address.clone();
        self.network.known.add(address.clone());
        self.network.address.set_text("");
        Some(address)
    }
}

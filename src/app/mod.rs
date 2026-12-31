//! The window with its tabs and running work.

mod actions;
mod menus;
mod network;
mod questions;

use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    thread,
};

use rlibadwaita::widgets::{
    FieldEvent, HeaderBar, Menu, ScrollArea, Style, StyleWatch, TabAction, TextField, Thumbnails, Toast, ToastEvent,
    symbol_button, tab_bar,
};
use rtk::{
    Color, Rect, recent,
    window::{App as Window, CopiedFiles, Event, Id, Keysym, Modifiers, Ui, Waker},
};
use runome_settings_daemon::settings::{Settings, settings_file};

use self::{
    actions::{Action, SHORTCUTS},
    menus::{MenuKind, Offer},
    network::Network,
    questions::Asking,
};
use crate::{
    archive::Password,
    choices::Choices,
    chooser::ask_for_folder,
    chrome::{self, PlaceEvent},
    dialogs::{ArchiveView, FileDialog, PasswordDialog},
    drives::DriveList,
    entry::{Entry, Order, TimeStyle, items_text, size_text},
    files,
    folder_looks::{FolderLook, FolderLooks},
    job::{Conflict, Finished, Job, Task, Transfer},
    loader::FolderWatch,
    places::{Device, Location, Place, places},
    query::Query,
    servers::ServerList,
    starred,
    tab::Tab,
    templates::Template,
    trash,
    view::{self, ViewEvent, ViewKind},
};

pub use actions::address;

const MAX_UNDO_STEPS: usize = 50;
const PATH_FIELD: &str = "typed-path";
/// More problems than this do not fit into one message.
const MAX_SHOWN_PROBLEMS: usize = 4;

/// Which way finished work can be taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    New,
    Undo,
    Redo,
}

struct Running {
    job: Job,
    direction: Direction,
}

/// What waits until the user picked a folder for it.
enum Elsewhere {
    Unpack(Vec<PathBuf>, Option<Password>),
    Transfer(CopiedFiles),
}

impl Elsewhere {
    /// Returns the title of the window that asks for the folder and what its button says.
    fn labels(&self) -> (&'static str, &'static str) {
        match self {
            Self::Unpack(..) => ("Select Extract Destination", "Select"),
            Self::Transfer(copied) if copied.is_cut => ("Select Move Destination", "Select"),
            Self::Transfer(_) => ("Select Copy Destination", "Select"),
        }
    }
}

pub struct Files {
    waker: Waker,
    style: StyleWatch,
    tabs: Vec<Tab>,
    selected: usize,
    places: Vec<Place>,
    drives: DriveList,
    servers: ServerList,
    network: Network,
    places_scroll: ScrollArea,
    /// Whether the places lie over the files of a narrow window.
    shows_places: bool,
    watch: FolderWatch,
    thumbnails: Thumbnails,
    choices: Choices,
    looks: FolderLooks,
    is_clock_24h: bool,
    /// The files with a star.
    starred: Vec<PathBuf>,
    menu: Menu<MenuKind>,
    /// What the open menu of files needs to know.
    offer: Offer,
    /// The kinds of new documents.
    templates: Vec<Template>,
    /// The place on the side whose menu is open.
    menu_place: Option<usize>,
    /// Where the button of the main menu is.
    main_button: Rect,
    /// Where the file is that the keyboard is at.
    cursor_place: Option<Rect>,
    search: TextField,
    /// The path that is typed in place of the path bar.
    typed_path: Option<TextField>,
    /// Where the closed tabs were, the last one at the end.
    closed: Vec<Location>,
    dialog: Option<Box<dyn FileDialog>>,
    /// Passwords to ask for once no other dialog is open.
    locked: Vec<PasswordDialog>,
    elsewhere: Option<(Elsewhere, Receiver<io::Result<Option<PathBuf>>>)>,
    asking: Option<Asking>,
    toast: Option<Toast>,
    running: Vec<Running>,
    undo: Vec<Task>,
    redo: Vec<Task>,
    /// Whether the files that arrive next become links.
    pastes_links: bool,
    is_closing: bool,
}

/// Returns the folder to watch for changes of a list.
fn list_folder(list: Option<PathBuf>) -> Option<PathBuf> {
    list?.parent().map(Path::to_owned)
}

/// Returns whether the clock of the desktop goes to 24 hours.
fn is_clock_24h() -> bool {
    let settings = settings_file().and_then(|file| Settings::load(&file));
    settings.map_or_else(
        |error| {
            tracing::debug!(%error, "The clock of the desktop is not known");
            false
        },
        |settings| settings.is_clock_24h,
    )
}

/// Says what is selected.
fn selection_text(selection: &[&Entry]) -> String {
    let folders: Vec<&&Entry> = selection.iter().filter(|entry| entry.is_folder()).collect();
    let count = selection.len() - folders.len();
    let bytes = selection
        .iter()
        .filter(|entry| !entry.is_folder())
        .map(|entry| entry.size_bytes)
        .sum();
    let size = size_text(bytes);
    let inside: Option<usize> = folders.iter().map(|folder| folder.item_count).sum();
    let folder_text = match &folders[..] {
        [] => String::new(),
        [only] => {
            let inside = inside.map(|count| format!(" (containing {})", items_text(count)));
            format!("“{}” selected{}", only.name, inside.unwrap_or_default())
        }
        several => {
            let inside = inside.map(|count| format!(" (containing a total of {})", items_text(count)));
            format!("{} folders selected{}", several.len(), inside.unwrap_or_default())
        }
    };
    match (selection, folders.is_empty(), count) {
        (_, _, 0) => folder_text,
        ([only], ..) => format!("“{}” selected ({size})", only.name),
        (_, true, _) => format!("{} selected ({size})", items_text(count)),
        (_, false, 1) => format!("{folder_text}, 1 other item selected ({size})"),
        (_, false, _) => format!("{folder_text}, {count} other items selected ({size})"),
    }
}

impl Files {
    /// Starts with some places and maybe with a look into an archive.
    pub fn new(waker: Waker, locations: Vec<Location>, archive: Option<PathBuf>) -> io::Result<Self> {
        let choices = Choices::load();
        let tabs = locations
            .into_iter()
            .map(|location| Tab::new(location, choices.effort(), waker.clone()))
            .collect();
        let mut files = Self {
            style: StyleWatch::start(waker.clone()),
            tabs,
            selected: 0,
            places: places(&[], &[]),
            drives: DriveList::start(waker.clone()),
            servers: ServerList::start(waker.clone()),
            network: Network::new(waker.clone()),
            places_scroll: ScrollArea::default(),
            shows_places: false,
            watch: FolderWatch::start(waker.clone())?,
            thumbnails: Thumbnails::start(waker.clone())?,
            waker,
            choices,
            looks: FolderLooks::load(),
            is_clock_24h: is_clock_24h(),
            starred: starred::starred().unwrap_or_else(|error| {
                tracing::warn!(%error, "The files with a star are not known");
                Vec::new()
            }),
            menu: Menu::default(),
            offer: Offer::default(),
            templates: Vec::new(),
            menu_place: None,
            main_button: Rect::default(),
            cursor_place: None,
            search: TextField::default(),
            typed_path: None,
            closed: Vec::new(),
            dialog: None,
            locked: Vec::new(),
            elsewhere: None,
            asking: None,
            toast: None,
            running: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            pastes_links: false,
            is_closing: false,
        };
        if let Some(archive) = archive {
            files.look_into(archive, None);
        }
        Ok(files)
    }

    /// Selects some files in each tab, starting with the first one.
    pub fn select_in_tabs<'a>(&mut self, files: impl Iterator<Item = &'a [PathBuf]>) {
        for (tab, files) in self.tabs.iter_mut().zip(files) {
            tab.select_new(files);
        }
    }

    /// Starts with a search below the open folder.
    pub fn search_for(&mut self, text: String) {
        let end = text.len();
        self.search.set_text(text.clone());
        self.search.select(end, end);
        self.tabs[self.selected].set_search(Some(Query {
            text,
            ..Query::default()
        }));
    }

    fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.selected]
    }

    fn times(&self) -> TimeStyle {
        TimeStyle {
            is_clock_24h: self.is_clock_24h,
            is_exact: self.choices.has_exact_times,
        }
    }

    /// Changes what the user chose for all windows.
    fn change_choices(&mut self, change: impl FnOnce(&mut Choices)) {
        let before = self.choices.clone();
        change(&mut self.choices);
        if self.choices == before {
            return;
        }
        self.choices.save();
        for tab in &mut self.tabs {
            tab.arrange(self.choices.arrangement(&self.looks.of(&tab.location)));
            if before.effort() != self.choices.effort() {
                tab.effort = self.choices.effort();
                tab.reload();
            }
        }
    }

    /// Returns how the files of the open tab are sorted.
    fn order(&self) -> Order {
        let look = self.looks.of(&self.tabs[self.selected].location);
        self.choices.arrangement(&look).order
    }

    /// Sorts the files of the open folder, which remembers that.
    fn sort(&mut self, order: Order) {
        self.change_look(|look| look.order = Some(order));
    }

    /// Changes how the open folder looks, in every tab that shows it.
    fn change_look(&mut self, change: impl FnOnce(&mut FolderLook)) {
        let location = self.tabs[self.selected].location.clone();
        self.looks.change(&location, change);
        for tab in &mut self.tabs {
            tab.arrange(self.choices.arrangement(&self.looks.of(&tab.location)));
        }
    }

    fn list_places(&mut self) {
        self.places = places(self.drives.all(), self.servers.all());
    }

    /// Gives the keyboard to what the tab shows.
    fn focus_page(&self, ui: &mut Ui) {
        if self.tabs[self.selected].location == Location::Network {
            network::focus_address(ui);
        } else {
            ui.focus(Id::new("files"));
        }
    }

    fn report(&mut self, result: Result<(), String>) {
        if let Err(problem) = result {
            self.asking = Some(Asking::Problem(problem));
        }
    }

    fn start(&mut self, task: Task, direction: Direction) {
        match Job::start(task, self.waker.clone()) {
            Ok(job) => self.running.push(Running { job, direction }),
            Err(error) => self.report(Err(format!("The work cannot start: {error}"))),
        }
    }

    /// Takes the results of finished work.
    fn follow_jobs(&mut self) {
        let mut index = 0;
        while index < self.running.len() {
            let Some(finished) = self.running[index].job.take_result() else {
                index += 1;
                continue;
            };
            let direction = self.running.remove(index).direction;
            self.finish(finished, direction);
        }
    }

    fn finish(&mut self, finished: Finished, direction: Direction) {
        for (archive, to, was_wrong) in finished.locked {
            self.locked.push(PasswordDialog::new(archive, Some(to), was_wrong));
        }
        if let Some(task) = finished.undo {
            match direction {
                Direction::New => {
                    self.redo.clear();
                    self.undo.push(task);
                    self.toast = finished.notice.map(|notice| Toast::new(notice, Some("Undo")));
                }
                Direction::Undo => self.redo.push(task),
                Direction::Redo => self.undo.push(task),
            }
            if self.undo.len() > MAX_UNDO_STEPS {
                self.undo.remove(0);
            }
        }
        if !finished.problems.is_empty() {
            let more = finished.problems.len().saturating_sub(MAX_SHOWN_PROBLEMS);
            let mut text = finished.problems[..finished.problems.len() - more].join("\n");
            if more > 0 {
                text += &format!("\nThe same goes for {more} more.");
            }
            self.report(Err(text));
        } else if !finished.without_trash.is_empty() {
            self.asking = Some(Asking::NoTrash(finished.without_trash));
        }
        let tab = self.tab();
        let shown = tab.shown_folders();
        let is_here = |path: &PathBuf| shown.iter().any(|folder| path.parent() == Some(folder));
        if finished.created.iter().any(is_here) {
            tab.select_new(&finished.created);
        }
        tab.reload();
    }

    /// Puts copied files into the open folder, or links to them.
    fn paste(&mut self, copied: CopiedFiles) {
        let Some(to) = self.tab().location.folder().map(Path::to_owned) else {
            return;
        };
        if std::mem::take(&mut self.pastes_links) {
            let files = copied.files;
            self.start(Task::Link { files, to }, Direction::New);
        } else {
            self.transfer_to(to, copied);
        }
    }

    /// Puts dropped files in a folder or in the trash.
    fn take_dropped(&mut self, to: Location, mut dropped: CopiedFiles) {
        let folder = match to {
            Location::Trash => {
                self.start(Task::Trash(dropped.files), Direction::New);
                return;
            }
            Location::Folder(folder) => folder,
            Location::Recent | Location::Starred | Location::Network => return,
        };
        // A folder that was let go over itself stays where it is.
        dropped.files.retain(|file| *file != folder);
        // Files on another disk are copied, so that the disk keeps them.
        dropped.is_cut &= files::are_on_disk_of(&dropped.files, &folder);
        if !dropped.files.is_empty() {
            self.transfer_to(folder, dropped);
        }
    }

    fn transfer_to(&mut self, to: PathBuf, copied: CopiedFiles) {
        let transfer = Transfer {
            files: copied.files,
            to,
            is_move: copied.is_cut,
        };
        match transfer.conflicts() {
            0 => self.start(Task::Transfer(transfer, Conflict::KeepBoth), Direction::New),
            count => {
                let has_trash = trash::is_available(&transfer.to);
                self.asking = Some(Asking::Conflict(transfer, count, has_trash));
            }
        }
    }

    /// Shows what is in an archive.
    fn look_into(&mut self, archive: PathBuf, password: Option<Password>) {
        match ArchiveView::open(archive, password, self.waker.clone()) {
            Ok(view) => self.open_dialog(view),
            Err(error) => self.report(Err(format!("The archive cannot be read: {error}"))),
        }
    }

    fn unpack(&mut self, archives: Vec<PathBuf>, to: PathBuf, password: Option<Password>) {
        self.start(Task::Unpack { archives, to, password }, Direction::New);
    }

    /// Asks for a folder in a window of its own.
    fn ask_where(&mut self, wanted: Elsewhere) {
        let start = self.tab().location.folder().map(Path::to_owned).unwrap_or_default();
        let (title, accept) = wanted.labels();
        let (sender, folder) = channel();
        let waker = self.waker.clone();
        let parent = waker.window_name().unwrap_or_default();
        let asking = thread::Builder::new().name("folder".to_owned()).spawn(move || {
            let answer = ask_for_folder(&parent, title, accept, &start);
            // Another question may have taken the place of this one.
            if sender.send(answer).is_ok() {
                waker.wake();
            }
        });
        match asking {
            Ok(_) => self.elsewhere = Some((wanted, folder)),
            Err(error) => self.report(Err(format!("The folder window cannot open: {error}"))),
        }
    }

    fn follow_elsewhere(&mut self) {
        let answer = self.elsewhere.as_ref();
        let Some(answer) = answer.and_then(|(_, folder)| folder.try_recv().ok()) else {
            return;
        };
        let waiting = self.elsewhere.take().map(|(wanted, _)| wanted);
        match (answer, waiting) {
            (Ok(Some(to)), Some(Elsewhere::Unpack(archives, password))) => self.unpack(archives, to, password),
            (Ok(Some(to)), Some(Elsewhere::Transfer(copied))) => self.transfer_to(to, copied),
            (Err(error), _) => self.report(Err(format!("The folder window failed: {error}"))),
            (Ok(_), _) => {}
        }
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.len() == 1 {
            self.try_close();
            self.waker.wake();
            return;
        }
        self.closed.push(self.tabs.remove(index).location);
        if self.selected > index || self.selected == self.tabs.len() {
            self.selected -= 1;
        }
    }

    fn try_close(&mut self) {
        if self.running.is_empty() {
            self.is_closing = true;
        } else {
            // An open menu would take the first click on the question.
            self.menu.close();
            self.asking = Some(Asking::Close);
        }
    }

    fn toggle_search(&mut self, ui: &mut Ui) {
        chrome::toggle_search(ui, &mut self.tabs[self.selected], &mut self.search);
    }

    /// Lets the user type a path, starting with the one of the open folder.
    fn type_path(&mut self, ui: &mut Ui) {
        let tab = &mut self.tabs[self.selected];
        let folder = tab.location.folder().map(|folder| folder.display().to_string());
        let text = folder.map_or_else(|| "/".to_owned(), |folder| format!("{}/", folder.trim_end_matches('/')));
        self.go_on_typing_path(ui, text);
    }

    fn go_on_typing_path(&mut self, ui: &mut Ui, text: String) {
        self.tabs[self.selected].set_search(None);
        let mut field = TextField::default();
        let end = text.len();
        field.set_text(text);
        field.select(end, end);
        self.typed_path = Some(field);
        ui.focus(Id::new(PATH_FIELD));
    }

    /// Draws the typed path and returns whether it is still open.
    fn show_typed_path(&mut self, ui: &mut Ui, style: &Style, place: Rect) -> bool {
        let id = Id::new(PATH_FIELD);
        let Some(field) = &mut self.typed_path else {
            return false;
        };
        let event = field.show(ui, style, id, place, "Path of a folder");
        let is_done = matches!(event, Some(FieldEvent::Submitted | FieldEvent::Dismissed)) || !ui.has_focus(id);
        if is_done {
            let text = field.text().to_owned();
            self.typed_path = None;
            if event == Some(FieldEvent::Submitted) {
                self.go_to_typed(&text);
            }
            ui.focus(Id::new("files"));
            ui.refresh();
        }
        true
    }

    fn header(&mut self, ui: &mut Ui, style: &Style, area: Rect, has_sidebar: bool) -> Rect {
        let (mut header, rest) = HeaderBar::new(ui, style, area, true);
        if !has_sidebar {
            let is_used = header.start_button(ui, style, "places", "sidebar-show-symbolic");
            if is_used.is_clicked {
                self.shows_places = !self.shows_places;
            }
        }
        chrome::step_buttons(ui, style, &mut header, &mut self.tabs[self.selected]);
        let other_view = match self.choices.view {
            ViewKind::Icons => "view-list-symbolic",
            ViewKind::List => "view-grid-symbolic",
        };
        let place = header.place_end(chrome::VIEW_BUTTON_WIDTH);
        let used = chrome::view_button(ui, style, place, other_view);
        if used.shows_menu {
            self.menu.open_below(MenuKind::View, used.menu_place);
        } else if used.changes_view {
            self.act(Action::ToggleView, ui);
        }
        let is_searching = self.tabs[self.selected].search.is_some();
        let place = header.place_end(HeaderBar::BUTTON_SIZE);
        if chrome::search_button(ui, style, place, is_searching) {
            self.act(Action::Search, ui);
        }
        let place = header.free_area();
        if !self.show_typed_path(ui, style, place) {
            let event = chrome::path_or_search(ui, style, place, &mut self.tabs[self.selected], &mut self.search);
            match event {
                Some(chrome::PathEvent::Menu(button)) => {
                    self.tab().clear_selection();
                    self.open_menu_below(MenuKind::Folder, button);
                }
                Some(chrome::PathEvent::Filters(button)) => self.open_menu_below(MenuKind::Filters, button),
                Some(chrome::PathEvent::Type) => self.type_path(ui),
                None => {}
            }
        }
        header.move_window(ui);
        rest
    }

    fn follow_keys(&mut self, ui: &mut Ui) {
        // The fields for text need the keys for themselves.
        let is_typing = chrome::is_typing_search(ui, self.tab()) || network::is_typing_address(ui);
        if is_typing || self.typed_path.is_some() {
            return;
        }
        if let Some(place) = ui.tab_shortcut().filter(|place| *place < self.tabs.len()) {
            self.selected = place;
        }
        for &(modifiers, key, action) in SHORTCUTS {
            while ui.shortcut(modifiers, key) {
                self.act(action, ui);
            }
        }
        if ui.shortcut(Modifiers::NONE, Keysym::Escape) {
            self.tab().set_search(None);
            self.tab().clear_selection();
        }
        if let Some(letters) = ui.take_typed_text() {
            if letters.starts_with(['/', '~']) {
                self.go_on_typing_path(ui, letters);
            } else {
                chrome::search_typed(ui, &mut self.tabs[self.selected], &mut self.search, &letters);
            }
        }
    }

    fn follow_pasted_files(&mut self, ui: &mut Ui) {
        while let Some(copied) = ui.take(|event| match event {
            Event::PastedFiles(copied) => Some(copied.clone()),
            _ => None,
        }) {
            self.paste(copied);
        }
    }

    fn content(&mut self, ui: &mut Ui, style: &Style) {
        self.follow_keys(ui);
        self.follow_pasted_files(ui);
        if self.is_closing {
            return;
        }
        let mut area = ui.area;
        let has_sidebar = area.width >= chrome::MIN_SIDEBAR_WINDOW;
        if has_sidebar {
            self.shows_places = false;
            let (side, rest) = area.split_left(chrome::sidebar_width(area.width));
            area = rest;
            self.sidebar(ui, style, side);
        }
        let is_covered = self.shows_places;
        ui.covered(is_covered, |ui| self.files(ui, style, area, has_sidebar));
        if is_covered {
            self.floating_sidebar(ui, style);
        }
    }

    /// Draws everything beside the places.
    fn files(&mut self, ui: &mut Ui, style: &Style, area: Rect, has_sidebar: bool) {
        let mut rest = self.header(ui, style, area, has_sidebar);
        if self.tabs.len() > 1 {
            let titles: Vec<String> = self.tabs.iter().map(|tab| tab.location.name()).collect();
            let (below, action) = tab_bar(ui, style, rest, &titles, self.selected);
            rest = below;
            match action {
                Some(TabAction::Select(index)) => self.selected = index,
                Some(TabAction::Close(index)) => self.close_tab(index),
                None => {}
            }
        }
        rest = chrome::job_bars(ui, style, rest, self.running.iter().map(|running| &running.job));
        let shield = self.toast.as_ref().and_then(|toast| toast.place);
        let is_network = self.tabs[self.selected].location == Location::Network;
        let event = ui.below(shield, |ui| {
            if is_network {
                self.show_network(ui, style, rest);
                return None;
            }
            self.view(ui, style, rest)
        });
        let selection = self.tabs[self.selected].selection();
        if self.drives.is_busy() {
            chrome::status(ui, style, rest, "Waiting for the disk…");
        } else if let Some(status) = self.network.status() {
            chrome::status(ui, style, rest, &status);
        } else if !selection.is_empty() {
            chrome::status(ui, style, rest, &selection_text(&selection));
        }
        self.show_toast(ui, style, rest);
        match event {
            Some(ViewEvent::Open) => self.act(Action::Open, ui),
            Some(ViewEvent::Sort(by)) => {
                let mut order = self.order();
                order.choose(by);
                self.sort(order);
            }
            Some(ViewEvent::FileMenu(at)) => self.open_menu(MenuKind::File, at),
            Some(ViewEvent::FolderMenu(at)) => self.open_menu(MenuKind::Folder, at),
            Some(ViewEvent::Dropped(to, files)) => self.take_dropped(to, files),
            Some(ViewEvent::Rested(folder)) => self.tab().go_to(folder),
            Some(ViewEvent::Star(path)) => {
                let has_star = self.starred.contains(&path);
                self.star(&[path], !has_star);
            }
            Some(ViewEvent::Toggle(folder)) => self.tab().toggle_folder(folder),
            None => return,
        }
        ui.refresh();
    }

    fn view(&mut self, ui: &mut Ui, style: &Style, area: Rect) -> Option<ViewEvent> {
        let times = self.times();
        let order = self.order();
        let tab = &mut self.tabs[self.selected];
        let own_look = self.looks.of(&tab.location);
        let look = view::Look {
            kind: self.choices.view,
            icon_px: self.choices.icon_px(self.choices.view),
            order,
            starred: &self.starred,
            captions: &self.choices.captions,
            columns: self.choices.columns_for(&own_look),
            times,
            opens_with_one_click: self.choices.opens_with_one_click,
            has_thumbnails: self.choices.thumbnails.covers(tab.is_far),
        };
        let shown = view::show(ui, style, area, tab, &look, &mut self.thumbnails);
        self.cursor_place = shown.cursor_place;
        shown.event
    }

    fn show_toast(&mut self, ui: &mut Ui, style: &Style, area: Rect) {
        let event = self.toast.as_mut().and_then(|toast| toast.show(ui, style, area));
        let Some(event) = event else {
            return;
        };
        self.toast = None;
        if event == ToastEvent::Used {
            self.act(Action::Undo, ui);
        }
        ui.refresh();
    }

    /// Draws the places over the files of a narrow window.
    fn floating_sidebar(&mut self, ui: &mut Ui, style: &Style) {
        let area = ui.area;
        Style::shade(ui);
        let (side, _) = area.split_left(chrome::sidebar_width(area.width));
        let before = self.tab().location.clone();
        self.sidebar(ui, style, side);
        let is_left = ui.shortcut(Modifiers::NONE, Keysym::Escape) || ui.take_press();
        if is_left || self.tab().location != before || self.menu.is_open() {
            self.shows_places = false;
            ui.refresh();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, style: &Style, area: Rect) {
        ui.canvas.fill(area, style.palette.sidebar);
        let (mut header, list) = HeaderBar::new(ui, style, area, false);
        let search = header.start_button(ui, style, "search-everywhere", "system-search-symbolic");
        if search.is_clicked {
            self.act(Action::SearchEverywhere, ui);
        }
        self.main_button = header.place_end(HeaderBar::BUTTON_SIZE);
        let id = Id::new("menu");
        if symbol_button(ui, style, id, self.main_button, "open-menu-symbolic", false).is_clicked {
            self.act(Action::ShowMenu, ui);
        }
        let current = &self.tabs[self.selected].location;
        let event = chrome::sidebar(ui, style, list, &mut self.places_scroll, &self.places, current);
        header.finish(ui, style, "Files", None);
        match event {
            Some(PlaceEvent::Go(location)) => self.tab().go_to(location),
            Some(PlaceEvent::OpenDrive(drive)) => self.drives.open(drive),
            Some(PlaceEvent::Connect(address)) => self.connect(address),
            Some(PlaceEvent::Eject(device)) => self.eject(device),
            Some(PlaceEvent::Dropped(to, files)) => self.take_dropped(to, files),
            Some(PlaceEvent::Menu(index, at)) => {
                self.menu_place = Some(index);
                self.open_menu(MenuKind::Place, at);
            }
            None => return,
        }
        ui.refresh();
    }

    fn eject(&mut self, device: Device) {
        self.leave_device(&device);
        match device {
            Device::Drive(drive) => self.drives.eject(drive),
            Device::Server(server) => self.servers.leave(server),
        }
    }

    /// Shows other folders in the tabs on a disk or server, which cannot go while somebody looks at it.
    fn leave_device(&mut self, device: &Device) {
        self.watch.watch(&[]);
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        for tab in &mut self.tabs {
            if tab.location.folder().is_some_and(|folder| device.holds(folder)) {
                tab.go_to(Location::Folder(home.clone()));
            }
        }
    }

    fn follow_drives(&mut self) {
        if self.drives.has_changed() {
            self.list_places();
        }
        if let Some(folder) = self.drives.take_opened() {
            self.tab().go_to(Location::Folder(folder));
        }
        if let Some(problem) = self.drives.take_problem() {
            self.report(Err(problem));
        }
    }
}

impl Window for Files {
    fn title(&self) -> String {
        self.tabs[self.selected].location.name()
    }

    fn background(&self) -> Color {
        self.style.style().palette.view
    }

    fn show(&mut self, ui: &mut Ui) {
        let style = self.style.style();
        self.follow_jobs();
        self.thumbnails.update();
        self.follow_drives();
        self.follow_servers();
        self.follow_elsewhere();
        if self.watch.take_change() {
            self.list_places();
            self.tab().reload();
        }
        for tab in &mut self.tabs {
            tab.update(self.choices.arrangement(&self.looks.of(&tab.location)));
        }
        let has_dialog = self.dialog.is_some() || !self.locked.is_empty();
        let is_covered = self.menu.is_open() || has_dialog || self.asking.is_some();
        ui.covered(is_covered, |ui| self.content(ui, &style));
        self.show_menu(ui, &style);
        let is_asking = self.asking.is_some();
        ui.covered(is_asking, |ui| self.show_dialog(ui, &style));
        self.ask(ui, &style);
        let folder = match &self.tab().location {
            Location::Trash => trash::watched_folder(),
            Location::Recent => list_folder(recent::recent_list()),
            Location::Starred => list_folder(starred::starred_list()),
            Location::Folder(_) | Location::Network => None,
        };
        let mut folders = self.tab().shown_folders();
        folders.extend(folder);
        self.watch.watch(&folders);
    }

    fn is_running(&mut self) -> bool {
        if self.is_closing {
            self.follow_jobs();
        }
        !self.is_closing || !self.running.is_empty()
    }

    fn may_close(&mut self) -> bool {
        self.try_close();
        self.is_closing && self.running.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::files::tests::TestFolder;

    #[test]
    fn the_selection_is_described_like_in_other_file_managers() {
        let folder = TestFolder::new("selection");
        folder.file("a", "123456");
        folder.file("b", "x");
        for name in ["old", "new"] {
            fs::create_dir(folder.path().join(name)).expect("the folder is writable");
        }
        let entry = |name: &str, item_count| {
            let entry = Entry::read(folder.path().join(name)).expect("the file exists");
            Entry { item_count, ..entry }
        };
        let (a, b) = (entry("a", None), entry("b", None));
        let (old, new) = (entry("old", Some(1)), entry("new", Some(3)));
        assert_eq!(selection_text(&[&a]), "“a” selected (6 bytes)");
        assert_eq!(selection_text(&[&a, &b]), "2 items selected (7 bytes)");
        assert_eq!(selection_text(&[&old]), "“old” selected (containing 1 item)");
        assert_eq!(
            selection_text(&[&old, &new, &a, &b]),
            "2 folders selected (containing a total of 4 items), 2 other items selected (7 bytes)"
        );
        assert_eq!(selection_text(&[&entry("old", None)]), "“old” selected");
    }
}

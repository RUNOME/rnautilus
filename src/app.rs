//! The window with its tabs, menus and questions.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use rlibadwaita::widgets::{
    Answer, ButtonKind, HeaderBar, Menu, MenuItem, Question, ScrollArea, Style, StyleWatch, TabAction, TextField,
    Thumbnails, symbol_button, tab_bar,
};
use rtk::{
    Color, Point, Rect,
    apps::App,
    file_apps::{self, FileApps},
    window::{App as Window, CopiedFiles, Event, Id, Keysym, Modifiers, Request, Ui, Waker},
};
use runome_settings_daemon::client::drives::{Drive, is_on};

use crate::{
    chrome::{self, PlaceEvent},
    drives::DriveList,
    entry::{Entry, Order, SortBy, permissions_text, size_text},
    files,
    job::{Conflict, Job, Task, Transfer},
    launch,
    loader::FolderWatch,
    name_dialog::{NameDialog, NameEvent, Purpose},
    open_with::{OpenWith, OpenWithEvent},
    places::{Location, Place, places},
    tab::Tab,
    trash,
    view::{self, ViewEvent, ViewKind},
};

const MAX_UNDO_STEPS: usize = 50;
/// More problems than this do not fit into one message.
const MAX_SHOWN_PROBLEMS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuKind {
    Main,
    File,
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    OpenWith,
    OpenInTab,
    OpenTerminal,
    NewWindow,
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    Back,
    Forward,
    Up,
    Home,
    Reload,
    NewFolder,
    Rename,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Trash,
    Delete,
    Restore,
    EmptyTrash,
    Undo,
    Redo,
    Search,
    ShowHidden,
    Icons,
    List,
    SortBy(SortBy),
    Properties,
}

const SHORTCUTS: [(Modifiers, Keysym, Action); 33] = [
    (Modifiers::NONE, Keysym::Return, Action::Open),
    (Modifiers::NONE, Keysym::KP_Enter, Action::Open),
    (Modifiers::ALT, Keysym::Down, Action::Open),
    (Modifiers::CTRL, Keysym::Return, Action::OpenInTab),
    (Modifiers::CTRL, Keysym::n, Action::NewWindow),
    (Modifiers::CTRL, Keysym::t, Action::NewTab),
    (Modifiers::CTRL, Keysym::w, Action::CloseTab),
    (Modifiers::CTRL, Keysym::Page_Down, Action::NextTab),
    (Modifiers::CTRL, Keysym::Page_Up, Action::PreviousTab),
    (Modifiers::ALT, Keysym::Left, Action::Back),
    (Modifiers::ALT, Keysym::Right, Action::Forward),
    (Modifiers::ALT, Keysym::Up, Action::Up),
    (Modifiers::NONE, Keysym::BackSpace, Action::Up),
    (Modifiers::ALT, Keysym::Home, Action::Home),
    (Modifiers::NONE, Keysym::F5, Action::Reload),
    (Modifiers::CTRL, Keysym::r, Action::Reload),
    (Modifiers::CTRL_SHIFT, Keysym::n, Action::NewFolder),
    (Modifiers::NONE, Keysym::F2, Action::Rename),
    (Modifiers::CTRL, Keysym::x, Action::Cut),
    (Modifiers::CTRL, Keysym::c, Action::Copy),
    (Modifiers::CTRL, Keysym::v, Action::Paste),
    (Modifiers::CTRL, Keysym::a, Action::SelectAll),
    (Modifiers::NONE, Keysym::Delete, Action::Trash),
    (Modifiers::SHIFT, Keysym::Delete, Action::Delete),
    (Modifiers::CTRL, Keysym::z, Action::Undo),
    (Modifiers::CTRL_SHIFT, Keysym::z, Action::Redo),
    (Modifiers::CTRL, Keysym::f, Action::Search),
    (Modifiers::CTRL, Keysym::h, Action::ShowHidden),
    (Modifiers::CTRL, Keysym::_1, Action::List),
    (Modifiers::CTRL, Keysym::_2, Action::Icons),
    (Modifiers::ALT, Keysym::Return, Action::Properties),
    (Modifiers::CTRL, Keysym::i, Action::Properties),
    (Modifiers::CTRL, Keysym::q, Action::CloseTab),
];

/// What the window waits for an answer to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Asking {
    Delete(Task, String),
    Conflict(Transfer, usize),
    /// Files are still being copied or moved.
    Close,
    Problem(String),
    Properties(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Cancel,
    Yes,
    KeepBoth,
}

/// Which way finished work can be taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    New,
    Undo,
    Redo,
}

pub struct Files {
    waker: Waker,
    style: StyleWatch,
    tabs: Vec<Tab>,
    selected: usize,
    places: Vec<Place>,
    drives: DriveList,
    places_scroll: ScrollArea,
    watch: FolderWatch,
    thumbnails: Thumbnails,
    view: ViewKind,
    order: Order,
    shows_hidden: bool,
    menu: Menu<MenuKind>,
    search: TextField,
    naming: Option<NameDialog>,
    opening: Option<OpenWith>,
    asking: Option<Asking>,
    jobs: Vec<Job>,
    directions: Vec<Direction>,
    undo: Vec<Task>,
    redo: Vec<Task>,
    is_closing: bool,
}

fn count_text(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

impl Files {
    pub fn new(waker: Waker, locations: Vec<Location>) -> io::Result<Self> {
        let tabs = locations
            .into_iter()
            .map(|location| Tab::new(location, waker.clone()))
            .collect();
        Ok(Self {
            style: StyleWatch::start(waker.clone()),
            tabs,
            selected: 0,
            places: places(&[]),
            drives: DriveList::start(waker.clone()),
            places_scroll: ScrollArea::default(),
            watch: FolderWatch::start(waker.clone())?,
            thumbnails: Thumbnails::start(waker.clone())?,
            waker,
            view: ViewKind::default(),
            order: Order::default(),
            shows_hidden: false,
            menu: Menu::default(),
            search: TextField::default(),
            naming: None,
            opening: None,
            asking: None,
            jobs: Vec::new(),
            directions: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            is_closing: false,
        })
    }

    fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.selected]
    }

    fn report(&mut self, result: Result<(), String>) {
        if let Err(problem) = result {
            self.asking = Some(Asking::Problem(problem));
        }
    }

    fn start(&mut self, task: Task, direction: Direction) {
        match Job::start(task, self.waker.clone()) {
            Ok(job) => {
                self.jobs.push(job);
                self.directions.push(direction);
            }
            Err(error) => self.report(Err(format!("The work cannot start: {error}"))),
        }
    }

    /// Takes the results of finished work.
    fn follow_jobs(&mut self) {
        let mut index = 0;
        while index < self.jobs.len() {
            let Some(finished) = self.jobs[index].take_result() else {
                index += 1;
                continue;
            };
            self.jobs.remove(index);
            let direction = self.directions.remove(index);
            if let Some(task) = finished.undo {
                match direction {
                    Direction::New => {
                        self.redo.clear();
                        self.undo.push(task);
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
                    text += &format!("\nThe same goes for {} more.", count_text(more));
                }
                self.report(Err(text));
            }
            let tab = self.tab();
            let is_here = |path: &PathBuf| path.parent() == tab.location.folder();
            if finished.created.iter().any(is_here) {
                tab.select_new(&finished.created);
            }
            tab.reload();
        }
    }

    fn transfer(&mut self, copied: CopiedFiles) {
        if let Some(folder) = self.tab().location.folder().map(Path::to_owned) {
            self.transfer_to(folder, copied);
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
            count => self.asking = Some(Asking::Conflict(transfer, count)),
        }
    }

    fn open_selected(&mut self, is_new_tab: bool) {
        let tab = self.tab();
        // Files in the trash have to be put back first.
        if tab.location == Location::Trash {
            return;
        }
        let selection: Vec<(PathBuf, bool)> = tab
            .selection()
            .into_iter()
            .map(|entry| (entry.path.clone(), entry.is_folder()))
            .collect();
        let is_single = selection.len() == 1;
        if selection.iter().any(|(_, is_folder)| !is_folder) {
            let files = selection.iter().filter(|(_, is_folder)| !is_folder);
            self.open_files(files.map(|(path, _)| path.clone()).collect());
        }
        for (path, _) in selection.into_iter().filter(|(_, is_folder)| *is_folder) {
            if is_single && !is_new_tab {
                self.tab().go_to(Location::Folder(path));
            } else {
                self.tabs.push(Tab::new(Location::Folder(path), self.waker.clone()));
                self.selected = self.tabs.len() - 1;
            }
        }
    }

    /// Opens files with the usual programs, or asks for one if there is none.
    fn open_files(&mut self, files: Vec<PathBuf>) {
        let file_apps = FileApps::load();
        let mut groups: Vec<(App, Vec<PathBuf>)> = Vec::new();
        let mut unknown = Vec::new();
        for file in files {
            let kind = file_apps.kind_of(&file);
            let Some(app) = file_apps.for_kind(&kind).into_iter().next() else {
                unknown.push(file);
                continue;
            };
            match groups.iter_mut().find(|(known, _)| known.id == app.id) {
                Some((_, files)) => files.push(file),
                None => groups.push((app.clone(), vec![file])),
            }
        }
        for (app, files) in groups {
            self.report(launch::open_with(&app, &files));
        }
        self.opening = OpenWith::new(unknown, &file_apps);
    }

    fn delete_selected(&mut self, is_final: bool) {
        let tab = self.tab();
        let what = match tab.selection()[..] {
            [] => return,
            [entry] => format!("“{}”", entry.name),
            ref several => count_text(several.len()),
        };
        if tab.location == Location::Trash {
            let items = tab
                .selection()
                .iter()
                .filter_map(|entry| entry.trashed.clone())
                .collect();
            self.asking = Some(Asking::Delete(Task::Purge(items), what));
            return;
        }
        let paths = tab.selected_paths();
        if is_final {
            self.asking = Some(Asking::Delete(Task::Delete(paths), what));
        } else {
            self.start(Task::Trash(paths), Direction::New);
        }
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.len() == 1 {
            self.try_close();
            self.waker.wake();
            return;
        }
        self.tabs.remove(index);
        if self.selected > index || self.selected == self.tabs.len() {
            self.selected -= 1;
        }
    }

    fn try_close(&mut self) {
        if self.jobs.is_empty() {
            self.is_closing = true;
        } else {
            self.asking = Some(Asking::Close);
        }
    }

    fn copy(&mut self, ui: &mut Ui, is_cut: bool) {
        let files = self.tab().selected_paths();
        if !files.is_empty() && self.tab().location != Location::Trash {
            ui.request(Request::CopyFiles(CopiedFiles { files, is_cut }));
        }
    }

    fn show_properties(&mut self) {
        let tab = self.tab();
        let folder = tab
            .location
            .folder()
            .and_then(|folder| Entry::read(folder.to_owned()).ok());
        let Some(entry) = tab.only_selected().cloned().or(folder) else {
            return;
        };
        let place = entry.trashed.as_ref().map_or(&entry.path, |item| &item.origin);
        let mut lines = vec![entry.kind.name().to_owned()];
        if !entry.is_folder() {
            lines.push(entry.size_text());
        }
        if let Some(parent) = place.parent() {
            lines.push(format!("In {}", parent.display()));
        }
        if entry.is_link
            && let Ok(target) = fs::read_link(&entry.path)
        {
            lines.push(format!("Leads to {}", target.display()));
        }
        lines.push(format!("Changed {}", entry.modified_text()));
        lines.push(format!("Permissions {}", permissions_text(entry.mode)));
        self.asking = Some(Asking::Properties(entry.name, lines.join("\n")));
    }

    fn act(&mut self, action: Action, ui: &mut Ui) {
        let count = self.tabs.len();
        match action {
            Action::Open => self.open_selected(false),
            Action::OpenWith => {
                let files = self.tab().selected_paths();
                self.opening = OpenWith::new(files, &FileApps::load());
            }
            Action::OpenInTab => self.open_selected(true),
            Action::OpenTerminal => {
                let folder = self.tab().location.folder().map(launch::open_terminal);
                self.report(folder.unwrap_or(Ok(())));
            }
            Action::NewWindow => {
                let result = launch::open_window(self.tab().location.folder());
                self.report(result);
            }
            Action::NewTab => {
                let location = self.tab().location.clone();
                self.tabs.push(Tab::new(location, self.waker.clone()));
                self.selected = count;
            }
            Action::CloseTab => self.close_tab(self.selected),
            Action::NextTab => self.selected = (self.selected + 1) % count,
            Action::PreviousTab => self.selected = (self.selected + count - 1) % count,
            Action::Back => self.tab().go_back(),
            Action::Forward => self.tab().go_forward(),
            Action::Up => self.tab().go_up(),
            Action::Home => {
                if let Some(home) = std::env::home_dir() {
                    self.tab().go_to(Location::Folder(home));
                }
            }
            Action::Reload => {
                self.places = places(self.drives.all());
                self.tab().reload();
            }
            Action::NewFolder => {
                let folder = self.tab().location.folder().map(ToOwned::to_owned);
                self.naming = folder.map(NameDialog::new_folder);
            }
            Action::Rename => {
                let tab = self.tab();
                let entry = tab.only_selected().filter(|entry| entry.trashed.is_none());
                self.naming = entry.and_then(|entry| NameDialog::rename(&entry.path, entry.is_folder()));
            }
            Action::Cut => self.copy(ui, true),
            Action::Copy => self.copy(ui, false),
            Action::Paste => ui.request(Request::PasteFiles),
            Action::SelectAll => self.tab().select_all(),
            Action::Trash => self.delete_selected(false),
            Action::Delete => self.delete_selected(true),
            Action::Restore => {
                let selection = self.tab().selection().into_iter();
                let items: Vec<_> = selection.filter_map(|entry| entry.trashed.clone()).collect();
                self.start(Task::Restore(items), Direction::New);
            }
            Action::EmptyTrash => {
                let items = trash::list();
                if !items.is_empty() {
                    let what = count_text(items.len());
                    self.asking = Some(Asking::Delete(Task::Purge(items), what));
                }
            }
            Action::Undo => {
                if let Some(task) = self.undo.pop() {
                    self.start(task, Direction::Undo);
                }
            }
            Action::Redo => {
                if let Some(task) = self.redo.pop() {
                    self.start(task, Direction::Redo);
                }
            }
            Action::Search => self.toggle_search(ui),
            Action::ShowHidden => {
                self.shows_hidden = !self.shows_hidden;
                self.arrange();
            }
            Action::Icons => self.view = ViewKind::Icons,
            Action::List => self.view = ViewKind::List,
            Action::SortBy(by) => {
                self.order.choose(by);
                self.arrange();
            }
            Action::Properties => self.show_properties(),
        }
        ui.refresh();
    }

    fn arrange(&mut self) {
        for tab in &mut self.tabs {
            tab.arrange(self.order, self.shows_hidden);
        }
    }

    fn toggle_search(&mut self, ui: &mut Ui) {
        chrome::toggle_search(ui, &mut self.tabs[self.selected], &mut self.search);
    }

    fn header(&mut self, ui: &mut Ui, style: &Style, area: Rect) -> Rect {
        let (mut header, rest) = HeaderBar::new(ui, style, area, true);
        let is_searching = self.tabs[self.selected].search.is_some();
        chrome::step_buttons(ui, style, &mut header, &mut self.tabs[self.selected]);
        if header.end_button(ui, style, "menu", "open-menu-symbolic").is_clicked {
            let below = Point::new(header.free_area().right(), rest.y);
            self.menu.open(MenuKind::Main, below);
        }
        let (symbol, action) = match self.view {
            ViewKind::Icons => ("view-list-symbolic", Action::List),
            ViewKind::List => ("view-grid-symbolic", Action::Icons),
        };
        if header.end_button(ui, style, "view", symbol).is_clicked {
            self.act(action, ui);
        }
        let place = header.place_end(HeaderBar::BUTTON_SIZE);
        if symbol_button(ui, style, Id::new("find"), place, "edit-find-symbolic", is_searching).is_clicked {
            self.act(Action::Search, ui);
        }
        let place = header.free_area();
        chrome::path_or_search(ui, style, place, &mut self.tabs[self.selected], &mut self.search);
        header.move_window(ui);
        rest
    }

    fn follow_keys(&mut self, ui: &mut Ui) {
        // The search field needs the keys for itself.
        if chrome::is_typing_search(ui, self.tab()) {
            return;
        }
        for (modifiers, key, action) in SHORTCUTS {
            while ui.shortcut(modifiers, key) {
                self.act(action, ui);
            }
        }
        if ui.shortcut(Modifiers::NONE, Keysym::Escape) {
            self.tab().set_search(None);
            self.tab().clear_selection();
        }
    }

    fn follow_pasted_files(&mut self, ui: &mut Ui) {
        while let Some(copied) = ui.input.take(|event| match event {
            Event::PastedFiles(copied) => Some(copied.clone()),
            _ => None,
        }) {
            self.transfer(copied);
        }
    }

    fn content(&mut self, ui: &mut Ui, style: &Style) {
        self.follow_keys(ui);
        self.follow_pasted_files(ui);
        if self.is_closing {
            return;
        }
        let mut area = ui.area;
        if area.width >= chrome::MIN_SIDEBAR_WINDOW {
            let (side, rest) = area.split_left(chrome::SIDEBAR_WIDTH);
            area = rest;
            self.sidebar(ui, style, side);
        }
        let mut rest = self.header(ui, style, area);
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
        rest = chrome::job_bars(ui, style, rest, &self.jobs);
        let tab = &mut self.tabs[self.selected];
        let event = view::show(ui, style, rest, tab, self.view, self.order, &mut self.thumbnails);
        let selection = tab.selection();
        if self.drives.is_busy() {
            chrome::status(ui, style, rest, "Waiting for the disk…");
        } else if !selection.is_empty() {
            let bytes = selection.iter().map(|entry| entry.size_bytes).sum();
            let text = match selection[..] {
                [entry] if entry.is_folder() => format!("“{}” selected", entry.name),
                [entry] => format!("“{}” selected ({})", entry.name, size_text(bytes)),
                _ => format!("{} selected ({})", count_text(selection.len()), size_text(bytes)),
            };
            chrome::status(ui, style, rest, &text);
        }
        match event {
            Some(ViewEvent::Open) => self.act(Action::Open, ui),
            Some(ViewEvent::Sort(by)) => self.act(Action::SortBy(by), ui),
            Some(ViewEvent::FileMenu(at)) => self.menu.open(MenuKind::File, at),
            Some(ViewEvent::FolderMenu(at)) => self.menu.open(MenuKind::Folder, at),
            Some(ViewEvent::Dropped(to, files)) => self.take_dropped(to, files),
            None => return,
        }
        ui.refresh();
    }

    fn sidebar(&mut self, ui: &mut Ui, style: &Style, area: Rect) {
        ui.canvas.fill(area, style.palette.sidebar);
        let (header, list) = HeaderBar::new(ui, style, area, false);
        let current = &self.tabs[self.selected].location;
        let event = chrome::sidebar(ui, style, list, &mut self.places_scroll, &self.places, current);
        header.finish(ui, style, "Files", None);
        match event {
            Some(PlaceEvent::Go(location)) => self.tab().go_to(location),
            Some(PlaceEvent::OpenDrive(drive)) => self.drives.open(drive),
            Some(PlaceEvent::Eject(drive)) => {
                self.leave_drive(&drive);
                self.drives.eject(drive);
            }
            Some(PlaceEvent::Dropped(to, files)) => self.take_dropped(to, files),
            None => return,
        }
        ui.refresh();
    }

    /// Shows other folders in the tabs on a disk, which cannot leave while somebody looks at it.
    fn leave_drive(&mut self, drive: &Drive) {
        self.watch.watch(None);
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        for tab in &mut self.tabs {
            if tab.location.folder().is_some_and(|folder| is_on(folder, drive)) {
                tab.go_to(Location::Folder(home.clone()));
            }
        }
    }

    fn follow_drives(&mut self) {
        if self.drives.has_changed() {
            self.places = places(self.drives.all());
        }
        if let Some(folder) = self.drives.take_opened() {
            self.tab().go_to(Location::Folder(folder));
        }
        if let Some(problem) = self.drives.take_problem() {
            self.report(Err(problem));
        }
    }

    fn menu_items(&self, kind: MenuKind) -> Vec<MenuItem<Action>> {
        let tab = &self.tabs[self.selected];
        let is_trash = tab.location == Location::Trash;
        let hidden = if self.shows_hidden {
            "Hide Hidden Files"
        } else {
            "Show Hidden Files"
        };
        let sorting = [
            MenuItem::new("Sort by Name", "", Action::SortBy(SortBy::Name)),
            MenuItem::new("Sort by Date", "", Action::SortBy(SortBy::Modified)),
            MenuItem::new("Sort by Size", "", Action::SortBy(SortBy::Size)),
        ];
        let empty_trash = MenuItem::new("Empty Trash…", "", Action::EmptyTrash);
        match kind {
            MenuKind::Main => {
                let mut items = vec![
                    MenuItem::new("New Window", "Ctrl+N", Action::NewWindow),
                    MenuItem::new("New Tab", "Ctrl+T", Action::NewTab),
                    MenuItem::new("New Folder…", "Ctrl+Shift+N", Action::NewFolder).enabled_if(!is_trash),
                    MenuItem::Line,
                    MenuItem::new("Undo", "Ctrl+Z", Action::Undo).enabled_if(!self.undo.is_empty()),
                    MenuItem::new("Redo", "Ctrl+Shift+Z", Action::Redo).enabled_if(!self.redo.is_empty()),
                    MenuItem::Line,
                ];
                items.extend(sorting);
                items.push(MenuItem::Line);
                items.push(MenuItem::new(hidden, "Ctrl+H", Action::ShowHidden));
                items.push(MenuItem::new("Reload", "F5", Action::Reload));
                items
            }
            MenuKind::Folder if is_trash => vec![empty_trash],
            MenuKind::Folder => vec![
                MenuItem::new("New Folder…", "Ctrl+Shift+N", Action::NewFolder),
                MenuItem::new("Open in Terminal", "", Action::OpenTerminal),
                MenuItem::Line,
                MenuItem::new("Paste", "Ctrl+V", Action::Paste),
                MenuItem::new("Select All", "Ctrl+A", Action::SelectAll),
                MenuItem::Line,
                MenuItem::new("Properties", "Alt+Enter", Action::Properties),
            ],
            MenuKind::File if is_trash => vec![
                MenuItem::new("Restore", "", Action::Restore),
                MenuItem::new("Delete Permanently…", "Delete", Action::Delete),
                MenuItem::Line,
                empty_trash,
                MenuItem::new("Properties", "Alt+Enter", Action::Properties),
            ],
            MenuKind::File => {
                let selection = tab.selection();
                let has_folder = selection.iter().any(|entry| entry.is_folder());
                let mut items = vec![MenuItem::new("Open", "Enter", Action::Open)];
                items.push(if has_folder {
                    MenuItem::new("Open in New Tab", "Ctrl+Enter", Action::OpenInTab)
                } else {
                    MenuItem::new("Open With…", "", Action::OpenWith)
                });
                items.extend([
                    MenuItem::Line,
                    MenuItem::new("Cut", "Ctrl+X", Action::Cut),
                    MenuItem::new("Copy", "Ctrl+C", Action::Copy),
                    MenuItem::Line,
                    MenuItem::new("Rename…", "F2", Action::Rename).enabled_if(selection.len() == 1),
                    MenuItem::new("Move to Trash", "Delete", Action::Trash),
                    MenuItem::new("Delete Permanently…", "Shift+Delete", Action::Delete),
                    MenuItem::Line,
                    MenuItem::new("Properties", "Alt+Enter", Action::Properties).enabled_if(selection.len() == 1),
                ]);
                items
            }
        }
    }

    fn show_menu(&mut self, ui: &mut Ui, style: &Style) {
        let Some(kind) = self.menu.kind() else {
            return;
        };
        let items = self.menu_items(kind);
        if let Some(action) = self.menu.show(ui, style, &items) {
            self.act(action, ui);
        }
    }

    fn show_naming(&mut self, ui: &mut Ui, style: &Style) {
        let Some(dialog) = &mut self.naming else {
            return;
        };
        let Some(event) = dialog.show(ui, style) else {
            return;
        };
        let purpose = dialog.purpose.clone();
        self.naming = None;
        ui.focus(Id::new("files"));
        ui.refresh();
        let NameEvent::Chosen(path) = event else {
            return;
        };
        let (result, undo) = match purpose {
            Purpose::NewFolder => (fs::create_dir(&path), Task::Trash(vec![path.clone()])),
            Purpose::Rename(old) => (
                files::rename_new(&old, &path),
                Task::MoveBack(vec![(path.clone(), old)]),
            ),
        };
        match result {
            Ok(()) => {
                self.undo.push(undo);
                self.redo.clear();
                self.tab().select_new(&[path]);
                self.tab().reload();
            }
            Err(error) => self.report(Err(format!("This name cannot be used: {}.", files::reason(&error)))),
        }
    }

    fn show_opening(&mut self, ui: &mut Ui, style: &Style) {
        let Some(opening) = &mut self.opening else {
            return;
        };
        let Some(event) = opening.show(ui, style) else {
            return;
        };
        let (files, kind) = (std::mem::take(&mut opening.files), std::mem::take(&mut opening.kind));
        self.opening = None;
        ui.focus(Id::new("files"));
        ui.refresh();
        let OpenWithEvent::Chosen { app, is_always } = event else {
            return;
        };
        self.report(launch::open_with(&app, &files));
        if is_always {
            let result = file_apps::choose(&[&kind], &app.id);
            self.report(result.map_err(|error| format!("The choice cannot be saved: {error}")));
        }
    }

    fn ask(&mut self, ui: &mut Ui, style: &Style) {
        let Some(asking) = self.asking.clone() else {
            return;
        };
        let cancel = ("Cancel", ButtonKind::Normal, Reply::Cancel);
        let (title, body, answers) = match &asking {
            Asking::Delete(_, what) => (
                "Delete Permanently?",
                format!("You cannot get {what} back after this."),
                vec![cancel, ("Delete", ButtonKind::Destructive, Reply::Yes)],
            ),
            Asking::Conflict(transfer, count) => (
                "Replace Files?",
                format!(
                    "“{}” already has {} with the same name. Replaced files go to the trash.",
                    Location::Folder(transfer.to.clone()).name(),
                    count_text(*count)
                ),
                vec![
                    cancel,
                    ("Replace", ButtonKind::Destructive, Reply::Yes),
                    ("Keep Both", ButtonKind::Suggested, Reply::KeepBoth),
                ],
            ),
            Asking::Close => (
                "Stop the Work?",
                "Files are still being copied or moved. Closing stops this.".to_owned(),
                vec![cancel, ("Stop", ButtonKind::Destructive, Reply::Yes)],
            ),
            Asking::Problem(problem) => (
                "Something Went Wrong",
                problem.clone(),
                vec![("Close", ButtonKind::Normal, Reply::Cancel)],
            ),
            Asking::Properties(name, text) => (
                name.as_str(),
                text.clone(),
                vec![("Close", ButtonKind::Normal, Reply::Cancel)],
            ),
        };
        let answers: Vec<Answer<Reply>> = answers
            .into_iter()
            .map(|(label, kind, action)| Answer { label, kind, action })
            .collect();
        let question = Question {
            title,
            body: &body,
            answers: &answers,
        };
        let Some(reply) = question.show(ui, style) else {
            return;
        };
        self.asking = None;
        match (asking, reply) {
            (_, Reply::Cancel) => {}
            (Asking::Delete(task, _), _) => self.start(task, Direction::New),
            (Asking::Conflict(transfer, _), Reply::Yes) => {
                self.start(Task::Transfer(transfer, Conflict::Replace), Direction::New);
            }
            (Asking::Conflict(transfer, _), Reply::KeepBoth) => {
                self.start(Task::Transfer(transfer, Conflict::KeepBoth), Direction::New);
            }
            (Asking::Close, _) => {
                // The window goes once the unfinished copies are cleaned up.
                for job in &self.jobs {
                    job.stop();
                }
                self.is_closing = true;
            }
            (Asking::Problem(_) | Asking::Properties(..), _) => {}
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
        if self.watch.take_change() {
            self.places = places(self.drives.all());
            self.tab().reload();
        }
        for tab in &mut self.tabs {
            tab.update(self.order, self.shows_hidden);
        }
        let is_covered =
            self.menu.is_open() || self.naming.is_some() || self.opening.is_some() || self.asking.is_some();
        ui.covered(is_covered, |ui| self.content(ui, &style));
        self.show_menu(ui, &style);
        let is_asking = self.asking.is_some();
        ui.covered(is_asking, |ui| {
            self.show_naming(ui, &style);
            self.show_opening(ui, &style);
        });
        self.ask(ui, &style);
        let folder = match &self.tab().location {
            Location::Folder(folder) => Some(folder.clone()),
            Location::Trash => trash::watched_folder(),
        };
        self.watch.watch(folder);
    }

    fn is_running(&mut self) -> bool {
        if self.is_closing {
            self.follow_jobs();
        }
        !self.is_closing || !self.jobs.is_empty()
    }

    fn may_close(&mut self) -> bool {
        self.try_close();
        self.is_closing && self.jobs.is_empty()
    }
}

//! What the user can do in the window, from a menu or with a shortcut.

use std::{
    fs,
    path::{Path, PathBuf},
};

use rlibadwaita::widgets::{AboutSheet, ShortcutSheet};
use rtk::{
    file_apps::FileApps,
    recent,
    uri::file_uri,
    window::{CopiedFiles, Keysym, Modifiers, Request, Ui},
};
use runome_settings_daemon::settings::{Settings, may_remember_files, settings_file};

use super::{Direction, Elsewhere, Files, MenuKind, questions::Asking};
use crate::{
    archive::Format,
    bookmarks::{self, Target},
    chrome,
    columns::{Column, Columns},
    dialogs::{
        Captions, ColumnReach, CompressDialog, NameDialog, OpenWith, Preferences, Properties, RenameMany,
        VisibleColumns,
    },
    entry::{Entry, Order},
    job::Task,
    launch,
    places::{Device, Location, Place},
    query::Narrowing,
    starred,
    tab::Tab,
    trash,
    view::ViewKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    OpenWith,
    /// Opens the folder that the window shows with another program.
    OpenFolderWith,
    OpenInTab,
    OpenInWindow,
    RunProgram,
    OpenTerminal,
    NewWindow,
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    MoveTabRight,
    MoveTabLeft,
    ReopenTab,
    TypePath,
    Back,
    Forward,
    Up,
    Home,
    Reload,
    NewFolder,
    NewFolderWithSelection,
    /// The place in the list of templates.
    NewDocument(usize),
    Compress,
    LookInside,
    ExtractTo,
    Rename,
    Cut,
    Copy,
    Paste,
    /// Makes links to the copied files.
    PasteLinks,
    LinkSelected,
    MoveTo,
    CopyTo,
    Email,
    SetBackground,
    CopyLocation,
    SelectAll,
    SelectOthers,
    Trash,
    /// Gives the selected files a star or takes it away.
    Star(bool),
    StarFolder(bool),
    /// Puts the open folder on the side or takes it away.
    ToggleBookmark,
    ShowInFolder,
    Delete,
    Restore,
    EmptyTrash,
    Undo,
    Redo,
    Search,
    SearchEverywhere,
    Narrow(Narrowing),
    ShowHidden,
    ToggleView,
    Icons,
    List,
    SortBy(Column, bool),
    Smaller,
    Larger,
    NormalSize,
    Captions,
    VisibleColumns,
    Preferences,
    Shortcuts,
    About,
    Properties,
    FolderProperties,
    ShowMenu,
    ShowFileMenu,
    Place(PlaceAction),
}

/// What the user can do with the place on the side whose menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceAction {
    Open,
    OpenInTab,
    OpenInWindow,
    RemoveBookmark,
    Eject,
    Properties,
}

/// A digit and the sign on the same key do the same.
pub const SHORTCUTS: &[(Modifiers, Keysym, Action)] = &[
    (Modifiers::NONE, Keysym::Return, Action::Open),
    (Modifiers::NONE, Keysym::KP_Enter, Action::Open),
    (Modifiers::ALT, Keysym::Down, Action::Open),
    (Modifiers::CTRL, Keysym::Return, Action::OpenInTab),
    (Modifiers::SHIFT, Keysym::Return, Action::OpenInWindow),
    (Modifiers::CTRL, Keysym::n, Action::NewWindow),
    (Modifiers::CTRL, Keysym::t, Action::NewTab),
    (Modifiers::CTRL, Keysym::w, Action::CloseTab),
    (Modifiers::CTRL, Keysym::Page_Down, Action::NextTab),
    (Modifiers::CTRL, Keysym::Page_Up, Action::PreviousTab),
    (Modifiers::CTRL_SHIFT, Keysym::Page_Down, Action::MoveTabRight),
    (Modifiers::CTRL_SHIFT, Keysym::Page_Up, Action::MoveTabLeft),
    (Modifiers::CTRL_SHIFT, Keysym::t, Action::ReopenTab),
    (Modifiers::CTRL, Keysym::l, Action::TypePath),
    (Modifiers::NONE, Keysym::slash, Action::TypePath),
    (Modifiers::NONE, Keysym::F10, Action::ShowMenu),
    (Modifiers::SHIFT, Keysym::F10, Action::ShowFileMenu),
    (Modifiers::NONE, Keysym::Menu, Action::ShowFileMenu),
    (Modifiers::ALT, Keysym::Left, Action::Back),
    (Modifiers::ALT, Keysym::Right, Action::Forward),
    (Modifiers::NONE, Keysym::XF86_Back, Action::Back),
    (Modifiers::NONE, Keysym::XF86_Forward, Action::Forward),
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
    (Modifiers::CTRL, Keysym::m, Action::PasteLinks),
    (Modifiers::CTRL_SHIFT, Keysym::m, Action::LinkSelected),
    (Modifiers::CTRL, Keysym::a, Action::SelectAll),
    (Modifiers::CTRL_SHIFT, Keysym::i, Action::SelectOthers),
    (Modifiers::NONE, Keysym::Delete, Action::Trash),
    (Modifiers::SHIFT, Keysym::Delete, Action::Delete),
    (Modifiers::CTRL, Keysym::d, Action::ToggleBookmark),
    (Modifiers::CTRL, Keysym::z, Action::Undo),
    (Modifiers::CTRL_SHIFT, Keysym::z, Action::Redo),
    (Modifiers::CTRL, Keysym::f, Action::Search),
    (Modifiers::CTRL_SHIFT, Keysym::f, Action::SearchEverywhere),
    (Modifiers::CTRL, Keysym::h, Action::ShowHidden),
    (Modifiers::CTRL, Keysym::_1, Action::List),
    (Modifiers::CTRL, Keysym::_2, Action::Icons),
    (Modifiers::CTRL, Keysym::equal, Action::Larger),
    (Modifiers::CTRL, Keysym::plus, Action::Larger),
    (Modifiers::CTRL_SHIFT, Keysym::plus, Action::Larger),
    (Modifiers::CTRL, Keysym::KP_Add, Action::Larger),
    (Modifiers::CTRL, Keysym::minus, Action::Smaller),
    (Modifiers::CTRL, Keysym::KP_Subtract, Action::Smaller),
    (Modifiers::CTRL, Keysym::_0, Action::NormalSize),
    (Modifiers::CTRL, Keysym::comma, Action::Preferences),
    (Modifiers::CTRL_SHIFT, Keysym::question, Action::Shortcuts),
    (Modifiers::CTRL, Keysym::question, Action::Shortcuts),
    (Modifiers::NONE, Keysym::F1, Action::Shortcuts),
    (Modifiers::ALT, Keysym::Return, Action::Properties),
    (Modifiers::CTRL, Keysym::i, Action::Properties),
    (Modifiers::CTRL, Keysym::q, Action::CloseTab),
];

/// Puts a picture behind the windows.
fn set_background(picture: &Path) -> Result<(), String> {
    let explain = |error: std::io::Error| format!("The background cannot be changed: {error}");
    let file = settings_file().map_err(explain)?;
    let mut settings = Settings::load(&file).map_err(explain)?;
    settings.wallpaper = picture.display().to_string();
    settings.save(&file).map_err(explain)
}

impl Files {
    /// Returns the open folder.
    fn folder(&mut self) -> Option<PathBuf> {
        self.tab().location.folder().map(Path::to_owned)
    }

    fn open_tab(&mut self, location: Location) {
        self.tabs
            .push(Tab::new(location, self.choices.effort(), self.waker.clone()));
        self.selected = self.tabs.len() - 1;
    }

    fn open_selected(&mut self, is_new_tab: bool) {
        let tab = self.tab();
        // Files in the trash have to be put back first.
        if tab.location == Location::Trash {
            return;
        }
        let (folders, files): (Vec<Entry>, Vec<Entry>) =
            tab.selection().into_iter().cloned().partition(Entry::is_folder);
        let is_single = files.is_empty() && folders.len() == 1;
        if !files.is_empty() {
            self.open_files(files.into_iter().map(|entry| entry.path).collect());
        }
        for folder in folders {
            if is_single && !is_new_tab {
                self.tab().go_to(Location::Folder(folder.path));
            } else {
                self.open_tab(Location::Folder(folder.path));
            }
        }
    }

    /// Opens files with the usual programs, or asks for one if there is none.
    fn open_files(&mut self, files: Vec<PathBuf>) {
        let (archives, files): (Vec<PathBuf>, Vec<PathBuf>) =
            files.into_iter().partition(|file| Format::of(file).is_some());
        for archive in archives {
            if let Some(folder) = archive.parent().map(Path::to_owned) {
                self.unpack(vec![archive], folder, None);
            }
        }
        if files.is_empty() {
            return;
        }
        let file_apps = FileApps::load();
        let mut groups: Vec<(rtk::apps::App, Vec<PathBuf>)> = Vec::new();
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
            self.start_app(&app, &files);
        }
        if let Some(dialog) = OpenWith::new(unknown, &file_apps) {
            self.open_dialog(dialog);
        }
    }

    /// Opens files with a program and remembers that they were used.
    pub(super) fn start_app(&mut self, app: &rtk::apps::App, files: &[PathBuf]) {
        self.report(launch::open_with(app, files));
        if may_remember_files()
            && let Err(error) = recent::add_recent(files, "rnautilus")
        {
            tracing::warn!(%error, "The files do not appear in the list of recent files");
        }
    }

    fn open_in_windows(&mut self) {
        let folders = self.tab().selection().into_iter().filter(|entry| entry.is_folder());
        let folders: Vec<PathBuf> = folders.map(|entry| entry.path.clone()).collect();
        for folder in folders {
            self.report(launch::open_window(Some(&folder)));
        }
    }

    fn compress_selected(&mut self) {
        let files = self.tab().selected_paths();
        if let Some(folder) = self.folder().filter(|_| !files.is_empty()) {
            let dialog = CompressDialog::new(files, folder, &self.choices.archive_ending, self.choices.archive_level);
            self.open_dialog(dialog);
        }
    }

    fn look_inside_selected(&mut self) {
        let archive = self.tab().only_selected().map(|entry| entry.path.clone());
        if let Some(archive) = archive {
            self.look_into(archive, None);
        }
    }

    fn rename_selected(&mut self) {
        let tab = self.tab();
        if tab.location == Location::Trash {
            return;
        }
        let entries: Vec<Entry> = tab.selection().into_iter().cloned().collect();
        match &entries[..] {
            [] => {}
            [only] => {
                if let Some(dialog) = NameDialog::rename(&only.path, only.is_folder()) {
                    self.open_dialog(dialog);
                }
            }
            _ => self.open_dialog(RenameMany::new(entries)),
        }
    }

    fn delete_selected(&mut self, is_final: bool) {
        let tab = self.tab();
        let names: Vec<String> = tab.selection().iter().map(|entry| entry.name.clone()).collect();
        if names.is_empty() {
            return;
        }
        if tab.location == Location::Trash {
            let items = tab.selection();
            let items = items.iter().filter_map(|entry| entry.trashed.clone()).collect();
            self.asking = Some(Asking::Delete(Task::Purge(items), names));
            return;
        }
        let paths = tab.selected_paths();
        if is_final {
            self.asking = Some(Asking::Delete(Task::Delete(paths), names));
        } else {
            self.start(Task::Trash(paths), Direction::New);
        }
    }

    fn copy(&mut self, ui: &mut Ui, is_cut: bool) {
        let files = self.tab().selected_paths();
        if !files.is_empty() && self.tab().location != Location::Trash {
            ui.request(Request::CopyFiles(CopiedFiles { files, is_cut }));
        }
    }

    fn copy_location(&mut self, ui: &mut Ui) {
        if let Some(folder) = self.folder() {
            ui.request(Request::Copy(folder.display().to_string()));
        }
    }

    fn show_properties(&mut self, entries: Vec<Entry>) {
        if entries.is_empty() {
            return;
        }
        let is_starred = entries.iter().all(|entry| self.starred.contains(&entry.path));
        let folder = self.folder();
        let is_here = |entry: &Entry| entry.path.parent() == folder.as_deref();
        let shows_folder = !entries.iter().all(is_here);
        let dialog = Properties::new(entries, is_starred, shows_folder, self.times(), self.waker.clone());
        self.open_dialog(dialog);
    }

    fn show_folder_properties(&mut self) {
        let folder = self.folder().and_then(|folder| Entry::read(folder).ok());
        self.show_properties(folder.into_iter().collect());
    }

    pub(super) fn star(&mut self, files: &[PathBuf], has_star: bool) {
        let result = starred::set_starred(files, has_star).and_then(|()| starred::starred());
        match result {
            Ok(starred) => self.starred = starred,
            Err(error) => self.report(Err(format!("The star cannot be saved: {error}"))),
        }
        if self.tab().location == Location::Starred {
            self.tab().reload();
        }
    }

    fn change_bookmark(&mut self, target: &Target, is_wanted: bool) {
        let result = bookmarks::change(target, is_wanted);
        self.report(result.map_err(|error| format!("The bookmark cannot be saved: {error}")));
        self.list_places();
    }

    fn toggle_bookmark(&mut self) {
        if let Some(folder) = self.folder() {
            let is_known = self.is_bookmark(&folder);
            // The folder of a server is only here while it is connected, but its address stays.
            let address = self.servers.all().iter().find_map(|server| server.address_of(&folder));
            let target = address.map_or(Target::Folder(folder), Target::Server);
            self.change_bookmark(&target, !is_known);
        }
    }

    /// Returns whether the user put a folder on the side.
    pub(super) fn is_bookmark(&self, folder: &Path) -> bool {
        let is_here = |place: &Place| place.location.as_ref().and_then(Location::folder) == Some(folder);
        self.places.iter().any(|place| place.is_bookmark && is_here(place))
    }

    fn show_in_folder(&mut self) {
        let path = self.tab().only_selected().map(|entry| entry.path.clone());
        if let Some(path) = path {
            self.reveal(path);
        }
    }

    /// Shows a file in its folder.
    pub(super) fn reveal(&mut self, path: PathBuf) {
        let Some(folder) = path.parent().map(Path::to_owned) else {
            return;
        };
        self.tab().go_to(Location::Folder(folder));
        self.tab().select_new(&[path]);
    }

    fn run_program(&mut self) {
        let path = self.tab().only_selected().map(|entry| entry.path.clone());
        if let Some(path) = path {
            self.report(launch::run_program(&path));
        }
    }

    fn act_on_place(&mut self, action: PlaceAction, index: usize) {
        let Some(place) = self.places.get(index).cloned() else {
            return;
        };
        let folder = place.location.as_ref().and_then(Location::folder).map(Path::to_owned);
        if let (PlaceAction::Open, None, Some(address)) = (action, &place.location, &place.address) {
            self.connect(address.clone());
            return;
        }
        match (action, place.location, place.device) {
            (PlaceAction::Open, Some(location), _) => self.tab().go_to(location),
            (PlaceAction::Open, None, Some(Device::Drive(drive))) => self.drives.open(drive),
            (PlaceAction::OpenInTab, Some(location), _) => self.open_tab(location),
            (PlaceAction::OpenInWindow, Some(location), _) => {
                self.report(launch::open_window_at(&location));
            }
            (PlaceAction::Eject, _, Some(device)) => self.eject(device),
            (PlaceAction::RemoveBookmark, ..) => {
                let target = place.address.map(Target::Server).or(folder.map(Target::Folder));
                if let Some(target) = target {
                    self.change_bookmark(&target, false);
                }
            }
            (PlaceAction::Properties, ..) => {
                let entry = folder.and_then(|folder| Entry::read(folder).ok());
                self.show_properties(entry.into_iter().collect());
            }
            _ => {}
        }
    }

    fn change_tab(&mut self, action: Action) {
        let count = self.tabs.len();
        match action {
            Action::NewTab => {
                let location = self.tab().location.clone();
                self.open_tab(location);
            }
            Action::CloseTab => self.close_tab(self.selected),
            Action::NextTab => self.selected = (self.selected + 1) % count,
            Action::PreviousTab => self.selected = (self.selected + count - 1) % count,
            Action::MoveTabRight => self.move_tab((self.selected + 1).min(count - 1)),
            Action::MoveTabLeft => self.move_tab(self.selected.saturating_sub(1)),
            Action::ReopenTab => {
                if let Some(location) = self.closed.pop() {
                    self.open_tab(location);
                }
            }
            _ => {}
        }
    }

    fn move_tab(&mut self, place: usize) {
        self.tabs.swap(self.selected, place);
        self.selected = place;
    }

    fn change_view(&mut self, action: Action) {
        self.change_choices(|choices| match action {
            Action::ShowHidden => choices.shows_hidden = !choices.shows_hidden,
            Action::ToggleView => {
                choices.view = match choices.view {
                    ViewKind::Icons => ViewKind::List,
                    ViewKind::List => ViewKind::Icons,
                }
            }
            Action::Icons => choices.view = ViewKind::Icons,
            Action::List => choices.view = ViewKind::List,
            Action::Smaller => choices.resize(false),
            Action::Larger => choices.resize(true),
            Action::NormalSize => choices.use_normal_size(),
            _ => {}
        });
    }

    /// Does what changes files and returns false for everything else.
    fn change_files(&mut self, action: Action) -> bool {
        match action {
            Action::NewFolder => {
                if let Some(folder) = self.folder() {
                    self.open_dialog(NameDialog::new_folder(folder));
                }
            }
            Action::NewFolderWithSelection => {
                let files = self.tab().selected_paths();
                if let Some(folder) = self.folder() {
                    self.open_dialog(NameDialog::folder_for(folder, files));
                }
            }
            Action::NewDocument(index) => {
                let template = self.templates.get(index).cloned();
                if let (Some(folder), Some(template)) = (self.folder(), template) {
                    self.open_dialog(NameDialog::new_document(folder, template));
                }
            }
            Action::Compress => self.compress_selected(),
            Action::LookInside => self.look_inside_selected(),
            Action::ExtractTo => {
                let archives = self.tab().selected_paths();
                self.ask_where(Elsewhere::Unpack(archives, None));
            }
            Action::MoveTo | Action::CopyTo => {
                let files = self.tab().selected_paths();
                let is_cut = action == Action::MoveTo;
                self.ask_where(Elsewhere::Transfer(CopiedFiles { files, is_cut }));
            }
            Action::Rename => self.rename_selected(),
            Action::LinkSelected => {
                let files = self.tab().selected_paths();
                if let Some(to) = self.folder().filter(|_| !files.is_empty()) {
                    self.start(Task::Link { files, to }, Direction::New);
                }
            }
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
                    self.asking = Some(Asking::EmptyTrash(items));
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
            _ => return false,
        }
        true
    }

    /// Goes somewhere else and returns false for all other actions.
    fn navigate(&mut self, action: Action, ui: &mut Ui) -> bool {
        match action {
            Action::Open => self.open_selected(false),
            Action::OpenInTab => self.open_selected(true),
            Action::OpenInWindow => self.open_in_windows(),
            Action::OpenWith | Action::OpenFolderWith => {
                let files = if action == Action::OpenWith {
                    self.tab().selected_paths()
                } else {
                    self.folder().into_iter().collect()
                };
                if let Some(dialog) = OpenWith::new(files, &FileApps::load()) {
                    self.open_dialog(dialog);
                }
            }
            Action::RunProgram => self.run_program(),
            Action::OpenTerminal => {
                let only = self.tab().only_selected().filter(|entry| entry.is_folder());
                let folder = only.map(|entry| entry.path.clone()).or_else(|| self.folder());
                self.report(folder.map_or(Ok(()), |folder| launch::open_terminal(&folder)));
            }
            Action::NewWindow => {
                let result = launch::open_window(self.tab().location.folder());
                self.report(result);
            }
            Action::TypePath => self.type_path(ui),
            Action::Back => self.tab().go_back(),
            Action::Forward => self.tab().go_forward(),
            Action::Up => self.tab().go_up(),
            Action::Home => {
                if let Some(home) = std::env::home_dir() {
                    self.tab().go_to(Location::Folder(home));
                }
            }
            Action::Reload => {
                self.list_places();
                self.network.look_again();
                self.tab().reload();
            }
            Action::ShowInFolder => self.show_in_folder(),
            Action::Search => self.toggle_search(ui),
            Action::Narrow(narrowing) => {
                self.tab().change_search(|query| query.narrow(narrowing));
                chrome::focus_search(ui);
            }
            Action::SearchEverywhere => {
                self.act(Action::Home, ui);
                if self.tab().search.is_none() {
                    self.toggle_search(ui);
                }
            }
            _ => return false,
        }
        true
    }

    fn open_sheet(&mut self, action: Action) {
        match action {
            Action::Captions => self.open_dialog(Captions::new(self.choices.clone())),
            Action::VisibleColumns => {
                let location = &self.tabs[self.selected].location;
                let look = self.looks.of(location);
                let columns = self.choices.columns_for(&look).clone();
                let reach = match Columns::usual_in(location) {
                    Some(_) => ColumnReach::ThisPlace,
                    None if look.columns.is_some() => ColumnReach::ThisFolder,
                    None => ColumnReach::Everywhere,
                };
                self.open_dialog(VisibleColumns::new(columns, reach));
            }
            Action::Preferences => self.open_dialog(Preferences::new(self.choices.clone())),
            Action::Shortcuts => self.open_dialog(ShortcutSheet::default()),
            Action::About => self.open_dialog(AboutSheet::default()),
            Action::Properties => {
                let entries: Vec<Entry> = self.tab().selection().into_iter().cloned().collect();
                if entries.is_empty() {
                    self.show_folder_properties();
                } else {
                    self.show_properties(entries);
                }
            }
            Action::FolderProperties => self.show_folder_properties(),
            _ => {}
        }
    }

    pub(super) fn act(&mut self, action: Action, ui: &mut Ui) {
        ui.refresh();
        if self.change_files(action) || self.navigate(action, ui) {
            return;
        }
        match action {
            Action::Cut => self.copy(ui, true),
            Action::Copy => self.copy(ui, false),
            Action::Paste | Action::PasteLinks => {
                self.pastes_links = action == Action::PasteLinks;
                ui.request(Request::PasteFiles);
            }
            Action::CopyLocation => self.copy_location(ui),
            Action::Email => {
                let files = self.tab().selected_paths();
                self.report(launch::send_mail(&files));
            }
            Action::SetBackground => {
                let picture = self.tab().only_selected().map(|entry| entry.path.clone());
                self.report(picture.map_or(Ok(()), |picture| set_background(&picture)));
            }
            Action::SelectAll => self.tab().select_all(),
            Action::SelectOthers => self.tab().select_others(),
            Action::Star(has_star) => {
                let files = self.tab().selected_paths();
                self.star(&files, has_star);
            }
            Action::StarFolder(has_star) => {
                let folder: Vec<PathBuf> = self.folder().into_iter().collect();
                self.star(&folder, has_star);
            }
            Action::ToggleBookmark => self.toggle_bookmark(),
            Action::ShowMenu => self.open_menu_below(MenuKind::Main, self.main_button),
            Action::ShowFileMenu => self.open_file_menu(ui),
            Action::Place(action) => {
                if let Some(index) = self.menu_place {
                    self.act_on_place(action, index);
                }
            }
            Action::NewTab
            | Action::CloseTab
            | Action::NextTab
            | Action::PreviousTab
            | Action::MoveTabRight
            | Action::MoveTabLeft
            | Action::ReopenTab => self.change_tab(action),
            Action::SortBy(by, is_reversed) => self.sort(Order { by, is_reversed }),
            Action::ShowHidden
            | Action::ToggleView
            | Action::Icons
            | Action::List
            | Action::Smaller
            | Action::Larger
            | Action::NormalSize => self.change_view(action),
            _ => self.open_sheet(action),
        }
    }
}

/// Returns the address of a place that a new window understands.
pub fn address(location: &Location) -> String {
    match location {
        Location::Folder(folder) => file_uri(folder),
        Location::Recent => "recent:///".to_owned(),
        Location::Starred => "starred:///".to_owned(),
        Location::Network => "network:///".to_owned(),
        Location::Trash => "trash:///".to_owned(),
    }
}

/// Returns whether a file is a program that people start by themselves.
pub fn is_runnable(entry: &Entry) -> bool {
    const PEEK_BYTES: usize = 2;
    let is_script = || {
        use std::io::Read;
        let mut start = [0; PEEK_BYTES];
        let mut file = fs::File::open(&entry.path)?;
        file.read_exact(&mut start).map(|()| start == *b"#!")
    };
    crate::permissions::is_program(entry.mode) && !entry.is_folder() && is_script().unwrap_or(false)
}

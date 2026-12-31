//! The window in which the user chooses files.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use rlibadwaita::widgets::{
    Answer, ButtonKind, FieldEvent, HeaderBar, Menu, MenuItem, Question, ScrollArea, Style, StyleWatch, TextField,
    Thumbnails, button, disabled_button, flat_button,
};
use rtk::{
    Color, Rect,
    uri::file_uri,
    window::{App, Id, Keysym, Modifiers, Ui, Waker},
};

use super::{ChooserAnswer, ChooserRequest, Purpose};
use crate::{
    choices::Choices,
    chrome::{self, PathEvent, PlaceEvent},
    dialogs::{self, FileDialog, NameDialog},
    drives::DriveList,
    entry::TimeStyle,
    files,
    filter::Shown,
    folder_looks::FolderLook,
    loader::FolderWatch,
    places::{Location, Place, places},
    servers::ServerList,
    tab::Tab,
    view::{self, ViewEvent, ViewKind},
};

const BAR_HEIGHT: f32 = 36.0;
const PADDING: f32 = 10.0;
const BUTTON_PADDING: f32 = 18.0;
const MIN_BUTTON_WIDTH: f32 = 92.0;
const NAME_FIELD: &str = "chooser-name";

/// Something the user can set besides the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Setting {
    /// The menu of the folder.
    View,
    /// How the hits of a search are narrowed down.
    Search,
    Filter,
    /// The place in the list of choices.
    Choice(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Cancel,
    Accept,
}

pub struct ChooserWindow {
    request: ChooserRequest,
    style: StyleWatch,
    tab: Tab,
    places: Vec<Place>,
    drives: DriveList,
    servers: ServerList,
    places_scroll: ScrollArea,
    watch: FolderWatch,
    thumbnails: Thumbnails,
    /// What the user chose for the file manager, which this window changes only for itself.
    choices: Choices,
    search: TextField,
    name: TextField,
    /// The file whose name was put into the field last.
    named_after: Option<PathBuf>,
    menu: Menu<Setting>,
    new_folder: Option<NameDialog>,
    /// The file that would be replaced.
    replacing: Option<PathBuf>,
    problem: String,
    is_new: bool,
    is_done: bool,
    /// Whether the program no longer waits for files.
    is_withdrawn: Arc<AtomicBool>,
}

/// Lists the folders to start from, without what cannot be used for a file.
fn usable_places(drives: &DriveList, servers: &ServerList) -> Vec<Place> {
    let mut places = places(drives.all(), servers.all());
    let is_usable = |place: &Place| {
        let location = place.location.as_ref();
        !matches!(location, Some(Location::Trash | Location::Starred | Location::Network))
    };
    places.retain(is_usable);
    for place in places.iter_mut().filter(|place| place.location.is_some()) {
        // Removing a disk belongs in the file manager.
        place.device = None;
    }
    places
}

/// Returns the shown files of a request.
fn shown_files(request: &ChooserRequest) -> Shown {
    match request.purpose {
        Purpose::OpenFolders | Purpose::SaveFiles(_) => Shown::Folders,
        Purpose::OpenFiles | Purpose::SaveFile => {
            let filter = request.filters.get(request.filter).cloned();
            filter.map_or(Shown::Everything, Shown::Matching)
        }
    }
}

fn start_folder(request: &ChooserRequest) -> PathBuf {
    let wanted = request.folder.clone().filter(|folder| folder.is_dir());
    wanted.or_else(std::env::home_dir).unwrap_or_else(|| PathBuf::from("/"))
}

impl ChooserWindow {
    pub fn new(
        request: ChooserRequest,
        waker: Waker,
        wait_for_end: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        let mut choices = Choices::load();
        // A name the user types belongs to the folder that is open, not to one inside the list.
        choices.has_tree &= matches!(request.purpose, Purpose::OpenFiles | Purpose::OpenFolders);
        let mut tab = Tab::new(
            Location::Folder(start_folder(&request)),
            choices.effort(),
            waker.clone(),
        );
        tab.takes_one = !request.takes_many;
        tab.takes_drops = false;
        tab.shown = shown_files(&request);
        let mut name = TextField::new(request.name.clone());
        // The ending stays when the user types another name.
        let stem = Path::new(&request.name).file_stem().map_or(0, |stem| stem.len());
        name.select(0, stem);
        let drives = DriveList::start(waker.clone());
        let servers = ServerList::start(waker.clone());
        let is_withdrawn = Arc::new(AtomicBool::new(false));
        let (withdrawn, end_waker) = (is_withdrawn.clone(), waker.clone());
        thread::Builder::new().name("request".to_owned()).spawn(move || {
            wait_for_end();
            withdrawn.store(true, Ordering::Release);
            end_waker.wake();
        })?;
        Ok(Self {
            request,
            style: StyleWatch::start(waker.clone()),
            tab,
            places: usable_places(&drives, &servers),
            drives,
            servers,
            places_scroll: ScrollArea::default(),
            watch: FolderWatch::start(waker.clone())?,
            thumbnails: Thumbnails::start(waker)?,
            choices,
            search: TextField::default(),
            name,
            named_after: None,
            menu: Menu::default(),
            new_folder: None,
            replacing: None,
            problem: String::new(),
            is_new: true,
            is_done: false,
            is_withdrawn,
        })
    }

    fn has_name(&self) -> bool {
        self.request.purpose == Purpose::SaveFile
    }

    fn folder(&self) -> &Path {
        self.tab.location.folder().unwrap_or(Path::new("/"))
    }

    fn finish(&mut self, paths: &[PathBuf]) {
        let filter = self.request.filters.get(self.request.filter).cloned();
        let choices = self.request.choices.iter();
        let answer = ChooserAnswer {
            uris: paths.iter().map(|path| file_uri(path)).collect(),
            filter,
            choices: choices
                .map(|choice| (choice.id.clone(), choice.selected.clone()))
                .collect(),
        };
        match serde_json::to_string(&answer) {
            Ok(text) => println!("{text}"),
            Err(error) => tracing::error!(%error, "Could not hand over the files"),
        }
        self.is_done = true;
    }

    fn accept(&mut self) {
        self.problem.clear();
        match self.request.purpose.clone() {
            Purpose::OpenFiles => self.accept_files(),
            Purpose::OpenFolders => {
                let mut folders = self.tab.selected_paths();
                if folders.is_empty() {
                    folders.push(self.folder().to_owned());
                }
                self.finish(&folders);
            }
            Purpose::SaveFile => self.accept_name(),
            Purpose::SaveFiles(names) => {
                let folder = match self.tab.only_selected() {
                    Some(entry) => entry.path.clone(),
                    None => self.folder().to_owned(),
                };
                let paths: Vec<PathBuf> = names.iter().map(|name| files::free_path(&folder, name)).collect();
                self.finish(&paths);
            }
        }
    }

    fn accept_files(&mut self) {
        if let Some(folder) = self.selected_folder() {
            self.tab.go_to(Location::Folder(folder));
            return;
        }
        let selection = self.tab.selection();
        let files = selection.iter().filter(|entry| !entry.is_folder());
        let files: Vec<PathBuf> = files.map(|entry| entry.path.clone()).collect();
        if !files.is_empty() {
            self.finish(&files);
        }
    }

    fn selected_folder(&self) -> Option<PathBuf> {
        let entry = self.tab.only_selected().filter(|entry| entry.is_folder());
        entry.map(|entry| entry.path.clone())
    }

    fn accept_name(&mut self) {
        let name = self.name.text().trim().to_owned();
        if name.is_empty() {
            return;
        }
        // The user can type a whole path as well as a name.
        let path = self.folder().join(&name);
        let has_folder = path.parent().is_some_and(Path::is_dir);
        if path.is_dir() {
            self.tab.go_to(Location::Folder(path));
            self.name.set_text("");
        } else if !has_folder || path.file_name().is_none() {
            "There is no such folder.".clone_into(&mut self.problem);
        } else if fs::symlink_metadata(&path).is_ok() {
            self.replacing = Some(path);
        } else {
            self.finish(&[path]);
        }
    }

    fn can_accept(&self) -> bool {
        match self.request.purpose {
            Purpose::OpenFiles => !self.tab.selection().is_empty(),
            Purpose::OpenFolders | Purpose::SaveFiles(_) => true,
            Purpose::SaveFile => !self.name.text().trim().is_empty(),
        }
    }

    fn follow_keys(&mut self, ui: &mut Ui) {
        if chrome::is_typing_search(ui, &self.tab) || ui.has_focus(Id::new(NAME_FIELD)) {
            return;
        }
        let steps: &[(_, _, fn(&mut Tab))] = &[
            (Modifiers::ALT, Keysym::Left, Tab::go_back),
            (Modifiers::ALT, Keysym::Right, Tab::go_forward),
            (Modifiers::NONE, Keysym::XF86_Back, Tab::go_back),
            (Modifiers::NONE, Keysym::XF86_Forward, Tab::go_forward),
            (Modifiers::ALT, Keysym::Up, Tab::go_up),
            (Modifiers::NONE, Keysym::BackSpace, Tab::go_up),
            (Modifiers::NONE, Keysym::F5, Tab::reload),
            (Modifiers::CTRL, Keysym::a, Tab::select_all),
        ];
        for &(modifiers, key, step) in steps {
            if ui.shortcut(modifiers, key) {
                step(&mut self.tab);
                ui.refresh();
            }
        }
        if ui.shortcut(Modifiers::CTRL, Keysym::h) {
            self.choices.shows_hidden = !self.choices.shows_hidden;
            self.tab
                .arrange(self.choices.arrangement(&FolderLook::usual_in(&self.tab.location)));
        }
        if ui.shortcut(Modifiers::CTRL, Keysym::f) {
            chrome::toggle_search(ui, &mut self.tab, &mut self.search);
        }
        if ui.shortcut(Modifiers::CTRL_SHIFT, Keysym::n) {
            self.new_folder = Some(NameDialog::new_folder(self.folder().to_owned()));
        }
        if let Some(letters) = ui.take_typed_text() {
            chrome::search_typed(ui, &mut self.tab, &mut self.search, &letters);
        }
    }

    fn header(&mut self, ui: &mut Ui, style: &Style, area: Rect) -> Rect {
        let (mut header, rest) = HeaderBar::new(ui, style, area, true);
        chrome::step_buttons(ui, style, &mut header, &mut self.tab);
        if header
            .end_button(ui, style, "new-folder", "folder-new-symbolic")
            .is_clicked
        {
            self.new_folder = Some(NameDialog::new_folder(self.folder().to_owned()));
            ui.refresh();
        }
        let (symbol, other) = match self.choices.view {
            ViewKind::Icons => ("view-list-symbolic", ViewKind::List),
            ViewKind::List => ("view-grid-symbolic", ViewKind::Icons),
        };
        if header.end_button(ui, style, "view", symbol).is_clicked {
            self.choices.view = other;
            ui.refresh();
        }
        let is_searching = self.tab.search.is_some();
        let place = header.place_end(HeaderBar::BUTTON_SIZE);
        if chrome::search_button(ui, style, place, is_searching) {
            chrome::toggle_search(ui, &mut self.tab, &mut self.search);
            ui.refresh();
        }
        let place = header.free_area();
        match chrome::path_or_search(ui, style, place, &mut self.tab, &mut self.search) {
            Some(PathEvent::Menu(button)) => self.menu.open_below(Setting::View, button),
            Some(PathEvent::Filters(button)) => self.menu.open_below(Setting::Search, button),
            Some(PathEvent::Type) | None => {}
        }
        header.move_window(ui);
        rest
    }

    /// Lists what can be set, with the text on its button.
    fn settings(&self) -> Vec<(Setting, String)> {
        // The filter is beside the last button if there is no name in its place.
        let filter = self
            .request
            .filters
            .get(self.request.filter)
            .filter(|_| self.has_name());
        let filter = filter.map(|filter| (Setting::Filter, filter.name.clone()));
        let choices = self.request.choices.iter().enumerate();
        let choices = choices.map(|(index, choice)| {
            let text = format!("{}: {}", choice.label, choice.value_name());
            (Setting::Choice(index), text)
        });
        filter.into_iter().chain(choices).collect()
    }

    /// Draws the bars at the bottom of an area and returns the rest with what the user decided.
    fn bottom(&mut self, ui: &mut Ui, style: &Style, area: Rect) -> (Rect, Option<Decision>) {
        let (above, bar) = area.split_top(area.height - BAR_HEIGHT - PADDING * 2.0);
        ui.canvas.fill(bar, style.palette.header_bar);
        let bar = bar.inset(PADDING);
        let label = self.request.accept_label.clone();
        let needed = ui.text.measure(&label, style.bold()).width + BUTTON_PADDING * 2.0;
        let accept_width = needed.max(MIN_BUTTON_WIDTH);
        let accept_place = Rect::new(bar.right() - accept_width, bar.y, accept_width, bar.height);
        let accept = Id::new("chooser-accept");
        let kind = ButtonKind::Suggested;
        let mut decision = None;
        if !self.can_accept() {
            disabled_button(ui, style, accept, accept_place, &label, kind);
        } else if button(ui, style, accept, accept_place, &label, kind).is_clicked {
            decision = Some(Decision::Accept);
        }
        let place = Rect::new(bar.x, bar.y, accept_place.x - PADDING - bar.x, bar.height);
        if self.has_name() {
            match self.name.show(ui, style, Id::new(NAME_FIELD), place, "Name") {
                Some(FieldEvent::Submitted) => decision = Some(Decision::Accept),
                Some(FieldEvent::Dismissed) => decision = Some(Decision::Cancel),
                Some(FieldEvent::Changed) => self.problem.clear(),
                None => {}
            }
        } else if let Some(filter) = self.request.filters.get(self.request.filter) {
            let name = filter.name.clone();
            self.filter_button(ui, style, place, &name);
        }
        let above = self.setting_buttons(ui, style, above);
        if !self.problem.is_empty() {
            chrome::status(ui, style, above, &self.problem);
        }
        (above, decision)
    }

    /// Draws the button with the list of filters at the start of an area.
    fn filter_button(&mut self, ui: &mut Ui, style: &Style, area: Rect, name: &str) {
        const ARROW_WIDTH: f32 = 30.0;
        const EDGE: f32 = 12.0;
        let text_width = ui.text.measure(name, style.bold()).width.ceil();
        let (place, _) = area.split_left((text_width + EDGE + ARROW_WIDTH).min(area.width));
        let response = flat_button(ui, style, Id::new(Setting::Filter), place, name, false);
        let (text, arrow) = place.split_left(place.width - ARROW_WIDTH);
        let text = Rect::new(text.x + EDGE, text.y, text.width - EDGE, text.height);
        ui.text.draw(ui.canvas, name, text, style.bold());
        style.symbol(ui, "pan-down-symbolic", arrow, style.palette.text);
        if response.is_clicked {
            self.use_setting(Setting::Filter, place);
            self.focus_files(ui);
        }
    }

    /// Leaves the button that was used, because the Enter key accepts the files.
    fn focus_files(&self, ui: &mut Ui) {
        ui.focus(Id::new(if self.has_name() { NAME_FIELD } else { "files" }));
        ui.refresh();
    }

    /// Draws the other questions in as many rows as they need and returns the rest of the area.
    fn setting_buttons(&mut self, ui: &mut Ui, style: &Style, area: Rect) -> Rect {
        let settings = self.settings();
        if settings.is_empty() {
            return area;
        }
        let right = area.right() - PADDING;
        let mut places = Vec::new();
        let (mut x, mut row) = (area.x + PADDING, 0);
        for (setting, text) in settings {
            let needed = ui.text.measure(&text, style.bold()).width + BUTTON_PADDING * 2.0;
            let width = needed.min(area.width - PADDING * 2.0);
            if x + width > right && x > area.x + PADDING {
                (x, row) = (area.x + PADDING, row + 1);
            }
            places.push((setting, text, x, row, width));
            x += width + PADDING;
        }
        let row_height = BAR_HEIGHT + PADDING;
        let (above, bar) = area.split_top(area.height - (row + 1) as f32 * row_height);
        ui.canvas.fill(bar, style.palette.header_bar);
        for (setting, text, x, row, width) in places {
            let place = Rect::new(x, bar.y + PADDING + row as f32 * row_height, width, BAR_HEIGHT);
            if button(ui, style, Id::new(setting), place, &text, ButtonKind::Normal).is_clicked {
                self.use_setting(setting, place);
                self.focus_files(ui);
            }
        }
        above
    }

    fn use_setting(&mut self, setting: Setting, place: Rect) {
        match setting {
            Setting::Choice(index) if self.request.choices[index].values.is_empty() => {
                self.request.choices[index].toggle();
            }
            _ => self.menu.toggle_below(setting, place),
        }
    }

    fn show_folder_menu(&mut self, ui: &mut Ui, style: &Style) {
        #[derive(Clone, Copy)]
        enum Action {
            NewFolder,
            Reload,
            ShowHidden,
        }
        let items = [
            MenuItem::new("New Folder…", "Shift+Ctrl+N", Action::NewFolder),
            MenuItem::new("Reload", "F5", Action::Reload),
            MenuItem::Line,
            MenuItem::new("Show Hidden Files", "Ctrl+H", Action::ShowHidden).check(self.choices.shows_hidden),
        ];
        match self.menu.show(ui, style, &items) {
            Some(Action::NewFolder) => self.new_folder = Some(NameDialog::new_folder(self.folder().to_owned())),
            Some(Action::Reload) => self.tab.reload(),
            Some(Action::ShowHidden) => {
                self.choices.shows_hidden = !self.choices.shows_hidden;
                self.tab
                    .arrange(self.choices.arrangement(&FolderLook::usual_in(&self.tab.location)));
            }
            None => {}
        }
    }

    fn show_search_menu(&mut self, ui: &mut Ui, style: &Style) {
        let query = self.tab.search.clone().unwrap_or_default();
        let items = chrome::filter_items(&query, |narrowing| narrowing);
        if let Some(narrowing) = self.menu.show(ui, style, &items) {
            self.tab.change_search(|query| query.narrow(narrowing));
            chrome::focus_search(ui);
        }
    }

    fn show_menu(&mut self, ui: &mut Ui, style: &Style) {
        let Some(setting) = self.menu.kind() else {
            return;
        };
        match setting {
            Setting::View => return self.show_folder_menu(ui, style),
            Setting::Search => return self.show_search_menu(ui, style),
            Setting::Filter | Setting::Choice(_) => {}
        }
        let names: Vec<String> = match setting {
            Setting::View | Setting::Search => Vec::new(),
            Setting::Filter => self.request.filters.iter().map(|filter| filter.name.clone()).collect(),
            Setting::Choice(index) => {
                let values = self.request.choices[index].values.iter();
                values.map(|(_, name)| name.clone()).collect()
            }
        };
        let items: Vec<MenuItem<usize>> = names
            .into_iter()
            .enumerate()
            .map(|(index, name)| MenuItem::new(name, "", index))
            .collect();
        let Some(chosen) = self.menu.show(ui, style, &items) else {
            return;
        };
        match setting {
            Setting::View | Setting::Search => {}
            Setting::Filter => {
                self.request.filter = chosen;
                self.tab.shown = shown_files(&self.request);
                self.tab
                    .arrange(self.choices.arrangement(&FolderLook::usual_in(&self.tab.location)));
            }
            Setting::Choice(index) => {
                let choice = &mut self.request.choices[index];
                choice.selected.clone_from(&choice.values[chosen].0);
            }
        }
    }

    /// Puts the name of a file into the field that the user just selected.
    fn follow_selection(&mut self, ui: &mut Ui) {
        let file = self.tab.only_selected().filter(|entry| !entry.is_folder());
        let path = file.map(|entry| entry.path.clone());
        if !self.has_name() || path == self.named_after {
            return;
        }
        if let Some(entry) = file {
            self.name.set_text(entry.name.clone());
        }
        self.named_after = path;
        ui.refresh();
    }

    fn content(&mut self, ui: &mut Ui, style: &Style) {
        if std::mem::take(&mut self.is_new) && self.has_name() {
            ui.focus(Id::new(NAME_FIELD));
        }
        self.follow_keys(ui);
        let mut area = ui.area;
        if area.width >= chrome::MIN_SIDEBAR_WINDOW {
            let (side, rest) = area.split_left(chrome::sidebar_width(area.width));
            area = rest;
            self.sidebar(ui, style, side);
        }
        let rest = self.header(ui, style, area);
        let (rest, mut decision) = self.bottom(ui, style, rest);
        let look = view::Look {
            kind: self.choices.view,
            icon_px: self.choices.icon_px(self.choices.view),
            order: self.choices.order,
            starred: &[],
            captions: &self.choices.captions,
            columns: &self.choices.columns,
            times: TimeStyle {
                is_clock_24h: false,
                is_exact: self.choices.has_exact_times,
            },
            opens_with_one_click: false,
            has_thumbnails: self.choices.thumbnails.covers(self.tab.is_far),
        };
        let event = view::show(ui, style, rest, &mut self.tab, &look, &mut self.thumbnails).event;
        match event {
            Some(ViewEvent::Open) => self.open_selected(),
            Some(ViewEvent::Sort(by)) => {
                self.choices.order.choose(by);
                self.tab
                    .arrange(self.choices.arrangement(&FolderLook::usual_in(&self.tab.location)));
            }
            Some(ViewEvent::Toggle(ref folder)) => self.tab.toggle_folder(folder.clone()),
            Some(ViewEvent::Rested(ref folder)) => self.tab.go_to(folder.clone()),
            Some(ViewEvent::FileMenu(_) | ViewEvent::FolderMenu(_) | ViewEvent::Dropped(..) | ViewEvent::Star(_))
            | None => {}
        }
        if event.is_some() {
            ui.refresh();
        }
        self.follow_selection(ui);
        if ui.shortcut(Modifiers::NONE, Keysym::Return) || ui.shortcut(Modifiers::NONE, Keysym::KP_Enter) {
            decision = Some(Decision::Accept);
        }
        if ui.shortcut(Modifiers::NONE, Keysym::Escape) {
            decision = Some(Decision::Cancel);
        }
        match decision {
            Some(Decision::Accept) => self.accept(),
            Some(Decision::Cancel) => self.is_done = true,
            None => return,
        }
        ui.refresh();
    }

    /// Reacts to a double click, which always goes into folders.
    fn open_selected(&mut self) {
        if let Some(folder) = self.selected_folder() {
            self.tab.go_to(Location::Folder(folder));
        } else if self.request.purpose == Purpose::OpenFiles {
            self.accept();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, style: &Style, area: Rect) {
        ui.canvas.fill(area, style.palette.sidebar);
        let (header, list) = HeaderBar::new(ui, style, area, false);
        let current = &self.tab.location;
        let event = chrome::sidebar(ui, style, list, &mut self.places_scroll, &self.places, current);
        header.finish(ui, style, &self.request.title, None);
        match event {
            Some(PlaceEvent::Go(location)) => self.tab.go_to(location),
            Some(PlaceEvent::OpenDrive(drive)) => self.drives.open(drive),
            Some(PlaceEvent::Eject(_) | PlaceEvent::Connect(_) | PlaceEvent::Dropped(..) | PlaceEvent::Menu(..))
            | None => return,
        }
        ui.refresh();
    }

    fn follow_drives(&mut self) {
        let has_servers_changed = self.servers.has_changed();
        if self.drives.has_changed() || has_servers_changed {
            self.places = usable_places(&self.drives, &self.servers);
        }
        if let Some(folder) = self.drives.take_opened() {
            self.tab.go_to(Location::Folder(folder));
        }
        if let Some(problem) = self.drives.take_problem() {
            self.problem = problem;
        }
    }

    fn show_new_folder(&mut self, ui: &mut Ui, style: &Style) {
        let Some(decision) = self.new_folder.as_mut().and_then(|dialog| dialog.show(ui, style)) else {
            return;
        };
        self.new_folder = None;
        ui.focus(Id::new("files"));
        ui.refresh();
        let dialogs::Decision::Named(_, path) = decision else {
            return;
        };
        match fs::create_dir(&path) {
            Ok(()) => self.tab.go_to(Location::Folder(path)),
            Err(error) => self.problem = format!("This folder cannot be made: {}.", files::reason(&error)),
        }
    }

    fn ask_to_replace(&mut self, ui: &mut Ui, style: &Style) {
        let Some(path) = self.replacing.clone() else {
            return;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let body = format!("There is a file “{name}” already. Its content will be lost.");
        let answer = |label, kind, action| Answer { label, kind, action };
        let question = Question {
            title: "Replace File?",
            body: &body,
            answers: &[
                answer("Cancel", ButtonKind::Normal, Decision::Cancel),
                answer("Replace", ButtonKind::Destructive, Decision::Accept),
            ],
        };
        let Some(decision) = question.show(ui, style) else {
            return;
        };
        self.replacing = None;
        if decision == Decision::Accept {
            self.finish(&[path]);
        }
        ui.refresh();
    }
}

impl App for ChooserWindow {
    fn title(&self) -> String {
        self.request.title.clone()
    }

    fn background(&self) -> Color {
        self.style.style().palette.view
    }

    fn show(&mut self, ui: &mut Ui) {
        let style = self.style.style();
        self.thumbnails.update();
        if self.watch.take_change() {
            self.places = usable_places(&self.drives, &self.servers);
            self.tab.reload();
        }
        self.follow_drives();
        self.tab
            .update(self.choices.arrangement(&FolderLook::usual_in(&self.tab.location)));
        let is_covered = self.menu.is_open() || self.new_folder.is_some() || self.replacing.is_some();
        ui.covered(is_covered, |ui| self.content(ui, &style));
        self.show_menu(ui, &style);
        self.show_new_folder(ui, &style);
        self.ask_to_replace(ui, &style);
        self.watch.watch(&self.tab.shown_folders());
    }

    fn is_running(&mut self) -> bool {
        !self.is_done && !self.is_withdrawn.load(Ordering::Acquire)
    }
}

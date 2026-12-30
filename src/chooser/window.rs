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
    Thumbnails, button, symbol_button,
};
use rtk::{
    Color, Rect,
    uri::file_uri,
    window::{App, Id, Keysym, Modifiers, Ui, Waker},
};

use super::{ChooserAnswer, ChooserRequest, Purpose};
use crate::{
    chrome::{self, PlaceEvent},
    drives::DriveList,
    entry::Order,
    files,
    filter::Shown,
    loader::FolderWatch,
    name_dialog::{NameDialog, NameEvent},
    places::{Location, Place, places},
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
    places_scroll: ScrollArea,
    watch: FolderWatch,
    thumbnails: Thumbnails,
    view: ViewKind,
    order: Order,
    shows_hidden: bool,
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
fn usable_places(drives: &DriveList) -> Vec<Place> {
    let mut places = places(drives.all());
    places.retain(|place| !matches!(place.location, Some(Location::Trash | Location::Starred)));
    for place in places.iter_mut().filter(|place| place.location.is_some()) {
        // Removing a disk belongs in the file manager.
        place.drive = None;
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
        let mut tab = Tab::new(Location::Folder(start_folder(&request)), waker.clone());
        tab.takes_one = !request.takes_many;
        tab.takes_drops = false;
        tab.shown = shown_files(&request);
        let mut name = TextField::new(request.name.clone());
        // The ending stays when the user types another name.
        let stem = Path::new(&request.name).file_stem().map_or(0, |stem| stem.len());
        name.select(0, stem);
        let drives = DriveList::start(waker.clone());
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
            places: usable_places(&drives),
            drives,
            places_scroll: ScrollArea::default(),
            watch: FolderWatch::start(waker.clone())?,
            thumbnails: Thumbnails::start(waker)?,
            view: ViewKind::List,
            order: Order::default(),
            shows_hidden: false,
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
        let steps: [(_, _, fn(&mut Tab)); 6] = [
            (Modifiers::ALT, Keysym::Left, Tab::go_back),
            (Modifiers::ALT, Keysym::Right, Tab::go_forward),
            (Modifiers::ALT, Keysym::Up, Tab::go_up),
            (Modifiers::NONE, Keysym::BackSpace, Tab::go_up),
            (Modifiers::NONE, Keysym::F5, Tab::reload),
            (Modifiers::CTRL, Keysym::a, Tab::select_all),
        ];
        for (modifiers, key, step) in steps {
            if ui.shortcut(modifiers, key) {
                step(&mut self.tab);
                ui.refresh();
            }
        }
        if ui.shortcut(Modifiers::CTRL, Keysym::h) {
            self.shows_hidden = !self.shows_hidden;
            self.tab.arrange(self.order, self.shows_hidden);
        }
        if ui.shortcut(Modifiers::CTRL, Keysym::f) {
            chrome::toggle_search(ui, &mut self.tab, &mut self.search);
        }
        if ui.shortcut(Modifiers::CTRL_SHIFT, Keysym::n) {
            self.new_folder = Some(NameDialog::new_folder(self.folder().to_owned()));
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
        let (symbol, other) = match self.view {
            ViewKind::Icons => ("view-list-symbolic", ViewKind::List),
            ViewKind::List => ("view-grid-symbolic", ViewKind::Icons),
        };
        if header.end_button(ui, style, "view", symbol).is_clicked {
            self.view = other;
            ui.refresh();
        }
        let is_searching = self.tab.search.is_some();
        let place = header.place_end(HeaderBar::BUTTON_SIZE);
        if symbol_button(ui, style, Id::new("find"), place, "edit-find-symbolic", is_searching).is_clicked {
            chrome::toggle_search(ui, &mut self.tab, &mut self.search);
            ui.refresh();
        }
        chrome::path_or_search(ui, style, header.free_area(), &mut self.tab, &mut self.search);
        header.move_window(ui);
        rest
    }

    /// Lists what can be set, with the text on its button.
    fn settings(&self) -> Vec<(Setting, String)> {
        let filter = self.request.filters.get(self.request.filter);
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
        let mut width = |text: &str| {
            let needed = ui.text.measure(text, style.bold()).width + BUTTON_PADDING * 2.0;
            needed.max(MIN_BUTTON_WIDTH)
        };
        let (accept_width, cancel_width) = (width(&label), width("Cancel"));
        let accept_place = Rect::new(bar.right() - accept_width, bar.y, accept_width, bar.height);
        let cancel_place = Rect::new(accept_place.x - PADDING - cancel_width, bar.y, cancel_width, bar.height);
        let kind = if self.can_accept() {
            ButtonKind::Suggested
        } else {
            ButtonKind::Normal
        };
        let mut decision = None;
        let cancel = button(
            ui,
            style,
            Id::new("chooser-cancel"),
            cancel_place,
            "Cancel",
            ButtonKind::Normal,
        );
        if cancel.is_clicked {
            decision = Some(Decision::Cancel);
        }
        if button(ui, style, Id::new("chooser-accept"), accept_place, &label, kind).is_clicked {
            decision = Some(Decision::Accept);
        }
        let place = Rect::new(bar.x, bar.y, cancel_place.x - PADDING - bar.x, bar.height);
        if self.has_name() {
            match self.name.show(ui, style, Id::new(NAME_FIELD), place, "Name") {
                Some(FieldEvent::Submitted) => decision = Some(Decision::Accept),
                Some(FieldEvent::Dismissed) => decision = Some(Decision::Cancel),
                Some(FieldEvent::Changed) => self.problem.clear(),
                None => {}
            }
        }
        let above = self.setting_buttons(ui, style, above);
        if !self.problem.is_empty() {
            chrome::status(ui, style, above, &self.problem);
        }
        (above, decision)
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
                // The Enter key accepts the files again and does not press this button.
                ui.focus(Id::new(if self.has_name() { NAME_FIELD } else { "files" }));
                ui.refresh();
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

    fn show_menu(&mut self, ui: &mut Ui, style: &Style) {
        let Some(setting) = self.menu.kind() else {
            return;
        };
        let names: Vec<String> = match setting {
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
            Setting::Filter => {
                self.request.filter = chosen;
                self.tab.shown = shown_files(&self.request);
                self.tab.arrange(self.order, self.shows_hidden);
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
            let (side, rest) = area.split_left(chrome::SIDEBAR_WIDTH);
            area = rest;
            self.sidebar(ui, style, side);
        }
        let rest = self.header(ui, style, area);
        let (rest, mut decision) = self.bottom(ui, style, rest);
        let look = view::Look {
            kind: self.view,
            order: self.order,
            starred: &[],
        };
        let event = view::show(ui, style, rest, &mut self.tab, look, &mut self.thumbnails);
        match event {
            Some(ViewEvent::Open) => self.open_selected(),
            Some(ViewEvent::Sort(by)) => {
                self.order.choose(by);
                self.tab.arrange(self.order, self.shows_hidden);
            }
            Some(ViewEvent::FileMenu(_) | ViewEvent::FolderMenu(_) | ViewEvent::Dropped(..)) | None => {}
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
            Some(PlaceEvent::Eject(_) | PlaceEvent::Dropped(..)) | None => return,
        }
        ui.refresh();
    }

    fn follow_drives(&mut self) {
        if self.drives.has_changed() {
            self.places = usable_places(&self.drives);
        }
        if let Some(folder) = self.drives.take_opened() {
            self.tab.go_to(Location::Folder(folder));
        }
        if let Some(problem) = self.drives.take_problem() {
            self.problem = problem;
        }
    }

    fn show_new_folder(&mut self, ui: &mut Ui, style: &Style) {
        let Some(event) = self.new_folder.as_mut().and_then(|dialog| dialog.show(ui, style)) else {
            return;
        };
        self.new_folder = None;
        ui.focus(Id::new("files"));
        ui.refresh();
        let NameEvent::Chosen(path) = event else {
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
            self.places = usable_places(&self.drives);
            self.tab.reload();
        }
        self.follow_drives();
        self.tab.update(self.order, self.shows_hidden);
        let is_covered = self.menu.is_open() || self.new_folder.is_some() || self.replacing.is_some();
        ui.covered(is_covered, |ui| self.content(ui, &style));
        self.show_menu(ui, &style);
        self.show_new_folder(ui, &style);
        self.ask_to_replace(ui, &style);
        self.watch.watch(Some(self.folder().to_owned()));
    }

    fn is_running(&mut self) -> bool {
        !self.is_done && !self.is_withdrawn.load(Ordering::Acquire)
    }
}

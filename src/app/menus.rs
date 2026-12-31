//! What the menus of the window offer.

use rlibadwaita::widgets::{MenuItem, Style};
use rtk::{
    Point, Rect,
    file_apps::FileApps,
    window::{Id, Ui},
};

use super::{
    Files,
    actions::{Action, PlaceAction, is_runnable},
};
use crate::{
    archive::Format,
    chrome,
    columns::Column,
    entry::{Entry, Kind, items_text},
    launch,
    places::{Device, Location},
    templates,
    view::ViewKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    Main,
    View,
    File,
    Folder,
    /// The menu of a place on the side.
    Place,
    /// How the hits of a search are narrowed down.
    Filters,
}

type Items = Vec<MenuItem<Action>>;

/// What the menu of files has to find out before it opens.
#[derive(Debug, Default)]
pub struct Offer {
    /// The name of the program that opens the selected files.
    opener: Option<String>,
    can_mail: bool,
    is_runnable: bool,
}

const SORTINGS: [(&str, Column, bool); 6] = [
    ("A-Z", Column::Name, false),
    ("Z-A", Column::Name, true),
    ("Last Modified", Column::Modified, false),
    ("First Modified", Column::Modified, true),
    ("Size", Column::Size, false),
    ("Type", Column::Kind, false),
];

fn is_archive(entry: &Entry) -> bool {
    !entry.is_folder() && Format::of(&entry.path).is_some()
}

impl Files {
    fn offer(&self) -> Offer {
        let selection = self.tabs[self.selected].selection();
        let file_apps = FileApps::load();
        let mut openers = selection.iter().map(|entry| {
            let kind = file_apps.kind_of(&entry.path);
            file_apps.for_kind(&kind).first().map(|app| app.name.clone())
        });
        let first = openers.next().flatten();
        let is_shared = openers.all(|opener| opener == first);
        Offer {
            opener: first.filter(|_| is_shared),
            can_mail: launch::can_mail(&file_apps),
            is_runnable: matches!(selection[..], [only] if is_runnable(only)),
        }
    }

    pub(super) fn open_menu(&mut self, kind: MenuKind, at: Point) {
        self.prepare_menu(kind);
        self.menu.open(kind, at);
    }

    pub(super) fn open_menu_below(&mut self, kind: MenuKind, button: Rect) {
        self.prepare_menu(kind);
        self.menu.open_below(kind, button);
    }

    fn prepare_menu(&mut self, kind: MenuKind) {
        match kind {
            MenuKind::File => self.offer = self.offer(),
            MenuKind::Folder => self.templates = templates::all(),
            MenuKind::Main | MenuKind::View | MenuKind::Place | MenuKind::Filters => {}
        }
    }

    /// Opens the menu that belongs to the selection, for people who use the keyboard.
    pub(super) fn open_file_menu(&mut self, ui: &Ui) {
        let has_selection = !self.tab().selection().is_empty();
        let kind = if has_selection {
            MenuKind::File
        } else {
            MenuKind::Folder
        };
        let at = self.cursor_place.unwrap_or(ui.area).center();
        self.open_menu(kind, at);
    }

    pub(super) fn show_menu(&mut self, ui: &mut Ui, style: &Style) {
        let Some(kind) = self.menu.kind() else {
            return;
        };
        let items = self.menu_items(kind);
        if let Some(action) = self.menu.show(ui, style, &items) {
            // Menus are used with the pointer while the keyboard stays at the files.
            ui.focus(Id::new("files"));
            self.act(action, ui);
        }
    }

    fn menu_items(&self, kind: MenuKind) -> Items {
        let is_trash = self.tabs[self.selected].location == Location::Trash;
        match kind {
            MenuKind::Main => self.main_items(),
            MenuKind::View => self.view_items(),
            MenuKind::Place => self.place_items(),
            MenuKind::Folder if is_trash => vec![
                MenuItem::new("Empty Trash…", "", Action::EmptyTrash),
                MenuItem::new("Select All", "Ctrl+A", Action::SelectAll),
            ],
            MenuKind::Folder => self.folder_items(),
            MenuKind::File if is_trash => vec![
                MenuItem::new("Restore From Trash", "", Action::Restore),
                MenuItem::new("Delete From Trash…", "Delete", Action::Delete),
                MenuItem::Line,
                MenuItem::new("Properties", "Alt+Return", Action::Properties),
            ],
            MenuKind::File => self.file_items(),
            MenuKind::Filters => {
                let query = self.tabs[self.selected].search.clone().unwrap_or_default();
                chrome::filter_items(&query, Action::Narrow)
            }
        }
    }

    fn main_items(&self) -> Items {
        vec![
            MenuItem::new("New Window", "Ctrl+N", Action::NewWindow),
            MenuItem::new("New Tab", "Ctrl+T", Action::NewTab),
            MenuItem::new("Reopen Closed Tab", "Shift+Ctrl+T", Action::ReopenTab).enabled_if(!self.closed.is_empty()),
            MenuItem::Line,
            MenuItem::new("Undo", "Ctrl+Z", Action::Undo).enabled_if(!self.undo.is_empty()),
            MenuItem::new("Redo", "Shift+Ctrl+Z", Action::Redo).enabled_if(!self.redo.is_empty()),
            MenuItem::Line,
            MenuItem::new("Preferences", "Ctrl+,", Action::Preferences),
            MenuItem::new("Keyboard Shortcuts", "Ctrl+?", Action::Shortcuts),
            MenuItem::new("About Files", "", Action::About),
        ]
    }

    fn view_items(&self) -> Items {
        let choices = &self.choices;
        let order = self.order();
        let last = match choices.view {
            ViewKind::Icons => MenuItem::new("Captions…", "", Action::Captions),
            ViewKind::List => MenuItem::new("Visible Columns…", "", Action::VisibleColumns),
        };
        let mut items = vec![
            MenuItem::Steps {
                label: "Icon Size",
                less: choices.can_resize(false).then_some(Action::Smaller),
                more: choices.can_resize(true).then_some(Action::Larger),
            },
            MenuItem::Line,
            MenuItem::Heading("Sort"),
        ];
        let own = match self.tabs[self.selected].location {
            Location::Recent => Some(("Last Used", Column::Recency, false)),
            Location::Trash => Some(("Last Trashed", Column::TrashedOn, false)),
            Location::Folder(_) | Location::Starred | Location::Network => None,
        };
        items.extend(own.into_iter().chain(SORTINGS).map(|(label, by, is_reversed)| {
            let is_used = order.by == by && order.is_reversed == is_reversed;
            MenuItem::new(label, "", Action::SortBy(by, is_reversed)).choice(is_used)
        }));
        items.extend([
            MenuItem::Line,
            MenuItem::new("Show Hidden Files", "Ctrl+H", Action::ShowHidden).check(choices.shows_hidden),
            MenuItem::Line,
            last,
        ]);
        items
    }

    fn place_items(&self) -> Items {
        let Some(place) = self.menu_place.and_then(|index| self.places.get(index)) else {
            return Vec::new();
        };
        let item = |label: &'static str, action| MenuItem::new(label, "", Action::Place(action));
        let mut items = vec![item("Open", PlaceAction::Open)];
        if place.location.is_some() {
            items.push(item("Open in New Tab", PlaceAction::OpenInTab));
            items.push(item("Open in New Window", PlaceAction::OpenInWindow));
        }
        if place.is_bookmark {
            items.extend([
                MenuItem::Line,
                item("Remove from Bookmarks", PlaceAction::RemoveBookmark),
            ]);
        }
        match &place.device {
            Some(Device::Server(_)) => items.extend([MenuItem::Line, item("Disconnect", PlaceAction::Eject)]),
            Some(device) if device.is_open() => items.extend([MenuItem::Line, item("Eject", PlaceAction::Eject)]),
            Some(Device::Drive(_)) | None => {}
        }
        match &place.location {
            Some(Location::Trash) => {
                items.extend([MenuItem::Line, MenuItem::new("Empty Trash…", "", Action::EmptyTrash)]);
            }
            Some(Location::Folder(_)) => {
                items.extend([MenuItem::Line, item("Properties", PlaceAction::Properties)]);
            }
            Some(Location::Recent | Location::Starred | Location::Network) | None => {}
        }
        items
    }

    /// Lists what can be done with the folder that the window shows.
    fn folder_items(&self) -> Items {
        let tab = &self.tabs[self.selected];
        let select_all = MenuItem::new("Select All", "Ctrl+A", Action::SelectAll);
        let Some(folder) = tab.location.folder() else {
            return vec![select_all];
        };
        let documents = self.templates.iter().enumerate();
        let documents =
            documents.map(|(index, template)| MenuItem::new(template.label.clone(), "", Action::NewDocument(index)));
        let bookmark = if self.is_bookmark(folder) {
            "Remove from Bookmarks"
        } else {
            "Add to Bookmarks"
        };
        let has_star = self.starred.iter().any(|starred| starred == folder);
        let star = if has_star { "Unstar Folder" } else { "Star Folder" };
        let mut items = vec![
            MenuItem::new("New Folder…", "Shift+Ctrl+N", Action::NewFolder),
            MenuItem::More {
                label: "New Document",
                items: documents.collect(),
            },
            MenuItem::new("Open With…", "", Action::OpenFolderWith),
            MenuItem::new("Open in Console", "", Action::OpenTerminal),
            MenuItem::Line,
            MenuItem::new("Reload", "F5", Action::Reload),
            MenuItem::new(bookmark, "Ctrl+D", Action::ToggleBookmark),
            MenuItem::new(star, "", Action::StarFolder(!has_star)),
            MenuItem::new("Copy Location", "", Action::CopyLocation),
            MenuItem::Line,
            MenuItem::new("Paste", "Ctrl+V", Action::Paste),
        ];
        if self.choices.can_link {
            items.push(MenuItem::new("Create Link", "Ctrl+M", Action::PasteLinks));
        }
        items.extend([
            select_all,
            MenuItem::Line,
            MenuItem::new("Properties", "Alt+Return", Action::FolderProperties),
        ]);
        items
    }

    /// Lists the ways to open the selected files.
    fn open_items(&self, selection: &[&Entry]) -> Items {
        if selection.iter().all(|entry| entry.is_folder()) {
            let mut items = vec![
                MenuItem::new("Open", "Return", Action::Open),
                MenuItem::new("Open in New Tab", "Ctrl+Return", Action::OpenInTab),
                MenuItem::new("Open in New Window", "Shift+Return", Action::OpenInWindow),
            ];
            if selection.len() == 1 {
                items.extend([
                    MenuItem::Line,
                    MenuItem::new("Open With…", "", Action::OpenWith),
                    MenuItem::new("Open in Console", "", Action::OpenTerminal),
                ]);
            }
            return vec![MenuItem::More { label: "Open", items }];
        }
        if selection.iter().all(|entry| is_archive(entry)) {
            let mut items = vec![
                MenuItem::new("Extract", "Return", Action::Open),
                MenuItem::new("Extract to…", "", Action::ExtractTo),
            ];
            if selection.len() == 1 {
                items.push(MenuItem::new("Look Inside", "", Action::LookInside));
            }
            items.push(MenuItem::new("Open With…", "", Action::OpenWith));
            return items;
        }
        let has_folder = selection.iter().any(|entry| entry.is_folder());
        let open = match &self.offer.opener {
            Some(name) if !has_folder => format!("Open With {name}"),
            _ => "Open".to_owned(),
        };
        let mut items = vec![MenuItem::new(open, "Return", Action::Open)];
        if self.offer.is_runnable {
            items.push(MenuItem::new("Run as a Program", "", Action::RunProgram));
        }
        if !has_folder {
            items.push(MenuItem::new("Open With…", "", Action::OpenWith));
        }
        items
    }

    fn file_items(&self) -> Items {
        let tab = &self.tabs[self.selected];
        let is_folder = tab.location.folder().is_some();
        let selection = tab.selection();
        let is_single = selection.len() == 1;
        let mut items = Vec::new();
        if is_folder && !is_single {
            let label = format!(
                "New Folder with Selection ({})",
                capitalized(&items_text(selection.len()))
            );
            items.push(MenuItem::new(label, "", Action::NewFolderWithSelection));
            items.push(MenuItem::Line);
        }
        items.extend(self.open_items(&selection));
        if is_single && (!is_folder || tab.search.is_some()) {
            items.push(MenuItem::new("Show in Folder", "", Action::ShowInFolder));
        }
        items.extend([
            MenuItem::Line,
            MenuItem::new("Cut", "Ctrl+X", Action::Cut),
            MenuItem::new("Copy", "Ctrl+C", Action::Copy),
            MenuItem::new("Move to…", "", Action::MoveTo),
            MenuItem::new("Copy to…", "", Action::CopyTo),
            MenuItem::Line,
            MenuItem::new("Rename…", "F2", Action::Rename),
        ]);
        if self.choices.can_link && is_folder {
            items.push(MenuItem::new("Create Link", "Shift+Ctrl+M", Action::LinkSelected));
        }
        if is_folder {
            items.push(MenuItem::new("Compress…", "", Action::Compress));
        }
        if self.offer.can_mail {
            items.push(MenuItem::new("Email…", "", Action::Email));
        }
        if is_single && selection[0].kind == Kind::Picture {
            items.push(MenuItem::new("Set as Background", "", Action::SetBackground));
        }
        let is_starred = selection.iter().all(|entry| self.starred.contains(&entry.path));
        let star = if is_starred { "Unstar" } else { "Star" };
        items.push(MenuItem::new(star, "", Action::Star(!is_starred)));
        items.push(MenuItem::new("Move to Trash", "Delete", Action::Trash));
        if self.choices.can_delete {
            items.push(MenuItem::new("Delete Permanently…", "Shift+Delete", Action::Delete));
        }
        items.extend([
            MenuItem::Line,
            MenuItem::new("Properties", "Alt+Return", Action::Properties),
        ]);
        items
    }
}

/// Writes the first letter after the number large, as in the titles of menus.
fn capitalized(text: &str) -> String {
    text.replace("item", "Item")
}

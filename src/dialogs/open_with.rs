//! Asks which program opens files.

use std::path::PathBuf;

use rlibadwaita::widgets::{
    ButtonKind, Dialog, DialogBar, DialogEvent, FieldEvent, Page, RowContent, Style, TextField,
};
use rtk::{
    apps::App,
    file_apps::FileApps,
    window::{Id, Keysym, Modifiers, Ui},
};

use super::{Decision, FileDialog, name_of};

const SEARCH_HEIGHT: f32 = 36.0;

/// The programs to choose from for some files of one kind.
pub struct OpenWith {
    files: Vec<PathBuf>,
    kind: String,
    apps: Vec<App>,
    /// How many of the programs say that they open this kind, of which the first is the usual one.
    fitting: usize,
    chosen: usize,
    is_always: bool,
    search: TextField,
    dialog: Dialog,
    is_new: bool,
    /// Whether the keyboard moved the choice, which may be out of sight now.
    has_moved: bool,
}

impl OpenWith {
    pub fn new(files: Vec<PathBuf>, file_apps: &FileApps) -> Option<Self> {
        let kind = file_apps.kind_of(files.first()?);
        let fitting = file_apps.for_kind(&kind);
        let others = file_apps.others(&fitting);
        Some(Self {
            files,
            kind,
            fitting: fitting.len(),
            apps: fitting.into_iter().chain(others).cloned().collect(),
            chosen: 0,
            is_always: false,
            search: TextField::default(),
            dialog: Dialog::default(),
            is_new: true,
            has_moved: false,
        })
    }

    /// Returns the programs whose name contains the searched text.
    fn found(&self) -> Vec<usize> {
        let wanted = self.search.text().trim().to_lowercase();
        let is_found = |index: &usize| self.apps[*index].name.to_lowercase().contains(&wanted);
        (0..self.apps.len()).filter(is_found).collect()
    }

    /// Moves the choice in the list by some rows.
    fn step(&mut self, found: &[usize], step: isize) {
        let now = found.iter().position(|index| *index == self.chosen).unwrap_or_default();
        let last = found.len().saturating_sub(1);
        if let Some(next) = found.get(now.saturating_add_signed(step).min(last)) {
            self.chosen = *next;
            self.has_moved = true;
        }
    }

    fn follow_keys(&mut self, ui: &mut Ui) {
        let found = self.found();
        for (key, step) in [(Keysym::Up, -1), (Keysym::Down, 1)] {
            while ui.shortcut(Modifiers::NONE, key) {
                self.step(&found, step);
            }
        }
    }

    fn show_search(&mut self, page: &mut Page) -> Option<FieldEvent> {
        let id = Id::new("open-with-search");
        if std::mem::take(&mut self.is_new) {
            page.ui.focus(id);
        }
        let place = page.space(SEARCH_HEIGHT);
        let event = self.search.show(page.ui, page.style, id, place, "Search for an app");
        if event == Some(FieldEvent::Changed) {
            self.chosen = self.found().first().copied().unwrap_or_default();
            page.ui.refresh();
        }
        event
    }

    fn show_rows(&mut self, page: &mut Page) -> Option<FieldEvent> {
        let text = match &self.files[..] {
            [only] => format!("Choose an app to open “{}”", name_of(only)),
            several => format!("Choose an app to open {} files", several.len()),
        };
        page.explanation(&text);
        let event = self.show_search(page);
        let found = self.found();
        if found.is_empty() {
            page.explanation("No app has this name.");
        }
        page.group("", 1);
        let always = RowContent {
            title: "Always Use for This File Type",
            subtitle: &self.kind,
            ..RowContent::default()
        };
        if page.switch(always, self.is_always) {
            self.is_always = !self.is_always;
            // Enter opens the files again and does not turn the switch back.
            page.ui.focus(Id::new("open-with-search"));
        }
        if std::mem::take(&mut self.has_moved) {
            page.reveal_choice();
        }
        let usual = usize::from(self.fitting > 0);
        let groups = [
            ("Default App", 0..usual),
            ("Recommended Apps", usual..self.fitting),
            ("Other Apps", self.fitting..self.apps.len()),
        ];
        for (title, range) in groups {
            let shown: Vec<usize> = found.iter().copied().filter(|index| range.contains(index)).collect();
            if shown.is_empty() {
                continue;
            }
            page.group(title, shown.len());
            for index in shown {
                let app = &self.apps[index];
                let content = RowContent {
                    icon: Some(&app.icon),
                    title: &app.name,
                    ..RowContent::default()
                };
                if page.option(content, index == self.chosen) {
                    self.chosen = index;
                }
            }
        }
        event
    }
}

impl FileDialog for OpenWith {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        self.follow_keys(ui);
        let is_ready = self.found().contains(&self.chosen);
        let bar = DialogBar {
            title: "Open With",
            accept: "Open",
            kind: ButtonKind::Suggested,
            is_ready,
        };
        let mut dialog = std::mem::take(&mut self.dialog);
        let (search, event) = dialog.show(ui, style, bar, |page| self.show_rows(page));
        self.dialog = dialog;
        let event = match search {
            Some(FieldEvent::Submitted) if is_ready => Some(DialogEvent::Accepted),
            Some(FieldEvent::Dismissed) => Some(DialogEvent::Cancelled),
            _ => event,
        };
        match event? {
            DialogEvent::Cancelled => Some(Decision::Closed),
            DialogEvent::Accepted => Some(Decision::OpenWith {
                app: Box::new(self.apps[self.chosen].clone()),
                files: std::mem::take(&mut self.files),
                always: self.is_always.then(|| self.kind.clone()),
            }),
        }
    }
}

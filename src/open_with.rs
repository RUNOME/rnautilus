//! Asks which program opens files.

use std::path::PathBuf;

use rlibadwaita::widgets::{ButtonKind, FieldEvent, ScrollArea, Style, TextField, button, switch};
use rtk::{
    Rect, Size,
    apps::App,
    file_apps::FileApps,
    reader::PartKind,
    window::{CursorIcon, Id, Keysym, Modifiers, Ui},
};

use crate::dialog::{self, CONTROL_HEIGHT, GAP, PADDING, TITLE_HEIGHT};

const WIDTH: f32 = 420.0;
const ROW_HEIGHT: f32 = 44.0;
const SHOWN_ROWS: f32 = 6.0;
const ICON_SIZE: f32 = 28.0;
const ROW_PADDING: f32 = 8.0;
const RADIUS: f32 = 9.0;

/// The programs to choose from for some files of one kind.
#[derive(Debug)]
pub struct OpenWith {
    pub files: Vec<PathBuf>,
    pub kind: String,
    apps: Vec<App>,
    /// How many of the programs say that they open this kind.
    fitting: usize,
    chosen: usize,
    is_always: bool,
    search: TextField,
    scroll: ScrollArea,
    is_new: bool,
}

/// What the user decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenWithEvent {
    Chosen { app: Box<App>, is_always: bool },
    Cancelled,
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
            scroll: ScrollArea::default(),
            is_new: true,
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
        let Some(next) = found.get(now.saturating_add_signed(step).min(found.len().saturating_sub(1))) else {
            return;
        };
        self.chosen = *next;
        let row = found.iter().position(|index| index == next).unwrap_or_default();
        self.scroll
            .reveal(row as f32 * ROW_HEIGHT, ROW_HEIGHT, SHOWN_ROWS * ROW_HEIGHT);
    }

    /// Draws the dialog last, over everything else.
    pub fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<OpenWithEvent> {
        let search = Id::new("open-with-search");
        if std::mem::take(&mut self.is_new) {
            ui.focus(search);
        }
        let list_height = SHOWN_ROWS * ROW_HEIGHT;
        let height = PADDING * 2.0 + TITLE_HEIGHT + CONTROL_HEIGHT * 3.0 + list_height + GAP * 4.0;
        let rest = dialog::frame(ui, style, "Open With", Size::new(WIDTH, height));
        let (field, rest) = rest.split_top(CONTROL_HEIGHT);
        let mut found = self.found();
        for (key, step) in [(Keysym::Up, -1), (Keysym::Down, 1)] {
            while ui.shortcut(Modifiers::NONE, key) {
                self.step(&found, step);
            }
        }
        let event = self.search.show(ui, style, search, field, "Search for a program");
        if event == Some(FieldEvent::Changed) {
            found = self.found();
            self.chosen = found.first().copied().unwrap_or_default();
            self.scroll.scroll_to(0.0);
        }
        let (_, rest) = rest.split_top(GAP);
        let (rest, buttons) = rest.split_top(rest.height - CONTROL_HEIGHT);
        let (list, always) = rest.split_top(rest.height - CONTROL_HEIGHT - GAP);
        let is_picked = self.show_list(ui, style, list, &found);
        let (always, _) = always.split_top(CONTROL_HEIGHT);
        ui.text
            .draw(ui.canvas, "Always use for this kind of file", always, style.text());
        ui.name_next("Always use for this kind of file");
        if switch(ui, style, Id::new("open-with-always"), always, self.is_always) {
            self.is_always = !self.is_always;
            // Enter opens the files again and does not turn the switch back.
            ui.focus(search);
        }

        let (left, right) = dialog::two_buttons(buttons);
        let cancel = button(
            ui,
            style,
            Id::new("open-with-cancel"),
            left,
            "Cancel",
            ButtonKind::Normal,
        );
        let accept = button(
            ui,
            style,
            Id::new("open-with-accept"),
            right,
            "Open",
            ButtonKind::Suggested,
        );
        let is_dismissed = event == Some(FieldEvent::Dismissed) || ui.shortcut(Modifiers::NONE, Keysym::Escape);
        if cancel.is_clicked || is_dismissed {
            return Some(OpenWithEvent::Cancelled);
        }
        let is_accepted = accept.is_clicked || is_picked || event == Some(FieldEvent::Submitted);
        let app = found.contains(&self.chosen).then(|| self.apps[self.chosen].clone());
        app.filter(|_| is_accepted).map(|app| OpenWithEvent::Chosen {
            app: Box::new(app),
            is_always: self.is_always,
        })
    }

    /// Draws the programs and returns whether one was picked with a double click.
    fn show_list(&mut self, ui: &mut Ui, style: &Style, area: Rect, found: &[usize]) -> bool {
        if found.is_empty() {
            ui.text
                .draw(ui.canvas, "No program has this name.", area, style.small());
            return false;
        }
        let content_height = found.len() as f32 * ROW_HEIGHT;
        let Self {
            apps,
            fitting,
            chosen,
            scroll,
            ..
        } = self;
        let mut is_picked = false;
        scroll.show(ui, style, area, content_height, |ui, content| {
            for (row, index) in found.iter().enumerate() {
                let place = Rect::new(
                    content.x,
                    content.y + row as f32 * ROW_HEIGHT,
                    content.width,
                    ROW_HEIGHT,
                );
                if place.bottom() < area.y || place.y > area.bottom() {
                    continue;
                }
                let id = Id::new(("open-with", *index));
                let response = ui.sense(id, place);
                ui.describe(id, place, PartKind::Choice(index == chosen), &apps[*index].name);
                if index == chosen {
                    ui.read(id);
                }
                if response.is_hovered {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if response.pressed.is_some() {
                    *chosen = *index;
                }
                is_picked |= response.is_double_clicked;
                let color = if index == chosen {
                    style.palette.control
                } else {
                    style.control_color(response, rtk::Color::TRANSPARENT)
                };
                ui.canvas.fill_rounded(place, RADIUS, color);
                let app = &apps[*index];
                let (_, inside) = place.split_left(ROW_PADDING);
                let (icon, name) = inside.split_left(ICON_SIZE);
                let icon = Rect::centered_at(icon.center(), Size::new(ICON_SIZE, ICON_SIZE));
                style.picture(ui, &app.icon, icon, None);
                let (_, name) = name.split_left(GAP);
                let look = if index < fitting { style.bold() } else { style.text() };
                ui.text.draw(ui.canvas, &app.name, name, look);
            }
        });
        is_picked
    }
}

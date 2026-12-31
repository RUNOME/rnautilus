//! Gives many files new names at once.

use rlibadwaita::widgets::{
    ButtonKind, Dialog, DialogBar, DialogEvent, FieldEvent, Menu, MenuItem, Page, Style, TextField, button, radio_mark,
};
use rtk::{
    Point, Rect,
    reader::PartKind,
    window::{Id, Ui},
};

use super::{Decision, FileDialog};
use crate::{
    entry::Entry,
    new_names::{ORIGINAL, Way, changes, marks, new_names, problem_with},
};

const WIDTH: f32 = 600.0;
const WAY_HEIGHT: f32 = 34.0;
const CIRCLE_ROOM: f32 = 24.0;
const WAY_GAP: f32 = 20.0;
const FIELD_HEIGHT: f32 = 34.0;
const ADD_WIDTH: f32 = 84.0;
const GAP: f32 = 8.0;
const LABEL_WIDTH: f32 = 110.0;
const ROW_HEIGHT: f32 = 31.0;
const ROW_MARGIN: f32 = 6.0;
const ARROW_WIDTH: f32 = 28.0;

pub struct RenameMany {
    entries: Vec<Entry>,
    template: TextField,
    old: TextField,
    new: TextField,
    is_replacing: bool,
    menu: Menu<()>,
    dialog: Dialog,
    is_new: bool,
}

impl RenameMany {
    pub fn new(entries: Vec<Entry>) -> Self {
        let mut template = TextField::new(ORIGINAL);
        template.select(ORIGINAL.len(), ORIGINAL.len());
        Self {
            entries,
            template,
            old: TextField::default(),
            new: TextField::default(),
            is_replacing: false,
            menu: Menu::default(),
            dialog: Dialog::with_width(WIDTH),
            is_new: true,
        }
    }

    fn names(&self) -> Vec<String> {
        let way = if self.is_replacing {
            Way::Replace {
                old: self.old.text(),
                new: self.new.text(),
            }
        } else {
            Way::Template(self.template.text())
        };
        new_names(&self.entries, way)
    }

    fn title(&self) -> String {
        let count = self.entries.len();
        let folders = self.entries.iter().filter(|entry| entry.is_folder()).count();
        match folders {
            0 => format!("Rename {count} Files"),
            _ if folders == count => format!("Rename {count} Folders"),
            _ => format!("Rename {count} Files and Folders"),
        }
    }

    fn show_ways(&mut self, page: &mut Page) {
        let line = page.space(WAY_HEIGHT);
        let ways = [(false, "Rename using a template"), (true, "Find and replace text")];
        let text = page.style.text();
        let widths = ways.map(|(_, label)| page.ui.text.measure(label, text).width.ceil() + CIRCLE_ROOM);
        let whole = widths.iter().sum::<f32>() + WAY_GAP;
        let mut x = line.center().x - whole / 2.0;
        for ((is_replacing, label), width) in ways.into_iter().zip(widths) {
            let place = Rect::new(x, line.y, width, line.height);
            x += width + WAY_GAP;
            let id = Id::new(("rename-way", label));
            let response = page.ui.control(id, place);
            let is_chosen = self.is_replacing == is_replacing;
            page.ui.describe(id, place, PartKind::Choice(is_chosen), label);
            page.style.focus_ring(page.ui, response, place, GAP);
            let (circle, name) = place.split_left(CIRCLE_ROOM);
            let center = Point::new(circle.x + CIRCLE_ROOM / 2.0 - 2.0, circle.center().y);
            radio_mark(page.ui, page.style, center, is_chosen);
            page.ui.text.draw(page.ui.canvas, label, name, text);
            if response.is_clicked && !is_chosen {
                self.is_replacing = is_replacing;
                self.is_new = true;
                page.ui.refresh();
            }
        }
    }

    fn show_template(&mut self, page: &mut Page) -> Option<FieldEvent> {
        let id = Id::new("rename-template");
        if std::mem::take(&mut self.is_new) {
            page.ui.focus(id);
        }
        let line = page.space(FIELD_HEIGHT);
        let (field, add) = line.split_left(line.width - ADD_WIDTH);
        let field = Rect::new(field.x, field.y, field.width - GAP, field.height);
        let event = self.template.show(page.ui, page.style, id, field, "New names");
        let used = button(
            page.ui,
            page.style,
            Id::new("rename-add"),
            add,
            "Add…",
            ButtonKind::Normal,
        );
        if used.is_clicked {
            self.menu.toggle_below((), add);
        }
        event
    }

    fn show_replacing(&mut self, page: &mut Page) -> Option<FieldEvent> {
        let is_new = std::mem::take(&mut self.is_new);
        let fields = [("Existing Text", &mut self.old), ("Replace With", &mut self.new)];
        let mut event = None;
        for (index, (label, field)) in fields.into_iter().enumerate() {
            let id = Id::new(("rename-replace", index));
            if is_new && index == 0 {
                page.ui.focus(id);
            }
            let line = page.space(FIELD_HEIGHT);
            let (name, place) = line.split_left(LABEL_WIDTH);
            page.ui.text.draw(page.ui.canvas, label, name, page.style.text());
            page.ui.name_next(label);
            event = field.show(page.ui, page.style, id, place, "").or(event);
        }
        event
    }

    /// Shows each old name with the new one.
    fn show_names(&self, page: &mut Page, names: &[String]) {
        let list = page.space(names.len() as f32 * ROW_HEIGHT);
        for (index, (entry, name)) in self.entries.iter().zip(names).enumerate() {
            let y = list.y + index as f32 * ROW_HEIGHT;
            let row = Rect::new(list.x, y, list.width, ROW_HEIGHT);
            if !page.is_visible(row) {
                continue;
            }
            let palette = &page.style.palette;
            page.ui
                .canvas
                .fill(Rect::new(row.x, row.y, row.width, 1.0), palette.card_line);
            let (left, right) = row.split_left((row.width - ARROW_WIDTH) / 2.0);
            let (arrow, right) = right.split_left(ARROW_WIDTH);
            let left = Rect::new(left.x + ROW_MARGIN, left.y, left.width - ROW_MARGIN, left.height);
            page.ui.text.draw(page.ui.canvas, &entry.name, left, page.style.text());
            page.style.symbol(page.ui, "go-next-symbolic", arrow, palette.dim_text);
            page.ui.text.draw(page.ui.canvas, name, right, page.style.text());
            page.ui
                .describe_text(row, PartKind::Text, &format!("{}, {name}", entry.name));
        }
    }

    /// Draws the parts that a template can have.
    fn show_menu(&mut self, ui: &mut Ui, style: &Style) {
        let mut items = Vec::new();
        for (index, (mark, name)) in marks().enumerate() {
            match index {
                1 => items.extend([MenuItem::Line, MenuItem::Heading("Automatic Numbers")]),
                4 => items.extend([MenuItem::Line, MenuItem::Heading("Metadata")]),
                _ => {}
            }
            let is_used = self.template.text().contains(mark);
            items.push(MenuItem::new(name, "", mark).enabled_if(!is_used));
        }
        if let Some(mark) = self.menu.show(ui, style, &items) {
            let text = format!("{}{mark}", self.template.text());
            let end = text.len();
            self.template.set_text(text);
            self.template.select(end, end);
            ui.focus(Id::new("rename-template"));
            ui.refresh();
        }
    }
}

impl FileDialog for RenameMany {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let names = self.names();
        let problem = problem_with(&self.entries, &names);
        let changes = changes(&self.entries, &names);
        let is_ready = problem.is_none() && !changes.is_empty();
        let title = self.title();
        let bar = DialogBar {
            title: &title,
            accept: "Rename",
            kind: ButtonKind::Suggested,
            is_ready,
        };
        let mut dialog = std::mem::take(&mut self.dialog);
        let (field, event) = ui.covered(self.menu.is_open(), |ui| {
            dialog.show(ui, style, bar, |page| {
                self.show_ways(page);
                let event = if self.is_replacing {
                    self.show_replacing(page)
                } else {
                    self.show_template(page)
                };
                if let Some(problem) = &problem {
                    page.problem(problem);
                }
                self.show_names(page, &names);
                event
            })
        });
        self.dialog = dialog;
        if self.menu.is_open() {
            self.show_menu(ui, style);
        }
        let event = match field {
            Some(FieldEvent::Changed) => {
                ui.refresh();
                event
            }
            Some(FieldEvent::Submitted) if is_ready => Some(DialogEvent::Accepted),
            Some(FieldEvent::Dismissed) => Some(DialogEvent::Cancelled),
            _ => event,
        };
        Some(match event? {
            DialogEvent::Accepted => Decision::Rename(changes),
            DialogEvent::Cancelled => Decision::Closed,
        })
    }
}

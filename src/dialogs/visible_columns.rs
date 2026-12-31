//! Lets the user pick the columns of a list and their order.

use rlibadwaita::widgets::{Chooser, ChooserEvent, Dialog, Page, RowContent, SheetBar, SheetEvent, SheetRoom, Style};
use rtk::window::Ui;

use super::{Decision, FileDialog};
use crate::columns::{Column, Columns};

const ROOM: SheetRoom = SheetRoom {
    width: 360.0,
    margin: 12.0,
};

/// Where the chosen columns count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnReach {
    Everywhere,
    ThisFolder,
    /// Only here, since other places do not know the same about their files.
    ThisPlace,
}

pub struct VisibleColumns {
    columns: Columns,
    reach: ColumnReach,
    dialog: Dialog,
    /// The column that is moved from a menu, with the menu.
    moving: Option<(Column, Chooser)>,
}

/// What the user did in the rows.
#[derive(Default)]
struct Wanted {
    toggled: Option<Column>,
    moved: Option<(Column, usize)>,
    menu: Option<Column>,
}

fn titled(title: &str) -> RowContent<'_> {
    RowContent {
        title,
        ..RowContent::default()
    }
}

impl VisibleColumns {
    pub fn new(columns: Columns, reach: ColumnReach) -> Self {
        Self {
            columns,
            reach,
            dialog: Dialog::default(),
            moving: None,
        }
    }

    fn show_rows(&mut self, page: &mut Page) -> Wanted {
        let columns = self.columns.all();
        let mut wanted = Wanted::default();
        let mut held = None;
        let mut places = Vec::new();
        page.group("", columns.len() + 1);
        page.unmovable_row(titled(Column::Name.title()));
        for (column, is_shown) in &columns {
            let row = page.movable_switch(column.title(), titled(column.title()), *is_shown);
            if row.is_flipped {
                wanted.toggled = Some(*column);
            }
            if row.is_more_wanted {
                wanted.menu = Some(*column);
            }
            if row.is_held {
                held = Some(*column);
            }
            places.push(row.place);
        }
        // The held row takes the place it is over.
        if let (Some(column), Some(pointer)) = (held, page.ui.input.pointer)
            && let Some(place) = places
                .iter()
                .position(|place| (place.y..place.bottom()).contains(&pointer.y))
            && columns[place].0 != column
        {
            wanted.moved = Some((column, place));
        }
        self.show_reach(page);
        wanted
    }

    fn show_reach(&mut self, page: &mut Page) {
        if self.reach == ColumnReach::ThisPlace {
            return;
        }
        page.group("", 1);
        let is_own = self.reach == ColumnReach::ThisFolder;
        if page.switch(titled("Only Apply to Current Folder"), is_own) {
            self.reach = if is_own {
                ColumnReach::Everywhere
            } else {
                ColumnReach::ThisFolder
            };
        }
    }

    /// Returns whether the user moved a column with the menu.
    fn show_moves(&mut self, ui: &mut Ui, style: &Style) -> bool {
        let Some((column, chooser)) = &mut self.moving else {
            return false;
        };
        let Some(event) = chooser.show(ui, style) else {
            return false;
        };
        let column = *column;
        self.moving = None;
        ui.refresh();
        let ChooserEvent::Chosen(index) = event else {
            return false;
        };
        let place = self.columns.all().iter().position(|(other, _)| *other == column);
        let step = if index == 0 { -1 } else { 1 };
        if let Some(place) = place.and_then(|place| place.checked_add_signed(step)) {
            self.columns.move_to(column, place);
        }
        true
    }
}

impl FileDialog for VisibleColumns {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let bar = SheetBar {
            title: "Visible Columns",
            room: ROOM,
            start: None,
            end: None,
        };
        let old_reach = self.reach;
        let mut dialog = std::mem::take(&mut self.dialog);
        let (wanted, event) = ui.covered(self.moving.is_some(), |ui| {
            dialog.show_sheet(ui, style, bar, |page| self.show_rows(page))
        });
        self.dialog = dialog;
        if let Some(column) = wanted.menu {
            let moves = ["Move Up", "Move Down"].map(str::to_owned).to_vec();
            self.moving = Some((column, Chooser::new("Move", moves, None).at_control(ui)));
        }
        if let Some(column) = wanted.toggled {
            self.columns.toggle(column);
        }
        if let Some((column, place)) = wanted.moved {
            self.columns.move_to(column, place);
        }
        let is_moved = self.show_moves(ui, style) || wanted.moved.is_some();
        if is_moved || wanted.toggled.is_some() || self.reach != old_reach {
            ui.refresh();
            let is_own = self.reach != ColumnReach::Everywhere;
            return Some(Decision::Columns(self.columns.clone(), is_own));
        }
        (event? == SheetEvent::Closed).then_some(Decision::Closed)
    }
}

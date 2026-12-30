//! The frame of dialogs that lie over the window.

use rtk::{
    Align, Color, Rect, Size,
    reader::PartKind,
    window::{Id, Ui},
};

use rlibadwaita::widgets::Style;

pub const PADDING: f32 = 24.0;
pub const GAP: f32 = 12.0;
pub const TITLE_HEIGHT: f32 = 32.0;
pub const CONTROL_HEIGHT: f32 = 36.0;
const RADIUS: f32 = 15.0;
const SHADE_OPACITY: f32 = 0.45;

/// Draws an empty dialog with a title and returns the space below the title.
pub fn frame(ui: &mut Ui, style: &Style, title: &str, size: Size) -> Rect {
    let area = ui.area;
    ui.canvas.fill(area, Color::BLACK.with_opacity(SHADE_OPACITY));
    let size = Size::new(
        size.width.min(area.width - GAP * 2.0),
        size.height.min(area.height - GAP * 2.0),
    );
    let rect = Rect::centered_at(area.center(), size);
    ui.describe(Id::new(("dialog", title)), rect, PartKind::Dialog, title);
    ui.canvas.fill_rounded(rect, RADIUS, style.palette.popover);
    ui.canvas
        .stroke_rounded(rect, RADIUS, 1.0, style.palette.popover_border);
    let (top, rest) = rect.inset(PADDING).split_top(TITLE_HEIGHT + GAP);
    let (top, _) = top.split_top(TITLE_HEIGHT);
    ui.text.draw(ui.canvas, title, top, style.title().align(Align::Center));
    rest
}

/// Splits a row into the places of two buttons.
pub fn two_buttons(row: Rect) -> (Rect, Rect) {
    let (left, right) = row.split_left((row.width - GAP) / 2.0);
    (left, right.split_left(GAP).1)
}

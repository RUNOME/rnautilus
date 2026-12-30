//! Draws the files of a tab as icons or as a list.

use std::path::{Path, PathBuf};

use rlibadwaita::widgets::{Style, Thumbnails};
use rtk::{
    Align, Canvas, Color, Point, Rect, Size, TextStyle,
    reader::PartKind,
    window::{Copied, CopiedFiles, Dragged, DropKind, Id, Keysym, Modifiers, Request, Ui},
};

use crate::{
    entry::{Entry, Kind, Order, SortBy},
    places::Location,
    tab::{Step, Tab},
};

const PADDING: f32 = 12.0;
const RADIUS: f32 = 10.0;
const TILE_WIDTH: f32 = 118.0;
const TILE_HEIGHT: f32 = 124.0;
const TILE_ICON: f32 = 64.0;
const TILE_NAME_LINES: usize = 2;
const TILE_GAP: f32 = 6.0;
const ROW_HEIGHT: f32 = 40.0;
const ROW_ICON: f32 = 24.0;
const COLUMN_HEADER_HEIGHT: f32 = 30.0;
const SIZE_COLUMN: f32 = 96.0;
const TIME_COLUMN: f32 = 140.0;
/// Narrower lists show only names.
const MIN_COLUMNS_WIDTH: f32 = 440.0;
/// The size of the star at the corner of a starred file.
const STAR_ICON: f32 = 16.0;
const LINK_ICON: f32 = 12.0;
const LINK_MARK: f32 = 18.0;
const HIDDEN_OPACITY: f32 = 0.55;
const BAND_OPACITY: f32 = 0.2;
const PICTURE_RADIUS: f32 = 1.0;
/// Larger pictures take too long to read.
const MAX_PICTURE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewKind {
    #[default]
    Icons,
    List,
}

/// What the user did in the view.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewEvent {
    Open,
    FileMenu(Point),
    FolderMenu(Point),
    Sort(SortBy),
    /// Files were dropped on a folder.
    Dropped(Location, CopiedFiles),
}

/// Where each file is, measured from the top of the content.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    columns: usize,
    cell: Size,
    count: usize,
}

impl Grid {
    fn new(kind: ViewKind, width: f32, count: usize) -> Self {
        let columns = match kind {
            ViewKind::Icons => ((width / TILE_WIDTH) as usize).max(1),
            ViewKind::List => 1,
        };
        let height = match kind {
            ViewKind::Icons => TILE_HEIGHT,
            ViewKind::List => ROW_HEIGHT,
        };
        Self {
            columns,
            cell: Size::new(width / columns as f32, height),
            count,
        }
    }

    fn height(&self) -> f32 {
        self.count.div_ceil(self.columns) as f32 * self.cell.height
    }

    fn cell(&self, index: usize) -> Rect {
        let (row, column) = (index / self.columns, index % self.columns);
        let at = Point::new(column as f32 * self.cell.width, row as f32 * self.cell.height);
        Rect::new(at.x, at.y, self.cell.width, self.cell.height)
    }

    /// Returns the files that touch an area, looking only at its rows.
    fn touching(self, area: Rect) -> impl Iterator<Item = usize> {
        let row_at = |y: f32| (y / self.cell.height).max(0.0) as usize;
        let start = row_at(area.y) * self.columns;
        let end = ((row_at(area.bottom()) + 1) * self.columns).min(self.count);
        (start..end).filter(move |index| {
            let shared = self.cell(*index).intersection(&area);
            shared.width > 0.0 && shared.height > 0.0
        })
    }
}

fn message(ui: &mut Ui, style: &Style, area: Rect, title: &str, text: &str) {
    const TITLE_HEIGHT: f32 = 32.0;
    const HEIGHT: f32 = 90.0;
    let place = Rect::centered_at(area.center(), Size::new(area.width - PADDING * 2.0, HEIGHT));
    let (top, rest) = place.split_top(TITLE_HEIGHT);
    ui.text.draw(ui.canvas, title, top, style.title().align(Align::Center));
    ui.text
        .draw_paragraph(ui.canvas, text, rest, style.text().align(Align::Center), 3);
}

fn show_columns(ui: &mut Ui, style: &Style, area: Rect, order: Order) -> Option<ViewEvent> {
    let mut event = None;
    let row = Columns::new(area, area.width >= MIN_COLUMNS_WIDTH);
    let columns = [
        (SortBy::Name, "Name", Some(row.name)),
        (SortBy::Size, "Size", row.size),
        (SortBy::Modified, "Modified", row.time),
    ];
    for (by, label, place) in columns {
        let Some(place) = place else {
            continue;
        };
        let id = Id::new(("column", label));
        let response = ui.sense(id, place);
        ui.describe(id, place, PartKind::Button, &format!("Sort by {label}"));
        let mut text = style.small();
        if response.is_hovered || order.by == by {
            text.color = style.palette.text;
        }
        let arrow = match (order.by == by, order.is_reversed) {
            (true, true) => " ↑",
            (true, false) => " ↓",
            (false, _) => "",
        };
        ui.text.draw(ui.canvas, &format!("{label}{arrow}"), place, text);
        if response.is_clicked {
            event = Some(ViewEvent::Sort(by));
        }
    }
    event
}

/// The parts of a row in the list.
struct Columns {
    icon: Rect,
    name: Rect,
    size: Option<Rect>,
    time: Option<Rect>,
}

impl Columns {
    fn new(row: Rect, has_details: bool) -> Self {
        let icon = Rect::new(
            row.x + PADDING,
            row.y + (row.height - ROW_ICON) / 2.0,
            ROW_ICON,
            ROW_ICON,
        );
        let start = icon.right() + PADDING;
        let details = if has_details { SIZE_COLUMN + TIME_COLUMN } else { 0.0 };
        let end = row.right() - PADDING - details;
        let place = |x: f32, width: f32| Rect::new(x, row.y, width, row.height);
        Self {
            icon,
            name: place(start, end - start - PADDING),
            size: has_details.then(|| place(end, SIZE_COLUMN - PADDING)),
            time: has_details.then(|| place(end + SIZE_COLUMN, TIME_COLUMN)),
        }
    }
}

struct Painter<'a> {
    style: &'a Style,
    kind: ViewKind,
    thumbnails: &'a mut Thumbnails,
    /// Whether files show the folder they are in, as search results do.
    base: Option<&'a Path>,
    starred: &'a [PathBuf],
}

impl Painter<'_> {
    fn icon(&mut self, ui: &mut Ui, entry: &Entry, place: Rect) {
        let scale = ui.canvas.scale();
        let has_picture = entry.kind == Kind::Picture && entry.size_bytes <= MAX_PICTURE_BYTES;
        let longest_px = (place.width * scale) as u32;
        let picture = has_picture
            .then(|| self.thumbnails.get(&entry.path, entry.modified_at, longest_px))
            .flatten();
        let Some(picture) = picture else {
            self.style.picture(ui, entry.kind.icon(), place, None);
            return;
        };
        let size = Size::new(picture.width() as f32 / scale, picture.height() as f32 / scale);
        let whole = |length: f32| (length * scale).round() / scale;
        let rect = Rect::centered_at(place.center(), size);
        let rect = Rect::new(whole(rect.x), whole(rect.y), size.width, size.height);
        ui.canvas.draw_picture(&picture, rect);
        ui.canvas
            .stroke_rounded(rect, PICTURE_RADIUS, 1.0, self.style.palette.popover_border);
    }

    fn text_style(&self, entry: &Entry) -> TextStyle {
        let mut text = self.style.text();
        if entry.is_hidden {
            text.color = text.color.with_opacity(HIDDEN_OPACITY);
        }
        text
    }

    fn entry(&mut self, ui: &mut Ui, entry: &Entry, cell: Rect) {
        let icon = match self.kind {
            ViewKind::Icons => self.tile(ui, entry, cell),
            ViewKind::List => self.row(ui, entry, cell),
        };
        if self.starred.contains(&entry.path) {
            let corner = Point::new(icon.right(), icon.y + STAR_ICON / 2.0);
            let place = Rect::centered_at(corner, Size::new(STAR_ICON, STAR_ICON));
            let accent = self.style.palette.accent;
            self.style.picture(ui, "starred-symbolic", place, Some(accent));
        }
        if entry.is_link {
            let corner = Point::new(icon.right(), icon.bottom() - LINK_MARK / 2.0);
            let mark = Rect::centered_at(corner, Size::new(LINK_MARK, LINK_MARK));
            let palette = &self.style.palette;
            ui.canvas.fill_rounded(mark, LINK_MARK / 2.0, palette.popover);
            ui.canvas
                .stroke_rounded(mark, LINK_MARK / 2.0, 1.0, palette.popover_border);
            let place = Rect::centered_at(corner, Size::new(LINK_ICON, LINK_ICON));
            self.style
                .picture(ui, "insert-link-symbolic", place, Some(palette.text));
        }
    }

    fn tile(&mut self, ui: &mut Ui, entry: &Entry, cell: Rect) -> Rect {
        let inside = cell.inset(TILE_GAP);
        let center = Point::new(inside.center().x, inside.y + TILE_GAP + TILE_ICON / 2.0);
        let icon = Rect::centered_at(center, Size::new(TILE_ICON, TILE_ICON));
        self.icon(ui, entry, icon);
        let top = icon.bottom() + TILE_GAP;
        let name = Rect::new(
            inside.x + TILE_GAP,
            top,
            inside.width - TILE_GAP * 2.0,
            inside.bottom() - top,
        );
        let mut text = self.text_style(entry).align(Align::Center);
        text.size = self.style.small().size;
        ui.text
            .draw_paragraph(ui.canvas, &entry.name, name, text, TILE_NAME_LINES);
        icon
    }

    fn row(&mut self, ui: &mut Ui, entry: &Entry, cell: Rect) -> Rect {
        let columns = Columns::new(cell, cell.width >= MIN_COLUMNS_WIDTH);
        self.icon(ui, entry, columns.icon);
        let mut name = entry.name.clone();
        let parent = entry.path.parent();
        if let Some(folder) = self.base.and_then(|base| parent?.strip_prefix(base).ok())
            && !folder.as_os_str().is_empty()
        {
            name = format!("{name}  ({})", folder.display());
        }
        ui.text.draw(ui.canvas, &name, columns.name, self.text_style(entry));
        let details = [(columns.size, entry.size_text()), (columns.time, entry.modified_text())];
        for (place, text) in details {
            if let Some(place) = place {
                ui.text.draw(ui.canvas, &text, place, self.style.small());
            }
        }
        columns.icon
    }
}

fn follow_keys(ui: &mut Ui, tab: &mut Tab, grid: Grid, area_height: f32) {
    let across = grid.columns as isize;
    let page = (area_height / grid.cell.height).max(1.0) as isize * across;
    let steps = [
        (Keysym::Left, Step::By(-1)),
        (Keysym::Right, Step::By(1)),
        (Keysym::Up, Step::By(-across)),
        (Keysym::Down, Step::By(across)),
        (Keysym::Page_Up, Step::By(-page)),
        (Keysym::Page_Down, Step::By(page)),
        (Keysym::Home, Step::First),
        (Keysym::End, Step::Last),
    ];
    for (key, step) in steps {
        for (modifiers, is_range) in [(Modifiers::NONE, false), (Modifiers::SHIFT, true)] {
            while ui.shortcut(modifiers, key) {
                tab.step(step, is_range);
            }
        }
    }
}

/// Draws the pressed file and how many go with it, as the picture next to the pointer.
fn drag_picture(ui: &mut Ui, painter: &mut Painter, entry: &Entry, count: usize) -> Canvas {
    const POINTER_ROOM: f32 = 12.0;
    const COUNT_SIZE: f32 = 24.0;
    let size = Size::new(TILE_WIDTH + POINTER_ROOM, TILE_HEIGHT + POINTER_ROOM);
    let picture = Canvas::new(size, ui.canvas.scale());
    let window = std::mem::replace(ui.canvas, picture);
    let tile = Rect::new(POINTER_ROOM, POINTER_ROOM, TILE_WIDTH, TILE_HEIGHT);
    let icon = painter.tile(ui, entry, tile);
    if count > 1 {
        let palette = painter.style.palette;
        let corner = Point::new(icon.right(), icon.y);
        let mark = Rect::centered_at(corner, Size::new(COUNT_SIZE, COUNT_SIZE));
        ui.canvas.fill_circle(corner, COUNT_SIZE / 2.0, palette.accent);
        let text = TextStyle {
            color: palette.accent_text,
            ..painter.style.small().align(Align::Center)
        };
        ui.text.draw(ui.canvas, &count.to_string(), mark, text);
    }
    std::mem::replace(ui.canvas, window)
}

/// Lets the user drop files on a folder and marks it while they hang over it.
fn drop_on(ui: &mut Ui, style: &Style, folder: &Location, place: Rect) -> Option<ViewEvent> {
    const FRAME_WIDTH: f32 = 2.0;
    let response = ui.drop_area(place, &[DropKind::Files]);
    if response.is_over {
        ui.canvas
            .stroke_rounded(place.inset(FRAME_WIDTH), RADIUS, FRAME_WIDTH, style.palette.accent);
    }
    match response.dropped {
        Some(Copied::Files(files)) => Some(ViewEvent::Dropped(folder.clone(), files)),
        _ => None,
    }
}

/// Lets the pointer draw a frame around files.
fn follow_band(ui: &mut Ui, style: &Style, tab: &mut Tab, grid: Grid, content: Rect, area: Rect) -> Option<ViewEvent> {
    let response = ui.sense(Id::new("files"), area);
    let inside = |at: Point| Point::new(at.x - content.x, at.y - content.y);
    if let Some((at, _)) = response.pressed {
        tab.start_band(inside(at), ui.input.modifiers.is_ctrl);
        ui.refresh();
    }
    if !response.is_held {
        tab.band = None;
    }
    if let (Some((start, _)), Some(pointer)) = (&tab.band, ui.input.pointer) {
        let (start, end) = (*start, inside(pointer));
        let corner = Point::new(start.x.min(end.x), start.y.min(end.y));
        let band = Rect::new(corner.x, corner.y, (start.x - end.x).abs(), (start.y - end.y).abs());
        if tab.select_band(grid.touching(band)) {
            ui.refresh();
        }
        let shown = band.translated(content.x, content.y);
        let color = style.palette.accent;
        ui.canvas.fill(shown, color.with_opacity(BAND_OPACITY));
        ui.canvas.stroke_rounded(shown, 1.0, 1.0, color);
    }
    let at = response.menu_at?;
    tab.clear_selection();
    Some(ViewEvent::FolderMenu(at))
}

/// How the files are shown.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub kind: ViewKind,
    pub order: Order,
    pub starred: &'a [PathBuf],
}

/// Draws the files and returns what the user wants with them.
pub fn show(
    ui: &mut Ui,
    style: &Style,
    area: Rect,
    tab: &mut Tab,
    look: Look,
    thumbnails: &mut Thumbnails,
) -> Option<ViewEvent> {
    if let Some(problem) = &tab.problem {
        message(ui, style, area, "This folder cannot be shown", problem);
        return None;
    }
    // Search results come from many folders, which only the list can show.
    let has_search = tab.search.as_ref().is_some_and(|text| !text.is_empty());
    let kind = if has_search { ViewKind::List } else { look.kind };
    let mut event = None;
    let mut area = area;
    if kind == ViewKind::List {
        let (header, rest) = area.split_top(COLUMN_HEADER_HEIGHT);
        event = show_columns(
            ui,
            style,
            Rect::new(
                header.x + PADDING,
                header.y,
                header.width - PADDING * 2.0,
                header.height,
            ),
            look.order,
        );
        area = rest;
    }
    if tab.entries.is_empty() && !tab.is_loading {
        let title = match (&tab.location, has_search) {
            (_, true) => "Nothing found",
            (Location::Trash, false) => "The trash is empty",
            (Location::Recent, false) => "No recent files",
            (Location::Starred, false) => "No starred files",
            (Location::Folder(_), false) => "This folder is empty",
        };
        message(ui, style, area, title, "");
    }
    let width = area.width - PADDING * 2.0;
    let grid = Grid::new(kind, width, tab.entries.len());
    follow_keys(ui, tab, grid, area.height);
    let cursor = tab.cursor.as_ref();
    let cursor = tab.entries.iter().position(|entry| Some(&entry.path) == cursor);
    if let Some(index) = cursor.filter(|_| std::mem::take(&mut tab.reveals_cursor)) {
        let cell = grid.cell(index);
        tab.scroll.reveal(cell.y, cell.height + PADDING * 2.0, area.height);
    }
    let base = tab.location.folder().map(Path::to_owned).filter(|_| has_search);
    let mut painter = Painter {
        style,
        kind,
        thumbnails,
        base: base.as_deref(),
        starred: look.starred,
    };
    let height = grid.height() + PADDING * 2.0;
    let mut scroll = std::mem::take(&mut tab.scroll);
    let used = scroll.show(ui, style, area, height, |ui, content| {
        let content = Rect::new(content.x + PADDING, content.y + PADDING, width, grid.height());
        let visible = area.translated(-content.x, -content.y);
        let mut event = None;
        for index in grid.touching(visible) {
            let cell = grid.cell(index).translated(content.x, content.y);
            let id = Id::new(("file", index));
            let response = ui.sense(id, cell.inset(2.0));
            let modifiers = ui.input.modifiers;
            let entry = &tab.entries[index];
            let is_selected = tab.is_selected(entry);
            let kind = PartKind::ListItem(is_selected);
            let detail = if entry.is_folder() { "Folder" } else { "" };
            ui.describe_more(id, cell, kind, &entry.name, detail);
            if tab.cursor.as_ref() == Some(&entry.path) {
                ui.read(id);
            }
            if response.pressed.is_some() && !response.is_double_clicked {
                // Several selected files stay selected, since the user may want to drag them.
                let may_drag = is_selected && modifiers == Modifiers::NONE;
                tab.narrows_to = may_drag.then_some(index);
                if !may_drag {
                    tab.select(index, modifiers.is_ctrl, modifiers.is_shift);
                }
                ui.refresh();
            }
            if response.is_clicked && tab.narrows_to.take() == Some(index) {
                tab.select(index, false, false);
                ui.refresh();
            }
            if response.is_dragged && is_selected && tab.location != Location::Trash {
                let files: Vec<PathBuf> = tab.selection().iter().map(|entry| entry.path.clone()).collect();
                let picture = drag_picture(ui, &mut painter, &tab.entries[index], files.len());
                let content = Copied::Files(CopiedFiles { files, is_cut: false });
                ui.request(Request::Drag(Dragged { content, picture }));
            }
            if response.is_double_clicked {
                event = Some(ViewEvent::Open);
            }
            if let Some(at) = response.menu_at {
                if !is_selected {
                    tab.select(index, false, false);
                }
                event = Some(ViewEvent::FileMenu(at));
            }
            let color = if is_selected {
                style.palette.selected
            } else {
                style.control_color(response, Color::TRANSPARENT)
            };
            ui.canvas.fill_rounded(cell.inset(2.0), RADIUS, color);
            if is_selected {
                ui.canvas
                    .stroke_rounded(cell.inset(2.0), RADIUS, 1.0, style.palette.accent);
            }
            let entry = &tab.entries[index];
            painter.entry(ui, entry, cell);
            if tab.takes_drops && entry.is_folder() && tab.location != Location::Trash {
                let folder = Location::Folder(entry.path.clone());
                event = drop_on(ui, style, &folder, cell).or(event);
            }
        }
        if tab.takes_drops && !has_search && tab.location.takes_files() {
            event = event.or(drop_on(ui, style, &tab.location, area));
        }
        event.or(follow_band(ui, style, tab, grid, content, area))
    });
    tab.scroll = scroll;
    used.or(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_finds_the_files_it_touches() {
        let grid = Grid::new(ViewKind::Icons, TILE_WIDTH * 3.0, 8);
        assert_eq!((grid.columns, grid.height()), (3, TILE_HEIGHT * 3.0));
        let frame = Rect::new(TILE_WIDTH + 1.0, 1.0, TILE_WIDTH, TILE_HEIGHT);
        let touched: Vec<usize> = grid.touching(frame).collect();
        assert_eq!(touched, [1, 2, 4, 5]);
        let below = Rect::new(0.0, TILE_HEIGHT * 2.5, TILE_WIDTH * 9.0, TILE_HEIGHT * 9.0);
        assert_eq!(grid.touching(below).collect::<Vec<_>>(), [6, 7]);
        assert_eq!(Grid::new(ViewKind::List, 1.0, 0).touching(frame).count(), 0);
    }
}

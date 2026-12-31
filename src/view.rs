//! Draws the files of a tab as icons or as a list.

use std::{
    iter,
    path::{Path, PathBuf},
};

use rlibadwaita::widgets::{Style, Thumbnails};
use rtk::{
    Align, Canvas, Color, Point, Rect, Size, TextStyle,
    reader::PartKind,
    window::{Copied, CopiedFiles, Dragged, DropKind, Id, Keysym, Modifiers, Request, Ui},
};
use serde::{Deserialize, Serialize};

use crate::{
    choices::{Caption, ICON_SIZES},
    columns::{Column, Columns},
    entry::{Entry, Kind, Order, TimeStyle},
    places::Location,
    tab::{Step, Tab},
};

const PADDING: f32 = 16.0;
const RADIUS: f32 = 12.0;
/// How much wider the place of a file is than its icon.
const TILE_SIDE_ROOM: f32 = 24.0;
/// Names need some space even below small icons.
const MIN_TILE_WIDTH: f32 = 112.0;
const TILE_GAP: f32 = 6.0;
const TILE_EDGE: f32 = 6.0;
const NAME_GAP: f32 = 5.0;
const NAME_MARGIN: f32 = 6.0;
const MAX_NAME_LINES: usize = 3;
const LINE_HEIGHT: f32 = 20.0;
const CAPTION_HEIGHT: f32 = 17.0;
/// Around the icon of a row.
const ROW_EDGE: f32 = 6.0;
const ROW_GAP: f32 = 8.0;
const COLUMN_HEADER_HEIGHT: f32 = 26.0;
/// Between the list and the edge of the window.
const LIST_MARGIN: f32 = 9.0;
/// The arrow that opens a folder inside the list.
const ARROW_SIZE: f32 = 16.0;
/// How much further to the right the files of an open folder are.
const DEPTH_INDENT: f32 = 20.0;
const COLUMN_GAP: f32 = 6.0;
const STAR_COLUMN: f32 = 34.0;
/// Columns that would leave less than this for a name with its icon are not shown.
const MIN_NAME_WIDTH: f32 = 196.0;
/// The size of the star at the corner of a starred file.
const STAR_ICON: f32 = 16.0;
const LINK_ICON: f32 = 12.0;
const LINK_MARK: f32 = 18.0;
const HIDDEN_OPACITY: f32 = 0.55;
const HOVER_OPACITY: f32 = 0.04;
const BAND_OPACITY: f32 = 0.2;
const PICTURE_RADIUS: f32 = 3.0;
/// Larger pictures take too long to read.
const MAX_PICTURE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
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
    Sort(Column),
    /// Files were dropped on a folder.
    Dropped(Location, CopiedFiles),
    /// Files were held over a folder for a while.
    Rested(Location),
    /// The star of a file was used.
    Star(PathBuf),
    /// A folder opens or closes inside the list.
    Toggle(PathBuf),
}

/// Where each file is, measured from the top of the content.
#[derive(Clone, Debug, PartialEq)]
struct Grid {
    columns: usize,
    /// What a file takes of the width of its column.
    tile_width: f32,
    column_width: f32,
    gap: f32,
    /// Where each row starts, with the end of the last one.
    tops: Vec<f32>,
    count: usize,
}

impl Grid {
    /// Puts files below each other with the same height.
    fn list(width: f32, row_height: f32, count: usize) -> Self {
        Self {
            columns: 1,
            tile_width: width,
            column_width: width,
            gap: ROW_GAP,
            tops: (0..=count).map(|row| row as f32 * (row_height + ROW_GAP)).collect(),
            count,
        }
    }

    /// Puts files next to each other, where a row is as high as its highest file.
    fn icons(width: f32, tile_width: f32, heights: impl ExactSizeIterator<Item = f32>) -> Self {
        let columns = ((width / (tile_width + TILE_GAP)) as usize).max(1);
        let count = heights.len();
        let mut tops = vec![0.0];
        let mut highest: f32 = 0.0;
        let mut top = 0.0;
        for (index, height) in heights.enumerate() {
            highest = highest.max(height);
            if (index + 1) % columns == 0 || index + 1 == count {
                top += highest + TILE_GAP;
                tops.push(top);
                highest = 0.0;
            }
        }
        Self {
            columns,
            tile_width: tile_width.min(width),
            column_width: width / columns as f32,
            gap: TILE_GAP,
            tops,
            count,
        }
    }

    fn height(&self) -> f32 {
        self.tops.last().copied().unwrap_or_default()
    }

    fn cell(&self, index: usize) -> Rect {
        let (row, column) = (index / self.columns, index % self.columns);
        let x = column as f32 * self.column_width + (self.column_width - self.tile_width) / 2.0;
        let (top, end) = (self.tops[row], self.tops[row + 1]);
        Rect::new(x.round(), top, self.tile_width, end - top - self.gap)
    }

    /// Returns the files that touch an area, looking only at its rows.
    fn touching(&self, area: Rect) -> impl Iterator<Item = usize> {
        let rows = self.tops.len() - 1;
        let first = self.tops.partition_point(|top| *top <= area.y).saturating_sub(1);
        let end = self.tops.partition_point(|top| *top < area.bottom()).min(rows);
        let range = first * self.columns..(end * self.columns).min(self.count);
        range.filter(move |index| {
            let shared = self.cell(*index).intersection(&area);
            shared.width > 0.0 && shared.height > 0.0
        })
    }
}

pub fn message(ui: &mut Ui, style: &Style, area: Rect, symbol: &str, title: &str, text: &str) {
    const SYMBOL_SIZE: f32 = 96.0;
    const TITLE_HEIGHT: f32 = 48.0;
    const HEIGHT: f32 = 220.0;
    let place = Rect::centered_at(area.center(), Size::new(area.width - PADDING * 2.0, HEIGHT));
    let (picture, rest) = place.split_top(SYMBOL_SIZE);
    let size = Size::new(SYMBOL_SIZE, SYMBOL_SIZE);
    let picture = Rect::centered_at(picture.center(), size);
    style.picture(ui, symbol, picture, Some(style.palette.dim_text));
    let (_, rest) = rest.split_top(PADDING);
    let (top, rest) = rest.split_top(TITLE_HEIGHT);
    ui.text.draw(ui.canvas, title, top, style.title().align(Align::Center));
    ui.text
        .draw_paragraph(ui.canvas, text, rest, style.text().align(Align::Center), 3);
}

fn show_columns(ui: &mut Ui, style: &Style, area: Rect, look: &Look) -> Option<ViewEvent> {
    let mut event = None;
    let row = RowParts::new(area, look, None);
    let name = (Column::Name, row.name_with_icon());
    for (column, place) in iter::once(name).chain(row.details) {
        let label = column.title();
        let id = Id::new(("column", label));
        let response = ui.sense(id, place);
        ui.describe(id, place, PartKind::Button, &format!("Sort by {label}"));
        let is_used = look.order.by == column;
        let mut text = style.small().weight(rtk::Weight::Bold);
        if response.is_hovered {
            text.color = style.palette.text;
        }
        ui.text.draw(ui.canvas, label, place, text);
        if is_used {
            let x = place.x + ui.text.measure(label, text).width + COLUMN_GAP;
            let arrow = Rect::new(x, place.y, ARROW_SIZE, place.height);
            let is_rising = column.starts_with_largest() == look.order.is_reversed;
            let symbol = if is_rising {
                "pan-up-symbolic"
            } else {
                "pan-down-symbolic"
            };
            style.symbol(ui, symbol, arrow, text.color);
        }
        if response.is_clicked {
            event = Some(ViewEvent::Sort(column));
        }
    }
    event
}

/// The place of a file in a list whose folders open inside it.
#[derive(Clone, Copy)]
struct Branch {
    depth: usize,
    is_open: bool,
}

impl Branch {
    fn of(tab: &Tab, entry: &Entry) -> Option<Self> {
        tab.can_open_folders().then(|| Self {
            depth: tab.depth(entry),
            is_open: tab.is_open(&entry.path),
        })
    }
}

/// The parts of a row in the list.
struct RowParts {
    arrow: Option<Rect>,
    icon: Rect,
    name: Rect,
    details: Vec<(Column, Rect)>,
    star: Option<Rect>,
}

impl RowParts {
    /// Finds the parts, with room for an arrow if folders open inside the list.
    fn new(row: Rect, look: &Look, branch: Option<Branch>) -> Self {
        let arrow = branch.map(|branch| {
            let x = row.x + ROW_EDGE + branch.depth as f32 * DEPTH_INDENT;
            Rect::new(x, row.y, ARROW_SIZE, row.height)
        });
        let icon = Rect::new(
            arrow.map_or(row.x + ROW_EDGE, |arrow| arrow.right()),
            row.y + (row.height - look.icon_px) / 2.0,
            look.icon_px,
            look.icon_px,
        );
        let place = |x: f32, width: f32| Rect::new(x, row.y, width, row.height);
        let star_x = row.right() - ROW_EDGE - STAR_COLUMN;
        let has_star = row.width >= MIN_NAME_WIDTH + STAR_COLUMN + ROW_EDGE * 2.0;
        let mut end = if has_star { star_x } else { row.right() - ROW_EDGE };
        // The last columns go first when there is no room for all of them.
        let mut room = if has_star {
            end - row.x - ROW_EDGE - MIN_NAME_WIDTH
        } else {
            0.0
        };
        let mut fitting = Vec::new();
        for column in look.columns.shown() {
            let width = column.width(look.times);
            room -= width;
            if room < 0.0 {
                break;
            }
            fitting.push((column, width));
        }
        let mut details = Vec::new();
        for (column, width) in fitting.into_iter().rev() {
            end -= width;
            details.push((column, place(end, width - COLUMN_GAP)));
        }
        details.reverse();
        let start = icon.right() + ROW_EDGE;
        Self {
            arrow,
            icon,
            name: place(start, (end - start - COLUMN_GAP).max(0.0)),
            details,
            star: has_star.then(|| place(star_x, STAR_COLUMN)),
        }
    }

    fn name_with_icon(&self) -> Rect {
        Rect::new(
            self.icon.x,
            self.name.y,
            self.name.right() - self.icon.x,
            self.name.height,
        )
    }
}

struct Painter<'a> {
    style: &'a Style,
    look: &'a Look<'a>,
    kind: ViewKind,
    thumbnails: &'a mut Thumbnails,
    /// Whether files show the folder they are in, as search results do.
    base: Option<&'a Path>,
}

impl Painter<'_> {
    fn icon(&mut self, ui: &mut Ui, entry: &Entry, place: Rect) {
        let scale = ui.canvas.scale();
        let is_picture = entry.kind == Kind::Picture && entry.size_bytes <= MAX_PICTURE_BYTES;
        let longest_px = (place.width * scale) as u32;
        let picture = (is_picture && self.look.has_thumbnails)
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

    fn is_starred(&self, entry: &Entry) -> bool {
        self.look.starred.contains(&entry.path)
    }

    fn entry(&mut self, ui: &mut Ui, entry: &Entry, cell: Rect, branch: Option<Branch>) {
        let icon = match self.kind {
            ViewKind::Icons => self.tile(ui, entry, cell),
            ViewKind::List => self.row(ui, entry, cell, branch),
        };
        if self.kind == ViewKind::Icons && self.is_starred(entry) {
            let corner = Point::new(icon.right(), icon.y + STAR_ICON / 2.0);
            let place = Rect::centered_at(corner, Size::new(STAR_ICON, STAR_ICON));
            let accent = self.style.palette.accent;
            self.style.picture(ui, "starred-symbolic", place, Some(accent));
        }
        if entry.is_link {
            let corner = Point::new(icon.right() - LINK_MARK / 2.0, icon.bottom() - LINK_MARK / 2.0);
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
        let icon_px = self.look.icon_px;
        let center = Point::new(cell.center().x, cell.y + TILE_EDGE + icon_px / 2.0);
        let icon = Rect::centered_at(center, Size::new(icon_px, icon_px));
        self.icon(ui, entry, icon);
        let width = cell.width - NAME_MARGIN * 2.0;
        let name = Rect::new(
            cell.x + NAME_MARGIN,
            icon.bottom() + NAME_GAP,
            width,
            LINE_HEIGHT * MAX_NAME_LINES as f32,
        );
        let text = self.text_style(entry).align(Align::Center);
        let lines = ui.text.wrap(&entry.name, text, width, MAX_NAME_LINES);
        for (index, line) in lines.iter().enumerate() {
            let place = Rect::new(name.x, name.y + index as f32 * LINE_HEIGHT, width, LINE_HEIGHT);
            ui.text.draw(ui.canvas, line, place, text);
        }
        let mut top = name.y + lines.len() as f32 * LINE_HEIGHT;
        let small = self.style.small().align(Align::Center);
        for caption in self.look.shown_captions() {
            let place = Rect::new(name.x, top, width, CAPTION_HEIGHT);
            let column = caption.column();
            let text = column
                .map(|column| column.text(entry, self.look.times))
                .unwrap_or_default();
            ui.text.draw(ui.canvas, &text, place, small);
            top += CAPTION_HEIGHT;
        }
        icon
    }

    fn row(&mut self, ui: &mut Ui, entry: &Entry, cell: Rect, branch: Option<Branch>) -> Rect {
        let columns = RowParts::new(cell, self.look, branch);
        if let (Some(place), Some(branch), true) = (columns.arrow, branch, entry.is_folder()) {
            let symbol = if branch.is_open {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            };
            self.style.symbol(ui, symbol, place, self.style.palette.text);
        }
        self.icon(ui, entry, columns.icon);
        let mut name = entry.name.clone();
        let parent = entry.path.parent();
        if let Some(folder) = self.base.and_then(|base| parent?.strip_prefix(base).ok())
            && !folder.as_os_str().is_empty()
        {
            name = format!("{name}  ({})", folder.display());
        }
        ui.text.draw(ui.canvas, &name, columns.name, self.text_style(entry));
        let faded = TextStyle {
            color: self.style.palette.dim_text,
            ..self.style.text()
        };
        for (column, place) in columns.details {
            let text = column.text(entry, self.look.times);
            ui.text.draw(ui.canvas, &text, place, faded);
        }
        if let Some(place) = columns.star {
            let (symbol, color) = if self.is_starred(entry) {
                ("starred-symbolic", self.style.palette.accent)
            } else {
                ("non-starred-symbolic", self.style.palette.dim_text)
            };
            self.style.symbol(ui, symbol, place, color);
        }
        columns.icon
    }
}

/// Returns how wide the place of a file is below which its name stands.
fn tile_width(icon_px: f32) -> f32 {
    (icon_px + TILE_SIDE_ROOM * 2.0).max(MIN_TILE_WIDTH)
}

/// Finds out how high each file is, whose name can need several lines.
fn icon_grid(ui: &mut Ui, style: &Style, tab: &mut Tab, width: f32, look: &Look) -> Grid {
    let tile_width = tile_width(look.icon_px);
    let name_width = tile_width - NAME_MARGIN * 2.0;
    if tab.name_lines.as_ref().is_none_or(|(known, _)| *known != name_width) {
        let mut lines_of = |entry: &Entry| {
            ui.text
                .wrap(&entry.name, style.text(), name_width, MAX_NAME_LINES)
                .len()
        };
        let lines = tab.entries.iter().map(&mut lines_of).collect();
        tab.name_lines = Some((name_width, lines));
    }
    let captions = look.shown_captions().len() as f32 * CAPTION_HEIGHT;
    let base = TILE_EDGE + look.icon_px + NAME_GAP + captions + TILE_EDGE - 1.0;
    let lines = tab.name_lines.as_ref().map_or(&[][..], |(_, lines)| lines);
    Grid::icons(
        width,
        tile_width,
        lines.iter().map(|lines| base + *lines.max(&1) as f32 * LINE_HEIGHT),
    )
}

/// Lets the arrow keys open and close folders inside the list.
fn follow_tree_keys(ui: &mut Ui, tab: &mut Tab) {
    if !tab.can_open_folders() {
        return;
    }
    while ui.shortcut(Modifiers::NONE, Keysym::Right) {
        tab.open_at_cursor();
    }
    while ui.shortcut(Modifiers::NONE, Keysym::Left) {
        tab.close_at_cursor();
    }
}

fn follow_keys(ui: &mut Ui, tab: &mut Tab, grid: &Grid, area_height: f32) {
    let across = grid.columns as isize;
    let rows = grid.tops.len() - 1;
    let row_height = grid.height() / rows.max(1) as f32;
    let page = (area_height / row_height.max(1.0)).max(1.0) as isize * across;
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
    let width = tile_width(painter.look.icon_px);
    let height = painter.look.icon_px + TILE_EDGE + NAME_GAP + LINE_HEIGHT * MAX_NAME_LINES as f32;
    let size = Size::new(width + POINTER_ROOM, height + POINTER_ROOM);
    let picture = Canvas::new(size, ui.canvas.scale());
    let window = std::mem::replace(ui.canvas, picture);
    let tile = Rect::new(POINTER_ROOM, POINTER_ROOM, width, height);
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
        _ => response.has_rested.then(|| ViewEvent::Rested(folder.clone())),
    }
}

/// Lets the pointer draw a frame around files.
fn follow_band(ui: &mut Ui, style: &Style, tab: &mut Tab, grid: &Grid, content: Rect, area: Rect) -> Option<ViewEvent> {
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

/// What the user did, with where the keyboard is.
pub struct Shown {
    pub event: Option<ViewEvent>,
    pub cursor_place: Option<Rect>,
}

/// How the files are shown.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub kind: ViewKind,
    pub icon_px: f32,
    pub order: Order,
    pub starred: &'a [PathBuf],
    pub captions: &'a [Caption],
    pub columns: &'a Columns,
    pub times: TimeStyle,
    pub opens_with_one_click: bool,
    pub has_thumbnails: bool,
}

impl Look<'_> {
    /// Returns the texts below a name, of which larger icons have room for more.
    fn shown_captions(&self) -> &[Caption] {
        let size = ICON_SIZES.iter().filter(|size| **size < self.icon_px).count();
        let end = self.captions.iter().rposition(|caption| *caption != Caption::None);
        &self.captions[..end.map_or(0, |last| last + 1).min(size)]
    }
}

/// Says why there are no files.
pub fn show_nothing(ui: &mut Ui, style: &Style, area: Rect, location: &Location, is_searching: bool) {
    let (symbol, title, text) = match location {
        _ if is_searching => ("edit-find-symbolic", "No Results Found", "Try a different search"),
        Location::Trash => ("user-trash-symbolic", "Trash is Empty", ""),
        Location::Network => (
            "network-server-symbolic",
            "No Known Connections",
            "Enter an address to connect to a network location.",
        ),
        Location::Recent => ("document-open-recent-symbolic", "No Recent Files", ""),
        Location::Starred => (
            "starred-symbolic",
            "No Starred Files",
            "Files with a star are easy to find here",
        ),
        Location::Folder(_) => ("folder-symbolic", "Folder is Empty", ""),
    };
    message(ui, style, area, symbol, title, text);
}

/// Follows the pointer on a file and returns what the user wants with it.
fn follow_file(
    ui: &mut Ui,
    tab: &mut Tab,
    painter: &mut Painter,
    index: usize,
    cell: Rect,
) -> (Color, Option<ViewEvent>) {
    let id = Id::new(("file", index));
    let entry = &tab.entries[index];
    let branch = Branch::of(tab, entry);
    let (star, arrow) = match painter.kind {
        ViewKind::List => {
            let columns = RowParts::new(cell, painter.look, branch);
            (columns.star, columns.arrow.filter(|_| entry.is_folder()))
        }
        ViewKind::Icons => (None, None),
    };
    // The star and the arrow lie on the row, so they take the pointer first.
    let star = star.map(|place| ui.sense(Id::new(("star", index)), place));
    let arrow = arrow.map(|place| ui.sense(Id::new(("arrow", index)), place));
    let response = ui.sense(id, cell);
    let modifiers = ui.input.modifiers;
    let is_selected = tab.is_selected(entry);
    let detail = match branch {
        _ if !entry.is_folder() => "",
        None => "Folder",
        Some(Branch { is_open: true, .. }) => "Expanded folder",
        Some(Branch { is_open: false, .. }) => "Collapsed folder",
    };
    ui.describe_more(id, cell, PartKind::ListItem(is_selected), &entry.name, detail);
    if tab.cursor.as_ref() == Some(&entry.path) {
        ui.read(id);
    }
    let mut event = None;
    if star.is_some_and(|star| star.is_clicked) {
        event = Some(ViewEvent::Star(entry.path.clone()));
    }
    if arrow.is_some_and(|arrow| arrow.is_clicked) {
        event = Some(ViewEvent::Toggle(entry.path.clone()));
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
        let picture = drag_picture(ui, painter, &tab.entries[index], files.len());
        let content = Copied::Files(CopiedFiles { files, is_cut: false });
        ui.request(Request::Drag(Dragged { content, picture }));
    }
    let is_opened = if painter.look.opens_with_one_click {
        response.is_clicked && modifiers == Modifiers::NONE
    } else {
        response.is_double_clicked
    };
    if is_opened {
        event = Some(ViewEvent::Open);
    }
    if let Some(at) = response.menu_at {
        if !is_selected {
            tab.select(index, false, false);
        }
        event = Some(ViewEvent::FileMenu(at));
    }
    let palette = &painter.style.palette;
    let color = if is_selected {
        palette.selected
    } else if response.is_hovered {
        palette.text.with_opacity(HOVER_OPACITY)
    } else {
        Color::TRANSPARENT
    };
    (color, event)
}

/// Draws the files and returns what the user wants with them.
pub fn show(ui: &mut Ui, style: &Style, area: Rect, tab: &mut Tab, look: &Look, thumbnails: &mut Thumbnails) -> Shown {
    const FOCUS_WIDTH: f32 = 2.0;
    if let Some(problem) = &tab.problem {
        let title = "This Folder Cannot Be Shown";
        message(ui, style, area, "dialog-error-symbolic", title, problem);
        return Shown {
            event: None,
            cursor_place: None,
        };
    }
    // Closing a folder takes files away, so it comes before every file gets its place.
    follow_tree_keys(ui, tab);
    let has_search = tab.is_searching();
    let mut event = None;
    let mut area = area;
    let (side, top) = match look.kind {
        ViewKind::Icons => (PADDING, PADDING),
        ViewKind::List => (LIST_MARGIN + PADDING, PADDING),
    };
    let width = (area.width - side * 2.0).max(1.0);
    if look.kind == ViewKind::List {
        let (header, rest) = area.split_top(COLUMN_HEADER_HEIGHT);
        let header = Rect::new(header.x + side, header.y, width, header.height);
        event = show_columns(ui, style, header, look);
        area = rest;
    }
    if tab.entries.is_empty() && !tab.is_loading {
        show_nothing(ui, style, area, &tab.location, has_search);
    }
    let grid = match look.kind {
        ViewKind::Icons => icon_grid(ui, style, tab, width, look),
        ViewKind::List => {
            let row_height = (look.icon_px + ROW_EDGE * 2.0).max(LINE_HEIGHT + ROW_EDGE * 2.0);
            Grid::list(width, row_height, tab.entries.len())
        }
    };
    follow_keys(ui, tab, &grid, area.height);
    let cursor = tab.cursor.as_ref();
    let cursor = tab.entries.iter().position(|entry| Some(&entry.path) == cursor);
    if let Some(index) = cursor.filter(|_| std::mem::take(&mut tab.reveals_cursor)) {
        let cell = grid.cell(index);
        tab.scroll.reveal(cell.y, cell.height + top * 2.0, area.height);
    }
    let base = tab.location.folder().map(Path::to_owned).filter(|_| has_search);
    let mut painter = Painter {
        style,
        look,
        kind: look.kind,
        thumbnails,
        base: base.as_deref(),
    };
    let height = grid.height() + top * 2.0;
    let mut scroll = std::mem::take(&mut tab.scroll);
    let mut cursor_place = None;
    let used = scroll.show(ui, style, area, height, |ui, content| {
        let content = Rect::new(content.x + side, content.y + top, width, grid.height());
        let visible = area.translated(-content.x, -content.y);
        let mut event = None;
        let has_focus = ui.is_focus_shown() && ui.has_focus(Id::new("files"));
        for index in grid.touching(visible) {
            let cell = grid.cell(index).translated(content.x, content.y);
            let (color, wanted) = follow_file(ui, tab, &mut painter, index, cell);
            event = wanted.or(event);
            ui.canvas.fill_rounded(cell, RADIUS, color);
            if cursor == Some(index) {
                cursor_place = Some(cell);
            }
            if has_focus && cursor == Some(index) {
                let ring = style.palette.accent;
                ui.canvas.stroke_rounded(cell, RADIUS, FOCUS_WIDTH, ring);
            }
            let entry = &tab.entries[index];
            painter.entry(ui, entry, cell, Branch::of(tab, entry));
            if tab.takes_drops && entry.is_folder() && tab.location != Location::Trash {
                let folder = Location::Folder(entry.path.clone());
                // A folder that is dragged itself stays closed.
                let is_dragged = tab.is_selected(entry);
                let dropped = drop_on(ui, style, &folder, cell);
                let dropped = dropped.filter(|event| !is_dragged || !matches!(event, ViewEvent::Rested(_)));
                event = dropped.or(event);
            }
        }
        if tab.takes_drops && !has_search && tab.location.takes_files() {
            event = event.or(drop_on(ui, style, &tab.location, area));
        }
        event.or(follow_band(ui, style, tab, &grid, content, area))
    });
    tab.scroll = scroll;
    Shown {
        event: used.or(event),
        cursor_place,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TILE: Size = Size::new(100.0, 80.0);

    #[test]
    fn a_frame_finds_the_files_it_touches() {
        let width = (TILE.width + TILE_GAP) * 3.0;
        let grid = Grid::icons(width, TILE.width, vec![TILE.height; 8].into_iter());
        assert_eq!((grid.columns, grid.height()), (3, (TILE.height + TILE_GAP) * 3.0));
        let frame = Rect::new(
            TILE.width + TILE_GAP * 2.0,
            1.0,
            TILE.width + TILE_GAP,
            TILE.height + TILE_GAP,
        );
        let touched: Vec<usize> = grid.touching(frame).collect();
        assert_eq!(touched, [1, 2, 4, 5]);
        let below = Rect::new(0.0, TILE.height * 2.5, width * 3.0, TILE.height * 9.0);
        assert_eq!(grid.touching(below).collect::<Vec<_>>(), [6, 7]);
        assert_eq!(Grid::list(1.0, 1.0, 0).touching(frame).count(), 0);
    }

    #[test]
    fn a_long_name_makes_only_its_own_row_higher() {
        const LONG: f32 = TILE.height + LINE_HEIGHT;
        let heights = [TILE.height, LONG, TILE.height, TILE.height];
        let grid = Grid::icons((TILE.width + TILE_GAP) * 2.0, TILE.width, heights.into_iter());
        assert_eq!((grid.cell(0).height, grid.cell(1).height), (LONG, LONG));
        assert_eq!(grid.cell(3).height, TILE.height);
    }

    #[test]
    fn larger_icons_have_room_for_more_captions() {
        let captions = [Caption::Size, Caption::None, Caption::Kind];
        let columns = Columns::default();
        let look = |icon_px: f32, captions| Look {
            kind: ViewKind::Icons,
            icon_px,
            order: Order::default(),
            starred: &[],
            captions,
            columns: &columns,
            times: TimeStyle::default(),
            opens_with_one_click: false,
            has_thumbnails: true,
        };
        let counts = ICON_SIZES.map(|icon_px| look(icon_px, &captions).shown_captions().len());
        assert_eq!(counts, [0, 1, 2, 3, 3]);
        assert!(look(ICON_SIZES[3], &[Caption::None; 3]).shown_captions().is_empty());
    }
}

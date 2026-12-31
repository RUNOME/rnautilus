//! The parts around the files: places, path, search and running work.

use std::path::Path;

use rlibadwaita::widgets::{FieldEvent, HeaderBar, MenuItem, ScrollArea, Style, TextField, flat_button, symbol_button};
use rtk::{
    Align, Color, Point, Rect, Size,
    reader::PartKind,
    window::{Copied, CopiedFiles, DropKind, Id, Ui},
};
use runome_settings_daemon::client::drives::Drive;

use crate::{
    job::Job,
    places::{Device, Location, Place},
    query::{Age, Group, Narrowing, Query},
    servers::{Address, connection_name},
    tab::{Step, Tab},
};

const MIN_SIDEBAR_WIDTH: f32 = 180.0;
const MAX_SIDEBAR_WIDTH: f32 = 260.0;
/// The button that changes the view with the arrow beside it.
pub const VIEW_BUTTON_WIDTH: f32 = 58.0;
/// Narrower windows show only the files.
pub const MIN_SIDEBAR_WINDOW: f32 = 620.0;
const SEARCH_FIELD: &str = "search";
const PLACE_HEIGHT: f32 = 38.0;
/// The space for the line between two groups of places.
const SECTION_GAP: f32 = 13.0;
const LIST_EDGE: f32 = 4.0;
const PADDING: f32 = 6.0;
const RADIUS: f32 = 8.0;
const PATH_RADIUS: f32 = 9.0;
const SYMBOL_WIDTH: f32 = 38.0;
const PATH_PADDING: f32 = 10.0;
const SEPARATOR_WIDTH: f32 = 14.0;
const JOB_HEIGHT: f32 = 44.0;
const JOB_BAR_WIDTH: f32 = 180.0;
const JOB_BAR_HEIGHT: f32 = 6.0;
const JOB_BUTTON: f32 = 32.0;
const STATUS_HEIGHT: f32 = 28.0;
const STATUS_MARGIN: f32 = 4.0;
const STATUS_RADIUS: f32 = 12.0;

/// What the user did with a place.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaceEvent {
    Go(Location),
    /// Opens a disk that nobody used yet.
    OpenDrive(Drive),
    /// Opens a folder on a server that is not connected yet.
    Connect(Address),
    Eject(Device),
    Dropped(Location, CopiedFiles),
    /// The place in the list whose menu opens.
    Menu(usize, Point),
}

/// Returns how wide the list of places is beside the files.
pub fn sidebar_width(window_width: f32) -> f32 {
    const SHARE: f32 = 0.2;
    (window_width * SHARE)
        .clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
        .round()
}

/// Draws the list of places.
pub fn sidebar(
    ui: &mut Ui,
    style: &Style,
    area: Rect,
    scroll: &mut ScrollArea,
    places: &[Place],
    current: &Location,
) -> Option<PlaceEvent> {
    let sections = places.iter().filter(|place| place.starts_section).count();
    let height = places.len() as f32 * PLACE_HEIGHT + sections as f32 * SECTION_GAP + LIST_EDGE * 2.0;
    scroll.show(ui, style, area, height, |ui, content| {
        let mut event = None;
        let mut y = content.y + LIST_EDGE;
        // A bookmark can lead to the same folder as a server below it.
        let current = places.iter().position(|place| place.location.as_ref() == Some(current));
        for (index, place) in places.iter().enumerate() {
            if place.starts_section {
                let line = Rect::new(
                    content.x + PADDING,
                    y + SECTION_GAP / 2.0,
                    content.width - PADDING * 2.0,
                    1.0,
                );
                ui.canvas.fill(line, style.palette.control_hover);
                y += SECTION_GAP;
            }
            let row = Rect::new(content.x + PADDING, y, content.width - PADDING * 2.0, PLACE_HEIGHT);
            y += PLACE_HEIGHT;
            let is_current = current == Some(index);
            event = show_place(ui, style, row, place, index, is_current).or(event);
        }
        event
    })
}

fn show_place(
    ui: &mut Ui,
    style: &Style,
    row: Rect,
    place: &Place,
    index: usize,
    is_current: bool,
) -> Option<PlaceEvent> {
    let mut event = None;
    let mounted = place.device.as_ref().filter(|device| device.is_open());
    // The button lies on the row, so it takes the pointer first.
    let eject = Rect::new(row.right() - PLACE_HEIGHT, row.y, PLACE_HEIGHT, PLACE_HEIGHT).inset(PADDING / 2.0);
    let eject_id = Id::new(("eject", index));
    let ejecting = mounted.map(|_| ui.sense(eject_id, eject));
    let id = Id::new(("place", index));
    let response = ui.sense(id, row);
    ui.describe(id, row, PartKind::ListItem(is_current), &place.name);
    if mounted.is_some() {
        ui.describe(eject_id, eject, PartKind::Button, &format!("Eject {}", place.name));
    }
    let kinds: &[DropKind] = if place.location.as_ref().is_some_and(Location::takes_files) {
        &[DropKind::Files]
    } else {
        &[]
    };
    let drop = ui.drop_area(row, kinds);
    if let (Some(Copied::Files(files)), Some(location)) = (drop.dropped, &place.location) {
        event = Some(PlaceEvent::Dropped(location.clone(), files));
    } else if drop.has_rested {
        event = place.location.clone().map(PlaceEvent::Go);
    }
    let at_rest = if drop.is_over {
        style.palette.selected
    } else if is_current {
        style.palette.control
    } else {
        Color::TRANSPARENT
    };
    ui.canvas
        .fill_rounded(row.inset(1.0), RADIUS, style.control_color(response, at_rest));
    let (symbol, name) = row.split_left(SYMBOL_WIDTH);
    style.symbol(ui, place.symbol, symbol, style.palette.text);
    let taken = if mounted.is_some() { PLACE_HEIGHT } else { PADDING };
    let name = Rect::new(name.x, name.y, name.width - taken, name.height);
    ui.text.draw(ui.canvas, &place.name, name, style.text());
    if let Some(at) = response.menu_at {
        event = Some(PlaceEvent::Menu(index, at));
    }
    if response.is_clicked {
        event = match (&place.location, &place.device, &place.address) {
            (Some(location), ..) => Some(PlaceEvent::Go(location.clone())),
            (None, Some(Device::Drive(drive)), _) => Some(PlaceEvent::OpenDrive(drive.clone())),
            (None, _, Some(address)) => Some(PlaceEvent::Connect(address.clone())),
            (None, _, None) => None,
        };
    }
    if let (Some(ejecting), Some(device)) = (ejecting, mounted) {
        let color = style.control_color(ejecting, Color::TRANSPARENT);
        ui.canvas.fill_rounded(eject, RADIUS, color);
        style.symbol(ui, "media-eject-symbolic", eject, style.palette.text);
        if ejecting.is_clicked {
            event = Some(PlaceEvent::Eject(device.clone()));
        }
    }
    event
}

/// Returns the folders of a path with their names, starting at the closest known place.
fn path_parts(location: &Location, home: Option<&Path>) -> Vec<(String, Location)> {
    let Some(folder) = location.folder() else {
        return vec![(location.name(), location.clone())];
    };
    let mut parts = Vec::new();
    for ancestor in folder.ancestors() {
        let part = Location::Folder(ancestor.to_owned());
        parts.push((part.name(), part));
        if Some(ancestor) == home || connection_name(ancestor).is_some() {
            break;
        }
    }
    parts.reverse();
    parts
}

/// What the user did in the path bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathEvent {
    /// Opens the menu of the folder below this button.
    Menu(Rect),
    /// Opens the menu of the search below this button.
    Filters(Rect),
    /// Wants to type a path.
    Type,
}

/// Returns the symbol of the place where a path starts.
fn start_symbol(location: &Location) -> Option<&'static str> {
    match location {
        Location::Folder(path) if Some(path) == std::env::home_dir().as_ref() => Some("user-home-symbolic"),
        Location::Folder(path) if path.parent().is_none() => Some("drive-harddisk-symbolic"),
        Location::Folder(_) => None,
        Location::Recent => Some("document-open-recent-symbolic"),
        Location::Starred => Some("starred-symbolic"),
        Location::Network => Some("network-server-symbolic"),
        Location::Trash => Some("user-trash-symbolic"),
    }
}

/// Draws the path as buttons and returns the folder the user picked, or what else they want.
fn path_bar(ui: &mut Ui, style: &Style, area: Rect, location: &Location) -> (Option<Location>, Option<PathEvent>) {
    const SYMBOL_SIZE: f32 = 16.0;
    const SYMBOL_GAP: f32 = 5.0;
    ui.canvas.fill_rounded(area, PATH_RADIUS, style.palette.control);
    let mut event = None;
    let (bar, more) = area.split_left(area.width - area.height);
    let more = more.inset(1.0);
    let id = Id::new("folder-menu");
    if symbol_button(ui, style, id, more, "view-more-symbolic", false).is_clicked {
        event = Some(PathEvent::Menu(more));
    }
    let area = Rect::new(bar.x + PADDING / 2.0, bar.y, bar.width - PADDING, bar.height);
    let home = std::env::home_dir();
    let parts = path_parts(location, home.as_deref());
    let symbols: Vec<_> = parts.iter().map(|(_, part)| start_symbol(part)).collect();
    let mut widths = Vec::new();
    for ((name, _), symbol) in parts.iter().zip(&symbols) {
        let symbol_width = symbol.map_or(0.0, |_| SYMBOL_SIZE + SYMBOL_GAP);
        widths.push(ui.text.measure(name, style.bold()).width + PATH_PADDING * 2.0 + symbol_width);
    }
    // The end of a long path matters more than its start.
    let mut first = 0;
    let total = |first: usize| {
        let separators = (widths.len() - first - 1) as f32 * SEPARATOR_WIDTH;
        widths[first..].iter().sum::<f32>() + separators
    };
    while first + 1 < parts.len() && total(first) > area.width {
        first += 1;
    }
    let mut x = area.x;
    let mut chosen = None;
    for index in first..parts.len() {
        let (name, part) = &parts[index];
        if index > first {
            let place = Rect::new(x, area.y, SEPARATOR_WIDTH, area.height);
            let faded = style.small().align(Align::Center);
            ui.text.draw(ui.canvas, "/", place, faded);
            x += SEPARATOR_WIDTH;
        }
        let width = widths[index].min(area.right() - x);
        let place = Rect::new(x, area.y, width, area.height).inset(2.0);
        x += width;
        let is_last = index + 1 == parts.len();
        let mut text = style.bold();
        if !is_last {
            text.color = style.palette.dim_text;
            let id = Id::new(("path", index));
            let response = ui.sense(id, place);
            ui.describe(id, place, PartKind::Button, name);
            let color = style.control_color(response, Color::TRANSPARENT);
            ui.canvas.fill_rounded(place, RADIUS, color);
            if response.is_clicked {
                chosen = Some(part.clone());
            }
        }
        let (_, mut inside) = place.split_left(PATH_PADDING - 2.0);
        if let Some(symbol) = symbols[index] {
            let (picture, rest) = inside.split_left(SYMBOL_SIZE);
            style.symbol(ui, symbol, picture, text.color);
            (_, inside) = rest.split_left(SYMBOL_GAP);
        }
        ui.text.draw(ui.canvas, name, inside, text);
    }
    // The rest of the bar lets people type a path.
    if ui.sense(Id::new("path-bar"), bar).is_clicked && chosen.is_none() {
        event = Some(PathEvent::Type);
    }
    (chosen, event)
}

/// Draws a folder with a magnifying glass before it.
fn draw_folder_search(ui: &mut Ui, place: Rect, color: Color) {
    const SYMBOL_SIZE: f32 = 16.0;
    const LINE_WIDTH: f32 = 2.0;
    const FOLDER: [(f32, f32); 7] = [
        (6.0, 14.0),
        (2.0, 14.0),
        (2.0, 3.0),
        (6.5, 3.0),
        (8.0, 5.0),
        (14.0, 5.0),
        (14.0, 6.5),
    ];
    const LENS: Rect = Rect::new(7.5, 7.5, 6.0, 6.0);
    const HANDLE: [(f32, f32); 2] = [(12.5, 12.5), (14.8, 14.8)];
    let start = Rect::centered_at(place.center(), Size::new(SYMBOL_SIZE, SYMBOL_SIZE));
    let points = |line: &[(f32, f32)]| -> Vec<Point> {
        let points = line.iter();
        points.map(|(x, y)| Point::new(start.x + x, start.y + y)).collect()
    };
    let lens = Rect::new(start.x + LENS.x, start.y + LENS.y, LENS.width, LENS.height);
    ui.canvas.stroke_lines(&points(&FOLDER), LINE_WIDTH, color);
    ui.canvas.stroke_rounded(lens, lens.width / 2.0, LINE_WIDTH, color);
    ui.canvas.stroke_lines(&points(&HANDLE), LINE_WIDTH, color);
}

/// Draws two sliders.
fn draw_sliders(ui: &mut Ui, place: Rect, color: Color) {
    const SYMBOL_SIZE: f32 = 16.0;
    const LINE_WIDTH: f32 = 2.0;
    const LINES: [Rect; 2] = [
        Rect::new(1.0, 4.0, 8.0, LINE_WIDTH),
        Rect::new(7.0, 10.0, 8.0, LINE_WIDTH),
    ];
    const KNOBS: [Rect; 2] = [Rect::new(9.5, 2.5, 5.0, 5.0), Rect::new(1.5, 8.5, 5.0, 5.0)];
    let start = Rect::centered_at(place.center(), Size::new(SYMBOL_SIZE, SYMBOL_SIZE));
    let moved = |part: Rect| Rect::new(start.x + part.x, start.y + part.y, part.width, part.height);
    for line in LINES {
        ui.canvas.fill(moved(line), color);
    }
    for knob in KNOBS {
        ui.canvas
            .stroke_rounded(moved(knob), knob.width / 2.0, LINE_WIDTH, color);
    }
}

/// Lists how the hits of a search can be narrowed down.
pub fn filter_items<A>(query: &Query, action: impl Fn(Narrowing) -> A) -> Vec<MenuItem<A>> {
    let ages = Age::ALL.into_iter().map(|age| {
        let item = MenuItem::new(age.label(), "", action(Narrowing::Age(age)));
        item.choice(age == query.age)
    });
    let groups = Group::ALL.into_iter().map(|group| {
        let item = MenuItem::new(group.label(), "", action(Narrowing::Group(group)));
        item.choice(group == query.group)
    });
    let mut items = vec![MenuItem::Heading("Last Changed")];
    items.extend(ages);
    items.extend([MenuItem::Line, MenuItem::Heading("Type")]);
    items.extend(groups);
    items
}

/// Draws the button that searches in the open folder and returns whether it was used.
pub fn search_button(ui: &mut Ui, style: &Style, place: Rect, is_searching: bool) -> bool {
    let name = "Search Current Folder";
    let response = flat_button(ui, style, Id::new("find"), place, name, is_searching);
    draw_folder_search(ui, place, style.palette.text);
    response.is_clicked
}

/// What the user did with the button that changes the view.
pub struct ViewButton {
    pub changes_view: bool,
    pub shows_menu: bool,
    pub menu_place: Rect,
}

/// Draws the button that changes the view, with an arrow for more beside it.
pub fn view_button(ui: &mut Ui, style: &Style, area: Rect, symbol: &str) -> ViewButton {
    const LINE_HEIGHT: f32 = 22.0;
    let (view, arrow) = area.split_left(HeaderBar::BUTTON_SIZE);
    let changes_view = symbol_button(ui, style, Id::new("view"), view, symbol, false).is_clicked;
    let line = Rect::new(arrow.x, area.center().y - LINE_HEIGHT / 2.0, 1.0, LINE_HEIGHT);
    ui.canvas.fill(line, style.palette.control_hover);
    let (_, menu_place) = arrow.split_left(1.0);
    ui.name_next("View Options");
    let id = Id::new("view-menu");
    ViewButton {
        changes_view,
        shows_menu: symbol_button(ui, style, id, menu_place, "pan-down-symbolic", false).is_clicked,
        menu_place,
    }
}

/// Draws the buttons that go through the folders that were open before.
pub fn step_buttons(ui: &mut Ui, style: &Style, header: &mut HeaderBar, tab: &mut Tab) {
    let steps: [(_, _, _, fn(&mut Tab)); 2] = [
        ("back", "go-previous-symbolic", tab.can_go_back(), Tab::go_back),
        ("forward", "go-next-symbolic", tab.can_go_forward(), Tab::go_forward),
    ];
    for (name, symbol, is_possible, step) in steps {
        let place = header.place_start(HeaderBar::BUTTON_SIZE);
        if !is_possible {
            style.symbol(ui, symbol, place, style.palette.control_hover);
        } else if symbol_button(ui, style, Id::new(name), place, symbol, false).is_clicked {
            step(tab);
            ui.refresh();
        }
    }
}

/// Returns whether the keys belong to the open search.
pub fn is_typing_search(ui: &Ui, tab: &Tab) -> bool {
    tab.search.is_some() && ui.has_focus(Id::new(SEARCH_FIELD))
}

pub fn toggle_search(ui: &mut Ui, tab: &mut Tab, field: &mut TextField) {
    if tab.search.is_some() {
        tab.set_search(None);
    } else {
        tab.set_search(Some(Query::default()));
        field.set_text("");
        focus_search(ui);
    }
}

/// Puts typed letters at the end of what the search looks for.
pub fn search_typed(ui: &mut Ui, tab: &mut Tab, field: &mut TextField, letters: &str) {
    tab.change_search(|query| query.text.push_str(letters));
    let text = tab.search.as_ref().map(|query| query.text.clone()).unwrap_or_default();
    let end = text.len();
    field.set_text(text);
    field.select(end, end);
    focus_search(ui);
    ui.refresh();
}

pub fn focus_search(ui: &mut Ui) {
    ui.focus(Id::new(SEARCH_FIELD));
}

/// Draws the search field with its buttons, and returns the place of the one for filters if it was used.
fn search_field(ui: &mut Ui, style: &Style, place: Rect, tab: &mut Tab, field: &mut TextField) -> Option<Rect> {
    const SYMBOL_WIDTH: f32 = 34.0;
    const BUTTON_WIDTH: f32 = 28.0;
    let query = tab.search.clone().unwrap_or_default();
    // Each tab has a search of its own.
    if field.text() != query.text {
        field.set_text(query.text.clone());
    }
    let (symbol, rest) = place.split_left(SYMBOL_WIDTH);
    let (rest, filters) = rest.split_left(rest.width - BUTTON_WIDTH - PADDING / 2.0);
    let (filters, _) = filters.split_left(BUTTON_WIDTH);
    let (line, clear) = rest.split_left(rest.width - BUTTON_WIDTH);
    // The buttons lie on the field, so they take the pointer first.
    let [clear_id, filters_id] = ["clear-search", "search-filters"].map(Id::new);
    let has_text = !query.text.is_empty();
    let clearing = has_text.then(|| ui.sense(clear_id, clear));
    let filtering = ui.sense(filters_id, filters);
    match field.show_inside(ui, style, Id::new(SEARCH_FIELD), place, line, "Search current folder") {
        Some(FieldEvent::Changed) => tab.change_search(|query| field.text().clone_into(&mut query.text)),
        Some(FieldEvent::Submitted) => {
            ui.focus(Id::new("files"));
            tab.step(Step::First, false);
        }
        Some(FieldEvent::Dismissed) => {
            tab.set_search(None);
            ui.refresh();
        }
        None => {}
    }
    draw_folder_search(ui, symbol, style.palette.text);
    let color = |is_hovered| {
        if is_hovered {
            style.palette.text
        } else {
            style.palette.dim_text
        }
    };
    if let Some(clearing) = clearing {
        ui.describe(clear_id, clear, PartKind::Button, "Clear Search");
        style.symbol(ui, "edit-clear-symbolic", clear, color(clearing.is_hovered));
        if clearing.is_clicked {
            tab.change_search(|query| query.text.clear());
            focus_search(ui);
            ui.refresh();
        }
    }
    ui.describe(filters_id, filters, PartKind::Button, "Filter Search Results");
    let filters_color = if query.has_filters() {
        style.palette.accent
    } else {
        color(filtering.is_hovered)
    };
    draw_sliders(ui, filters, filters_color);
    filtering.is_clicked.then_some(filters)
}

/// Draws where the tab is, or the open search in its place.
pub fn path_or_search(
    ui: &mut Ui,
    style: &Style,
    place: Rect,
    tab: &mut Tab,
    field: &mut TextField,
) -> Option<PathEvent> {
    if tab.search.is_none() {
        let (location, event) = path_bar(ui, style, place, &tab.location);
        if let Some(location) = location {
            tab.go_to(location);
            ui.refresh();
        }
        return event;
    }
    search_field(ui, style, place, tab, field).map(PathEvent::Filters)
}

/// Draws the running work at the bottom of an area and returns the rest.
pub fn job_bars<'a>(ui: &mut Ui, style: &Style, area: Rect, jobs: impl Iterator<Item = &'a Job>) -> Rect {
    let mut rest = area;
    for (index, job) in jobs.enumerate() {
        let (above, row) = rest.split_top(rest.height - JOB_HEIGHT);
        rest = above;
        ui.canvas.fill(row, style.palette.header_bar);
        let (_, inside) = row.split_left(PATH_PADDING * 2.0);
        ui.text.draw(ui.canvas, job.label, inside, style.text());
        let stop = Rect::new(
            row.right() - JOB_BUTTON - PADDING,
            row.y + (JOB_HEIGHT - JOB_BUTTON) / 2.0,
            JOB_BUTTON,
            JOB_BUTTON,
        );
        let id = Id::new(("stop-job", index));
        if symbol_button(ui, style, id, stop, "window-close-symbolic", false).is_clicked {
            job.stop();
        }
        let progress = job.progress();
        if progress.total_bytes == 0 {
            continue;
        }
        let bar = Rect::new(
            stop.x - PATH_PADDING - JOB_BAR_WIDTH,
            row.center().y - JOB_BAR_HEIGHT / 2.0,
            JOB_BAR_WIDTH,
            JOB_BAR_HEIGHT,
        );
        let share = (progress.done_bytes as f64 / progress.total_bytes as f64).min(1.0) as f32;
        let radius = JOB_BAR_HEIGHT / 2.0;
        ui.canvas.fill_rounded(bar, radius, style.palette.control);
        let (done, _) = bar.split_left(bar.width * share);
        ui.canvas.fill_rounded(done, radius, style.palette.accent);
    }
    rest
}

/// Draws a short note in the corner of an area.
pub fn status(ui: &mut Ui, style: &Style, area: Rect, text: &str) {
    let text_style = style.text().align(Align::Center);
    let width = ui.text.measure(text, text_style).width + PATH_PADDING * 2.0;
    let size = Size::new(width.min(area.width - STATUS_MARGIN * 2.0), STATUS_HEIGHT);
    let rect = Rect::new(
        area.right() - size.width - STATUS_MARGIN,
        area.bottom() - size.height - STATUS_MARGIN,
        size.width,
        size.height,
    );
    ui.canvas.fill_rounded(rect, STATUS_RADIUS, style.palette.header_bar);
    ui.text.draw(ui.canvas, text, rect.inset(2.0), text_style);
    ui.describe_text(rect, PartKind::Text, text);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_path_starts_at_the_home_folder_or_the_computer() {
        let names = |path: &str| {
            let location = Location::Folder(PathBuf::from(path));
            let parts = path_parts(&location, Some(Path::new("/home/me")));
            parts.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(names("/home/me/a/b"), ["me", "a", "b"]);
        assert_eq!(names("/usr/bin"), ["Computer", "usr", "bin"]);
        assert_eq!(path_parts(&Location::Trash, None).len(), 1);
    }
}

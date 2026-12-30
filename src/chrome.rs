//! The parts around the files: places, path, search and running work.

use std::path::Path;

use rlibadwaita::widgets::{FieldEvent, HeaderBar, ScrollArea, Style, TextField, symbol_button};
use rtk::{
    Align, Color, Rect, Size,
    reader::PartKind,
    window::{Copied, CopiedFiles, DropKind, Id, Ui},
};
use runome_settings_daemon::client::drives::Drive;

use crate::{
    job::Job,
    places::{Location, Place},
    tab::{Step, Tab},
};

pub const SIDEBAR_WIDTH: f32 = 210.0;
/// Narrower windows show only the files.
pub const MIN_SIDEBAR_WINDOW: f32 = 620.0;
const SEARCH_FIELD: &str = "search";
const PLACE_HEIGHT: f32 = 36.0;
const PADDING: f32 = 6.0;
const RADIUS: f32 = 8.0;
const SYMBOL_WIDTH: f32 = 40.0;
const PATH_PADDING: f32 = 10.0;
const SEPARATOR_WIDTH: f32 = 14.0;
const JOB_HEIGHT: f32 = 44.0;
const JOB_BAR_WIDTH: f32 = 180.0;
const JOB_BAR_HEIGHT: f32 = 6.0;
const JOB_BUTTON: f32 = 32.0;
const STATUS_HEIGHT: f32 = 30.0;
const STATUS_MARGIN: f32 = 10.0;

/// What the user did with a place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceEvent {
    Go(Location),
    /// Opens a disk that nobody used yet.
    OpenDrive(Drive),
    Eject(Drive),
    Dropped(Location, CopiedFiles),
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
    let height = places.len() as f32 * PLACE_HEIGHT + PADDING * 2.0;
    scroll.show(ui, style, area, height, |ui, content| {
        let mut event = None;
        for (index, place) in places.iter().enumerate() {
            let y = content.y + PADDING + index as f32 * PLACE_HEIGHT;
            let row = Rect::new(content.x + PADDING, y, content.width - PADDING * 2.0, PLACE_HEIGHT);
            let mounted = place.drive.as_ref().filter(|drive| drive.folder.is_some());
            // The button lies on the row, so it takes the pointer first.
            let eject = Rect::new(row.right() - PLACE_HEIGHT, row.y, PLACE_HEIGHT, PLACE_HEIGHT).inset(PADDING / 2.0);
            let ejecting = mounted.map(|_| ui.sense(Id::new(("eject", index)), eject));
            let id = Id::new(("place", index));
            let response = ui.sense(id, row);
            let is_current = place.location.as_ref() == Some(current);
            ui.describe(id, row, PartKind::ListItem(is_current), &place.name);
            if mounted.is_some() {
                let name = format!("Eject {}", place.name);
                ui.describe(Id::new(("eject", index)), eject, PartKind::Button, &name);
            }
            let kinds: &[DropKind] = if place.location.as_ref().is_some_and(Location::takes_files) {
                &[DropKind::Files]
            } else {
                &[]
            };
            let drop = ui.drop_area(row, kinds);
            if let (Some(Copied::Files(files)), Some(location)) = (drop.dropped, &place.location) {
                event = Some(PlaceEvent::Dropped(location.clone(), files));
            }
            let at_rest = if drop.is_over {
                style.palette.selected
            } else if place.location.as_ref() == Some(current) {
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
            if response.is_clicked {
                event = match (&place.location, &place.drive) {
                    (Some(location), _) => Some(PlaceEvent::Go(location.clone())),
                    (None, Some(drive)) => Some(PlaceEvent::OpenDrive(drive.clone())),
                    (None, None) => None,
                };
            }
            if let (Some(ejecting), Some(drive)) = (ejecting, mounted) {
                let color = style.control_color(ejecting, Color::TRANSPARENT);
                ui.canvas.fill_rounded(eject, RADIUS, color);
                style.symbol(ui, "media-eject-symbolic", eject, style.palette.text);
                if ejecting.is_clicked {
                    event = Some(PlaceEvent::Eject(drive.clone()));
                }
            }
        }
        event
    })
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
        if Some(ancestor) == home {
            break;
        }
    }
    parts.reverse();
    parts
}

/// Draws the path as buttons and returns the folder the user picked.
fn path_bar(ui: &mut Ui, style: &Style, area: Rect, location: &Location) -> Option<Location> {
    ui.canvas.fill_rounded(area, RADIUS, style.palette.control);
    let area = Rect::new(area.x + PADDING, area.y, area.width - PADDING * 2.0, area.height);
    let home = std::env::home_dir();
    let parts = path_parts(location, home.as_deref());
    let mut widths = Vec::new();
    for (name, _) in &parts {
        widths.push(ui.text.measure(name, style.bold()).width + PATH_PADDING * 2.0);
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
            ui.text.draw(ui.canvas, "/", place, style.small().align(Align::Center));
            x += SEPARATOR_WIDTH;
        }
        let width = widths[index].min(area.right() - x);
        let place = Rect::new(x, area.y, width, area.height).inset(2.0);
        let is_last = index + 1 == parts.len();
        let mut text = style.bold().align(Align::Center);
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
        ui.text.draw(ui.canvas, name, place, text);
        x += width;
    }
    chosen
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
        tab.set_search(Some(String::new()));
        field.set_text("");
        ui.focus(Id::new(SEARCH_FIELD));
    }
}

/// Draws where the tab is, or the open search in its place.
pub fn path_or_search(ui: &mut Ui, style: &Style, place: Rect, tab: &mut Tab, field: &mut TextField) {
    if tab.search.is_none() {
        if let Some(location) = path_bar(ui, style, place, &tab.location) {
            tab.go_to(location);
            ui.refresh();
        }
        return;
    }
    match field.show(ui, style, Id::new(SEARCH_FIELD), place, "Search in this folder") {
        Some(FieldEvent::Changed) => tab.set_search(Some(field.text().to_owned())),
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
}

/// Draws the running work at the bottom of an area and returns the rest.
pub fn job_bars(ui: &mut Ui, style: &Style, area: Rect, jobs: &[Job]) -> Rect {
    let mut rest = area;
    for (index, job) in jobs.iter().enumerate() {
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
    let text_style = style.small().align(Align::Center);
    let width = ui.text.measure(text, text_style).width + PATH_PADDING * 2.0;
    let size = Size::new(width.min(area.width - STATUS_MARGIN * 2.0), STATUS_HEIGHT);
    let rect = Rect::new(
        area.right() - size.width - STATUS_MARGIN,
        area.bottom() - size.height - STATUS_MARGIN,
        size.width,
        size.height,
    );
    ui.canvas.fill_rounded(rect, RADIUS, style.palette.popover);
    ui.canvas
        .stroke_rounded(rect, RADIUS, 1.0, style.palette.popover_border);
    ui.text.draw(ui.canvas, text, rect, text_style);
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

//! Asks for the name of a file.

use std::path::{Path, PathBuf};

use rlibadwaita::widgets::{ButtonKind, FieldEvent, Style, TextField, button};
use rtk::{
    Color, Rect, Size,
    window::{Id, Keysym, Modifiers, Ui},
};

const WIDTH: f32 = 380.0;
const PADDING: f32 = 24.0;
const GAP: f32 = 12.0;
const TITLE_HEIGHT: f32 = 32.0;
const NOTE_HEIGHT: f32 = 24.0;
const CONTROL_HEIGHT: f32 = 36.0;
const RADIUS: f32 = 15.0;
const SHADE_OPACITY: f32 = 0.45;
/// The longest name disks can keep.
const MAX_NAME_BYTES: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    NewFolder,
    Rename(PathBuf),
}

#[derive(Debug)]
pub struct NameDialog {
    pub purpose: Purpose,
    folder: PathBuf,
    field: TextField,
    is_new: bool,
}

/// What the user decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameEvent {
    Chosen(PathBuf),
    Cancelled,
}

/// Returns why a name cannot be used.
fn problem_with(folder: &Path, name: &str) -> Option<&'static str> {
    if name.contains('/') {
        Some("A name cannot contain a slash.")
    } else if name == "." || name == ".." {
        Some("This name means a folder to the system.")
    } else if name.len() > MAX_NAME_BYTES {
        Some("This name is too long.")
    } else if folder.join(name).symlink_metadata().is_ok() {
        Some("There is a file with this name already.")
    } else {
        None
    }
}

impl NameDialog {
    pub fn new_folder(folder: PathBuf) -> Self {
        Self {
            purpose: Purpose::NewFolder,
            folder,
            field: TextField::default(),
            is_new: true,
        }
    }

    pub fn rename(path: &Path, is_folder: bool) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy();
        let mut field = TextField::new(name.clone());
        // The ending stays when the user types another name.
        let stem = Path::new(&*name).file_stem()?.len();
        field.select(0, if is_folder { name.len() } else { stem });
        Some(Self {
            purpose: Purpose::Rename(path.to_owned()),
            folder: path.parent()?.to_owned(),
            field,
            is_new: true,
        })
    }

    /// Draws the dialog last, over everything else.
    pub fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<NameEvent> {
        let id = Id::new("file-name");
        if std::mem::take(&mut self.is_new) {
            ui.focus(id);
        }
        let (title, accept) = match self.purpose {
            Purpose::NewFolder => ("New Folder", "Create"),
            Purpose::Rename(_) => ("Rename", "Rename"),
        };
        let area = ui.area;
        ui.canvas.fill(area, Color::BLACK.with_opacity(SHADE_OPACITY));
        let height = PADDING * 2.0 + TITLE_HEIGHT + GAP + CONTROL_HEIGHT * 2.0 + NOTE_HEIGHT;
        let size = Size::new(WIDTH.min(area.width - GAP * 2.0), height);
        let rect = Rect::centered_at(area.center(), size);
        ui.canvas.fill_rounded(rect, RADIUS, style.palette.popover);
        ui.canvas
            .stroke_rounded(rect, RADIUS, 1.0, style.palette.popover_border);
        let (top, rest) = rect.inset(PADDING).split_top(TITLE_HEIGHT + GAP);
        let (top, _) = top.split_top(TITLE_HEIGHT);
        ui.text
            .draw(ui.canvas, title, top, style.title().align(rtk::Align::Center));
        let (field, rest) = rest.split_top(CONTROL_HEIGHT);
        let (note, buttons) = rest.split_top(NOTE_HEIGHT);
        let event = self.field.show(ui, style, id, field, "Name");

        let name = self.field.text().trim().to_owned();
        let path = self.folder.join(&name);
        let is_unchanged = matches!(&self.purpose, Purpose::Rename(old) if *old == path);
        let problem = problem_with(&self.folder, &name).filter(|_| !name.is_empty() && !is_unchanged);
        if let Some(problem) = problem {
            ui.text.draw(ui.canvas, problem, note, style.small());
        }
        let (left, right) = buttons.split_left((buttons.width - GAP) / 2.0);
        let (_, right) = right.split_left(GAP);
        let cancel = button(ui, style, Id::new("name-cancel"), left, "Cancel", ButtonKind::Normal);
        let accept = button(ui, style, Id::new("name-accept"), right, accept, ButtonKind::Suggested);
        let is_dismissed = event == Some(FieldEvent::Dismissed) || ui.shortcut(Modifiers::NONE, Keysym::Escape);
        if cancel.is_clicked || is_dismissed {
            return Some(NameEvent::Cancelled);
        }
        let is_accepted = accept.is_clicked || event == Some(FieldEvent::Submitted);
        if !is_accepted || name.is_empty() || problem.is_some() {
            return None;
        }
        Some(if is_unchanged {
            NameEvent::Cancelled
        } else {
            NameEvent::Chosen(path)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_cannot_be_used_are_refused() {
        let folder = Path::new("/usr");
        for name in ["a/b", "..", "bin"] {
            assert!(problem_with(folder, name).is_some(), "{name}");
        }
        assert!(problem_with(folder, &"x".repeat(MAX_NAME_BYTES + 1)).is_some());
        assert_eq!(problem_with(folder, "a new name.txt"), None);
    }
}

//! Dialogs to make archives, look into them and ask for their passwords.

use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    thread,
};

use rlibadwaita::widgets::{ButtonKind, FieldEvent, ScrollArea, Style, TextField, button, switch, symbol_button};
use rtk::{
    Align, Rect, Size,
    reader::PartKind,
    window::{Id, Keysym, Modifiers, Ui, Waker},
};

use crate::{
    archive::{self, Failure, Format, Item, Packing, Password, Recipe},
    dialog::{self, CONTROL_HEIGHT, GAP, PADDING, TITLE_HEIGHT},
    entry::size_text,
    files,
    name_dialog::problem_with,
};

const WIDTH: f32 = 440.0;
const NOTE_HEIGHT: f32 = 24.0;
const FORMATS: [(Format, &str); 5] = [
    (Format::Zip, "zip"),
    (Format::SevenZip, "7z"),
    (Format::Tar(Packing::Gzip), "tar.gz"),
    (Format::Tar(Packing::Xz), "tar.xz"),
    (Format::Tar(Packing::Zstd), "tar.zst"),
];

fn is_dismissed(ui: &mut Ui) -> bool {
    ui.shortcut(Modifiers::NONE, Keysym::Escape)
}

/// A field for a password with a button that shows the letters.
#[derive(Debug)]
struct PasswordField {
    field: TextField,
    is_shown: bool,
}

impl PasswordField {
    fn new() -> Self {
        Self {
            field: TextField::secret(),
            is_shown: false,
        }
    }

    fn show(&mut self, ui: &mut Ui, style: &Style, id: Id, row: Rect, hint: &str) -> Option<FieldEvent> {
        let (place, eye) = row.split_left(row.width - CONTROL_HEIGHT - GAP / 2.0);
        let (_, eye) = eye.split_left(GAP / 2.0);
        // The Tab key visits controls in this order.
        let event = self.field.show(ui, style, id, place, hint);
        let symbol = if self.is_shown {
            "view-conceal-symbolic"
        } else {
            "view-reveal-symbolic"
        };
        if symbol_button(ui, style, Id::new("show-password"), eye, symbol, false).is_clicked {
            self.is_shown = !self.is_shown;
            self.field.set_secret(!self.is_shown);
            ui.focus(id);
            ui.refresh();
        }
        event
    }
}

/// Asks for the name, kind and password of a new archive.
#[derive(Debug)]
pub struct CompressDialog {
    files: Vec<PathBuf>,
    folder: PathBuf,
    name: TextField,
    format: Format,
    password: PasswordField,
    hides_names: bool,
    is_new: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CompressEvent {
    Chosen(Recipe),
    Cancelled,
}

impl CompressDialog {
    pub fn new(files: Vec<PathBuf>, folder: PathBuf) -> Self {
        let name = match &files[..] {
            [only] if only.is_dir() => only.file_name(),
            [only] => only.file_stem(),
            _ => folder.file_name(),
        };
        let name = name.map_or_else(|| "Archive".to_owned(), |name| name.to_string_lossy().into_owned());
        let mut field = TextField::new(name.clone());
        field.select(0, name.len());
        Self {
            files,
            folder,
            name: field,
            format: Format::Zip,
            password: PasswordField::new(),
            hides_names: false,
            is_new: true,
        }
    }

    fn recipe(&self) -> Recipe {
        let name = format!("{}{}", self.name.text().trim(), self.format.ending());
        let password = Password::new(self.password.field.text()).filter(|_| self.format.has_passwords());
        Recipe {
            files: self.files.clone(),
            target: self.folder.join(name),
            format: self.format,
            hides_names: self.hides_names && password.is_some() && self.format.can_hide_names(),
            password,
        }
    }

    fn show_formats(&mut self, ui: &mut Ui, style: &Style, row: Rect) {
        const FORMAT_GAP: f32 = 6.0;
        let count = FORMATS.len() as f32;
        let width = (row.width - FORMAT_GAP * (count - 1.0)) / count;
        for (index, (format, label)) in FORMATS.into_iter().enumerate() {
            let place = Rect::new(row.x + index as f32 * (width + FORMAT_GAP), row.y, width, row.height);
            let kind = if self.format == format {
                ButtonKind::Suggested
            } else {
                ButtonKind::Normal
            };
            if button(ui, style, Id::new(("format", label)), place, label, kind).is_clicked {
                self.format = format;
                ui.refresh();
            }
        }
    }

    /// Draws the dialog last, over everything else.
    pub fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<CompressEvent> {
        let name_id = Id::new("archive-name");
        if std::mem::take(&mut self.is_new) {
            ui.focus(name_id);
        }
        let rows = CONTROL_HEIGHT * 5.0 + GAP * 3.0 + NOTE_HEIGHT;
        let height = PADDING * 2.0 + TITLE_HEIGHT + GAP + rows;
        let rest = dialog::frame(ui, style, "Compress", Size::new(WIDTH, height));
        let (field, rest) = rest.split_top(CONTROL_HEIGHT);
        let mut event = self.name.show(ui, style, name_id, field, "Name");
        let (note, rest) = rest.split_top(NOTE_HEIGHT);
        let recipe = self.recipe();
        let has_name = !self.name.text().trim().is_empty();
        let file_name = recipe.target.file_name().unwrap_or_default().to_string_lossy();
        let problem = has_name.then(|| match self.name.text().contains('/') {
            true => problem_with(&self.folder, self.name.text()),
            false => problem_with(&self.folder, &file_name),
        });
        let problem = problem.flatten();
        let text = problem.map_or_else(|| file_name.into_owned(), str::to_owned);
        ui.text.draw(ui.canvas, &text, note, style.small());

        let (formats, rest) = rest.split_top(CONTROL_HEIGHT);
        self.show_formats(ui, style, formats);
        let (_, rest) = rest.split_top(GAP);
        let (password, rest) = rest.split_top(CONTROL_HEIGHT);
        let (hiding, rest) = rest.split_top(CONTROL_HEIGHT);
        if self.format.has_passwords() {
            let hint = "Password, if you want one";
            event = self
                .password
                .show(ui, style, Id::new("archive-password"), password, hint)
                .or(event);
        } else {
            let text = "Choose zip or 7z to protect the files with a password";
            ui.text.draw(ui.canvas, text, password, style.small());
        }
        if self.format.can_hide_names() && !self.password.field.text().is_empty() {
            ui.text.draw(ui.canvas, "Hide the file names too", hiding, style.text());
            ui.name_next("Hide the file names too");
            if switch(ui, style, Id::new("hide-names"), hiding, self.hides_names) {
                self.hides_names = !self.hides_names;
            }
        }
        let (_, rest) = rest.split_top(GAP);
        let (left, right) = dialog::two_buttons(rest.split_top(CONTROL_HEIGHT).0);
        let cancel = button(ui, style, Id::new("pack-cancel"), left, "Cancel", ButtonKind::Normal);
        let accept = button(
            ui,
            style,
            Id::new("pack-accept"),
            right,
            "Compress",
            ButtonKind::Suggested,
        );
        if cancel.is_clicked || event == Some(FieldEvent::Dismissed) || is_dismissed(ui) {
            return Some(CompressEvent::Cancelled);
        }
        let is_accepted = accept.is_clicked || event == Some(FieldEvent::Submitted);
        let is_possible = has_name && problem.is_none();
        (is_accepted && is_possible).then(|| CompressEvent::Chosen(self.recipe()))
    }
}

/// What a password opens the way for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Look,
    Unpack(PathBuf),
}

#[derive(Debug)]
pub struct PasswordDialog {
    pub archive: PathBuf,
    pub purpose: Purpose,
    was_wrong: bool,
    password: PasswordField,
    is_new: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PasswordEvent {
    Given(Password),
    Cancelled,
}

impl PasswordDialog {
    pub fn new(archive: PathBuf, purpose: Purpose, was_wrong: bool) -> Self {
        Self {
            archive,
            purpose,
            was_wrong,
            password: PasswordField::new(),
            is_new: true,
        }
    }

    /// Draws the dialog last, over everything else.
    pub fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<PasswordEvent> {
        let id = Id::new("unlock-password");
        if std::mem::take(&mut self.is_new) {
            ui.focus(id);
        }
        let height = PADDING * 2.0 + TITLE_HEIGHT + GAP * 2.0 + CONTROL_HEIGHT * 2.0 + NOTE_HEIGHT * 2.0;
        let rest = dialog::frame(ui, style, "Password Needed", Size::new(WIDTH, height));
        let (text, rest) = rest.split_top(NOTE_HEIGHT);
        let name = self.archive.file_name().unwrap_or_default().to_string_lossy();
        let question = format!("“{name}” is protected with a password.");
        ui.text
            .draw(ui.canvas, &question, text, style.text().align(Align::Center));
        let (_, rest) = rest.split_top(GAP);
        let (field, rest) = rest.split_top(CONTROL_HEIGHT);
        let event = self.password.show(ui, style, id, field, "Password");
        let (note, rest) = rest.split_top(NOTE_HEIGHT);
        let is_empty = self.password.field.text().is_empty();
        if self.was_wrong && is_empty {
            let red = rtk::TextStyle {
                color: style.palette.error_text,
                ..style.small()
            };
            ui.text.draw(ui.canvas, "This password is wrong. Try again.", note, red);
        }
        let (left, right) = dialog::two_buttons(rest.split_top(CONTROL_HEIGHT).0);
        let cancel = button(ui, style, Id::new("unlock-cancel"), left, "Cancel", ButtonKind::Normal);
        let accept = button(
            ui,
            style,
            Id::new("unlock-accept"),
            right,
            "Unlock",
            ButtonKind::Suggested,
        );
        if cancel.is_clicked || event == Some(FieldEvent::Dismissed) || is_dismissed(ui) {
            return Some(PasswordEvent::Cancelled);
        }
        let is_accepted = accept.is_clicked || event == Some(FieldEvent::Submitted);
        let password = Password::new(self.password.field.text()).filter(|_| is_accepted);
        password.map(PasswordEvent::Given)
    }
}

/// Shows what is in an archive.
#[derive(Debug)]
pub struct ArchiveView {
    pub archive: PathBuf,
    pub password: Option<Password>,
    result: Receiver<Result<Vec<Item>, Failure>>,
    items: Option<Vec<Item>>,
    problem: Option<String>,
    scroll: ScrollArea,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveEvent {
    UnpackHere,
    UnpackElsewhere,
    /// The names in it are protected.
    Locked,
    Closed,
}

impl ArchiveView {
    /// Reads the archive in the background, because a large one takes a while.
    pub fn open(archive: PathBuf, password: Option<Password>, waker: Waker) -> io::Result<Self> {
        let (sender, result) = channel();
        let (file, key) = (archive.clone(), password.clone());
        thread::Builder::new().name("archive".to_owned()).spawn(move || {
            let items = archive::list(&file, key.as_ref());
            // The dialog may be closed by now.
            if sender.send(items).is_ok() {
                waker.wake();
            }
        })?;
        Ok(Self {
            archive,
            password,
            result,
            items: None,
            problem: None,
            scroll: ScrollArea::default(),
        })
    }

    fn summary(&self) -> String {
        let Some(items) = &self.items else {
            return "Reading the archive…".to_owned();
        };
        let count = items.iter().filter(|item| !item.is_folder).count();
        let files = if count == 1 {
            "1 file".to_owned()
        } else {
            format!("{count} files")
        };
        let sizes = items.iter().filter(|item| !item.is_folder);
        let total: Option<u64> = sizes.map(|item| item.size_bytes).sum();
        total.map_or_else(
            || files.clone(),
            |bytes| format!("{files}, {} unpacked", size_text(bytes)),
        )
    }

    /// Draws the dialog last, over everything else.
    pub fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<ArchiveEvent> {
        const SIZE: Size = Size::new(620.0, 480.0);
        match self.result.try_recv() {
            Ok(Ok(items)) => self.items = Some(items),
            Ok(Err(Failure::Locked)) => return Some(ArchiveEvent::Locked),
            Ok(Err(Failure::Broken(error))) => {
                self.problem = Some(format!("It cannot be read: {}.", files::reason(&error)));
            }
            Err(_) => {}
        }
        let name = self
            .archive
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let rest = dialog::frame(ui, style, &name, SIZE);
        let (list, bottom) = rest.split_top(rest.height - CONTROL_HEIGHT - GAP);
        let (note, list) = list.split_top(NOTE_HEIGHT);
        let centered = style.small().align(Align::Center);
        let text = self.problem.clone().unwrap_or_else(|| self.summary());
        ui.text.draw(ui.canvas, &text, note, centered);
        self.show_items(ui, style, list);

        let (_, bottom) = bottom.split_top(GAP);
        let width = (bottom.width - GAP * 2.0) / 3.0;
        let place = |index: f32| Rect::new(bottom.x + index * (width + GAP), bottom.y, width, bottom.height);
        let close = button(
            ui,
            style,
            Id::new("archive-close"),
            place(0.0),
            "Close",
            ButtonKind::Normal,
        );
        if close.is_clicked || is_dismissed(ui) {
            return Some(ArchiveEvent::Closed);
        }
        self.items.as_ref()?;
        let elsewhere = button(
            ui,
            style,
            Id::new("archive-elsewhere"),
            place(1.0),
            "Extract To…",
            ButtonKind::Normal,
        );
        let here = button(
            ui,
            style,
            Id::new("archive-here"),
            place(2.0),
            "Extract Here",
            ButtonKind::Suggested,
        );
        if elsewhere.is_clicked {
            Some(ArchiveEvent::UnpackElsewhere)
        } else if here.is_clicked || ui.shortcut(Modifiers::NONE, Keysym::Return) {
            Some(ArchiveEvent::UnpackHere)
        } else {
            None
        }
    }

    fn show_items(&mut self, ui: &mut Ui, style: &Style, area: Rect) {
        const ROW_HEIGHT: f32 = 28.0;
        const ICON_SIZE: f32 = 16.0;
        const SIZE_WIDTH: f32 = 90.0;
        const RADIUS: f32 = 9.0;
        ui.canvas.fill_rounded(area, RADIUS, style.palette.card);
        let area = area.inset(GAP / 2.0);
        let items = self.items.as_deref().unwrap_or_default();
        let height = items.len() as f32 * ROW_HEIGHT;
        self.scroll.show(ui, style, area, height, |ui, content| {
            // Archives can hold many thousand files, of which only some are drawn.
            let first = ((area.y - content.y) / ROW_HEIGHT).max(0.0) as usize;
            let count = (area.height / ROW_HEIGHT) as usize + 2;
            for (index, item) in items.iter().enumerate().skip(first).take(count) {
                let y = content.y + index as f32 * ROW_HEIGHT;
                let row = Rect::new(content.x + GAP, y, content.width - GAP * 2.0, ROW_HEIGHT);
                let symbol = if item.is_folder {
                    "folder-symbolic"
                } else {
                    "text-x-generic-symbolic"
                };
                let (icon, rest) = row.split_left(ICON_SIZE);
                style.symbol(ui, symbol, icon, style.palette.dim_text);
                let (_, rest) = rest.split_left(GAP);
                let (name, size) = rest.split_left(rest.width - SIZE_WIDTH);
                let path = Path::new(&item.name).display().to_string();
                ui.text.draw(ui.canvas, path.trim_end_matches('/'), name, style.text());
                ui.describe_text(row, PartKind::Text, &path);
                if let Some(bytes) = item.size_bytes.filter(|_| !item.is_folder) {
                    let end = style.small().align(Align::End);
                    ui.text.draw(ui.canvas, &size_text(bytes), size, end);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_only_used_where_the_kind_allows_it() {
        let mut dialog = CompressDialog::new(vec![PathBuf::from("/nowhere/a.txt")], PathBuf::from("/nowhere"));
        dialog.password.field.set_text("rusty nail");
        dialog.hides_names = true;
        let zip = dialog.recipe();
        assert_eq!(zip.target, PathBuf::from("/nowhere/a.zip"));
        assert!(zip.password.is_some() && !zip.hides_names);
        dialog.format = Format::SevenZip;
        assert!(dialog.recipe().hides_names);
        dialog.format = Format::Tar(Packing::Xz);
        let tar = dialog.recipe();
        assert_eq!(tar.target, PathBuf::from("/nowhere/a.tar.xz"));
        assert!(tar.password.is_none() && !tar.hides_names);
    }

    #[test]
    fn passwords_do_not_show_up_in_messages() {
        let password = Password::new("rusty nail").expect("the text is not empty");
        assert!(!format!("{password:?}").contains("rusty"));
    }
}

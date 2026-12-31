//! Shows what is in an archive without unpacking it.

use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    thread,
};

use rlibadwaita::widgets::{ButtonKind, Dialog, Page, SheetBar, SheetEvent, SheetRoom, Style, button};
use rtk::{
    Align, Rect,
    reader::PartKind,
    window::{Id, Ui, Waker},
};

use super::{Decision, FileDialog, name_of};
use crate::{
    archive::{self, Failure, Item, Password},
    entry::{items_text, size_text},
    files,
};

const ROOM: SheetRoom = SheetRoom {
    width: 620.0,
    margin: 24.0,
};
const BUTTON_HEIGHT: f32 = 34.0;
const ROW_HEIGHT: f32 = 30.0;
const ICON_SIZE: f32 = 16.0;
const SIZE_WIDTH: f32 = 90.0;
const GAP: f32 = 10.0;

pub struct ArchiveView {
    archive: PathBuf,
    password: Option<Password>,
    result: Receiver<Result<Vec<Item>, Failure>>,
    items: Option<Vec<Item>>,
    problem: Option<String>,
    dialog: Dialog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wish {
    Unpack,
    UnpackElsewhere,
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
            dialog: Dialog::default(),
        })
    }

    fn summary(&self) -> String {
        let Some(items) = &self.items else {
            return "Reading the archive…".to_owned();
        };
        let files = items.iter().filter(|item| !item.is_folder);
        let count = items_text(files.clone().count());
        let total: Option<u64> = files.map(|item| item.size_bytes).sum();
        total.map_or_else(
            || count.clone(),
            |bytes| format!("{count}, {} unpacked", size_text(bytes)),
        )
    }

    fn show_rows(&self, page: &mut Page) -> Option<Wish> {
        page.explanation(&self.problem.clone().unwrap_or_else(|| self.summary()));
        let items = self.items.as_ref()?;
        let mut wish = None;
        let places = page.columns(2, BUTTON_HEIGHT);
        let buttons = [
            ("Extract", ButtonKind::Suggested, Wish::Unpack),
            ("Extract to…", ButtonKind::Normal, Wish::UnpackElsewhere),
        ];
        for (place, (label, kind, wanted)) in places.into_iter().zip(buttons) {
            if button(page.ui, page.style, Id::new(("archive", label)), place, label, kind).is_clicked {
                wish = Some(wanted);
            }
        }
        let list = page.space(items.len() as f32 * ROW_HEIGHT);
        for (index, item) in items.iter().enumerate() {
            let row = Rect::new(list.x, list.y + index as f32 * ROW_HEIGHT, list.width, ROW_HEIGHT);
            // Archives can hold many thousand files, of which only some are drawn.
            if page.is_visible(row) {
                show_item(page.ui, page.style, row, item);
            }
        }
        wish
    }
}

fn show_item(ui: &mut Ui, style: &Style, row: Rect, item: &Item) {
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

impl FileDialog for ArchiveView {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        match self.result.try_recv() {
            Ok(Ok(items)) => self.items = Some(items),
            Ok(Err(Failure::Locked)) => return Some(Decision::Locked(self.archive.clone(), self.password.clone())),
            Ok(Err(Failure::Broken(error))) => {
                self.problem = Some(format!("It cannot be read: {}.", files::reason(&error)));
            }
            Err(_) => {}
        }
        let name = name_of(&self.archive);
        let bar = SheetBar {
            title: &name,
            room: ROOM,
            start: None,
            end: None,
        };
        let mut dialog = std::mem::take(&mut self.dialog);
        let (wish, event) = dialog.show_sheet(ui, style, bar, |page| self.show_rows(page));
        self.dialog = dialog;
        if event == Some(SheetEvent::Closed) {
            return Some(Decision::Closed);
        }
        let (archive, password) = (self.archive.clone(), self.password.clone());
        Some(match wish? {
            Wish::UnpackElsewhere => Decision::UnpackElsewhere(archive, password),
            Wish::Unpack => Decision::Unpack {
                to: archive.parent()?.to_owned(),
                archive,
                password,
            },
        })
    }
}

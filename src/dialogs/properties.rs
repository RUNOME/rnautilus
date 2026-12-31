//! Shows everything that is known about files.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

use rlibadwaita::widgets::{
    ButtonKind, Chooser, ChooserEvent, Dialog, Page, RowContent, SheetBar, SheetEvent, SheetRoom, Style, Thumbnails,
};
use rtk::{
    Align, Rect, Size,
    file_types::{FileTypes, kind_name},
    window::{Ui, Waker},
};
use rustix::fs::statvfs;

use super::{Decision, FileDialog};
use crate::{
    entry::{Entry, Kind, TimeStyle, items_text, size_text},
    files, owners,
    permissions::{self, Who},
};

const ICON_SIZE: f32 = 96.0;
const NAME_HEIGHT: f32 = 24.0;
const MAX_NAME_LINES: usize = 3;
const LINE_HEIGHT: f32 = 20.0;

/// How much is in some files and folders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Amount {
    files: usize,
    bytes: u64,
}

/// Adds up what is in a folder as long as the dialog is open.
fn measure(path: &Path, amount: &mut Amount, dialog: &Weak<()>) {
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if dialog.strong_count() == 0 {
            return;
        }
        let Ok(data) = entry.metadata() else {
            continue;
        };
        amount.files += 1;
        if data.is_dir() {
            measure(&entry.path(), amount, dialog);
        } else {
            amount.bytes += data.len();
        }
    }
}

fn measure_all(folders: &[PathBuf], mut amount: Amount, dialog: &Weak<()>, sender: &Sender<Amount>, waker: &Waker) {
    for folder in folders {
        measure(folder, &mut amount, dialog);
    }
    // The dialog may be closed by now.
    if sender.send(amount).is_ok() {
        waker.wake();
    }
}

pub struct Properties {
    entries: Vec<Entry>,
    is_starred: bool,
    times: TimeStyle,
    /// What the files are, in words.
    kind: String,
    /// Whether the folder of the files is not the one that the window shows.
    shows_folder: bool,
    amount: Option<Amount>,
    amounts: Receiver<Amount>,
    /// Tells those who still measure that the dialog is open.
    _is_open: Arc<()>,
    thumbnails: Option<Thumbnails>,
    is_at_permissions: bool,
    picking: Option<(Who, Chooser)>,
    problem: String,
    dialog: Dialog,
}

/// What the user wants from the rows.
enum Wish {
    ShowPermissions,
    PickAccess(Who),
    FlipProgram,
    Spread,
}

fn titled(title: &str) -> RowContent<'_> {
    RowContent {
        title,
        ..RowContent::default()
    }
}

/// Says what kind of file something is, the way the list of all kinds does.
fn describe_kind(entries: &[Entry]) -> String {
    let [entry] = entries else {
        return String::new();
    };
    if entry.is_folder() {
        return "Folder".to_owned();
    }
    if entry.kind == Kind::BrokenLink {
        return entry.kind.name().to_owned();
    }
    let kind = FileTypes::load().of_file(&entry.path);
    kind_name(&kind).unwrap_or(kind)
}

impl Properties {
    pub fn new(entries: Vec<Entry>, is_starred: bool, shows_folder: bool, times: TimeStyle, waker: Waker) -> Self {
        let is_open = Arc::new(());
        let (sender, amounts) = channel();
        let folders: Vec<PathBuf> = entries
            .iter()
            .filter(|entry| entry.is_folder() && !entry.is_link)
            .map(|entry| entry.path.clone())
            .collect();
        let known = Amount {
            files: 0,
            bytes: entries
                .iter()
                .filter(|entry| !entry.is_folder())
                .map(|entry| entry.size_bytes)
                .sum(),
        };
        let mut amount = Some(known);
        if !folders.is_empty() {
            let dialog = Arc::downgrade(&is_open);
            let measuring = waker.clone();
            let work = move || measure_all(&folders, known, &dialog, &sender, &measuring);
            amount = None;
            if let Err(error) = thread::Builder::new().name("measure".to_owned()).spawn(work) {
                tracing::warn!(%error, "The folders cannot be measured");
            }
        }
        Self {
            kind: describe_kind(&entries),
            thumbnails: Thumbnails::start(waker)
                .inspect_err(|error| tracing::warn!(%error, "The picture is not shown"))
                .ok(),
            entries,
            is_starred,
            times,
            shows_folder,
            amount,
            amounts,
            _is_open: is_open,
            is_at_permissions: false,
            picking: None,
            problem: String::new(),
            dialog: Dialog::default(),
        }
    }

    fn only(&self) -> Option<&Entry> {
        match &self.entries[..] {
            [entry] => Some(entry),
            _ => None,
        }
    }

    fn has_folder(&self) -> bool {
        self.entries.iter().any(Entry::is_folder)
    }

    fn amount_text(&self) -> String {
        let Some(amount) = self.amount else {
            return "Calculating…".to_owned();
        };
        let size = size_text(amount.bytes);
        if self.has_folder() {
            format!("{}, with size {size}", items_text(amount.files))
        } else {
            size
        }
    }

    fn show_icon(&mut self, page: &mut Page) {
        let place = page.space(ICON_SIZE);
        let place = Rect::centered_at(place.center(), Size::new(ICON_SIZE, ICON_SIZE));
        let Some(entry) = self.entries.first() else {
            return;
        };
        let scale = page.ui.canvas.scale();
        if let Some(thumbnails) = self.thumbnails.as_mut().filter(|_| entry.kind == Kind::Picture) {
            thumbnails.update();
            let longest_px = (ICON_SIZE * scale) as u32;
            if let Some(picture) = thumbnails.get(&entry.path, entry.modified_at, longest_px) {
                let size = Size::new(picture.width() as f32 / scale, picture.height() as f32 / scale);
                page.ui
                    .canvas
                    .draw_picture(&picture, Rect::centered_at(place.center(), size));
                return;
            }
        }
        page.style.picture(page.ui, entry.kind.icon(), place, None);
    }

    fn show_title(&mut self, page: &mut Page) {
        self.show_icon(page);
        let name = match &self.entries[..] {
            [entry] => entry.name.clone(),
            several => items_text(several.len()),
        };
        let bold = page.style.bold().align(Align::Center);
        let width = page.space(0.0).width;
        let lines = page.ui.text.wrap(&name, bold, width, MAX_NAME_LINES).len();
        let place = page.space(NAME_HEIGHT * lines as f32);
        page.ui
            .text
            .draw_paragraph(page.ui.canvas, &name, place, bold, MAX_NAME_LINES);
        let centered = page.style.text().align(Align::Center);
        let details = [self.kind.clone(), self.amount_text()];
        let details: Vec<&String> = details.iter().filter(|text| !text.is_empty()).collect();
        let place = page.space(LINE_HEIGHT * details.len() as f32);
        for (index, text) in details.into_iter().enumerate() {
            let line = Rect::new(place.x, place.y + index as f32 * LINE_HEIGHT, place.width, LINE_HEIGHT);
            page.ui.text.draw(page.ui.canvas, text, line, centered);
        }
    }

    /// Returns where the files are, in words.
    fn places(&self) -> Vec<(&'static str, String)> {
        let Some(entry) = self.entries.first() else {
            return Vec::new();
        };
        let mut places = Vec::new();
        if let Some(item) = &entry.trashed {
            let origin = item.origin.parent().unwrap_or(Path::new("/"));
            places.push(("Original Folder", origin.display().to_string()));
        } else if let Some(folder) = entry.path.parent().filter(|_| self.shows_folder) {
            places.push(("Parent Folder", folder.display().to_string()));
        }
        if let Some(entry) = self.only().filter(|entry| entry.is_link)
            && let Ok(target) = fs::read_link(&entry.path)
        {
            places.push(("Link Target", target.display().to_string()));
        }
        if self.only().is_some_and(Entry::is_folder)
            && let Ok(disk) = statvfs(&entry.path)
        {
            places.push(("Free Space", size_text(disk.f_bavail * disk.f_frsize)));
        }
        places
    }

    fn show_main(&mut self, page: &mut Page) -> Option<Wish> {
        self.show_title(page);
        let places = self.places();
        if !places.is_empty() {
            page.group("", places.len());
            for (name, value) in places {
                page.property(name, &value);
            }
        }
        if let Some(entry) = self.only() {
            let times = [
                ("Accessed", entry.accessed_at),
                ("Modified", entry.modified_at),
                ("Created", entry.created_at),
            ];
            let times: Vec<(&str, String)> = times
                .into_iter()
                .map(|(name, time)| (name, self.times.full_text(time)))
                .filter(|(_, text)| !text.is_empty())
                .collect();
            page.group("", times.len());
            for (name, text) in times {
                page.property(name, &text);
            }
        }
        if self.entries.iter().any(|entry| entry.trashed.is_some()) {
            return None;
        }
        page.group("", 1);
        let access = self.shared(permissions::own_access);
        let is_used = page.choice(titled("Permissions"), access);
        is_used.then_some(Wish::ShowPermissions)
    }

    /// Returns a text that is the same for all files, or says that it is not.
    fn shared(&self, text: impl Fn(&Entry) -> &'static str) -> &'static str {
        let mut texts = self.entries.iter().map(text);
        let first = texts.next().unwrap_or_default();
        if texts.all(|text| text == first) {
            first
        } else {
            "Varies"
        }
    }

    fn show_permissions(&self, page: &mut Page) -> Option<Wish> {
        let mut wish = None;
        let can_change = self.entries.iter().all(permissions::can_change);
        for who in Who::ALL {
            let owner = self.entries.first().map(|entry| match who {
                Who::Owner => owners::user_name(entry.user_id),
                Who::Group => owners::group_name(entry.group_id),
                Who::Others => String::new(),
            });
            let owner = owner.unwrap_or_default();
            page.group(who.title(), 1 + usize::from(!owner.is_empty()));
            if !owner.is_empty() {
                page.property("Name", &owner);
            }
            let access = self.shared(|entry| permissions::access_name(entry.mode, who, entry.is_folder()));
            if !can_change {
                page.value(titled("Access"), access);
            } else if page.drop_down(titled("Access"), access) {
                wish = Some(Wish::PickAccess(who));
            }
        }
        if let Some(entry) = self.only().filter(|entry| !entry.is_folder()) {
            page.group("", 1);
            let is_program = permissions::is_program(entry.mode);
            if page.switch(titled("Executable as Program"), is_program) && can_change {
                wish = Some(Wish::FlipProgram);
            }
        } else if can_change && self.has_folder() {
            page.group("", 1);
            if page.button_row("Apply to Enclosed Files and Folders", ButtonKind::Normal) {
                wish = Some(Wish::Spread);
            }
        }
        if !can_change {
            page.note("Only the owner can change these permissions.");
        }
        if !self.problem.is_empty() {
            page.problem(&self.problem);
        }
        wish
    }

    /// Gives all files other rights and reads them again.
    fn change_modes(&mut self, change: impl Fn(&Entry) -> u32) {
        self.problem.clear();
        for entry in &mut self.entries {
            match permissions::set_mode(&entry.path, change(entry)) {
                Ok(()) => entry.mode = change(entry),
                Err(error) => {
                    self.problem = format!("“{}” cannot be changed: {}.", entry.name, files::reason(&error));
                }
            }
        }
    }

    fn show_accesses(&mut self, ui: &mut Ui, style: &Style) {
        let Some((who, chooser)) = &mut self.picking else {
            return;
        };
        let Some(event) = chooser.show(ui, style) else {
            return;
        };
        let who = *who;
        self.picking = None;
        if let ChooserEvent::Chosen(index) = event {
            let bits = permissions::choices(self.has_folder())[index].0;
            self.change_modes(|entry| permissions::with_access(entry.mode, who, bits, entry.is_folder()));
        }
        ui.refresh();
    }

    fn follow(&mut self, wish: Wish, ui: &Ui) -> Option<Decision> {
        match wish {
            Wish::ShowPermissions => {
                self.is_at_permissions = true;
                self.dialog.scroll_to_top();
            }
            Wish::PickAccess(who) => {
                let is_folder = self.has_folder();
                let choices = permissions::choices(is_folder);
                let used = self
                    .entries
                    .first()
                    .map(|entry| permissions::access(entry.mode, who, is_folder));
                let chosen = choices.iter().position(|(bits, _)| Some(*bits) == used);
                let names = choices.iter().map(|(_, name)| (*name).to_owned()).collect();
                self.picking = Some((who, Chooser::new("Access", names, chosen).at_control(ui)));
            }
            Wish::FlipProgram => {
                self.change_modes(|entry| permissions::with_program(entry.mode, !permissions::is_program(entry.mode)))
            }
            Wish::Spread => {
                let folders = self.entries.iter().filter(|entry| entry.is_folder());
                return Some(Decision::Spread(folders.map(|entry| entry.path.clone()).collect()));
            }
        }
        None
    }
}

impl FileDialog for Properties {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        if let Ok(amount) = self.amounts.try_recv() {
            self.amount = Some(amount);
        }
        let is_in_trash = self.entries.iter().any(|entry| entry.trashed.is_some());
        let star = if self.is_starred {
            "starred-symbolic"
        } else {
            "non-starred-symbolic"
        };
        let has_parent = self.only().is_some_and(|entry| entry.path.parent().is_some());
        let bar = if self.is_at_permissions {
            SheetBar {
                title: "Permissions",
                room: SheetRoom::NARROW,
                start: Some("go-previous-symbolic"),
                end: None,
            }
        } else {
            SheetBar {
                title: "Properties",
                room: SheetRoom::NARROW,
                start: (!is_in_trash).then_some(star),
                end: (has_parent && !is_in_trash).then_some("folder-open-symbolic"),
            }
        };
        let mut dialog = std::mem::take(&mut self.dialog);
        let (wish, event) = ui.covered(self.picking.is_some(), |ui| {
            dialog.show_sheet(ui, style, bar, |page| {
                if self.is_at_permissions {
                    self.show_permissions(page)
                } else {
                    self.show_main(page)
                }
            })
        });
        self.dialog = dialog;
        if let Some(wish) = wish {
            ui.refresh();
            return self.follow(wish, ui);
        }
        self.show_accesses(ui, style);
        match event? {
            SheetEvent::Closed => Some(Decision::Closed),
            SheetEvent::Start if self.is_at_permissions => {
                self.is_at_permissions = false;
                self.dialog.scroll_to_top();
                ui.refresh();
                None
            }
            SheetEvent::Start => {
                self.is_starred = !self.is_starred;
                let paths = self.entries.iter().map(|entry| entry.path.clone()).collect();
                Some(Decision::Star(paths, self.is_starred))
            }
            SheetEvent::End => self.only().map(|entry| Decision::Reveal(entry.path.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TestFolder;

    #[test]
    fn a_folder_is_measured_until_the_dialog_closes() {
        let folder = TestFolder::new("measure");
        fs::create_dir(folder.path().join("inner")).expect("the folder is writable");
        folder.file("one", "12345");
        folder.file("inner/two", "678");
        let dialog = Arc::new(());
        let mut amount = Amount::default();
        measure(folder.path(), &mut amount, &Arc::downgrade(&dialog));
        assert_eq!(amount, Amount { files: 3, bytes: 8 });
        let closed = Arc::downgrade(&dialog);
        drop(dialog);
        let mut amount = Amount::default();
        measure(folder.path(), &mut amount, &closed);
        assert_eq!(amount, Amount::default());
    }
}

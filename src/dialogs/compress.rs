//! Asks for the name, kind and password of a new archive.

use std::path::PathBuf;

use rlibadwaita::widgets::{
    ButtonKind, Chooser, ChooserEvent, Dialog, DialogBar, DialogEvent, Page, RowContent, Style, TextField,
};
use rtk::window::Ui;

use super::{Decision, FileDialog, name::problem_with, name_of};
use crate::archive::{Format, Level, Packing, Password, Recipe};

const FORMATS: [(Format, &str); 5] = [
    (Format::Zip, "ZIP (.zip)"),
    (Format::SevenZip, "7Z (.7z)"),
    (Format::Tar(Packing::Gzip), "TAR.GZ (.tar.gz)"),
    (Format::Tar(Packing::Xz), "TAR.XZ (.tar.xz)"),
    (Format::Tar(Packing::Zstd), "TAR.ZST (.tar.zst)"),
];
const ENCRYPTION_TEXT: &str =
    "Encrypt contents of the archive with a password when the compression method supports password-protection.";

pub struct CompressDialog {
    files: Vec<PathBuf>,
    folder: PathBuf,
    name: TextField,
    format: Format,
    level: Level,
    password: TextField,
    repeated: TextField,
    hides_names: bool,
    dialog: Dialog,
    picking: Option<(Picked, Chooser)>,
    is_new: bool,
}

/// What an open list is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picked {
    Format,
    Level,
}

/// What the user asked for in the rows.
#[derive(Default)]
struct Used {
    picks: Option<Picked>,
    flips_names: bool,
}

impl CompressDialog {
    /// Starts with the kind of archive that has the given ending.
    pub fn new(files: Vec<PathBuf>, folder: PathBuf, ending: &str, level: Level) -> Self {
        let name = match &files[..] {
            [only] if only.is_dir() => only.file_name(),
            [only] => only.file_stem(),
            _ => folder.file_name(),
        };
        let name = name.map_or_else(|| "Archive".to_owned(), |name| name.to_string_lossy().into_owned());
        let mut field = TextField::new(name.clone());
        field.select(0, name.len());
        let format = FORMATS.iter().find(|(format, _)| format.ending() == ending);
        Self {
            files,
            folder,
            name: field,
            format: format.map_or(Format::Zip, |(format, _)| *format),
            level,
            password: TextField::secret(),
            repeated: TextField::secret(),
            hides_names: false,
            dialog: Dialog::default(),
            picking: None,
            is_new: true,
        }
    }

    fn recipe(&self) -> Recipe {
        let name = format!("{}{}", self.name.text().trim(), self.format.ending());
        let password = Password::new(self.password.text()).filter(|_| self.format.has_passwords());
        Recipe {
            files: self.files.clone(),
            target: self.folder.join(name),
            format: self.format,
            level: self.format.closest_level(self.level),
            hides_names: self.hides_names && password.is_some() && self.format.can_hide_names(),
            password,
        }
    }

    /// Returns why the name cannot be used.
    fn name_problem(&self) -> Option<&'static str> {
        let name = self.name.text().trim();
        if name.is_empty() {
            return None;
        }
        if name.contains('/') {
            return problem_with(&self.folder, name);
        }
        problem_with(&self.folder, &name_of(&self.recipe().target))
    }

    fn are_passwords_equal(&self) -> bool {
        !self.format.has_passwords() || self.password.text() == self.repeated.text()
    }

    fn show_rows(&mut self, page: &mut Page) -> Used {
        let mut used = Used::default();
        if std::mem::take(&mut self.is_new) {
            page.focus_next();
        }
        page.group("", 1);
        page.entry("Archive Name", &mut self.name);
        if let Some(problem) = self.name_problem() {
            page.problem(problem);
        }
        page.group("", 2);
        let format = FORMATS.iter().find(|(format, _)| *format == self.format);
        let method = RowContent {
            title: "Compression Method",
            ..RowContent::default()
        };
        if page.drop_down(method, format.map_or("", |(_, name)| name)) {
            used.picks = Some(Picked::Format);
        }
        let level = self.format.closest_level(self.level);
        let content = RowContent {
            title: "Compression Level",
            subtitle: level.explanation(),
            ..RowContent::default()
        };
        if page.drop_down(content, level.name()) {
            used.picks = Some(Picked::Level);
        }
        if !self.format.has_passwords() {
            return used;
        }
        let can_hide_names = self.format.can_hide_names();
        page.explained_group("Encryption", ENCRYPTION_TEXT, 2 + usize::from(can_hide_names));
        page.entry("Password", &mut self.password);
        page.entry("Confirm Password", &mut self.repeated);
        if can_hide_names {
            let hiding = RowContent {
                title: "Hide File Names",
                subtitle: "Without the password nobody sees what is in the archive",
                ..RowContent::default()
            };
            used.flips_names = page.switch(hiding, self.hides_names);
        }
        if !self.repeated.text().is_empty() && !self.are_passwords_equal() {
            page.problem("The passwords do not match");
        }
        used
    }

    /// Opens the list of kinds or levels.
    fn pick(&mut self, ui: &Ui, picked: Picked) {
        let chooser = match picked {
            Picked::Format => {
                let names = FORMATS.iter().map(|(_, name)| (*name).to_owned()).collect();
                let chosen = FORMATS.iter().position(|(format, _)| *format == self.format);
                Chooser::new("Compression Method", names, chosen)
            }
            Picked::Level => {
                let levels = self.format.levels();
                let names = levels.iter().map(|level| level.name().to_owned()).collect();
                let current = self.format.closest_level(self.level);
                let chosen = levels.iter().position(|level| *level == current);
                Chooser::new("Compression Level", names, chosen)
            }
        };
        self.picking = Some((picked, chooser.at_control(ui)));
    }

    fn show_list(&mut self, ui: &mut Ui, style: &Style) {
        let Some((picked, chooser)) = &mut self.picking else {
            return;
        };
        let Some(event) = chooser.show(ui, style) else {
            return;
        };
        if let ChooserEvent::Chosen(index) = event {
            match picked {
                Picked::Format => self.format = FORMATS[index].0,
                Picked::Level => self.level = self.format.levels()[index],
            }
        }
        self.picking = None;
        ui.refresh();
    }
}

impl FileDialog for CompressDialog {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let has_name = !self.name.text().trim().is_empty() && self.name_problem().is_none();
        let bar = DialogBar {
            title: "Compress Files and Folders",
            accept: "Compress",
            kind: ButtonKind::Suggested,
            is_ready: has_name && self.are_passwords_equal(),
        };
        let mut dialog = std::mem::take(&mut self.dialog);
        let is_covered = self.picking.is_some();
        let (used, event) = ui.covered(is_covered, |ui| {
            dialog.show(ui, style, bar, |page| self.show_rows(page))
        });
        self.dialog = dialog;
        self.hides_names ^= used.flips_names;
        if let Some(picked) = used.picks {
            self.pick(ui, picked);
        }
        self.show_list(ui, style);
        match event? {
            DialogEvent::Accepted => Some(Decision::Pack(self.recipe())),
            DialogEvent::Cancelled => Some(Decision::Closed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(ending: &str) -> CompressDialog {
        CompressDialog::new(
            vec![PathBuf::from("/nowhere/a.txt")],
            PathBuf::from("/nowhere"),
            ending,
            Level::Normal,
        )
    }

    #[test]
    fn a_password_is_only_used_where_the_kind_allows_it() {
        let mut dialog = dialog(".zip");
        dialog.password.set_text("rusty nail");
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
    fn a_mistyped_password_is_noticed() {
        let mut dialog = dialog(".7z");
        assert!(dialog.are_passwords_equal());
        dialog.password.set_text("rusty nail");
        dialog.repeated.set_text("rusty mail");
        assert!(!dialog.are_passwords_equal());
        dialog.format = Format::Tar(Packing::Gzip);
        assert!(dialog.are_passwords_equal());
    }

    #[test]
    fn a_level_that_a_kind_does_not_know_becomes_the_closest_one() {
        let mut dialog = dialog(".7z");
        dialog.level = Level::Store;
        assert_eq!(dialog.recipe().level, Level::Store);
        dialog.format = Format::Tar(Packing::Zstd);
        assert_eq!(dialog.recipe().level, Level::Fastest);
    }

    #[test]
    fn the_last_used_kind_comes_back() {
        assert_eq!(dialog(".tar.zst").format, Format::Tar(Packing::Zstd));
        assert_eq!(dialog(".rar").format, Format::Zip);
    }

    #[test]
    fn passwords_do_not_show_up_in_messages() {
        let password = Password::new("rusty nail").expect("the text is not empty");
        assert!(!format!("{password:?}").contains("rusty"));
    }
}

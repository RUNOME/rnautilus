//! Asks for the name of a file.

use std::path::{Path, PathBuf};

use rlibadwaita::widgets::{ButtonKind, Dialog, DialogBar, DialogEvent, Style, TextField};
use rtk::window::Ui;

use super::{Decision, FileDialog};
use crate::{files, templates::Template};

/// The longest name disks can keep.
const MAX_NAME_BYTES: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    NewFolder,
    /// Makes a folder and moves these files into it.
    FolderFor(Vec<PathBuf>),
    NewDocument(Template),
    Rename(PathBuf),
}

pub struct NameDialog {
    purpose: Purpose,
    folder: PathBuf,
    is_folder: bool,
    field: TextField,
    dialog: Dialog,
    is_new: bool,
}

/// Returns why a name cannot be used.
pub fn problem_with(folder: &Path, name: &str) -> Option<&'static str> {
    if name.contains('/') {
        Some("Names cannot contain “/”.")
    } else if name == "." || name == ".." {
        Some("This name means a folder to the system.")
    } else if name.len() > MAX_NAME_BYTES {
        Some("This name is too long.")
    } else if folder.join(name).symlink_metadata().is_ok() {
        Some("There is a file or folder with this name already.")
    } else {
        None
    }
}

impl NameDialog {
    fn new(purpose: Purpose, folder: PathBuf, is_folder: bool, name: String) -> Self {
        let mut field = TextField::new(name.clone());
        // The ending stays when the user types another name.
        let stem = Path::new(&name).file_stem().map_or(0, |stem| stem.len());
        field.select(0, if is_folder { name.len() } else { stem });
        Self {
            purpose,
            folder,
            is_folder,
            field,
            dialog: Dialog::default(),
            is_new: true,
        }
    }

    pub fn new_folder(folder: PathBuf) -> Self {
        Self::new(Purpose::NewFolder, folder, true, String::new())
    }

    pub fn folder_for(folder: PathBuf, files: Vec<PathBuf>) -> Self {
        Self::new(Purpose::FolderFor(files), folder, true, String::new())
    }

    pub fn new_document(folder: PathBuf, template: Template) -> Self {
        let free = files::free_path(&folder, &template.file_name);
        let name = super::name_of(&free);
        Self::new(Purpose::NewDocument(template), folder, false, name)
    }

    pub fn rename(path: &Path, is_folder: bool) -> Option<Self> {
        let folder = path.parent()?.to_owned();
        let name = path.file_name()?.to_string_lossy().into_owned();
        Some(Self::new(Purpose::Rename(path.to_owned()), folder, is_folder, name))
    }

    /// Says what the dialog does and what its button does.
    fn labels(&self) -> (&'static str, &'static str) {
        match self.purpose {
            Purpose::NewFolder | Purpose::FolderFor(_) => ("New Folder", "Create"),
            Purpose::NewDocument(_) => ("New Document", "Create"),
            Purpose::Rename(_) if self.is_folder => ("Rename Folder", "Rename"),
            Purpose::Rename(_) => ("Rename File", "Rename"),
        }
    }
}

impl FileDialog for NameDialog {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let name = self.field.text().trim().to_owned();
        let path = self.folder.join(&name);
        let is_unchanged = matches!(&self.purpose, Purpose::Rename(old) if *old == path);
        let problem = problem_with(&self.folder, &name).filter(|_| !name.is_empty() && !is_unchanged);
        let (title, accept) = self.labels();
        let bar = DialogBar {
            title,
            accept,
            kind: ButtonKind::Suggested,
            is_ready: !name.is_empty() && problem.is_none(),
        };
        let label = if self.is_folder { "Folder Name" } else { "File Name" };
        let ((), event) = self.dialog.show(ui, style, bar, |page| {
            if std::mem::take(&mut self.is_new) {
                page.focus_next();
            }
            page.group("", 1);
            page.entry(label, &mut self.field);
            if let Some(problem) = problem {
                page.problem(problem);
            } else if name.starts_with('.') && !is_unchanged {
                page.note("Names that start with “.” are hidden.");
            }
        });
        match event? {
            DialogEvent::Accepted if !is_unchanged => Some(Decision::Named(self.purpose.clone(), path)),
            DialogEvent::Accepted | DialogEvent::Cancelled => Some(Decision::Closed),
        }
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

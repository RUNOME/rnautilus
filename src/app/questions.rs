//! What the window asks and what it does with the answers.

use std::{
    fs,
    path::{Path, PathBuf},
};

use rlibadwaita::widgets::{Answer, ButtonKind, Question, Style};
use rtk::{file_apps, uri::path_from_uri, window::Ui};

use super::{Direction, Elsewhere, Files};
use crate::{
    dialogs::{Decision, FileDialog, PasswordDialog, Purpose},
    files,
    job::{Conflict, Task, Transfer},
    places::Location,
    trash::TrashItem,
};

/// What the window waits for an answer to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asking {
    /// Deletes the files with these names for good.
    Delete(Task, Vec<String>),
    EmptyTrash(Vec<TrashItem>),
    /// These files stand where others have to go, and the place may have a trash for them.
    Conflict(Transfer, usize, bool),
    /// Offers to delete files for good, since the place has no trash for them.
    NoTrash(Vec<PathBuf>),
    /// Files are still being copied or moved.
    Close,
    Problem(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Cancel,
    Yes,
    KeepBoth,
}

type Asked = (String, String, Vec<(&'static str, ButtonKind, Reply)>);

impl Asking {
    /// Returns the title, the text and the answers.
    fn texts(&self) -> Asked {
        const CANCEL: (&str, ButtonKind, Reply) = ("Cancel", ButtonKind::Normal, Reply::Cancel);
        match self {
            Self::Delete(_, names) => {
                let title = match &names[..] {
                    [name] => format!("Permanently Delete “{name}”?"),
                    several => format!("Permanently Delete {} Items?", several.len()),
                };
                let answers = vec![CANCEL, ("Delete", ButtonKind::Destructive, Reply::Yes)];
                (
                    title,
                    "Permanently deleted items can not be restored".to_owned(),
                    answers,
                )
            }
            Self::EmptyTrash(_) => (
                "Empty Trash?".to_owned(),
                "All items in the trash will be permanently deleted".to_owned(),
                vec![CANCEL, ("Empty Trash", ButtonKind::Destructive, Reply::Yes)],
            ),
            Self::Conflict(transfer, count, has_trash) => {
                let folder = Location::Folder(transfer.to.clone()).name();
                let text = match count {
                    1 => format!("A file with the same name is already in “{folder}”."),
                    _ => format!("{count} files with the same names are already in “{folder}”."),
                };
                let title = if *count == 1 { "Replace File?" } else { "Replace Files?" };
                let answers = vec![
                    CANCEL,
                    ("Replace", ButtonKind::Destructive, Reply::Yes),
                    ("Keep Both", ButtonKind::Suggested, Reply::KeepBoth),
                ];
                let end = if *has_trash {
                    " Replaced files go to the trash."
                } else {
                    " This place has no trash, so replaced files can not be restored."
                };
                let text = text + end;
                (title.to_owned(), text, answers)
            }
            Self::NoTrash(files) => {
                let title = match &files[..] {
                    [only] => {
                        let name = only.file_name().unwrap_or_default().to_string_lossy();
                        format!("“{name}” Cannot Be Put in the Trash")
                    }
                    several => format!("{} Items Cannot Be Put in the Trash", several.len()),
                };
                let text = "This place has no trash. Permanently deleted items can not be restored.";
                let answers = vec![CANCEL, ("Delete Permanently", ButtonKind::Destructive, Reply::Yes)];
                (title, text.to_owned(), answers)
            }
            Self::Close => (
                "Stop the Work?".to_owned(),
                "Work on files is not done yet. Closing stops it.".to_owned(),
                vec![CANCEL, ("Stop", ButtonKind::Destructive, Reply::Yes)],
            ),
            Self::Problem(problem) => (
                "Something Went Wrong".to_owned(),
                problem.clone(),
                vec![("Close", ButtonKind::Normal, Reply::Cancel)],
            ),
        }
    }
}

impl Files {
    pub(super) fn open_dialog(&mut self, dialog: impl FileDialog + 'static) {
        self.dialog = Some(Box::new(dialog));
    }

    /// Shows the open dialog, or asks for a password that some work needs.
    pub(super) fn show_dialog(&mut self, ui: &mut Ui, style: &Style) {
        if self.dialog.is_none() {
            let Some(locked) = self.locked.pop() else {
                return;
            };
            self.open_dialog(locked);
        }
        let Some(decision) = self.dialog.as_mut().and_then(|dialog| dialog.show(ui, style)) else {
            return;
        };
        if decision.is_last() {
            self.dialog = None;
            self.focus_page(ui);
        }
        self.follow_decision(decision);
        ui.refresh();
    }

    fn follow_decision(&mut self, decision: Decision) {
        match decision {
            Decision::Closed => {}
            Decision::Pack(recipe) => {
                let ending = recipe.format.ending();
                self.change_choices(|choices| {
                    ending.clone_into(&mut choices.archive_ending);
                    choices.archive_level = recipe.level;
                });
                self.start(Task::Pack(recipe), Direction::New);
            }
            Decision::LookInside(archive, password) => self.look_into(archive, password),
            Decision::Locked(archive, password) => {
                self.locked.push(PasswordDialog::new(archive, None, password.is_some()));
            }
            Decision::Unpack { archive, to, password } => self.unpack(vec![archive], to, password),
            Decision::UnpackElsewhere(archive, password) => {
                self.ask_where(Elsewhere::Unpack(vec![archive], password));
            }
            Decision::Named(purpose, path) => self.use_name(purpose, path),
            Decision::Rename(pairs) => self.start(Task::Rename(pairs), Direction::New),
            Decision::OpenWith { app, files, always } => {
                self.start_app(&app, &files);
                if let Some(kind) = always {
                    let result = file_apps::choose(&[&kind], &app.id);
                    self.report(result.map_err(|error| format!("The choice cannot be saved: {error}")));
                }
            }
            Decision::Columns(columns, is_own) => {
                if !is_own {
                    self.change_choices(|choices| choices.columns = columns.clone());
                }
                self.change_look(|look| look.columns = is_own.then_some(columns));
            }
            Decision::Choices(chosen) => self.change_choices(|choices| *choices = *chosen),
            Decision::Star(files, has_star) => self.star(&files, has_star),
            Decision::Spread(folders) => self.start(Task::Spread(folders), Direction::New),
            Decision::Reveal(path) => self.reveal(path),
        }
    }

    /// Gives a file the name that the user entered.
    fn use_name(&mut self, purpose: Purpose, path: PathBuf) {
        let made = || Task::Trash(vec![path.clone()]);
        let (result, undo) = match purpose {
            Purpose::FolderFor(files) => {
                self.start(Task::Gather { files, folder: path }, Direction::New);
                return;
            }
            Purpose::NewFolder => (fs::create_dir(&path), made()),
            Purpose::NewDocument(template) => (template.create(&path), made()),
            Purpose::Rename(old) => (
                files::rename_new(&old, &path),
                Task::MoveBack(vec![(path.clone(), old)]),
            ),
        };
        match result {
            Ok(()) => {
                self.undo.push(undo);
                self.redo.clear();
                self.tab().select_new(&[path]);
                self.tab().reload();
            }
            Err(error) => self.report(Err(format!("This name cannot be used: {}.", files::reason(&error)))),
        }
    }

    pub(super) fn ask(&mut self, ui: &mut Ui, style: &Style) {
        let Some(asking) = self.asking.clone() else {
            return;
        };
        let (title, body, answers) = asking.texts();
        let answers: Vec<Answer<Reply>> = answers
            .into_iter()
            .map(|(label, kind, action)| Answer { label, kind, action })
            .collect();
        let question = Question {
            title: &title,
            body: &body,
            answers: &answers,
        };
        let Some(reply) = question.show(ui, style) else {
            return;
        };
        self.asking = None;
        self.focus_page(ui);
        ui.refresh();
        match (asking, reply) {
            (_, Reply::Cancel) | (Asking::Problem(_), _) => {}
            (Asking::Delete(task, _), _) => self.start(task, Direction::New),
            (Asking::EmptyTrash(items), _) => self.start(Task::Purge(items), Direction::New),
            (Asking::NoTrash(files), _) => self.start(Task::Delete(files), Direction::New),
            (Asking::Conflict(transfer, _, has_trash), reply) => {
                let conflict = match reply {
                    Reply::Yes if has_trash => Conflict::Replace,
                    Reply::Yes => Conflict::ReplaceForGood,
                    Reply::Cancel | Reply::KeepBoth => Conflict::KeepBoth,
                };
                self.start(Task::Transfer(transfer, conflict), Direction::New);
            }
            (Asking::Close, _) => {
                // The window goes once the unfinished copies are cleaned up.
                for running in &self.running {
                    running.job.stop();
                }
                self.is_closing = true;
            }
        }
    }

    /// Goes to a typed path, or selects the file there.
    pub(super) fn go_to_typed(&mut self, text: &str) {
        let own_path = path_from_uri(text.trim());
        if own_path.is_none() && text.contains("://") {
            self.connect_to_typed(text);
            return;
        }
        let path = own_path.unwrap_or_else(|| typed_path(text, std::env::home_dir().as_deref()));
        match fs::metadata(&path) {
            Ok(found) if found.is_dir() => self.tab().go_to(Location::Folder(path)),
            Ok(_) => self.reveal(path),
            Err(error) => self.report(Err(format!("{}: {error}", path.display()))),
        }
    }
}

/// Returns the path that was typed, where a tilde stands for the home folder.
fn typed_path(text: &str, home: Option<&Path>) -> PathBuf {
    let text = text.trim();
    let Some((home, below)) = home.zip(text.strip_prefix('~')) else {
        return PathBuf::from(text);
    };
    home.join(below.trim_start_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tilde_stands_for_the_home_folder() {
        let home = Path::new("/home/one");
        assert_eq!(typed_path("~/Music ", Some(home)), Path::new("/home/one/Music"));
        assert_eq!(typed_path("~", Some(home)), home);
        assert_eq!(typed_path("/etc", Some(home)), Path::new("/etc"));
    }

    #[test]
    fn a_question_names_the_only_file_and_counts_several() {
        let title = |names: &[&str]| {
            let names = names.iter().map(|name| (*name).to_owned()).collect();
            Asking::Delete(Task::Delete(Vec::new()), names).texts().0
        };
        assert_eq!(title(&["a.zip"]), "Permanently Delete “a.zip”?");
        assert_eq!(title(&["a", "b"]), "Permanently Delete 2 Items?");
    }
}

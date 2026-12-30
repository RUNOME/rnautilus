//! Work with files that goes on while the window stays usable.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
};

use rtk::window::Waker;

use crate::{
    archive::{self, Failure, Password, Recipe},
    files::{self, Watcher},
    trash::{self, TrashItem},
};

/// What happens when a name is taken at the new place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    KeepBoth,
    /// The old file goes to the trash.
    Replace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub files: Vec<PathBuf>,
    pub to: PathBuf,
    pub is_move: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Task {
    Transfer(Transfer, Conflict),
    Trash(Vec<PathBuf>),
    /// Deletes files for good.
    Delete(Vec<PathBuf>),
    Restore(Vec<TrashItem>),
    /// Deletes files in the trash for good.
    Purge(Vec<TrashItem>),
    /// Moves files from the first place of each pair to the second.
    MoveBack(Vec<(PathBuf, PathBuf)>),
    Pack(Recipe),
    /// Takes everything out of archives.
    Unpack {
        archives: Vec<PathBuf>,
        to: PathBuf,
        password: Option<Password>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub done_bytes: u64,
    /// Is zero while the work is not measured in bytes.
    pub total_bytes: u64,
}

#[derive(Debug, Default)]
pub struct Finished {
    /// Why some files stayed as they were.
    pub problems: Vec<String>,
    /// What takes the work back.
    pub undo: Option<Task>,
    /// Files at their new place.
    pub created: Vec<PathBuf>,
    /// Archives that need a password, with their target and whether the one they got was wrong.
    pub locked: Vec<(PathBuf, PathBuf, bool)>,
}

#[derive(Default)]
struct Shared {
    progress: Mutex<Progress>,
    is_stopped: AtomicBool,
}

impl Shared {
    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_stopped(&self) -> bool {
        self.is_stopped.load(Ordering::Relaxed)
    }
}

pub struct Job {
    pub label: &'static str,
    shared: Arc<Shared>,
    result: Receiver<Finished>,
}

struct Worker {
    shared: Arc<Shared>,
    waker: Waker,
}

impl Watcher for Worker {
    fn copied(&mut self, bytes: u64) -> bool {
        self.shared.progress().done_bytes += bytes;
        self.waker.wake();
        !self.shared.is_stopped()
    }

    fn expect(&mut self, total: u64) {
        self.shared.progress().total_bytes += total;
    }
}

impl Task {
    fn label(&self) -> &'static str {
        match self {
            Task::Transfer(transfer, _) if transfer.is_move => "Moving files",
            Task::Transfer(..) => "Copying files",
            Task::Trash(_) => "Moving files to the trash",
            Task::Delete(_) | Task::Purge(_) => "Deleting files",
            Task::Restore(_) | Task::MoveBack(_) => "Putting files back",
            Task::Pack(_) => "Compressing files",
            Task::Unpack { .. } => "Extracting files",
        }
    }
}

fn explain(path: &Path, error: &io::Error) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    format!("“{name}”: {}.", files::reason(error))
}

impl Transfer {
    /// Returns how many names are taken at the new place.
    pub fn conflicts(&self) -> usize {
        let is_taken = |file: &&PathBuf| {
            let is_elsewhere = file.parent() != Some(self.to.as_path());
            let name = file.file_name();
            is_elsewhere && name.is_some_and(|name| self.to.join(name).symlink_metadata().is_ok())
        };
        self.files.iter().filter(is_taken).count()
    }

    /// Copies or moves one file and returns its new place, or nothing if it is there already.
    fn carry(&self, file: &Path, conflict: Conflict, watcher: &mut dyn Watcher) -> io::Result<Option<PathBuf>> {
        let is_here = file.parent() == Some(self.to.as_path());
        if is_here && self.is_move {
            return Ok(None);
        }
        if files::is_inside(file, &self.to) {
            let reason = "a folder cannot be put inside itself";
            return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
        }
        let name = file.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let mut target = self.to.join(name);
        if target.symlink_metadata().is_ok() {
            if conflict == Conflict::Replace && !is_here {
                // The folder that holds the file must not go to the trash with it.
                if files::is_inside(&target, file) {
                    let reason = "it would replace the folder it is in";
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
                }
                trash::put(&target)?;
            } else {
                target = files::free_path(&self.to, &name.to_string_lossy());
            }
        }
        if self.is_move {
            files::move_to(file, &target, watcher)?;
        } else {
            files::copy(file, &target, watcher)?;
        }
        Ok(Some(target))
    }
}

impl Worker {
    /// Does one step per item until all are done or the user stops it.
    fn each<T>(
        &mut self,
        items: &[T],
        path: impl Fn(&T) -> &Path,
        step: impl FnMut(&mut Self, &T) -> io::Result<()>,
    ) -> Vec<String> {
        let mut step = step;
        let mut problems = Vec::new();
        for item in items {
            if self.shared.is_stopped() {
                break;
            }
            if let Err(error) = step(self, item)
                && !self.shared.is_stopped()
            {
                problems.push(explain(path(item), &error));
            }
        }
        problems
    }

    fn transfer(&mut self, transfer: &Transfer, conflict: Conflict) -> Finished {
        let total = transfer.files.iter().map(|file| files::total_bytes(file)).sum();
        self.shared.progress().total_bytes = total;
        let mut created = Vec::new();
        let mut moved = Vec::new();
        let problems = self.each(&transfer.files, PathBuf::as_path, |worker, file| {
            if let Some(target) = transfer.carry(file, conflict, worker)? {
                moved.push((target.clone(), file.clone()));
                created.push(target);
            }
            Ok(())
        });
        let undo = if transfer.is_move {
            Task::MoveBack(moved)
        } else {
            Task::Trash(created.clone())
        };
        Finished {
            problems,
            undo: (!created.is_empty()).then_some(undo),
            created,
            ..Finished::default()
        }
    }

    fn pack(&mut self, recipe: &Recipe) -> Finished {
        let target = std::slice::from_ref(&recipe.target);
        let problems = self.each(target, PathBuf::as_path, |worker, _| recipe.pack(worker));
        // A stopped archive is gone already.
        let created: Vec<PathBuf> = target.iter().filter(|target| target.exists()).cloned().collect();
        Finished {
            problems,
            undo: (!created.is_empty()).then(|| Task::Trash(created.clone())),
            created,
            ..Finished::default()
        }
    }

    fn unpack(&mut self, archives: &[PathBuf], to: &Path, password: Option<&Password>) -> Finished {
        let mut created = Vec::new();
        let mut locked = Vec::new();
        let problems = self.each(archives, PathBuf::as_path, |worker, archive| {
            match archive::extract(archive, to, password, worker) {
                Ok(path) => created.push(path),
                Err(Failure::Locked) => locked.push((archive.clone(), to.to_owned(), password.is_some())),
                Err(Failure::Broken(error)) => return Err(error),
            }
            Ok(())
        });
        Finished {
            problems,
            undo: (!created.is_empty()).then(|| Task::Trash(created.clone())),
            created,
            locked,
        }
    }

    fn run(&mut self, task: &Task) -> Finished {
        match task {
            Task::Transfer(transfer, conflict) => self.transfer(transfer, *conflict),
            Task::Pack(recipe) => self.pack(recipe),
            Task::Unpack { archives, to, password } => self.unpack(archives, to, password.as_ref()),
            Task::Trash(paths) => {
                let mut items = Vec::new();
                let problems = self.each(paths, PathBuf::as_path, |_, path| {
                    items.push(trash::put(path)?);
                    Ok(())
                });
                Finished {
                    problems,
                    undo: (!items.is_empty()).then_some(Task::Restore(items)),
                    ..Finished::default()
                }
            }
            Task::Delete(paths) => Finished {
                problems: self.each(paths, PathBuf::as_path, |_, path| files::delete(path)),
                ..Finished::default()
            },
            Task::Purge(items) => Finished {
                problems: self.each(items, |item| &item.origin, |_, item| item.purge()),
                ..Finished::default()
            },
            Task::Restore(items) => {
                let mut created = Vec::new();
                let problems = self.each(
                    items,
                    |item| &item.origin,
                    |_, item| {
                        created.push(item.restore()?);
                        Ok(())
                    },
                );
                Finished {
                    problems,
                    undo: (!created.is_empty()).then(|| Task::Trash(created.clone())),
                    created,
                    ..Finished::default()
                }
            }
            Task::MoveBack(pairs) => {
                let mut created = Vec::new();
                let mut moved = Vec::new();
                let problems = self.each(
                    pairs,
                    |(from, _)| from,
                    |worker, (from, to)| {
                        files::move_to(from, to, worker)?;
                        created.push(to.clone());
                        moved.push((to.clone(), from.clone()));
                        Ok(())
                    },
                );
                Finished {
                    problems,
                    undo: (!moved.is_empty()).then_some(Task::MoveBack(moved)),
                    created,
                    ..Finished::default()
                }
            }
        }
    }
}

impl Job {
    pub fn start(task: Task, waker: Waker) -> io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let (sender, result) = channel();
        let label = task.label();
        let mut worker = Worker {
            shared: Arc::clone(&shared),
            waker,
        };
        thread::Builder::new().name("files".to_owned()).spawn(move || {
            let finished = worker.run(&task);
            if sender.send(finished).is_err() {
                tracing::warn!("The window closed before its work was done");
            }
            worker.waker.wake();
        })?;
        Ok(Self { label, shared, result })
    }

    pub fn progress(&self) -> Progress {
        self.shared.progress().clone()
    }

    pub fn stop(&self) {
        self.shared.is_stopped.store(true, Ordering::Relaxed);
    }

    /// Returns the result once, after the work is done.
    pub fn take_result(&self) -> Option<Finished> {
        self.result.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::files::tests::TestFolder;

    struct Free;

    impl Watcher for Free {
        fn copied(&mut self, _bytes: u64) -> bool {
            true
        }
    }

    fn transfer(file: &Path, to: &Path, is_move: bool) -> Transfer {
        Transfer {
            files: vec![file.to_owned()],
            to: to.to_owned(),
            is_move,
        }
    }

    #[test]
    fn a_copy_in_the_same_folder_gets_its_own_name() {
        let folder = TestFolder::new("job-same");
        let file = folder.file("a.txt", "x");
        let copy = transfer(&file, folder.path(), false);
        assert_eq!(copy.conflicts(), 0);
        let made = copy.carry(&file, Conflict::Replace, &mut Free).expect("there is room");
        assert_eq!(made, Some(folder.path().join("a (2).txt")));
        let stay = transfer(&file, folder.path(), true);
        assert_eq!(
            stay.carry(&file, Conflict::Replace, &mut Free)
                .expect("nothing happens"),
            None
        );
        assert!(file.exists());
    }

    #[test]
    fn both_files_stay_when_a_name_is_taken() {
        let folder = TestFolder::new("job-both");
        let sub = folder.path().join("sub");
        fs::create_dir(&sub).expect("the folder is writable");
        let file = folder.file("a.txt", "new");
        folder.file("sub/a.txt", "old");
        let work = transfer(&file, &sub, true);
        assert_eq!(work.conflicts(), 1);
        let made = work.carry(&file, Conflict::KeepBoth, &mut Free).expect("there is room");
        assert_eq!(made, Some(sub.join("a (2).txt")));
        assert_eq!(fs::read_to_string(sub.join("a.txt")).expect("the file exists"), "old");
    }

    #[test]
    fn a_file_never_replaces_the_folder_it_is_in() {
        let folder = TestFolder::new("job-parent");
        let inner = folder.path().join("same");
        fs::create_dir(&inner).expect("the folder is writable");
        let file = folder.file("same/same", "x");
        let work = transfer(&file, folder.path(), true);
        assert!(work.carry(&file, Conflict::Replace, &mut Free).is_err());
        assert!(file.exists());
        let into_itself = transfer(&inner, &inner, false);
        assert!(into_itself.carry(&inner, Conflict::KeepBoth, &mut Free).is_err());
    }
}

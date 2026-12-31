//! Finds files by their names for the search of the overview.

use std::{
    collections::VecDeque,
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use rlibadwaita::search_provider::{self, Description, SearchSource};
use rtk::{
    file_apps::FileApps,
    recent,
    uri::{file_uri, path_from_uri},
};
use runome_settings_daemon::settings::{Settings, settings_file};
use tracing::debug;

use crate::{SEARCH_OPTION, entry::Entry, file_manager::SELECT_OPTION, loader::is_far};

const BUS_NAME: &str = "org.runome.Nautilus.SearchProvider";
const OBJECT_PATH: &str = "/org/runome/Nautilus/SearchProvider";
/// People wait no longer for files that lie deep.
const SEARCH_TIME: Duration = Duration::from_millis(1500);
const MAX_HITS: usize = 50;
/// Stands for the home folder in the settings and in what people read.
const HOME: &str = "~";

/// Looks for files in the folders of the settings.
struct FileSource;

/// Returns whether a name has all words in it.
fn fits(name: &str, words: &[String]) -> bool {
    let name = name.to_lowercase();
    words.iter().all(|word| name.contains(word.as_str()))
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Looks through folders level by level, so that the files that are easy to reach come first.
fn search(folders: Vec<PathBuf>, words: &[String], is_wanted: &dyn Fn() -> bool) -> Vec<PathBuf> {
    let mut waiting = VecDeque::from(folders);
    let mut hits = Vec::new();
    while let Some(folder) = waiting.pop_front() {
        if hits.len() >= MAX_HITS || !is_wanted() {
            break;
        }
        // Folders of other users cannot be read, which is no problem here.
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            if fits(&name, words) {
                hits.push(file.path());
            }
            let is_folder = file.file_type().is_ok_and(|kind| kind.is_dir());
            if is_folder && !is_far(&file.path()) {
                waiting.push_back(file.path());
            }
        }
    }
    hits.truncate(MAX_HITS);
    hits
}

/// Returns the folders in which the user wants files to be found.
fn wanted_folders() -> Vec<PathBuf> {
    let settings = settings_file().and_then(|file| Settings::load(&file));
    let folders = settings
        .map(|settings| settings.search_folders)
        .unwrap_or_else(|error| {
            debug!(%error, "The folders to search are not known");
            Vec::new()
        });
    let home = env::home_dir();
    if folders.is_empty() {
        return home.into_iter().collect();
    }
    let folders = folders.into_iter().filter_map(|folder| match folder.as_str() {
        HOME => home.clone(),
        _ => Some(PathBuf::from(folder)),
    });
    folders.collect()
}

/// Puts files that were open lately first, and then those whose names start with the first word.
fn sorted(recent: Vec<PathBuf>, mut found: Vec<PathBuf>, words: &[String]) -> Vec<PathBuf> {
    let starts = |path: &PathBuf| {
        let name = name_of(path).to_lowercase();
        words.first().is_some_and(|word| name.starts_with(word.as_str()))
    };
    found.retain(|path| !recent.contains(path));
    // Files that are equally good stay in the order of their folders.
    found.sort_by_key(|path| !starts(path));
    recent.into_iter().chain(found).collect()
}

/// Writes a folder the way people know it.
fn folder_text(folder: &Path) -> String {
    let below_home = env::home_dir().and_then(|home| Some(folder.strip_prefix(home).ok()?.to_owned()));
    match below_home {
        Some(rest) if rest.as_os_str().is_empty() => "Home".to_owned(),
        Some(rest) => format!("{HOME}/{}", rest.display()),
        None => folder.display().to_string(),
    }
}

impl SearchSource for FileSource {
    fn find(&self, words: &[String], is_wanted: &dyn Fn() -> bool) -> Vec<String> {
        /// A single letter fits nearly every file.
        const MIN_LETTERS: usize = 2;
        let words: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
        if words.iter().map(|word| word.chars().count()).sum::<usize>() < MIN_LETTERS {
            return Vec::new();
        }
        let started = Instant::now();
        let has_time = || is_wanted() && started.elapsed() < SEARCH_TIME;
        let found = search(wanted_folders(), &words, &has_time);
        let mut recent = recent::recent().unwrap_or_default();
        recent.retain(|path| fits(&name_of(path), &words) && path.exists());
        let files = sorted(recent, found, &words);
        files.iter().map(|path| file_uri(path)).collect()
    }

    fn describe(&self, result: &str) -> Option<Description> {
        let entry = Entry::read(path_from_uri(result)?).ok()?;
        Some(Description {
            text: entry.path.parent().map(folder_text).unwrap_or_default(),
            icon: entry.kind.icon().to_owned(),
            title: entry.name,
        })
    }

    /// Opens a file with its usual application, and a folder or an unknown file in the file manager.
    fn command(&self, result: &str) -> io::Result<Command> {
        let path = path_from_uri(result).ok_or(io::ErrorKind::InvalidInput)?;
        let mut own = Command::new(env::current_exe()?);
        if path.is_dir() {
            own.arg(path);
            return Ok(own);
        }
        let apps = FileApps::load();
        let kind = apps.kind_of(&path);
        let app = apps.for_kind(&kind).into_iter().next();
        let commands = app.map(|app| app.commands_for(std::slice::from_ref(&path)));
        let words = commands.and_then(|commands| commands.into_iter().next());
        match words.as_deref().and_then(<[_]>::split_first) {
            Some((program, arguments)) => {
                let mut command = Command::new(program);
                command.args(arguments);
                Ok(command)
            }
            None => {
                own.arg(SELECT_OPTION).arg(path);
                Ok(own)
            }
        }
    }

    fn command_for_all(&self, words: &[String]) -> io::Result<Command> {
        let mut command = Command::new(env::current_exe()?);
        command.arg(SEARCH_OPTION).arg(words.join(" "));
        Ok(command)
    }
}

/// Answers the search of the overview until nobody searches any more.
pub fn serve() -> Result<(), Box<dyn std::error::Error>> {
    Ok(search_provider::serve(BUS_NAME, OBJECT_PATH, FileSource)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TestFolder;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn files_near_the_start_come_first_and_hidden_ones_never() {
        let folder = TestFolder::new("file-search");
        let root = folder.path();
        fs::create_dir_all(root.join("a/b")).expect("the folder is new");
        fs::create_dir(root.join(".secret")).expect("the folder is new");
        for name in ["a/b/Trip Plan.txt", "a/plan.txt", ".secret/plan.txt", "a/other.txt"] {
            fs::write(root.join(name), "").expect("the folder takes files");
        }
        let found = search(vec![root.to_owned()], &words("plan"), &|| true);
        assert_eq!(found, [root.join("a/plan.txt"), root.join("a/b/Trip Plan.txt")]);
        let found = search(vec![root.to_owned()], &words("plan trip"), &|| true);
        assert_eq!(found, [root.join("a/b/Trip Plan.txt")]);
        assert!(search(vec![root.to_owned()], &words("plan"), &|| false).is_empty());
    }

    #[test]
    fn recent_files_come_before_good_names() {
        let paths = |names: &[&str]| -> Vec<PathBuf> { names.iter().map(PathBuf::from).collect() };
        let recent = paths(&["/x/my plan"]);
        let found = paths(&["/x/my plan", "/x/old plan", "/x/plan b"]);
        let expected = paths(&["/x/my plan", "/x/plan b", "/x/old plan"]);
        assert_eq!(sorted(recent, found, &words("plan")), expected);
    }
}

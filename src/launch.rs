//! Starts other programs for files.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use rtk::{
    apps::{App, is_in_path, start},
    file_apps::FileApps,
};

use crate::{app::address, places::Location};

/// Opens files with a program.
pub fn open_with(app: &App, files: &[PathBuf]) -> Result<(), String> {
    for command in app.commands_for(files) {
        if let Some((program, arguments)) = command.split_first() {
            start(Command::new(program).args(arguments))
                .map_err(|error| format!("{} cannot be started: {error}", app.name))?;
        }
    }
    Ok(())
}

pub fn open_terminal(folder: &Path) -> Result<(), String> {
    start(Command::new("runome-console").arg("--working-directory").arg(folder))
        .map_err(|error| format!("The console cannot be opened: {error}"))
}

/// Starts a program in a console, where people see what it says.
pub fn run_program(program: &Path) -> Result<(), String> {
    let folder = program.parent().unwrap_or(Path::new("/"));
    let mut command = Command::new("runome-console");
    command.arg("--working-directory").arg(folder).arg("--").arg(program);
    start(&mut command).map_err(|error| format!("The program cannot be started: {error}"))
}

const MAILER: &str = "xdg-email";
const MAIL_KIND: &str = "x-scheme-handler/mailto";

/// Returns whether there is a program to send files with.
pub fn can_mail(file_apps: &FileApps) -> bool {
    is_in_path(MAILER) && !file_apps.for_kind(MAIL_KIND).is_empty()
}

/// Starts a letter with files.
pub fn send_mail(files: &[PathBuf]) -> Result<(), String> {
    let mut command = Command::new(MAILER);
    for file in files {
        command.arg("--attach").arg(file);
    }
    start(&mut command).map_err(|error| format!("The letter cannot be started: {error}"))
}

/// Shows a place in a window of its own.
pub fn open_window_at(location: &Location) -> Result<(), String> {
    let address = address(location);
    open_window(Some(Path::new(&address)))
}

pub fn open_window(folder: Option<&Path>) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    start(Command::new(program).args(folder)).map_err(|error| format!("The window cannot be opened: {error}"))
}

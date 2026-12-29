//! Starts other programs for files.

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

use rtk::apps::App;

/// Starts a program that lives on after the window closes.
fn start(command: &mut Command) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0)
        .spawn()?;
    // The system keeps a finished program around until somebody asks for its result.
    thread::Builder::new().name("program".to_owned()).spawn(move || {
        if let Err(error) = child.wait() {
            tracing::warn!(%error, "A program ended without a result");
        }
    })?;
    Ok(())
}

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
    start(Command::new("rnome-console").arg("--working-directory").arg(folder))
        .map_err(|error| format!("The terminal cannot be opened: {error}"))
}

pub fn open_window(folder: Option<&Path>) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    start(Command::new(program).args(folder)).map_err(|error| format!("The window cannot be opened: {error}"))
}

/// Writes everything to a disk and lets the user unplug it.
pub fn eject(folder: &Path) -> Result<(), String> {
    let explain = |reason: &str| format!("{} cannot be removed yet: {reason}", folder.display());
    let source = Command::new("findmnt")
        .args(["--noheadings", "--output", "SOURCE", "--mountpoint"])
        .arg(folder)
        .output()
        .map_err(|error| explain(&error.to_string()))?;
    let device = String::from_utf8_lossy(&source.stdout).trim().to_owned();
    if device.is_empty() {
        return Err(explain("its device is not known"));
    }
    let result = Command::new("udisksctl")
        .args(["unmount", "--no-user-interaction", "--block-device", &device])
        .output()
        .map_err(|error| explain(&error.to_string()))?;
    if result.status.success() {
        return Ok(());
    }
    Err(explain(String::from_utf8_lossy(&result.stderr).trim()))
}

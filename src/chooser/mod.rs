//! Lets the user choose files for another program, in a window of its own.

mod window;

use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
};

use rtk::{Size, uri::path_from_uri, window::WindowOptions};
use serde::{Deserialize, Serialize};

pub use crate::filter::FileFilter;
use crate::{APP_ID, CHOOSER_OPTION, chooser::window::ChooserWindow};

/// What the program wants to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Purpose {
    OpenFiles,
    OpenFolders,
    SaveFile,
    /// Saves files with these names into one folder.
    SaveFiles(Vec<String>),
}

/// Something else the program asks along with the files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
    /// Each value with its name, or nothing when the answer is yes or no.
    pub values: Vec<(String, String)>,
    pub selected: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChooserRequest {
    pub title: String,
    /// The window that asks, in the way of the desktop portal.
    pub parent: String,
    /// What the button says that accepts the files.
    pub accept_label: String,
    pub purpose: Purpose,
    pub takes_many: bool,
    pub folder: Option<PathBuf>,
    /// The name to save under.
    pub name: String,
    pub filters: Vec<FileFilter>,
    /// The place of the filter that is used first.
    pub filter: usize,
    pub choices: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChooserAnswer {
    /// The addresses of the files.
    pub uris: Vec<String>,
    pub filter: Option<FileFilter>,
    pub choices: Vec<(String, String)>,
}

impl Choice {
    const YES: &str = "true";
    const NO: &str = "false";

    fn value_name(&self) -> &str {
        if self.values.is_empty() {
            return if self.selected == Self::YES { "Yes" } else { "No" };
        }
        let value = self.values.iter().find(|(id, _)| *id == self.selected);
        value.map_or("", |(_, name)| name)
    }

    fn toggle(&mut self) {
        let other = if self.selected == Self::YES {
            Self::NO
        } else {
            Self::YES
        };
        other.clone_into(&mut self.selected);
    }
}

/// Opens the window in a process of its own.
pub fn start_window(request: &ChooserRequest) -> io::Result<(Child, ChildStdin)> {
    let mut child = Command::new(env::current_exe()?)
        .arg(CHOOSER_OPTION)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take();
    let mut input = input.ok_or_else(|| io::Error::other("the window has no input"))?;
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    input.write_all(&line)?;
    Ok((child, input))
}

/// Waits for the window to close and returns what the user chose, if anything.
pub fn read_answer(mut child: Child) -> io::Result<Option<ChooserAnswer>> {
    let mut text = String::new();
    if let Some(mut output) = child.stdout.take() {
        output.read_to_string(&mut text)?;
    }
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!("the window ended with {status}")));
    }
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&text)?))
}

/// Asks for a folder and waits for the answer, which is nothing if the user changed their mind.
pub fn ask_for_folder(parent: &str, title: &str, accept_label: &str, start: &Path) -> io::Result<Option<PathBuf>> {
    let request = ChooserRequest {
        title: title.to_owned(),
        parent: parent.to_owned(),
        accept_label: accept_label.to_owned(),
        purpose: Purpose::OpenFolders,
        takes_many: false,
        folder: Some(start.to_owned()),
        name: String::new(),
        filters: Vec::new(),
        filter: 0,
        choices: Vec::new(),
    };
    // The window closes when its input does.
    let (child, _input) = start_window(&request)?;
    let answer = read_answer(child)?;
    let uri = answer.and_then(|answer| answer.uris.into_iter().next());
    Ok(uri.as_deref().and_then(path_from_uri))
}

/// Reads the request from the input, shows the window and writes the answer to the output.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = BufReader::new(io::stdin());
    let mut line = String::new();
    input.read_line(&mut line)?;
    let request: ChooserRequest = serde_json::from_str(&line)?;
    let options = WindowOptions {
        app_id: APP_ID,
        size: Size::new(860.0, 560.0),
        min_size: Size::new(420.0, 320.0),
    };
    // The one who asked closes the input when nobody waits anymore.
    let wait_for_end = move || match io::copy(&mut input.by_ref(), &mut io::sink()) {
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "Lost the program that asked for files"),
    };
    let parent = request.parent.clone();
    rtk::window::run_dialog(options, &parent, |waker| {
        ChooserWindow::new(request, waker, wait_for_end)
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_without_values_is_yes_or_no() {
        let mut choice = Choice {
            id: "links".to_owned(),
            label: "Follow links".to_owned(),
            values: Vec::new(),
            selected: String::new(),
        };
        assert_eq!(choice.value_name(), "No");
        choice.toggle();
        assert_eq!((choice.value_name(), choice.selected.as_str()), ("Yes", "true"));
        choice.toggle();
        assert_eq!(choice.selected, "false");
    }
}

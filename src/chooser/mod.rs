//! Lets the user choose files for another program, in a window of its own.

mod window;

use std::{
    io::{self, BufRead, BufReader, Read},
    path::PathBuf,
};

use rtk::{Size, window::WindowOptions};
use serde::{Deserialize, Serialize};

pub use crate::filter::FileFilter;
use crate::{APP_ID, chooser::window::ChooserWindow};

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
    rtk::window::run(options, |waker| ChooserWindow::new(request, waker, wait_for_end))?;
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

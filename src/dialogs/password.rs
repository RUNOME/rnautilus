//! Asks for the password of an archive.

use std::path::PathBuf;

use rlibadwaita::widgets::{ButtonKind, Dialog, DialogBar, DialogEvent, Style, TextField};
use rtk::window::Ui;

use super::{Decision, FileDialog, name_of};
use crate::archive::Password;

pub struct PasswordDialog {
    archive: PathBuf,
    /// Where to unpack the archive, or nothing to look into it.
    to: Option<PathBuf>,
    was_wrong: bool,
    password: TextField,
    dialog: Dialog,
    is_new: bool,
}

impl PasswordDialog {
    pub fn new(archive: PathBuf, to: Option<PathBuf>, was_wrong: bool) -> Self {
        Self {
            archive,
            to,
            was_wrong,
            password: TextField::secret(),
            dialog: Dialog::default(),
            is_new: true,
        }
    }
}

impl FileDialog for PasswordDialog {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let is_empty = self.password.text().is_empty();
        let bar = DialogBar {
            title: "Password Required",
            accept: if self.to.is_some() { "Extract" } else { "Look Inside" },
            kind: ButtonKind::Suggested,
            is_ready: !is_empty,
        };
        let text = format!("“{}” is password-protected.", name_of(&self.archive));
        let ((), event) = self.dialog.show(ui, style, bar, |page| {
            page.explanation(&text);
            if std::mem::take(&mut self.is_new) {
                page.focus_next();
            }
            page.group("", 1);
            page.entry("Password", &mut self.password);
            if self.was_wrong && is_empty {
                page.problem("This password is wrong. Try again.");
            }
        });
        if event? == DialogEvent::Cancelled {
            return Some(Decision::Closed);
        }
        let password = Password::new(self.password.text());
        let archive = self.archive.clone();
        Some(match self.to.clone() {
            Some(to) => Decision::Unpack { archive, to, password },
            None => Decision::LookInside(archive, password),
        })
    }
}

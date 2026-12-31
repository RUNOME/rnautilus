//! What a server asks before it shows its files, and the protocols that work.

use rlibadwaita::widgets::{
    Answer, ButtonKind, Dialog, DialogBar, DialogEvent, Question, RowContent, SheetBar, SheetRoom, Style, TextField,
};
use rtk::window::Ui;

use super::{Decision, FileDialog};
use crate::servers::{ChoiceQuestion, Login, LoginQuestion};

/// Splits the text of a server into its first line and the rest.
fn split_text(text: &str) -> (&str, &str) {
    let (title, body) = text.split_once('\n').unwrap_or((text, ""));
    (title.trim(), body.trim())
}

/// Asks who the user is on a server.
pub struct LoginDialog {
    question: Option<LoginQuestion>,
    user: TextField,
    domain: TextField,
    password: TextField,
    is_anonymous: bool,
    is_saved: bool,
    /// Whether the server refused the last answer.
    was_wrong: bool,
    dialog: Dialog,
    is_new: bool,
}

impl LoginDialog {
    pub fn new(question: LoginQuestion, was_wrong: bool) -> Self {
        let wanted = &question.wanted;
        Self {
            user: TextField::new(wanted.user.clone().unwrap_or_default()),
            domain: TextField::new(wanted.domain.clone().unwrap_or_default()),
            password: TextField::secret(),
            is_anonymous: false,
            is_saved: false,
            was_wrong,
            dialog: Dialog::default(),
            is_new: true,
            question: Some(question),
        }
    }
}

impl FileDialog for LoginDialog {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let Some(question) = &self.question else {
            return Some(Decision::Closed);
        };
        let wanted = question.wanted.clone();
        let is_known = self.is_anonymous || wanted.user.is_none() || !self.user.text().trim().is_empty();
        let bar = DialogBar {
            title: "Sign In",
            accept: "Connect",
            kind: ButtonKind::Suggested,
            is_ready: is_known,
        };
        let (title, body) = split_text(&wanted.text);
        let ((), event) = self.dialog.show(ui, style, bar, |page| {
            // Most servers put the interesting part into the second line.
            page.explanation(if body.is_empty() { title } else { body });
            if wanted.may_be_anonymous {
                let content = RowContent {
                    title: "Connect as a Guest",
                    ..RowContent::default()
                };
                page.group("", 1);
                self.is_anonymous ^= page.switch(content, self.is_anonymous);
            }
            if self.is_anonymous {
                return;
            }
            let fields = [wanted.user.is_some(), wanted.domain.is_some(), wanted.has_password];
            page.group("", fields.into_iter().filter(|is_wanted| *is_wanted).count());
            let is_new = std::mem::take(&mut self.is_new);
            // The password is all that is missing when the name is known.
            let starts_with_user = self.user.text().is_empty();
            if wanted.user.is_some() {
                if is_new && starts_with_user {
                    page.focus_next();
                }
                page.entry("Username", &mut self.user);
            }
            if wanted.domain.is_some() {
                page.entry("Domain", &mut self.domain);
            }
            if wanted.has_password {
                if is_new && (!starts_with_user || wanted.user.is_none()) {
                    page.focus_next();
                }
                page.entry("Password", &mut self.password);
            }
            if self.was_wrong && self.password.text().is_empty() {
                page.problem("The server refused this login. Try again.");
            }
            if wanted.can_save {
                let content = RowContent {
                    title: "Remember Password",
                    ..RowContent::default()
                };
                page.group("", 1);
                self.is_saved ^= page.switch(content, self.is_saved);
            }
        });
        if event? == DialogEvent::Accepted
            && let Some(question) = self.question.take()
        {
            question.accept(Login {
                user: self.user.text().trim().to_owned(),
                domain: self.domain.text().trim().to_owned(),
                password: self.password.text().to_owned(),
                is_anonymous: self.is_anonymous,
                is_saved: self.is_saved,
            });
        }
        Some(Decision::Closed)
    }
}

/// Lets the user decide about a server that is not trusted yet.
pub struct TrustDialog {
    question: Option<ChoiceQuestion>,
}

impl TrustDialog {
    pub fn new(question: ChoiceQuestion) -> Self {
        Self {
            question: Some(question),
        }
    }
}

impl FileDialog for TrustDialog {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let Some(question) = &self.question else {
            return Some(Decision::Closed);
        };
        let (title, body) = split_text(&question.text);
        // The safe answer is the last one of the server, but people look for it at the start.
        let answers: Vec<Answer<usize>> = question
            .choices
            .iter()
            .enumerate()
            .rev()
            .map(|(action, label)| Answer {
                label,
                kind: ButtonKind::Normal,
                action,
            })
            .collect();
        let shown = Question {
            title,
            body,
            answers: &answers,
        };
        let chosen = shown.show(ui, style)?;
        if let Some(question) = self.question.take() {
            question.accept(u32::try_from(chosen).unwrap_or_default());
        }
        Some(Decision::Closed)
    }
}

/// Lists how addresses can start.
#[derive(Default)]
pub struct Protocols {
    dialog: Dialog,
}

const PROTOCOLS: [(&str, &str); 5] = [
    ("SSH File Transfer Protocol", "sftp:// or ssh://"),
    ("Windows Shares and Samba", "smb://"),
    ("Network File System", "nfs://"),
    ("WebDAV", "dav:// or davs://"),
    ("File Transfer Protocol", "ftp:// or ftps://"),
];

impl FileDialog for Protocols {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let bar = SheetBar {
            title: "Available Protocols",
            room: SheetRoom::NARROW,
            start: None,
            end: None,
        };
        let ((), event) = self.dialog.show_sheet(ui, style, bar, |page| {
            page.group("", PROTOCOLS.len());
            for (name, start) in PROTOCOLS {
                page.property(name, start);
            }
            page.note("An address has a protocol, a server and maybe a folder, as in sftp://server/folder.");
        });
        event.map(|_| Decision::Closed)
    }
}

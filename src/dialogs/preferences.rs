//! What the user can choose for all windows.

use rlibadwaita::widgets::{Chooser, ChooserEvent, Dialog, Page, RowContent, SheetBar, SheetEvent, SheetRoom, Style};
use rtk::window::Ui;

use super::{Decision, FileDialog};
use crate::choices::{Choices, Reach};

const MENUS_TEXT: &str =
    "Show more actions in the menus. Keyboard shortcuts can be used even if the actions are not shown.";
const SPEED_TEXT: &str = "These features may cause slowdowns and excess network usage, especially when browsing files \
     outside this device, such as on a remote server.";
const TIMES_TEXT: &str = "Choose how dates and times are displayed in list and grid views.";

/// Which work is limited to some places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    Search,
    Thumbnails,
    Counts,
}

impl Work {
    const ALL: [(Self, &str); 3] = [
        (Self::Search, "Search in Subfolders"),
        (Self::Thumbnails, "Show Thumbnails"),
        (Self::Counts, "Count Number of Files in Folders"),
    ];

    fn reach(self, choices: &mut Choices) -> &mut Reach {
        match self {
            Self::Search => &mut choices.search_below,
            Self::Thumbnails => &mut choices.thumbnails,
            Self::Counts => &mut choices.counts,
        }
    }
}

pub struct Preferences {
    choices: Choices,
    dialog: Dialog,
    picking: Option<(Work, Chooser)>,
}

fn titled(title: &str) -> RowContent<'_> {
    RowContent {
        title,
        ..RowContent::default()
    }
}

impl Preferences {
    pub fn new(choices: Choices) -> Self {
        Self {
            choices,
            dialog: Dialog::default(),
            picking: None,
        }
    }

    /// Draws all choices and returns the work whose reach the user wants to change.
    fn show_rows(&mut self, page: &mut Page) -> Option<Work> {
        let choices = &mut self.choices;
        page.group("General", 3);
        choices.has_folders_first ^= page.switch(titled("Sort Folders Before Files"), choices.has_folders_first);
        choices.has_tree ^= page.switch(titled("Expandable Folders in List View"), choices.has_tree);
        let clicks = ["Single-Click", "Double-Click"];
        let used = usize::from(!choices.opens_with_one_click);
        if let Some(picked) = page.toggles(titled("Action to Open Items"), &clicks, used) {
            choices.opens_with_one_click = picked == 0;
        }

        page.explained_group("Optional Context Menu Actions", MENUS_TEXT, 2);
        choices.can_link ^= page.switch(titled("Create Link"), choices.can_link);
        choices.can_delete ^= page.switch(titled("Delete Permanently"), choices.can_delete);

        page.explained_group("Performance", SPEED_TEXT, Work::ALL.len());
        let mut wanted = None;
        for (work, title) in Work::ALL {
            let reach = work.reach(choices).name();
            if page.drop_down(titled(title), reach) {
                wanted = Some(work);
            }
        }

        page.explained_group("Date and Time Format", TIMES_TEXT, 2);
        let formats = [
            (false, "Simple", "Today, 4:26\u{202f}PM"),
            (true, "Detailed", "12/30/2026, 4:26\u{202f}PM"),
        ];
        for (is_exact, title, subtitle) in formats {
            let content = RowContent {
                title,
                subtitle,
                ..RowContent::default()
            };
            if page.radio(content, choices.has_exact_times == is_exact) {
                choices.has_exact_times = is_exact;
            }
        }
        wanted
    }

    fn show_reaches(&mut self, ui: &mut Ui, style: &Style) {
        let Some((work, chooser)) = &mut self.picking else {
            return;
        };
        let Some(event) = chooser.show(ui, style) else {
            return;
        };
        if let ChooserEvent::Chosen(index) = event {
            *work.reach(&mut self.choices) = Reach::ALL[index].0;
        }
        self.picking = None;
        ui.refresh();
    }
}

impl FileDialog for Preferences {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let before = self.choices.clone();
        let bar = SheetBar {
            title: "Preferences",
            room: SheetRoom::WIDE,
            start: None,
            end: None,
        };
        let mut dialog = std::mem::take(&mut self.dialog);
        let is_covered = self.picking.is_some();
        let (wanted, event) = ui.covered(is_covered, |ui| {
            dialog.show_sheet(ui, style, bar, |page| self.show_rows(page))
        });
        self.dialog = dialog;
        if let Some(work) = wanted {
            let names = Reach::ALL.iter().map(|(_, name)| (*name).to_owned()).collect();
            let used = *work.reach(&mut self.choices);
            let chosen = Reach::ALL.iter().position(|(reach, _)| *reach == used);
            self.picking = Some((work, Chooser::new("Where", names, chosen).at_control(ui)));
        }
        self.show_reaches(ui, style);
        if self.choices != before {
            return Some(Decision::Choices(Box::new(self.choices.clone())));
        }
        (event? == SheetEvent::Closed).then_some(Decision::Closed)
    }
}

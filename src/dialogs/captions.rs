//! Lets the user choose what stands below the names of files.

use rlibadwaita::widgets::{Chooser, ChooserEvent, Dialog, RowContent, SheetBar, SheetEvent, SheetRoom, Style};
use rtk::window::Ui;

use super::{Decision, FileDialog};
use crate::choices::{CAPTION_COUNT, Caption, Choices};

const ROOM: SheetRoom = SheetRoom {
    width: 600.0,
    margin: 42.0,
};
const TEXT: &str = "Add information to be displayed beneath file and folder names. More information will appear \
     when zooming closer.";
const PLACES: [&str; CAPTION_COUNT] = ["First", "Second", "Third"];

pub struct Captions {
    choices: Choices,
    dialog: Dialog,
    /// The caption that is changed with the list to pick from.
    picking: Option<(usize, Chooser)>,
}

impl Captions {
    pub fn new(choices: Choices) -> Self {
        Self {
            choices,
            dialog: Dialog::default(),
            picking: None,
        }
    }

    /// Returns whether the user picked another caption.
    fn show_kinds(&mut self, ui: &mut Ui, style: &Style) -> bool {
        let Some((place, chooser)) = &mut self.picking else {
            return false;
        };
        let Some(event) = chooser.show(ui, style) else {
            return false;
        };
        let is_chosen = if let ChooserEvent::Chosen(index) = event {
            self.choices.captions[*place] = Caption::ALL[index].0;
            true
        } else {
            false
        };
        self.picking = None;
        ui.refresh();
        is_chosen
    }
}

impl FileDialog for Captions {
    fn show(&mut self, ui: &mut Ui, style: &Style) -> Option<Decision> {
        let bar = SheetBar {
            title: "Grid View Captions",
            room: ROOM,
            start: None,
            end: None,
        };
        let captions = self.choices.captions;
        let dialog = &mut self.dialog;
        let (wanted, event) = ui.covered(self.picking.is_some(), |ui| {
            dialog.show_sheet(ui, style, bar, |page| {
                page.explanation(TEXT);
                page.group("", CAPTION_COUNT);
                let mut wanted = None;
                for (index, caption) in captions.into_iter().enumerate() {
                    let content = RowContent {
                        title: PLACES[index],
                        ..RowContent::default()
                    };
                    if page.drop_down(content, caption.name()) {
                        wanted = Some(index);
                    }
                }
                wanted
            })
        });
        if let Some(place) = wanted {
            let names = Caption::ALL.iter().map(|(_, name)| (*name).to_owned()).collect();
            let chosen = Caption::ALL.iter().position(|(caption, _)| *caption == captions[place]);
            self.picking = Some((place, Chooser::new("Caption", names, chosen).at_control(ui)));
        }
        if self.show_kinds(ui, style) {
            return Some(Decision::Choices(Box::new(self.choices.clone())));
        }
        (event? == SheetEvent::Closed).then_some(Decision::Closed)
    }
}

//! Opens and ejects the disks in the sidebar.

use std::path::PathBuf;

use rtk::window::Waker;
use runome_settings_daemon::client::{
    ServiceLink,
    drives::{Drive, DriveRequest, Drives},
};

pub struct DriveList {
    /// None when the thread for it could not start.
    link: Option<ServiceLink<Drives>>,
    /// The disk to show once it is opened.
    opening: Option<Drive>,
}

impl DriveList {
    pub fn start(waker: Waker) -> Self {
        let link = ServiceLink::start(move || waker.wake())
            .inspect_err(|error| tracing::error!(%error, "Disks are not shown"))
            .ok();
        Self { link, opening: None }
    }

    /// Takes in changes and returns whether there were any.
    pub fn has_changed(&mut self) -> bool {
        self.link.as_mut().is_some_and(ServiceLink::has_changed)
    }

    pub fn all(&self) -> &[Drive] {
        self.link.as_ref().map_or(&[], |link| link.state())
    }

    pub fn open(&mut self, drive: Drive) {
        if let Some(link) = &mut self.link {
            link.request(DriveRequest::Open(drive.clone()));
            self.opening = Some(drive);
        }
    }

    pub fn eject(&mut self, drive: Drive) {
        if let Some(link) = &mut self.link {
            link.request(DriveRequest::Eject(drive));
        }
    }

    /// Returns the folder of the disk the user wanted to see, once it is there.
    pub fn take_opened(&mut self) -> Option<PathBuf> {
        let wanted = self.opening.as_ref()?;
        let folder = self.all().iter().find(|drive| drive.is_same(wanted))?.folder.clone()?;
        self.opening = None;
        Some(folder)
    }

    /// Returns once why a disk could not be opened or ejected.
    pub fn take_problem(&mut self) -> Option<String> {
        let problem = self.link.as_mut()?.take_problem()?;
        self.opening = None;
        Some(format!("The disk cannot be used: {problem}"))
    }

    /// Returns whether a disk is still being opened or written to.
    pub fn is_busy(&self) -> bool {
        self.link.as_ref().is_some_and(ServiceLink::is_busy)
    }
}

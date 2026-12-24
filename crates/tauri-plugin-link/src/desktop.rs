use std::marker::PhantomData;

use tauri::{AppHandle, Runtime};

use crate::{
    host::HostTracker, state::Tracker, Error, HostEvent, HostInfo, HostRequest, HostStatus,
    JoinRequest, LinkEvent, LinkInfo, Status,
};

pub struct Link<R: Runtime> {
    tracker: Tracker,
    hosting: HostTracker,
    runtime: PhantomData<fn() -> R>,
}

pub(crate) fn init<R: Runtime>(_app: &AppHandle<R>) -> Link<R> {
    Link {
        tracker: Tracker::default(),
        hosting: HostTracker::default(),
        runtime: PhantomData,
    }
}

impl<R: Runtime> Link<R> {
    pub async fn join(&self, _request: JoinRequest) -> Result<LinkInfo, Error> {
        Err(Error::Unsupported)
    }

    pub async fn leave(&self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    pub fn status(&self) -> Status {
        self.tracker.status()
    }

    pub async fn host(&self, _request: HostRequest) -> Result<HostInfo, Error> {
        Err(Error::Unsupported)
    }

    pub async fn unhost(&self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    pub fn host_status(&self) -> HostStatus {
        self.hosting.status()
    }

    /// Never called here: this plugin hosts nothing on a computer.
    pub fn on_host_event(&self, listener: impl Fn(&HostEvent) + Send + Sync + 'static) {
        self.hosting.listen(listener);
    }

    /// Never called here: there is no link on a computer.
    pub fn on_event(&self, listener: impl Fn(&LinkEvent) + Send + Sync + 'static) {
        self.tracker.listen(listener);
    }
}

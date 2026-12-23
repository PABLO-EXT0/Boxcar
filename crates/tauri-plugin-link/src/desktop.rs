use std::marker::PhantomData;

use tauri::{AppHandle, Runtime};

use crate::{state::Tracker, Error, JoinRequest, LinkEvent, LinkInfo, Status};

pub struct Link<R: Runtime> {
    tracker: Tracker,
    runtime: PhantomData<fn() -> R>,
}

pub(crate) fn init<R: Runtime>(_app: &AppHandle<R>) -> Link<R> {
    Link {
        tracker: Tracker::default(),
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

    /// Never called here: there is no link on a computer.
    pub fn on_event(&self, listener: impl Fn(&LinkEvent) + Send + Sync + 'static) {
        self.tracker.listen(listener);
    }
}

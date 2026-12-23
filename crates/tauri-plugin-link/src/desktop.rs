use std::marker::PhantomData;

use tauri::{AppHandle, Runtime};

use crate::Error;

pub struct Link<R: Runtime>(PhantomData<fn() -> R>);

pub(crate) fn init<R: Runtime>(_app: &AppHandle<R>) -> Link<R> {
    Link(PhantomData)
}

impl<R: Runtime> Link<R> {
    pub fn join(&self, _ssid: &str, _passphrase: &str) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

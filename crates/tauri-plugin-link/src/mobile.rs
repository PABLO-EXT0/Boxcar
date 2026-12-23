use serde::de::DeserializeOwned;
use tauri::{
    plugin::{PluginApi, PluginHandle},
    Runtime,
};

use crate::Error;

const PLUGIN_IDENTIFIER: &str = "com.boxcar.link";

/// The handle to the Kotlin side, `LinkPlugin`.
pub struct Link<R: Runtime>(#[allow(dead_code)] PluginHandle<R>);

pub(crate) fn init<R: Runtime, C: DeserializeOwned>(
    api: PluginApi<R, C>,
) -> Result<Link<R>, Box<dyn std::error::Error>> {
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "LinkPlugin")?;
    Ok(Link(handle))
}

impl<R: Runtime> Link<R> {
    pub fn join(&self, _ssid: &str, _passphrase: &str) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

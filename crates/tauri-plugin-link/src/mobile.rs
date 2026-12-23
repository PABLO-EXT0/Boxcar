use std::os::fd::{AsFd, AsRawFd};

use serde::{de::DeserializeOwned, Serialize};
use tauri::{
    ipc::Channel,
    plugin::{mobile::PluginInvokeError, PluginApi, PluginHandle},
    Runtime,
};

use crate::{state::Tracker, Error, JoinRequest, LinkEvent, LinkInfo, Status};

const PLUGIN_IDENTIFIER: &str = "com.boxcar.link";

// From the NDK's <android/multinetwork.h>, API 23.
#[link(name = "android")]
extern "C" {
    fn android_setsocknetwork(network: u64, fd: std::ffi::c_int) -> std::ffi::c_int;
}

/// The handle to the Kotlin side, `LinkPlugin`.
pub struct Link<R: Runtime> {
    plugin: PluginHandle<R>,
    tracker: Tracker,
    /// Kotlin reports every change here.
    events: Channel<serde_json::Value>,
}

pub(crate) fn init<R: Runtime, C: DeserializeOwned>(
    api: PluginApi<R, C>,
) -> Result<Link<R>, Box<dyn std::error::Error>> {
    let plugin = api.register_android_plugin(PLUGIN_IDENTIFIER, "LinkPlugin")?;
    let tracker = Tracker::default();
    let sink = tracker.clone();
    let events = Channel::new(move |body| {
        sink.apply(body.deserialize::<LinkEvent>()?);
        Ok(())
    });
    Ok(Link {
        plugin,
        tracker,
        events,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JoinArgs<'a> {
    #[serde(flatten)]
    request: JoinRequest,
    on_event: &'a Channel<serde_json::Value>,
}

impl<R: Runtime> Link<R> {
    /// Joins the network and ties the whole app to it. Android may ask the
    /// person first, so this can take a while. Call it with the app on screen.
    pub async fn join(&self, request: JoinRequest) -> Result<LinkInfo, Error> {
        let args = JoinArgs {
            request,
            on_event: &self.events,
        };
        self.plugin
            .run_mobile_plugin_async("join", args)
            .await
            .map_err(refusal)
    }

    /// Leaves the network and unties the app. Also call it after a lost link
    /// that will not be joined again.
    pub async fn leave(&self) -> Result<(), Error> {
        self.plugin
            .run_mobile_plugin_async::<serde_json::Value>("leave", ())
            .await
            .map(drop)
            .map_err(refusal)
    }

    pub fn status(&self) -> Status {
        self.tracker.status()
    }

    /// Calls `listener` on every change. It runs on Android's main thread, so it
    /// must not block: pass the event on and return.
    pub fn on_event(&self, listener: impl Fn(&LinkEvent) + Send + Sync + 'static) {
        self.tracker.listen(listener);
    }

    /// Ties one socket to the link, and fails if there is none. Call it before
    /// `connect` or `bind`.
    ///
    /// Sockets opened after `join` are tied already. This is the stricter check,
    /// and it also covers a socket that was opened before.
    pub fn bind_socket(&self, socket: &impl AsFd) -> Result<(), Error> {
        let Status::Joined { link } = self.status() else {
            return Err(Error::NotJoined);
        };
        let fd = socket.as_fd();
        // SAFETY: `fd` is borrowed from `socket`, so it is open for this call.
        match unsafe { android_setsocknetwork(link.network_handle, fd.as_raw_fd()) } {
            0 => Ok(()),
            _ => Err(Error::Bind(std::io::Error::last_os_error())),
        }
    }
}

fn refusal(error: PluginInvokeError) -> Error {
    match error {
        PluginInvokeError::InvokeRejected(response) => Error::Refused {
            code: response.code.unwrap_or_else(|| "plugin".into()),
            message: response.message.unwrap_or_default(),
        },
        other => Error::Plugin(other.to_string()),
    }
}

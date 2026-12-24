use tauri::{command, AppHandle, Runtime};

use crate::{Error, HostInfo, HostRequest, HostStatus, JoinRequest, LinkExt, LinkInfo, Status};

#[command]
pub(crate) async fn join<R: Runtime>(
    app: AppHandle<R>,
    request: JoinRequest,
) -> Result<LinkInfo, Error> {
    app.link().join(request).await
}

#[command]
pub(crate) async fn leave<R: Runtime>(app: AppHandle<R>) -> Result<(), Error> {
    app.link().leave().await
}

#[command]
pub(crate) fn status<R: Runtime>(app: AppHandle<R>) -> Status {
    app.link().status()
}

#[command]
pub(crate) async fn host<R: Runtime>(
    app: AppHandle<R>,
    request: HostRequest,
) -> Result<HostInfo, Error> {
    app.link().host(request).await
}

#[command]
pub(crate) async fn unhost<R: Runtime>(app: AppHandle<R>) -> Result<(), Error> {
    app.link().unhost().await
}

#[command]
pub(crate) fn host_status<R: Runtime>(app: AppHandle<R>) -> HostStatus {
    app.link().host_status()
}

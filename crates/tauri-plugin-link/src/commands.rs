use tauri::{command, AppHandle, Runtime};

use crate::{Error, JoinRequest, LinkExt, LinkInfo, Status};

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

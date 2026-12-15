//! New versions of the program itself: looks for them, checks their signature and lets the
//! installer do the rest.
//!
//! Where to look and which signature to trust is added to the configuration of Tauri when a
//! release is built, see `scripts/release.ps1`. Other builds, and copies without an installer, do not update.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use url::Url;

use crate::backend::Backend;
use crate::error::{UiError, UiResult};
use crate::settings::{ProxyMode, Settings};

/// The start of the program has more important things to do.
const FIRST: Duration = Duration::from_secs(60);
const AGAIN: Duration = Duration::from_secs(24 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<Update>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    /// Whether this copy can update itself.
    supported: bool,
    /// The newer version, if one was found.
    version: Option<String>,
}

impl Updates {
    fn state(&self, app: &AppHandle) -> UpdateState {
        let found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        UpdateState {
            supported: is_supported(app),
            version: found.as_ref().map(|update| update.version.clone()),
        }
    }

    fn found(&self) -> Option<Update> {
        let found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        found.clone()
    }

    fn set(&self, update: Option<Update>) {
        *self.found.lock().unwrap_or_else(PoisonError::into_inner) = update;
    }
}

/// Whether this copy was made to be updated.
fn is_supported(app: &AppHandle) -> bool {
    let config = app.config().plugins.0.get("updater");
    let has_source = config
        .and_then(|config| config.get("endpoints")?.as_array())
        .is_some_and(|endpoints| !endpoints.is_empty());
    has_source && std::env::current_exe().is_ok_and(|exe| is_installed(&exe))
}

/// The installer leaves its counterpart next to the program. Copies from the zip file do
/// not have one, and an installer would put the new version elsewhere.
fn is_installed(exe: &Path) -> bool {
    exe.with_file_name("uninstall.exe").is_file()
}

/// Looks for a new version once a day, if the user wants that.
pub async fn keep_looking(app: AppHandle) {
    if !is_supported(&app) {
        return;
    }
    tokio::time::sleep(FIRST).await;
    loop {
        if app.state::<Backend>().settings().check_updates
            && let Err(error) = look(&app).await
        {
            tracing::warn!(%error, "cannot look for a new version");
        }
        tokio::time::sleep(AGAIN).await;
    }
}

async fn look(app: &AppHandle) -> UiResult<()> {
    if !is_supported(app) {
        return Ok(());
    }
    let backend = app.state::<Backend>();
    let mut builder = app
        .updater_builder()
        // For each piece, not for all of a large file.
        .configure_client(|client| client.connect_timeout(TIMEOUT).read_timeout(TIMEOUT))
        // Starts again in the foreground, also if Windows had started this one hidden.
        .restart_after_install(false)
        .installer_arg("/R");
    let Settings {
        proxy_mode,
        proxy_url,
        ..
    } = backend.settings();
    match proxy_mode {
        ProxyMode::System => {}
        ProxyMode::Direct => builder = builder.no_proxy(),
        ProxyMode::Manual => {
            let proxy = Url::parse(proxy_url.trim()).map_err(|e| UiError::new("proxy", e))?;
            builder = builder.proxy(proxy);
        }
    }
    let update = builder.build().map_err(failed)?.check().await;
    backend.updates.set(update.map_err(failed)?);
    if let Err(error) = app.emit("update-found", backend.updates.state(app)) {
        tracing::warn!(%error, "cannot tell the window about a new version");
    }
    Ok(())
}

fn failed(error: tauri_plugin_updater::Error) -> UiError {
    UiError::new("update", error)
}

#[tauri::command]
pub fn update_state(app: AppHandle, backend: State<'_, Backend>) -> UpdateState {
    backend.updates.state(&app)
}

#[tauri::command]
pub async fn check_update(app: AppHandle, backend: State<'_, Backend>) -> UiResult<UpdateState> {
    look(&app).await?;
    Ok(backend.updates.state(&app))
}

/// Ends the program if it works. The installer starts the new version.
#[tauri::command]
pub async fn install_update(app: AppHandle, backend: State<'_, Backend>) -> UiResult<()> {
    let update = backend
        .updates
        .found()
        .ok_or_else(|| UiError::new("update", "there is no new version"))?;
    // Includes checking the signature. Downloads go on until then.
    let installer = update.download(|_, _| {}, || {}).await.map_err(failed)?;
    tracing::info!(version = update.version, "installing a new version");
    backend.shutdown().await;
    if let Err(error) = update.install(installer) {
        // Nothing has changed, but the engine has ended.
        tracing::error!(%error, "the installer did not start");
        app.restart();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_installed_copies_update() {
        let folder = tempfile::tempdir().unwrap();
        let exe = folder.path().join("nexload.exe");
        assert!(!is_installed(&exe));
        std::fs::write(folder.path().join("uninstall.exe"), "").unwrap();
        assert!(is_installed(&exe));
    }
}

//! Offers to download links that the user copies. Off unless turned on in the settings.

use std::time::Duration;

use nexload_engine::filename;
use tauri::{AppHandle, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;
use url::Url;

use crate::backend::Backend;
use crate::{links, native, windows};

/// Reading a counter this often costs nothing measurable, and spares a hidden window that
/// would receive the messages about changes.
const INTERVAL: Duration = Duration::from_millis(500);

/// Runs until the task is aborted.
pub async fn watch(app: AppHandle) {
    let mut before = native::clipboard_version();
    let mut last_offer = String::new();
    loop {
        tokio::time::sleep(INTERVAL).await;
        let version = native::clipboard_version();
        if version == before {
            continue;
        }
        before = version;
        // Links copied in this program are in its list already.
        let ours = app.webview_windows().into_values();
        if ours.into_iter().any(|w| w.is_focused().unwrap_or(false)) {
            continue;
        }
        let Ok(text) = app.clipboard().read_text() else {
            continue;
        };
        let settings = app.state::<Backend>().settings();
        let wanted = links::single(&text).filter(|link| {
            let name = Url::parse(link).map(|url| filename::choose(None, &url, None));
            name.is_ok_and(|name| settings.category_of(&name).is_some())
        });
        if let Some(link) = wanted.filter(|link| *link != last_offer) {
            last_offer = link.to_owned();
            windows::offer(&app);
        }
    }
}

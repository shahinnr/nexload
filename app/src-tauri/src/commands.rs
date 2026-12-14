//! What web pages may call. Downloads are named by number, never by path, so that a page
//! cannot open or delete anything that is not a download.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use url::Url;
use vela_engine::platform::InterfaceKind;
use vela_engine::{
    APP_NAME, AddDownload, Checksum, Compression, DNS_PROVIDERS, DownloadId, ErrorKind, Usage,
};

use crate::backend::Backend;
use crate::error::{UiError, UiResult};
use crate::hub::{self, DownloadView, Interface, LogEntry, Segment};
use crate::native::{self, ButtonPlace};
use crate::settings::Settings;
use crate::text::Language;
use crate::windows;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    app_name: &'static str,
    version: &'static str,
    /// The language to show if the settings say "system".
    system_language: Language,
    /// The window has a translucent background.
    mica: bool,
    dns_providers: HashMap<&'static str, &'static str>,
    settings: Settings,
    downloads: Vec<DownloadView>,
}

#[tauri::command]
pub async fn snapshot(window: WebviewWindow, backend: State<'_, Backend>) -> UiResult<Snapshot> {
    // The small window has no list.
    let downloads = if window.label() == windows::MAIN {
        backend.engine.list().await?
    } else {
        Vec::new()
    };
    Ok(Snapshot {
        app_name: APP_NAME,
        version: env!("CARGO_PKG_VERSION"),
        system_language: Language::System.resolve(),
        mica: native::has_mica(),
        dns_providers: DNS_PROVIDERS.iter().copied().collect(),
        settings: backend.settings(),
        downloads: downloads.into_iter().map(|d| backend.hub.view(d)).collect(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    name: String,
    total: Option<u64>,
    resumable: bool,
    content_type: Option<String>,
    /// The archive's files can be listed and downloaded one by one.
    archive: bool,
}

#[tauri::command]
pub async fn probe(backend: State<'_, Backend>, url: String) -> UiResult<FileView> {
    let file = backend.engine.probe(&url, &[]).await?;
    let zip = file.file_name.to_ascii_lowercase().ends_with(".zip");
    Ok(FileView {
        archive: zip && file.resumable,
        name: file.file_name,
        total: file.total,
        resumable: file.resumable,
        content_type: file.content_type,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRequest {
    url: String,
    directory: PathBuf,
    file_name: Option<String>,
    #[serde(default)]
    mirrors: Vec<String>,
    checksum: Option<String>,
    #[serde(default)]
    sequential: bool,
    start: bool,
}

impl AddRequest {
    fn into_engine(self, settings: &Settings) -> UiResult<AddDownload> {
        if !self.directory.is_absolute() {
            return Err(UiError::input("the folder needs a full path"));
        }
        Ok(AddDownload {
            checksum: parse_checksum(self.checksum)?,
            url: self.url,
            directory: self.directory,
            file_name: self.file_name.filter(|n| !n.trim().is_empty()),
            connections: settings.connections,
            mirrors: self.mirrors,
            sequential: self.sequential,
            ..AddDownload::default()
        })
    }
}

fn parse_checksum(text: Option<String>) -> UiResult<Option<Checksum>> {
    let text = text.filter(|t| !t.trim().is_empty());
    Ok(text.map(|t| t.trim().parse()).transpose()?)
}

#[tauri::command]
pub async fn add_download(
    backend: State<'_, Backend>,
    request: AddRequest,
) -> UiResult<DownloadId> {
    let start = request.start;
    let request = request.into_engine(&backend.settings())?;
    let id = backend.engine.add(request).await?;
    if start {
        backend.engine.start(id).await?;
    }
    Ok(id)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZipEntryView {
    name: String,
    size: u64,
    compressed_size: u64,
    folder: bool,
    /// Why this file cannot be fetched on its own.
    problem: Option<&'static str>,
}

#[tauri::command]
pub async fn zip_entries(backend: State<'_, Backend>, url: String) -> UiResult<Vec<ZipEntryView>> {
    let entries = backend.engine.zip_entries(&url, &[]).await?;
    let view = |e: vela_engine::ZipEntry| ZipEntryView {
        problem: if e.encrypted {
            Some("encrypted")
        } else if matches!(e.compression, Compression::Unsupported(_)) {
            Some("method")
        } else {
            None
        },
        name: e.name,
        size: e.size,
        compressed_size: e.compressed_size,
        folder: e.is_folder,
    };
    Ok(entries.into_iter().map(view).collect())
}

#[tauri::command]
pub async fn add_from_zip(
    backend: State<'_, Backend>,
    request: AddRequest,
    names: Vec<String>,
) -> UiResult<Vec<DownloadId>> {
    let start = request.start;
    let request = request.into_engine(&backend.settings())?;
    let ids = backend.engine.add_from_zip(request, &names).await?;
    if start {
        for &id in &ids {
            backend.engine.start(id).await?;
        }
    }
    Ok(ids)
}

#[tauri::command]
pub async fn start(backend: State<'_, Backend>, ids: Vec<DownloadId>) -> UiResult<()> {
    for id in ids {
        backend.engine.start(id).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn pause(backend: State<'_, Backend>, ids: Vec<DownloadId>) -> UiResult<()> {
    for id in ids {
        backend.engine.pause(id).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn start_all(backend: State<'_, Backend>) -> UiResult<()> {
    backend.start_all().await
}

#[tauri::command]
pub async fn pause_all(backend: State<'_, Backend>) -> UiResult<()> {
    backend.pause_all().await
}

#[tauri::command]
pub async fn restart(backend: State<'_, Backend>, id: DownloadId) -> UiResult<()> {
    Ok(backend.engine.restart(id).await?)
}

#[tauri::command]
pub async fn remove(
    backend: State<'_, Backend>,
    ids: Vec<DownloadId>,
    delete_files: bool,
) -> UiResult<()> {
    for id in ids {
        match backend.remove(id, delete_files).await {
            // Someone was faster, which is fine.
            Err(error) if error.kind == ErrorKind::NotFound.as_str() => {}
            result => result?,
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn open_file(
    app: AppHandle,
    backend: State<'_, Backend>,
    id: DownloadId,
) -> UiResult<()> {
    backend.open_file(&app, id).await
}

#[tauri::command]
pub async fn open_folder(
    app: AppHandle,
    backend: State<'_, Backend>,
    id: DownloadId,
) -> UiResult<()> {
    backend.open_folder(&app, id).await
}

#[tauri::command]
pub async fn open_logs(app: AppHandle, backend: State<'_, Backend>) -> UiResult<()> {
    let logs = backend.data_dir.join("logs");
    app.opener()
        .open_path(logs.to_string_lossy(), None::<&str>)
        .map_err(UiError::internal)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    id: DownloadId,
    mirrors: Vec<String>,
    checksum: Option<String>,
    segments: Vec<Segment>,
    interfaces: Vec<Interface>,
    playable: bool,
    /// One value per second.
    speeds: Vec<u64>,
    log: Vec<LogEntry>,
}

/// Everything for the detail panel. Updates follow until `watch` is called.
#[tauri::command]
pub async fn details(backend: State<'_, Backend>, id: DownloadId) -> UiResult<Details> {
    backend.hub.watch(Some(id));
    let download = backend.engine.get(id).await?;
    let saved = backend.engine.segments(id).await?;
    let recorded = backend.hub.recorded(id);
    let live = recorded.live.as_ref();
    Ok(Details {
        id,
        mirrors: download.mirrors,
        checksum: download.checksum.map(|c| c.to_string()),
        segments: hub::segments(live.map_or(&saved, |p| &p.segments)),
        interfaces: live.map(hub::interfaces).unwrap_or_default(),
        playable: live.is_some_and(|p| p.playable),
        speeds: recorded.speeds,
        log: recorded.log,
    })
}

#[tauri::command]
pub fn watch(backend: State<'_, Backend>, id: Option<DownloadId>) {
    backend.hub.watch(id);
}

#[tauri::command]
pub async fn set_speed_limit(
    backend: State<'_, Backend>,
    id: DownloadId,
    limit: Option<u64>,
) -> UiResult<()> {
    backend.engine.set_speed_limit(id, limit).await?;
    backend.hub.touch(id);
    Ok(())
}

#[tauri::command]
pub async fn set_connections(
    backend: State<'_, Backend>,
    id: DownloadId,
    connections: Option<u32>,
) -> UiResult<()> {
    backend.engine.set_connections(id, connections).await?;
    backend.hub.touch(id);
    Ok(())
}

#[tauri::command]
pub async fn set_sequential(
    backend: State<'_, Backend>,
    id: DownloadId,
    sequential: bool,
) -> UiResult<()> {
    backend.engine.set_sequential(id, sequential).await?;
    backend.hub.touch(id);
    Ok(())
}

#[tauri::command]
pub async fn set_checksum(
    backend: State<'_, Backend>,
    id: DownloadId,
    checksum: Option<String>,
) -> UiResult<()> {
    let checksum = parse_checksum(checksum)?;
    Ok(backend.engine.set_checksum(id, checksum).await?)
}

#[tauri::command]
pub async fn add_mirror(backend: State<'_, Backend>, id: DownloadId, url: String) -> UiResult<()> {
    Ok(backend.engine.add_mirror(id, &url).await?)
}

#[tauri::command]
pub async fn refresh_link(
    backend: State<'_, Backend>,
    id: DownloadId,
    url: String,
) -> UiResult<()> {
    Ok(backend.engine.refresh_link(id, &url, Vec::new()).await?)
}

#[derive(Serialize)]
pub struct InterfaceView {
    id: String,
    name: String,
    kind: &'static str,
    metered: bool,
    used: UsageView,
    /// Bytes left under the data cap.
    remaining: Option<u64>,
}

#[derive(Serialize)]
pub struct UsageView {
    session: u64,
    day: u64,
    month: u64,
}

impl From<Usage> for UsageView {
    fn from(used: Usage) -> Self {
        Self {
            session: used.session,
            day: used.day,
            month: used.month,
        }
    }
}

#[tauri::command]
pub fn interfaces(backend: State<'_, Backend>) -> Vec<InterfaceView> {
    let status = backend.engine.interfaces().into_iter();
    status
        .map(|s| InterfaceView {
            kind: match s.interface.kind {
                InterfaceKind::Ethernet => "ethernet",
                InterfaceKind::Wifi => "wifi",
                InterfaceKind::Mobile => "mobile",
                InterfaceKind::Vpn => "vpn",
                InterfaceKind::Other => "other",
            },
            id: s.interface.id,
            name: s.interface.name,
            metered: s.interface.metered,
            used: s.used.into(),
            remaining: s.remaining,
        })
        .collect()
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    backend: State<'_, Backend>,
    settings: Settings,
) -> UiResult<()> {
    backend.change_settings(&app, settings).await
}

/// Lets the user choose a folder. `None` if they change their mind.
#[tauri::command]
pub async fn pick_folder(window: WebviewWindow, current: PathBuf) -> UiResult<Option<PathBuf>> {
    let (send, chosen) = tokio::sync::oneshot::channel();
    let mut dialog = window.dialog().file().set_parent(&window);
    if current.is_dir() {
        dialog = dialog.set_directory(current);
    }
    dialog.pick_folder(move |folder| {
        // Nobody is waiting any more if the window was closed.
        let _ = send.send(folder);
    });
    let Some(folder) = chosen.await.map_err(UiError::internal)? else {
        return Ok(None);
    };
    folder.into_path().map(Some).map_err(UiError::internal)
}

/// The web address in the clipboard, if that is what it contains. Nothing else that the
/// user copied ever reaches a page.
#[tauri::command]
pub async fn clipboard_url(app: AppHandle) -> Option<String> {
    web_address(&app.clipboard().read_text().ok()?)
}

fn web_address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.len() > 8192 || text.contains(char::is_whitespace) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then(|| text.to_owned())
}

#[tauri::command]
pub fn close_quick_add(app: AppHandle) -> UiResult<()> {
    match app.get_webview_window(windows::QUICK) {
        Some(window) => window.close().map_err(UiError::internal),
        None => Ok(()),
    }
}

/// Says where the page drew its maximize button, in CSS pixels, measured from the right
/// edge of the window.
#[tauri::command]
pub fn place_maximize_button(
    window: WebviewWindow,
    right: f64,
    top: f64,
    width: f64,
    height: f64,
) -> UiResult<()> {
    let scale = window.scale_factor().map_err(UiError::internal)?;
    let pixels = |value: f64| (value * scale).round() as i32;
    let place = ButtonPlace {
        right: pixels(right),
        top: pixels(top),
        width: pixels(width),
        height: pixels(height),
    };
    windows::place_maximize_button(&window, place).map_err(UiError::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_leave_the_clipboard() {
        for good in ["https://a.b/c?d=e", " http://a.b \n"] {
            assert_eq!(web_address(good).as_deref(), Some(good.trim()));
        }
        for bad in [
            "",
            "hunter2",
            "file:///C:/x",
            "https://a b",
            "see https://a.b",
            "https:",
        ] {
            assert_eq!(web_address(bad), None, "{bad}");
        }
    }
}

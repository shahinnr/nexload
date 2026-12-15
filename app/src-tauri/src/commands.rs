//! What web pages may call. Downloads are named by number, never by path, so that a page
//! cannot open or delete anything that is not a download.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nexload_engine::platform::InterfaceKind;
use nexload_engine::{
    APP_NAME, AddDownload, Checksum, Compression, DNS_PROVIDERS, Download, DownloadId, ErrorKind,
    QueueId, State as Phase, Usage, filename,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::after::{After, Extra};
use crate::backend::Backend;
use crate::error::{UiError, UiResult};
use crate::handoff::{Handoff, HandoffId, HandoffView};
use crate::hub::{self, DownloadView, Interface, LogEntry, Segment};
use crate::links;
use crate::manage::QueueView;
use crate::native::{self, ButtonPlace};
use crate::power::Countdown;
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
    /// Windows can have a translucent background.
    backdrops: bool,
    dns_providers: HashMap<&'static str, &'static str>,
    settings: Settings,
    downloads: Vec<DownloadView>,
    queues: Vec<QueueView>,
    countdown: Option<Countdown>,
    can_sleep: bool,
    can_hibernate: bool,
}

#[tauri::command]
pub async fn snapshot(window: WebviewWindow, backend: State<'_, Backend>) -> UiResult<Snapshot> {
    // The small window has no list.
    let downloads = if window.label() == windows::MAIN {
        backend.engine.list().await?
    } else {
        Vec::new()
    };
    let (can_sleep, can_hibernate) = native::can_suspend();
    let queues = backend.engine.queues().await?;
    Ok(Snapshot {
        queues: queues.into_iter().map(QueueView::from).collect(),
        countdown: backend.power.countdown(),
        can_sleep,
        can_hibernate,
        app_name: APP_NAME,
        version: env!("CARGO_PKG_VERSION"),
        system_language: Language::System.resolve(),
        backdrops: native::has_backdrops(),
        dns_providers: DNS_PROVIDERS.iter().copied().collect(),
        settings: backend.settings(),
        downloads: downloads.into_iter().map(|d| backend.hub.view(d)).collect(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    /// What to download. For links from a browser it may not be the one that was shown.
    url: String,
    name: String,
    total: Option<u64>,
    resumable: bool,
    content_type: Option<String>,
    /// The archive's files can be listed and downloaded one by one.
    archive: bool,
    /// No file to keep, but there may be videos in it.
    page: bool,
}

#[tauri::command]
pub async fn probe(
    backend: State<'_, Backend>,
    url: String,
    handoff: Option<HandoffId>,
) -> UiResult<FileView> {
    let (url, name, file) = match handoff {
        Some(id) => {
            let found = backend.handoffs.get(id)?.find(&backend.engine).await?;
            let file = found.file;
            let file = file.ok_or_else(|| UiError::internal("the server was not asked"))?;
            (found.url, found.name, file)
        }
        None => {
            let file = backend.engine.probe(&url, &[]).await?;
            (url, None, file)
        }
    };
    let name = name.unwrap_or(file.file_name);
    let zip = name.to_ascii_lowercase().ends_with(".zip");
    let content_type = file.content_type.as_deref().unwrap_or_default();
    let page = ["text/html", "application/xhtml", "mpegurl", "dash+xml"];
    let page = page
        .iter()
        .any(|t| content_type.to_ascii_lowercase().contains(t));
    Ok(FileView {
        page,
        archive: zip && file.resumable,
        url,
        name,
        total: file.total,
        resumable: file.resumable,
        content_type: file.content_type,
    })
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRequest {
    url: String,
    /// From a browser, whose address, cookies and so on count instead of `url`.
    handoff: Option<HandoffId>,
    #[serde(flatten)]
    place: Place,
    #[serde(default)]
    mirrors: Vec<String>,
    checksum: Option<String>,
    #[serde(default)]
    sequential: bool,
    queue: Option<QueueId>,
    /// Replace an existing file, and whatever else in the list leads to it.
    #[serde(default)]
    overwrite: bool,
    /// `None` follows the settings.
    after: Option<After>,
    start: bool,
}

/// Where a file should go.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// `None` is the folder of the category.
    pub directory: Option<PathBuf>,
    /// `None` is the category that fits the file.
    pub category: Option<String>,
    pub file_name: Option<String>,
}

impl Place {
    /// The folder, and whether the engine may still choose another one by file type.
    pub fn folder(&self, settings: &Settings) -> UiResult<(PathBuf, bool)> {
        if let Some(directory) = &self.directory {
            return match directory.is_absolute() {
                true => Ok((directory.clone(), false)),
                false => Err(UiError::input("the folder needs a full path")),
            };
        }
        match &self.category {
            Some(id) => {
                let category = settings
                    .category(id)
                    .ok_or_else(|| UiError::input("there is no such category"))?;
                Ok((settings.folder_of(category), false))
            }
            None => {
                let other = settings.category(crate::settings::OTHER);
                let folder = other.filter(|_| settings.sort_by_type);
                Ok((
                    folder.map_or_else(
                        || settings.download_folder.clone(),
                        |other| settings.folder_of(other),
                    ),
                    settings.sort_by_type,
                ))
            }
        }
    }

    /// The path that a file of this name will probably get.
    pub fn file(&self, settings: &Settings, suggested: &str) -> UiResult<PathBuf> {
        let name = self.file_name.as_deref().filter(|n| !n.trim().is_empty());
        let name = filename::sanitize(name.unwrap_or(suggested));
        let (mut folder, sort) = self.folder(settings)?;
        if sort && let Some(category) = settings.category_of(&name) {
            folder = settings.folder_of(category);
        }
        Ok(folder.join(name))
    }
}

impl AddRequest {
    /// Follows the settings in everything and starts.
    pub fn at_once() -> Self {
        Self {
            start: true,
            ..Self::default()
        }
    }

    fn into_engine(self, settings: &Settings, page: Option<&str>) -> UiResult<AddDownload> {
        let (directory, sort) = self.place.folder(settings)?;
        let extra = Extra {
            category: self.place.category,
            after: self.after,
            page: page.map(str::to_owned),
            ..Extra::default()
        };
        Ok(AddDownload {
            checksum: parse_checksum(self.checksum)?,
            url: self.url,
            directory,
            sort,
            file_name: self.place.file_name.filter(|n| !n.trim().is_empty()),
            connections: settings.connections,
            mirrors: self.mirrors,
            sequential: self.sequential,
            queue: self.queue,
            overwrite: self.overwrite,
            extra: extra.to_json(),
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
    let handoff = request.handoff.map(|id| backend.handoffs.get(id));
    add(&backend, request, handoff.transpose()?.as_deref()).await
}

pub async fn add(
    backend: &Backend,
    mut request: AddRequest,
    handoff: Option<&Handoff>,
) -> UiResult<DownloadId> {
    let start = request.start;
    let settings = backend.settings();
    let mut headers = Vec::new();
    if let Some(handoff) = handoff {
        let source = handoff.source();
        request.url = source.url;
        headers = source.headers;
        let name = &mut request.place.file_name;
        if name.as_ref().is_none_or(|n| n.trim().is_empty()) {
            *name = source.name;
        }
    }
    let replaced = if request.overwrite {
        let suggested = request.place.file_name.clone().unwrap_or_default();
        let file = request.place.file(&settings, &suggested)?;
        same_as(backend, &request.url, &file).await?
    } else {
        Vec::new()
    };
    let request = AddDownload {
        headers,
        ..request.into_engine(&settings, handoff.and_then(Handoff::page))?
    };
    let id = backend.engine.add(request).await?;
    for old in replaced {
        // A completed file stays until the new one takes its place.
        backend.engine.cancel(old.id).await?;
    }
    if start {
        backend.engine.start(id).await?;
    }
    Ok(id)
}

/// Downloads in the list that get in the way of a new one. Those whose file is gone do not.
async fn same_as(backend: &Backend, url: &str, file: &Path) -> UiResult<Vec<Download>> {
    let mut same = backend.engine.find_same(url, Some(file)).await?;
    same.retain(is_present);
    Ok(same)
}

/// Whether a download is unfinished or its file is still there.
pub fn is_present(download: &Download) -> bool {
    download.state != Phase::Completed || download.path().is_some_and(|p| p.is_file())
}

/// Something that is there already.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Duplicate {
    /// `None` if the file is not from a download in the list.
    id: Option<DownloadId>,
    state: Option<Phase>,
    name: String,
    directory: String,
}

/// Looks for the same address in the list and the same file on the disk.
#[tauri::command]
pub async fn find_duplicate(
    backend: State<'_, Backend>,
    url: String,
    place: Place,
    suggested: String,
) -> UiResult<Option<Duplicate>> {
    let file = place.file(&backend.settings(), &suggested)?;
    if let Some(download) = same_as(&backend, &url, &file).await?.into_iter().next() {
        return Ok(Some(Duplicate {
            id: Some(download.id),
            state: Some(download.state),
            name: download.file_name.unwrap_or(suggested),
            directory: download.directory.display().to_string(),
        }));
    }
    let (name, folder) = (file.file_name(), file.parent());
    Ok(file.is_file().then(|| Duplicate {
        id: None,
        state: None,
        name: name.unwrap_or_default().to_string_lossy().into_owned(),
        directory: folder.unwrap_or(&file).display().to_string(),
    }))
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
    let view = |e: nexload_engine::ZipEntry| ZipEntryView {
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
    let request = request.into_engine(&backend.settings(), None)?;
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

/// Starts downloads whatever their queues say.
#[tauri::command]
pub async fn start_now(backend: State<'_, Backend>, ids: Vec<DownloadId>) -> UiResult<()> {
    for id in ids {
        backend.engine.start_now(id).await?;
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
    Ok(backend.engine.pause_all().await?)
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
    links::single(&app.clipboard().read_text().ok()?).map(str::to_owned)
}

/// The link from a browser that the user should decide about now.
#[tauri::command]
pub fn next_handoff(backend: State<'_, Backend>) -> Option<HandoffView> {
    backend.handoffs.show_first()
}

/// Closes the small window, unless there are more links from browsers.
#[tauri::command]
pub fn close_quick_add(
    app: AppHandle,
    backend: State<'_, Backend>,
    handoff: Option<HandoffId>,
) -> UiResult<()> {
    if handoff.is_some_and(|id| backend.handoffs.finish(id)) {
        windows::show_quick_add(&app);
        return Ok(());
    }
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
    fn files_find_their_place() {
        let settings = Settings {
            download_folder: "C:\\dl".into(),
            ..Settings::default()
        };
        let place = |directory: Option<&str>, category: Option<&str>| Place {
            directory: directory.map(Into::into),
            category: category.map(Into::into),
            file_name: None,
        };
        let file = |place: &Place, name: &str| {
            let file = place.file(&settings, name).map_err(|e| e.kind)?;
            Ok::<_, &str>(file.to_str().unwrap().to_owned())
        };
        let automatic = place(None, None);
        assert_eq!(file(&automatic, "a.mp3").unwrap(), "C:\\dl\\Music\\a.mp3");
        assert_eq!(file(&automatic, "a.xyz").unwrap(), "C:\\dl\\a.xyz");
        let video = place(None, Some("video"));
        assert_eq!(file(&video, "a.mp3").unwrap(), "C:\\dl\\Video\\a.mp3");
        let own = place(Some("D:\\x"), Some("video"));
        assert_eq!(file(&own, "../a.mp3").unwrap(), "D:\\x\\.._a.mp3");
        for wrong in [place(Some("x"), None), place(None, Some("nonsense"))] {
            assert_eq!(file(&wrong, "a"), Err("invalid_input"));
        }
        let mut unsorted = settings.clone();
        unsorted.sort_by_type = false;
        let (folder, sort) = automatic.folder(&unsorted).unwrap();
        assert!(folder == Path::new("C:\\dl") && !sort);
    }
}

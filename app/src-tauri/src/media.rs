//! Videos from web pages: the window in which the user picks a quality, and the helper
//! programs that this needs.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nexload_engine::{AddDownload, DownloadId, ErrorKind};
use nexload_ipc::{Address, MediaPage};
use nexload_media::{
    Component, ComponentState, Components, Found, InstallProgress, Kind, Media, Page, Subtitle,
    Unpack, inspect,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::after::Extra;
use crate::backend::Backend;
use crate::commands::Place;
use crate::error::{UiError, UiResult};
use crate::{archive, links, windows};

pub type RequestId = u64;

/// yt-dlp has to follow the sites, which change all the time.
const CHECK: Duration = Duration::from_secs(24 * 60 * 60);
/// After a failure, look for a newer version unless somebody did so recently.
const CHECK_AFTER_FAILURE: Duration = Duration::from_secs(60 * 60);

/// What the user wants to pick from at the moment. A new wish replaces the old one.
#[derive(Debug, Default)]
pub struct Wishes {
    last: AtomicU64,
    current: Mutex<Option<Wish>>,
}

#[derive(Debug, Clone)]
struct Wish {
    id: RequestId,
    page: Arc<Page>,
    /// What [`inspect`] found.
    media: Option<Arc<Media>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Wishes {
    fn set(&self, page: Page) {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        *lock(&self.current) = Some(Wish {
            id,
            page: Arc::new(page),
            media: None,
        });
    }

    fn get(&self, id: RequestId) -> UiResult<Wish> {
        let current = lock(&self.current).clone();
        let wish = current.filter(|wish| wish.id == id);
        wish.ok_or_else(|| UiError::internal("the window shows something else by now"))
    }

    fn found(&self, id: RequestId, media: Arc<Media>) {
        if let Some(wish) = lock(&self.current).as_mut().filter(|wish| wish.id == id) {
            wish.media = Some(media);
        }
    }

    /// Cookies are not kept longer than the window is open.
    pub fn clear(&self) {
        *lock(&self.current) = None;
    }
}

/// The helper programs, unpacked the same way as the user's archives.
pub fn components(data_dir: &std::path::Path) -> Arc<Components> {
    let unpack: Unpack = Arc::new(|path: PathBuf| {
        Box::pin(async move {
            archive::unpack(&path).await.map_err(|problem| {
                let kind = match problem.kind.as_str() {
                    "disk" => ErrorKind::Disk,
                    "disk_full" => ErrorKind::DiskFull,
                    _ => ErrorKind::InvalidArchive,
                };
                nexload_engine::Error::new(kind, problem.message)
            })
        })
    });
    Arc::new(Components::new(data_dir.join("components"), unpack))
}

/// Looks for new versions once a day, as long as there is something to update.
pub async fn keep_current(app: AppHandle) {
    let mut ticks = tokio::time::interval(Duration::from_secs(60 * 60));
    // The first one comes at once, when the program has more important things to do.
    ticks.tick().await;
    loop {
        ticks.tick().await;
        check_if_older(&app, CHECK).await;
    }
}

async fn check_if_older(app: &AppHandle, age: Duration) {
    let backend = app.state::<Backend>();
    let components = &backend.components;
    let installed = components.states().iter().any(|c| c.version.is_some());
    if !installed || components.checked() < age {
        return;
    }
    match components.check(&backend.engine).await {
        Ok(()) => send_states(app),
        Err(error) => tracing::warn!(%error, "cannot look for new versions of the components"),
    }
}

fn send_states(app: &AppHandle) {
    let states = app.state::<Backend>().components.states();
    if let Err(error) = app.emit("components", states) {
        tracing::warn!(%error, "cannot tell the windows about the components");
    }
}

/// Turns what a browser has seen into something to look at.
fn page_from(seen: MediaPage) -> Page {
    let headers = |address: &Address, referrer: &Option<String>, origin: &Option<String>| {
        [
            ("Cookie", &address.cookies),
            ("Authorization", &address.authorization),
            ("Referer", referrer),
            ("Origin", origin),
            ("User-Agent", &seen.user_agent),
            ("Accept-Language", &seen.languages),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), value.clone()?)))
        .collect::<Vec<_>>()
    };
    Page {
        headers: seen
            .page
            .as_ref()
            .map(|page| headers(page, &None, &None))
            .unwrap_or_default(),
        found: seen
            .found
            .iter()
            .map(|file| Found {
                url: file.address.url.clone(),
                headers: headers(&file.address, &file.referrer, &file.origin),
                height: file.height,
            })
            .collect(),
        url: seen.page.map(|page| page.url),
        title: seen.title,
        seconds: seen.seconds,
    }
}

/// Asks the user what to download from a page in the browser.
pub fn offer(app: &AppHandle, seen: MediaPage) {
    app.state::<Backend>().wishes.set(page_from(seen));
    windows::show_media(app);
}

/// What the window needs to begin.
#[derive(Debug, Clone, Serialize)]
pub struct WishView {
    id: RequestId,
    title: Option<String>,
    /// The page, or a file if there is none.
    url: String,
}

#[tauri::command]
pub fn next_media(backend: State<'_, Backend>) -> Option<WishView> {
    let wish = lock(&backend.wishes.current).clone()?;
    let first = || Some(wish.page.found.first()?.url.clone());
    Some(WishView {
        id: wish.id,
        title: wish.page.title.clone(),
        url: wish.page.url.clone().or_else(first)?,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaView {
    title: String,
    seconds: Option<f64>,
    choices: Vec<ChoiceView>,
    subtitles: Vec<SubtitleView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChoiceView {
    kind: Kind,
    height: Option<u32>,
    fps: Option<u32>,
    bitrate: Option<u64>,
    codec: Option<String>,
    extension: String,
    size: Option<u64>,
    estimated: bool,
    subtitles: bool,
    /// Ordinary files have names of their own.
    name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubtitleView {
    language: String,
    name: Option<String>,
    automatic: bool,
}

impl From<&Media> for MediaView {
    fn from(media: &Media) -> Self {
        Self {
            title: media.title.clone(),
            seconds: media.seconds,
            choices: media
                .choices
                .iter()
                .map(|c| ChoiceView {
                    kind: c.kind,
                    height: c.height,
                    fps: c.fps,
                    bitrate: c.bitrate,
                    codec: c.codec.clone(),
                    extension: c.extension.clone(),
                    size: c.size,
                    estimated: c.estimated,
                    subtitles: c.subtitles,
                    name: c.name.clone(),
                })
                .collect(),
            subtitles: media
                .subtitles
                .iter()
                .map(|s: &Subtitle| SubtitleView {
                    language: s.language.clone(),
                    name: s.name.clone(),
                    automatic: s.automatic,
                })
                .collect(),
        }
    }
}

/// Finds out which qualities there are.
#[tauri::command]
pub async fn inspect_media(
    app: AppHandle,
    backend: State<'_, Backend>,
    id: RequestId,
) -> UiResult<MediaView> {
    let wish = backend.wishes.get(id)?;
    match inspect(&backend.engine, &backend.components, &wish.page).await {
        Ok(media) => {
            let media = Arc::new(media);
            backend.wishes.found(id, media.clone());
            Ok(media.as_ref().into())
        }
        Err(error) => {
            tracing::info!(%error, "no video to choose");
            if matches!(
                error.kind,
                ErrorKind::ComponentFailed | ErrorKind::MediaUnsupported
            ) {
                // Perhaps the site has changed, and there is a new version that knows it.
                check_if_older(&app, CHECK_AFTER_FAILURE).await;
            }
            Err(error.into())
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaRequest {
    /// The window's wish, and positions in the lists that it got.
    id: RequestId,
    choice: usize,
    #[serde(default)]
    subtitles: Vec<usize>,
    /// Without an ending.
    title: Option<String>,
    directory: Option<PathBuf>,
    start: bool,
}

#[tauri::command]
pub async fn download_media(
    backend: State<'_, Backend>,
    request: MediaRequest,
) -> UiResult<DownloadId> {
    let wish = backend.wishes.get(request.id)?;
    let media = wish
        .media
        .ok_or_else(|| UiError::internal("nobody knows the qualities yet"))?;
    let mut media = Media::clone(&media);
    if let Some(title) = request.title.filter(|t| !t.trim().is_empty()) {
        media.title = title;
    }
    let order = media.order(request.choice, &request.subtitles)?;
    let settings = backend.settings();
    let place = Place {
        directory: request.directory,
        file_name: order.file_name.clone(),
        ..Place::default()
    };
    let file = place.file(&settings, "video")?;
    let directory = file
        .parent()
        .ok_or_else(|| UiError::input("the folder needs a full path"))?;
    let extra = Extra {
        page: wish.page.url.clone(),
        ..Extra::default()
    };
    let id = backend
        .engine
        .add(AddDownload {
            url: order.url,
            directory: directory.to_owned(),
            file_name: order.file_name,
            headers: order.headers,
            plan: order.plan,
            connections: settings.connections,
            extra: extra.to_json(),
            ..AddDownload::default()
        })
        .await?;
    if request.start {
        backend.engine.start(id).await?;
    }
    Ok(id)
}

/// Opens the window for a page whose address the user has typed or copied.
#[tauri::command]
pub fn look_for_media(app: AppHandle, backend: State<'_, Backend>, url: String) -> UiResult<()> {
    let url = links::single(&url)
        .ok_or_else(|| UiError::new("invalid_url", "not a web address"))?
        .to_owned();
    let found = Found {
        url: url.clone(),
        ..Found::default()
    };
    backend.wishes.set(Page {
        url: Some(url),
        found: vec![found],
        ..Page::default()
    });
    windows::show_media(&app);
    Ok(())
}

#[tauri::command]
pub fn close_media(app: AppHandle) -> UiResult<()> {
    match app.get_webview_window(windows::MEDIA) {
        Some(window) => window.close().map_err(UiError::internal),
        None => Ok(()),
    }
}

/// Opens the page that a download came from.
#[tauri::command]
pub async fn open_page(
    app: AppHandle,
    backend: State<'_, Backend>,
    id: DownloadId,
) -> UiResult<()> {
    let download = backend.engine.get(id).await?;
    let page = Extra::of(&download).page.unwrap_or(download.url);
    let page = links::single(&page).ok_or_else(|| UiError::internal("the download has no page"))?;
    app.opener()
        .open_url(page, None::<&str>)
        .map_err(UiError::internal)
}

#[tauri::command]
pub fn components_state(backend: State<'_, Backend>) -> Vec<ComponentState> {
    backend.components.states()
}

/// Looks for new versions now.
#[tauri::command]
pub async fn check_components(app: AppHandle, backend: State<'_, Backend>) -> UiResult<()> {
    backend.components.check(&backend.engine).await?;
    send_states(&app);
    Ok(())
}

/// Installs what is missing, or updates the named component.
#[tauri::command]
pub async fn install_components(
    app: AppHandle,
    backend: State<'_, Backend>,
    update: Option<Component>,
) -> UiResult<()> {
    let wanted = match update {
        Some(component) => vec![component],
        None => backend.components.missing(),
    };
    let mut last: Option<std::time::Instant> = None;
    let report = |progress: InstallProgress| {
        let is_complete = progress.total == Some(progress.downloaded);
        // A few times per second is enough.
        if !is_complete && last.is_some_and(|l| l.elapsed() < Duration::from_millis(150)) {
            return;
        }
        last = Some(std::time::Instant::now());
        if let Err(error) = app.emit("installing", progress) {
            tracing::warn!(%error, "cannot show the progress of the installation");
        }
    };
    let result = backend
        .components
        .install(&backend.engine, &wanted, report)
        .await;
    // Some may have worked.
    send_states(&app);
    Ok(result?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexload_ipc::MediaFile;

    #[test]
    fn every_address_keeps_its_own_headers() {
        let address = |url: &str, cookies: Option<&str>| Address {
            url: url.into(),
            cookies: cookies.map(Into::into),
            authorization: None,
        };
        let page = page_from(MediaPage {
            page: Some(address("https://a/", Some("a=1"))),
            title: Some("A".into()),
            user_agent: Some("x".into()),
            languages: None,
            seconds: Some(5.0),
            found: vec![MediaFile {
                address: address("https://cdn/v.m3u8", None),
                referrer: Some("https://a/".into()),
                origin: Some("https://a".into()),
                height: Some(720),
            }],
        });
        let names = |headers: &[(String, String)]| -> Vec<String> {
            headers.iter().map(|(name, _)| name.clone()).collect()
        };
        assert_eq!(names(&page.headers), ["Cookie", "User-Agent"]);
        assert_eq!(
            names(&page.found[0].headers),
            ["Referer", "Origin", "User-Agent"]
        );
    }

    #[test]
    fn only_the_newest_wish_counts() {
        let wishes = Wishes::default();
        wishes.set(Page::default());
        wishes.set(Page::default());
        assert!(wishes.get(1).is_err() && wishes.get(2).is_ok());
        wishes.clear();
        assert!(wishes.get(2).is_err());
    }
}

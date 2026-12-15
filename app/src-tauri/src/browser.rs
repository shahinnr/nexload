//! What the browser extension asks for. Its messages come through a named pipe from the
//! native host, see `nexload_ipc`.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nexload_engine::{AddDownload, Download, DownloadId, ErrorKind, QueueId, State as Phase};
use nexload_ipc::pipe::{self, OnlyThisUser};
use nexload_ipc::{
    Answer, Ask, Browser, Failure, FileHint, LARGEST, Link, QueueName, Reply, Request, Rules,
    Status, VERSION, frame,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use url::Url;

use crate::after::Extra;
use crate::backend::Backend;
use crate::commands::{self, AddRequest, is_present};
use crate::error::{UiError, UiResult};
use crate::handoff::{self, Handoff, is_same_name};
use crate::settings::{BrowserSettings, CaughtFiles, Settings};
use crate::{media, notify, register, windows};

/// Name under which the last contact with each browser is saved.
const CONTACTS: &str = "browsers";
/// After this time the user has probably given up on renewing a link.
const PATIENCE: Duration = Duration::from_secs(30 * 60);

/// How long the browser waits to learn whether we can get a file. Meanwhile it goes on
/// downloading, but shows nothing.
const FINDING: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Browsers {
    contacts: Mutex<HashMap<Browser, Contact>>,
    /// The download that the user is fetching a new link for.
    awaited: Mutex<Option<(DownloadId, Instant)>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Contact {
    /// Version of the extension.
    extension: String,
    /// Seconds since the Unix epoch.
    at: u64,
}

/// Listens for native hosts until the program ends.
pub async fn serve(app: AppHandle) {
    load_contacts(&app.state::<Backend>()).await;
    loop {
        if let Err(error) = accept(&app).await {
            // Maybe another program has taken the name. Nothing else depends on this.
            tracing::error!(%error, "browsers cannot reach this program");
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

async fn accept(app: &AppHandle) -> io::Result<()> {
    let name = pipe::name()?;
    let access = OnlyThisUser::new()?;
    let create = |first: bool| {
        let mut options = ServerOptions::new();
        options.first_pipe_instance(first);
        options.reject_remote_clients(true);
        access.with(|attributes| create_pipe(&options, &name, attributes))
    };
    let mut server = create(true)?;
    loop {
        server.connect().await?;
        let connected = std::mem::replace(&mut server, create(false)?);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = talk(&app, connected).await {
                tracing::warn!(%error, "lost a browser");
            }
        });
    }
}

#[allow(unsafe_code)]
fn create_pipe(
    options: &ServerOptions,
    name: &str,
    attributes: *mut std::ffi::c_void,
) -> io::Result<NamedPipeServer> {
    // SAFETY: `OnlyThisUser::with` gives us valid attributes for as long as this call.
    unsafe { options.create_with_security_attributes_raw(name, attributes) }
}

async fn talk(app: &AppHandle, mut pipe: NamedPipeServer) -> io::Result<()> {
    loop {
        let mut length = [0; 4];
        match pipe.read_exact(&mut length).await {
            Ok(_) => {}
            // The browser no longer needs its host.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
                ) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        let mut message = vec![0; frame::check(length, LARGEST)?];
        pipe.read_exact(&mut message).await?;
        let reply = match Request::parse(&message) {
            Ok(request) => reply(app, request).await,
            Err(reply) => *reply,
        };
        let reply = serde_json::to_vec(&reply).map_err(io::Error::other)?;
        pipe.write_all(&frame::pack(&reply)).await?;
        pipe.flush().await?;
    }
}

async fn reply(app: &AppHandle, request: Request) -> Reply {
    let backend = app.state::<Backend>();
    let answer = match answer(app, &backend, request).await {
        Ok(answer) => answer,
        Err(error) => {
            tracing::error!(%error, "a request from a browser failed");
            Answer::Failed {
                reason: Failure::Internal,
                message: error.to_string(),
            }
        }
    };
    Reply {
        version: VERSION,
        // After the request, which may have changed something.
        status: status(&backend).await,
        answer,
    }
}

async fn answer(app: &AppHandle, backend: &Backend, request: Request) -> UiResult<Answer> {
    match request.ask {
        Ask::Hello { extension } => remember(app, backend, request.browser, extension).await?,
        Ask::Expecting { file } => {
            let expected = expecting(backend, &file).await?.is_some();
            return Ok(Answer::Expected { expected });
        }
        Ask::Download { link } => {
            let app = app.clone();
            // The browser need not wait for the server's answer.
            tauri::async_runtime::spawn(async move {
                let handoff = app.state::<Backend>().handoffs.create(link);
                take(&app, handoff).await;
            });
        }
        Ask::TakeOver { link } => {
            // Some links work only once, and a server may trust nothing but the browser. So
            // first see whether we get the file, while the browser still has it.
            let handoff = backend.handoffs.create(link);
            let found = tokio::time::timeout(FINDING, handoff.find(&backend.engine)).await;
            match found {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => {
                    tracing::info!(%error, "a download stays in the browser");
                    return Ok(Answer::Declined);
                }
                Err(_) => {
                    tracing::info!("a download stays in the browser: no answer in time");
                    return Ok(Answer::Declined);
                }
            }
            let app = app.clone();
            tauri::async_runtime::spawn(async move { take(&app, handoff).await });
        }
        Ask::Batch { links, queue } => return add_all(backend, links, queue).await,
        Ask::ExcludeSite { site, excluded } => {
            let mut settings = backend.settings();
            let list = &mut settings.browser.excluded;
            list.retain(|s| !covers(s, &site));
            if excluded {
                list.push(site.to_lowercase());
            }
            backend.change_settings(app, settings).await?;
        }
        Ask::Media { media } => media::offer(app, media),
        Ask::Open => windows::show_main(app),
    }
    Ok(Answer::Done)
}

/// Whether a site in the list stands for this host.
fn covers(site: &str, host: &str) -> bool {
    let host = host.to_lowercase();
    let rest = host.strip_suffix(&site.to_lowercase());
    rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

async fn status(backend: &Backend) -> Option<Status> {
    let settings = backend.settings();
    let queues = match backend.engine.queues().await {
        Ok(queues) => queues,
        Err(error) => {
            tracing::error!(%error, "cannot read the queues");
            return None;
        }
    };
    let queue = |q: nexload_engine::Queue| QueueName {
        id: q.id,
        name: q.settings.name,
    };
    Some(Status {
        app: env!("CARGO_PKG_VERSION").into(),
        language: settings.language.code().into(),
        rules: rules(&settings),
        queues: queues.into_iter().map(queue).collect(),
    })
}

fn rules(settings: &Settings) -> Rules {
    let BrowserSettings {
        capture,
        files,
        ref types,
        min_size,
        ref excluded,
        bypass_key,
        video_button,
        ..
    } = settings.browser;
    let categories = settings.categories.iter();
    Rules {
        enabled: capture,
        types: match files {
            CaughtFiles::All => None,
            CaughtFiles::Categories => {
                let all = categories
                    .clone()
                    .flat_map(|c| c.extensions.iter().cloned());
                Some(all.collect())
            }
            CaughtFiles::Types => Some(types.clone()),
        },
        min_size,
        excluded: excluded.clone(),
        bypass_key,
        video_button,
        categories: categories
            .map(|c| nexload_ipc::Category {
                id: c.id.clone(),
                name: c.name.clone(),
                types: c.extensions.clone(),
            })
            .collect(),
    }
}

/// The download that this file from the browser belongs to: the one that the user is
/// renewing the link of, or one that stopped because its link expired.
async fn expecting(backend: &Backend, file: &FileHint) -> UiResult<Option<Download>> {
    let awaited = *lock(&backend.browsers.awaited);
    if let Some((id, since)) = awaited.filter(|(_, since)| since.elapsed() < PATIENCE) {
        match backend.engine.get(id).await {
            Ok(download) if could_be(&download, file) => {
                tracing::info!(id, ?since, "the new link is here");
                return Ok(Some(download));
            }
            Ok(_) => {}
            Err(error) if error.kind == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut all = backend.engine.list().await?.into_iter();
    Ok(all.find(|download| has_expired(download) && is_surely(download, file)))
}

fn has_expired(download: &Download) -> bool {
    let error = download.error.as_ref();
    download.state == Phase::Failed && error.is_some_and(|e| e.kind == ErrorKind::LinkExpired)
}

/// For a download that the user has chosen: nothing may speak against it.
fn could_be(download: &Download, file: &FileHint) -> bool {
    if download.state == Phase::Completed {
        return false;
    }
    if download.file_size() != download.total {
        // A file from an archive needs a new link for the archive.
        let name = file.name.as_ref().map(|n| n.to_ascii_lowercase());
        return name.is_none_or(|name| name.ends_with(".zip"));
    }
    match (download.total, file.size, &download.file_name, &file.name) {
        (Some(a), Some(b), ..) => a == b,
        (_, _, Some(a), Some(b)) => is_same_name(a, b),
        _ => true,
    }
}

/// Without the user's word, both name and size have to be the same.
fn is_surely(download: &Download, file: &FileHint) -> bool {
    let names = download.file_name.as_ref().zip(file.name.as_ref());
    download.total.is_some()
        && download.total == file.size
        && download.file_size() == download.total
        && names.is_some_and(|(a, b)| is_same_name(a, b))
}

/// Takes over a download from the browser.
async fn take(app: &AppHandle, handoff: Arc<Handoff>) {
    let backend = app.state::<Backend>();
    match renew(app, &backend, &handoff).await {
        Ok(true) => return,
        Ok(false) => {}
        // It may be another file after all, so treat it as a new one.
        Err(error) => tracing::warn!(%error, "cannot use the new link"),
    }
    if !backend.settings().browser.ask {
        match add_silently(&backend, &handoff).await {
            Ok(true) => return,
            Ok(false) => {}
            // The window shows what is wrong.
            Err(error) => tracing::info!(%error, "a download from the browser needs attention"),
        }
    }
    backend.handoffs.push(handoff);
    windows::show_quick_add(app);
}

/// Continues a download whose link had expired. Returns false if there is none.
async fn renew(app: &AppHandle, backend: &Backend, handoff: &Handoff) -> UiResult<bool> {
    let Some(download) = expecting(backend, &handoff.link().file).await? else {
        return Ok(false);
    };
    let found = handoff.find(&backend.engine).await?;
    let id = download.id;
    let refreshed = backend.engine.refresh_link(id, &found.url, found.headers);
    refreshed.await?;
    backend.stop_awaiting(Some(id));
    backend.hub.touch(id);
    notify::resumed(app, &download.file_name.unwrap_or_default());
    Ok(true)
}

/// Adds a download without asking, unless there is a question.
async fn add_silently(backend: &Backend, handoff: &Arc<Handoff>) -> UiResult<bool> {
    let found = handoff.find(&backend.engine).await?;
    let mut same = backend.engine.find_same(&found.url, None).await?;
    same.retain(is_present);
    if !same.is_empty() {
        return Ok(false);
    }
    commands::add(backend, AddRequest::at_once(), Some(handoff)).await?;
    Ok(true)
}

async fn add_all(backend: &Backend, links: Vec<Link>, queue: Option<QueueId>) -> UiResult<Answer> {
    let settings = backend.settings();
    let (directory, sort) = commands::Place::default().folder(&settings)?;
    let (mut added, mut skipped) = (0, 0);
    for link in links {
        let address = &link.addresses[0];
        let mut same = backend.engine.find_same(&address.url, None).await?;
        same.retain(is_present);
        if !same.is_empty() {
            skipped += 1;
            continue;
        }
        let extra = Extra {
            page: link.page.clone(),
            ..Extra::default()
        };
        let request = AddDownload {
            url: address.url.clone(),
            headers: handoff::headers(&link, address),
            directory: directory.clone(),
            sort,
            connections: settings.connections,
            queue,
            extra: extra.to_json(),
            ..AddDownload::default()
        };
        let id = backend.engine.add(request).await?;
        backend.engine.start(id).await?;
        added += 1;
    }
    Ok(Answer::Added { added, skipped })
}

async fn load_contacts(backend: &Backend) {
    match backend.engine.setting(CONTACTS).await {
        Ok(saved) => {
            let saved = saved.and_then(|json| serde_json::from_str(&json).ok());
            *lock(&backend.browsers.contacts) = saved.unwrap_or_default();
        }
        Err(error) => tracing::error!(%error, "cannot read which browsers are connected"),
    }
}

async fn remember(
    app: &AppHandle,
    backend: &Backend,
    browser: Browser,
    extension: String,
) -> UiResult<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let at = now.map_or(0, |d| d.as_secs());
    let json = {
        let mut contacts = lock(&backend.browsers.contacts);
        contacts.insert(browser, Contact { extension, at });
        serde_json::to_string(&*contacts).map_err(UiError::internal)?
    };
    backend.engine.save_setting(CONTACTS, json).await?;
    app.emit("browsers", views(backend))
        .map_err(UiError::internal)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Backend {
    /// Ends the wait for a new link, for one download or for any.
    fn stop_awaiting(&self, id: Option<DownloadId>) {
        let mut awaited = lock(&self.browsers.awaited);
        if id.is_none() || awaited.is_some_and(|(awaited, _)| Some(awaited) == id) {
            *awaited = None;
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BrowserView {
    id: Browser,
    /// Whether its store has the extension.
    store: bool,
    /// Missing if the extension has never called.
    #[serde(flatten)]
    contact: Option<Contact>,
}

fn views(backend: &Backend) -> Vec<BrowserView> {
    let contacts = lock(&backend.browsers.contacts);
    register::browsers()
        .filter(|(id, installed)| *installed || contacts.contains_key(id))
        .map(|(id, _)| BrowserView {
            contact: contacts.get(&id).cloned(),
            store: register::store_page(id).is_some(),
            id,
        })
        .collect()
}

/// The browsers on this computer, and whether their extension has called.
#[tauri::command]
pub fn browsers(backend: State<'_, Backend>) -> Vec<BrowserView> {
    views(&backend)
}

/// Opens the extension's page in the browser's store.
#[tauri::command]
pub fn open_store(browser: Browser) -> UiResult<()> {
    register::open_store(browser).map_err(UiError::internal)
}

/// Shows the folder that the user can load into the browser without a store.
#[tauri::command]
pub fn open_extension(app: AppHandle, browser: Browser) -> UiResult<()> {
    let folder = register::extension_folder(browser).map_err(UiError::internal)?;
    app.opener()
        .reveal_item_in_dir(folder)
        .map_err(UiError::internal)
}

/// Opens the page that a download came from. The next fitting download in the browser gives
/// it a new link.
#[tauri::command]
pub async fn await_link(
    app: AppHandle,
    backend: State<'_, Backend>,
    id: DownloadId,
) -> UiResult<()> {
    let download = backend.engine.get(id).await?;
    let page = Extra::of(&download).page;
    // Without a page, its site is the best place to begin.
    let site = || Some(Url::parse(&download.url).ok()?.join("/").ok()?.to_string());
    let page = page
        .or_else(site)
        .ok_or_else(|| UiError::internal("the download has no page"))?;
    *lock(&backend.browsers.awaited) = Some((id, Instant::now()));
    app.opener()
        .open_url(page, None::<&str>)
        .map_err(UiError::internal)
}

#[tauri::command]
pub fn stop_awaiting_link(backend: State<'_, Backend>) {
    backend.stop_awaiting(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_include_their_subdomains() {
        assert!(covers("example.com", "example.com"));
        assert!(covers("Example.com", "www.EXAMPLE.com"));
        assert!(!covers("example.com", "badexample.com"));
        assert!(!covers("www.example.com", "example.com"));
    }

    #[test]
    fn rules_follow_the_settings() {
        let mut settings = Settings::default();
        let types = rules(&settings).types.unwrap();
        assert!(types.contains(&"zip".to_owned()) && types.contains(&"mkv".to_owned()));
        settings.browser.files = CaughtFiles::All;
        assert_eq!(rules(&settings).types, None);
        settings.browser.files = CaughtFiles::Types;
        settings.browser.types = vec!["iso".into()];
        settings.browser.capture = false;
        let rules = rules(&settings);
        assert_eq!(rules.types.unwrap(), ["iso"]);
        assert!(!rules.enabled);
    }
}

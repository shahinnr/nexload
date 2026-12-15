//! What the windows, the tray and notifications can do.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::GlobalShortcutExt;
use tauri_plugin_opener::OpenerExt;
use vela_engine::{DownloadId, Engine, State};
use vela_media::Components;

use crate::browser::Browsers;
use crate::error::{UiError, UiResult};
use crate::handoff::Handoffs;
use crate::hub::Hub;
use crate::media::Wishes;
use crate::power::Power;
use crate::settings::Settings;
use crate::{after, clipboard, native, tray, windows};

/// Name under which the active downloads are saved.
const ACTIVE: &str = "active";

pub struct Backend {
    pub engine: Engine,
    pub hub: Hub,
    pub data_dir: PathBuf,
    settings: RwLock<Settings>,
    /// Changing settings is done by one at a time.
    changing: tokio::sync::Mutex<()>,
    closing: AtomicBool,
    pub power: Power,
    pub browsers: Browsers,
    pub handoffs: Handoffs,
    pub components: Arc<Components>,
    pub wishes: Wishes,
    /// Present while copied links are watched for.
    clipboard: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl Backend {
    pub fn new(
        engine: Engine,
        hub: Hub,
        components: Arc<Components>,
        data_dir: PathBuf,
        settings: Settings,
    ) -> Self {
        Self {
            engine,
            hub,
            data_dir,
            settings: RwLock::new(settings),
            changing: tokio::sync::Mutex::default(),
            closing: AtomicBool::new(false),
            power: Power::default(),
            browsers: Browsers::default(),
            handoffs: Handoffs::default(),
            components,
            wishes: Wishes::default(),
            clipboard: Mutex::default(),
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Applies and saves new settings, or changes nothing if they do not work.
    pub async fn change_settings(&self, app: &AppHandle, new: Settings) -> UiResult<()> {
        let _guard = self.changing.lock().await;
        let old = self.settings();
        if new == old {
            return Ok(());
        }
        new.apply(&self.engine)?;
        let mut result = Ok(());
        if new.quick_add_hotkey != old.quick_add_hotkey {
            result = set_hotkey(app, old.quick_add_hotkey.as_deref(), &new.quick_add_hotkey);
        }
        if result.is_ok() {
            result = new.save(&self.engine).await;
        }
        if let Err(error) = result {
            if let Err(error) = old.apply(&self.engine) {
                tracing::error!(%error, "cannot go back to the old settings");
            }
            return Err(error);
        }
        *self
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner) = new.clone();
        if new.theme != old.theme {
            for window in app.webview_windows().values() {
                window
                    .set_theme(new.theme.for_window())
                    .map_err(UiError::internal)?;
            }
        }
        tray::refresh(app);
        self.watch_clipboard(app);
        app.emit("settings", &new).map_err(UiError::internal)
    }

    /// Starts or stops looking for copied links, as the settings say.
    pub fn watch_clipboard(&self, app: &AppHandle) {
        let wanted = self.settings().watch_clipboard;
        let mut task = self
            .clipboard
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if wanted && task.is_none() {
            *task = Some(tauri::async_runtime::spawn(clipboard::watch(app.clone())));
        } else if !wanted && let Some(task) = task.take() {
            task.abort();
        }
    }

    /// Starts everything that is paused or was never started.
    pub async fn start_all(&self) -> UiResult<()> {
        for download in self.engine.list().await? {
            if matches!(download.state, State::Paused | State::Queued) {
                self.engine.start(download.id).await?;
            }
        }
        Ok(())
    }

    /// Opens a finished file with the program that Windows has for it.
    pub async fn open_file(&self, app: &AppHandle, id: DownloadId) -> UiResult<()> {
        let download = self.engine.get(id).await?;
        let file = download
            .path()
            .filter(|p| download.state == State::Completed && p.is_file());
        let Some(path) = file else {
            // An archive may be gone because its content is there.
            return after::open_extracted(app, &download).unwrap_or_else(|| Err(missing()));
        };
        // Windows itself warns about programs, because the file is marked as downloaded.
        app.opener()
            .open_path(path.to_string_lossy(), None::<&str>)
            .map_err(UiError::internal)
    }

    /// Shows the file in its folder, or just the folder while there is no file.
    pub async fn open_folder(&self, app: &AppHandle, id: DownloadId) -> UiResult<()> {
        let download = self.engine.get(id).await?;
        if let Some(opened) = after::open_extracted(app, &download) {
            return opened;
        }
        let opener = app.opener();
        match download.path().filter(|p| p.is_file()) {
            Some(path) => opener.reveal_item_in_dir(path),
            None if download.directory.is_dir() => {
                opener.open_path(download.directory.to_string_lossy(), None::<&str>)
            }
            None => return Err(missing()),
        }
        .map_err(UiError::internal)
    }

    /// Takes a download off the list. Partial data is always deleted; a finished file only
    /// if `delete_file` says so, and then into the recycle bin.
    pub async fn remove(&self, id: DownloadId, delete_file: bool) -> UiResult<()> {
        let download = self.engine.get(id).await?;
        let file = download
            .path()
            .filter(|p| delete_file && download.state == State::Completed && p.is_file());
        if let Some(path) = file {
            tokio::task::spawn_blocking(move || native::recycle(&path))
                .await
                .map_err(UiError::internal)?
                .map_err(|e| UiError {
                    kind: "disk",
                    message: format!("cannot delete the file: {e}"),
                })?;
        }
        Ok(self.engine.cancel(id).await?)
    }

    /// Remembers what to continue after the next start, also after a crash.
    pub fn save_active(&self, ids: &[DownloadId]) {
        // Everything gets paused on the way out. That is not the user's wish.
        if self.closing.load(Ordering::SeqCst) {
            return;
        }
        let engine = self.engine.clone();
        let json = serde_json::to_string(ids).unwrap_or_default();
        tokio::spawn(async move {
            if let Err(error) = engine.save_setting(ACTIVE, json).await {
                tracing::error!(%error, "cannot save the list of active downloads");
            }
        });
    }

    /// Lets go of downloads that were waiting for their turn.
    async fn forget_waiting(&self) -> UiResult<()> {
        let queues = self.engine.queues().await?;
        for download in self.engine.list().await? {
            // Those in a stopped queue wait for its time, which is another matter.
            let running = queues.iter().any(|q| q.id == download.queue && q.running);
            if download.state == State::Waiting && running {
                self.engine.pause(download.id).await?;
            }
        }
        Ok(())
    }

    /// Lets the queues run, and continues what was active when the program ended if the
    /// user wants that.
    pub async fn run_queues(&self) -> UiResult<()> {
        let resume = if self.settings().resume_on_start {
            self.saved_active().await
        } else {
            self.forget_waiting().await?;
            Vec::new()
        };
        Ok(self.engine.run_queues(&resume).await?)
    }

    async fn saved_active(&self) -> Vec<DownloadId> {
        let saved = match self.engine.setting(ACTIVE).await {
            Ok(saved) => saved.unwrap_or_default(),
            Err(error) => {
                tracing::error!(%error, "cannot read the list of active downloads");
                return Vec::new();
            }
        };
        serde_json::from_str(&saved).unwrap_or_default()
    }

    pub async fn shutdown(&self) {
        self.closing.store(true, Ordering::SeqCst);
        self.engine.shutdown().await;
    }
}

fn missing() -> UiError {
    UiError {
        kind: "file_missing",
        message: "the file was moved or deleted".into(),
    }
}

/// Switches the system-wide shortcut. If the new one is taken, the old one stays.
pub fn set_hotkey(app: &AppHandle, old: Option<&str>, new: &Option<String>) -> UiResult<()> {
    let shortcuts = app.global_shortcut();
    if let Some(new) = new {
        shortcuts
            .on_shortcut(new.as_str(), |app, _, event| {
                if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                    windows::show_quick_add(app);
                }
            })
            .map_err(UiError::hotkey)?;
    }
    if let Some(old) = old
        && let Err(error) = shortcuts.unregister(old)
    {
        // It may never have worked in the first place.
        tracing::debug!(%error, old, "cannot release the old shortcut");
    }
    Ok(())
}

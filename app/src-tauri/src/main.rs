//! The desktop program.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod commands;
mod error;
mod hub;
mod native;
mod notify;
mod settings;
mod text;
mod tray;
mod windows;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::window::{ProgressBarState, ProgressBarStatus};
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use vela_engine::{APP_NAME, DownloadId, Engine, EngineConfig};

use crate::backend::Backend;
use crate::hub::{DownloadView, Hub, Update};
use crate::settings::Settings;
use crate::text::Language;

/// Use another folder for all data, for tests and for running a second copy.
const DATA_DIR: &str = "VELA_DATA_DIR";

type Failure = Box<dyn std::error::Error>;

fn main() {
    let custom = std::env::var_os(DATA_DIR).map(PathBuf::from);
    let result = data_dir(custom.as_deref()).and_then(|dir| {
        let _logs = start_logging(&dir.join("logs"))?;
        run(dir, custom.is_some()).inspect_err(|error| {
            tracing::error!(%error, "cannot start");
        })
    });
    if let Err(error) = result {
        let text = Language::System.text("startup.failed");
        native::error_box(APP_NAME, &format!("{text}\n\n{error}"));
        std::process::exit(1);
    }
}

fn data_dir(custom: Option<&Path>) -> Result<PathBuf, Failure> {
    if let Some(dir) = custom {
        return Ok(dir.to_owned());
    }
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    Ok(Path::new(&base).join(APP_NAME))
}

fn start_logging(directory: &Path) -> Result<WorkerGuard, Failure> {
    std::fs::create_dir_all(directory)?;
    let files = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .max_log_files(7)
        .filename_prefix(APP_NAME.to_lowercase())
        .filename_suffix("log")
        .build(directory)?;
    let (writer, guard) = tracing_appender::non_blocking(files);
    let filter =
        tracing_subscriber::EnvFilter::try_from_env("VELA_LOG").unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .init();
    Ok(guard)
}

fn run(data_dir: PathBuf, separate: bool) -> Result<(), Failure> {
    let mut builder = tauri::Builder::default();
    if !separate {
        // Must be the first plugin. A second start only shows the window of the first.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            windows::show_main(app);
        }));
    }
    let app = builder
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .manage(windows::TitleBar::default())
        .setup(move |app| {
            let handle = app.handle().clone();
            tauri::async_runtime::block_on(set_up(&handle, data_dir))?;
            tray::create(&handle)?;
            notify::register(&handle);
            let settings = handle.state::<Backend>().settings();
            if let Err(error) = backend::set_hotkey(&handle, None, &settings.quick_add_hotkey) {
                // Another program has it. The settings page shows that it can be changed.
                tracing::warn!(%error, "the shortcut for adding links does not work");
            }
            windows::show_main(&handle);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::add_download,
            commands::add_from_zip,
            commands::add_mirror,
            commands::clipboard_url,
            commands::close_quick_add,
            commands::details,
            commands::interfaces,
            commands::open_file,
            commands::open_folder,
            commands::open_logs,
            commands::pause,
            commands::pause_all,
            commands::pick_folder,
            commands::place_maximize_button,
            commands::probe,
            commands::refresh_link,
            commands::remove,
            commands::restart,
            commands::save_settings,
            commands::set_checksum,
            commands::set_connections,
            commands::set_sequential,
            commands::set_speed_limit,
            commands::snapshot,
            commands::start,
            commands::start_all,
            commands::watch,
            commands::zip_entries,
        ])
        .build(tauri::generate_context!())?;
    app.run(|app, event| {
        // Without a code, the reason is that the last window was closed.
        if let RunEvent::ExitRequested {
            api, code: None, ..
        } = event
        {
            api.prevent_exit();
            if !app.state::<Backend>().settings().close_to_tray {
                exit(app);
            }
        }
    });
    Ok(())
}

async fn set_up(app: &AppHandle, data_dir: PathBuf) -> Result<(), Failure> {
    let engine = Engine::open(EngineConfig::new(data_dir.join("downloads.db"))).await?;
    let downloads = app.path().download_dir()?;
    let settings = Settings::load(&engine, &downloads).await;
    if let Err(error) = settings.apply(&engine) {
        tracing::error!(%error, "the saved settings do not work");
    }
    let hub = Hub::start(engine.clone(), Arc::new(Reporter(app.clone())));
    let resume = settings.resume_on_start;
    app.manage(Backend::new(engine, hub, data_dir, settings));
    if resume {
        app.state::<Backend>().resume().await;
    }
    Ok(())
}

/// Saves everything and ends the program.
pub fn exit(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        app.state::<Backend>().shutdown().await;
        app.exit(0);
    });
}

/// Passes news from the engine to windows, tray and notifications.
struct Reporter(AppHandle);

impl hub::Listener for Reporter {
    fn update(&self, update: &Update) {
        if self.0.get_webview_window(windows::MAIN).is_none() {
            return;
        }
        if let Err(error) = self.0.emit_to(windows::MAIN, "update", update) {
            tracing::warn!(%error, "cannot send news to the window");
        }
    }

    fn second(&self, speed: u64, done: Option<f64>) {
        // Events may arrive before the setup is complete.
        if self.0.try_state::<Backend>().is_none() {
            return;
        }
        tray::set_speed(&self.0, speed);
        if let Some(window) = self.0.get_webview_window(windows::MAIN) {
            let state = ProgressBarState {
                status: Some(match done {
                    Some(_) => ProgressBarStatus::Normal,
                    None => ProgressBarStatus::None,
                }),
                progress: done.map(|d| (d * 100.0) as u64),
            };
            if let Err(error) = window.set_progress_bar(state) {
                tracing::debug!(%error, "cannot show progress in the taskbar");
            }
        }
    }

    fn finished(&self, download: &DownloadView) {
        let (app, download) = (self.0.clone(), download.clone());
        tauri::async_runtime::spawn_blocking(move || notify::finished(&app, &download));
    }

    fn active(&self, ids: Vec<DownloadId>) {
        if let Some(backend) = self.0.try_state::<Backend>() {
            backend.save_active(&ids);
        }
    }
}

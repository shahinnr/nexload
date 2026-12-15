//! The desktop program.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod after;
mod archive;
mod autostart;
mod backend;
mod browser;
mod clipboard;
mod commands;
mod error;
mod handoff;
mod hub;
mod links;
mod manage;
mod media;
mod native;
mod notify;
mod play;
mod power;
mod register;
mod settings;
mod text;
mod tray;
mod update;
mod windows;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nexload_engine::{APP_NAME, DownloadId, Engine, EngineConfig, QueueId, State, WhenDone};
use nexload_ipc::{DATA_DIR, HIDDEN};
use nexload_media::MediaRunner;
use tauri::window::{ProgressBarState, ProgressBarStatus};
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};

use crate::backend::Backend;
use crate::hub::{DownloadView, Hub, Update};
use crate::manage::QueueView;
use crate::settings::Settings;
use crate::text::Language;

type Failure = Box<dyn std::error::Error>;

fn main() {
    let mut arguments = std::env::args_os().skip(1);
    let first = arguments.next().unwrap_or_default();
    if first == archive::ARGUMENT {
        let paths = (arguments.next(), arguments.next());
        let (Some(file), Some(folder)) = paths else {
            std::process::exit(2);
        };
        std::process::exit(archive::main(file.as_ref(), folder.as_ref()));
    }
    let custom = std::env::var_os(DATA_DIR).map(PathBuf::from);
    if first == register::ADD || first == register::REMOVE {
        let register = match first == register::ADD {
            true => register::add,
            false => register::remove,
        };
        let done = data_dir(custom.as_deref()).and_then(|dir| Ok(register(&dir)?));
        // Only the installer is there to see it.
        std::process::exit(i32::from(done.is_err()));
    }
    let hidden = first == HIDDEN;
    let result = data_dir(custom.as_deref()).and_then(|dir| {
        let _logs = start_logging(&dir.join("logs"))?;
        run(dir, custom.is_some(), hidden).inspect_err(|error| {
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
    // The portable version comes with this folder.
    let beside = std::env::current_exe()?.with_file_name("data");
    if beside.is_dir() {
        return Ok(beside);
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
    let filter = tracing_subscriber::EnvFilter::try_from_env("NEXLOAD_LOG")
        .unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .init();
    Ok(guard)
}

fn run(data_dir: PathBuf, separate: bool, hidden: bool) -> Result<(), Failure> {
    let mut builder = tauri::Builder::default();
    if !separate {
        // Must be the first plugin. A second start only shows the window of the first.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, arguments, _| {
            if !arguments.iter().any(|a| a == HIDDEN) {
                windows::show_main(app);
            }
        }));
        let data_dir = data_dir.clone();
        std::thread::spawn(move || {
            if let Err(error) = register::add(&data_dir) {
                tracing::error!(%error, "browsers may not find this program");
            }
            if let Err(error) = autostart::follow() {
                tracing::warn!(%error, "cannot correct how Windows starts this program");
            }
        });
    }
    let app = builder
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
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
            if !hidden {
                windows::show_main(&handle);
            }
            tauri::async_runtime::spawn(browser::serve(handle));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            autostart::autostart,
            autostart::set_autostart,
            browser::await_link,
            browser::browsers,
            browser::open_extension,
            browser::open_store,
            browser::stop_awaiting_link,
            commands::add_download,
            commands::add_from_zip,
            commands::add_mirror,
            commands::clipboard_url,
            commands::close_quick_add,
            commands::details,
            commands::find_duplicate,
            commands::interfaces,
            commands::next_handoff,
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
            commands::start_now,
            commands::watch,
            commands::zip_entries,
            media::check_components,
            media::close_media,
            media::components_state,
            media::download_media,
            media::inspect_media,
            media::install_components,
            media::look_for_media,
            media::next_media,
            media::open_page,
            play::play,
            manage::add_batch,
            manage::add_queue,
            manage::cancel_countdown,
            manage::change_queue,
            manage::parse_links,
            manage::pick_link_file,
            manage::remove_queue,
            manage::run_queue,
            manage::set_place,
            manage::set_queue,
            manage::statistics,
            update::check_update,
            update::install_update,
            update::update_state,
        ])
        .build(tauri::generate_context!())?;
    app.run(|_, event| {
        // Without a code, the reason is that the last window was closed. Whether that ends
        // the program depends on which one it was, see `windows`.
        if let RunEvent::ExitRequested {
            api, code: None, ..
        } = event
        {
            api.prevent_exit();
        }
    });
    Ok(())
}

async fn set_up(app: &AppHandle, data_dir: PathBuf) -> Result<(), Failure> {
    let components = media::components(&data_dir);
    let mut config = EngineConfig::new(data_dir.join("downloads.db"));
    config.runner = Some(Arc::new(MediaRunner::new(components.clone())));
    let engine = Engine::open(config).await?;
    let downloads = app.path().download_dir()?;
    let settings = Settings::load(&engine, &downloads).await;
    if let Err(error) = settings.apply(&engine) {
        tracing::error!(%error, "the saved settings do not work");
    }
    let hub = Hub::start(engine.clone(), Arc::new(Reporter(app.clone())));
    app.manage(Backend::new(engine, hub, components, data_dir, settings));
    let backend = app.state::<Backend>();
    backend.run_queues().await?;
    backend.watch_clipboard(app);
    play::tidy(&backend).await;
    tauri::async_runtime::spawn(media::keep_current(app.clone()));
    tauri::async_runtime::spawn(update::keep_looking(app.clone()));
    if let Err(error) = after::resume(app).await {
        tracing::error!(%error, "cannot go on with finished downloads");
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
        for &id in &update.removed {
            play::ended(&self.0, id);
        }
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

    fn queues_changed(&self) {
        let app = self.0.clone();
        tauri::async_runtime::spawn(async move {
            let Some(backend) = app.try_state::<Backend>() else {
                return;
            };
            let queues = match backend.engine.queues().await {
                Ok(queues) => queues,
                Err(error) => {
                    tracing::error!(%error, "cannot read the queues");
                    return;
                }
            };
            let queues: Vec<_> = queues.into_iter().map(QueueView::from).collect();
            if let Err(error) = app.emit("queues", queues) {
                tracing::warn!(%error, "cannot send the queues to the window");
            }
        });
    }

    fn queue_finished(&self, queue: QueueId, when_done: WhenDone) {
        let app = self.0.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = power::queue_finished(&app, queue, when_done).await {
                tracing::error!(%error, queue, "cannot act after a queue is done");
            }
        });
    }

    fn finished(&self, download: &DownloadView) {
        play::ended(&self.0, download.id);
        if download.state == State::Completed {
            after::begin(&self.0, download.id);
        }
        let (app, download) = (self.0.clone(), download.clone());
        tauri::async_runtime::spawn_blocking(move || notify::finished(&app, &download));
    }

    fn active(&self, ids: Vec<DownloadId>) {
        if let Some(backend) = self.0.try_state::<Backend>() {
            backend.save_active(&ids);
        }
    }
}

//! Windows notifications about downloads that ended.

use nexload_engine::{APP_NAME, State};
use tauri::{AppHandle, Manager};
use tauri_winrt_notification::Toast;

use crate::backend::Backend;
use crate::hub::DownloadView;
use crate::{native, windows};

pub fn register(app: &AppHandle) {
    if let Err(error) = native::register_notifications(&app.config().identifier, APP_NAME) {
        tracing::warn!(%error, "notifications may not work");
    }
}

/// Tells the user about something that went wrong while they were probably away.
pub fn problem(app: &AppHandle, title: &str, kind: &str) {
    let language = app.state::<Backend>().settings().language;
    let activated = app.clone();
    let toast = Toast::new(&app.config().identifier)
        .title(title)
        .text1(&language.text(&format!("error.{kind}")))
        .on_activated(move |_| {
            windows::show_main(&activated);
            Ok(())
        });
    if let Err(error) = toast.show() {
        tracing::warn!(%error, "cannot show a notification");
    }
}

/// Tells the user, who is in the browser now, that a download goes on.
pub fn resumed(app: &AppHandle, name: &str) {
    let language = app.state::<Backend>().settings().language;
    let activated = app.clone();
    let toast = Toast::new(&app.config().identifier)
        .title(name)
        .text1(&language.text("notify.resumed"))
        .on_activated(move |_| {
            windows::show_main(&activated);
            Ok(())
        });
    if let Err(error) = toast.show() {
        tracing::warn!(%error, "cannot show a notification");
    }
}

/// Tells the user, unless they are looking at the program, which shows it itself.
pub fn finished(app: &AppHandle, download: &DownloadView) {
    let settings = app.state::<Backend>().settings();
    let completed = download.state == State::Completed;
    let wanted = if completed {
        settings.notify_completed
    } else {
        settings.notify_failed
    };
    let looking = app
        .get_webview_window(windows::MAIN)
        .is_some_and(|w| w.is_focused().unwrap_or(false));
    if !wanted || looking {
        return;
    }
    let text = |key: &str| settings.language.text(key);
    let mut toast = Toast::new(&app.config().identifier).title(&download.name);
    if completed {
        toast = toast
            .text1(&text("notify.completed"))
            .add_button(&text("action.open"), "open")
            .add_button(&text("action.openFolder"), "folder");
    } else {
        let kind = download.error.as_ref().map_or("internal", |e| &e.kind);
        toast = toast
            .text1(&text("notify.failed"))
            .text2(&text(&format!("error.{kind}")));
    }
    let (app, id) = (app.clone(), download.id);
    let toast = toast.on_activated(move |argument| {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let backend = app.state::<Backend>();
            let result = match argument.as_deref() {
                Some("open") => backend.open_file(&app, id).await,
                Some("folder") => backend.open_folder(&app, id).await,
                _ => {
                    windows::show_main(&app);
                    Ok(())
                }
            };
            if let Err(error) = result {
                tracing::error!(id, %error, "cannot open a file from a notification");
                windows::show_main(&app);
            }
        });
        Ok(())
    });
    if let Err(error) = toast.show() {
        tracing::warn!(%error, "cannot show a notification");
    }
}

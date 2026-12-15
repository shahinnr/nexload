//! The main window and the small one for adding a link.
//!
//! Windows are created when needed and destroyed when closed. A hidden web view would
//! keep several processes and most of the program's memory alive in the tray.

use std::sync::{Mutex, PoisonError};

use nexload_engine::APP_NAME;
use serde::{Deserialize, Serialize};
use tauri::utils::config::WindowEffectsConfig;
use tauri::webview::PageLoadEvent;
use tauri::window::{Effect, EffectsBuilder};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

use crate::backend::Backend;
use crate::native::{self, ButtonPlace, MaximizeButton};
use crate::settings::{Background, Settings};

pub const MAIN: &str = "main";
pub const QUICK: &str = "quick";
pub const MEDIA: &str = "media";

/// Name under which size and position are saved.
const PLACE: &str = "main_window";

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

/// The helper window over the maximize button, while the main window exists.
#[derive(Debug, Default)]
pub struct TitleBar(Mutex<Option<(MaximizeButton, ButtonPlace)>>);

/// Brings the main window to the front, creating it if necessary.
pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        focus(&window);
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let backend = app.state::<Backend>();
        let place = match backend.engine.setting(PLACE).await {
            Ok(saved) => saved.and_then(|json| serde_json::from_str::<Place>(&json).ok()),
            Err(error) => {
                tracing::warn!(%error, "cannot read the window position");
                None
            }
        };
        if let Err(error) = create_main(&app, place) {
            tracing::error!(%error, "cannot open the main window");
            native::error_box(APP_NAME, &error.to_string());
        }
    });
}

fn create_main(app: &AppHandle, place: Option<Place>) -> tauri::Result<()> {
    let window = builder(app, MAIN, true)
        // The page takes care of dropped links.
        .disable_drag_drop_handler()
        .inner_size(1080.0, 700.0)
        .min_inner_size(640.0, 420.0)
        .prevent_overflow()
        .center()
        .build()?;
    if let Some(place) = place.filter(|p| is_on_screen(&window, p)) {
        window.set_size(PhysicalSize::new(place.width, place.height))?;
        window.set_position(PhysicalPosition::new(place.x, place.y))?;
        if place.maximized {
            window.maximize()?;
        }
    }
    let app = app.clone();
    let handle = window.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { .. } => {
            remember_place(&app, &handle);
            app.state::<Backend>().hub.watch(None);
        }
        WindowEvent::Destroyed => {
            *lock(&app.state::<TitleBar>()) = None;
            if !app.state::<Backend>().settings().close_to_tray {
                crate::exit(&app);
            }
        }
        WindowEvent::Resized(_) => {
            if let Some((button, place)) = *lock(&app.state::<TitleBar>()) {
                button.place(place);
            }
        }
        _ => {}
    });
    Ok(())
}

/// Opens the small window, which begins with a link from a browser or the clipboard.
pub fn show_quick_add(app: &AppHandle) {
    open_quick_add(app, true);
}

/// Like [`show_quick_add`], but the user goes on typing wherever they are.
pub fn offer(app: &AppHandle) {
    open_quick_add(app, false);
}

fn open_quick_add(app: &AppHandle, take_focus: bool) {
    if let Some(window) = app.get_webview_window(QUICK) {
        // It looks for a link when it opens, so start over.
        if take_focus {
            focus(&window);
        }
        if let Err(error) = window.emit_to(QUICK, "reopened", ()) {
            tracing::warn!(%error, "cannot refresh the small window");
        }
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = builder(&app, QUICK, take_focus)
            .inner_size(560.0, 232.0)
            .resizable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .center()
            .build();
        match result {
            Ok(window) => window.on_window_event({
                let app = app.clone();
                move |event| {
                    if matches!(event, WindowEvent::Destroyed)
                        && app.state::<Backend>().handoffs.window_closed()
                    {
                        show_quick_add(&app);
                    }
                }
            }),
            Err(error) => tracing::error!(%error, "cannot open the small window"),
        }
    });
}

/// Opens the window for choosing the quality of a video, or shows it the next one.
pub fn show_media(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MEDIA) {
        focus(&window);
        if let Err(error) = window.emit_to(MEDIA, "reopened", ()) {
            tracing::warn!(%error, "cannot refresh the window for videos");
        }
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = builder(&app, MEDIA, true)
            .inner_size(520.0, 600.0)
            .min_inner_size(400.0, 380.0)
            .center()
            .build();
        match result {
            Ok(window) => window.on_window_event({
                let app = app.clone();
                move |event| {
                    if matches!(event, WindowEvent::Destroyed) {
                        app.state::<Backend>().wishes.clear();
                    }
                }
            }),
            Err(error) => tracing::error!(%error, "cannot open the window for videos"),
        }
    });
}

fn builder<'a>(
    app: &'a AppHandle,
    label: &str,
    take_focus: bool,
) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    let backend = app.state::<Backend>();
    let settings = backend.settings();
    let backdrops = native::has_backdrops();
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title(APP_NAME)
        .decorations(false)
        .shadow(true)
        .transparent(backdrops)
        // The window's own surface is white and would hide the backdrop.
        .no_redirection_bitmap(backdrops)
        .theme(settings.theme.for_window())
        .data_directory(backend.data_dir.join("webview"))
        // Shown when the page is there, so that no white rectangle flashes up.
        .visible(false)
        .focused(take_focus)
        .on_page_load(move |window, payload| {
            if payload.event() != PageLoadEvent::Finished {
                return;
            }
            let settings = window.state::<Backend>().settings();
            if let Err(error) = keep_glass(&window, &settings) {
                tracing::warn!(%error, "glass turns grey behind other windows");
            }
            if take_focus {
                focus(&window);
            } else if let Err(error) = window.show() {
                tracing::warn!(%error, "cannot show the window");
            }
        });
    if let Some(effects) = effects(&settings) {
        builder = builder.effects(effects);
    }
    builder
}

fn effects(settings: &Settings) -> Option<WindowEffectsConfig> {
    if !native::has_backdrops() {
        return None;
    }
    let effect = match settings.background {
        // The page paints all of it.
        Background::Solid => return None,
        Background::Mica => Effect::Mica,
        Background::Glass => Effect::Acrylic,
    };
    Some(EffectsBuilder::new().effect(effect).build())
}

/// Makes the open windows look as the settings say. The pages do their part themselves.
pub fn dress(app: &AppHandle, settings: &Settings) -> tauri::Result<()> {
    for window in app.webview_windows().values() {
        window.set_theme(settings.theme.for_window())?;
        if native::has_backdrops() {
            window.set_effects(effects(settings))?;
            keep_glass(window, settings)?;
        }
    }
    Ok(())
}

fn keep_glass(window: &WebviewWindow, settings: &Settings) -> tauri::Result<()> {
    let keep = native::has_backdrops() && settings.background == Background::Glass;
    let target = window.clone();
    window.run_on_main_thread(move || {
        let Ok(handle) = target.hwnd() else { return };
        if let Err(error) = native::keep_glass(handle.0 as isize, keep) {
            tracing::warn!(%error, "glass turns grey behind other windows");
        }
    })
}

fn focus(window: &WebviewWindow) {
    let shown = window
        .show()
        .and_then(|()| window.unminimize())
        .and_then(|()| window.set_focus());
    if let Err(error) = shown {
        tracing::warn!(%error, "cannot bring the window to the front");
    }
}

/// Screens can be unplugged, and a window must never open where nobody can reach it.
fn is_on_screen(window: &WebviewWindow, place: &Place) -> bool {
    let screens = window.available_monitors().unwrap_or_default();
    screens.iter().any(|screen| {
        let (at, size) = (screen.position(), screen.size());
        let (right, bottom) = (at.x + size.width as i32, at.y + size.height as i32);
        // Enough of the title bar to grab it.
        place.x + place.width as i32 > at.x + 100
            && place.x < right - 100
            && place.y >= at.y
            && place.y < bottom - 40
    })
}

fn remember_place(app: &AppHandle, window: &WebviewWindow) {
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let (Ok(at), Ok(size)) = (window.outer_position(), window.inner_size()) else {
        return;
    };
    let place = Place {
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
        maximized,
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let engine = &app.state::<Backend>().engine;
        let json = serde_json::to_string(&place).unwrap_or_default();
        if let Err(error) = engine.save_setting(PLACE, json).await {
            tracing::warn!(%error, "cannot save the window position");
        }
    });
}

fn lock(bar: &TitleBar) -> std::sync::MutexGuard<'_, Option<(MaximizeButton, ButtonPlace)>> {
    bar.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Puts the helper window over the maximize button that the page has drawn.
pub fn place_maximize_button(window: &WebviewWindow, place: ButtonPlace) -> tauri::Result<()> {
    let target = window.clone();
    window.run_on_main_thread(move || {
        let bar = target.state::<TitleBar>();
        let mut bar = lock(&bar);
        let button = match *bar {
            Some((button, _)) => button,
            None => {
                let Ok(parent) = target.hwnd() else { return };
                let page = target.clone();
                let report = move |pointer: native::Pointer| {
                    if let Err(error) = page.emit_to(MAIN, "maximize-button", pointer) {
                        tracing::warn!(%error, "cannot update the maximize button");
                    }
                };
                match MaximizeButton::create(parent.0 as isize, report) {
                    Ok(button) => button,
                    Err(error) => {
                        // The button in the page still works, just without snap layouts.
                        tracing::warn!(%error, "no snap layouts");
                        return;
                    }
                }
            }
        };
        button.place(place);
        *bar = Some((button, place));
    })
}

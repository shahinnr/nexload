//! The icon next to the clock.

use nexload_engine::APP_NAME;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::backend::Backend;
use crate::windows;

const ID: &str = "main";
const MB: u64 = 1 << 20;
/// Speed limits to choose from, in MB per second.
const PRESETS: [u64; 5] = [1, 2, 5, 10, 25];

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id(ID)
        .icon(Image::from_bytes(include_bytes!("../icons/32x32.png"))?)
        .tooltip(APP_NAME)
        .menu(&menu(app)?)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                windows::show_main(tray.app_handle());
            }
        })
        .on_menu_event(chosen)
        .build(app)?;
    Ok(())
}

/// Shows changed settings: the language and the current speed limit.
pub fn refresh(app: &AppHandle) {
    let refreshed = menu(app).and_then(|menu| match app.tray_by_id(ID) {
        Some(tray) => tray.set_menu(Some(menu)),
        None => Ok(()),
    });
    if let Err(error) = refreshed {
        tracing::error!(%error, "cannot update the tray menu");
    }
}

pub fn set_speed(app: &AppHandle, speed: u64) {
    let Some(tray) = app.tray_by_id(ID) else {
        return;
    };
    let text = if speed == 0 {
        APP_NAME.to_owned()
    } else {
        let language = app.state::<Backend>().settings().language;
        let unit = language.text("unit.megabytesPerSecond");
        let speed = format!("{:.1} {unit}", speed as f64 / MB as f64);
        format!(
            "{APP_NAME} · {}",
            language.format("tray.speed", "speed", &speed)
        )
    };
    if let Err(error) = tray.set_tooltip(Some(text)) {
        tracing::debug!(%error, "cannot update the tray text");
    }
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let settings = app.state::<Backend>().settings();
    let text = |key: &str| settings.language.text(key);
    let item = |id: &str, key: &str| MenuItem::with_id(app, id, text(key), true, None::<&str>);
    let limit = settings.active_limit();
    let choice = |id: String, label: String, checked: bool| {
        CheckMenuItem::with_id(app, id, label, true, checked, None::<&str>)
    };
    let unit = text("unit.megabytesPerSecond");
    let limits = Submenu::new(app, text("tray.limit"), true)?;
    limits.append(&choice(
        "limit:0".into(),
        text("tray.unlimited"),
        limit.is_none(),
    )?)?;
    for preset in PRESETS {
        limits.append(&choice(
            format!("limit:{preset}"),
            format!("{preset} {unit}"),
            limit == Some(preset * MB),
        )?)?;
    }
    Menu::with_items(
        app,
        &[
            &item("open", "tray.open")?,
            &item("add", "tray.add")?,
            &PredefinedMenuItem::separator(app)?,
            &item("start_all", "action.startAll")?,
            &item("pause_all", "action.pauseAll")?,
            &limits,
            &PredefinedMenuItem::separator(app)?,
            &item("exit", "tray.exit")?,
        ],
    )
}

fn chosen(app: &AppHandle, event: MenuEvent) {
    let id = event.id().as_ref().to_owned();
    match id.as_str() {
        "open" => windows::show_main(app),
        "add" => windows::show_quick_add(app),
        "exit" => crate::exit(app),
        _ => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let backend = app.state::<Backend>();
                let result = match id.as_str() {
                    "start_all" => backend.start_all().await,
                    "pause_all" => backend.engine.pause_all().await.map_err(Into::into),
                    other => {
                        let preset = other.strip_prefix("limit:").and_then(|n| n.parse().ok());
                        let Some(preset) = preset else { return };
                        let preset: u64 = preset;
                        let mut settings = backend.settings();
                        settings.limit_speed = preset > 0;
                        if preset > 0 {
                            settings.speed_limit = preset * MB;
                        }
                        backend.change_settings(&app, settings).await
                    }
                };
                if let Err(error) = result {
                    tracing::error!(%error, id, "a tray command failed");
                }
            });
        }
    }
}

//! Lists the commands that a window may be allowed to call; `capabilities/` says which
//! window gets which. Anything missing here cannot be called at all.

const COMMANDS: &[&str] = &[
    "add_batch",
    "add_download",
    "add_from_zip",
    "add_mirror",
    "add_queue",
    "cancel_countdown",
    "change_queue",
    "clipboard_url",
    "close_quick_add",
    "details",
    "find_duplicate",
    "interfaces",
    "open_file",
    "open_folder",
    "open_logs",
    "parse_links",
    "pause",
    "pause_all",
    "pick_folder",
    "pick_link_file",
    "place_maximize_button",
    "probe",
    "refresh_link",
    "remove",
    "remove_queue",
    "restart",
    "run_queue",
    "save_settings",
    "set_checksum",
    "set_connections",
    "set_place",
    "set_queue",
    "set_sequential",
    "set_speed_limit",
    "snapshot",
    "start",
    "start_all",
    "start_now",
    "statistics",
    "watch",
    "zip_entries",
];

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    let windows = tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest"));
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS))
        .windows_attributes(windows);
    tauri_build::try_build(attributes).expect("prepare the Tauri build");
}

//! Lists the commands that a window may be allowed to call; `capabilities/` says which
//! window gets which. Anything missing here cannot be called at all.

const COMMANDS: &[&str] = &[
    "add_batch",
    "add_download",
    "add_from_zip",
    "add_mirror",
    "add_queue",
    "autostart",
    "await_link",
    "browsers",
    "cancel_countdown",
    "change_queue",
    "check_components",
    "check_update",
    "clipboard_url",
    "close_media",
    "close_quick_add",
    "components_state",
    "details",
    "download_media",
    "find_duplicate",
    "inspect_media",
    "install_components",
    "install_update",
    "interfaces",
    "look_for_media",
    "next_handoff",
    "next_media",
    "open_extension",
    "open_file",
    "open_folder",
    "open_logs",
    "open_page",
    "open_store",
    "parse_links",
    "pause",
    "pause_all",
    "pick_folder",
    "pick_link_file",
    "place_maximize_button",
    "play",
    "probe",
    "refresh_link",
    "remove",
    "remove_queue",
    "restart",
    "run_queue",
    "save_settings",
    "set_autostart",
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
    "stop_awaiting_link",
    "update_state",
    "watch",
    "zip_entries",
];

fn main() {
    // The browser extension goes into the installer. Only `tauri build` needs it, so other
    // builds work without it.
    std::fs::create_dir_all("../../extension/dist").expect("create the folder of the extension");
    println!("cargo:rerun-if-changed=app.manifest");
    let windows = tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest"));
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS))
        .windows_attributes(windows);
    tauri_build::try_build(attributes).expect("prepare the Tauri build");
}

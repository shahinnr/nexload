//! Started by browsers to reach the program. See the crate `nexload-native-host`.

use std::process::ExitCode;

fn main() -> ExitCode {
    let app = std::env::current_exe().map(|host| host.with_file_name("nexload.exe"));
    match app.and_then(|app| nexload_native_host::run(&app)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Browsers keep this in their own logs.
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

//! Starting together with Windows: a value in the registry, which the task manager shows
//! and can switch off. The uninstaller removes it.

use std::io;
use std::path::Path;

use nexload_engine::APP_NAME;
use nexload_ipc::HIDDEN;

use crate::error::{UiError, UiResult};
use crate::native;

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// Where the task manager notes what the user has switched off.
const APPROVED: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

fn command() -> io::Result<String> {
    Ok(format!(
        "\"{}\" {HIDDEN}",
        std::env::current_exe()?.display()
    ))
}

fn is_on() -> bool {
    native::registry_text(RUN, APP_NAME).is_some()
        // The first byte is odd for what is switched off.
        && native::registry_first_byte(APPROVED, APP_NAME).is_none_or(|state| state % 2 == 0)
}

fn turn(on: bool) -> io::Result<()> {
    if on {
        native::set_registry_text(RUN, Some(APP_NAME), &command()?)?;
    } else {
        native::delete_registry_value(RUN, APP_NAME)?;
    }
    native::delete_registry_value(APPROVED, APP_NAME)
}

/// Corrects the path if the program was moved. Another copy that is still in its place
/// stays the one that starts.
pub fn follow() -> io::Result<()> {
    match native::registry_text(RUN, APP_NAME) {
        Some(old) if !program(&old).is_some_and(|exe| exe.is_file()) => {
            native::set_registry_text(RUN, Some(APP_NAME), &command()?)
        }
        _ => Ok(()),
    }
}

/// The path in what [`command`] makes.
fn program(command: &str) -> Option<&Path> {
    let (path, _) = command.strip_prefix('"')?.split_once('"')?;
    Some(Path::new(path))
}

#[tauri::command]
pub fn autostart() -> bool {
    is_on()
}

#[tauri::command]
pub fn set_autostart(on: bool) -> UiResult<()> {
    turn(on).map_err(UiError::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_in_a_command() {
        assert_eq!(
            program("\"C:\\My Programs\\nexload.exe\" --hidden"),
            Some(Path::new("C:\\My Programs\\nexload.exe"))
        );
        assert_eq!(program("nexload.exe --hidden"), None);
        assert!(program(&command().unwrap()).unwrap().is_file());
    }
}

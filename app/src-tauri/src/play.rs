//! Watching a video while the rest of it is still on its way.
//!
//! Until a download is complete, its file has an ending that no player knows. So the file
//! gets a second name in a hidden folder next to it: a hard link, which needs no space and
//! which the player opens like any other file.

use std::io;
use std::path::{Path, PathBuf};

use nexload_engine::{Download, DownloadId, State as Phase};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::backend::Backend;
use crate::error::{UiError, UiResult};

/// Name under which the folders with second names are saved, for deleting them later.
const PLAYED: &str = "played";
/// Only these are opened. Nobody should start half a program.
const PLAYABLE: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "flv", "mpg", "mpeg", "ts", "3gp", "mp3",
    "m4a", "flac", "ogg", "opus", "wav", "aac", "wma",
];

fn folder(download: &Download) -> PathBuf {
    let name = format!(".nexload-play-{}", download.id);
    download.directory.join(name)
}

/// Opens an unfinished file with the player that Windows has for it.
#[tauri::command]
pub async fn play(app: AppHandle, backend: State<'_, Backend>, id: DownloadId) -> UiResult<()> {
    let download = backend.engine.get(id).await?;
    if download.state == Phase::Completed {
        return backend.open_file(&app, id).await;
    }
    let name = download.file_name.clone().unwrap_or_default();
    let ending = Path::new(&name).extension().and_then(|e| e.to_str());
    let is_playable = ending.is_some_and(|e| PLAYABLE.contains(&&*e.to_ascii_lowercase()));
    let data = download.temp_path().filter(|p| is_playable && p.is_file());
    let Some(data) = data else {
        return Err(UiError::new(
            "invalid_state",
            "there is nothing to play yet",
        ));
    };
    let folder = folder(&download);
    let mut played = played(&backend).await;
    if !played.contains(&folder) {
        played.push(folder.clone());
        save(&backend, &played).await?;
    }
    // Sticks and cards with FAT do not know second names.
    let file = second_name(&data, &folder, &name).map_err(|e| UiError::new("cannot_play", e))?;
    app.opener()
        .open_path(file.to_string_lossy(), None::<&str>)
        .map_err(UiError::internal)
}

fn second_name(data: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    let file = folder.join(name);
    if !file.is_file() {
        std::fs::create_dir_all(folder)?;
        hide(folder)?;
        std::fs::hard_link(data, &file)?;
    }
    Ok(file)
}

#[allow(unsafe_code)]
fn hide(folder: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
    let name: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the name ends with a zero and outlives the call.
    match unsafe { SetFileAttributesW(name.as_ptr(), FILE_ATTRIBUTE_HIDDEN) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

async fn played(backend: &Backend) -> Vec<PathBuf> {
    match backend.engine.setting(PLAYED).await {
        Ok(saved) => saved
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default(),
        Err(error) => {
            tracing::error!(%error, "cannot read what was played");
            Vec::new()
        }
    }
}

async fn save(backend: &Backend, played: &[PathBuf]) -> UiResult<()> {
    let json = serde_json::to_string(played).map_err(UiError::internal)?;
    Ok(backend.engine.save_setting(PLAYED, json).await?)
}

/// Deletes all second names that no player is using any more.
pub async fn tidy(backend: &Backend) {
    let before = played(backend).await;
    let mut left = before.clone();
    left.retain(|folder| match std::fs::remove_dir_all(folder) {
        Ok(()) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            tracing::debug!(%error, "a player still has the file");
            true
        }
    });
    if left != before
        && let Err(error) = save(backend, &left).await
    {
        tracing::error!(%error, "cannot save what was played");
    }
}

/// The download has its real name now, or has failed.
pub fn ended(app: &AppHandle, id: DownloadId) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let backend = app.state::<Backend>();
        let name = format!(".nexload-play-{id}");
        if played(&backend).await.iter().any(|f| f.ends_with(&name)) {
            tidy(&backend).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_name_shows_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let (data, folder) = (dir.path().join("a.mp4.nexload"), dir.path().join("play"));
        std::fs::write(&data, "fi").unwrap();
        let file = second_name(&data, &folder, "a.mp4").unwrap();
        // Again, after more has arrived.
        std::fs::write(&data, "film").unwrap();
        assert_eq!(second_name(&data, &folder, "a.mp4").unwrap(), file);
        assert_eq!(std::fs::read(&file).unwrap(), b"film");
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(std::fs::read(&data).unwrap(), b"film");
    }
}

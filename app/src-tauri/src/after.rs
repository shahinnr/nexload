//! What happens to a file after its download, if the user wants that: a virus scan,
//! unpacking, opening.

use std::path::{Path, PathBuf};

use nexload_engine::{Download, DownloadId, State};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::backend::Backend;
use crate::error::{UiError, UiResult};
use crate::hub::Activity;
use crate::{archive, native, notify};

/// What to do with a finished file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct After {
    pub scan: bool,
    pub extract: bool,
    /// Move the archive to the recycle bin once it is unpacked.
    pub delete_archive: bool,
    /// Only for single downloads that the user chose this for, never as a general rule.
    pub open_file: bool,
    pub open_folder: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub kind: String,
    pub message: String,
}

impl Problem {
    pub fn new(kind: &str, message: impl ToString) -> Self {
        Self {
            kind: kind.into(),
            message: message.to_string(),
        }
    }
}

/// How it went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Outcome {
    /// Not done yet. If the program ends now, it is done after the next start.
    pub pending: bool,
    /// Windows Defender found nothing.
    pub scanned: bool,
    /// The folder with the content of the archive.
    pub extracted: Option<PathBuf>,
    pub problem: Option<Problem>,
}

/// What this program remembers about a download besides what the engine knows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Extra {
    /// Chosen by the user. Otherwise the type of the file decides.
    pub category: Option<String>,
    /// `None` follows the settings.
    pub after: Option<After>,
    pub outcome: Outcome,
    /// The page with the link, for finding a new one when it expires.
    pub page: Option<String>,
}

impl Extra {
    pub fn of(download: &Download) -> Self {
        let Some(json) = &download.extra else {
            return Self::default();
        };
        serde_json::from_str(json).unwrap_or_else(|error| {
            tracing::error!(id = download.id, %error, "damaged extra data");
            Self::default()
        })
    }

    pub fn to_json(&self) -> Option<String> {
        (*self != Self::default()).then(|| serde_json::to_string(self).unwrap_or_default())
    }
}

/// Does what is wanted with a finished download, in the background.
pub fn begin(app: &AppHandle, id: DownloadId) {
    let app = app.clone();
    // Counted at once, so that nobody turns the computer off in between.
    app.state::<Backend>().hub.begin_work(id);
    tauri::async_runtime::spawn(async move {
        let backend = app.state::<Backend>();
        if let Err(error) = run(&app, &backend, id).await {
            tracing::error!(id, %error, "cannot finish with a download");
        }
        backend.hub.end_work(id);
    });
}

async fn run(app: &AppHandle, backend: &Backend, id: DownloadId) -> UiResult<()> {
    let download = backend.engine.get(id).await?;
    let mut extra = Extra::of(&download);
    let after = extra.after.unwrap_or_else(|| After {
        open_file: false,
        ..backend.settings().after
    });
    let Some(path) = download.path().filter(|_| after != After::default()) else {
        return Ok(());
    };
    let archive = after.extract && archive::stem(&download.file_name.unwrap_or_default()).is_some();
    if after.scan || archive {
        extra.outcome = Outcome {
            pending: true,
            ..Outcome::default()
        };
        save(backend, id, &extra).await?;
        let steps = treat(backend, id, &path, after, archive, &mut extra.outcome).await;
        extra.outcome.pending = false;
        extra.outcome.problem = steps.err();
        save(backend, id, &extra).await?;
        if let Some(problem) = &extra.outcome.problem {
            tracing::warn!(
                id,
                kind = problem.kind,
                message = problem.message,
                "problem"
            );
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            notify::problem(app, &name, &problem.kind);
            // Something is wrong with the file, so do not open it either.
            return Ok(());
        }
    }
    if after.open_file {
        backend.open_file(app, id).await?;
    }
    if after.open_folder {
        backend.open_folder(app, id).await?;
    }
    Ok(())
}

async fn save(backend: &Backend, id: DownloadId, extra: &Extra) -> UiResult<()> {
    backend.engine.set_extra(id, extra.to_json()).await?;
    backend.hub.touch(id);
    Ok(())
}

async fn treat(
    backend: &Backend,
    id: DownloadId,
    path: &Path,
    after: After,
    archive: bool,
    outcome: &mut Outcome,
) -> Result<(), Problem> {
    let hub = &backend.hub;
    if after.scan {
        hub.show_work(id, Activity::Scanning);
        scan(path).await.inspect_err(|p| hub.log_problem(id, p))?;
        outcome.scanned = true;
        hub.log(id, "scanned", None);
    }
    if archive {
        hub.show_work(id, Activity::Extracting);
        let folder = archive::unpack(path)
            .await
            .inspect_err(|p| hub.log_problem(id, p))?;
        hub.log(id, "extracted", Some(folder.display().to_string()));
        outcome.extracted = Some(folder);
        if after.delete_archive {
            let path = path.to_owned();
            let deleted = tokio::task::spawn_blocking(move || native::recycle(&path)).await;
            deleted
                .map_err(|e| Problem::new("internal", e))?
                .map_err(|e| Problem::new("disk", format!("cannot delete the archive: {e}")))?;
        }
    }
    Ok(())
}

/// Lets Windows Defender look at a file. It removes threats itself.
async fn scan(path: &Path) -> Result<(), Problem> {
    let programs = std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into());
    let output =
        tokio::process::Command::new(Path::new(&programs).join("Windows Defender\\MpCmdRun.exe"))
            .args(["-Scan", "-ScanType", "3", "-File"])
            .arg(path)
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| Problem::new("scan_failed", e))?;
    judge(
        output.status.code(),
        &String::from_utf8_lossy(&output.stdout),
        path.exists(),
    )
}

/// Defender reports 0 also when it found something and removed it, and 2 both for threats
/// that are left and for its own failures.
fn judge(code: Option<i32>, text: &str, still_there: bool) -> Result<(), Problem> {
    match code {
        Some(0) if still_there => Ok(()),
        Some(0) => Err(Problem::new("threat", "Windows Defender removed the file")),
        _ if !still_there || text.contains("Threat ") => Err(Problem::new("threat", text.trim())),
        _ => Err(Problem::new("scan_failed", text.trim())),
    }
}

/// Finishes what was interrupted by the end of the program.
pub async fn resume(app: &AppHandle) -> UiResult<()> {
    for download in app.state::<Backend>().engine.list().await? {
        if download.state == State::Completed && Extra::of(&download).outcome.pending {
            begin(app, download.id);
        }
    }
    Ok(())
}

/// Opens the folder with the content of an archive, if it is still there.
pub fn open_extracted(app: &AppHandle, download: &Download) -> Option<UiResult<()>> {
    let folder = Extra::of(download).outcome.extracted?;
    folder.is_dir().then(|| {
        app.opener()
            .open_path(folder.to_string_lossy(), None::<&str>)
            .map_err(UiError::internal)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defender_answers() {
        let kind = |code, text, there| judge(code, text, there).map_err(|p| p.kind);
        assert_eq!(kind(Some(0), "found no threats", true), Ok(()));
        assert_eq!(kind(Some(0), "", false), Err("threat".into()));
        let found = "Threat                  : Virus:DOS/EICAR_Test_File";
        assert_eq!(kind(Some(2), found, true), Err("threat".into()));
        let failed = "CmdTool: Failed with hr = 0x800106ba.";
        assert_eq!(kind(Some(2), failed, true), Err("scan_failed".into()));
        assert_eq!(kind(None, "", true), Err("scan_failed".into()));
    }

    #[test]
    fn extra_data_is_only_saved_if_there_is_any() {
        assert_eq!(Extra::default().to_json(), None);
        let extra = Extra {
            category: Some("music".into()),
            ..Extra::default()
        };
        let json = extra.to_json().unwrap();
        assert_eq!(serde_json::from_str::<Extra>(&json).unwrap(), extra);
        assert_eq!(
            serde_json::from_str::<Extra>("{}").unwrap(),
            Extra::default()
        );
    }
}

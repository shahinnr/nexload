//! Commands for queues, many links at once, and statistics.

use std::path::PathBuf;

use nexload_engine::platform::Date;
use nexload_engine::{AddDownload, DownloadId, Queue, QueueId, QueueSettings, Schedule, WhenDone};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::after::Extra;
use crate::backend::Backend;
use crate::commands::{Place, is_present};
use crate::error::{UiError, UiResult};
use crate::links;

/// Text files with links are small. Anything else was chosen by mistake.
const LARGEST_LIST: u64 = 10 << 20;
/// Servers to show in the statistics.
const TOP_HOSTS: u32 = 8;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueView {
    id: QueueId,
    running: bool,
    #[serde(flatten)]
    settings: QueueForm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueForm {
    /// Empty for the main queue.
    name: String,
    max_active: u32,
    /// Minutes after midnight.
    start: Option<u16>,
    stop: Option<u16>,
    /// Bit 0 is Monday.
    days: u8,
    when_done: String,
}

impl From<Queue> for QueueView {
    fn from(queue: Queue) -> Self {
        let settings = queue.settings;
        Self {
            id: queue.id,
            running: queue.running,
            settings: QueueForm {
                name: settings.name,
                max_active: settings.max_active,
                start: settings.schedule.start,
                stop: settings.schedule.stop,
                days: settings.schedule.days,
                when_done: settings.when_done.as_str().into(),
            },
        }
    }
}

impl QueueForm {
    fn into_engine(self) -> UiResult<QueueSettings> {
        Ok(QueueSettings {
            name: self.name.trim().into(),
            max_active: self.max_active,
            schedule: Schedule {
                start: self.start,
                stop: self.stop,
                days: self.days,
            },
            when_done: WhenDone::parse(&self.when_done)
                .ok_or_else(|| UiError::input("unknown action for a finished queue"))?,
        })
    }
}

#[tauri::command]
pub async fn add_queue(backend: State<'_, Backend>, queue: QueueForm) -> UiResult<QueueId> {
    Ok(backend.engine.add_queue(queue.into_engine()?).await?)
}

#[tauri::command]
pub async fn change_queue(
    backend: State<'_, Backend>,
    id: QueueId,
    queue: QueueForm,
) -> UiResult<()> {
    Ok(backend
        .engine
        .change_queue(id, queue.into_engine()?)
        .await?)
}

#[tauri::command]
pub async fn remove_queue(backend: State<'_, Backend>, id: QueueId) -> UiResult<()> {
    backend.engine.remove_queue(id).await?;
    for download in backend.engine.list().await? {
        backend.hub.touch(download.id);
    }
    Ok(())
}

#[tauri::command]
pub async fn run_queue(backend: State<'_, Backend>, id: QueueId, run: bool) -> UiResult<()> {
    let result = match run {
        true => backend.engine.start_queue(id).await,
        false => backend.engine.stop_queue(id).await,
    };
    Ok(result?)
}

#[tauri::command]
pub async fn set_queue(
    backend: State<'_, Backend>,
    ids: Vec<DownloadId>,
    queue: QueueId,
) -> UiResult<()> {
    for id in ids {
        backend.engine.set_queue(id, queue).await?;
        backend.hub.touch(id);
    }
    Ok(())
}

/// Moves waiting downloads to the front or the end. Among each other they keep their order.
#[tauri::command]
pub async fn set_place(
    backend: State<'_, Backend>,
    mut ids: Vec<DownloadId>,
    first: bool,
) -> UiResult<()> {
    if first {
        ids.reverse();
    }
    for id in ids {
        backend.engine.set_place(id, first).await?;
        backend.hub.touch(id);
    }
    Ok(())
}

#[tauri::command]
pub fn cancel_countdown(app: AppHandle, backend: State<'_, Backend>) {
    backend.power.cancel(&app);
}

#[tauri::command]
pub fn parse_links(text: String) -> UiResult<Vec<String>> {
    links::find(&text)
}

/// Lets the user choose a text file, and returns what is in it.
#[tauri::command]
pub async fn pick_link_file(window: WebviewWindow) -> UiResult<Option<String>> {
    let (send, chosen) = tokio::sync::oneshot::channel();
    let dialog = window.dialog().file().set_parent(&window);
    dialog.pick_file(move |file| {
        // Nobody is waiting any more if the window was closed.
        let _ = send.send(file);
    });
    let Some(file) = chosen.await.map_err(UiError::internal)? else {
        return Ok(None);
    };
    let path: PathBuf = file.into_path().map_err(UiError::internal)?;
    let disk = |e: std::io::Error| UiError::new("disk", e);
    if path.metadata().map_err(disk)?.len() > LARGEST_LIST {
        return Err(UiError::new("not_a_list", "the file is too large"));
    }
    let bytes = std::fs::read(&path).map_err(disk)?;
    Ok(Some(decode(&bytes)))
}

/// Notepad has saved text in all of these ways.
fn decode(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks().0.iter().map(|&b| read(b)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Existing {
    Skip,
    Rename,
    Overwrite,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    links: Vec<String>,
    #[serde(flatten)]
    place: Place,
    queue: Option<QueueId>,
    /// What to do about links that are in the list already.
    existing: Existing,
    start: bool,
}

#[derive(Default, Serialize)]
pub struct Added {
    added: usize,
    skipped: usize,
}

#[tauri::command]
pub async fn add_batch(backend: State<'_, Backend>, batch: Batch) -> UiResult<Added> {
    if batch.links.len() > links::MOST {
        return Err(UiError::new("too_many_links", "too many links"));
    }
    let settings = backend.settings();
    let (directory, sort) = batch.place.folder(&settings)?;
    let extra = Extra {
        category: batch.place.category,
        ..Extra::default()
    };
    let mut result = Added::default();
    for link in batch.links {
        let mut same = backend.engine.find_same(&link, None).await?;
        same.retain(is_present);
        if !same.is_empty() && batch.existing == Existing::Skip {
            result.skipped += 1;
            continue;
        }
        let request = AddDownload {
            url: link,
            directory: directory.clone(),
            sort,
            connections: settings.connections,
            queue: batch.queue,
            overwrite: batch.existing == Existing::Overwrite,
            extra: extra.to_json(),
            ..AddDownload::default()
        };
        let id = backend.engine.add(request).await?;
        if batch.existing == Existing::Overwrite {
            for old in same {
                backend.engine.cancel(old.id).await?;
            }
        }
        if batch.start {
            backend.engine.start(id).await?;
        }
        result.added += 1;
    }
    Ok(result)
}

/// Year, month and day in the usual calendar. The page translates them.
type Day = (u16, u16, u16);

#[derive(Serialize)]
pub struct StatisticsView {
    days: Vec<DayView>,
    /// Names and bytes.
    interfaces: Vec<(String, u64)>,
    hosts: Vec<(String, u64)>,
}

#[derive(Serialize)]
pub struct DayView {
    date: Day,
    bytes: u64,
    seconds: u64,
    peak: u64,
    saved: u64,
}

#[tauri::command]
pub async fn statistics(backend: State<'_, Backend>, since: Day) -> UiResult<StatisticsView> {
    let (year, month, day) = since;
    let since = Date { year, month, day };
    let found = backend.engine.statistics(since, TOP_HOSTS).await?;
    let days = found.days.into_iter().map(|(date, day)| DayView {
        date: (date.year, date.month, date.day),
        bytes: day.bytes,
        seconds: day.seconds,
        peak: day.peak,
        saved: day.saved,
    });
    Ok(StatisticsView {
        days: days.collect(),
        interfaces: found.interfaces,
        hosts: found.hosts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_files_of_all_kinds() {
        let text = "http://a/سلام\r\n";
        let units = || text.encode_utf16();
        let little: Vec<u8> = units().flat_map(u16::to_le_bytes).collect();
        let big: Vec<u8> = units().flat_map(u16::to_be_bytes).collect();
        for bytes in [
            text.as_bytes().to_vec(),
            [&[0xef, 0xbb, 0xbf], text.as_bytes()].concat(),
            [&[0xff, 0xfe], little.as_slice()].concat(),
            [&[0xfe, 0xff], big.as_slice()].concat(),
        ] {
            assert_eq!(decode(&bytes), text);
        }
    }
}

//! Downloads that are more than one file behind one address.
//!
//! A video stream, for example, has to be put together from hundreds of pieces by another
//! program. The engine does not know how. It stores a plan with the download, hands both
//! to a [`Runner`] when it is the download's turn, and takes care of everything around it:
//! queues, names, folders, progress, and what is left when the program ends.

use std::fmt;
use std::future::Future;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, watch};

use crate::coordinator::LiveSettings;
use crate::fetch::{Document, Fetcher, Piece, PiecesProgress, Trouble};
use crate::http::parse_url;
use crate::store::Store;
use crate::{
    Download, DownloadId, Error, ErrorKind, Event, FileInfo, Progress, Proxy, Result,
    SegmentProgress, filename,
};

/// How often the progress is saved.
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

pub type RunnerFuture<'a> = Pin<Box<dyn Future<Output = Result<PathBuf>> + Send + 'a>>;

/// Carries out plans. Set with [`crate::EngineConfig::runner`].
pub trait Runner: Send + Sync + fmt::Debug {
    /// Makes the file and returns where it is, which must be inside [`Task::folder`].
    ///
    /// When the user pauses the download, the future is dropped. The folder stays, and a
    /// later call can go on from what is there.
    fn run<'a>(&'a self, task: &'a Task) -> RunnerFuture<'a>;
}

/// How far a task is, in the runner's own words.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaskProgress {
    pub downloaded: u64,
    /// May be an estimate that still changes.
    pub total: Option<u64>,
    pub bytes_per_second: u64,
    pub connections: usize,
    pub segments: Vec<SegmentProgress>,
}

/// A download with a plan, whose turn it is.
pub struct Task {
    pub id: DownloadId,
    /// What the front end gave with the download.
    pub plan: String,
    /// With cookies and logins.
    pub headers: Vec<(String, String)>,
    /// For this download alone. Deleted when it is complete or cancelled.
    pub folder: PathBuf,
    pub(crate) fetcher: Fetcher,
    pub(crate) store: Store,
    pub(crate) events: broadcast::Sender<Event>,
    pub(crate) settings: watch::Receiver<LiveSettings>,
    pub(crate) saved: Mutex<Option<Instant>>,
}

impl fmt::Debug for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Plan and headers can hold secrets.
        f.debug_struct("Task")
            .field("id", &self.id)
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

impl Task {
    /// Reads a small file from the network, such as a list of pieces.
    pub async fn read(&self, url: &str, limit: usize) -> Result<Document> {
        self.fetcher.read(url, limit).await
    }

    /// Asks the server about a file.
    pub async fn probe(&self, url: &str) -> Result<FileInfo> {
        self.fetcher.probe(url).await
    }

    /// Fetches all pieces that are not there yet, with several connections.
    pub async fn fetch(
        &self,
        pieces: &[Piece],
        observe: impl FnMut(&PiecesProgress) + Send,
    ) -> Result<()> {
        let connections = self.settings.borrow().connections;
        self.fetcher.pieces(pieces, connections, observe).await
    }

    /// Tells everybody how far the task is. Call it about ten times per second.
    pub fn report(&self, progress: TaskProgress) {
        let due = {
            let mut saved = self
                .saved
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let due = saved.is_none_or(|at| at.elapsed() >= SAVE_INTERVAL);
            if due {
                *saved = Some(Instant::now());
            }
            due
        };
        if due {
            self.store
                .save_task_progress(self.id, progress.downloaded, progress.total);
        }
        let _ = self.events.send(Event::Progress(Progress {
            id: self.id,
            downloaded: progress.downloaded,
            total: progress.total,
            bytes_per_second: progress.bytes_per_second,
            connections: progress.connections,
            segments: progress.segments,
            playable: false,
            interfaces: Vec::new(),
        }));
    }

    /// All data is there and is being made into one file.
    pub fn assembling(&self) {
        let _ = self.events.send(Event::Assembling { id: self.id });
    }

    /// Something failed that the runner tries again.
    pub fn retrying(&self, delay: Duration, error: Error) {
        let _ = self.events.send(Event::Retrying {
            id: self.id,
            delay,
            error,
        });
    }

    /// Fails if fewer than this many bytes are free.
    pub fn check_space(&self, needed: u64) -> Result<()> {
        check_space(&self.fetcher, &self.folder, needed)
    }

    /// The lowest limit that applies to this download now, in bytes per second. For other
    /// programs that download on their own; what is fetched here obeys by itself.
    pub fn speed_limit(&self) -> Option<u64> {
        self.fetcher.limiters.iter().filter_map(|l| l.rate()).min()
    }

    /// The proxy that the settings ask for, for other programs.
    pub async fn proxy(&self, url: &str) -> Result<Option<Proxy>> {
        self.fetcher.http.proxy_for(&parse_url(url)?).await
    }

    /// The address other programs must send from, if the settings do not leave that to the
    /// system. Fails if no network may be used at all.
    pub fn source_address(&self) -> Result<Option<IpAddr>> {
        self.fetcher.source_address()
    }

    /// Counts what another program has received, for data caps and statistics.
    pub fn count(&self, host: &str, bytes: u64) {
        self.fetcher.count(host, bytes);
    }
}

impl Fetcher {
    pub async fn probe(&self, url: &str) -> Result<FileInfo> {
        let url = parse_url(url)?;
        let route = crate::http::Route {
            interface: self.network.selection()?.first(),
            ..Default::default()
        };
        let file = self.http.probe(&url, &self.headers, &route).await?.file;
        Ok(FileInfo {
            file_name: filename::choose(
                file.disposition.as_deref(),
                &file.url,
                file.content_type.as_deref(),
            ),
            url: file.url.into(),
            total: file.total,
            resumable: file.ranges,
            content_type: file.content_type,
        })
    }

    pub fn source_address(&self) -> Result<Option<IpAddr>> {
        let first = self.network.selection()?.first();
        Ok(first.and_then(|i| i.address()))
    }

    pub fn count(&self, host: &str, bytes: u64) {
        self.http.count_foreign(bytes);
        self.stats.add_host(host, bytes);
        let Ok(selection) = self.network.selection() else {
            return;
        };
        let address = selection.interfaces.first().and_then(|i| i.address());
        if let Some(counter) = address.and_then(|a| self.network.counter_for(a)) {
            counter.fetch_add(bytes, Ordering::Relaxed);
        }
    }
}

fn check_space(fetcher: &Fetcher, folder: &Path, needed: u64) -> Result<()> {
    let free = fetcher
        .config
        .platform
        .free_space(folder)
        .map_err(|e| Error::disk("cannot read the free disk space", &e))?;
    if free < needed {
        return Err(Error::new(
            ErrorKind::DiskFull,
            format!("{needed} bytes are needed but only {free} are free"),
        ));
    }
    Ok(())
}

/// Where a task keeps what it has so far: next to the finished file, so that nothing has
/// to be copied at the end. The name is short because some programs cannot handle long
/// paths.
pub(crate) fn work_folder(download: &Download) -> PathBuf {
    let name = format!(".{}-{}", crate::APP_NAME.to_lowercase(), download.id);
    download.directory.join(name)
}

/// Passes trouble on to whoever watches the download.
pub(crate) fn announce(
    events: broadcast::Sender<Event>,
    id: DownloadId,
) -> crate::fetch::OnTrouble {
    std::sync::Arc::new(move |trouble| {
        let _ = events.send(match trouble {
            Trouble::Offline => Event::WaitingForNetwork { id },
            Trouble::Retrying(delay, error) => Event::Retrying {
                id,
                delay,
                error: error.clone(),
            },
        });
    })
}

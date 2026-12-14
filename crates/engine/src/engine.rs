use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustls::pki_types::CertificateDer;
use tokio::sync::{Mutex, MutexGuard, broadcast, watch};
use tokio_util::sync::CancellationToken;

use crate::coordinator::LiveSettings;
use crate::http::{HttpClient, Validators, parse_headers, parse_url};
use crate::job::{Job, Outcome};
use crate::limits::{ConnectionBudget, SpeedLimiter};
use crate::platform::Platform;
use crate::proxy::ProxySetting;
use crate::store::Store;
use crate::{
    APP_NAME, Download, DownloadId, Error, ErrorKind, Event, Result, RetryPolicy, State, filename,
};

/// Most connections that can be allowed per host.
pub const MAX_CONNECTIONS: u32 = 32;

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// SQLite file holding all downloads. Created if missing.
    pub database: PathBuf,
    pub platform: Arc<dyn Platform>,
    /// Connections per download unless a download says otherwise. `None` finds the best
    /// number automatically.
    pub connections: Option<u32>,
    /// Where the automatic search starts on an unknown server.
    pub start_connections: u32,
    /// Most connections to one host, over all downloads.
    pub max_per_host: u32,
    /// Most connections over all downloads.
    pub max_total: u32,
    /// Initial speed limit for everything together, in bytes per second.
    pub speed_limit: Option<u64>,
    /// Segments are not divided into pieces smaller than this many bytes.
    pub min_segment: u64,
    /// Bytes each connection collects before writing them to disk.
    pub write_buffer: usize,
    /// How often progress is made safe against crashes and power loss.
    pub checkpoint_interval: Duration,
    pub connect_timeout: Duration,
    /// How long a connection may stay silent.
    pub read_timeout: Duration,
    pub retry: RetryPolicy,
    pub proxy: ProxySetting,
    pub user_agent: String,
    /// Certificates to trust in addition to those of the operating system.
    pub extra_roots: Vec<CertificateDer<'static>>,
}

impl EngineConfig {
    /// Default settings for the current operating system.
    #[cfg(windows)]
    pub fn new(database: impl Into<PathBuf>) -> Self {
        Self::with_platform(database, Arc::new(crate::platform::NativePlatform))
    }

    pub fn with_platform(database: impl Into<PathBuf>, platform: Arc<dyn Platform>) -> Self {
        Self {
            database: database.into(),
            platform,
            connections: None,
            start_connections: 4,
            max_per_host: 16,
            max_total: 64,
            speed_limit: None,
            min_segment: 1 << 20,
            write_buffer: 1 << 20,
            checkpoint_interval: Duration::from_secs(2),
            connect_timeout: Duration::from_secs(15),
            read_timeout: Duration::from_secs(30),
            retry: RetryPolicy::default(),
            proxy: ProxySetting::default(),
            user_agent: format!("{APP_NAME}/{}", env!("CARGO_PKG_VERSION")),
            extra_roots: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AddDownload {
    pub url: String,
    pub directory: PathBuf,
    /// Overrides the name suggested by the server.
    pub file_name: Option<String>,
    /// `None` uses the engine's default.
    pub connections: Option<u32>,
    /// Bytes per second for this download alone.
    pub speed_limit: Option<u64>,
    /// Extra request headers such as `Referer` or `Cookie`.
    ///
    /// Cookies and authorization are kept in memory only, not in the database.
    pub headers: Vec<(String, String)>,
}

/// What the server says about a file, before downloading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    pub url: String,
    pub file_name: String,
    pub total: Option<u64>,
    pub resumable: bool,
    pub content_type: Option<String>,
}

/// Handle to the download engine. Cloning it is cheap; all clones share one engine.
///
/// Must be used inside a Tokio runtime. Call [`Engine::shutdown`] before exiting to save
/// the latest progress. Without it, at most a few seconds of progress are lost.
#[derive(Debug, Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    config: Arc<EngineConfig>,
    store: Store,
    http: Arc<HttpClient>,
    events: broadcast::Sender<Event>,
    budget: Arc<ConnectionBudget>,
    speed_limit: Arc<SpeedLimiter>,
    /// Active downloads. Holding this lock prevents any download from starting or ending.
    running: Mutex<HashMap<DownloadId, Running>>,
    secrets: Mutex<HashMap<DownloadId, Vec<(String, String)>>>,
    closing: AtomicBool,
}

#[derive(Debug, Clone)]
struct Running {
    cancel: CancellationToken,
    /// Cancelled once the download has ended and its state is saved.
    ended: CancellationToken,
    settings: watch::Sender<LiveSettings>,
    speed_limit: Arc<SpeedLimiter>,
}

fn is_secret(header: &str) -> bool {
    header.eq_ignore_ascii_case("cookie") || header.eq_ignore_ascii_case("authorization")
}

fn check_connections(connections: Option<u32>) -> Result<Option<u32>> {
    if connections.is_none_or(|n| (1..=MAX_CONNECTIONS).contains(&n)) {
        Ok(connections)
    } else {
        Err(Error::new(
            ErrorKind::InvalidInput,
            format!("connections must be between 1 and {MAX_CONNECTIONS}"),
        ))
    }
}

impl Engine {
    pub async fn open(config: EngineConfig) -> Result<Self> {
        check_connections(config.connections)?;
        check_connections(Some(config.start_connections))?;
        check_connections(Some(config.max_per_host))?;
        let http = HttpClient::new(
            config.proxy.clone(),
            config.platform.clone(),
            &config.user_agent,
            config.connect_timeout,
            config.read_timeout,
            config.extra_roots.clone(),
        )?;
        let store = Store::open(&config.database).await?;
        Ok(Self {
            inner: Arc::new(Inner {
                budget: ConnectionBudget::new(config.max_total.max(1), config.max_per_host),
                speed_limit: SpeedLimiter::new(config.speed_limit),
                config: Arc::new(config),
                store,
                http: Arc::new(http),
                events: broadcast::channel(1024).0,
                running: Mutex::default(),
                secrets: Mutex::default(),
                closing: AtomicBool::new(false),
            }),
        })
    }

    /// Events from now on. A slow receiver misses old events instead of blocking.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// Asks the server about a file without downloading it.
    pub async fn probe(&self, url: &str, headers: &[(String, String)]) -> Result<FileInfo> {
        let url = parse_url(url)?;
        let headers = parse_headers(headers)?;
        let file = self.inner.http.probe(&url, &headers).await?.file;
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

    /// Adds a download without starting it.
    pub async fn add(&self, request: AddDownload) -> Result<DownloadId> {
        let inner = &self.inner;
        let url = parse_url(&request.url)?;
        parse_headers(&request.headers)?;
        let connections = check_connections(request.connections.or(inner.config.connections))?;
        let directory = std::path::absolute(&request.directory)
            .map_err(|e| Error::new(ErrorKind::InvalidInput, format!("invalid folder: {e}")))?;
        let (secret, public): (Vec<_>, Vec<_>) = request
            .headers
            .into_iter()
            .partition(|(name, _)| is_secret(name));
        let id = inner
            .store
            .add(
                url.into(),
                public,
                directory,
                request.file_name.as_deref().map(filename::sanitize),
                connections,
                request.speed_limit,
            )
            .await?;
        if !secret.is_empty() {
            inner.secrets.lock().await.insert(id, secret);
        }
        let _ = inner.events.send(Event::Added { id });
        Ok(id)
    }

    pub async fn get(&self, id: DownloadId) -> Result<Download> {
        self.inner.store.get(id).await
    }

    pub async fn list(&self) -> Result<Vec<Download>> {
        self.inner.store.list().await
    }

    /// Starts or resumes a download. Does nothing if it is already active.
    pub async fn start(&self, id: DownloadId) -> Result<()> {
        let mut running = self.inner.running.lock().await;
        self.start_locked(&mut running, id).await
    }

    async fn start_locked(
        &self,
        running: &mut HashMap<DownloadId, Running>,
        id: DownloadId,
    ) -> Result<()> {
        let inner = &self.inner;
        if inner.closing.load(Ordering::SeqCst) {
            return Err(Error::new(
                ErrorKind::InvalidState,
                "the engine is shutting down",
            ));
        }
        if running.contains_key(&id) {
            return Ok(());
        }
        let record = inner.store.get(id).await?;
        if record.state == State::Completed {
            return Err(Error::new(
                ErrorKind::InvalidState,
                "the download is already complete",
            ));
        }
        let mut headers = record.headers;
        if let Some(secret) = inner.secrets.lock().await.get(&id) {
            headers.extend(secret.iter().cloned());
        }
        let headers = parse_headers(&headers)?;
        inner.change_state(id, State::Active, None).await?;

        let (settings, live) = watch::channel(LiveSettings {
            connections: record.connections,
        });
        let speed_limit = SpeedLimiter::new(record.speed_limit);
        let handle = Running {
            cancel: CancellationToken::new(),
            ended: CancellationToken::new(),
            settings,
            speed_limit: speed_limit.clone(),
        };
        running.insert(id, handle.clone());
        let job = Job {
            id,
            store: inner.store.clone(),
            http: inner.http.clone(),
            config: inner.config.clone(),
            events: inner.events.clone(),
            headers,
            cancel: handle.cancel,
            settings: live,
            budget: inner.budget.clone(),
            limiters: vec![speed_limit, inner.speed_limit.clone()],
        };
        let inner = inner.clone();
        tokio::spawn(async move {
            // A separate task, so that even a crash ends in a visible, saved state.
            let result = match tokio::spawn(job.run()).await {
                Ok(result) => result,
                Err(crash) => Err(Error::new(
                    ErrorKind::InvalidState,
                    format!("the download task crashed: {crash}"),
                )),
            };
            let (state, error) = match result {
                Ok(Outcome::Completed) => (State::Completed, None),
                Ok(Outcome::Paused) => (State::Paused, None),
                Err(error) => {
                    tracing::error!(id, kind = error.kind.as_str(), %error, "download failed");
                    (State::Failed, Some(error))
                }
            };
            let mut running = inner.running.lock().await;
            if state == State::Completed {
                inner.secrets.lock().await.remove(&id);
            }
            if let Err(error) = inner.change_state(id, state, error).await {
                tracing::error!(id, %error, "cannot save the state of a download");
            }
            running.remove(&id);
            drop(running);
            handle.ended.cancel();
        });
        Ok(())
    }

    /// Stops a download, keeping its progress. Returns once the progress is saved.
    pub async fn pause(&self, id: DownloadId) -> Result<()> {
        drop(self.stop(id).await);
        // Reports unknown downloads.
        self.inner.store.get(id).await.map(drop)
    }

    /// Stops a download if it is active, and returns the lock that keeps it stopped.
    async fn stop(&self, id: DownloadId) -> MutexGuard<'_, HashMap<DownloadId, Running>> {
        loop {
            let running = self.inner.running.lock().await;
            let Some(handle) = running.get(&id).cloned() else {
                return running;
            };
            drop(running);
            handle.cancel.cancel();
            handle.ended.cancelled().await;
        }
    }

    /// Stops and forgets a download and deletes its partial data. A completed file is
    /// left alone.
    pub async fn cancel(&self, id: DownloadId) -> Result<()> {
        let _stopped = self.stop(id).await;
        let record = self.inner.store.get(id).await?;
        delete_partial_file(&record)?;
        self.inner.store.remove(id).await?;
        self.inner.secrets.lock().await.remove(&id);
        let _ = self.inner.events.send(Event::Removed { id });
        Ok(())
    }

    /// Throws away all progress and downloads the file again, for example because it
    /// changed on the server. A completed file is kept; the new one gets another name.
    pub async fn restart(&self, id: DownloadId) -> Result<()> {
        let mut running = self.stop(id).await;
        let mut record = self.inner.store.get(id).await?;
        delete_partial_file(&record)?;
        record.temp_name = None;
        record.total = None;
        record.resumable = None;
        record.validators = Validators::default();
        self.inner.store.save_prepared(&record, Vec::new()).await?;
        self.inner.change_state(id, State::Queued, None).await?;
        self.start_locked(&mut running, id).await
    }

    /// Limits the speed of one download in bytes per second, immediately if it is active.
    pub async fn set_speed_limit(&self, id: DownloadId, limit: Option<u64>) -> Result<()> {
        let running = self.inner.running.lock().await;
        self.inner.store.set_speed_limit(id, limit).await?;
        if let Some(handle) = running.get(&id) {
            handle.speed_limit.set_rate(limit);
        }
        Ok(())
    }

    /// Limits the speed of all downloads together, in bytes per second.
    pub fn set_global_speed_limit(&self, limit: Option<u64>) {
        self.inner.speed_limit.set_rate(limit);
    }

    /// Changes the number of connections, immediately if the download is active. `None`
    /// finds the best number automatically.
    pub async fn set_connections(&self, id: DownloadId, connections: Option<u32>) -> Result<()> {
        let connections = check_connections(connections)?;
        let running = self.inner.running.lock().await;
        self.inner.store.set_connections(id, connections).await?;
        if let Some(handle) = running.get(&id) {
            handle.settings.send_modify(|s| s.connections = connections);
        }
        Ok(())
    }

    /// Pauses everything and saves all progress. The engine cannot start downloads
    /// afterwards.
    pub async fn shutdown(&self) {
        self.inner.closing.store(true, Ordering::SeqCst);
        let handles: Vec<Running> = self.inner.running.lock().await.values().cloned().collect();
        for handle in &handles {
            handle.cancel.cancel();
        }
        for handle in &handles {
            handle.ended.cancelled().await;
        }
    }
}

impl Inner {
    async fn change_state(&self, id: DownloadId, state: State, error: Option<Error>) -> Result<()> {
        self.store.set_state(id, state, error.clone()).await?;
        tracing::info!(id, state = state.as_str(), "state changed");
        let _ = self.events.send(Event::StateChanged { id, state, error });
        Ok(())
    }
}

fn delete_partial_file(record: &Download) -> Result<()> {
    let Some(path) = record.temp_path() else {
        return Ok(());
    };
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(Error::disk("cannot delete the partial file", &e))
        }
        _ => Ok(()),
    }
}

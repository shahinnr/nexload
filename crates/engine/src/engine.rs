use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, Weak};
use std::time::Duration;

use rustls::pki_types::CertificateDer;
use tokio::sync::{Mutex, MutexGuard, broadcast, watch};
use tokio_util::sync::CancellationToken;

use crate::coordinator::LiveSettings;
use crate::dns::{CachedResolver, DnsSetting, HttpsResolver, Resolve, SystemResolver};
use crate::http::{HttpClient, Route, Validators, parse_headers, parse_url};
use crate::job::{Job, Outcome};
use crate::limits::{ConnectionBudget, SpeedLimiter};
use crate::network::Network;
use crate::platform::Platform;
use crate::proxy::ProxySetting;
use crate::smart::SmartLimiter;
use crate::source::Source;
use crate::store::{NewDownload, Store};
use crate::zip::{self, Located, Part, ZipEntry};
use crate::{
    APP_NAME, Checksum, Download, DownloadId, Error, ErrorKind, Event, InterfaceStatus,
    NetworkSettings, Result, RetryPolicy, SegmentProgress, State, filename,
};

/// How often the list of network interfaces is updated, in seconds.
const NETWORK_REFRESH: u64 = 5;
/// How often traffic counts are saved, in seconds.
const TRAFFIC_SAVE: u64 = 10;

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
    pub dns: DnsSetting,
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
            dns: DnsSetting::default(),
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
    /// More addresses of the same file. They do not get to see private headers.
    pub mirrors: Vec<String>,
    /// Verified when the download is complete.
    pub checksum: Option<Checksum>,
    /// Fetch the beginning first, so that videos can be watched while downloading.
    pub sequential: bool,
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
    network: Arc<Network>,
    events: broadcast::Sender<Event>,
    budget: Arc<ConnectionBudget>,
    speed_limit: Arc<SpeedLimiter>,
    /// Present while smart mode is on.
    smart: std::sync::Mutex<Option<Smart>>,
    smart_limit: Arc<SpeedLimiter>,
    /// Active downloads. Holding this lock prevents any download from starting or ending.
    running: Mutex<HashMap<DownloadId, Running>>,
    secrets: Mutex<HashMap<DownloadId, Vec<(String, String)>>>,
    closing: AtomicBool,
}

#[derive(Debug, Default)]
struct Smart {
    limiter: SmartLimiter,
    /// Bytes received by us and by the whole computer at the last look.
    before: Option<(u64, u64)>,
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
        let store = Store::open(&config.database).await?;
        let network = Arc::new(Network::new(config.platform.clone(), &store).await?);
        let http = HttpClient::new(&config, resolver(&config, &network)?, network.clone())?;
        let inner = Arc::new(Inner {
            budget: ConnectionBudget::new(config.max_total.max(1), config.max_per_host),
            speed_limit: SpeedLimiter::new(config.speed_limit),
            smart: std::sync::Mutex::default(),
            smart_limit: SpeedLimiter::new(None),
            config: Arc::new(config),
            store,
            http: Arc::new(http),
            network,
            events: broadcast::channel(1024).0,
            running: Mutex::default(),
            secrets: Mutex::default(),
            closing: AtomicBool::new(false),
        });
        tokio::spawn(keep_house(Arc::downgrade(&inner)));
        Ok(Self { inner })
    }

    /// Events from now on. A slow receiver misses old events instead of blocking.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// Asks the server about a file without downloading it.
    pub async fn probe(&self, url: &str, headers: &[(String, String)]) -> Result<FileInfo> {
        let url = parse_url(url)?;
        let headers = parse_headers(headers)?;
        let route = self.route()?;
        let file = self.inner.http.probe(&url, &headers, &route).await?.file;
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

    /// For requests outside of a download: obeys the rules for network interfaces.
    fn route(&self) -> Result<Route> {
        Ok(Route {
            interface: self.inner.network.selection()?.first(),
            ..Route::default()
        })
    }

    /// Lists the files in a ZIP archive, reading only its directory from the server.
    pub async fn zip_entries(
        &self,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<Vec<ZipEntry>> {
        Ok(self.read_zip(url, headers).await?.1)
    }

    async fn read_zip(
        &self,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<(Source, Vec<ZipEntry>)> {
        let url = parse_url(url)?;
        let headers = parse_headers(headers)?;
        let route = self.route()?;
        let file = self.inner.http.probe(&url, &headers, &route).await?.file;
        let Some(total) = file.total.filter(|_| file.ranges) else {
            return Err(Error::new(
                ErrorKind::InvalidArchive,
                "the server cannot deliver parts of the archive; download it completely",
            ));
        };
        let source = Source::new(self.inner.http.clone(), url, headers, &file, 0);
        let begin = total.saturating_sub(zip::TAIL);
        let tail = source.read(begin, total, &route).await?;
        let directory = match zip::find_directory(&tail, total)? {
            Located::Directory(directory) => directory,
            Located::Zip64At(offset) => {
                let record = source.read(offset, offset + 56, &route).await?;
                zip::read_zip64(&record, total)?
            }
        };
        let end = directory.offset + directory.length;
        let entries = if directory.offset >= begin {
            let from = (directory.offset - begin) as usize;
            zip::read_directory(&tail[from..(end - begin) as usize])?
        } else {
            zip::read_directory(&source.read(directory.offset, end, &route).await?)?
        };
        Ok((source, entries))
    }

    /// Adds one download for each of the named files in a ZIP archive, without fetching
    /// the rest of it. Folders inside the archive are kept. Nothing is started yet.
    ///
    /// `request.file_name` and `request.checksum` do not apply.
    pub async fn add_from_zip(
        &self,
        request: AddDownload,
        names: &[String],
    ) -> Result<Vec<DownloadId>> {
        let (source, entries) = self.read_zip(&request.url, &request.headers).await?;
        // Check everything first, so that a bad name does not leave half of them behind.
        let mut chosen = Vec::new();
        for name in names {
            let entry = entries.iter().find(|e| e.name == *name).ok_or_else(|| {
                Error::new(
                    ErrorKind::NotFound,
                    format!("the archive has no file {name:?}"),
                )
            })?;
            if entry.is_folder {
                continue;
            }
            let path = entry.safe_path().ok_or_else(|| {
                Error::new(ErrorKind::InvalidArchive, format!("unusable name {name:?}"))
            })?;
            chosen.push((path, Part::new(entry)?));
        }
        let mut ids = Vec::new();
        for (path, part) in chosen {
            let folder = path.parent().map(|p| request.directory.join(p));
            let file_name = path.file_name().and_then(|n| n.to_str()).map(str::to_owned);
            let request = AddDownload {
                directory: folder.unwrap_or_else(|| request.directory.clone()),
                file_name,
                checksum: None,
                ..request.clone()
            };
            ids.push(self.add_part(request, Some((part, &source))).await?);
        }
        Ok(ids)
    }

    /// Adds a download without starting it.
    pub async fn add(&self, request: AddDownload) -> Result<DownloadId> {
        self.add_part(request, None).await
    }

    async fn add_part(
        &self,
        request: AddDownload,
        part: Option<(Part, &Source)>,
    ) -> Result<DownloadId> {
        let inner = &self.inner;
        let url = parse_url(&request.url)?;
        for mirror in &request.mirrors {
            parse_url(mirror)?;
        }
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
            .add(NewDownload {
                url: url.into(),
                headers: public,
                directory,
                file_name: request.file_name.as_deref().map(filename::sanitize),
                connections,
                speed_limit: request.speed_limit,
                mirrors: request.mirrors,
                checksum: request.checksum,
                sequential: request.sequential,
                validators: part
                    .as_ref()
                    .map(|(_, source)| source.validators.clone())
                    .unwrap_or_default(),
                validated_host: part.as_ref().map(|(_, source)| source.host().to_owned()),
                part: part.map(|(part, _)| part),
            })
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
            sequential: record.sequential,
            mirrors: record.mirrors,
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
            network: inner.network.clone(),
            config: inner.config.clone(),
            events: inner.events.clone(),
            headers,
            cancel: handle.cancel,
            settings: live,
            budget: inner.budget.clone(),
            limiters: vec![
                speed_limit,
                inner.speed_limit.clone(),
                inner.smart_limit.clone(),
            ],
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
                // Nothing went wrong; the user's own rules say to stop here.
                Err(error)
                    if matches!(
                        error.kind,
                        ErrorKind::DataCapReached | ErrorKind::MeteredConnection
                    ) =>
                {
                    tracing::info!(id, %error, "paused by the network rules");
                    (State::Paused, Some(error))
                }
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
        if record.part.is_none() {
            record.validators = Validators::default();
            record.validated_host = None;
        }
        self.inner.store.save_prepared(&record, Vec::new()).await?;
        self.inner.change_state(id, State::Queued, None).await?;
        self.start_locked(&mut running, id).await
    }

    /// Gives a download whose link expired a new address for the same file, and continues
    /// it. Fails without changing anything if the new address has a different file.
    ///
    /// `headers` replace those given before, as cookies may have changed too.
    pub async fn refresh_link(
        &self,
        id: DownloadId,
        url: &str,
        headers: Vec<(String, String)>,
    ) -> Result<()> {
        let inner = &self.inner;
        let url = parse_url(url)?;
        let all = parse_headers(&headers)?;
        // Ask before stopping anything, as this can take a while.
        let remote = inner.http.probe(&url, &all, &self.route()?).await?.file;

        let mut running = self.stop(id).await;
        let mut record = inner.store.get(id).await?;
        if record.state == State::Completed {
            return Err(Error::new(
                ErrorKind::InvalidState,
                "the download is already complete",
            ));
        }
        let host = remote.url.host_str().unwrap_or_default().to_owned();
        if record.validated_host.as_deref() != Some(host.as_str()) {
            // Links often move between servers, whose ETags need not agree. The user says
            // it is the same file, so only a different size or date speaks against it.
            record.validated_host = Some(host.clone());
            record.validators.etag = None;
        }
        if !record.is_unchanged(&remote) {
            return Err(Error::new(
                ErrorKind::RemoteChanged,
                "the new link leads to a different file",
            ));
        }
        let (secret, public): (Vec<_>, Vec<_>) =
            headers.into_iter().partition(|(name, _)| is_secret(name));
        let (url, validators) = (url.into(), remote.validators);
        inner
            .store
            .set_address(id, url, &public, validators, host)
            .await?;
        inner.secrets.lock().await.insert(id, secret);
        self.start_locked(&mut running, id).await
    }

    /// Adds another address of the same file, immediately if the download is active.
    pub async fn add_mirror(&self, id: DownloadId, url: &str) -> Result<()> {
        parse_url(url)?;
        let running = self.inner.running.lock().await;
        let mut mirrors = self.inner.store.get(id).await?.mirrors;
        if mirrors.iter().any(|m| m == url) {
            return Ok(());
        }
        mirrors.push(url.to_owned());
        self.inner.store.set_mirrors(id, &mirrors).await?;
        if let Some(handle) = running.get(&id) {
            handle.settings.send_modify(|s| s.mirrors = mirrors);
        }
        Ok(())
    }

    /// Sets the checksum to verify at the end.
    pub async fn set_checksum(&self, id: DownloadId, checksum: Option<Checksum>) -> Result<()> {
        self.inner.store.set_checksum(id, checksum).await
    }

    /// Switches between fetching the beginning first and fetching everything at once.
    pub async fn set_sequential(&self, id: DownloadId, sequential: bool) -> Result<()> {
        let running = self.inner.running.lock().await;
        self.inner.store.set_sequential(id, sequential).await?;
        if let Some(handle) = running.get(&id) {
            handle.settings.send_modify(|s| s.sequential = sequential);
        }
        Ok(())
    }

    /// Changes the proxy and the DNS service. Open connections stay as they are; new ones,
    /// also those of active downloads, follow the new settings.
    pub fn set_route(&self, proxy: ProxySetting, dns: DnsSetting) -> Result<()> {
        let config = EngineConfig {
            proxy,
            dns,
            ..(*self.inner.config).clone()
        };
        let resolver = resolver(&config, &self.inner.network)?;
        self.inner.http.set_route(config.proxy, resolver);
        Ok(())
    }

    /// Changes the limits for connections over all downloads.
    pub fn set_connection_limits(&self, max_total: u32, max_per_host: u32) -> Result<()> {
        check_connections(Some(max_per_host))?;
        self.inner.budget.set_limits(max_total.max(1), max_per_host);
        Ok(())
    }

    /// Reads a value that a front end saved. The engine does not interpret these.
    pub async fn setting(&self, name: &str) -> Result<Option<String>> {
        self.inner.store.setting(name).await
    }

    /// Saves a value for a front end in the same database as the downloads.
    pub async fn save_setting(&self, name: &str, value: String) -> Result<()> {
        self.inner.store.save_setting(name, value).await
    }

    /// The parts of a file as last saved, for showing a download that is not active.
    pub async fn segments(&self, id: DownloadId) -> Result<Vec<SegmentProgress>> {
        self.inner.store.segments(id).await
    }

    /// Changes which network interfaces may be used and how much, also for downloads that
    /// are active.
    pub fn set_network(&self, settings: NetworkSettings) {
        self.inner.network.configure(settings);
    }

    /// The network interfaces and what they were used for. The preferred one is first.
    pub fn interfaces(&self) -> Vec<InterfaceStatus> {
        self.inner.network.status()
    }

    /// Makes downloads slow down while other programs use the network heavily.
    pub fn set_smart_mode(&self, on: bool) {
        let mut smart = self.inner.lock_smart();
        if on != smart.is_some() {
            *smart = on.then(Smart::default);
            self.inner.smart_limit.set_rate(None);
        }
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
        if let Err(error) = self.inner.network.save(&self.inner.store).await {
            tracing::error!(%error, "cannot save the traffic counts");
        }
    }
}

fn resolver(config: &EngineConfig, network: &Arc<Network>) -> Result<Arc<CachedResolver>> {
    let resolver: Arc<dyn Resolve> = match &config.dns {
        DnsSetting::System => Arc::new(SystemResolver),
        DnsSetting::Custom(resolver) => resolver.clone(),
        // The service itself has to be found first. With an IP address in its URL, as in
        // our list, that involves no other DNS.
        DnsSetting::Https(service) => {
            let system = Arc::new(CachedResolver::new(Arc::new(SystemResolver)));
            let client = HttpClient::new(config, system, network.clone())?;
            Arc::new(HttpsResolver::new(client, service)?)
        }
    };
    Ok(Arc::new(CachedResolver::new(resolver)))
}

/// Regular background work. Ends together with the engine.
async fn keep_house(inner: Weak<Inner>) {
    for second in 1u64.. {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Some(inner) = inner.upgrade() else {
            return;
        };
        if inner.closing.load(Ordering::SeqCst) {
            return;
        }
        inner.adjust_to_others().await;
        if second % NETWORK_REFRESH == 0 {
            let network = inner.network.clone();
            let refreshed = tokio::task::spawn_blocking(move || network.refresh());
            if let Err(error) = refreshed.await {
                tracing::error!(%error, "looking for network interfaces crashed");
            }
        }
        if second % TRAFFIC_SAVE == 0
            && let Err(error) = inner.network.save(&inner.store).await
        {
            tracing::error!(%error, "cannot save the traffic counts");
        }
    }
}

impl Inner {
    fn lock_smart(&self) -> std::sync::MutexGuard<'_, Option<Smart>> {
        self.smart.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One step of smart mode, once per second.
    async fn adjust_to_others(&self) {
        let idle = self.running.lock().await.is_empty();
        let mut guard = self.lock_smart();
        let Some(smart) = guard.as_mut() else {
            return;
        };
        let Some(total) = self.config.platform.received_bytes() else {
            return;
        };
        let ours = self.http.received();
        if idle {
            *smart = Smart::default();
        }
        let limit = match smart.before {
            Some((ours_before, total_before)) => smart.limiter.update(
                ours.saturating_sub(ours_before),
                // The sum shrinks when an adapter disappears.
                total.saturating_sub(total_before),
            ),
            None => None,
        };
        smart.before = Some((ours, total));
        self.smart_limit.set_rate(limit);
    }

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

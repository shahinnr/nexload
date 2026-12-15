//! Fetches whole documents and sets of small files.
//!
//! A video stream is a list of hundreds of files, each too small to divide. Here every
//! connection takes the next file as soon as it is done with the last one. Limits, proxies
//! and the choice of network are the same as for ordinary downloads.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use http_body_util::BodyExt;
use hyper::body::Body;
use hyper::header::{self, HeaderMap};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, sleep_until};
use url::Url;

use crate::adaptive::{Controller, Tuning};
use crate::engine::MAX_CONNECTIONS;
use crate::events::SpeedMeter;
use crate::http::{
    Connection, Fetch, HttpClient, Response, Route, Validators, check_response, parse_url, stalled,
};
use crate::job::{OFFLINE_INTERVAL, explain_refusal};
use crate::limits::{ConnectionBudget, Permit, SpeedLimiter};
use crate::network::Network;
use crate::retry::{Reaction, reaction};
use crate::stats::Collector;
use crate::{EngineConfig, Error, ErrorKind, Result};

const TICK: Duration = Duration::from_millis(100);
/// Received data counts against speed limits in pieces of at most this size.
const LIMITED_PIECE: usize = 16 * 1024;
const WRITE_BUFFER: usize = 1 << 20;
/// Ending of pieces that are not complete.
const UNFINISHED: &str = "part";

/// A small file, read into memory.
#[derive(Debug, Clone)]
pub struct Document {
    /// After redirects. Addresses inside the document are relative to this one.
    pub url: String,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// One of many files that belong together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub url: String,
    /// Only this part of the file, without the end.
    pub range: Option<(u64, u64)>,
    /// Where to save it. If this exists, the piece is complete and not fetched again.
    pub path: PathBuf,
}

/// How far a set of pieces is.
#[derive(Debug, Clone, Default)]
pub struct PiecesProgress {
    /// Bytes of complete pieces and of those on their way.
    pub downloaded: u64,
    pub bytes_per_second: u64,
    pub connections: usize,
    /// The sizes of complete pieces.
    pub done: Vec<Option<u64>>,
    /// Pieces on their way, with what has arrived and the size if the server told it.
    pub active: Vec<(usize, u64, Option<u64>)>,
}

/// What happened besides progress.
#[derive(Debug)]
pub(crate) enum Trouble<'a> {
    Offline,
    Retrying(Duration, &'a Error),
}

pub(crate) type OnTrouble = Arc<dyn Fn(Trouble<'_>) + Send + Sync>;

/// Makes requests that are not an ordinary download.
#[derive(Clone)]
pub(crate) struct Fetcher {
    pub http: Arc<HttpClient>,
    pub network: Arc<Network>,
    pub config: Arc<EngineConfig>,
    pub budget: Arc<ConnectionBudget>,
    pub limiters: Vec<Arc<SpeedLimiter>>,
    pub stats: Arc<Collector>,
    pub headers: HeaderMap,
    /// The address that cookies and passwords belong to.
    pub credentials_for: Url,
    pub trouble: OnTrouble,
}

/// A transfer in progress, as its connection and the loop in [`Fetcher::pieces`] see it.
#[derive(Default)]
struct Counter {
    received: AtomicU64,
    /// 0 while unknown.
    size: AtomicU64,
}

struct Delivered {
    index: usize,
    result: Result<u64>,
    connection: Option<Connection>,
}

struct Running {
    counter: Arc<Counter>,
    _permit: Permit,
}

impl Fetcher {
    fn route(&self) -> Result<Route> {
        Ok(Route {
            interface: self.network.selection()?.first(),
            ..Route::default()
        })
    }

    async fn open(
        &self,
        url: &Url,
        range: Option<(u64, u64)>,
        connection: Option<Connection>,
    ) -> Result<Response> {
        let route = self.route()?;
        let fetch = Fetch {
            url,
            credentials_for: &self.credentials_for,
            headers: &self.headers,
            range,
            if_range: None,
            route: &route,
        };
        let response = self.http.fetch(&fetch, connection).await?;
        check_response(&response.head, range, None, &Validators::default())?;
        Ok(response)
    }

    /// Reads a file of at most `limit` bytes, trying a few times.
    pub async fn read(&self, url: &str, limit: usize) -> Result<Document> {
        let url = parse_url(url)?;
        let mut failures = 0;
        loop {
            let error = match self.read_once(&url, limit).await {
                Ok(document) => return Ok(document),
                Err(error) => error,
            };
            failures += 1;
            let hopeless = matches!(reaction(&error), Reaction::Stop | Reaction::Refused);
            if hopeless || failures > self.config.retry.max_attempts.min(3) {
                return Err(error);
            }
            sleep(self.config.retry.delay(failures, error.retry_after)).await;
        }
    }

    async fn read_once(&self, url: &Url, limit: usize) -> Result<Document> {
        let mut response = self.open(url, None, None).await?;
        let mut body = Vec::new();
        while let Some(frame) = stalled(self.config.read_timeout, response.body.frame()).await? {
            let frame = frame.map_err(|e| Error::network("connection lost", &e))?;
            if let Some(data) = frame.data_ref() {
                body.extend_from_slice(data);
            }
            if body.len() > limit {
                return Err(Error::new(
                    ErrorKind::HttpStatus,
                    "the server sends far more than expected",
                ));
            }
        }
        Ok(Document {
            url: response.url.into(),
            content_type: response
                .head
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            body,
        })
    }

    /// Fetches all pieces that are not there yet. Dropping the future stops everything;
    /// complete pieces stay.
    ///
    /// `connections` is the number to use, or `None` to find the best one.
    pub async fn pieces(
        &self,
        pieces: &[Piece],
        connections: Option<u32>,
        mut observe: impl FnMut(&PiecesProgress) + Send,
    ) -> Result<()> {
        let urls: Vec<Url> = pieces
            .iter()
            .map(|piece| parse_url(&piece.url))
            .collect::<Result<_>>()?;
        let mut progress = PiecesProgress {
            done: vec![None; pieces.len()],
            ..PiecesProgress::default()
        };
        let mut complete = 0;
        let mut waiting = VecDeque::new();
        for (index, piece) in pieces.iter().enumerate() {
            match piece.path.metadata() {
                Ok(file) => {
                    progress.done[index] = Some(file.len());
                    complete += file.len();
                }
                Err(_) => waiting.push_back(index),
            }
        }

        let hosts = urls.iter().map(|u| u.host_str().unwrap_or_default());
        let hosts = hosts.collect::<std::collections::HashSet<_>>().len() as u32;
        let most = self.budget.max_per_host().saturating_mul(hosts.max(1));
        let mut controller = Controller::new(
            connections,
            self.config.start_connections,
            most.min(MAX_CONNECTIONS),
            Tuning::default(),
            std::time::Instant::now(),
        );
        let mut workers: JoinSet<Delivered> = JoinSet::new();
        let mut running: HashMap<usize, Running> = HashMap::new();
        let mut idle: Vec<Connection> = Vec::new();
        let mut speed = SpeedMeter::default();
        // Everything that arrived, also what had to be thrown away.
        let received = Arc::new(AtomicU64::new(0));
        let mut failures = 0;
        let mut pause: Option<Instant> = None;
        let mut tick = interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            let resting = pause.is_some_and(|until| until > Instant::now());
            while !resting && running.len() < controller.limit() as usize {
                let Some(&index) = waiting.front() else { break };
                let url = &urls[index];
                let host = url.host_str().unwrap_or_default();
                let Some(permit) = self.budget.acquire(host, running.is_empty()) else {
                    break;
                };
                waiting.pop_front();
                let connection = idle
                    .iter()
                    .position(|c| c.leads_to(url))
                    .map(|at| idle.swap_remove(at));
                let counter = Arc::new(Counter::default());
                running.insert(
                    index,
                    Running {
                        counter: counter.clone(),
                        _permit: permit,
                    },
                );
                let work = self.clone().deliver(
                    index,
                    url.clone(),
                    pieces[index].clone(),
                    connection,
                    counter,
                    received.clone(),
                );
                workers.spawn(work);
            }
            if running.is_empty() && waiting.is_empty() {
                progress.downloaded = complete;
                progress.connections = 0;
                progress.active.clear();
                observe(&progress);
                return Ok(());
            }

            tokio::select! {
                Some(joined) = workers.join_next() => {
                    let delivered = joined.map_err(|e| {
                        Error::new(ErrorKind::InvalidState, format!("a connection crashed: {e}"))
                    })?;
                    let index = delivered.index;
                    running.remove(&index);
                    let error = match delivered.result {
                        Ok(size) => {
                            complete += size;
                            progress.done[index] = Some(size);
                            failures = 0;
                            idle.extend(delivered.connection);
                            idle.truncate(MAX_CONNECTIONS as usize);
                            let host = urls[index].host_str().unwrap_or_default();
                            self.stats.add_host(host, size);
                            continue;
                        }
                        Err(error) => error,
                    };
                    waiting.push_front(index);
                    let delay = self.react(
                        &error, &mut failures, complete > 0, running.len() as u32, &mut controller,
                    )?;
                    pause = Some(Instant::now() + delay);
                }
                _ = tick.tick() => {
                    let now = std::time::Instant::now();
                    let total = received.load(Ordering::Relaxed);
                    progress.bytes_per_second = speed.update(now, total);
                    let limited = self.limiters.iter().any(|l| l.is_binding(now));
                    let busy = if limited { 0 } else { running.len() as u32 };
                    controller.update(now, total, busy);
                    progress.active = running
                        .iter()
                        .map(|(&index, r)| {
                            let size = r.counter.size.load(Ordering::Relaxed);
                            let arrived = r.counter.received.load(Ordering::Relaxed);
                            (index, arrived, (size > 0).then_some(size))
                        })
                        .collect();
                    progress.active.sort_unstable();
                    progress.connections = running.len();
                    progress.downloaded =
                        complete + progress.active.iter().map(|(_, n, _)| n).sum::<u64>();
                    observe(&progress);
                }
                () = sleep_until(pause.unwrap_or_else(Instant::now)), if resting => {}
            }
        }
    }

    /// Decides what a failed piece means: an error ends everything, otherwise it is tried
    /// again after the returned time.
    fn react(
        &self,
        error: &Error,
        failures: &mut u32,
        progressed: bool,
        others: u32,
        controller: &mut Controller,
    ) -> Result<Duration> {
        let network = matches!(
            error.kind,
            ErrorKind::Network | ErrorKind::Timeout | ErrorKind::Proxy
        );
        if network && !self.config.platform.is_online() {
            (self.trouble)(Trouble::Offline);
            return Ok(OFFLINE_INTERVAL);
        }
        match reaction(error) {
            Reaction::Stop => return Err(error.clone()),
            Reaction::Refused if progressed => return Err(explain_refusal(error.clone())),
            Reaction::Refused => return Err(error.clone()),
            Reaction::BackOff => controller.pushed_back(others, std::time::Instant::now()),
            Reaction::Retry => {}
        }
        *failures += 1;
        // Several connections usually fail together, which is one failure.
        if *failures > self.config.retry.max_attempts.saturating_mul(others + 1) {
            return Err(error.clone());
        }
        let delay = self
            .config
            .retry
            .delay(failures.div_ceil(others + 1), error.retry_after);
        tracing::warn!(%error, failures, ?delay, "a piece failed, will retry");
        (self.trouble)(Trouble::Retrying(delay, error));
        Ok(delay)
    }

    async fn deliver(
        self,
        index: usize,
        url: Url,
        piece: Piece,
        connection: Option<Connection>,
        counter: Arc<Counter>,
        received: Arc<AtomicU64>,
    ) -> Delivered {
        let mut usable = None;
        let result = self
            .save(&url, &piece, connection, &counter, &received, &mut usable)
            .await;
        Delivered {
            index,
            result,
            connection: usable,
        }
    }

    async fn save(
        &self,
        url: &Url,
        piece: &Piece,
        connection: Option<Connection>,
        counter: &Counter,
        received: &AtomicU64,
        usable: &mut Option<Connection>,
    ) -> Result<u64> {
        let response = self.open(url, piece.range, connection).await?;
        let mut limiters = self.limiters.clone();
        limiters.extend(response.connection.limiter.clone());
        let mut body = response.body;
        if let Some(size) = body.size_hint().exact() {
            counter.size.store(size, Ordering::Relaxed);
        }

        let unfinished = with_ending(&piece.path, UNFINISHED);
        let mut file = File::create(&unfinished)
            .map_err(|e| Error::disk("cannot create a part of the file", &e))?;
        let mut buffer = Vec::new();
        let mut size = 0;
        while let Some(frame) = stalled(self.config.read_timeout, body.frame()).await? {
            let frame = frame.map_err(|e| Error::network("connection lost", &e))?;
            let Some(data) = frame.data_ref() else {
                continue;
            };
            for part in data.chunks(LIMITED_PIECE) {
                for limiter in &limiters {
                    limiter.take(part.len()).await;
                }
                let bytes = part.len() as u64;
                size += bytes;
                counter.received.fetch_add(bytes, Ordering::Relaxed);
                received.fetch_add(bytes, Ordering::Relaxed);
            }
            buffer.extend_from_slice(data);
            if buffer.len() >= WRITE_BUFFER {
                file = write(file, std::mem::take(&mut buffer)).await?;
            }
        }
        if let Some((start, end)) = piece.range
            && size != end - start
        {
            return Err(Error::new(
                ErrorKind::Network,
                "the server ended the transfer early",
            ));
        }
        drop(write(file, buffer).await?);
        std::fs::rename(&unfinished, &piece.path)
            .map_err(|e| Error::disk("cannot keep a part of the file", &e))?;
        *usable = Some(response.connection);
        Ok(size)
    }
}

async fn write(mut file: File, data: Vec<u8>) -> Result<File> {
    let written = tokio::task::spawn_blocking(move || -> io::Result<File> {
        file.write_all(&data)?;
        Ok(file)
    });
    written
        .await
        .map_err(|e| Error::new(ErrorKind::InvalidState, format!("writing crashed: {e}")))?
        .map_err(|e| Error::disk("cannot write to the disk", &e))
}

fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(ending);
    name.into()
}

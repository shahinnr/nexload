//! Runs one download from start to finish.
//!
//! [`Job`] contacts the server and prepares the file. [`Coordinator`] then owns the
//! segment map, hands segments to connections and records what was written.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant as StdInstant};

use hyper::header::HeaderMap;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, sleep, sleep_until};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::events::SpeedMeter;
use crate::http::{Connection, HttpClient, Probe, RemoteFile, Response, parse_url, redact};
use crate::retry::{Reaction, reaction};
use crate::segment::SegmentMap;
use crate::store::{Download, Store};
use crate::worker::{Ended, Transfer, Worker, WorkerDone};
use crate::writer::{self, Command, Message};
use crate::{
    DownloadId, EngineConfig, Error, ErrorKind, Event, Progress, Result, SegmentProgress, filename,
    temp_suffix,
};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// How often to look for the network while the computer is offline.
const OFFLINE_INTERVAL: Duration = Duration::from_secs(3);

pub(crate) enum Outcome {
    Completed,
    Paused,
}

pub(crate) struct Job {
    pub id: DownloadId,
    pub store: Store,
    pub http: Arc<HttpClient>,
    pub config: Arc<EngineConfig>,
    pub events: broadcast::Sender<Event>,
    pub headers: HeaderMap,
    pub cancel: CancellationToken,
    pub connections: watch::Receiver<u32>,
}

impl Job {
    pub async fn run(self) -> Result<Outcome> {
        let mut record = self.store.get(self.id).await?;
        let url = parse_url(&record.url)?;
        let saved = self.store.segments(self.id).await?;

        let all_written = !saved.is_empty() && saved.iter().all(|s| s.written == s.end);
        if all_written {
            // The program ended after the last byte but before the download was finished.
            if record.temp_path().is_some_and(|p| p.is_file()) {
                return self.finish(record).await;
            }
            let size = record.path().and_then(|p| p.metadata().ok());
            if size.map(|m| m.len()) == record.total {
                return Ok(Outcome::Completed);
            }
        }

        let has_progress = saved.iter().any(|s| s.written > s.start);
        let Some(probe) = self.probe(&url, has_progress).await? else {
            return Ok(Outcome::Paused);
        };
        tracing::info!(
            id = self.id,
            url = redact(&probe.file.url),
            total = probe.file.total,
            ranges = probe.file.ranges,
            "server contacted"
        );
        let (file, map) = self.prepare(&mut record, saved, &probe.file).await?;
        let _ = self.events.send(Event::Prepared { id: self.id });

        match Coordinator::start(&self, &record, url, probe, file, map)
            .run()
            .await?
        {
            None => Ok(Outcome::Paused),
            Some(size) => {
                if record.total.is_none() {
                    record.total = Some(size);
                }
                let whole = SegmentProgress {
                    start: 0,
                    written: size,
                    end: size,
                    active: false,
                };
                self.store.save_prepared(&record, vec![whole]).await?;
                self.finish(record).await
            }
        }
    }

    /// Contacts the server, retrying as needed. Returns `None` if cancelled.
    async fn probe(&self, url: &Url, has_progress: bool) -> Result<Option<Probe>> {
        let mut failures = 0;
        loop {
            let result = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Ok(None),
                result = self.http.probe(url, &self.headers) => result,
            };
            let error = match result {
                Ok(probe) => return Ok(Some(probe)),
                Err(error) => error,
            };
            let delay = if self.is_offline(&error) {
                let _ = self.events.send(Event::WaitingForNetwork { id: self.id });
                OFFLINE_INTERVAL
            } else {
                failures += 1;
                let hopeless = matches!(reaction(&error), Reaction::Stop | Reaction::Refused);
                if hopeless || failures > self.config.retry.max_attempts {
                    return Err(if has_progress {
                        explain_refusal(error)
                    } else {
                        error
                    });
                }
                self.announce_retry(&error, failures)
            };
            tokio::select! {
                () = self.cancel.cancelled() => return Ok(None),
                () = sleep(delay) => {}
            }
        }
    }

    /// Whether a failure is explained by this computer being offline.
    fn is_offline(&self, error: &Error) -> bool {
        matches!(
            error.kind,
            ErrorKind::Network | ErrorKind::Timeout | ErrorKind::Proxy
        ) && !self.config.platform.is_online()
    }

    fn announce_retry(&self, error: &Error, failures: u32) -> Duration {
        let delay = self.config.retry.delay(failures, error.retry_after);
        tracing::warn!(id = self.id, %error, failures, ?delay, "will retry");
        let _ = self.events.send(Event::Retrying {
            id: self.id,
            delay,
            error: error.clone(),
        });
        delay
    }

    /// Opens the temporary file, continuing earlier progress if that is safe.
    async fn prepare(
        &self,
        record: &mut Download,
        saved: Vec<SegmentProgress>,
        remote: &RemoteFile,
    ) -> Result<(File, SegmentMap)> {
        let disk = |action: &str, e: io::Error| Error::disk(action, &e);
        let temp = record.temp_path().filter(|p| p.is_file());
        let written: u64 = saved.iter().map(|s| s.written - s.start).sum();

        if written > 0 {
            if record.total != remote.total || !record.validators.compatible(&remote.validators) {
                return Err(Error::new(
                    ErrorKind::RemoteChanged,
                    "the file on the server changed since the download was paused",
                ));
            }
            if let Some((temp, total)) = temp.as_ref().zip(remote.total)
                && remote.ranges
                && let Some(map) = SegmentMap::restore(total, &saved, self.config.min_segment)
            {
                let file = OpenOptions::new()
                    .write(true)
                    .open(temp)
                    .map_err(|e| disk("cannot open the partial file", e))?;
                let length = file
                    .metadata()
                    .map_err(|e| disk("cannot read the partial file", e))?
                    .len();
                if length == total {
                    self.check_space(&record.directory, total - written)?;
                    return Ok((file, map));
                }
            }
            tracing::warn!(id = self.id, "earlier progress is unusable, starting over");
            let _ = self.events.send(Event::Restarted { id: self.id });
        }

        let file = match temp {
            Some(temp) => OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(temp)
                .map_err(|e| disk("cannot open the partial file", e))?,
            None => self.create_file(record, remote)?,
        };
        record.total = remote.total;
        record.resumable = Some(remote.ranges);
        record.validators = remote.validators.clone();

        if let Some(total) = remote.total {
            self.check_space(&record.directory, total)?;
        }
        let map = match remote.total.filter(|_| remote.ranges) {
            Some(total) => {
                self.config
                    .platform
                    .allocate(&file, total)
                    .map_err(|e| disk("cannot reserve space for the file", e))?;
                let connections = *self.connections.borrow();
                SegmentMap::new(total, connections as usize, self.config.min_segment)
            }
            None => single_segment(remote.total),
        };
        // Progress of a download that cannot resume is worthless, so none is stored.
        let segments = if remote.ranges {
            map.progress()
        } else {
            Vec::new()
        };
        self.store.save_prepared(record, segments).await?;
        Ok((file, map))
    }

    fn check_space(&self, directory: &Path, needed: u64) -> Result<()> {
        let free = self
            .config
            .platform
            .free_space(directory)
            .map_err(|e| Error::disk("cannot read the free disk space", &e))?;
        if free < needed {
            return Err(Error::new(
                ErrorKind::DiskFull,
                format!("{needed} bytes are needed but only {free} are free"),
            ));
        }
        Ok(())
    }

    /// Picks an unused name and creates the temporary file, which also claims the name.
    fn create_file(&self, record: &mut Download, remote: &RemoteFile) -> Result<File> {
        let disk = |action: &str, e: io::Error| Error::disk(action, &e);
        let base = record.file_name.clone().unwrap_or_else(|| {
            filename::choose(
                remote.disposition.as_deref(),
                &remote.url,
                remote.content_type.as_deref(),
            )
        });
        std::fs::create_dir_all(&record.directory)
            .map_err(|e| disk("cannot create the folder", e))?;
        for number in 0..10_000 {
            let name = filename::numbered(&base, number);
            if record.directory.join(&name).exists() {
                continue;
            }
            let temp_name = format!("{name}{}", temp_suffix());
            let created = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(record.directory.join(&temp_name));
            match created {
                Ok(file) => {
                    record.file_name = Some(name);
                    record.temp_name = Some(temp_name);
                    return Ok(file);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(disk("cannot create the file", e)),
            }
        }
        Err(Error::new(ErrorKind::Disk, "no unused file name found"))
    }

    /// Gives the complete temporary file its final name.
    async fn finish(&self, record: Download) -> Result<Outcome> {
        let (Some(temp), Some(base)) = (record.temp_path(), record.file_name.as_ref()) else {
            return Err(Error::new(ErrorKind::InvalidState, "the file has no name"));
        };
        let platform = &self.config.platform;
        if let Err(error) = platform.mark_from_internet(&temp) {
            // FAT and exFAT cannot store the mark.
            tracing::warn!(id = self.id, %error, "cannot mark the file as downloaded");
        }
        for number in 0..10_000 {
            let name = filename::numbered(base, number);
            let target = record.directory.join(&name);
            if target.exists() {
                continue;
            }
            // Store the name first: after a crash in between, the file is still found.
            self.store.set_file_name(self.id, name).await?;
            match platform.rename_new(&temp, &target) {
                Ok(()) => return Ok(Outcome::Completed),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(Error::disk("cannot rename the finished file", &e)),
            }
        }
        Err(Error::new(ErrorKind::Disk, "no unused file name found"))
    }
}

/// A map for servers that only deliver whole files: one segment that is never split.
fn single_segment(total: Option<u64>) -> SegmentMap {
    SegmentMap::new(total.unwrap_or(u64::MAX), 1, u64::MAX)
}

/// A refusal after the download had been working usually means a temporary link ended.
fn explain_refusal(error: Error) -> Error {
    match error.status {
        Some(status @ (401 | 403 | 410)) => Error {
            kind: ErrorKind::LinkExpired,
            message: format!("the link no longer works (status {status})"),
            ..error
        },
        _ => error,
    }
}

/// A place for one connection.
struct Slot {
    state: SlotState,
    /// Consecutive failures without a single byte in between.
    failures: u32,
    /// Bytes the whole download had received at the first of those failures.
    received_then: u64,
}

enum SlotState {
    Idle,
    Busy(CancellationToken),
    /// Waiting to try again.
    Cooling(Instant),
    /// Given up, because the server accepts fewer connections.
    Retired,
}

impl Slot {
    fn new() -> Self {
        Self {
            state: SlotState::Idle,
            failures: 0,
            received_then: 0,
        }
    }

    fn is_busy(&self) -> bool {
        matches!(self.state, SlotState::Busy(_))
    }
}

struct Coordinator<'a> {
    job: &'a Job,
    transfer: Arc<Transfer>,
    map: SegmentMap,
    slots: Vec<Slot>,
    messages: mpsc::UnboundedReceiver<Message>,
    writer: tokio::task::JoinHandle<File>,
    workers: JoinSet<()>,
    idle_connections: Vec<Connection>,
    whole: Option<Response>,
    limit: watch::Receiver<u32>,
    speed: SpeedMeter,
    /// Set once a server without ranges has delivered the whole file.
    whole_done: bool,
    offline: bool,
    stopping: bool,
    failure: Option<Error>,
    write_failed: bool,
    /// Progress that becomes valid in the database once the running sync is done.
    checkpoint: Option<Vec<SegmentProgress>>,
    next_checkpoint: StdInstant,
}

impl<'a> Coordinator<'a> {
    fn start(
        job: &'a Job,
        record: &Download,
        source: Url,
        probe: Probe,
        file: File,
        map: SegmentMap,
    ) -> Self {
        let (sender, messages) = mpsc::unbounded_channel();
        // Only the writer holds the sender, so its death is noticed here.
        let (commands, writer) = writer::spawn(job.config.platform.clone(), file, sender);
        let transfer = Arc::new(Transfer {
            http: job.http.clone(),
            source,
            url: probe.file.url,
            headers: job.headers.clone(),
            total: record.total,
            validators: record.validators.clone(),
            ranges: probe.file.ranges,
            write_buffer: job.config.write_buffer,
            read_timeout: job.config.read_timeout,
            commands,
            received: AtomicU64::new(0),
        });
        Self {
            job,
            transfer,
            map,
            slots: Vec::new(),
            messages,
            writer,
            workers: JoinSet::new(),
            idle_connections: probe.connection.into_iter().collect(),
            whole: probe.whole,
            limit: job.connections.clone(),
            speed: SpeedMeter::default(),
            whole_done: false,
            offline: false,
            stopping: false,
            failure: None,
            write_failed: false,
            checkpoint: None,
            next_checkpoint: StdInstant::now() + job.config.checkpoint_interval,
        }
    }

    /// Downloads until done, cancelled or failed. All progress is saved in every case.
    ///
    /// Returns the size of the complete file, or `None` if cancelled.
    async fn run(mut self) -> Result<Option<u64>> {
        self.apply_limit();
        let mut ticks = tokio::time::interval(PROGRESS_INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            if !self.stopping && !self.is_complete() {
                self.assign_work();
            }
            let busy = self.slots.iter().any(Slot::is_busy);
            if !busy && (self.stopping || self.is_complete()) {
                break;
            }
            let wake_at = self.next_retry();
            if !busy && wake_at.is_none() {
                // Cannot happen by design; better an error than a download that hangs.
                self.failure = Some(Error::new(
                    ErrorKind::InvalidState,
                    "no connection can continue the download",
                ));
                break;
            }
            let canceled = self.job.cancel.clone();
            tokio::select! {
                () = canceled.cancelled(), if !self.stopping => self.stop(),
                Ok(()) = self.limit.changed(), if !self.stopping => self.apply_limit(),
                message = self.messages.recv() => match message {
                    Some(message) => self.handle(message).await,
                    None => {
                        self.write_failed = true;
                        self.fail(Error::new(ErrorKind::Disk, "the file writer stopped"));
                        break;
                    }
                },
                Some(Err(error)) = self.workers.join_next() => {
                    // A crashed connection never reports back, so do not wait for it.
                    self.fail(Error::new(
                        ErrorKind::InvalidState,
                        format!("a connection task crashed: {error}"),
                    ));
                    break;
                }
                _ = ticks.tick() => self.tick(),
                () = sleep_until(wake_at.unwrap_or_else(Instant::now)), if wake_at.is_some() => {}
            }
        }
        self.conclude().await
    }

    fn is_complete(&self) -> bool {
        if self.transfer.ranges {
            self.map.is_complete()
        } else {
            self.whole_done || self.transfer.total == Some(0)
        }
    }

    /// Gives every free slot something to do.
    fn assign_work(&mut self) {
        let now = Instant::now();
        for index in 0..self.slots.len().min(self.allowed()) {
            let free = match self.slots[index].state {
                SlotState::Idle => true,
                SlotState::Cooling(until) => until <= now,
                SlotState::Busy(_) | SlotState::Retired => false,
            };
            if !free {
                continue;
            }
            let Some(lease) = self.map.lease() else {
                // Nothing left to take over. A failed slot need not try again.
                self.slots[index].state = SlotState::Idle;
                continue;
            };
            tracing::debug!(
                id = self.job.id,
                slot = index,
                start = lease.start,
                end = lease.end(),
                "segment assigned"
            );
            let stop = CancellationToken::new();
            self.slots[index].state = SlotState::Busy(stop.clone());
            let worker = Worker {
                transfer: self.transfer.clone(),
                slot: index,
                lease,
                connection: self.idle_connections.pop(),
                whole: self.whole.take(),
                stop,
            };
            self.workers.spawn(worker.run());
        }
    }

    fn allowed(&self) -> usize {
        if self.transfer.ranges {
            *self.limit.borrow() as usize
        } else {
            1
        }
    }

    /// Adapts to a changed number of connections.
    fn apply_limit(&mut self) {
        self.limit.mark_unchanged();
        let allowed = self.allowed();
        while self.slots.len() < allowed {
            self.slots.push(Slot::new());
        }
        for (index, slot) in self.slots.iter_mut().enumerate() {
            match &slot.state {
                SlotState::Busy(stop) if index >= allowed => stop.cancel(),
                SlotState::Busy(_) => {}
                // An explicit change is a reason to try again everywhere.
                _ => *slot = Slot::new(),
            }
        }
    }

    /// When the next waiting slot may try again.
    fn next_retry(&self) -> Option<Instant> {
        if self.stopping {
            return None;
        }
        self.slots
            .iter()
            .take(self.allowed())
            .filter_map(|slot| match slot.state {
                SlotState::Cooling(until) => Some(until),
                _ => None,
            })
            .min()
    }

    fn stop(&mut self) {
        self.stopping = true;
        for slot in &self.slots {
            if let SlotState::Busy(stop) = &slot.state {
                stop.cancel();
            }
        }
    }

    fn fail(&mut self, error: Error) {
        self.failure.get_or_insert(error);
        self.stop();
    }

    async fn handle(&mut self, message: Message) {
        match message {
            Message::Written {
                segment,
                offset,
                len,
            } => {
                self.offline = false;
                self.map.written(segment, offset, len);
            }
            Message::Synced { took } => {
                if let Some(segments) = self.checkpoint.take() {
                    self.save(segments).await;
                }
                // On slow disks, keep the time spent syncing below about ten percent.
                let pause = self.job.config.checkpoint_interval.max(took * 10);
                self.next_checkpoint = StdInstant::now() + pause.min(Duration::from_secs(30));
            }
            Message::WriteFailed(error) => {
                self.write_failed = true;
                self.fail(error);
            }
            Message::WorkerDone(done) => self.worker_done(done),
        }
    }

    async fn save(&mut self, segments: Vec<SegmentProgress>) {
        if let Err(error) = self.job.store.save_segments(self.job.id, segments).await {
            self.fail(error);
        }
    }

    fn worker_done(&mut self, done: WorkerDone) {
        self.map.release(done.segment);
        self.idle_connections.extend(done.connection);
        let slot = &mut self.slots[done.slot];
        slot.state = SlotState::Idle;
        if done.progressed {
            slot.failures = 0;
        }
        match done.ended {
            Ended::Finished => self.whole_done = !self.transfer.ranges,
            Ended::Stopped => {}
            Ended::Failed(error) => {
                if !self.transfer.ranges && !self.stopping {
                    // The server can only start from the beginning.
                    self.map = single_segment(self.transfer.total);
                }
                if !self.stopping {
                    self.connection_failed(done.slot, error);
                }
            }
        }
    }

    fn connection_failed(&mut self, index: usize, error: Error) {
        let now = Instant::now();
        if self.job.is_offline(&error) {
            if !self.offline {
                tracing::warn!(id = self.job.id, %error, "waiting for the network");
                let _ = self
                    .job
                    .events
                    .send(Event::WaitingForNetwork { id: self.job.id });
            }
            self.offline = true;
            self.slots[index].state = SlotState::Cooling(now + OFFLINE_INTERVAL);
            return;
        }

        let others_busy = self.slots.iter().any(Slot::is_busy);
        match reaction(&error) {
            Reaction::Stop => return self.fail(error),
            Reaction::Refused | Reaction::BackOff if others_busy => {
                tracing::warn!(id = self.job.id, %error, "using one connection less");
                self.slots[index].state = SlotState::Retired;
                return;
            }
            Reaction::Refused => return self.fail(explain_refusal(error)),
            Reaction::BackOff => {
                // Come back with this connection alone.
                for slot in &mut self.slots {
                    if matches!(slot.state, SlotState::Idle) {
                        slot.state = SlotState::Retired;
                    }
                }
            }
            Reaction::Retry => {}
        }

        let received = self.transfer.received.load(Ordering::Relaxed);
        let others_left = self
            .slots
            .iter()
            .enumerate()
            .any(|(i, s)| i != index && !matches!(s.state, SlotState::Retired));
        let slot = &mut self.slots[index];
        slot.failures += 1;
        if slot.failures == 1 {
            slot.received_then = received;
        }
        if slot.failures > self.job.config.retry.max_attempts {
            if others_left && received > slot.received_then {
                tracing::warn!(id = self.job.id, %error, "giving up on one connection");
                slot.state = SlotState::Retired;
            } else {
                self.fail(error);
            }
            return;
        }
        let delay = self.job.announce_retry(&error, slot.failures);
        slot.state = SlotState::Cooling(now + delay);
    }

    fn tick(&mut self) {
        self.report_progress();
        let due = StdInstant::now() >= self.next_checkpoint;
        if due && self.transfer.ranges && self.checkpoint.is_none() && !self.stopping {
            // The snapshot holds only bytes written before the sync. If the queue is
            // full, the next tick tries again.
            let snapshot = self.map.progress();
            if self.transfer.commands.try_send(Command::Sync).is_ok() {
                self.checkpoint = Some(snapshot);
            }
        }
    }

    fn report_progress(&mut self) {
        let received = self.transfer.received.load(Ordering::Relaxed);
        let _ = self.job.events.send(Event::Progress(Progress {
            id: self.job.id,
            downloaded: self.map.bytes_written(),
            total: self.transfer.total,
            bytes_per_second: self.speed.update(StdInstant::now(), received),
            connections: self.slots.iter().filter(|s| s.is_busy()).count(),
            segments: if self.transfer.ranges {
                self.map.progress()
            } else {
                Vec::new()
            },
        }));
    }

    /// Makes all progress durable and shuts the writer down.
    async fn conclude(mut self) -> Result<Option<u64>> {
        self.report_progress();
        let complete = self.is_complete();
        if !self.write_failed {
            // Fails only if the writer is gone, and then `recv` below returns `None`.
            let _ = self.transfer.commands.send(Command::Sync).await;
            // An earlier sync may still be running; ours is the last one.
            let mut outstanding = 1 + u32::from(self.checkpoint.take().is_some());
            while outstanding > 0 {
                match self.messages.recv().await {
                    Some(Message::Synced { .. }) => outstanding -= 1,
                    Some(Message::Written {
                        segment,
                        offset,
                        len,
                    }) => {
                        self.map.written(segment, offset, len);
                    }
                    Some(Message::WorkerDone(_)) => {}
                    Some(Message::WriteFailed(error)) => {
                        self.write_failed = true;
                        self.failure.get_or_insert(error);
                        break;
                    }
                    None => {
                        self.write_failed = true;
                        self.failure
                            .get_or_insert(Error::new(ErrorKind::Disk, "the file writer stopped"));
                        break;
                    }
                }
            }
        }
        if !self.write_failed && self.transfer.ranges {
            self.save(self.map.progress()).await;
        }

        // Ends the writer by dropping every command sender, then waits for it so that the
        // file is closed before anyone renames or deletes it.
        let size = self.map.bytes_written();
        self.workers.shutdown().await;
        let Self {
            transfer,
            writer,
            failure,
            ..
        } = self;
        let ranges = transfer.ranges;
        drop(transfer);
        let file = writer
            .await
            .map_err(|e| Error::new(ErrorKind::Disk, format!("the file writer crashed: {e}")))?;
        if let Some(error) = failure {
            return Err(error);
        }
        if !complete {
            return Ok(None);
        }
        if !ranges {
            // An earlier, longer attempt may have left data behind.
            file.set_len(size)
                .and_then(|()| file.sync_all())
                .map_err(|e| Error::disk("cannot complete the file", &e))?;
        }
        Ok(Some(size))
    }
}

//! Runs one download from start to finish.
//!
//! [`Job`] contacts the server, prepares the file and gives it its final name. The actual
//! transfer in between is the work of the [`Coordinator`].

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hyper::header::HeaderMap;
use tokio::sync::{broadcast, watch};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::coordinator::{Coordinator, LiveSettings};
use crate::http::{HttpClient, Probe, RemoteFile, parse_url, redact};
use crate::limits::{ConnectionBudget, SpeedLimiter};
use crate::retry::{Reaction, reaction};
use crate::segment::SegmentMap;
use crate::store::{Download, Store};
use crate::{
    DownloadId, EngineConfig, Error, ErrorKind, Event, Result, SegmentProgress, filename,
    temp_suffix,
};

/// How often to look for the network while the computer is offline.
pub(crate) const OFFLINE_INTERVAL: Duration = Duration::from_secs(3);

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
    pub settings: watch::Receiver<LiveSettings>,
    pub budget: Arc<ConnectionBudget>,
    pub limiters: Vec<Arc<SpeedLimiter>>,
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
        let host = probe.file.url.host_str().unwrap_or_default();
        let start = match self.store.known_host(host).await? {
            Some(best) => best,
            None => self.config.start_connections,
        };
        let pieces = self.settings.borrow().connections.unwrap_or(start);
        let (file, map) = self
            .prepare(&mut record, saved, &probe.file, pieces)
            .await?;
        let _ = self.events.send(Event::Prepared { id: self.id });

        match Coordinator::start(&self, &record, url, probe, file, map, start)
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
    pub fn is_offline(&self, error: &Error) -> bool {
        matches!(
            error.kind,
            ErrorKind::Network | ErrorKind::Timeout | ErrorKind::Proxy
        ) && !self.config.platform.is_online()
    }

    pub fn announce_retry(&self, error: &Error, failures: u32) -> Duration {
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
        pieces: u32,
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
                && let Some(map) = SegmentMap::restore(total, &saved)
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
                SegmentMap::new(total, pieces as usize, self.config.min_segment)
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
pub(crate) fn single_segment(total: Option<u64>) -> SegmentMap {
    SegmentMap::new(total.unwrap_or(u64::MAX), 1, u64::MAX)
}

/// A refusal after the download had been working usually means a temporary link ended.
pub(crate) fn explain_refusal(error: Error) -> Error {
    match error.status {
        Some(status @ (401 | 403 | 410)) => Error {
            kind: ErrorKind::LinkExpired,
            message: format!("the link no longer works (status {status})"),
            ..error
        },
        _ => error,
    }
}

//! Runs one download from start to finish.
//!
//! [`Job`] contacts the server, prepares the file and gives it its final name. The actual
//! transfer in between is the work of the [`Coordinator`].

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyper::header::HeaderMap;
use tokio::sync::{broadcast, watch};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::coordinator::{Coordinator, LiveSettings};
use crate::engine::FolderRule;
use crate::fetch::Fetcher;
use crate::http::{HttpClient, Probe, RemoteFile, Route, parse_url, redact};
use crate::limits::{ConnectionBudget, SpeedLimiter};
use crate::network::Network;
use crate::retry::{Reaction, reaction};
use crate::segment::SegmentMap;
use crate::source::{Source, headers_for_mirror};
use crate::stats::Collector;
use crate::store::{Download, Store};
use crate::task::{self, Task};
use crate::zip;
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
    pub network: Arc<Network>,
    pub config: Arc<EngineConfig>,
    pub events: broadcast::Sender<Event>,
    /// What `headers` were made from.
    pub given_headers: Vec<(String, String)>,
    pub headers: HeaderMap,
    pub cancel: CancellationToken,
    pub settings: watch::Receiver<LiveSettings>,
    pub budget: Arc<ConnectionBudget>,
    pub limiters: Vec<Arc<SpeedLimiter>>,
    pub folders: Arc<[FolderRule]>,
    pub stats: Arc<Collector>,
}

/// The first address that answered.
pub(crate) struct Contact {
    pub source: Arc<Source>,
    /// As the user wrote it.
    pub address: String,
    pub probe: Probe,
}

impl Job {
    pub async fn run(self) -> Result<Outcome> {
        let mut record = self.store.get(self.id).await?;
        let saved = self.store.segments(self.id).await?;
        if record.plan.is_some() {
            return self.run_plan(record, &saved).await;
        }

        let all_written = !saved.is_empty() && saved.iter().all(|s| s.written == s.end);
        if all_written {
            // The program ended after the last byte but before the download was finished.
            if record.temp_path().is_some_and(|p| p.is_file()) {
                return self.finish(record).await;
            }
            let size = record.path().and_then(|p| p.metadata().ok());
            let expected = record.part.as_ref().map(|p| p.size).or(record.total);
            if size.map(|m| m.len()) == expected {
                return Ok(Outcome::Completed);
            }
        }

        let has_progress = saved.iter().any(|s| s.written > s.start);
        let Some(contact) = self.contact(&record, has_progress).await? else {
            return Ok(Outcome::Paused);
        };
        let remote = &contact.probe.file;
        tracing::info!(
            id = self.id,
            url = redact(&remote.url),
            total = remote.total,
            ranges = remote.ranges,
            "server contacted"
        );
        let known = self.store.known_host(contact.source.host()).await?;
        let start = known.connections.unwrap_or(self.config.start_connections);
        let settings = self.settings.borrow().clone();
        let pieces = if settings.sequential {
            1
        } else {
            settings.connections.unwrap_or(start)
        };
        let (file, map) = self.prepare(&mut record, saved, &contact, pieces).await?;
        let _ = self.events.send(Event::Prepared { id: self.id });

        match Coordinator::start(&self, &record, contact, file, map, start, known)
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

    /// Lets the runner make the file, then treats it like any other.
    async fn run_plan(&self, mut record: Download, saved: &[SegmentProgress]) -> Result<Outcome> {
        let folder = task::work_folder(&record);
        if let [whole] = saved
            && whole.written == whole.end
        {
            // The program ended after the file was made but before it got its name.
            let has_size = |path: Option<PathBuf>| {
                let size = path.and_then(|p| p.metadata().ok()).map(|m| m.len());
                size == Some(whole.end)
            };
            if has_size(record.temp_path()) {
                return self.finish(record).await;
            }
            if has_size(record.path()) {
                return Ok(Outcome::Completed);
            }
        }
        let Some(runner) = &self.config.runner else {
            return Err(Error::new(
                ErrorKind::InvalidState,
                "nobody here can carry out this download",
            ));
        };
        let has_place = record.temp_path().is_some_and(|p| p.is_file());
        if !has_place {
            let name = record.file_name.clone();
            self.create_file(&mut record, name.unwrap_or_else(|| "video.mp4".into()))?;
            record.resumable = Some(true);
            self.store.save_prepared(&record, saved.to_vec()).await?;
        }
        std::fs::create_dir_all(&folder)
            .map_err(|e| Error::disk("cannot create the folder", &e))?;
        let _ = self.events.send(Event::Prepared { id: self.id });

        let task = Task {
            id: self.id,
            plan: record.plan.clone().unwrap_or_default(),
            headers: self.given_headers.clone(),
            folder: folder.clone(),
            fetcher: Fetcher {
                http: self.http.clone(),
                network: self.network.clone(),
                config: self.config.clone(),
                budget: self.budget.clone(),
                limiters: self.limiters.clone(),
                stats: self.stats.clone(),
                headers: self.headers.clone(),
                credentials_for: parse_url(&record.url)?,
                trouble: task::announce(self.events.clone(), self.id),
            },
            store: self.store.clone(),
            events: self.events.clone(),
            settings: self.settings.clone(),
            saved: Mutex::default(),
        };
        let made = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Ok(Outcome::Paused),
            made = runner.run(&task) => made?,
        };

        let temp = record.temp_path().unwrap_or_default();
        let size = made
            .metadata()
            .map_err(|e| Error::disk("cannot read the finished file", &e))?
            .len();
        record.total = Some(size);
        let whole = SegmentProgress {
            start: 0,
            written: size,
            end: size,
            active: false,
        };
        // The order matters if the program ends in between: without the right file at
        // `temp`, the runner is asked again and finds its pieces.
        std::fs::rename(&made, &temp)
            .map_err(|e| Error::disk("cannot move the finished file", &e))?;
        self.store.save_prepared(&record, vec![whole]).await?;
        if let Err(error) = std::fs::remove_dir_all(&folder) {
            tracing::warn!(id = self.id, %error, "cannot delete the pieces");
        }
        self.finish(record).await
    }

    /// Finds the first address that works. Returns `None` if cancelled.
    async fn contact(&self, record: &Download, has_progress: bool) -> Result<Option<Contact>> {
        let original = parse_url(&record.url)?;
        let mut failure = None;
        for address in std::iter::once(&record.url).chain(&record.mirrors) {
            let url = parse_url(address)?;
            let headers = headers_for_mirror(&self.headers, &original, &url);
            let error = match self.probe(&url, &headers, has_progress).await {
                Ok(None) => return Ok(None),
                Ok(Some(probe)) => {
                    match self.open_source(record, url, headers, &probe.file).await {
                        Ok(source) => {
                            return Ok(Some(Contact {
                                source: Arc::new(source),
                                address: address.clone(),
                                probe,
                            }));
                        }
                        Err(error) => error,
                    }
                }
                Err(error) => error,
            };
            if matches!(
                error.kind,
                ErrorKind::DataCapReached | ErrorKind::MeteredConnection
            ) {
                return Err(error);
            }
            if !record.mirrors.is_empty() {
                tracing::warn!(id = self.id, %error, "an address does not work");
            }
            // The original address matters most to the user.
            failure.get_or_insert(error);
        }
        Err(failure.unwrap_or_else(|| Error::new(ErrorKind::InvalidUrl, "no address")))
    }

    /// Finds where our data starts, which takes another request for archives.
    async fn open_source(
        &self,
        record: &Download,
        given: Url,
        headers: HeaderMap,
        file: &RemoteFile,
    ) -> Result<Source> {
        let source = Source::new(self.http.clone(), given, headers, file, 0);
        let Some(part) = &record.part else {
            return Ok(source);
        };
        if !file.ranges {
            return Err(Error::new(
                ErrorKind::InvalidArchive,
                "the server cannot deliver parts of the archive any more",
            ));
        }
        let end = part.offset + zip::LOCAL_LENGTH;
        let route = self.first_route()?;
        let header = source.read(part.offset, end, &route).await?;
        Ok(Source {
            offset: zip::data_offset(part.offset, &header)?,
            ..source
        })
    }

    fn first_route(&self) -> Result<Route> {
        Ok(Route {
            interface: self.network.selection()?.first(),
            ..Route::default()
        })
    }

    /// Contacts one server, retrying as needed. Returns `None` if cancelled.
    async fn probe(
        &self,
        url: &Url,
        headers: &HeaderMap,
        has_progress: bool,
    ) -> Result<Option<Probe>> {
        let mut failures = 0;
        loop {
            let route = self.first_route()?;
            let result = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Ok(None),
                result = self.http.probe(url, headers, &route) => result,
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
        contact: &Contact,
        pieces: u32,
    ) -> Result<(File, SegmentMap)> {
        let remote = &contact.probe.file;
        // An archive is larger than the part of it that we want.
        let total = match &record.part {
            Some(part) => Some(part.length),
            None => remote.total,
        };
        let disk = |action: &str, e: io::Error| Error::disk(action, &e);
        let temp = record.temp_path().filter(|p| p.is_file());
        let written: u64 = saved.iter().map(|s| s.written - s.start).sum();

        // The place of a file in an archive was looked up in one version of the archive.
        let matters = written > 0 || record.part.is_some();
        if matters && !record.is_unchanged(remote) {
            return Err(Error::new(
                ErrorKind::RemoteChanged,
                "the file on the server changed since the download was paused",
            ));
        }
        if written > 0 {
            if let Some((temp, total)) = temp.as_ref().zip(total)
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
            None => {
                let base = record.file_name.clone().unwrap_or_else(|| {
                    filename::choose(
                        remote.disposition.as_deref(),
                        &remote.url,
                        remote.content_type.as_deref(),
                    )
                });
                self.create_file(record, base)?
            }
        };
        record.total = total;
        record.resumable = Some(remote.ranges);
        record.validators = remote.validators.clone();
        record.validated_host = Some(contact.source.host().to_owned());

        if let Some(total) = total {
            let unpacked = record.part.as_ref().map_or(0, |p| p.size);
            self.check_space(&record.directory, total + unpacked)?;
        }
        let map = match total.filter(|_| remote.ranges) {
            Some(total) => {
                self.config
                    .platform
                    .allocate(&file, total)
                    .map_err(|e| disk("cannot reserve space for the file", e))?;
                SegmentMap::new(total, pieces as usize, self.config.min_segment)
            }
            None => single_segment(total),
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
    fn create_file(&self, record: &mut Download, base: String) -> Result<File> {
        let disk = |action: &str, e: io::Error| Error::disk(action, &e);
        if std::mem::take(&mut record.sort)
            && let Some(rule) = self.folders.iter().find(|rule| rule.applies_to(&base))
        {
            record.directory.clone_from(&rule.directory);
        }
        std::fs::create_dir_all(&record.directory)
            .map_err(|e| disk("cannot create the folder", e))?;
        for number in 0..10_000 {
            let numbered = filename::numbered(&base, number);
            let temp_name = format!("{numbered}{}", temp_suffix());
            let name = if record.overwrite {
                base.clone()
            } else if record.directory.join(&numbered).exists() {
                continue;
            } else {
                numbered
            };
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

    /// Unpacks and verifies the complete temporary file. Returns the file to rename.
    async fn verify(&self, record: &Download, temp: &Path) -> Result<PathBuf> {
        if record.part.is_none() && record.checksum.is_none() {
            return Ok(temp.to_owned());
        }
        let _ = self.events.send(Event::Verifying { id: self.id });
        let (part, checksum) = (record.part.clone(), record.checksum.clone());
        let temp = temp.to_owned();
        let work = move || {
            let mut ready = temp.clone();
            if let Some(part) = part {
                ready.as_mut_os_string().push(".unpacked");
                part.unpack(&temp, &ready)?;
            }
            if let Some(checksum) = checksum {
                let matches = checksum
                    .matches(&ready)
                    .map_err(|e| Error::disk("cannot verify the file", &e))?;
                if !matches {
                    return Err(Error::new(
                        ErrorKind::ChecksumMismatch,
                        "the downloaded file does not match the expected checksum",
                    ));
                }
            }
            if ready != temp {
                // If we crash here, this one file is simply downloaded again.
                std::fs::remove_file(&temp)
                    .map_err(|e| Error::disk("cannot delete the packed data", &e))?;
            }
            Ok(ready)
        };
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|e| Error::new(ErrorKind::InvalidState, format!("verifying crashed: {e}")))?
    }

    /// Gives the complete temporary file its final name.
    async fn finish(&self, record: Download) -> Result<Outcome> {
        let (Some(temp), Some(base)) = (record.temp_path(), record.file_name.as_ref()) else {
            return Err(Error::new(ErrorKind::InvalidState, "the file has no name"));
        };
        let temp = self.verify(&record, &temp).await?;
        let platform = &self.config.platform;
        if let Err(error) = platform.mark_from_internet(&temp) {
            // FAT and exFAT cannot store the mark.
            tracing::warn!(id = self.id, %error, "cannot mark the file as downloaded");
        }
        if record.overwrite {
            // Replaces an existing file in one step.
            return std::fs::rename(&temp, record.directory.join(base))
                .map(|()| Outcome::Completed)
                .map_err(|e| Error::disk("cannot replace the existing file", &e));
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

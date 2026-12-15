//! Collects what the engine reports and passes it on in batches.
//!
//! The engine sends about ten events per second and download. Sending each to the web
//! page would cost more than the downloads themselves, so everything that happened within
//! a tenth of a second travels as one [`Update`].

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nexload_engine::{
    Download, DownloadId, Engine, Error, ErrorKind, Event, Progress, QueueId, SegmentProgress,
    State, WhenDone, filename,
};
use serde::Serialize;
use tokio::sync::Notify;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Instant, MissedTickBehavior, interval};

use crate::after::{Extra, Outcome, Problem};

const TICK: Duration = Duration::from_millis(100);
/// Seconds of speed history to keep per download.
const HISTORY: usize = 600;
/// Entries in a download's log.
const LOG: usize = 200;

/// A download as shown in the list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadView {
    pub id: DownloadId,
    pub url: String,
    /// Guessed from the address until the server has been asked.
    pub name: String,
    pub directory: String,
    pub state: State,
    pub error: Option<ErrorView>,
    /// More detail about an active download.
    pub activity: Option<Activity>,
    pub total: Option<u64>,
    pub downloaded: u64,
    pub resumable: Option<bool>,
    pub connections: Option<u32>,
    pub speed_limit: Option<u64>,
    pub sequential: bool,
    /// Put together from many pieces. Such a download has no link that could be renewed,
    /// and its size is an estimate.
    pub planned: bool,
    pub queue: QueueId,
    /// Downloads with smaller numbers start first.
    pub position: i64,
    /// Only if the user chose one; otherwise the rules decide.
    pub category: Option<String>,
    pub outcome: Outcome,
    pub created_at: i64,
    pub completed_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorView {
    pub kind: Cow<'static, str>,
    pub message: String,
}

impl From<&Error> for ErrorView {
    fn from(error: &Error) -> Self {
        Self {
            kind: error.kind.as_str().into(),
            message: error.message.clone(),
        }
    }
}

impl From<&Problem> for ErrorView {
    fn from(problem: &Problem) -> Self {
        Self {
            kind: problem.kind.clone().into(),
            message: problem.message.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Activity {
    /// Waiting for the internet to come back.
    Offline,
    /// Nothing arrives at the moment, and at least one connection is trying again.
    Retrying,
    Verifying,
    /// The parts of a video are there and become one file.
    Joining,
    /// The download is complete, but something is still being done with the file.
    Scanning,
    Extracting,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressView {
    pub id: DownloadId,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed: u64,
    pub connections: usize,
    /// Seconds left.
    pub remaining: Option<u64>,
}

/// Live data for the download shown in the detail panel.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailUpdate {
    pub id: DownloadId,
    pub segments: Vec<Segment>,
    pub interfaces: Vec<Interface>,
    pub playable: bool,
    /// Only what is new.
    pub log: Vec<LogEntry>,
}

/// Start, written and end of a part, and whether a connection works on it. A tuple,
/// because there can be hundreds, ten times per second.
pub type Segment = (u64, u64, u64, bool);

#[derive(Debug, Clone, Serialize)]
pub struct Interface {
    pub name: String,
    pub connections: u32,
    pub received: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    /// Milliseconds since the Unix epoch.
    pub time: u64,
    /// Selects the translated text.
    pub what: &'static str,
    /// A name, an address or similar.
    pub subject: Option<String>,
    pub error: Option<ErrorView>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Update {
    /// Too much happened to keep up; ask for a new snapshot.
    pub reload: bool,
    pub changed: Vec<DownloadView>,
    pub removed: Vec<DownloadId>,
    pub progress: Vec<ProgressView>,
    pub detail: Option<DetailUpdate>,
    /// Sent once per second, to draw speeds over time.
    pub speeds: Option<HashMap<DownloadId, u64>>,
}

impl Update {
    fn is_empty(&self) -> bool {
        !self.reload
            && self.changed.is_empty()
            && self.removed.is_empty()
            && self.progress.is_empty()
            && self.detail.is_none()
            && self.speeds.is_none()
    }
}

/// What the rest of the program wants to know.
pub trait Listener: Send + Sync + 'static {
    /// Something changed that a window may be showing.
    fn update(&self, update: &Update);
    /// Once per second: total speed, and how much of all active downloads is done.
    fn second(&self, speed: u64, done: Option<f64>);
    fn finished(&self, download: &DownloadView);
    /// The set of active downloads changed.
    fn active(&self, ids: Vec<DownloadId>);
    fn queues_changed(&self);
    /// Comes after `finished` for all downloads of the queue.
    fn queue_finished(&self, queue: QueueId, when_done: WhenDone);
}

#[derive(Debug, Default)]
struct Live {
    progress: Option<Progress>,
    /// `progress` has not been sent yet.
    fresh: bool,
    activity: Option<Activity>,
}

#[derive(Debug, Default)]
struct Memory {
    active: HashMap<DownloadId, Live>,
    changed: BTreeSet<DownloadId>,
    removed: Vec<DownloadId>,
    finished: HashSet<DownloadId>,
    speeds: HashMap<DownloadId, VecDeque<u64>>,
    logs: HashMap<DownloadId, VecDeque<LogEntry>>,
    watched: Option<DownloadId>,
    unsent_log: Vec<LogEntry>,
    lagged: bool,
    active_changed: bool,
    queues_changed: bool,
    finished_queues: Vec<(QueueId, WhenDone)>,
    /// Finished downloads that something is being done with.
    work: HashMap<DownloadId, Option<Activity>>,
}

#[derive(Debug, Clone)]
pub struct Hub {
    engine: Engine,
    memory: Arc<Mutex<Memory>>,
    /// Wakes `run`, which sleeps while nothing is being downloaded.
    wake: Arc<Notify>,
    work_ended: Arc<Notify>,
}

/// What the detail panel needs when it opens.
#[derive(Debug, Clone, Default)]
pub struct Recorded {
    pub speeds: Vec<u64>,
    pub log: Vec<LogEntry>,
    pub live: Option<Progress>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn segments(segments: &[SegmentProgress]) -> Vec<Segment> {
    segments
        .iter()
        .map(|s| (s.start, s.written, s.end, s.active))
        .collect()
}

impl Hub {
    /// Starts listening. Must be called before anything is started in the engine.
    pub fn start(engine: Engine, listener: Arc<dyn Listener>) -> Self {
        let hub = Self {
            memory: Arc::default(),
            wake: Arc::default(),
            work_ended: Arc::default(),
            engine,
        };
        let events = hub.engine.subscribe();
        tokio::spawn(hub.clone().run(events, listener));
        hub
    }

    fn lock(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Chooses the download to send details about.
    pub fn watch(&self, id: Option<DownloadId>) {
        let mut memory = self.lock();
        memory.watched = id;
        memory.unsent_log.clear();
    }

    pub fn recorded(&self, id: DownloadId) -> Recorded {
        let memory = self.lock();
        let copy = |values: Option<&VecDeque<_>>| values.into_iter().flatten().copied().collect();
        Recorded {
            speeds: copy(memory.speeds.get(&id)),
            log: memory
                .logs
                .get(&id)
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            live: memory.active.get(&id).and_then(|l| l.progress.clone()),
        }
    }

    /// Asks for a download to be sent again after changing one of its settings.
    pub fn touch(&self, id: DownloadId) {
        self.lock().changed.insert(id);
        self.wake.notify_one();
    }

    /// Something is going to be done with a finished file.
    pub fn begin_work(&self, id: DownloadId) {
        self.lock().work.insert(id, None);
    }

    pub fn show_work(&self, id: DownloadId, activity: Activity) {
        self.lock().work.insert(id, Some(activity));
        self.touch(id);
    }

    pub fn end_work(&self, id: DownloadId) {
        self.lock().work.remove(&id);
        self.work_ended.notify_waiters();
        self.touch(id);
    }

    /// Waits until nothing is being done with finished files.
    pub async fn work_done(&self) {
        loop {
            let ended = self.work_ended.notified();
            tokio::pin!(ended);
            // Listens before looking, so that nothing is missed in between.
            ended.as_mut().enable();
            if self.lock().work.is_empty() {
                return;
            }
            ended.await;
        }
    }

    pub fn log(&self, id: DownloadId, what: &'static str, subject: Option<String>) {
        self.lock().log(id, what, subject, None);
        self.wake.notify_one();
    }

    pub fn log_problem(&self, id: DownloadId, problem: &Problem) {
        let view = ErrorView::from(problem);
        self.lock().log(id, "problem", None, Some(view));
        self.wake.notify_one();
    }

    pub fn view(&self, download: Download) -> DownloadView {
        let extra = Extra::of(&download);
        let memory = self.lock();
        let work = memory.work.get(&download.id).copied().flatten();
        let live = memory.active.get(&download.id);
        let name = download.file_name.clone().unwrap_or_else(|| {
            url::Url::parse(&download.url).map_or_else(
                |_| download.url.clone(),
                |url| filename::choose(None, &url, None),
            )
        });
        let progress = live.and_then(|l| l.progress.as_ref());
        let total = match download.state {
            State::Completed => download.file_size(),
            _ => download.total,
        };
        DownloadView {
            id: download.id,
            url: download.url,
            name,
            directory: download.directory.display().to_string(),
            state: download.state,
            error: download.error.as_ref().map(ErrorView::from),
            activity: live.and_then(|l| l.activity).or(work),
            total,
            downloaded: progress.map_or(download.downloaded, |p| p.downloaded),
            resumable: download.resumable,
            connections: download.connections,
            speed_limit: download.speed_limit,
            sequential: download.sequential,
            planned: download.plan.is_some(),
            queue: download.queue,
            position: download.position,
            category: extra.category,
            outcome: extra.outcome,
            created_at: download.created_at,
            completed_at: download.completed_at,
        }
    }

    async fn run(self, mut events: Receiver<Event>, listener: Arc<dyn Listener>) {
        let mut ticks = interval(TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut next_second = Instant::now() + Duration::from_secs(1);
        let mut asleep = false;
        loop {
            tokio::select! {
                () = self.wake.notified() => asleep = false,
                event = events.recv() => match event {
                    Ok(event) => {
                        self.lock().record(event);
                        asleep = false;
                    }
                    Err(RecvError::Lagged(missed)) => {
                        tracing::warn!(missed, "the user interface cannot keep up");
                        self.lock().lagged = true;
                        asleep = false;
                    }
                    Err(RecvError::Closed) => return,
                },
                now = ticks.tick(), if !asleep => {
                    let second = now >= next_second;
                    if second {
                        next_second = now + Duration::from_secs(1);
                    }
                    self.flush(second, &*listener).await;
                    // The last second has reported a speed of zero by now.
                    asleep = second && self.lock().active.is_empty();
                }
            }
        }
    }

    async fn flush(&self, second: bool, listener: &dyn Listener) {
        let (mut update, changed, finished, active, queues, finished_queues) = {
            let mut memory = self.lock();
            let update = Update {
                reload: std::mem::take(&mut memory.lagged),
                removed: std::mem::take(&mut memory.removed),
                progress: memory.fresh_progress(),
                detail: memory.detail(),
                speeds: second.then(|| memory.sample_speeds()).flatten(),
                changed: Vec::new(),
            };
            if second {
                let (speed, done) = memory.summary();
                listener.second(speed, done);
            }
            (
                update,
                std::mem::take(&mut memory.changed),
                std::mem::take(&mut memory.finished),
                std::mem::take(&mut memory.active_changed)
                    .then(|| memory.active.keys().copied().collect::<Vec<_>>()),
                std::mem::take(&mut memory.queues_changed),
                std::mem::take(&mut memory.finished_queues),
            )
        };
        if queues {
            listener.queues_changed();
        }
        if let Some(active) = active {
            listener.active(active);
        }
        for id in changed {
            match self.engine.get(id).await {
                Ok(download) => update.changed.push(self.view(download)),
                // Removed in the meantime; that event is on its way.
                Err(error) if error.kind == ErrorKind::NotFound => {}
                Err(error) => tracing::error!(id, %error, "cannot read a download"),
            }
        }
        for view in update.changed.iter().filter(|v| finished.contains(&v.id)) {
            listener.finished(view);
        }
        for (queue, when_done) in finished_queues {
            listener.queue_finished(queue, when_done);
        }
        if !update.is_empty() {
            listener.update(&update);
        }
    }
}

impl Memory {
    fn record(&mut self, event: Event) {
        match event {
            Event::Added { id } | Event::Prepared { id } => {
                self.changed.insert(id);
            }
            Event::Removed { id } => {
                self.changed.remove(&id);
                self.removed.push(id);
                self.speeds.remove(&id);
                self.logs.remove(&id);
            }
            Event::StateChanged { id, state, error } => {
                self.changed.insert(id);
                self.active_changed = true;
                if state == State::Active {
                    self.active.insert(id, Live::default());
                } else {
                    self.active.remove(&id);
                }
                if matches!(state, State::Completed | State::Failed) {
                    self.finished.insert(id);
                }
                let what = match state {
                    State::Queued => "queued",
                    State::Waiting => "waiting",
                    State::Active => "started",
                    State::Paused => "paused",
                    State::Completed => "completed",
                    State::Failed => "failed",
                };
                self.log(id, what, None, error.as_ref().map(ErrorView::from));
            }
            Event::Progress(progress) => {
                let id = progress.id;
                let Some(live) = self.active.get_mut(&id) else {
                    return;
                };
                let arriving = progress.bytes_per_second > 0;
                if live.activity.is_some() && arriving {
                    live.activity = None;
                    self.changed.insert(id);
                }
                live.progress = Some(progress);
                live.fresh = true;
            }
            Event::Retrying { id, error, .. } => {
                let quiet = |l: &Live| l.progress.as_ref().is_none_or(|p| p.bytes_per_second == 0);
                if self.active.get(&id).is_some_and(quiet) {
                    self.set_activity(id, Activity::Retrying);
                }
                self.log(id, "retrying", None, Some((&error).into()));
            }
            Event::WaitingForNetwork { id } => {
                // Repeated every few seconds while offline.
                if self.set_activity(id, Activity::Offline) {
                    self.log(id, "offline", None, None);
                }
            }
            Event::Restarted { id } => self.log(id, "restarted", None, None),
            Event::SourceDropped { id, url, error } => {
                self.log(id, "source_dropped", Some(url), Some((&error).into()));
            }
            Event::InterfaceDropped {
                id,
                interface,
                error,
            } => {
                let error = Some((&error).into());
                self.log(id, "interface_dropped", Some(interface), error);
            }
            Event::QueuesChanged => self.queues_changed = true,
            Event::QueueFinished { queue, when_done } => {
                self.finished_queues.push((queue, when_done));
            }
            Event::Assembling { id } => {
                self.set_activity(id, Activity::Joining);
                self.log(id, "joining", None, None);
            }
            Event::Verifying { id } => {
                self.set_activity(id, Activity::Verifying);
                self.log(id, "verifying", None, None);
            }
        }
    }

    /// Returns whether this is new.
    fn set_activity(&mut self, id: DownloadId, activity: Activity) -> bool {
        let Some(live) = self.active.get_mut(&id) else {
            return false;
        };
        let new = live.activity != Some(activity);
        if new {
            live.activity = Some(activity);
            self.changed.insert(id);
        }
        new
    }

    fn log(
        &mut self,
        id: DownloadId,
        what: &'static str,
        subject: Option<String>,
        error: Option<ErrorView>,
    ) {
        let entry = LogEntry {
            time: now(),
            what,
            subject,
            error,
        };
        if self.watched == Some(id) {
            self.unsent_log.push(entry.clone());
        }
        let log = self.logs.entry(id).or_default();
        log.push_back(entry);
        if log.len() > LOG {
            log.pop_front();
        }
    }

    fn fresh_progress(&mut self) -> Vec<ProgressView> {
        let fresh = self.active.values_mut().filter(|l| l.fresh);
        fresh
            .filter_map(|live| {
                live.fresh = false;
                let p = live.progress.as_ref()?;
                Some(ProgressView {
                    id: p.id,
                    downloaded: p.downloaded,
                    total: p.total,
                    speed: p.bytes_per_second,
                    connections: p.connections,
                    remaining: p.remaining_time().map(|t| t.as_secs()),
                })
            })
            .collect()
    }

    fn detail(&mut self) -> Option<DetailUpdate> {
        let id = self.watched?;
        let log = std::mem::take(&mut self.unsent_log);
        let progress = self.active.get(&id).and_then(|l| l.progress.as_ref());
        if progress.is_none() && log.is_empty() {
            return None;
        }
        Some(DetailUpdate {
            id,
            segments: progress.map(|p| segments(&p.segments)).unwrap_or_default(),
            interfaces: progress.map(interfaces).unwrap_or_default(),
            playable: progress.is_some_and(|p| p.playable),
            log,
        })
    }

    fn sample_speeds(&mut self) -> Option<HashMap<DownloadId, u64>> {
        let mut now = HashMap::new();
        for (&id, live) in &self.active {
            let speed = live.progress.as_ref().map_or(0, |p| p.bytes_per_second);
            let history = self.speeds.entry(id).or_default();
            history.push_back(speed);
            if history.len() > HISTORY {
                history.pop_front();
            }
            now.insert(id, speed);
        }
        (!now.is_empty()).then_some(now)
    }

    fn summary(&self) -> (u64, Option<f64>) {
        let active = || self.active.values().filter_map(|l| l.progress.as_ref());
        let speed = active().map(|p| p.bytes_per_second).sum();
        let (done, total) = active()
            .filter_map(|p| Some((p.downloaded, p.total?)))
            .fold((0, 0), |sum, (done, total)| (sum.0 + done, sum.1 + total));
        (speed, (total > 0).then(|| done as f64 / total as f64))
    }
}

pub fn interfaces(progress: &Progress) -> Vec<Interface> {
    let shares = progress.interfaces.iter();
    shares
        .map(|i| Interface {
            name: i.name.clone(),
            connections: i.connections,
            received: i.received,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(id: DownloadId, downloaded: u64, speed: u64) -> Event {
        Event::Progress(Progress {
            id,
            downloaded,
            total: Some(100),
            bytes_per_second: speed,
            connections: 1,
            segments: Vec::new(),
            playable: false,
            interfaces: Vec::new(),
        })
    }

    fn state(id: DownloadId, state: State) -> Event {
        Event::StateChanged {
            id,
            state,
            error: None,
        }
    }

    fn retry(id: DownloadId) -> Event {
        Event::Retrying {
            id,
            delay: Duration::ZERO,
            error: Error::new(ErrorKind::Network, "lost"),
        }
    }

    #[test]
    fn only_the_latest_progress_is_sent_and_only_once() {
        let mut memory = Memory::default();
        memory.record(state(1, State::Active));
        for i in 0..10 {
            memory.record(progress(1, i, 5));
        }
        let sent = memory.fresh_progress();
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0].downloaded, sent[0].remaining), (9, Some(18)));
        assert!(memory.fresh_progress().is_empty());
        assert_eq!(memory.summary(), (5, Some(0.09)));
        memory.record(state(1, State::Paused));
        // A straggler must not make it look active again.
        memory.record(progress(1, 10, 5));
        assert!(memory.fresh_progress().is_empty());
        assert_eq!(memory.summary(), (0, None));
    }

    #[test]
    fn a_failing_connection_matters_only_if_nothing_else_works() {
        let mut memory = Memory::default();
        memory.record(state(1, State::Active));
        memory.record(progress(1, 1, 5));
        memory.record(retry(1));
        assert_eq!(memory.active[&1].activity, None);
        memory.record(progress(1, 1, 0));
        memory.record(retry(1));
        assert_eq!(memory.active[&1].activity, Some(Activity::Retrying));
        memory.record(progress(1, 2, 5));
        assert_eq!(memory.active[&1].activity, None);
        assert_eq!(memory.logs[&1].len(), 3, "the log has it all");
    }

    #[test]
    fn logs_and_histories_are_bounded_and_forgotten() {
        let mut memory = Memory {
            watched: Some(1),
            ..Memory::default()
        };
        memory.record(state(1, State::Active));
        for _ in 0..1000 {
            memory.record(retry(1));
            memory.sample_speeds();
        }
        assert_eq!(memory.logs[&1].len(), LOG);
        assert_eq!(memory.speeds[&1].len(), HISTORY);
        assert!(memory.detail().unwrap().log.len() > LOG, "none is skipped");
        assert!(memory.detail().is_none());
        memory.record(Event::Removed { id: 1 });
        assert!(memory.logs.is_empty() && memory.speeds.is_empty());
        assert_eq!(memory.removed, [1]);
    }
}

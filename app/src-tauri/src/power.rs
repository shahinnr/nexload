//! What happens once a queue is done: close the program, or let the computer sleep,
//! hibernate or shut down. There is always a minute to change one's mind.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nexload_engine::{QueueId, State, WhenDone};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::task::JoinHandle;

use crate::backend::Backend;
use crate::error::UiResult;
use crate::{native, notify, windows};

const DELAY: Duration = Duration::from_secs(60);

/// Shown as a countdown.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Countdown {
    action: &'static str,
    /// Milliseconds since the Unix epoch.
    at: u64,
}

#[derive(Debug, Default)]
pub struct Power(Mutex<Inner>);

#[derive(Debug, Default)]
struct Inner {
    /// Wanted by a queue that is done, but others are not.
    wanted: WhenDone,
    running: Option<(Countdown, JoinHandle<()>)>,
}

impl Power {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn countdown(&self) -> Option<Countdown> {
        self.lock()
            .running
            .as_ref()
            .map(|(countdown, _)| *countdown)
    }

    pub fn cancel(&self, app: &AppHandle) {
        if let Some((_, task)) = self.lock().running.take() {
            task.abort();
            tell(app, None);
        }
    }
}

fn tell(app: &AppHandle, countdown: Option<Countdown>) {
    if let Err(error) = app.emit("countdown", countdown) {
        tracing::warn!(%error, "cannot show the countdown");
    }
}

/// Called whenever a queue has nothing left to do.
pub async fn queue_finished(app: &AppHandle, queue: QueueId, when_done: WhenDone) -> UiResult<()> {
    let backend = app.state::<Backend>();
    if when_done != WhenDone::Nothing {
        backend.power.lock().wanted = when_done;
        // Without a schedule, this was about the downloads of today. Nobody expects the
        // computer to turn itself off again next week.
        let queues = backend.engine.queues().await?;
        if let Some(queue) = queues.into_iter().find(|q| q.id == queue)
            && queue.settings.schedule.is_empty()
        {
            let mut settings = queue.settings;
            settings.when_done = WhenDone::Nothing;
            backend.engine.change_queue(queue.id, settings).await?;
        }
    }
    if backend.power.lock().wanted == WhenDone::Nothing || busy(&backend).await? {
        return Ok(());
    }
    // The last file may still be scanned or unpacked.
    backend.hub.work_done().await;
    if busy(&backend).await? {
        return Ok(());
    }
    let mut power = backend.power.lock();
    let action = std::mem::take(&mut power.wanted);
    if action == WhenDone::Nothing || power.running.is_some() {
        return Ok(());
    }
    let at = SystemTime::now() + DELAY;
    let countdown = Countdown {
        action: action.as_str(),
        at: at
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64),
    };
    tracing::info!(action = action.as_str(), "everything is done");
    let handle = app.clone();
    let task = tokio::spawn(async move {
        tokio::time::sleep(DELAY).await;
        act(&handle, action).await;
    });
    power.running = Some((countdown, task));
    drop(power);
    tell(app, Some(countdown));
    windows::show_main(app);
    Ok(())
}

/// Whether any queue that may run still has something to do.
async fn busy(backend: &Backend) -> UiResult<bool> {
    let queues = backend.engine.queues().await?;
    let runs = |id| queues.iter().any(|q| q.id == id && q.running);
    Ok(backend.engine.list().await?.iter().any(|d| match d.state {
        State::Active => true,
        State::Waiting => runs(d.queue),
        _ => false,
    }))
}

async fn act(app: &AppHandle, action: WhenDone) {
    let backend = app.state::<Backend>();
    // From here on it cannot be cancelled; aborting this task would stop halfway.
    backend.power.lock().running = None;
    tell(app, None);
    match busy(&backend).await {
        Ok(false) => {}
        Ok(true) => {
            tracing::info!("something is being downloaded again, so nothing happens");
            return;
        }
        Err(error) => tracing::error!(%error, "cannot look for active downloads"),
    }
    let result = match action {
        WhenDone::Nothing => return,
        WhenDone::CloseApp => return crate::exit(app),
        WhenDone::Sleep => native::suspend(false),
        WhenDone::Hibernate => native::suspend(true),
        WhenDone::ShutDown => {
            // Windows gives programs little time to save.
            backend.shutdown().await;
            let result = native::shut_down();
            if result.is_ok() {
                app.exit(0);
                return;
            }
            result
        }
    };
    if let Err(error) = result {
        tracing::error!(%error, action = action.as_str(), "cannot change the power state");
        notify::problem(app, nexload_engine::APP_NAME, "power");
    }
}

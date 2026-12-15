use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::{DownloadId, Error, QueueId, SegmentProgress, State, WhenDone};

/// Something a front end may want to show. Subscribe with [`crate::Engine::subscribe`].
#[derive(Debug, Clone)]
pub enum Event {
    Added {
        id: DownloadId,
    },
    Removed {
        id: DownloadId,
    },
    StateChanged {
        id: DownloadId,
        state: State,
        error: Option<Error>,
    },
    /// The name, size and resumability are known now.
    Prepared {
        id: DownloadId,
    },
    /// Sent about ten times per second while a download is active.
    Progress(Progress),
    /// A connection failed and will try again.
    Retrying {
        id: DownloadId,
        delay: Duration,
        error: Error,
    },
    /// The computer is offline. The download continues by itself later.
    WaitingForNetwork {
        id: DownloadId,
    },
    /// Earlier progress could not be used, so the download starts from zero.
    Restarted {
        id: DownloadId,
    },
    /// One of several addresses is not used any more.
    SourceDropped {
        id: DownloadId,
        url: String,
        error: Error,
    },
    /// The server does not work over an additional network interface, so this download
    /// goes on without it.
    InterfaceDropped {
        id: DownloadId,
        interface: String,
        error: Error,
    },
    /// All data has arrived and is being compared with the expected checksum.
    Verifying {
        id: DownloadId,
    },
    /// All pieces have arrived and are being made into one file.
    Assembling {
        id: DownloadId,
    },
    /// A queue was added, changed, removed, started or stopped.
    QueuesChanged,
    /// The last download of a queue ended, and none is waiting. Not sent when downloads
    /// were only paused or removed.
    QueueFinished {
        queue: QueueId,
        when_done: WhenDone,
    },
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub id: DownloadId,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub bytes_per_second: u64,
    pub connections: usize,
    /// Empty if the server does not support ranges.
    pub segments: Vec<SegmentProgress>,
    /// Enough of the beginning is there to start playing a video or song.
    pub playable: bool,
    /// How the work is shared when several network interfaces are in use.
    pub interfaces: Vec<InterfaceShare>,
}

/// What one network interface contributes to a download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceShare {
    pub name: String,
    pub connections: u32,
    /// Bytes since the download was started or resumed.
    pub received: u64,
}

impl Progress {
    pub fn remaining_time(&self) -> Option<Duration> {
        let left = self.total?.checked_sub(self.downloaded)?;
        (self.bytes_per_second > 0)
            .then(|| Duration::from_secs_f64(left as f64 / self.bytes_per_second as f64))
    }
}

/// Average speed over the last few seconds.
#[derive(Debug, Default)]
pub(crate) struct SpeedMeter {
    samples: VecDeque<(Instant, u64)>,
}

impl SpeedMeter {
    const WINDOW: Duration = Duration::from_secs(3);

    /// Records the running byte count and returns the speed in bytes per second.
    pub fn update(&mut self, now: Instant, total_bytes: u64) -> u64 {
        self.samples.push_back((now, total_bytes));
        while self.samples.len() > 2 && now - self.samples[1].0 >= Self::WINDOW {
            self.samples.pop_front();
        }
        let (since, bytes) = self.samples[0];
        let elapsed = (now - since).as_secs_f64();
        if elapsed <= 0.0 {
            return 0;
        }
        (total_bytes.saturating_sub(bytes) as f64 / elapsed).round() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_follows_recent_traffic_only() {
        let mut meter = SpeedMeter::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(meter.update(at(0), 0), 0);
        for i in 1..=50 {
            assert_eq!(meter.update(at(i * 100), i * 100), 1000);
        }
        // Traffic stops; after the window has passed, so does the reported speed.
        for i in 51..=90 {
            meter.update(at(i * 100), 5000);
        }
        assert_eq!(meter.update(at(9100), 5000), 0);
    }
}

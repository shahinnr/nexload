//! Figures about past downloads, for a statistics page. Nothing leaves this computer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::platform::Date;

/// What happened on one day.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DayStatistics {
    pub bytes: u64,
    /// How long data was arriving.
    pub seconds: u64,
    /// Fastest second, in bytes per second.
    pub peak: u64,
    /// Estimated seconds saved by using several connections.
    pub saved: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Statistics {
    /// Days on which something was downloaded, oldest first.
    pub days: Vec<(Date, DayStatistics)>,
    /// Bytes per network interface by name, most first.
    pub interfaces: Vec<(String, u64)>,
    /// The servers that sent the most, with their bytes.
    pub hosts: Vec<(String, u64)>,
}

/// Collects figures between two saves.
#[derive(Debug, Default)]
pub(crate) struct Collector {
    saved_ms: AtomicU64,
    hosts: Mutex<HashMap<String, u64>>,
}

impl Collector {
    pub fn add_host(&self, host: &str, bytes: u64) {
        let mut hosts = self.hosts.lock().unwrap_or_else(PoisonError::into_inner);
        match hosts.get_mut(host) {
            Some(count) => *count += bytes,
            None => {
                hosts.insert(host.to_owned(), bytes);
            }
        }
    }

    pub fn add_saved(&self, time: Duration) {
        self.saved_ms
            .fetch_add(time.as_millis() as u64, Ordering::Relaxed);
    }

    pub fn take_hosts(&self) -> Vec<(String, u64)> {
        let mut hosts = self.hosts.lock().unwrap_or_else(PoisonError::into_inner);
        hosts.drain().collect()
    }

    /// Whole seconds; the rest stays for the next time.
    pub fn take_saved(&self) -> u64 {
        let seconds = self.saved_ms.load(Ordering::Relaxed) / 1000;
        self.saved_ms.fetch_sub(seconds * 1000, Ordering::Relaxed);
        seconds
    }
}

/// Turns a running byte count into speeds. Looked at about once per second.
#[derive(Debug)]
pub(crate) struct DayMeter {
    before: (Instant, u64),
    active_ms: u64,
    today: DayStatistics,
}

impl DayMeter {
    pub fn new(now: Instant, received: u64) -> Self {
        Self {
            before: (now, received),
            active_ms: 0,
            today: DayStatistics::default(),
        }
    }

    pub fn update(&mut self, now: Instant, received: u64) {
        let (then, before) = self.before;
        let elapsed = now - then;
        if elapsed < Duration::from_millis(500) {
            return;
        }
        self.before = (now, received);
        let new = received.saturating_sub(before);
        // After the computer slept, a "second" can be hours long.
        if new == 0 || elapsed > Duration::from_secs(5) {
            self.today.bytes += new;
            return;
        }
        self.today.bytes += new;
        self.active_ms += elapsed.as_millis() as u64;
        let speed = (new as f64 / elapsed.as_secs_f64()) as u64;
        self.today.peak = self.today.peak.max(speed);
    }

    /// What is new since the last call.
    pub fn take(&mut self, saved: u64) -> DayStatistics {
        let seconds = self.active_ms / 1000;
        self.active_ms %= 1000;
        DayStatistics {
            seconds,
            saved,
            ..std::mem::take(&mut self.today)
        }
    }
}

/// How much longer a single connection would have needed for what several did in `time`.
///
/// `fastest` is the speed of the fastest connection. Alone it might have been a bit
/// faster, but also the average is slower than the fastest, so this is a careful estimate.
pub(crate) fn time_saved(time: Duration, total: u64, fastest: f64, connections: usize) -> Duration {
    if connections < 2 || fastest < 1.0 {
        return Duration::ZERO;
    }
    let factor = (total as f64 / fastest).clamp(1.0, connections as f64);
    time.mul_f64(factor - 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_and_active_time() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut meter = DayMeter::new(start, 100);
        meter.update(at(100), 5000); // too soon to judge
        meter.update(at(1000), 1100);
        meter.update(at(2000), 1100);
        meter.update(at(3500), 4100);
        let day = meter.take(7);
        let expected = DayStatistics {
            bytes: 4000,
            seconds: 2,
            peak: 2000,
            saved: 7,
        };
        assert_eq!(day, expected);
        // Half a second was left over. Hours of sleep do not count.
        meter.update(at(4000), 4200);
        meter.update(at(9_000_000), 4300);
        let day = meter.take(0);
        assert_eq!((day.bytes, day.seconds, day.peak), (200, 1, 200));
    }

    #[test]
    fn saved_time_is_estimated_carefully() {
        let second = Duration::from_secs(1);
        assert_eq!(time_saved(second, 100, 100.0, 1), Duration::ZERO);
        assert_eq!(time_saved(second, 400, 100.0, 4), second * 3);
        assert_eq!(time_saved(second, 900, 100.0, 4), second * 3);
        assert_eq!(time_saved(second, 50, 100.0, 4), Duration::ZERO);
        assert_eq!(time_saved(second, 50, 0.0, 4), Duration::ZERO);
        let collector = Collector::default();
        collector.add_saved(Duration::from_millis(2600));
        assert_eq!(collector.take_saved(), 2);
        collector.add_saved(Duration::from_millis(400));
        assert_eq!(collector.take_saved(), 1);
    }
}

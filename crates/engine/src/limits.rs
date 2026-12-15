//! Limits shared between connections: how many there are and how fast they go.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // The data stays consistent even if a holder panicked: every change is one step.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Counts connections over all downloads, in total and per host.
#[derive(Debug)]
pub(crate) struct ConnectionBudget {
    max_total: AtomicU32,
    max_per_host: AtomicU32,
    used: Mutex<HashMap<String, u32>>,
}

impl ConnectionBudget {
    pub fn new(max_total: u32, max_per_host: u32) -> Arc<Self> {
        Arc::new(Self {
            max_total: max_total.into(),
            max_per_host: max_per_host.into(),
            used: Mutex::default(),
        })
    }

    /// Connections above a lower limit are not closed, but not replaced either.
    pub fn set_limits(&self, max_total: u32, max_per_host: u32) {
        self.max_total.store(max_total, Ordering::Relaxed);
        self.max_per_host.store(max_per_host, Ordering::Relaxed);
    }

    pub fn max_per_host(&self) -> u32 {
        self.max_per_host.load(Ordering::Relaxed)
    }

    /// Reserves one connection to `host`.
    ///
    /// `essential` ignores the limits. A download uses it for its only connection, so that
    /// no download can be starved by the others.
    pub fn acquire(self: &Arc<Self>, host: &str, essential: bool) -> Option<Permit> {
        let mut used = lock(&self.used);
        let total: u32 = used.values().sum();
        let here = used.get(host).copied().unwrap_or(0);
        let max_total = self.max_total.load(Ordering::Relaxed);
        if !essential && (total >= max_total || here >= self.max_per_host()) {
            return None;
        }
        *used.entry(host.to_owned()).or_default() += 1;
        Some(Permit {
            budget: self.clone(),
            host: host.to_owned(),
        })
    }
}

/// A reserved connection. Dropping it frees the place.
#[derive(Debug)]
pub(crate) struct Permit {
    budget: Arc<ConnectionBudget>,
    host: String,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut used = lock(&self.budget.used);
        if let Some(count) = used.get_mut(&self.host) {
            *count -= 1;
            if *count == 0 {
                used.remove(&self.host);
            }
        }
    }
}

/// Token bucket. The rate can change at any time, also while connections are waiting.
#[derive(Debug)]
pub(crate) struct SpeedLimiter {
    state: Mutex<Bucket>,
}

#[derive(Debug)]
struct Bucket {
    /// Bytes per second; `None` means unlimited.
    rate: Option<u64>,
    /// Bytes that may pass now. Negative after a chunk larger than what was left.
    tokens: f64,
    updated: Instant,
    last_wait: Option<Instant>,
}

impl SpeedLimiter {
    /// Unused capacity is kept for this long, which bounds bursts.
    const BURST: f64 = 0.1;

    /// Longest sleep before looking at the rate again.
    const MAX_WAIT: Duration = Duration::from_millis(100);

    pub fn new(rate: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(Bucket {
                rate,
                tokens: 0.0,
                updated: Instant::now(),
                last_wait: None,
            }),
        })
    }

    pub fn set_rate(&self, rate: Option<u64>) {
        let mut state = lock(&self.state);
        if state.rate != rate {
            // Debt from a slower rate must not delay the new one.
            state.tokens = state.tokens.max(0.0);
            state.rate = rate;
        }
    }

    pub fn rate(&self) -> Option<u64> {
        lock(&self.state).rate
    }

    /// Whether the limit recently slowed anyone down.
    pub fn is_binding(&self, now: Instant) -> bool {
        let state = lock(&self.state);
        state.rate.is_some()
            && state
                .last_wait
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1))
    }

    /// Accounts for `bytes`, or says how long to wait before trying again.
    fn try_take(&self, bytes: usize, now: Instant) -> Result<(), Duration> {
        let mut state = lock(&self.state);
        let Some(rate) = state.rate else {
            return Ok(());
        };
        let rate = rate.max(1) as f64;
        let elapsed = now.saturating_duration_since(state.updated).as_secs_f64();
        state.updated = now;
        state.tokens = (state.tokens + elapsed * rate).min(rate * Self::BURST);
        if state.tokens >= 0.0 {
            // Going into debt keeps the average exact whatever the chunk size.
            state.tokens -= bytes as f64;
            return Ok(());
        }
        state.last_wait = Some(now);
        let wait = Duration::from_secs_f64((-state.tokens / rate).min(1.0));
        Err(wait.clamp(Duration::from_millis(1), Self::MAX_WAIT))
    }

    /// Waits until `bytes` more may pass.
    pub async fn take(&self, bytes: usize) {
        while let Err(wait) = self.try_take(bytes, Instant::now()) {
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_limits_hosts_and_total() {
        let budget = ConnectionBudget::new(3, 2);
        let a1 = budget.acquire("a", false).unwrap();
        let _a2 = budget.acquire("a", false).unwrap();
        assert!(budget.acquire("a", false).is_none());
        let _b1 = budget.acquire("b", false).unwrap();
        assert!(budget.acquire("b", false).is_none(), "total is used up");
        assert!(
            budget.acquire("b", true).is_some(),
            "essential always works"
        );
        drop(a1);
        assert!(budget.acquire("a", false).is_some());
        budget.set_limits(10, 10);
        assert!(budget.acquire("b", false).is_some(), "limits change live");
    }

    /// Simulated time: takes chunks as fast as allowed and returns the bytes passed.
    fn pass(limiter: &SpeedLimiter, from: Instant, seconds: f64, chunk: usize) -> f64 {
        let mut now = from;
        let end = from + Duration::from_secs_f64(seconds);
        let mut passed = 0.0;
        while now < end {
            match limiter.try_take(chunk, now) {
                Ok(()) => passed += chunk as f64,
                Err(wait) => now += wait,
            }
        }
        passed
    }

    #[test]
    fn average_speed_matches_the_limit() {
        for (rate, chunk) in [(1_000_000, 16_384), (50_000, 65_536), (10_000_000, 1000)] {
            let limiter = SpeedLimiter::new(Some(rate));
            let passed = pass(&limiter, Instant::now(), 20.0, chunk);
            let expected = rate as f64 * 20.0;
            let error = (passed - expected).abs() / expected;
            assert!(error < 0.08, "{rate}: {passed} instead of {expected}");
        }
    }

    #[test]
    fn rate_changes_take_effect_at_once() {
        let start = Instant::now();
        let limiter = SpeedLimiter::new(Some(1000));
        limiter.try_take(1_000_000, start).unwrap();
        assert!(limiter.try_take(1, start).is_err());
        assert!(limiter.is_binding(start));
        limiter.set_rate(Some(1_000_000));
        assert!(limiter.try_take(1, start).is_ok());
        limiter.set_rate(None);
        assert!(limiter.try_take(usize::MAX, start).is_ok());
        assert!(!limiter.is_binding(start));
    }
}

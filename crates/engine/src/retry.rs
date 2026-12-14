//! What to do after a failure, and how long to wait.

use std::time::Duration;

use crate::{Error, ErrorKind};

/// How a failed connection affects the download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reaction {
    /// Likely to work if tried again.
    Retry,
    /// The server does not want this many connections. Carry on with fewer, and only
    /// retry when none are left.
    BackOff,
    /// The server refuses this request. Other connections may still finish their work,
    /// but retrying will not help.
    Refused,
    /// Stop the whole download.
    Stop,
}

pub(crate) fn reaction(error: &Error) -> Reaction {
    match error.kind {
        ErrorKind::Network | ErrorKind::Timeout | ErrorKind::Protocol | ErrorKind::Proxy => {
            Reaction::Retry
        }
        ErrorKind::Throttled => Reaction::BackOff,
        ErrorKind::HttpStatus => match error.status {
            Some(408 | 425 | 500..=599) => Reaction::Retry,
            _ => Reaction::Refused,
        },
        ErrorKind::LinkExpired => Reaction::Refused,
        _ => Reaction::Stop,
    }
}

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Consecutive failures without any progress before giving up.
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 10,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(30),
        }
    }
}

impl RetryPolicy {
    /// Delay before retry number `attempt`, counted from 1.
    ///
    /// Exponential, with the upper half randomised so that connections which failed
    /// together do not all come back together. A server's `Retry-After` is respected.
    pub fn delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        let exponent = attempt.saturating_sub(1).min(16);
        let full = self
            .base_delay
            .saturating_mul(1 << exponent)
            .min(self.max_delay);
        let jittered = full.mul_f64(0.5 + fastrand::f64() / 2.0);
        // Cap it, so a hostile or broken server cannot park a download for days.
        let requested = retry_after
            .unwrap_or_default()
            .min(Duration::from_secs(600));
        jittered.max(requested)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_grow_up_to_the_limit() {
        let policy = RetryPolicy {
            max_attempts: 5,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(10),
        };
        for (attempt, full) in [
            (1, 1.0),
            (2, 2.0),
            (3, 4.0),
            (4, 8.0),
            (5, 10.0),
            (1000, 10.0),
        ] {
            for _ in 0..50 {
                let delay = policy.delay(attempt, None).as_secs_f64();
                assert!(delay >= full / 2.0 && delay <= full, "{attempt}: {delay}");
            }
        }
    }

    #[test]
    fn retry_after_is_respected_within_reason() {
        let policy = RetryPolicy::default();
        let seconds = Duration::from_secs;
        assert_eq!(policy.delay(1, Some(seconds(40))), seconds(40));
        assert_eq!(policy.delay(1, Some(seconds(999_999))), seconds(600));
    }

    #[test]
    fn failures_are_classified() {
        for (status, expected) in [
            (500, Reaction::Retry),
            (502, Reaction::Retry),
            (408, Reaction::Retry),
            (429, Reaction::BackOff),
            (503, Reaction::BackOff),
            (403, Reaction::Refused),
            (404, Reaction::Refused),
        ] {
            assert_eq!(reaction(&Error::status(status, None)), expected, "{status}");
        }
        for kind in [
            ErrorKind::RemoteChanged,
            ErrorKind::DiskFull,
            ErrorKind::Certificate,
        ] {
            assert_eq!(reaction(&Error::new(kind, "")), Reaction::Stop);
        }
    }
}

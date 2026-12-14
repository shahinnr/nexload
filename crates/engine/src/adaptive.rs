//! Finds the number of connections that gives the best speed.
//!
//! Pure logic driven by [`Controller::update`], so it can be tested with simulated servers.
//!
//! The controller measures, adds connections, and measures again. It starts by doubling
//! because adding one at a time would take most of a typical download to reach 16. A step
//! that does not pay off is undone and retried at half the size.

use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub(crate) struct Tuning {
    /// Ignored after each change, while new connections get up to speed.
    pub settle: Duration,
    pub measure: Duration,
    /// Required gain in total speed for each added connection.
    pub gain: f64,
    /// Pause before testing again whether more connections help.
    pub steady: Duration,
    /// Pause after the server pushed back.
    pub hold: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            settle: Duration::from_millis(700),
            measure: Duration::from_millis(1300),
            gain: 0.05,
            steady: Duration::from_secs(30),
            hold: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Goal {
    /// Learn the speed of the current number of connections.
    Baseline,
    /// Find out if the current number beats `previous`, which reached `speed`.
    Trial { previous: u32, speed: f64 },
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Measuring {
        goal: Goal,
        settled_at: Instant,
        /// Time and byte count when the measurement began.
        begun: Option<(Instant, u64)>,
    },
    Waiting {
        until: Instant,
    },
}

#[derive(Debug)]
pub(crate) struct Controller {
    tuning: Tuning,
    /// Set if the user chose the number of connections.
    fixed: Option<u32>,
    limit: u32,
    max: u32,
    step: u32,
    phase: Phase,
    /// The current limit is based on evidence, not just on where we started.
    proven: bool,
}

impl Controller {
    pub fn new(fixed: Option<u32>, start: u32, max: u32, tuning: Tuning, now: Instant) -> Self {
        let max = max.max(1);
        let limit = fixed.unwrap_or(start).clamp(1, max);
        Self {
            phase: baseline(now, &tuning),
            tuning,
            fixed,
            limit,
            max,
            step: limit,
            proven: false,
        }
    }

    /// How many connections to use now.
    pub fn limit(&self) -> u32 {
        self.limit
    }

    /// The number worth remembering for this server, if there is one.
    pub fn learned(&self) -> Option<u32> {
        (self.fixed.is_none() && self.proven).then_some(self.limit)
    }

    /// The user chose a number, or `None` to find the best one automatically.
    pub fn set_fixed(&mut self, fixed: Option<u32>, now: Instant) {
        self.fixed = fixed;
        if let Some(n) = fixed {
            self.limit = n.clamp(1, self.max);
        }
        self.proven = false;
        self.step = (self.limit / 4).max(1);
        self.phase = baseline(now, &self.tuning);
    }

    /// Feeds in the current state. Call several times per second.
    ///
    /// `received` counts all bytes so far and `active` the connections transferring now.
    pub fn update(&mut self, now: Instant, received: u64, active: u32) {
        match self.phase {
            Phase::Waiting { until } => {
                if now >= until {
                    if let Some(n) = self.fixed {
                        self.limit = n.clamp(1, self.max);
                        self.phase = Phase::Waiting {
                            until: now + self.tuning.hold,
                        };
                    } else {
                        self.step = (self.limit / 4).max(1);
                        self.phase = baseline(now, &self.tuning);
                    }
                }
            }
            Phase::Measuring { .. } if self.fixed.is_some() => {}
            Phase::Measuring {
                goal,
                settled_at,
                begun,
            } => {
                if active < self.limit {
                    // Not what we want to measure; start over once all are running.
                    self.phase = Phase::Measuring {
                        goal,
                        settled_at: now + self.tuning.settle,
                        begun: None,
                    };
                    return;
                }
                let Some((since, bytes)) = begun else {
                    if now >= settled_at {
                        self.phase = Phase::Measuring {
                            goal,
                            settled_at,
                            begun: Some((now, received)),
                        };
                    }
                    return;
                };
                let elapsed = now - since;
                if elapsed < self.tuning.measure {
                    return;
                }
                let speed = received.saturating_sub(bytes) as f64 / elapsed.as_secs_f64();
                self.measured(goal, speed, now);
            }
        }
    }

    fn measured(&mut self, goal: Goal, speed: f64, now: Instant) {
        match goal {
            Goal::Baseline => self.grow(self.limit, speed, now),
            Goal::Trial {
                previous,
                speed: before,
            } => {
                let added = f64::from(self.limit - previous);
                // Far up, even a perfect extra connection adds less than `gain`, so ask
                // for at most half of what perfect scaling would give.
                let needed = (self.tuning.gain * added).min(added / f64::from(previous) / 2.0);
                let gain = if before > 0.0 {
                    speed / before - 1.0
                } else {
                    f64::from(u8::from(speed > 0.0))
                };
                tracing::debug!(from = previous, to = self.limit, gain, needed, "measured");
                self.proven = true;
                if gain >= needed {
                    self.grow(self.limit, speed, now);
                } else {
                    self.limit = previous;
                    // No gain at all means that something else is the bottleneck.
                    self.step = if gain < needed / 4.0 {
                        0
                    } else {
                        self.step / 2
                    };
                    self.grow(previous, before, now);
                }
            }
        }
    }

    /// Tries more connections than `current`, which reached `speed`.
    fn grow(&mut self, current: u32, speed: f64, now: Instant) {
        let target = (current + self.step).min(self.max);
        if target == current {
            self.proven |= current == self.max;
            self.phase = Phase::Waiting {
                until: now + self.tuning.steady,
            };
            return;
        }
        self.limit = target;
        self.phase = Phase::Measuring {
            goal: Goal::Trial {
                previous: current,
                speed,
            },
            settled_at: now + self.tuning.settle,
            begun: None,
        };
    }

    /// The server refused a connection while `working` others were fine.
    pub fn pushed_back(&mut self, working: u32, now: Instant) {
        self.limit = if working > 0 && working < self.limit {
            working
        } else {
            (self.limit / 2).max(1)
        };
        self.proven = true;
        self.phase = Phase::Waiting {
            until: now + self.tuning.hold,
        };
    }
}

fn baseline(now: Instant, tuning: &Tuning) -> Phase {
    Phase::Measuring {
        goal: Goal::Baseline,
        settled_at: now + tuning.settle,
        begun: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the controller against a server whose total speed depends on the number of
    /// connections. Returns the limit after each simulated second.
    fn simulate(
        controller: &mut Controller,
        start: Instant,
        seconds: u32,
        noise: f64,
        speed: impl Fn(u32) -> f64,
    ) -> Vec<u32> {
        let mut random = fastrand::Rng::with_seed(7);
        let mut received = 0.0;
        let mut limits = Vec::new();
        for tick in 1..=seconds * 10 {
            let factor = 1.0 + noise * (random.f64() * 2.0 - 1.0);
            received += speed(controller.limit()) * factor / 10.0;
            let now = start + Duration::from_millis(100) * tick;
            controller.update(now, received as u64, controller.limit());
            if tick % 10 == 0 {
                limits.push(controller.limit());
            }
        }
        limits
    }

    fn adaptive(start: u32, now: Instant) -> Controller {
        Controller::new(None, start, 16, Tuning::default(), now)
    }

    #[test]
    fn reaches_the_maximum_quickly_when_every_connection_helps() {
        let now = Instant::now();
        for noise in [0.0, 0.2] {
            let mut c = adaptive(4, now);
            let limits = simulate(&mut c, now, 10, noise, |n| 1e6 * f64::from(n));
            assert_eq!(limits.last(), Some(&16), "{limits:?}");
            assert_eq!(c.learned(), Some(16));
        }
    }

    #[test]
    fn stays_low_when_the_line_is_full() {
        let now = Instant::now();
        for noise in [0.0, 0.2] {
            let mut c = adaptive(4, now);
            let limits = simulate(&mut c, now, 25, noise, |_| 10e6);
            assert!(limits[24] <= 5, "{limits:?}");
        }
    }

    #[test]
    fn settles_near_the_point_where_gains_flatten() {
        let now = Instant::now();
        for best in [6, 10, 12] {
            let mut c = adaptive(4, now);
            let limits = simulate(&mut c, now, 25, 0.05, |n| 1e6 * f64::from(n.min(best)));
            let last = limits[24];
            assert!(last + 2 >= best && last <= best + 2, "{best}: {limits:?}");
        }
    }

    #[test]
    fn undoes_a_step_that_makes_things_worse() {
        let now = Instant::now();
        let mut c = adaptive(8, now);
        simulate(&mut c, now, 20, 0.0, |n| {
            if n > 8 { 2e6 } else { 1e6 * f64::from(n) }
        });
        assert_eq!(c.limit(), 8);
    }

    #[test]
    fn pushback_is_immediate_and_temporary() {
        let now = Instant::now();
        let mut c = adaptive(8, now);
        c.pushed_back(3, now);
        assert_eq!(c.limit(), 3);
        c.pushed_back(0, now);
        assert_eq!(c.limit(), 1);
        c.pushed_back(0, now);
        assert_eq!(c.limit(), 1);
        let limits = simulate(&mut c, now, 60, 0.0, |n| 1e6 * f64::from(n));
        assert_eq!(limits[25], 1, "{limits:?}");
        assert!(limits[59] > 1, "{limits:?}");
    }

    #[test]
    fn a_fixed_number_is_kept_except_after_pushback() {
        let now = Instant::now();
        let mut c = Controller::new(Some(6), 4, 16, Tuning::default(), now);
        simulate(&mut c, now, 40, 0.0, |n| 1e6 * f64::from(n));
        assert_eq!((c.limit(), c.learned()), (6, None));
        let later = now + Duration::from_secs(40);
        c.pushed_back(2, later);
        assert_eq!(c.limit(), 2);
        simulate(&mut c, later, 40, 0.0, |n| 1e6 * f64::from(n));
        assert_eq!(c.limit(), 6);
        c.set_fixed(None, later);
        simulate(&mut c, later, 20, 0.0, |n| 1e6 * f64::from(n));
        assert_eq!(c.limit(), 16);
    }

    #[test]
    fn does_not_measure_while_connections_are_missing() {
        let now = Instant::now();
        let mut c = adaptive(4, now);
        for i in 0..100 {
            c.update(now + Duration::from_millis(100) * i, 0, 2);
        }
        assert_eq!((c.limit(), c.learned()), (4, None));
    }
}

//! Makes room for other programs that use the network ("smart mode").

/// Decides on a speed limit from our own traffic and that of the whole computer.
#[derive(Debug, Default)]
pub(crate) struct SmartLimiter {
    /// Highest total speed seen recently: an estimate of what the line can do.
    peak: f64,
    limit: Option<f64>,
    quiet: u32,
}

impl SmartLimiter {
    /// Other traffic above this part of the line's speed counts as heavy.
    const HEAVY: f64 = 0.1;
    /// We always keep this part of the line.
    const FLOOR: f64 = 0.1;
    /// Updates without heavy traffic before we speed up again.
    const PATIENCE: u32 = 3;

    /// Call once per second with speeds in bytes per second. Returns the new limit.
    pub fn update(&mut self, ours: u64, total: u64) -> Option<u64> {
        let (ours, total) = (ours as f64, total as f64);
        // Slowly forget, so that moving from a fast to a slow network is noticed.
        self.peak = (self.peak * 0.998).max(total);
        // Our count is payload only; headers add a few percent on the wire.
        let others = (total - ours * 1.06).max(0.0);
        if others > (self.peak * Self::HEAVY).max(50_000.0) {
            self.quiet = 0;
            let current = self.limit.unwrap_or(ours).min(ours.max(1.0) * 1.2);
            self.limit = Some((current * 0.7).max(self.peak * Self::FLOOR));
        } else {
            self.quiet += 1;
            if self.quiet >= Self::PATIENCE {
                self.limit = self.limit.map(|l| l * 1.4).filter(|l| *l < self.peak * 1.2);
            }
        }
        self.limit.map(|l| l as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_room_and_takes_it_back() {
        let line = 10_000_000.0;
        let mut smart = SmartLimiter::default();
        let mut ours = line;
        for _ in 0..5 {
            assert_eq!(smart.update(ours as u64, (ours * 1.04) as u64), None);
        }
        // Somebody starts a video call that needs 30 percent of the line.
        for _ in 0..10 {
            let limit = smart.update(ours as u64, (ours + 3_000_000.0) as u64);
            ours = limit.map_or(line, |l| l as f64).min(line - 3_000_000.0);
        }
        assert!(ours < 0.2 * line, "{ours}");
        assert!(ours >= 0.09 * line, "never down to nothing: {ours}");
        // The call ends.
        let mut limit = Some(0);
        for _ in 0..20 {
            limit = smart.update(ours as u64, ours as u64);
            ours = limit.map_or(line, |l| l as f64).min(line);
        }
        assert_eq!(limit, None);
    }

    #[test]
    fn light_traffic_is_ignored() {
        let mut smart = SmartLimiter::default();
        for _ in 0..20 {
            assert_eq!(smart.update(5_000_000, 5_200_000), None);
        }
    }
}

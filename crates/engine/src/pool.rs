//! Chooses between alternatives: mirrors, server addresses and network interfaces.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::events::SpeedMeter;

/// Equivalent ways to fetch data, with what we learned about each.
#[derive(Debug)]
pub(crate) struct Pool<T> {
    entries: Vec<Entry<T>>,
}

#[derive(Debug)]
pub(crate) struct Entry<T> {
    pub item: T,
    /// Connections using this entry now.
    active: u32,
    /// Bytes that arrived this way. Connections add to it.
    pub received: Arc<AtomicU64>,
    meter: SpeedMeter,
    /// Best recent total speed, which estimates the capacity.
    capacity: f64,
    pub failures: u32,
    disabled: bool,
}

impl<T> Entry<T> {
    pub fn active(&self) -> u32 {
        self.active
    }

    /// Whether anything ever arrived this way.
    pub fn delivered(&self) -> bool {
        self.received.load(Ordering::Relaxed) > 0
    }

    /// Whether a failure may well be this entry's fault.
    pub fn is_suspect(&self) -> bool {
        !self.delivered() || self.failures >= 3
    }
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T> Pool<T> {
    pub fn add(&mut self, item: T) -> usize {
        self.entries.push(Entry {
            item,
            active: 0,
            received: Arc::default(),
            meter: SpeedMeter::default(),
            capacity: 0.0,
            failures: 0,
            disabled: false,
        });
        self.entries.len() - 1
    }

    pub fn get(&self, index: usize) -> &Entry<T> {
        &self.entries[index]
    }

    pub fn get_mut(&mut self, index: usize) -> &mut Entry<T> {
        &mut self.entries[index]
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Entry<T>> {
        self.entries.iter_mut()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &Entry<T>)> {
        self.entries.iter().enumerate()
    }

    /// Number of entries that may still be used.
    pub fn usable(&self) -> usize {
        self.entries.iter().filter(|e| !e.disabled).count()
    }

    pub fn disable(&mut self, index: usize) {
        self.entries[index].disabled = true;
    }

    pub fn is_usable(&self, index: usize) -> bool {
        !self.entries[index].disabled
    }

    /// The entry the next connection should use, among those `allowed`.
    ///
    /// Unused entries come first, so that each is tried and none lies idle. After that,
    /// connections are spread in proportion to the speed each entry reached.
    pub fn pick(&self, allowed: impl Fn(usize, &T) -> bool) -> Option<usize> {
        let candidates: Vec<(usize, &Entry<T>)> = self
            .iter()
            .filter(|(i, e)| !e.disabled && allowed(*i, &e.item))
            .collect();
        if let Some((index, _)) = candidates
            .iter()
            .filter(|(_, e)| e.active == 0)
            .min_by_key(|(_, e)| e.failures)
        {
            return Some(*index);
        }
        let known: Vec<f64> = candidates
            .iter()
            .map(|(_, e)| e.capacity)
            .filter(|&c| c > 0.0)
            .collect();
        // Entries without a measurement yet are taken to be average.
        let average = if known.is_empty() {
            1.0
        } else {
            known.iter().sum::<f64>() / known.len() as f64
        };
        let score = |e: &Entry<T>| {
            let capacity = if e.capacity > 0.0 {
                e.capacity
            } else {
                average
            };
            capacity / f64::from(e.active + 1) / f64::from(e.failures + 1)
        };
        candidates
            .into_iter()
            .max_by(|(i, a), (j, b)| score(a).total_cmp(&score(b)).then(j.cmp(i)))
            .map(|(index, _)| index)
    }

    /// How many connections each usable entry should give up so that all get a fair share.
    /// For when entries are added while everything is busy.
    pub fn surplus(&self) -> Vec<(usize, u32)> {
        let active: u32 = self.entries.iter().map(|e| e.active).sum();
        let fair = active.div_ceil(self.usable().max(1) as u32);
        self.iter()
            .map(|(i, e)| (i, e.active.saturating_sub(fair)))
            .filter(|&(_, surplus)| surplus > 0)
            .collect()
    }

    pub fn connected(&mut self, index: usize) {
        self.entries[index].active += 1;
    }

    pub fn disconnected(&mut self, index: usize) {
        self.entries[index].active -= 1;
    }

    /// Updates the speed estimates. Call several times per second.
    pub fn measure(&mut self, now: Instant) {
        for entry in &mut self.entries {
            let received = entry.received.load(Ordering::Relaxed);
            let speed = entry.meter.update(now, received) as f64;
            // Forget about half of an old record in ten seconds.
            entry.capacity = (entry.capacity * 0.993).max(speed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn every_entry_is_tried_first() {
        let mut pool = Pool::default();
        for name in ["a", "b", "c"] {
            pool.add(name);
        }
        let mut order = Vec::new();
        for _ in 0..6 {
            let i = pool.pick(|_, _| true).unwrap();
            pool.connected(i);
            order.push(i);
        }
        assert_eq!(order, [0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn connections_follow_capacity() {
        let mut pool = Pool::default();
        let (fast, slow) = (pool.add("fast"), pool.add("slow"));
        let start = Instant::now();
        for tick in 0..50 {
            pool.get(fast).received.fetch_add(900, Ordering::Relaxed);
            pool.get(slow).received.fetch_add(100, Ordering::Relaxed);
            pool.measure(start + Duration::from_millis(100) * tick);
        }
        for _ in 0..10 {
            let i = pool.pick(|_, _| true).unwrap();
            pool.connected(i);
        }
        assert_eq!((pool.get(fast).active, pool.get(slow).active), (9, 1));
    }

    #[test]
    fn newcomers_get_a_fair_share() {
        let mut pool = Pool::default();
        let old = pool.add("old");
        for _ in 0..8 {
            pool.connected(old);
        }
        assert_eq!(pool.surplus(), []);
        pool.add("new");
        pool.add("newer");
        assert_eq!(pool.surplus(), [(old, 5)]);
    }

    #[test]
    fn disabled_and_excluded_entries_are_skipped() {
        let mut pool = Pool::default();
        let (a, b, c) = (pool.add(1), pool.add(2), pool.add(3));
        pool.disable(a);
        assert_eq!(pool.pick(|_, &item| item != 2), Some(c));
        assert_eq!(pool.usable(), 2);
        pool.disable(b);
        pool.disable(c);
        assert_eq!(pool.pick(|_, _| true), None);
    }

    #[test]
    fn failures_make_an_entry_less_attractive() {
        let mut pool = Pool::default();
        let (bad, good) = (pool.add("bad"), pool.add("good"));
        pool.get_mut(bad).failures = 1;
        assert_eq!(pool.pick(|_, _| true), Some(good));
    }
}

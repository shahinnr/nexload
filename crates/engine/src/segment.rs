//! The segment map: which bytes are done, in progress, or still to do.
//!
//! Pure bookkeeping without I/O. The coordinator is its only owner; a connection
//! sees its own segment through a [`Lease`].

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub type SegmentId = u64;

/// A connection's view of the segment it is downloading.
///
/// `end` may move down while the connection works, when another connection takes
/// over the tail. A connection that reads `end` just before it moves can write a few
/// bytes past it. That is harmless: both connections write identical bytes there.
#[derive(Debug, Clone)]
pub struct Lease {
    /// Distinguishes several connections working on one segment.
    pub id: u64,
    pub segment: SegmentId,
    pub start: u64,
    end: Arc<AtomicU64>,
    received: Arc<AtomicU64>,
}

impl Lease {
    pub fn end(&self) -> u64 {
        self.end.load(Ordering::Acquire)
    }

    /// First byte that has not arrived yet.
    pub fn position(&self) -> u64 {
        self.received.load(Ordering::Acquire)
    }

    /// Reports that everything before `position` has arrived, written or not.
    pub fn set_received(&self, position: u64) {
        self.received.store(position, Ordering::Release);
    }
}

#[derive(Debug)]
struct Segment {
    id: SegmentId,
    start: u64,
    /// Everything in `start..written` is in the file.
    written: u64,
    /// Exclusive.
    end: u64,
    /// More than one only in the end game.
    leases: Vec<Lease>,
}

impl Segment {
    /// First byte that has not arrived on any connection.
    fn position(&self) -> u64 {
        let received = self.leases.iter().map(Lease::position).max().unwrap_or(0);
        received.clamp(self.written, self.end)
    }
}

/// A contiguous part of the file, as persisted and as shown to users.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentProgress {
    pub start: u64,
    /// Everything in `start..written` is in the file.
    pub written: u64,
    /// Exclusive.
    pub end: u64,
    /// A connection is working on this segment now.
    pub active: bool,
}

#[derive(Debug)]
pub struct SegmentMap {
    /// Sorted, contiguous, covering the whole file.
    segments: Vec<Segment>,
    next_id: SegmentId,
    next_lease: u64,
}

impl SegmentMap {
    /// Splits a file of `total` bytes into up to `pieces` equal segments, none of them
    /// smaller than `min_split` unless the file is.
    pub fn new(total: u64, pieces: usize, min_split: u64) -> Self {
        let pieces = (total / min_split.max(1)).clamp(1, pieces.max(1) as u64);
        let bounds: Vec<u64> = (0..=pieces)
            .map(|i| (u128::from(total) * u128::from(i) / u128::from(pieces)) as u64)
            .collect();
        Self::build(bounds.windows(2).map(|w| (w[0], w[0], w[1])))
    }

    /// Rebuilds a map from persisted progress.
    ///
    /// Returns `None` unless the segments cover exactly `0..total`.
    pub fn restore(total: u64, saved: &[SegmentProgress]) -> Option<Self> {
        let mut expected = 0;
        for s in saved {
            if s.start != expected || s.written < s.start || s.written > s.end {
                return None;
            }
            expected = s.end;
        }
        if expected != total || saved.is_empty() {
            return None;
        }
        Some(Self::build(
            saved.iter().map(|s| (s.start, s.written, s.end)),
        ))
    }

    fn build(parts: impl Iterator<Item = (u64, u64, u64)>) -> Self {
        let segments: Vec<Segment> = parts
            .enumerate()
            .map(|(id, (start, written, end))| Segment {
                id: id as SegmentId,
                start,
                written,
                end,
                leases: Vec::new(),
            })
            .collect();
        Self {
            next_id: segments.len() as SegmentId,
            segments,
            next_lease: 0,
        }
    }

    /// Finds work for a free connection.
    ///
    /// Prefers an unfinished segment nobody works on. Otherwise steals the second half
    /// of the largest remaining segment, if both halves are at least `min_split` long.
    pub fn lease(&mut self, min_split: u64) -> Option<Lease> {
        let free = self
            .segments
            .iter()
            .position(|s| s.leases.is_empty() && s.written < s.end);
        if let Some(index) = free {
            return Some(self.assign(index));
        }

        let (victim, position) = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.leases.is_empty())
            .map(|(i, s)| (i, s.position()))
            .max_by_key(|&(i, position)| self.segments[i].end - position)?;
        let end = self.segments[victim].end;
        let remaining = end - position;
        if remaining / 2 < min_split.max(1) {
            return None;
        }
        let middle = position + remaining / 2;
        let segment = &mut self.segments[victim];
        segment.end = middle;
        for lease in &segment.leases {
            lease.end.store(middle, Ordering::Release);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.segments.insert(
            victim + 1,
            Segment {
                id,
                start: middle,
                written: middle,
                end,
                leases: Vec::new(),
            },
        );
        Some(self.assign(victim + 1))
    }

    /// Finds work so that the file fills up from the beginning, in steps of `block`.
    ///
    /// The last `tail` bytes are fetched right after the first block, for formats that
    /// keep their index there.
    pub fn lease_in_order(&mut self, block: u64, tail: u64, min_split: u64) -> Option<Lease> {
        let total = self.segments.last().map_or(0, |s| s.end);
        let open = |s: &Segment| s.leases.is_empty() && s.written < s.end;
        let Some(first) = self.segments.iter().position(open) else {
            // Everything is being worked on, so share what is left of it.
            return self.lease(min_split);
        };
        let tail_start = total.saturating_sub(tail);
        let head_is_taken =
            self.segments[0].written == self.segments[0].end || !self.segments[0].leases.is_empty();
        if tail > 0 && head_is_taken {
            let late = |s: &Segment| open(s) && s.end > tail_start;
            if let Some(index) = self.segments.iter().position(late) {
                let start = self.segments[index].written;
                if start < tail_start {
                    self.split_free(index, tail_start);
                    return Some(self.assign(index + 1));
                }
                return Some(self.assign(index));
            }
        }
        let cut = self.segments[first].written.saturating_add(block.max(1));
        if cut < self.segments[first].end {
            self.split_free(first, cut);
        }
        Some(self.assign(first))
    }

    /// Divides a segment nobody works on at `middle`, which must lie in its open part.
    fn split_free(&mut self, index: usize, middle: u64) {
        let segment = &mut self.segments[index];
        debug_assert!(segment.leases.is_empty());
        debug_assert!(segment.written < middle && middle < segment.end);
        let end = std::mem::replace(&mut segment.end, middle);
        let id = self.next_id;
        self.next_id += 1;
        self.segments.insert(
            index + 1,
            Segment {
                id,
                start: middle,
                written: middle,
                end,
                leases: Vec::new(),
            },
        );
    }

    /// Whether `start..end` is completely in the file.
    pub fn is_written(&self, start: u64, end: u64) -> bool {
        self.segments
            .iter()
            .filter(|s| s.start < end && s.end > start)
            .all(|s| s.written >= s.end.min(end))
    }

    fn assign(&mut self, index: usize) -> Lease {
        let segment = &mut self.segments[index];
        self.next_lease += 1;
        let lease = Lease {
            id: self.next_lease,
            segment: segment.id,
            start: segment.written,
            end: Arc::new(AtomicU64::new(segment.end)),
            received: Arc::new(AtomicU64::new(segment.written)),
        };
        segment.leases.push(lease.clone());
        lease
    }

    /// Gives a second connection the unwritten part of a segment that is already being
    /// fetched. Whichever copy finishes first wins.
    ///
    /// `urgency` rates segments by their current connection; `None` excludes a segment.
    pub fn duplicate(&mut self, urgency: impl Fn(&Lease) -> Option<f64>) -> Option<Lease> {
        let (index, _) = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.leases.len() == 1 && s.written < s.end)
            .filter_map(|(i, s)| Some((i, urgency(&s.leases[0])?)))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        Some(self.assign(index))
    }

    /// Records that `offset..offset + len` is in the file. Returns how many of those
    /// bytes are new.
    pub fn written(&mut self, id: SegmentId, offset: u64, len: u64) -> u64 {
        let Some(segment) = self.segments.iter_mut().find(|s| s.id == id) else {
            return 0;
        };
        // Writes of one segment arrive in order, so a gap would be a bug. Ignoring it
        // is safe: the bytes are simply downloaded again.
        debug_assert!(offset <= segment.written);
        if offset > segment.written {
            return 0;
        }
        // The segment may have been shortened below `written` plus this write.
        let position = (offset + len).min(segment.end).max(segment.written);
        let gained = position - segment.written;
        segment.written = position;
        gained
    }

    /// Takes a segment back from a connection, finished or not.
    pub fn release(&mut self, lease: u64) {
        for segment in &mut self.segments {
            segment.leases.retain(|l| l.id != lease);
        }
    }

    pub fn is_segment_complete(&self, id: SegmentId) -> bool {
        self.segments
            .iter()
            .any(|s| s.id == id && s.written == s.end)
    }

    pub fn bytes_written(&self) -> u64 {
        self.segments.iter().map(|s| s.written - s.start).sum()
    }

    pub fn is_complete(&self) -> bool {
        self.segments.iter().all(|s| s.written == s.end)
    }

    /// Current progress. Neighbouring finished segments are merged, so the result stays
    /// short even after many steals.
    pub fn progress(&self) -> Vec<SegmentProgress> {
        let mut result: Vec<SegmentProgress> = Vec::with_capacity(self.segments.len());
        for s in &self.segments {
            let next = SegmentProgress {
                start: s.start,
                written: s.written,
                end: s.end,
                active: !s.leases.is_empty(),
            };
            match result.last_mut() {
                Some(last)
                    if last.written == last.end
                        && next.written == next.end
                        && !last.active
                        && !next.active =>
                {
                    last.written = next.written;
                    last.end = next.end;
                }
                _ => result.push(next),
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const MIN: u64 = 1;

    #[test]
    fn in_order_the_beginning_comes_first_and_the_index_second() {
        let mut map = SegmentMap::new(100, 1, MIN);
        let ranges: Vec<_> = (0..5)
            .map(|_| map.lease_in_order(10, 20, MIN).unwrap())
            .map(|l| (l.start, l.end()))
            .collect();
        assert_eq!(ranges, [(0, 10), (80, 100), (10, 20), (20, 30), (30, 40)]);
        assert_covers(&map, 100);

        let mut map = SegmentMap::new(100, 4, MIN);
        let first = map.lease_in_order(40, 0, MIN).unwrap();
        assert_eq!((first.start, first.end()), (0, 25));
        map.written(first.segment, 0, 25);
        assert!(map.is_written(0, 25) && map.is_written(5, 10));
        assert!(!map.is_written(0, 26) && !map.is_written(30, 31));
    }

    #[test]
    fn in_order_shares_the_rest_when_nothing_is_open() {
        let mut map = SegmentMap::new(100, 1, MIN);
        let a = map.lease_in_order(200, 0, MIN).unwrap();
        let b = map.lease_in_order(200, 0, MIN).unwrap();
        assert_eq!((a.start, a.end(), b.start, b.end()), (0, 50, 50, 100));
    }

    fn assert_covers(map: &SegmentMap, total: u64) {
        let mut expected = 0;
        for s in &map.segments {
            assert_eq!(s.start, expected);
            assert!(s.start <= s.written && s.written <= s.end);
            expected = s.end;
        }
        assert_eq!(expected, total);
    }

    #[test]
    fn small_files_are_not_split_needlessly() {
        assert_eq!(SegmentMap::new(10, 8, 100).segments.len(), 1);
        assert_eq!(SegmentMap::new(250, 8, 100).segments.len(), 2);
        assert_eq!(SegmentMap::new(8000, 8, 100).segments.len(), 8);
    }

    #[test]
    fn empty_file_is_complete_at_once() {
        let mut map = SegmentMap::new(0, 8, 100);
        assert!(map.is_complete());
        assert!(map.lease(MIN).is_none());
    }

    #[test]
    fn steals_half_of_the_largest_remainder() {
        let mut map = SegmentMap::new(1000, 2, 10);
        const MIN: u64 = 10;
        let a = map.lease(MIN).unwrap();
        let b = map.lease(MIN).unwrap();
        assert_eq!((a.start, a.end()), (0, 500));
        assert_eq!((b.start, b.end()), (500, 1000));

        // Bytes that arrived but are not written yet must not be handed out again.
        b.set_received(900);
        a.set_received(100);
        let c = map.lease(MIN).unwrap();
        assert_eq!((c.start, c.end()), (300, 500));
        assert_eq!(a.end(), 300);
        assert_covers(&map, 1000);
    }

    #[test]
    fn refuses_to_steal_tiny_pieces() {
        let mut map = SegmentMap::new(100, 1, 40);
        let a = map.lease(40).unwrap();
        a.set_received(30);
        assert!(map.lease(40).is_none());
    }

    #[test]
    fn released_segment_continues_where_it_stopped() {
        let mut map = SegmentMap::new(100, 1, 100);
        let a = map.lease(MIN).unwrap();
        assert_eq!(map.written(a.segment, 0, 60), 60);
        map.release(a.id);
        let b = map.lease(MIN).unwrap();
        assert_eq!((b.start, b.end()), (60, 100));
        // Overlapping and overlong writes count only once.
        assert_eq!(map.written(b.segment, 50, 100), 40);
        assert!(map.is_complete());
    }

    #[test]
    fn duplicated_segment_is_counted_once() {
        let mut map = SegmentMap::new(200, 2, 100);
        let a = map.lease(MIN).unwrap();
        let b = map.lease(MIN).unwrap();
        map.written(a.segment, 0, 40);
        assert!(map.duplicate(|_| None).is_none());
        let urgency = |l: &Lease| Some(if l.id == a.id { 2.0 } else { 1.0 });
        let copy = map.duplicate(urgency).unwrap();
        assert_eq!((copy.segment, copy.start, copy.end()), (a.segment, 40, 100));

        // Both write the same area; the slower one adds nothing new.
        assert_eq!(map.written(copy.segment, 40, 30), 30);
        assert_eq!(map.written(a.segment, 40, 10), 0);
        assert_eq!(map.written(copy.segment, 70, 30), 30);
        assert!(map.is_segment_complete(a.segment));
        assert!(!map.is_segment_complete(b.segment));
        map.release(copy.id);
        assert!(map.progress()[0].active, "the first copy is still running");
        map.release(a.id);
        assert!(!map.progress()[0].active);
    }

    #[test]
    fn restore_rejects_inconsistent_data() {
        let part = |start, written, end| SegmentProgress {
            start,
            written,
            end,
            active: false,
        };
        assert!(SegmentMap::restore(10, &[part(0, 3, 5), part(5, 5, 10)]).is_some());
        assert!(SegmentMap::restore(10, &[]).is_none());
        assert!(SegmentMap::restore(10, &[part(0, 3, 5)]).is_none());
        assert!(SegmentMap::restore(10, &[part(0, 3, 5), part(6, 6, 10)]).is_none());
        assert!(SegmentMap::restore(10, &[part(0, 11, 10)]).is_none());
    }

    #[test]
    fn progress_merges_finished_neighbours() {
        let mut map = SegmentMap::new(400, 4, 1);
        for _ in 0..3 {
            let lease = map.lease(MIN).unwrap();
            map.written(lease.segment, lease.start, 100);
            map.release(lease.id);
        }
        let progress = map.progress();
        assert_eq!(progress.len(), 2);
        assert_eq!((progress[0].start, progress[0].end), (0, 300));
        let restored = SegmentMap::restore(400, &progress).unwrap();
        assert_eq!(restored.bytes_written(), 300);
    }

    proptest! {
        /// Connections progress, fail and steal in random order. Every byte must be
        /// written, and the map must stay consistent throughout.
        #[test]
        fn random_schedules_cover_every_byte(
            total in 1u64..5000,
            pieces in 1usize..9,
            min_split in 1u64..200,
            steps in prop::collection::vec((0usize..8, 1u64..400, 0u8..10), 0..300),
        ) {
            let mut map = SegmentMap::new(total, pieces, min_split);
            let mut file = vec![false; total as usize];
            let mut connections: Vec<Option<(Lease, u64)>> = (0..8).map(|_| None).collect();
            let mut counted = 0;
            // After the random part, everyone works normally until the file is done.
            let finishing = (0usize..).map(|i| (i % 8, 400, 1));
            for (slot, amount, action) in steps.into_iter().chain(finishing) {
                if map.is_complete() {
                    break;
                }
                match connections[slot].take() {
                    None => {
                        connections[slot] = map.lease(min_split).map(|lease| {
                            let position = lease.start;
                            (lease, position)
                        });
                    }
                    Some((lease, _)) if action == 0 => map.release(lease.id),
                    Some((lease, position)) => {
                        let end = lease.end().min(position + amount);
                        if end > position {
                            file[position as usize..end as usize].fill(true);
                            lease.set_received(end);
                            counted += map.written(lease.segment, position, end - position);
                        }
                        if end >= lease.end() {
                            map.release(lease.id);
                        } else {
                            connections[slot] = Some((lease, end));
                        }
                    }
                }
                assert_covers(&map, total);
            }
            prop_assert!(file.iter().all(|&b| b));
            prop_assert_eq!(counted, total);
            prop_assert_eq!(map.bytes_written(), total);
        }
    }
}

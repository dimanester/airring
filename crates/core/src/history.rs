//! Per-BSSID signal history (SPEC.md §1.1 `history`).
//!
//! [`History`] keeps, for every BSSID, a ring buffer of [`Sample`]s
//! (monotonic time in ms, RSSI in dBm), oldest first. The engine pushes
//! one sample per BSS per scan with [`History::push_scan`]; the history
//! graph iterates a series with [`History::series`] or
//! [`History::window`], and the readouts use [`History::stats`].
//!
//! Bounds (all enforced on every push):
//!
//! * at most `max_samples` samples per BSSID (default
//!   [`DEFAULT_MAX_SAMPLES`] = 1800, 30 min at one scan per second; at
//!   the default 5 s interval the age bound applies first);
//! * no sample older than `max_age_ms` (default [`DEFAULT_MAX_AGE_MS`] =
//!   30 min) relative to the newest time pushed;
//! * at most `max_series` BSSIDs (default [`DEFAULT_MAX_SERIES`] = 512);
//!   when a new BSSID would exceed it, the series whose newest sample is
//!   the oldest is forgotten first.
//!
//! Memory bound: a [`Sample`] is 16 bytes, so the defaults hold at most
//! 512 × 1800 × 16 B ≈ 14.1 MiB of samples (plus the map overhead) in the
//! worst case of 512 BSSIDs heard on every scan at one scan per second;
//! [`History::memory_bound_bytes`] computes it for any limits. Typical use
//! (40 BSSIDs, 5 s scans, 30 min) is about 40 × 360 × 16 B ≈ 225 KiB.
//! Nothing is persisted across runs.

use std::collections::{BTreeMap, VecDeque};

use crate::bss::Bss;
use crate::mac::Mac;

/// Default number of samples kept per BSSID.
pub const DEFAULT_MAX_SAMPLES: usize = 1800;
/// Default maximum age of a sample, ms (30 min).
pub const DEFAULT_MAX_AGE_MS: u64 = 30 * 60 * 1000;
/// Default maximum number of BSSIDs with a series.
pub const DEFAULT_MAX_SERIES: usize = 512;

/// One signal sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sample {
    /// Monotonic time, ms (the engine's clock, as `Bss::last_seen_ms`).
    pub t_ms: u64,
    /// Signal level, dBm.
    pub rssi_dbm: i32,
}

/// Statistics over a window of samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    /// Number of samples in the window (at least 1).
    pub count: usize,
    /// Weakest level, dBm.
    pub min_dbm: i32,
    /// Strongest level, dBm.
    pub max_dbm: i32,
    /// Arithmetic mean of the dBm values.
    pub avg_dbm: f32,
    /// The newest sample in the window.
    pub last: Sample,
}

/// Per-BSSID ring buffers of signal samples; see the module docs.
#[derive(Clone, Debug)]
pub struct History {
    series: BTreeMap<Mac, VecDeque<Sample>>,
    max_samples: usize,
    max_age_ms: u64,
    max_series: usize,
    /// The newest time pushed so far (the age bound is relative to it).
    newest_ms: u64,
}

impl Default for History {
    fn default() -> History {
        History::new()
    }
}

impl History {
    /// An empty history with the default limits.
    pub fn new() -> History {
        History::with_limits(DEFAULT_MAX_SAMPLES, DEFAULT_MAX_AGE_MS, DEFAULT_MAX_SERIES)
    }

    /// An empty history with explicit limits (each at least 1).
    pub fn with_limits(max_samples: usize, max_age_ms: u64, max_series: usize) -> History {
        History {
            series: BTreeMap::new(),
            max_samples: max_samples.max(1),
            max_age_ms: max_age_ms.max(1),
            max_series: max_series.max(1),
            newest_ms: 0,
        }
    }

    /// Samples kept per BSSID at most.
    pub fn max_samples(&self) -> usize {
        self.max_samples
    }

    /// Maximum sample age, ms.
    pub fn max_age_ms(&self) -> u64 {
        self.max_age_ms
    }

    /// BSSIDs kept at most.
    pub fn max_series(&self) -> usize {
        self.max_series
    }

    /// Upper bound of the sample storage in bytes for the current limits
    /// (`max_series × max_samples × size_of::<Sample>()`), without the
    /// map and allocator overhead.
    pub fn memory_bound_bytes(&self) -> usize {
        self.max_series
            .saturating_mul(self.max_samples)
            .saturating_mul(std::mem::size_of::<Sample>())
    }

    /// Adds a sample for `bssid`. A sample older than the newest one of
    /// its series is ignored (the clock is monotonic); one with the same
    /// time replaces it. Then the bounds are applied.
    pub fn push(&mut self, bssid: Mac, t_ms: u64, rssi_dbm: i32) {
        if !self.series.contains_key(&bssid) && self.series.len() >= self.max_series {
            self.evict_oldest_series();
        }
        let s = self.series.entry(bssid).or_default();
        match s.back_mut() {
            Some(last) if last.t_ms > t_ms => return,
            Some(last) if last.t_ms == t_ms => last.rssi_dbm = rssi_dbm,
            _ => s.push_back(Sample { t_ms, rssi_dbm }),
        }
        while s.len() > self.max_samples {
            s.pop_front();
        }
        // The age bound only moves when the clock does: prune everything
        // once per new time, not on every push of the same scan.
        if t_ms > self.newest_ms {
            self.newest_ms = t_ms;
            self.prune(t_ms);
        }
    }

    /// Pushes one sample per BSS of a scan: every entry that is not stale,
    /// at its `last_seen_ms`. Stale entries add nothing (a gap in the
    /// graph), and `now_ms` advances the age bound even when nothing was
    /// heard.
    pub fn push_scan<'a>(&mut self, bsss: impl IntoIterator<Item = &'a Bss>, now_ms: u64) {
        for b in bsss {
            if !b.stale {
                self.push(b.bssid, b.last_seen_ms, b.rssi_dbm);
            }
        }
        self.newest_ms = self.newest_ms.max(now_ms);
        self.prune(self.newest_ms);
    }

    /// Drops samples older than `max_age_ms` before `now_ms`, and series
    /// that become empty.
    pub fn prune(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(self.max_age_ms);
        self.series.retain(|_, s| {
            while s.front().is_some_and(|x| x.t_ms < cutoff) {
                s.pop_front();
            }
            !s.is_empty()
        });
    }

    /// Forgets the series whose newest sample is the oldest (ties: the
    /// lowest BSSID).
    fn evict_oldest_series(&mut self) {
        let victim = self
            .series
            .iter()
            .min_by_key(|(mac, s)| (s.back().map_or(0, |x| x.t_ms), **mac))
            .map(|(mac, _)| *mac);
        if let Some(mac) = victim {
            self.series.remove(&mac);
        }
    }

    /// Forgets one BSSID.
    pub fn forget(&mut self, bssid: Mac) {
        self.series.remove(&bssid);
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        self.series.clear();
        self.newest_ms = 0;
    }

    /// Number of BSSIDs with samples.
    pub fn len(&self) -> usize {
        self.series.len()
    }

    /// No samples at all.
    pub fn is_empty(&self) -> bool {
        self.series.is_empty()
    }

    /// The BSSIDs with samples, ascending.
    pub fn bssids(&self) -> impl Iterator<Item = Mac> + '_ {
        self.series.keys().copied()
    }

    /// Number of samples of one BSSID.
    pub fn sample_count(&self, bssid: Mac) -> usize {
        self.series.get(&bssid).map_or(0, VecDeque::len)
    }

    /// Every sample of one BSSID, oldest first (empty when unknown).
    pub fn series(&self, bssid: Mac) -> impl DoubleEndedIterator<Item = Sample> + '_ {
        self.series.get(&bssid).into_iter().flatten().copied()
    }

    /// The samples of one BSSID with `t_ms >= from_ms`, oldest first.
    pub fn window(&self, bssid: Mac, from_ms: u64) -> impl DoubleEndedIterator<Item = Sample> + '_ {
        let s = self.series.get(&bssid);
        let start = s.map_or(0, |s| s.partition_point(|x| x.t_ms < from_ms));
        s.into_iter().flat_map(move |s| s.range(start..)).copied()
    }

    /// The newest sample of one BSSID.
    pub fn last(&self, bssid: Mac) -> Option<Sample> {
        self.series.get(&bssid)?.back().copied()
    }

    /// Min / max / average / last over the samples of the last
    /// `window_ms` before `now_ms` (inclusive); `None` when there are none.
    pub fn stats(&self, bssid: Mac, now_ms: u64, window_ms: u64) -> Option<Stats> {
        let from = now_ms.saturating_sub(window_ms);
        let mut count = 0usize;
        let mut sum = 0i64;
        let mut min = i32::MAX;
        let mut max = i32::MIN;
        let mut last = None;
        for x in self.window(bssid, from).filter(|x| x.t_ms <= now_ms) {
            count += 1;
            sum += i64::from(x.rssi_dbm);
            min = min.min(x.rssi_dbm);
            max = max.max(x.rssi_dbm);
            last = Some(x);
        }
        let last = last?;
        Some(Stats {
            count,
            min_dbm: min,
            max_dbm: max,
            avg_dbm: (sum as f64 / count as f64) as f32,
            last,
        })
    }

    /// Total number of samples over all BSSIDs.
    pub fn total_samples(&self) -> usize {
        self.series.values().map(VecDeque::len).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac(n: u8) -> Mac {
        Mac([0x00, 0x11, 0x22, 0x33, 0x44, n])
    }

    #[test]
    fn count_bound() {
        let mut h = History::with_limits(5, u64::MAX, 10);
        for i in 0..20u64 {
            h.push(mac(1), i * 1000, -50 - i as i32);
        }
        assert_eq!(h.sample_count(mac(1)), 5);
        let ts: Vec<u64> = h.series(mac(1)).map(|s| s.t_ms).collect();
        assert_eq!(ts, vec![15_000, 16_000, 17_000, 18_000, 19_000]);
    }

    #[test]
    fn age_bound_and_empty_series_dropped() {
        let mut h = History::with_limits(100, 10_000, 10);
        h.push(mac(1), 0, -60);
        h.push(mac(2), 1000, -70);
        h.push(mac(2), 9000, -71);
        assert_eq!(h.len(), 2);
        h.push(mac(2), 10_500, -72);
        // mac(1)'s only sample (t=0) is now older than 10 s.
        assert_eq!(h.len(), 1);
        assert_eq!(h.sample_count(mac(2)), 3);
        h.push(mac(2), 11_500, -73);
        // t=1000 is now 10.5 s old.
        assert_eq!(h.sample_count(mac(2)), 3);
        assert_eq!(h.series(mac(2)).next().map(|s| s.t_ms), Some(9000));
        h.prune(100_000);
        assert!(h.is_empty());
    }

    #[test]
    fn monotonic_and_same_time_replaces() {
        let mut h = History::new();
        h.push(mac(1), 5000, -60);
        h.push(mac(1), 4000, -10);
        h.push(mac(1), 5000, -61);
        assert_eq!(
            h.series(mac(1)).collect::<Vec<_>>(),
            vec![Sample {
                t_ms: 5000,
                rssi_dbm: -61
            }]
        );
    }

    #[test]
    fn series_bound_evicts_least_recent() {
        let mut h = History::with_limits(10, u64::MAX, 3);
        h.push(mac(1), 100, -50);
        h.push(mac(2), 300, -50);
        h.push(mac(3), 200, -50);
        h.push(mac(4), 400, -50);
        assert_eq!(h.bssids().collect::<Vec<_>>(), vec![mac(2), mac(3), mac(4)]);
        assert_eq!(h.memory_bound_bytes(), 3 * 10 * 16);
        assert_eq!(std::mem::size_of::<Sample>(), 16);
    }

    #[test]
    fn window_stats() {
        let mut h = History::new();
        for (t, r) in [(0, -80), (10_000, -60), (20_000, -70), (30_000, -50)] {
            h.push(mac(1), t, r);
        }
        let s = h.stats(mac(1), 30_000, 20_000).unwrap();
        assert_eq!((s.count, s.min_dbm, s.max_dbm), (3, -70, -50));
        assert!((s.avg_dbm - -60.0).abs() < 1e-6);
        assert_eq!(
            s.last,
            Sample {
                t_ms: 30_000,
                rssi_dbm: -50
            }
        );
        let all = h.stats(mac(1), 30_000, u64::MAX).unwrap();
        assert_eq!((all.count, all.min_dbm), (4, -80));
        // A window that ends before the newest sample excludes it.
        let early = h.stats(mac(1), 15_000, 15_000).unwrap();
        assert_eq!((early.count, early.last.rssi_dbm), (2, -60));
        assert_eq!(h.stats(mac(1), 30_000, 0).map(|s| s.count), Some(1));
        assert_eq!(h.stats(mac(9), 30_000, 1000), None);
        assert_eq!(h.window(mac(1), 15_000).count(), 2);
        assert_eq!(h.window(mac(9), 0).count(), 0);
        assert_eq!(h.last(mac(1)).map(|s| s.rssi_dbm), Some(-50));
        h.forget(mac(1));
        assert!(h.is_empty());
    }

    #[test]
    fn default_limits_hold_under_load() {
        let mut h = History::new();
        // One scan per second for 40 minutes, 600 BSSIDs rotating.
        for sec in 0..2400u64 {
            for k in 0..8u64 {
                let id = ((sec * 8 + k) % 600) as u16;
                let m = Mac([0x00, 0x11, 0x22, 0x33, (id >> 8) as u8, id as u8]);
                h.push(m, sec * 1000, -60);
            }
        }
        assert!(h.len() <= DEFAULT_MAX_SERIES);
        assert!(h.bssids().all(|m| h.sample_count(m) <= DEFAULT_MAX_SAMPLES));
        assert!(h.total_samples() * 16 <= h.memory_bound_bytes());
        for m in h.bssids() {
            let first = h.series(m).next().unwrap();
            assert!(first.t_ms >= 2_399_000 - DEFAULT_MAX_AGE_MS);
        }
    }
}

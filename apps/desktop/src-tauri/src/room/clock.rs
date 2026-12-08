//! Room clock and NTP-style offset estimator (spec §4.1, corrected by §9 S0.2).
//!
//! Every network timestamp is taken here, in Rust, on one monotonic clock per
//! process: microseconds since the first time anything asked for the room
//! clock. The webview IPC never sits inside a sample. `room_clock_now` exposes
//! the same clock so the frontend can calibrate `performance.now()` against it.

use std::sync::OnceLock;
use std::time::Instant;

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Microseconds of this process's monotonic room clock. Never goes backwards,
/// starts near 0, and is shared by every room this process ever opens (so a
/// value the frontend calibrated stays valid across rooms).
pub fn now_us() -> u64 {
    let epoch = *EPOCH.get_or_init(Instant::now);
    u64::try_from(epoch.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The clock a session stamps with: the process room clock plus a fixed skew.
/// The skew is always 0 in the app; tests give two in-process peers different
/// clocks so the offset conversion is actually exercised.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    skew_us: u64,
}

impl Clock {
    pub fn now_us(&self) -> u64 {
        now_us().saturating_add(self.skew_us)
    }

    #[cfg(test)]
    pub fn skewed(skew_us: u64) -> Self {
        Self { skew_us }
    }
}

/// One Ping/Pong exchange. `t0`/`t3` are on the asking side's clock, `t1`/`t2`
/// on the answering side's clock, all in µs.
#[derive(Debug, Clone, Copy)]
pub struct PingPong {
    pub t0: u64,
    pub t1: u64,
    pub t2: u64,
    pub t3: u64,
}

/// A computed sample. `offset` is (remote clock − local clock), µs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockSample {
    pub rtt: i64,
    pub offset: i64,
}

impl PingPong {
    /// `rtt = (t3 − t0) − (t2 − t1)`, `offset = ((t1 − t0) + (t2 − t3)) / 2`.
    /// Done in i128 so an arbitrary offset between two process clocks cannot
    /// overflow.
    pub fn sample(&self) -> ClockSample {
        let (t0, t1, t2, t3) = (
            self.t0 as i128,
            self.t1 as i128,
            self.t2 as i128,
            self.t3 as i128,
        );
        let rtt = (t3 - t0) - (t2 - t1);
        let offset = ((t1 - t0) + (t2 - t3)) / 2;
        ClockSample {
            rtt: rtt.clamp(i64::MIN as i128, i64::MAX as i128) as i64,
            offset: offset.clamp(i64::MIN as i128, i64::MAX as i128) as i64,
        }
    }
}

/// Estimator parameters. The spike (`spikes/rooms/sync`) measured p95 9–15 ms
/// of offset error with these under 20–80 ms asymmetric jitter.
#[derive(Debug, Clone, Copy)]
pub struct ClockParams {
    pub window: usize,
    pub alpha: f64,
    /// Samples with `rtt > reject_factor × max(rtt_min, rtt_floor_us)` are dropped.
    pub reject_factor: i64,
    /// Without this floor a loopback/LAN `rtt_min` of ~0.1 ms rejects nearly every sample.
    pub rtt_floor_us: i64,
    /// Deviation (beyond the sample's own rtt/2) that counts as a clock jump.
    pub jump_us: i64,
    /// Consecutive deviating samples needed to declare a jump.
    pub jump_confirm: u32,
}

pub const CLOCK_PARAMS: ClockParams = ClockParams {
    window: 8,
    alpha: 0.3,
    reject_factor: 3,
    rtt_floor_us: 5_000,
    jump_us: 50_000,
    jump_confirm: 2,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockUpdate {
    pub accepted: bool,
    /// The history was cleared: the caller should run a fresh ping burst.
    pub reset: bool,
}

/// Min-RTT filtered, EWMA-smoothed offset estimator.
///
/// With asymmetric queuing a sample's offset error is (d_up − d_down)/2,
/// bounded by rtt/2, so the minimum-RTT sample of the window has the tightest
/// bound. The EWMA smooths the step when that sample rotates out.
#[derive(Debug, Clone)]
pub struct OffsetEstimator {
    p: ClockParams,
    samples: Vec<ClockSample>,
    smoothed: Option<f64>,
    deviating: u32,
    /// Samples offered since the last reset: the initial-burst counter.
    seen: usize,
}

impl Default for OffsetEstimator {
    fn default() -> Self {
        Self::new(CLOCK_PARAMS)
    }
}

impl OffsetEstimator {
    pub fn new(p: ClockParams) -> Self {
        Self {
            p,
            samples: Vec::with_capacity(p.window + 1),
            smoothed: None,
            deviating: 0,
            seen: 0,
        }
    }

    /// Current estimate of (remote − local), µs.
    pub fn offset_us(&self) -> Option<i64> {
        self.smoothed.map(|v| v.round() as i64)
    }

    /// Smallest RTT in the window, µs.
    pub fn rtt_min_us(&self) -> Option<i64> {
        self.samples.iter().map(|s| s.rtt).min()
    }

    pub fn reset(&mut self) {
        self.samples.clear();
        self.smoothed = None;
        self.deviating = 0;
        self.seen = 0;
    }

    pub fn add(&mut self, s: ClockSample) -> ClockUpdate {
        const REJECT: ClockUpdate = ClockUpdate {
            accepted: false,
            reset: false,
        };
        if s.rtt < 0 {
            return REJECT;
        }
        self.seen += 1;

        // Clock jump (sleep/resume): the sample disagrees with the estimate by
        // more than its own uncertainty allows, twice in a row.
        if let Some(est) = self.smoothed {
            let dev = (s.offset as f64 - est).abs() - s.rtt as f64 / 2.0;
            if dev > self.p.jump_us as f64 {
                self.deviating += 1;
                if self.deviating >= self.p.jump_confirm {
                    self.reset();
                    self.seen = 1;
                    self.samples.push(s);
                    self.smoothed = Some(s.offset as f64);
                    return ClockUpdate {
                        accepted: true,
                        reset: true,
                    };
                }
                return REJECT;
            }
            self.deviating = 0;
        }

        let rtt_min = self
            .samples
            .iter()
            .map(|x| x.rtt)
            .min()
            .map_or(s.rtt, |m| m.min(s.rtt));
        if s.rtt > self.p.reject_factor.saturating_mul(rtt_min.max(self.p.rtt_floor_us)) {
            return REJECT;
        }

        self.samples.push(s);
        if self.samples.len() > self.p.window {
            self.samples.remove(0);
        }
        let best = self
            .samples
            .iter()
            .min_by_key(|x| x.rtt)
            .copied()
            .unwrap_or(s);

        // During the initial burst follow the min-RTT sample directly: seeding
        // the EWMA with the first (often slow) sample takes ~10 samples to wash out.
        self.smoothed = Some(match self.smoothed {
            Some(prev) if self.seen > self.p.window => {
                prev + self.p.alpha * (best.offset as f64 - prev)
            }
            _ => best.offset as f64,
        });
        ClockUpdate {
            accepted: true,
            reset: false,
        }
    }
}

/// Remote-clock µs → local-clock µs, given `offset = remote − local`.
pub fn remote_to_local(remote_us: u64, offset_us: i64) -> u64 {
    (remote_us as i128 - offset_us as i128).clamp(0, u64::MAX as i128) as u64
}

/// Local-clock µs → remote-clock µs, given `offset = remote − local`.
pub fn local_to_remote(local_us: u64, offset_us: i64) -> u64 {
    (local_us as i128 + offset_us as i128).clamp(0, u64::MAX as i128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulate one exchange: guest clock `g`, host = guest + `true_offset`,
    /// with one-way delays `up` (guest→host) and `down` (host→guest), µs.
    fn exchange(g: u64, true_offset: i64, up: u64, down: u64, host_proc: u64) -> ClockSample {
        let t0 = g;
        let t1 = local_to_remote(g + up, true_offset);
        let t2 = t1 + host_proc;
        let t3 = g + up + host_proc + down;
        PingPong { t0, t1, t2, t3 }.sample()
    }

    #[test]
    fn monotonic_clock() {
        let a = now_us();
        let b = now_us();
        assert!(b >= a);
    }

    #[test]
    fn symmetric_path_is_exact() {
        let s = exchange(1_000_000, 123_456_789, 20_000, 20_000, 300);
        assert_eq!(s.offset, 123_456_789);
        assert_eq!(s.rtt, 40_000);
        let mut e = OffsetEstimator::default();
        assert!(e.add(s).accepted);
        assert_eq!(e.offset_us(), Some(123_456_789));
    }

    #[test]
    fn negative_offset_and_large_values() {
        let s = exchange(9_000_000_000, -8_999_000_000, 1_000, 1_000, 0);
        assert_eq!(s.offset, -8_999_000_000);
        assert_eq!(remote_to_local(local_to_remote(5, -3), -3), 5);
        assert_eq!(remote_to_local(10, 50), 0, "clamped, never wraps");
    }

    #[test]
    fn min_rtt_beats_mean_under_asymmetric_jitter() {
        // Asymmetric jitter: uplink 20..80 ms, downlink 20..30 ms. A naive mean
        // of offsets is biased by (up − down)/2; min-RTT keeps the error small.
        let true_off: i64 = 50_000_000;
        let ups = [80_000u64, 60_000, 75_000, 22_000, 70_000, 55_000, 65_000, 78_000];
        let downs = [21_000u64, 29_000, 25_000, 20_000, 28_000, 22_000, 30_000, 26_000];
        let mut e = OffsetEstimator::default();
        let mut sum = 0i64;
        for (i, (u, d)) in ups.iter().zip(downs.iter()).enumerate() {
            let s = exchange(1_000_000 + i as u64 * 500_000, true_off, *u, *d, 200);
            sum += s.offset;
            e.add(s);
        }
        let mean_err = (sum / ups.len() as i64 - true_off).abs();
        let est_err = (e.offset_us().unwrap() - true_off).abs();
        assert!(mean_err > 15_000, "the naive mean is visibly biased: {mean_err}");
        assert!(est_err <= 1_000, "min-RTT estimate within 1 ms: {est_err}");
    }

    #[test]
    fn rtt_floor_keeps_lan_samples() {
        // LAN: rtt_min 100 µs. Without the 5 ms floor a 1 ms sample would be
        // rejected (> 3 × 0.1 ms).
        let mut e = OffsetEstimator::default();
        assert!(e.add(ClockSample { rtt: 100, offset: 10 }).accepted);
        assert!(e.add(ClockSample { rtt: 1_000, offset: 12 }).accepted);
        assert!(e.add(ClockSample { rtt: 14_000, offset: 12 }).accepted);
        // Beyond 3 × 5 ms is rejected.
        assert!(!e.add(ClockSample { rtt: 16_000, offset: 12 }).accepted);
    }

    #[test]
    fn rejects_slow_sample_on_wan() {
        let mut e = OffsetEstimator::default();
        e.add(ClockSample { rtt: 40_000, offset: 0 });
        assert!(!e.add(ClockSample { rtt: 130_000, offset: 1_000 }).accepted);
        assert_eq!(e.offset_us(), Some(0));
    }

    #[test]
    fn burst_uses_best_sample_then_ewma() {
        let mut e = OffsetEstimator::default();
        e.add(ClockSample { rtt: 30_000, offset: 9_000 });
        e.add(ClockSample { rtt: 10_000, offset: 1_000 });
        // Still in the burst: the estimate IS the min-RTT sample, no EWMA lag.
        assert_eq!(e.offset_us(), Some(1_000));
        for _ in 0..6 {
            e.add(ClockSample { rtt: 20_000, offset: 2_000 });
        }
        assert_eq!(e.offset_us(), Some(1_000));
        // Past the burst: the 9 ms sample is the new window minimum, reached by EWMA.
        e.add(ClockSample { rtt: 9_000, offset: 3_000 });
        // EWMA: 1000 + 0.3 × (3000 − 1000) = 1600.
        assert_eq!(e.offset_us(), Some(1_600));
    }

    #[test]
    fn single_deviating_sample_does_not_reset() {
        let mut e = OffsetEstimator::default();
        for _ in 0..4 {
            e.add(ClockSample { rtt: 10_000, offset: 0 });
        }
        let u = e.add(ClockSample { rtt: 10_000, offset: 200_000 });
        assert_eq!(u, ClockUpdate { accepted: false, reset: false });
        // A normal sample clears the deviation streak.
        assert!(e.add(ClockSample { rtt: 10_000, offset: 0 }).accepted);
        let u = e.add(ClockSample { rtt: 10_000, offset: 200_000 });
        assert!(!u.reset);
        assert_eq!(e.offset_us(), Some(0));
    }

    #[test]
    fn two_deviating_samples_reset() {
        let mut e = OffsetEstimator::default();
        for _ in 0..4 {
            e.add(ClockSample { rtt: 10_000, offset: 0 });
        }
        e.add(ClockSample { rtt: 10_000, offset: 300_000 });
        let u = e.add(ClockSample { rtt: 10_000, offset: 300_000 });
        assert_eq!(u, ClockUpdate { accepted: true, reset: true });
        assert_eq!(e.offset_us(), Some(300_000));
    }

    #[test]
    fn negative_rtt_is_rejected() {
        let mut e = OffsetEstimator::default();
        assert!(!e.add(ClockSample { rtt: -5, offset: 0 }).accepted);
        assert_eq!(e.offset_us(), None);
    }
}

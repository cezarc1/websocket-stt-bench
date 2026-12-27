//! Clocks for the recorder.
//!
//! Every in-run timestamp is microseconds since the run [`Epoch`], measured
//! with `std::time::Instant` (`CLOCK_MONOTONIC` on Linux). The epoch also
//! carries `CLOCK_MONOTONIC` / `CLOCK_REALTIME` readings of the same moment,
//! taken in a bracket ([`Epoch::capture`]), so the judge can line recorder
//! times up with the simulator's ledger, and a separate OS thread keeps
//! sampling both once per second ([`ClockSampler`]).

use std::{
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use serde::Serialize;

fn clock_ns(clock: libc::clockid_t) -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec and `clock` is a constant
    // clock id supported on every target this crate builds for.
    let rc = unsafe { libc::clock_gettime(clock, &raw mut ts) };
    assert_eq!(rc, 0, "clock_gettime failed");
    (ts.tv_sec as u64)
        .wrapping_mul(1_000_000_000)
        .wrapping_add(ts.tv_nsec as u64)
}

pub fn monotonic_ns() -> u64 {
    clock_ns(libc::CLOCK_MONOTONIC)
}

pub fn realtime_ns() -> u64 {
    clock_ns(libc::CLOCK_REALTIME)
}

/// The run epoch: time zero of every `*_us` field in the artifact.
#[derive(Debug, Clone, Copy)]
pub struct Epoch {
    instant: Instant,
    pub monotonic_ns: u64,
    pub realtime_ns: u64,
    /// Width of the `CLOCK_MONOTONIC` bracket the reads above were taken in.
    pub bracket_ns: u64,
}

/// The epoch's clock reads are retried while their bracket is wider than this
/// (contract §7.7).
pub const EPOCH_BRACKET_MAX_NS: u64 = 50_000;
/// Give up retrying after this many reads and keep the tightest bracket seen;
/// a machine that cannot do three clock reads in 50 µs once in 10 000 tries
/// has worse problems, and `Epoch::bracket_ns` says how wide it was.
const EPOCH_MAX_TRIES: u32 = 10_000;

impl Epoch {
    /// Reads the three clocks as one moment (contract §7.7).
    ///
    /// `Instant` is what every in-run timestamp is measured with and
    /// `CLOCK_MONOTONIC` is what the judge compares against the simulator's
    /// ledger, so an unnoticed gap between the two reads (a preemption) would
    /// shift every recorder time against every ledger time. The reads are
    /// therefore bracketed: `m0`, `Instant`, `m1`, realtime, `m2`, retried
    /// while `m2 - m0` exceeds [`EPOCH_BRACKET_MAX_NS`]. `monotonic_ns` is
    /// the midpoint of `m0..m1`; `realtime_ns` is the realtime read moved
    /// back by the monotonic time between that midpoint and its own bracket's
    /// midpoint.
    pub fn capture() -> Self {
        let mut best: Option<Self> = None;
        for _ in 0..EPOCH_MAX_TRIES {
            let m0 = monotonic_ns();
            let instant = Instant::now();
            let m1 = monotonic_ns();
            let realtime = realtime_ns();
            let m2 = monotonic_ns();
            let bracket_ns = m2.saturating_sub(m0);
            let monotonic_mid = m0 + m1.saturating_sub(m0) / 2;
            let realtime_mid = m1 + m2.saturating_sub(m1) / 2;
            let candidate = Self {
                instant,
                monotonic_ns: monotonic_mid,
                realtime_ns: realtime.saturating_sub(realtime_mid.saturating_sub(monotonic_mid)),
                bracket_ns,
            };
            if best.is_none_or(|b| bracket_ns < b.bracket_ns) {
                best = Some(candidate);
            }
            if bracket_ns <= EPOCH_BRACKET_MAX_NS {
                break;
            }
        }
        best.unwrap_or_else(|| unreachable!("EPOCH_MAX_TRIES is at least 1"))
    }

    /// Microseconds since the epoch. Saturates at `u32::MAX` (~71.6 min); the
    /// plan is rejected at startup if it could run that long.
    #[inline]
    pub fn now_us(&self) -> u32 {
        u32::try_from(self.instant.elapsed().as_micros()).unwrap_or(u32::MAX)
    }

    /// The instant `us` microseconds after the epoch, for timers.
    pub fn instant_at(&self, us: u64) -> tokio::time::Instant {
        tokio::time::Instant::from_std(self.instant + Duration::from_micros(us))
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ClockPair {
    pub t_us: u64,
    pub monotonic_ns: u64,
    pub realtime_ns: u64,
    pub read_uncertainty_ns: u64,
}

impl ClockPair {
    /// Realtime read bracketed by two monotonic reads: `monotonic_ns` is the
    /// bracket's midpoint and `read_uncertainty_ns` its width.
    fn sample(epoch: &Epoch) -> Self {
        let before = monotonic_ns();
        let realtime_ns = realtime_ns();
        let t_us = u64::from(epoch.now_us());
        let after = monotonic_ns();
        let width = after.saturating_sub(before);
        Self {
            t_us,
            monotonic_ns: before + width / 2,
            realtime_ns,
            read_uncertainty_ns: width,
        }
    }
}

/// OS thread (not a tokio task) that records one [`ClockPair`] per second.
pub struct ClockSampler {
    stop: Sender<()>,
    handle: JoinHandle<Vec<ClockPair>>,
}

impl ClockSampler {
    pub fn spawn(epoch: Epoch, expected_secs: u64) -> std::io::Result<Self> {
        let (stop, stopped) = channel::<()>();
        let handle = std::thread::Builder::new()
            .name("stt-record-clock".to_owned())
            .spawn(move || {
                let capacity = usize::try_from(expected_secs).unwrap_or(0) + 64;
                let mut pairs = Vec::with_capacity(capacity);
                let mut next = Instant::now();
                loop {
                    pairs.push(ClockPair::sample(&epoch));
                    next += Duration::from_secs(1);
                    let wait = next.saturating_duration_since(Instant::now());
                    match stopped.recv_timeout(wait) {
                        Err(RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                // One closing pair so the samples bracket the whole run.
                pairs.push(ClockPair::sample(&epoch));
                pairs
            })?;
        Ok(Self { stop, handle })
    }

    pub fn finish(self) -> Vec<ClockPair> {
        // A send error only means the thread already exited.
        let _ = self.stop.send(());
        self.handle.join().unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ProcessUsage {
    pub cpu_user_us: u64,
    pub cpu_system_us: u64,
    pub peak_rss_bytes: u64,
}

pub fn process_usage() -> ProcessUsage {
    // SAFETY: an all-zero `rusage` is a valid value for getrusage to fill.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `usage` is a valid, writable rusage.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &raw mut usage) };
    if rc != 0 {
        return ProcessUsage::default();
    }
    let micros =
        |tv: libc::timeval| (tv.tv_sec as u64) * 1_000_000 + u64::try_from(tv.tv_usec).unwrap_or(0);
    // ru_maxrss is bytes on macOS and kilobytes on Linux.
    let rss_unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    ProcessUsage {
        cpu_user_us: micros(usage.ru_utime),
        cpu_system_us: micros(usage.ru_stime),
        peak_rss_bytes: u64::try_from(usage.ru_maxrss).unwrap_or(0) * rss_unit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_times_advance_and_map_back_to_instants() {
        let epoch = Epoch::capture();
        let a = epoch.now_us();
        std::thread::sleep(Duration::from_millis(5));
        let b = epoch.now_us();
        assert!(b >= a + 5_000, "{a} -> {b}");
        assert_eq!(
            epoch.instant_at(1_500) - epoch.instant_at(500),
            Duration::from_micros(1_000)
        );
    }

    #[test]
    fn epoch_clock_reads_are_one_bracketed_moment() {
        for _ in 0..200 {
            let before = monotonic_ns();
            let epoch = Epoch::capture();
            let after = monotonic_ns();
            // The bracket was accepted, and the recorded reading lies inside
            // what this test itself observed around the capture.
            assert!(epoch.bracket_ns <= EPOCH_BRACKET_MAX_NS, "{epoch:?}");
            assert!((before..=after).contains(&epoch.monotonic_ns), "{epoch:?}");
            // `Instant` zero and `monotonic_ns` are the same moment to within
            // the bracket: an independent paired read a little later agrees.
            let m0 = monotonic_ns();
            let elapsed_ns = epoch.instant.elapsed().as_nanos() as u64;
            let m1 = monotonic_ns();
            let via_instant = epoch.monotonic_ns + elapsed_ns;
            let slack = EPOCH_BRACKET_MAX_NS + 1_000;
            assert!(
                via_instant + slack >= m0 && via_instant <= m1 + slack,
                "Instant and CLOCK_MONOTONIC disagree: {m0} <= {via_instant} <= {m1}"
            );
            // Realtime was corrected to the same moment: realtime - monotonic
            // is the same offset an independent bracketed read sees.
            let a = monotonic_ns();
            let realtime = realtime_ns();
            let b = monotonic_ns();
            if b - a <= EPOCH_BRACKET_MAX_NS {
                let offset_now = realtime as i128 - i128::from(a + (b - a) / 2);
                let offset_epoch = i128::from(epoch.realtime_ns) - i128::from(epoch.monotonic_ns);
                assert!(
                    (offset_now - offset_epoch).abs() < 1_000_000,
                    "realtime offset moved by {} ns",
                    offset_now - offset_epoch
                );
            }
        }
    }

    #[test]
    fn sampler_brackets_the_run() {
        let epoch = Epoch::capture();
        let sampler = ClockSampler::spawn(epoch, 1).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let pairs = sampler.finish();
        assert!(pairs.len() >= 2);
        for pair in pairs.windows(2) {
            assert!(pair[1].monotonic_ns >= pair[0].monotonic_ns);
            assert!(pair[1].t_us >= pair[0].t_us);
        }
        assert!(pairs[0].realtime_ns > 1_600_000_000_000_000_000);
        assert!(pairs[0].monotonic_ns >= epoch.monotonic_ns);
    }

    #[test]
    fn process_usage_reports_this_process() {
        let usage = process_usage();
        assert!(usage.peak_rss_bytes > 1 << 20);
    }
}

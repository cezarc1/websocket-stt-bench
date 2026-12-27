//! Seeded per-request "GPU latency" (`docs/HARNESS_ARTIFACT_CONTRACT.md` §3).
//!
//! The delay is a pure function of `(delay_seed, checksum, audio_bytes)` and
//! the distribution parameters, so the judge can recompute it and a replayed
//! attempt gets the same delays. The model combines:
//! - `batch_wait`: uniform `0..max`, Triton-style batch-formation queueing.
//! - `compute`: log-normal around `model_delay_ms`, real GPU compute jitter.
//! - `longtail`: small probability of a multiplicative spike (CUDA recompile,
//!   memory defrag, host-side stall).
//!
//! Draw order is fixed and all four uniforms are always drawn, whether or not
//! a parameter disables its term: `u_batch`, `u1`, `u2` (Box–Muller), `u_coin`.

use stt_stub::mix64;

const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

#[derive(Debug, Clone, Copy)]
pub struct DelayParams {
    /// Median compute time (the log-normal location parameter is its `ln`).
    pub model_delay_ms: f64,
    /// Log-normal sigma. ~0.15 gives ~1.4x spread between p50 and p99.
    pub jitter_sigma: f64,
    /// Probability that a request hits the long tail.
    pub longtail_prob: f64,
    /// Multiplier applied to the compute term on a long-tail event.
    pub longtail_mult: f64,
    /// Batch window: each request waits a uniform share of this duration.
    pub batch_wait_max_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DelayParts {
    pub batch_wait_ms: f64,
    /// Compute term, long-tail multiplier already applied.
    pub compute_ms: f64,
    pub longtail: bool,
}

impl DelayParts {
    /// Whole microseconds, rounded to nearest; this exact value is slept and
    /// written to the ledger as `requested_delay_us`.
    #[must_use]
    pub fn total_us(&self) -> u32 {
        // `as` saturates and maps NaN to 0.
        ((self.batch_wait_ms + self.compute_ms).max(0.0) * 1000.0).round() as u32
    }
}

/// splitmix64: `state += gamma; mix64(state)`.
struct SplitMix64(u64);

impl SplitMix64 {
    const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(GOLDEN_GAMMA);
        mix64(self.0)
    }

    /// Uniform in `[0, 1)` from the top 53 bits.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 * (1.0 / (1_u64 << 53) as f64)
    }
}

/// Seed of one request's splitmix64 stream.
#[must_use]
pub const fn request_seed(delay_seed: u64, checksum: u32, audio_bytes: u64) -> u64 {
    mix64(delay_seed ^ mix64(((checksum as u64) << 32) | (audio_bytes as u32 as u64)))
}

#[must_use]
pub fn sample_parts(
    params: &DelayParams,
    delay_seed: u64,
    checksum: u32,
    audio_bytes: u64,
) -> DelayParts {
    let mut stream = SplitMix64(request_seed(delay_seed, checksum, audio_bytes));
    let u_batch = stream.unit();
    let u1 = stream.unit();
    let u2 = stream.unit();
    let u_coin = stream.unit();

    let batch_wait_ms = if params.batch_wait_max_ms > 0.0 {
        u_batch * params.batch_wait_max_ms
    } else {
        0.0
    };

    let mut compute_ms = if params.jitter_sigma > 0.0 {
        // Box–Muller; `1 - u1` is in (0, 1] so the log is finite.
        let normal = (-2.0 * (1.0 - u1).ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
        (params.model_delay_ms.ln() + params.jitter_sigma * normal).exp()
    } else {
        params.model_delay_ms
    };

    let longtail = params.longtail_prob > 0.0 && u_coin < params.longtail_prob.clamp(0.0, 1.0);
    if longtail {
        compute_ms *= params.longtail_mult;
    }

    DelayParts {
        batch_wait_ms,
        compute_ms,
        longtail,
    }
}

#[must_use]
pub fn sample_us(params: &DelayParams, delay_seed: u64, checksum: u32, audio_bytes: u64) -> u32 {
    sample_parts(params, delay_seed, checksum, audio_bytes).total_us()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULTS: DelayParams = DelayParams {
        model_delay_ms: 75.0,
        jitter_sigma: 0.15,
        longtail_prob: 0.01,
        longtail_mult: 3.0,
        batch_wait_max_ms: 20.0,
    };

    fn median(values: &mut [f64]) -> f64 {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    }

    #[test]
    fn same_request_and_seed_get_the_same_delay() {
        let seed = 0x5EED_0000_1234_ABCD;
        let first = sample_parts(&DEFAULTS, seed, 763_539_697, 32_000);
        assert_eq!(first, sample_parts(&DEFAULTS, seed, 763_539_697, 32_000));
        assert_eq!(
            sample_us(&DEFAULTS, seed, 763_539_697, 32_000),
            first.total_us()
        );
        // Each of the three inputs moves the delay.
        assert_ne!(
            first,
            sample_parts(&DEFAULTS, seed + 1, 763_539_697, 32_000)
        );
        assert_ne!(first, sample_parts(&DEFAULTS, seed, 763_539_698, 32_000));
        assert_ne!(first, sample_parts(&DEFAULTS, seed, 763_539_697, 32_640));
    }

    #[test]
    fn request_seed_is_the_contract_formula() {
        let (seed, checksum, bytes) = (0xDEAD_BEEF_u64, 0x89AB_CDEF_u32, 32_000_u64);
        let expected = mix64(seed ^ mix64(0x89AB_CDEF_0000_7D00));
        assert_eq!(request_seed(seed, checksum, bytes), expected);
        // `audio_bytes as u32 as u64`: only the low 32 bits take part.
        assert_eq!(
            request_seed(seed, checksum, bytes + (1 << 32)),
            request_seed(seed, checksum, bytes)
        );
    }

    #[test]
    fn stream_is_splitmix64() {
        // Reference outputs of splitmix64 seeded with 0 (Vigna's test vector).
        let mut stream = SplitMix64(0);
        assert_eq!(stream.next(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(stream.next(), 0x6E78_9E6A_A1B9_65F4);
        assert_eq!(stream.next(), 0x06C4_5D18_8009_454F);
    }

    #[test]
    fn hundred_thousand_draws_match_the_distribution() {
        let draws = 100_000_u32;
        let parts: Vec<DelayParts> = (0..draws)
            .map(|i| sample_parts(&DEFAULTS, 42, mix64(u64::from(i) + 1) as u32, 32_000))
            .collect();

        let longtail = parts.iter().filter(|p| p.longtail).count() as f64 / f64::from(draws);
        assert!((0.008..=0.012).contains(&longtail), "long-tail {longtail}");

        // Compute term: log-normal with median MODEL_DELAY_MS (the 1 % tail
        // moves the median by under 0.2 %).
        let mut compute: Vec<f64> = parts.iter().map(|p| p.compute_ms).collect();
        let compute_median = median(&mut compute);
        assert!(
            (compute_median / 75.0 - 1.0).abs() < 0.02,
            "compute median {compute_median}"
        );

        // Batch wait: uniform on [0, 20).
        let batch_mean = parts.iter().map(|p| p.batch_wait_ms).sum::<f64>() / f64::from(draws);
        assert!((batch_mean / 10.0 - 1.0).abs() < 0.02, "batch {batch_mean}");
        assert!(parts.iter().all(|p| (0.0..20.0).contains(&p.batch_wait_ms)));

        // Total: median of the sum sits at MODEL_DELAY_MS + half the window.
        let mut total: Vec<f64> = parts
            .iter()
            .map(|p| f64::from(p.total_us()) / 1000.0)
            .collect();
        let total_median = median(&mut total);
        assert!(
            (total_median / 85.0 - 1.0).abs() < 0.02,
            "total median {total_median}"
        );

        // Log-normal shape: ln(compute) of the non-tail draws has sigma 0.15.
        let logs: Vec<f64> = parts
            .iter()
            .filter(|p| !p.longtail)
            .map(|p| p.compute_ms.ln())
            .collect();
        let mean = logs.iter().sum::<f64>() / logs.len() as f64;
        let sigma =
            (logs.iter().map(|l| (l - mean).powi(2)).sum::<f64>() / logs.len() as f64).sqrt();
        assert!((sigma / 0.15 - 1.0).abs() < 0.02, "sigma {sigma}");
    }

    #[test]
    fn disabled_terms_give_exactly_the_model_delay() {
        let fixed = DelayParams {
            model_delay_ms: 75.0,
            jitter_sigma: 0.0,
            longtail_prob: 0.0,
            longtail_mult: 3.0,
            batch_wait_max_ms: 0.0,
        };
        assert_eq!(sample_us(&fixed, 7, 1, 2), 75_000);
    }
}

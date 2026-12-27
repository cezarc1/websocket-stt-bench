//! Deterministic STT stub shared by the inference server (runtime path) and
//! the load generator / conformance harness (client-side verification).
//!
//! This is the single Rust implementation of the algorithm. The Python copy in
//! `services/python-fastapi/app/stub.py` exists only for cross-language parity
//! tests; numeric divergence between the two is a bug.

pub const FNV_OFFSET: u32 = 2_166_136_261;
pub const FNV_PRIME: u32 = 16_777_619;

// Placeholder STT vocabulary. The transcript for any input is selected by
// indexing this pool with the final FNV checksum, so identical PCM in always
// yields the same word.
pub const TRANSCRIPT_POOL: &[&str] = &[
    "the", "quick", "brown", "fox", "jumps", "over", "lazy", "dog", "hello", "world", "yes", "no",
    "okay", "right", "left", "stop", "go", "wait", "ready", "done", "again", "now", "later",
    "never",
];

pub mod ledger;

/// splitmix64 finalizer: a 64-bit bijection with full avalanche. `mix64(0) == 0`.
#[must_use]
pub const fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// 64-bit fingerprint of a request body, independent of the FNV stub
/// checksum (`docs/HARNESS_ARTIFACT_CONTRACT.md` §5). The inference witness
/// ledger keys each request on it: a 32-bit key would collide dozens of
/// times among the ~10^6 requests of one run.
#[must_use]
pub fn fingerprint64(bytes: &[u8]) -> u64 {
    let mut h = GOLDEN_GAMMA ^ bytes.len() as u64;
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        let mut word = [0_u8; 8];
        word.copy_from_slice(chunk);
        h = fold(h, u64::from_le_bytes(word));
    }
    let tail = chunks.remainder();
    if !tail.is_empty() {
        let mut word = [0_u8; 8];
        word[..tail.len()].copy_from_slice(tail);
        h = fold(h, u64::from_le_bytes(word));
    }
    mix64(h)
}

/// One multiply and one xor-shift per 8 bytes: a bijection on `h` for a fixed
/// word, cheap enough to run on every request (see `fingerprint_cost_*`).
#[inline]
const fn fold(h: u64, word: u64) -> u64 {
    let h = (h ^ word).wrapping_mul(GOLDEN_GAMMA);
    h ^ (h >> 32)
}

/// Transcript word for `checksum` under a per-run `secret`
/// (`docs/HARNESS_ARTIFACT_CONTRACT.md` §3). Secret 0 is the unkeyed legacy
/// mapping `POOL[checksum % len]`. With a non-zero secret, known only to the
/// inference server and the offline judge, a gateway that computes the stub
/// itself instead of calling inference picks the wrong word.
#[must_use]
pub const fn keyed_transcript(checksum: u32, secret: u64) -> &'static str {
    let key = if secret == 0 {
        checksum as u64
    } else {
        mix64(secret ^ (checksum as u64))
    };
    TRANSCRIPT_POOL[(key % TRANSCRIPT_POOL.len() as u64) as usize]
}

/// [`compute_stub`] with the transcript keyed by `secret`.
#[must_use]
pub fn compute_stub_keyed(payload: &[u8], passes: u32, secret: u64) -> StubResult {
    let mut result = compute_stub(payload, passes);
    result.transcript = keyed_transcript(result.checksum, secret);
    result
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StubResult {
    pub rms: f64,
    pub zero_crossings: u64,
    pub checksum: u32,
    pub samples: u64,
    pub transcript: &'static str,
    pub audio_bytes: u64,
}

pub fn compute_stub(payload: &[u8], passes: u32) -> StubResult {
    let mut checksum = FNV_OFFSET;
    let mut zero_crossings = 0_u64;
    let mut sum_squares = 0_i128;
    let mut sample_count = 0_u64;
    let mut previous = 0_i16;

    for pass_index in 0..passes {
        for chunk in payload.chunks_exact(2) {
            let sample = i16::from_le_bytes([chunk[0], chunk[1]]);
            if sample_count > 0 && ((sample < 0 && previous >= 0) || (previous < 0 && sample >= 0))
            {
                zero_crossings += 1;
            }
            let adjusted = (sample as i32 + 32_768 + pass_index as i32) as u32;
            checksum ^= adjusted & 0xFFFF;
            checksum = checksum.wrapping_mul(FNV_PRIME);
            sum_squares += i128::from(sample) * i128::from(sample);
            sample_count += 1;
            previous = sample;
        }
    }

    let rms = if sample_count == 0 {
        0.0
    } else {
        ((sum_squares as f64) / (sample_count as f64)).sqrt()
    };

    let transcript = TRANSCRIPT_POOL[(checksum as usize) % TRANSCRIPT_POOL.len()];

    StubResult {
        rms,
        zero_crossings,
        checksum,
        samples: sample_count,
        transcript,
        audio_bytes: payload.len() as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_is_deterministic() {
        let payload: Vec<u8> = [0_i16, 100, -100, 200]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        let left = compute_stub(&payload, 4);
        let right = compute_stub(&payload, 4);

        assert_eq!(left, right);
        assert_eq!(left.samples, 16);
        assert_eq!(left.audio_bytes, payload.len() as u64);
        assert!(TRANSCRIPT_POOL.contains(&left.transcript));
    }

    #[test]
    fn secret_zero_is_the_legacy_transcript() {
        for checksum in [0_u32, 1, 23, 24, 763_539_697, u32::MAX] {
            assert_eq!(
                keyed_transcript(checksum, 0),
                TRANSCRIPT_POOL[(checksum as usize) % TRANSCRIPT_POOL.len()]
            );
        }
        let payload = [1_u8, 0, 2, 0];
        assert_eq!(
            compute_stub_keyed(&payload, 4, 0),
            compute_stub(&payload, 4)
        );
    }

    #[test]
    fn a_secret_changes_most_transcripts_and_nothing_else() {
        assert_eq!(mix64(0), 0);
        let secret = 0x5EED_CAFE_F00D_1234;
        let changed = (0..2_400_u32)
            .filter(|&c| keyed_transcript(c, secret) != keyed_transcript(c, 0))
            .count();
        // A random remap leaves about 1/24 unchanged.
        assert!((2_200..2_400).contains(&changed), "changed {changed}");
        let payload = [1_u8, 0, 2, 0];
        let keyed = compute_stub_keyed(&payload, 4, secret);
        let plain = compute_stub(&payload, 4);
        assert_eq!(keyed.checksum, plain.checksum);
        assert_eq!(keyed.rms, plain.rms);
    }

    #[test]
    fn fingerprint_depends_on_every_byte_and_on_length() {
        let base = vec![7_u8; 1_283];
        let reference = fingerprint64(&base);
        assert_eq!(reference, fingerprint64(&base));
        for at in [0, 1, 8, 640, 1_279, 1_280, 1_282] {
            let mut changed = base.clone();
            changed[at] ^= 1;
            assert_ne!(fingerprint64(&changed), reference, "byte {at}");
        }
        assert_ne!(fingerprint64(&base[..1_282]), reference);
        // A zero-padded tail must not alias a longer body of real zeros.
        assert_ne!(fingerprint64(&[1, 0, 0]), fingerprint64(&[1, 0, 0, 0]));
        assert_ne!(fingerprint64(&[]), fingerprint64(&[0]));
    }

    #[test]
    #[ignore = "timing; run with --ignored --nocapture"]
    fn fingerprint_cost_next_to_the_stub() {
        let body = vec![0x5A_u8; 50 * 640];
        let rounds = 2_000_u32;
        let start = std::time::Instant::now();
        let mut sink = 0_u64;
        for _ in 0..rounds {
            sink ^= fingerprint64(std::hint::black_box(&body));
        }
        let fingerprint = start.elapsed() / rounds;
        let start = std::time::Instant::now();
        for _ in 0..rounds {
            sink ^= u64::from(compute_stub(std::hint::black_box(&body), 4).checksum);
        }
        let stub = start.elapsed() / rounds;
        println!(
            "32 KB body: fingerprint64 {fingerprint:?}, compute_stub(4 passes) {stub:?} ({sink})"
        );
    }

    #[test]
    fn empty_payload_is_zeroed() {
        let result = compute_stub(&[], 4);
        assert_eq!(result.samples, 0);
        assert_eq!(result.checksum, FNV_OFFSET);
        assert_eq!(result.rms, 0.0);
        assert_eq!(result.audio_bytes, 0);
    }

    #[test]
    fn odd_trailing_byte_is_ignored() {
        let even = compute_stub(&[1, 0, 2, 0], 1);
        let odd = compute_stub(&[1, 0, 2, 0, 9], 1);
        assert_eq!(even.checksum, odd.checksum);
        assert_eq!(even.samples, odd.samples);
        assert_eq!(odd.audio_bytes, 5);
    }
}

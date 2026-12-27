//! Seeded and keyed equivalents of `crate::verify`: the expected stub output
//! for `(workload seed, session, oldest..=newest)` under the run secret
//! (`docs/HARNESS_ARTIFACT_CONTRACT.md` §3). Seed 0 and secret 0 reproduce
//! `verify::verify_partial` exactly.

use stt_stub::{compute_stub, fingerprint64, keyed_transcript};

use crate::{
    protocol::{FRAME_BYTES, PartialMessage, frame_payload_seeded},
    verify::{ExpectedConfig, MAX_VERIFY_FRAMES, Mismatch, MismatchKind, rms_matches},
};

/// Per-attempt values every expected payload and transcript depends on.
#[derive(Debug, Clone, Copy)]
pub struct Keys {
    pub seed: u64,
    pub secret: u64,
}

/// Concatenated PCM a gateway should have POSTed for frames
/// `oldest..=newest` of `session`. Reuses `out`'s allocation.
pub fn concat_payload_seeded(
    seed: u64,
    session: usize,
    oldest: u64,
    newest: u64,
    out: &mut Vec<u8>,
) {
    out.clear();
    if newest < oldest {
        return;
    }
    for seq in oldest..=newest {
        out.extend_from_slice(&frame_payload_seeded(seed, session, seq));
    }
}

/// `fingerprint64` of the expected request body for a range, the key the
/// witness ledger is matched on. `None` when the range is not checkable.
pub fn range_fingerprint(
    seed: u64,
    session: usize,
    oldest: u64,
    newest: u64,
    scratch: &mut Vec<u8>,
) -> Option<u64> {
    if oldest == 0 || newest < oldest || newest - oldest >= MAX_VERIFY_FRAMES {
        return None;
    }
    concat_payload_seeded(seed, session, oldest, newest, scratch);
    Some(fingerprint64(scratch))
}

pub struct Checked {
    pub mismatches: Vec<Mismatch>,
    /// Fingerprint of the expected audio; `None` when it was not rebuilt.
    pub fingerprint: Option<u64>,
}

fn mismatch(kind: MismatchKind, detail: String) -> Mismatch {
    Mismatch { kind, detail }
}

/// Check every value of `partial` against the shared stub for the frames it
/// claims to cover. Does not check continuity.
pub fn verify_partial_keyed(
    keys: Keys,
    session: usize,
    partial: &PartialMessage,
    expected: ExpectedConfig,
    scratch: &mut Vec<u8>,
) -> Checked {
    let mut out = Vec::new();
    let (oldest, newest) = (partial.oldest_frame_seq, partial.newest_frame_seq);
    if oldest == 0 || newest < oldest {
        out.push(mismatch(
            MismatchKind::InvalidRange,
            format!("oldest={oldest} newest={newest}"),
        ));
        return Checked {
            mismatches: out,
            fingerprint: None,
        };
    }
    let range = (newest - oldest).saturating_add(1);
    if partial.frames != range {
        out.push(mismatch(
            MismatchKind::Frames,
            format!(
                "frames={} but range {oldest}..={newest} is {range}",
                partial.frames
            ),
        ));
    }
    let range_bytes = range.saturating_mul(FRAME_BYTES as u64);
    if partial.audio_bytes != range_bytes {
        out.push(mismatch(
            MismatchKind::AudioBytes,
            format!("audio_bytes={} expected {range_bytes}", partial.audio_bytes),
        ));
    }
    if partial.cpu_passes != expected.cpu_passes {
        out.push(mismatch(
            MismatchKind::CpuPasses,
            format!(
                "cpu_passes={} expected {}",
                partial.cpu_passes, expected.cpu_passes
            ),
        ));
    }
    if partial.model_delay_ms != expected.model_delay_ms {
        out.push(mismatch(
            MismatchKind::ModelDelayMs,
            format!(
                "model_delay_ms={} expected {}",
                partial.model_delay_ms, expected.model_delay_ms
            ),
        ));
    }
    if range > MAX_VERIFY_FRAMES {
        out.push(mismatch(
            MismatchKind::RangeTooLarge,
            format!("range of {range} frames exceeds {MAX_VERIFY_FRAMES}"),
        ));
        return Checked {
            mismatches: out,
            fingerprint: None,
        };
    }

    concat_payload_seeded(keys.seed, session, oldest, newest, scratch);
    let fingerprint = fingerprint64(scratch);
    let want = compute_stub(scratch, expected.cpu_passes);
    let want_transcript = keyed_transcript(want.checksum, keys.secret);
    if partial.checksum != want.checksum {
        out.push(mismatch(
            MismatchKind::Checksum,
            format!("checksum={} expected {}", partial.checksum, want.checksum),
        ));
    }
    if partial.zero_crossings != want.zero_crossings {
        out.push(mismatch(
            MismatchKind::ZeroCrossings,
            format!(
                "zero_crossings={} expected {}",
                partial.zero_crossings, want.zero_crossings
            ),
        ));
    }
    if partial.samples != want.samples {
        out.push(mismatch(
            MismatchKind::Samples,
            format!("samples={} expected {}", partial.samples, want.samples),
        ));
    }
    if !rms_matches(partial.rms, want.rms) {
        out.push(mismatch(
            MismatchKind::Rms,
            format!("rms={} expected {}", partial.rms, want.rms),
        ));
    }
    if partial.transcript != want_transcript {
        out.push(mismatch(
            MismatchKind::Transcript,
            format!(
                "transcript={:?} expected {want_transcript:?}",
                partial.transcript
            ),
        ));
    }
    Checked {
        mismatches: out,
        fingerprint: Some(fingerprint),
    }
}

#[cfg(test)]
mod tests {
    use stt_stub::compute_stub_keyed;

    use super::*;
    use crate::{protocol::frame_payload, verify::verify_partial};

    const CFG: ExpectedConfig = ExpectedConfig {
        cpu_passes: 4,
        model_delay_ms: 75,
    };

    fn honest(keys: Keys, session: usize, oldest: u64, newest: u64) -> PartialMessage {
        let mut payload = Vec::new();
        concat_payload_seeded(keys.seed, session, oldest, newest, &mut payload);
        let stub = compute_stub_keyed(&payload, CFG.cpu_passes, keys.secret);
        PartialMessage {
            oldest_frame_seq: oldest,
            newest_frame_seq: newest,
            frames: newest - oldest + 1,
            rms: stub.rms,
            zero_crossings: stub.zero_crossings,
            checksum: stub.checksum,
            samples: stub.samples,
            transcript: stub.transcript.to_string(),
            audio_bytes: stub.audio_bytes,
            cpu_passes: CFG.cpu_passes,
            model_delay_ms: CFG.model_delay_ms,
            flush_lateness_ms: 0.0,
            inflight_model_jobs: 1,
        }
    }

    fn kinds(checked: &Checked) -> Vec<MismatchKind> {
        checked.mismatches.iter().map(|m| m.kind).collect()
    }

    #[test]
    fn seed_zero_secret_zero_agrees_with_the_legacy_verifier() {
        let keys = Keys { seed: 0, secret: 0 };
        let mut scratch = Vec::new();
        let mut tampered = honest(keys, 9, 51, 100);
        tampered.zero_crossings += 1;
        tampered.transcript = "nope".to_string();
        tampered.cpu_passes = 3;
        for (session, partial) in [
            (7_919, honest(keys, 7_919, 1, 50)),
            (3, honest(keys, 4, 1, 50)),
            (9, tampered),
        ] {
            let legacy = verify_partial(session, &partial, CFG, &mut scratch);
            let keyed = verify_partial_keyed(keys, session, &partial, CFG, &mut scratch);
            assert_eq!(keyed.mismatches, legacy, "session {session}");
        }
        let legacy_body: Vec<u8> = (1..=50).flat_map(|seq| frame_payload(5, seq)).collect();
        assert_eq!(
            range_fingerprint(0, 5, 1, 50, &mut scratch),
            Some(fingerprint64(&legacy_body))
        );
    }

    #[test]
    fn seeded_and_keyed_partials_verify_only_under_their_own_keys() {
        let keys = Keys {
            seed: 0x00C0_FFEE,
            secret: 0x5EED_CAFE_F00D_1234,
        };
        let mut scratch = Vec::new();
        let partial = honest(keys, 12, 101, 150);
        let ok = verify_partial_keyed(keys, 12, &partial, CFG, &mut scratch);
        assert!(ok.mismatches.is_empty(), "{:?}", ok.mismatches);
        assert_eq!(
            ok.fingerprint,
            range_fingerprint(keys.seed, 12, 101, 150, &mut scratch)
        );

        let other_seed = Keys {
            seed: keys.seed + 1,
            ..keys
        };
        let wrong = verify_partial_keyed(other_seed, 12, &partial, CFG, &mut scratch);
        assert!(kinds(&wrong).contains(&MismatchKind::Checksum));
        assert_ne!(wrong.fingerprint, ok.fingerprint);
    }

    #[test]
    fn a_locally_computed_stub_gets_only_the_transcript_wrong() {
        // Find a secret under which this batch's keyed word differs from the
        // unkeyed one (true for 23 of 24 secrets).
        let mut scratch = Vec::new();
        let unkeyed = honest(
            Keys {
                seed: 77,
                secret: 0,
            },
            2,
            1,
            50,
        );
        let secret = (1..100_u64)
            .find(|&s| keyed_transcript(unkeyed.checksum, s) != unkeyed.transcript)
            .unwrap();
        let keys = Keys { seed: 77, secret };
        let checked = verify_partial_keyed(keys, 2, &unkeyed, CFG, &mut scratch);
        assert_eq!(kinds(&checked), vec![MismatchKind::Transcript]);
    }

    #[test]
    fn unverifiable_ranges_have_no_fingerprint() {
        let mut scratch = Vec::new();
        assert_eq!(range_fingerprint(0, 0, 0, 5, &mut scratch), None);
        assert_eq!(range_fingerprint(0, 0, 6, 5, &mut scratch), None);
        assert_eq!(range_fingerprint(0, 0, 1, u64::MAX, &mut scratch), None);
        assert_eq!(
            range_fingerprint(0, 0, 1, MAX_VERIFY_FRAMES + 1, &mut scratch),
            None
        );
        let keys = Keys { seed: 0, secret: 0 };
        let mut huge = honest(keys, 0, 1, 1);
        huge.newest_frame_seq = u64::MAX;
        let checked = verify_partial_keyed(keys, 0, &huge, CFG, &mut scratch);
        assert!(kinds(&checked).contains(&MismatchKind::RangeTooLarge));
        assert_eq!(checked.fingerprint, None);
    }
}

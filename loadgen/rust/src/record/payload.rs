//! Non-allocating twin of [`crate::protocol::frame_payload_seeded`].
//!
//! The recorder fills one reused buffer per session instead of allocating a
//! `Vec` per frame. The algorithm is duplicated rather than shared because the
//! legacy generator must stay untouched; `fill_matches_protocol_generator`
//! pins the two together.

use crate::protocol::FRAME_BYTES;

const SPLITMIX_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
const SAW_PERIOD: i32 = 20_000;
const SAW_STEP: i32 = 17;
const NOISE_HALF: i32 = 256;

/// splitmix64 finalizer; `mix64(0) == 0`.
pub const fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Write frame `seq` of `session` under `seed` into `out`.
///
/// # Panics
/// If `out` is not exactly [`FRAME_BYTES`] long.
pub fn fill_frame_seeded(seed: u64, session: u32, seq: u64, out: &mut [u8]) {
    assert_eq!(out.len(), FRAME_BYTES, "payload buffer must be one frame");
    let mut state = mix64(mix64(u64::from(session) ^ mix64(seed)) ^ seq);
    let mut carrier = (state % SAW_PERIOD as u64) as i32;
    for chunk in out.chunks_exact_mut(8) {
        state = state.wrapping_add(SPLITMIX_GAMMA);
        let noise = mix64(state);
        for (lane, sample) in chunk.chunks_exact_mut(2).enumerate() {
            let jitter = ((noise >> (16 * lane)) & 0x1FF) as i32 - NOISE_HALF;
            let value = carrier - SAW_PERIOD / 2 + jitter;
            sample.copy_from_slice(&(value as i16).to_le_bytes());
            carrier += SAW_STEP;
            if carrier >= SAW_PERIOD {
                carrier -= SAW_PERIOD;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::frame_payload_seeded;

    #[test]
    fn fill_matches_protocol_generator() {
        // A dirty buffer proves every byte is overwritten.
        let mut buf = [0xA5_u8; FRAME_BYTES];
        for seed in [0_u64, 1, 0x00C0_FFEE_D00D_F00D, u64::MAX] {
            for session in [0_u32, 1, 7, 160, 9_099, u32::MAX] {
                for seq in [1_u64, 2, 11, 125, 4_500, 1 << 40] {
                    fill_frame_seeded(seed, session, seq, &mut buf);
                    assert_eq!(
                        buf.as_slice(),
                        frame_payload_seeded(seed, session as usize, seq).as_slice(),
                        "seed {seed:#x} session {session} seq {seq}"
                    );
                }
            }
        }
    }

    #[test]
    fn mix64_fixes_zero() {
        assert_eq!(mix64(0), 0);
        assert_ne!(mix64(1), 1);
    }
}

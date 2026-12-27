//! Per-connection frame buffer. Pure bookkeeping, no I/O: the session loop
//! pushes frames in and takes batches out, and every batch taken covers the
//! frame range right after the previous one (the tiling the harness checks).

use tokio::time::Instant;

use crate::protocol::FRAME_BYTES;

/// One flush worth of audio: frames `oldest_seq..=newest_seq`.
#[derive(Debug)]
pub struct Batch {
    pub oldest_seq: u64,
    pub newest_seq: u64,
    /// Frames received for this range (`newest_seq - oldest_seq + 1`).
    pub frames: u64,
    /// Concatenated PCM sent to inference. Shorter than `frames * 640` only
    /// when the `drop_audio` mutant withheld frames.
    pub body: Vec<u8>,
    pub oldest_at: Instant,
    pub newest_at: Instant,
}

#[derive(Debug, Default)]
pub struct Batcher {
    /// Sequence number of the last frame received (frames are 1-based).
    last_seq: u64,
    body: Vec<u8>,
    arrivals: Vec<Instant>,
}

impl Batcher {
    /// Record one frame. `keep == false` counts the frame (it still advances
    /// the sequence and the batch's frame count) but leaves its audio out of
    /// the body. Returns the frame's sequence number.
    pub fn push(&mut self, payload: &[u8], keep: bool, now: Instant) -> u64 {
        debug_assert_eq!(payload.len(), FRAME_BYTES);
        self.last_seq += 1;
        self.arrivals.push(now);
        if keep {
            self.body.extend_from_slice(payload);
        }
        self.last_seq
    }

    /// Frames buffered and not yet taken.
    pub fn buffered(&self) -> u64 {
        self.arrivals.len() as u64
    }

    /// True when the next batch has no audio in its body yet.
    pub fn body_is_empty(&self) -> bool {
        self.body.is_empty()
    }

    pub const fn last_seq(&self) -> u64 {
        self.last_seq
    }

    /// Take everything buffered.
    pub fn take(&mut self) -> Option<Batch> {
        self.take_frames(self.buffered())
    }

    /// Take the oldest `count` buffered frames (all of them if fewer are
    /// buffered). A partial take needs every buffered frame's audio to be in
    /// the body; if frames were withheld it takes everything instead.
    pub fn take_frames(&mut self, count: u64) -> Option<Batch> {
        let buffered = self.buffered();
        if buffered == 0 || count == 0 {
            return None;
        }
        let whole = self.body.len() == self.arrivals.len() * FRAME_BYTES;
        let count = if whole { count.min(buffered) } else { buffered };
        let oldest_seq = self.last_seq - buffered + 1;
        let take = count as usize;
        let (body, arrivals) = if count == buffered {
            (
                std::mem::take(&mut self.body),
                std::mem::take(&mut self.arrivals),
            )
        } else {
            let rest_body = self.body.split_off(take * FRAME_BYTES);
            let rest_arrivals = self.arrivals.split_off(take);
            (
                std::mem::replace(&mut self.body, rest_body),
                std::mem::replace(&mut self.arrivals, rest_arrivals),
            )
        };
        Some(Batch {
            oldest_seq,
            newest_seq: oldest_seq + count - 1,
            frames: count,
            body,
            oldest_at: arrivals[0],
            newest_at: arrivals[take - 1],
        })
    }

    /// Forget buffered audio without reporting it (`terminal_silence`).
    pub fn discard(&mut self) {
        self.body.clear();
        self.arrivals.clear();
    }
}

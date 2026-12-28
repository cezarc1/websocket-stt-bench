//! The buffer that carries one batch of PCM from the WebSocket thread to the inference socket.

use crate::config::FRAME_BYTES;

/// Space kept free in front of the PCM. The request head is well under half of this.
const HEAD_ROOM: usize = 512;
/// One flush interval of audio is 50 frames; the slack covers a late flush.
const TYPICAL_FRAMES: usize = 64;
const TYPICAL_CAPACITY: usize = HEAD_ROOM + TYPICAL_FRAMES * FRAME_BYTES;

/// PCM with free space in front, so the HTTP head can be put next to it without moving it.
pub(crate) struct AudioBuf {
    bytes: Vec<u8>,
    request_at: usize,
}

impl AudioBuf {
    pub(crate) fn new() -> Self {
        let mut bytes = Vec::with_capacity(TYPICAL_CAPACITY);
        bytes.resize(HEAD_ROOM, 0);
        Self {
            bytes,
            request_at: HEAD_ROOM,
        }
    }

    pub(crate) fn push(&mut self, pcm: &[u8]) {
        self.bytes.extend_from_slice(pcm);
    }

    pub(crate) fn pcm(&self) -> &[u8] {
        &self.bytes[HEAD_ROOM..]
    }

    /// Call once per batch, after the last `push`.
    pub(crate) fn set_head(&mut self, head: &[u8]) {
        self.request_at = HEAD_ROOM
            .checked_sub(head.len())
            .expect("request head fits; checked at startup");
        self.bytes[self.request_at..HEAD_ROOM].copy_from_slice(head);
    }

    /// The head and the PCM as one slice.
    pub(crate) fn request(&self) -> &[u8] {
        &self.bytes[self.request_at..]
    }

    pub(crate) fn head_fits(head: &[u8]) -> bool {
        head.len() <= HEAD_ROOM
    }

    fn reset(&mut self) {
        self.bytes.truncate(HEAD_ROOM);
        self.request_at = HEAD_ROOM;
    }
}

/// Buffers whose request finished, ready for the next flush. A flush takes one and the result
/// brings one back, so in steady state no flush allocates.
#[derive(Default)]
pub(crate) struct Spares(Vec<AudioBuf>);

impl Spares {
    /// Idle buffers beyond this are freed.
    const KEEP: usize = 2048;

    pub(crate) fn take(&mut self) -> AudioBuf {
        self.0.pop().unwrap_or_else(AudioBuf::new)
    }

    /// A buffer that had to grow during a stall is freed, so one stall does not raise memory for good.
    pub(crate) fn give(&mut self, mut buf: AudioBuf) {
        if self.0.len() < Self::KEEP && buf.bytes.capacity() <= TYPICAL_CAPACITY {
            buf.reset();
            self.0.push(buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_lands_directly_in_front_of_the_pcm() {
        let mut buf = AudioBuf::new();
        buf.push(b"pcm1");
        buf.push(b"pcm2");
        buf.set_head(b"HEAD\r\n\r\n");
        assert_eq!(buf.request(), b"HEAD\r\n\r\npcm1pcm2");
        assert_eq!(buf.pcm(), b"pcm1pcm2");
    }

    #[test]
    fn a_reused_buffer_keeps_nothing_from_its_last_batch() {
        let mut spares = Spares::default();
        let mut buf = AudioBuf::new();
        buf.push(b"old audio");
        buf.set_head(b"a much longer old head");
        spares.give(buf);
        let mut buf = spares.take();
        assert!(buf.pcm().is_empty());
        buf.push(b"new");
        buf.set_head(b"H:");
        assert_eq!(buf.request(), b"H:new");
    }

    #[test]
    fn spares_are_bounded_in_count_and_size() {
        let mut spares = Spares::default();
        let mut grown = AudioBuf::new();
        grown.push(&vec![0; 2 * TYPICAL_CAPACITY]);
        spares.give(grown);
        assert!(spares.0.is_empty());
        for _ in 0..Spares::KEEP + 5 {
            spares.give(AudioBuf::new());
        }
        assert_eq!(spares.0.len(), Spares::KEEP);
    }
}

//! Splits socket bytes into audio frames, which skip `tungstenite`, and everything else, which it handles.

use crate::config::FRAME_BYTES;

const MASK_BYTES: usize = 4;
/// How every audio frame starts: final, binary, masked, 16-bit length of 640.
const AUDIO_START: [u8; 4] = [
    0x82,
    0x80 | 126,
    FRAME_BYTES.to_be_bytes()[6],
    FRAME_BYTES.to_be_bytes()[7],
];
const AUDIO_HEADER_BYTES: usize = AUDIO_START.len() + MASK_BYTES;
const AUDIO_FRAME_BYTES: usize = AUDIO_HEADER_BYTES + FRAME_BYTES;

const FIN: u8 = 0x80;
const MASKED: u8 = 0x80;

pub enum Piece<'a> {
    /// The unmasked PCM of one whole audio frame.
    Audio(&'a [u8]),
    /// The next bytes of any other frame, exactly as received.
    Other(&'a [u8]),
}

/// Tracks frame boundaries only. Every rule of the protocol beyond that stays in `tungstenite`,
/// which sees each non-audio frame whole and never sees part of an audio frame.
#[derive(Default)]
pub struct Framer {
    /// Bytes of the current non-audio frame still to come.
    other_left: u64,
    /// Inside a fragmented message, where a new binary frame is an error for `tungstenite` to report.
    fragmented: bool,
}

impl Framer {
    /// Takes the next piece off the front of `bytes`. `None` means `bytes` ends inside a header or
    /// an audio frame; the caller keeps them (fewer than 648) and calls again with more.
    pub fn next_piece<'a>(
        &mut self,
        bytes: &mut &'a mut [u8],
        audio_allowed: bool,
    ) -> Option<Piece<'a>> {
        if self.other_left == 0 {
            let header = frame_header(bytes)?;
            if audio_allowed && !self.fragmented && bytes.starts_with(&AUDIO_START) {
                if bytes.len() < AUDIO_FRAME_BYTES {
                    return None;
                }
                let (header, pcm) = take(bytes, AUDIO_FRAME_BYTES).split_at_mut(AUDIO_HEADER_BYTES);
                let mask = [header[4], header[5], header[6], header[7]];
                unmask(pcm, mask);
                return Some(Piece::Audio(pcm));
            }
            self.other_left = header.frame_bytes;
            match header.opcode {
                0x0 if header.fin => self.fragmented = false,
                0x1 | 0x2 => self.fragmented = !header.fin,
                _ => {}
            }
        }
        if bytes.is_empty() {
            return None;
        }
        let n = usize::try_from(self.other_left).map_or(bytes.len(), |left| left.min(bytes.len()));
        self.other_left -= n as u64;
        Some(Piece::Other(take(bytes, n)))
    }
}

struct Header {
    fin: bool,
    opcode: u8,
    /// Header and payload.
    frame_bytes: u64,
}

fn frame_header(bytes: &[u8]) -> Option<Header> {
    let [first, second, rest @ ..] = bytes else {
        return None;
    };
    let (length_bytes, payload) = match second & !MASKED {
        126 => (2, u64::from(u16::from_be_bytes(*rest.first_chunk()?))),
        127 => (8, u64::from_be_bytes(*rest.first_chunk()?)),
        short => (0, u64::from(short)),
    };
    let mask_bytes = if second & MASKED == 0 { 0 } else { MASK_BYTES };
    let header_bytes = 2 + length_bytes + mask_bytes;
    (bytes.len() >= header_bytes).then(|| Header {
        fin: first & FIN != 0,
        opcode: first & 0x0F,
        frame_bytes: payload.saturating_add(header_bytes as u64),
    })
}

fn take<'a>(bytes: &mut &'a mut [u8], n: usize) -> &'a mut [u8] {
    let (head, tail) = std::mem::take(bytes).split_at_mut(n);
    *bytes = tail;
    head
}

/// `FRAME_BYTES` is a multiple of 8, so there is no tail to finish byte by byte.
fn unmask(pcm: &mut [u8], [a, b, c, d]: [u8; 4]) {
    const { assert!(FRAME_BYTES.is_multiple_of(8)) }
    let mask = u64::from_ne_bytes([a, b, c, d, a, b, c, d]);
    for word in pcm.as_chunks_mut::<8>().0 {
        *word = (u64::from_ne_bytes(*word) ^ mask).to_ne_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio_frame() -> Vec<u8> {
        let mut frame = AUDIO_START.to_vec();
        frame.extend([9, 8, 7, 6]);
        frame.extend((0..FRAME_BYTES).map(|i| 5 ^ [9, 8, 7, 6][i % 4]));
        frame
    }

    /// Lengths of the audio (`true`) and other (`false`) pieces, and what is left over.
    fn split(framer: &mut Framer, mut input: Vec<u8>) -> (Vec<(bool, usize)>, usize) {
        let mut bytes = &mut input[..];
        let mut pieces = Vec::new();
        while let Some(piece) = framer.next_piece(&mut bytes, true) {
            pieces.push(match piece {
                Piece::Audio(pcm) => {
                    assert!(pcm.iter().all(|b| *b == 5));
                    (true, pcm.len())
                }
                Piece::Other(raw) => (false, raw.len()),
            });
        }
        (pieces, bytes.len())
    }

    #[test]
    fn audio_takes_the_direct_path_again_after_a_fragmented_message() {
        let mut input = vec![0x02, 0x81, 0, 0, 0, 0, 1, 0x80, 0x81, 0, 0, 0, 0, 1];
        input.extend(audio_frame());
        assert_eq!(
            split(&mut Framer::default(), input),
            (vec![(false, 7), (false, 7), (true, FRAME_BYTES)], 0)
        );
    }

    #[test]
    fn a_cut_off_audio_frame_or_header_is_left_for_the_next_read() {
        for cut in 1..AUDIO_FRAME_BYTES {
            let mut input = audio_frame();
            input.truncate(cut);
            assert_eq!(split(&mut Framer::default(), input), (vec![], cut));
        }
    }

    #[test]
    fn a_huge_declared_length_passes_through_without_buffering() {
        let mut input = vec![0x82, 0xFF];
        input.extend([0xFF; 8]);
        input.extend([0; 100]);
        let mut framer = Framer::default();
        assert_eq!(split(&mut framer, input), (vec![(false, 110)], 0));
        assert_eq!(split(&mut framer, vec![0; 50]), (vec![(false, 50)], 0));
    }
}

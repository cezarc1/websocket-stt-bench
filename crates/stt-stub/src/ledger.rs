//! Byte layout of the inference witness ledger
//! (`docs/HARNESS_ARTIFACT_CONTRACT.md` §5). The inference server writes it;
//! the offline judge reads it. Little-endian, no dependencies.

pub const MAGIC: &[u8; 8] = b"STTLED01";
pub const HEADER_BYTES: usize = 40;
pub const RECORD_BYTES: usize = 48;
/// Value of a `d_*` field for a stage the request never reached.
pub const NOT_REACHED: u32 = u32::MAX;

pub const STATUS_OK: u8 = 1;
pub const STATUS_ABANDONED: u8 = 2;
pub const STATUS_REJECTED: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub record_count: u64,
    pub overflow_count: u64,
    pub epoch_monotonic_ns: u64,
    pub epoch_realtime_ns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    /// Body fully received, microseconds since the ledger epoch.
    pub arrive_us: u64,
    pub d_admit_us: u32,
    pub d_compute_start_us: u32,
    pub d_compute_end_us: u32,
    /// Response ready, or the moment the request was abandoned.
    pub d_done_us: u32,
    pub requested_delay_us: u32,
    /// [`crate::fingerprint64`] of the body: the key the judge matches on.
    pub fingerprint: u64,
    /// Stub checksum, diagnostic only (32 bits collide at benchmark volume).
    pub checksum: u32,
    pub audio_bytes: u32,
    pub cpu_passes: u16,
    pub status: u8,
}

impl Header {
    #[must_use]
    pub fn encode(&self) -> [u8; HEADER_BYTES] {
        let mut out = [0_u8; HEADER_BYTES];
        out[..8].copy_from_slice(MAGIC);
        out[8..16].copy_from_slice(&self.record_count.to_le_bytes());
        out[16..24].copy_from_slice(&self.overflow_count.to_le_bytes());
        out[24..32].copy_from_slice(&self.epoch_monotonic_ns.to_le_bytes());
        out[32..40].copy_from_slice(&self.epoch_realtime_ns.to_le_bytes());
        out
    }

    /// `None` when the magic does not match.
    #[must_use]
    pub fn decode(bytes: &[u8; HEADER_BYTES]) -> Option<Self> {
        if &bytes[..8] != MAGIC {
            return None;
        }
        Some(Self {
            record_count: u64_at(bytes, 8),
            overflow_count: u64_at(bytes, 16),
            epoch_monotonic_ns: u64_at(bytes, 24),
            epoch_realtime_ns: u64_at(bytes, 32),
        })
    }
}

impl Record {
    #[must_use]
    pub fn encode(&self) -> [u8; RECORD_BYTES] {
        let mut out = [0_u8; RECORD_BYTES];
        out[..8].copy_from_slice(&self.arrive_us.to_le_bytes());
        out[8..12].copy_from_slice(&self.d_admit_us.to_le_bytes());
        out[12..16].copy_from_slice(&self.d_compute_start_us.to_le_bytes());
        out[16..20].copy_from_slice(&self.d_compute_end_us.to_le_bytes());
        out[20..24].copy_from_slice(&self.d_done_us.to_le_bytes());
        out[24..28].copy_from_slice(&self.requested_delay_us.to_le_bytes());
        out[28..36].copy_from_slice(&self.fingerprint.to_le_bytes());
        out[36..40].copy_from_slice(&self.checksum.to_le_bytes());
        out[40..44].copy_from_slice(&self.audio_bytes.to_le_bytes());
        out[44..46].copy_from_slice(&self.cpu_passes.to_le_bytes());
        out[46] = self.status;
        out
    }

    #[must_use]
    pub fn decode(bytes: &[u8; RECORD_BYTES]) -> Self {
        Self {
            arrive_us: u64_at(bytes, 0),
            d_admit_us: u32_at(bytes, 8),
            d_compute_start_us: u32_at(bytes, 12),
            d_compute_end_us: u32_at(bytes, 16),
            d_done_us: u32_at(bytes, 20),
            requested_delay_us: u32_at(bytes, 24),
            fingerprint: u64_at(bytes, 28),
            checksum: u32_at(bytes, 36),
            audio_bytes: u32_at(bytes, 40),
            cpu_passes: u16::from_le_bytes([bytes[44], bytes[45]]),
            status: bytes[46],
        }
    }
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut raw = [0_u8; 8];
    raw.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(raw)
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut raw = [0_u8; 4];
    raw.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_and_record_round_trip() {
        let header = Header {
            record_count: 3,
            overflow_count: 1,
            epoch_monotonic_ns: 123_456_789_012,
            epoch_realtime_ns: 1_800_000_000_000_000_000,
        };
        assert_eq!(Header::decode(&header.encode()), Some(header));
        assert_eq!(Header::decode(&[0_u8; HEADER_BYTES]), None);

        let record = Record {
            arrive_us: 5_000_000_123,
            d_admit_us: 7,
            d_compute_start_us: 40,
            d_compute_end_us: 95,
            d_done_us: 81_234,
            requested_delay_us: 81_000,
            fingerprint: 0xDEAD_BEEF_0BAD_F00D,
            checksum: 763_539_697,
            audio_bytes: 32_000,
            cpu_passes: 4,
            status: STATUS_OK,
        };
        let bytes = record.encode();
        assert_eq!(bytes[47], 0, "reserved byte stays zero");
        assert_eq!(Record::decode(&bytes), record);
    }
}

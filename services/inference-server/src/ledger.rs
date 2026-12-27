//! In-memory inference witness ledger (`docs/HARNESS_ARTIFACT_CONTRACT.md` §5).
//!
//! One record per `/infer` request, pushed under one short lock when the
//! request finishes, is abandoned or is rejected. Records are stored already
//! encoded (48 bytes each, `stt_stub::ledger` codec) in a `Vec` allocated once
//! at startup, so a push is a bounds check and a 48-byte copy and the
//! download is a plain copy of the buffer.

use axum::body::Bytes;
use stt_stub::ledger::{Header, NOT_REACHED, RECORD_BYTES, Record, STATUS_ABANDONED};

use crate::clock;

pub const DEFAULT_CAPACITY: usize = 4_000_000;

pub struct Ledger {
    records: Vec<[u8; RECORD_BYTES]>,
    /// Our own limit: `Vec::with_capacity` may round up, we never rely on it.
    capacity: usize,
    overflow: u64,
    epoch_monotonic_ns: u64,
    epoch_realtime_ns: u64,
    attempt_id: String,
}

pub struct Counters {
    pub attempt_id: String,
    pub records: u64,
    pub overflow: u64,
    pub capacity: u64,
}

impl Ledger {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            records: Vec::with_capacity(capacity),
            capacity,
            overflow: 0,
            epoch_monotonic_ns: clock::monotonic_ns(),
            epoch_realtime_ns: clock::realtime_ns(),
            attempt_id: String::new(),
        }
    }

    /// Start a new epoch: drop every record (the allocation is kept), zero
    /// the overflow counter and re-read both clocks.
    pub fn reset(&mut self, attempt_id: String) {
        self.records.clear();
        self.overflow = 0;
        self.attempt_id = attempt_id;
        self.epoch_monotonic_ns = clock::monotonic_ns();
        self.epoch_realtime_ns = clock::realtime_ns();
    }

    /// Append one record. `arrive_ns` is the request's `CLOCK_MONOTONIC`
    /// arrival; `record.arrive_us` is filled in here relative to the epoch.
    ///
    /// A request that arrived before the current epoch belongs to the attempt
    /// that was just cleared and is not recorded. When the ledger is full the
    /// record is counted in `overflow` and dropped; the buffer never grows.
    pub fn push(&mut self, arrive_ns: u64, mut record: Record) {
        let Some(since_epoch_ns) = arrive_ns.checked_sub(self.epoch_monotonic_ns) else {
            return;
        };
        if self.records.len() >= self.capacity {
            self.overflow += 1;
            return;
        }
        record.arrive_us = since_epoch_ns / 1_000;
        self.records.push(record.encode());
    }

    #[must_use]
    pub const fn header(&self) -> Header {
        Header {
            record_count: self.records.len() as u64,
            overflow_count: self.overflow,
            epoch_monotonic_ns: self.epoch_monotonic_ns,
            epoch_realtime_ns: self.epoch_realtime_ns,
        }
    }

    #[must_use]
    pub fn counters(&self) -> Counters {
        Counters {
            attempt_id: self.attempt_id.clone(),
            records: self.records.len() as u64,
            overflow: self.overflow,
            capacity: self.capacity as u64,
        }
    }

    /// Encoded records `start..end`, or `None` if the ledger was reset since
    /// the caller read `epoch_monotonic_ns` (or no longer holds that range).
    #[must_use]
    pub fn chunk(&self, epoch_monotonic_ns: u64, start: usize, end: usize) -> Option<Bytes> {
        if self.epoch_monotonic_ns != epoch_monotonic_ns {
            return None;
        }
        self.records
            .get(start..end)
            .map(|records| Bytes::copy_from_slice(records.as_flattened()))
    }

    #[cfg(test)]
    pub const fn allocated(&self) -> usize {
        self.records.capacity()
    }
}

/// Microseconds from `arrive_ns` to `at_ns`, kept below [`NOT_REACHED`].
#[must_use]
pub fn delta_us(arrive_ns: u64, at_ns: u64) -> u32 {
    let micros = at_ns.saturating_sub(arrive_ns) / 1_000;
    u32::try_from(micros).map_or(NOT_REACHED - 1, |micros| micros.min(NOT_REACHED - 1))
}

/// A record with nothing reached yet. It is what gets pushed if the request
/// is dropped before any stage: status abandoned, every stage `NOT_REACHED`.
#[must_use]
pub fn blank_record(audio_bytes: usize, cpu_passes: u32) -> Record {
    Record {
        arrive_us: 0,
        d_admit_us: NOT_REACHED,
        d_compute_start_us: NOT_REACHED,
        d_compute_end_us: NOT_REACHED,
        d_done_us: NOT_REACHED,
        requested_delay_us: NOT_REACHED,
        fingerprint: 0,
        checksum: 0,
        audio_bytes: u32::try_from(audio_bytes).unwrap_or(u32::MAX),
        cpu_passes: u16::try_from(cpu_passes).unwrap_or(u16::MAX),
        status: STATUS_ABANDONED,
    }
}

#[cfg(test)]
mod tests {
    use stt_stub::ledger::{STATUS_OK, STATUS_REJECTED};

    use super::*;

    fn decode(ledger: &Ledger) -> Vec<Record> {
        let header = ledger.header();
        let total = header.record_count as usize;
        let bytes = ledger
            .chunk(header.epoch_monotonic_ns, 0, total)
            .expect("same epoch");
        bytes
            .chunks_exact(RECORD_BYTES)
            .map(|raw| Record::decode(raw.try_into().expect("48 bytes")))
            .collect()
    }

    #[test]
    fn push_records_arrival_relative_to_the_epoch() {
        let mut ledger = Ledger::new(8);
        let epoch = ledger.header().epoch_monotonic_ns;
        let mut record = blank_record(32_000, 4);
        record.status = STATUS_OK;
        record.fingerprint = 0xABCD;
        ledger.push(epoch + 2_500_999, record);

        let records = decode(&ledger);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].arrive_us, 2_500);
        assert_eq!(records[0].fingerprint, 0xABCD);
        assert_eq!(records[0].audio_bytes, 32_000);
        assert_eq!(records[0].cpu_passes, 4);
        assert_eq!(records[0].d_admit_us, NOT_REACHED);
    }

    #[test]
    fn overflow_counts_and_never_grows() {
        let mut ledger = Ledger::new(3);
        let allocated = ledger.allocated();
        let epoch = ledger.header().epoch_monotonic_ns;
        for i in 0..10_u64 {
            let mut record = blank_record(640, 4);
            record.fingerprint = i;
            ledger.push(epoch + i, record);
        }
        let header = ledger.header();
        assert_eq!(header.record_count, 3);
        assert_eq!(header.overflow_count, 7);
        assert_eq!(ledger.allocated(), allocated);
        // The first three are kept, in push order.
        let kept: Vec<u64> = decode(&ledger).iter().map(|r| r.fingerprint).collect();
        assert_eq!(kept, [0, 1, 2]);
        let counters = ledger.counters();
        assert_eq!(
            (counters.records, counters.overflow, counters.capacity),
            (3, 7, 3)
        );
    }

    #[test]
    fn reset_clears_records_and_counters_and_moves_the_epoch() {
        let mut ledger = Ledger::new(1);
        let allocated = ledger.allocated();
        let first = ledger.header();
        ledger.push(first.epoch_monotonic_ns, blank_record(2, 1));
        ledger.push(first.epoch_monotonic_ns, blank_record(2, 1));
        assert_eq!(ledger.header().overflow_count, 1);

        ledger.reset("attempt-2".to_owned());
        let second = ledger.header();
        assert_eq!((second.record_count, second.overflow_count), (0, 0));
        assert!(second.epoch_monotonic_ns >= first.epoch_monotonic_ns);
        assert!(second.epoch_realtime_ns >= first.epoch_realtime_ns);
        assert_eq!(ledger.counters().attempt_id, "attempt-2");
        assert_eq!(ledger.allocated(), allocated);
        // A download that started in the old epoch is refused.
        if second.epoch_monotonic_ns != first.epoch_monotonic_ns {
            assert!(ledger.chunk(first.epoch_monotonic_ns, 0, 0).is_none());
        }
    }

    #[test]
    fn requests_from_before_the_epoch_are_not_recorded() {
        let mut ledger = Ledger::new(4);
        let epoch = ledger.header().epoch_monotonic_ns;
        ledger.push(epoch - 1, blank_record(2, 1));
        assert_eq!(ledger.header().record_count, 0);
        assert_eq!(ledger.header().overflow_count, 0);
    }

    #[test]
    fn deltas_saturate_below_the_not_reached_marker() {
        assert_eq!(delta_us(1_000, 1_999), 0);
        assert_eq!(delta_us(1_000, 3_000), 2);
        assert_eq!(delta_us(5_000, 1_000), 0);
        assert_eq!(delta_us(0, u64::MAX), NOT_REACHED - 1);
        let blank = blank_record(usize::MAX, u32::MAX);
        assert_eq!(blank.audio_bytes, u32::MAX);
        assert_eq!(blank.cpu_passes, u16::MAX);
        assert_ne!(blank.status, STATUS_OK);
        assert_ne!(blank.status, STATUS_REJECTED);
    }
}

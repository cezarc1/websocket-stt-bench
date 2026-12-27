//! Readers for the attempt-directory files of
//! `docs/HARNESS_ARTIFACT_CONTRACT.md` §2-§6. Every reader treats its input
//! as hostile: a truncated file, a bad magic or a length that overruns the
//! file becomes a [`Defect`], never a panic or an unbounded allocation.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

use serde::Deserialize;
use stt_stub::ledger;

pub const RUN_FORMAT: &str = "stt-artifact/1";
pub const RUNNER_FORMAT: &str = "stt-runner/1";
pub const MANIFEST_FORMAT: &str = "stt-manifest/1";
pub const FRAMES_MAGIC: &[u8; 8] = b"STTFRM01";
pub const INBOUND_MAGIC: &[u8; 8] = b"STTINB01";
pub const FRAME_RECORD_BYTES: u64 = 12;
pub const INBOUND_HEADER_BYTES: usize = 16;
/// Inbound payloads are truncated to this many bytes by the recorder.
pub const INBOUND_MAX_PAYLOAD: u64 = 65_536;

/// Why an input cannot be used, as a verdict reason code plus detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Defect {
    pub code: &'static str,
    pub detail: String,
}

/// An unknown `format` string or magic, or bytes that are not the format at all.
fn unknown(detail: String) -> Defect {
    Defect {
        code: "format_unknown",
        detail,
    }
}

/// Contents that overrun or fall short of the file's own header count (§7.5).
fn miscount(detail: String) -> Defect {
    Defect {
        code: "counters_mismatch",
        detail,
    }
}

#[derive(Debug, Deserialize)]
pub struct RunJson {
    pub attempt_id: String,
    pub workload_seed: String,
    pub plan: PlanJson,
    pub epoch: EpochJson,
    pub counters: CountersJson,
    /// §7.7: `false` when the recorder was interrupted. Absent means complete.
    #[serde(default)]
    pub completed: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct PlanJson {
    pub sessions: u64,
    pub ramp_us: u64,
    pub spread_us: u64,
    pub warmup_us: u64,
    pub measure_us: u64,
    pub margin_us: u64,
    pub drain_us: u64,
    pub measure_start_us: u64,
    pub measure_end_us: u64,
    pub send_end_us: u64,
    pub frame_interval_us: u64,
    pub frame_bytes: u64,
}

#[derive(Debug, Deserialize)]
pub struct EpochJson {
    pub monotonic_ns: u64,
}

#[derive(Debug, Deserialize)]
pub struct CountersJson {
    pub frames_recorded: u64,
    pub inbound_records: u64,
}

#[derive(Debug, Deserialize)]
pub struct SessionLine {
    pub session: u64,
    #[serde(default)]
    pub connect_start_us: Option<u64>,
    #[serde(default)]
    pub connect_end_us: Option<u64>,
    pub first_tick_us: Option<u64>,
    pub frames_attempted: Option<u64>,
    pub frames_completed: Option<u64>,
    pub end_us: Option<u64>,
    pub outcome: String,
}

#[derive(Debug, Deserialize)]
pub struct RunnerJson {
    pub attempt_id: String,
    pub run_secret: String,
    pub workload_seed: String,
    pub expected: RunnerExpected,
    pub loadgen: RunnerLoadgen,
    pub gateway: RunnerGateway,
    #[serde(default)]
    pub inference: RunnerInference,
    #[serde(default)]
    pub node: RunnerNode,
}

#[derive(Debug, Deserialize)]
pub struct RunnerExpected {
    pub cpu_passes: u32,
    pub model_delay_ms: u64,
}

#[derive(Debug, Deserialize)]
pub struct RunnerLoadgen {
    pub exit_code: i64,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
pub struct RunnerGateway {
    pub restarts_before: u64,
    pub restarts_after: u64,
}

#[derive(Debug, Default, Deserialize)]
pub struct RunnerInference {
    #[serde(default)]
    pub ledgers: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct RunnerNode {
    #[serde(default)]
    pub foreign_pods: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub files: BTreeMap<String, ManifestEntry>,
}

#[derive(Debug, Deserialize)]
pub struct ManifestEntry {
    pub bytes: u64,
    pub sha256: String,
    #[serde(default)]
    pub records: Option<u64>,
}

/// The SLO file. §7.7: a key the judge does not know is an error at every
/// level, so a misspelt threshold cannot silently fall back to a default.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slo {
    pub version: String,
    #[serde(default, rename = "_comment")]
    _comment: Option<String>,
    pub gates: SloGates,
    pub harness: SloHarness,
    #[serde(default, rename = "expected")]
    _expected: SloExpected,
    #[serde(default)]
    pub cadence: SloCadence,
    #[serde(default)]
    pub experience: SloExperience,
    #[serde(default)]
    pub witness: SloWitness,
}

/// Protocol expectations recorded next to the gates; not judged directly
/// (the cadence gate is what enforces the flush interval).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SloExpected {
    #[serde(default, rename = "flush_interval_ms")]
    _flush_interval_ms: Option<f64>,
}

/// §7.5 witness tolerances: recorder and simulator read the clock at
/// slightly different points.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SloWitness {
    pub clock_tolerance_us: u64,
    pub overlap_tolerance_us: u64,
}

impl Default for SloWitness {
    fn default() -> Self {
        Self {
            clock_tolerance_us: 1_000,
            overlap_tolerance_us: 5_000,
        }
    }
}

/// §7.6 cadence gate.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SloCadence {
    pub min_median_frames: f64,
}

impl Default for SloCadence {
    fn default() -> Self {
        Self {
            min_median_frames: 40.0,
        }
    }
}

/// §7.6 reported metrics.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SloExperience {
    pub bad_latency_ms: f64,
}

impl Default for SloExperience {
    fn default() -> Self {
        Self {
            bad_latency_ms: 350.0,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SloGates {
    pub newest_p50_ms: f64,
    pub newest_p95_ms: f64,
    pub oldest_p50_ms: f64,
    pub oldest_p95_ms: f64,
    pub error_rate: f64,
    /// §7.7 frame-weighted gate; defaults to the oldest-frame p95 number.
    #[serde(default = "default_frame_p95_ms")]
    pub frame_p95_ms: f64,
}

const fn default_frame_p95_ms() -> f64 {
    1_650.0
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SloHarness {
    pub harness_lag_p99_ms: f64,
    pub blocked_send_us: i64,
    pub wake_after_block_us: i64,
}

/// `"0x…"` with 1-16 hex digits.
pub fn parse_hex_u64(text: &str) -> Option<u64> {
    let digits = text.strip_prefix("0x")?;
    if digits.is_empty() || digits.len() > 16 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}

/// A file name that stays inside the attempt directory.
pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// Parse `sessions.jsonl`: one strict JSON object per line.
pub fn read_sessions(path: &Path) -> Result<Vec<SessionLine>, Defect> {
    let file =
        File::open(path).map_err(|err| unknown(format!("sessions.jsonl: cannot open: {err}")))?;
    let mut rows = Vec::new();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line =
            line.map_err(|err| unknown(format!("sessions.jsonl line {}: {err}", index + 1)))?;
        let row: SessionLine = serde_json::from_str(&line)
            .map_err(|err| unknown(format!("sessions.jsonl line {}: {err}", index + 1)))?;
        rows.push(row);
    }
    Ok(rows)
}

/// Where one session's records sit inside `frames.bin` or `inbound.bin`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Span {
    pub offset: u64,
    pub bytes: u64,
    pub records: u64,
}

#[derive(Debug)]
pub struct BinIndex {
    /// Indexed by session id; sessions absent from the file have an empty span.
    pub spans: Vec<Span>,
    pub total_records: u64,
    /// The count the file header declares (sessions for frames, records for inbound).
    pub declared: u64,
}

fn read_array<const N: usize>(reader: &mut impl Read) -> Option<[u8; N]> {
    let mut buffer = [0_u8; N];
    reader.read_exact(&mut buffer).ok()?;
    Some(buffer)
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut raw = [0_u8; 4];
    raw.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(raw)
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut raw = [0_u8; 8];
    raw.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(raw)
}

fn open_sized(path: &Path, name: &str) -> Result<(BufReader<File>, u64), Defect> {
    let file = File::open(path).map_err(|err| unknown(format!("{name}: cannot open: {err}")))?;
    let length = file
        .metadata()
        .map_err(|err| unknown(format!("{name}: cannot stat: {err}")))?
        .len();
    Ok((BufReader::new(file), length))
}

/// Index `frames.bin` (§4.3) without loading the records.
pub fn index_frames(path: &Path, planned_sessions: usize) -> Result<BinIndex, Defect> {
    const NAME: &str = "frames.bin";
    let (mut reader, length) = open_sized(path, NAME)?;
    let header: [u8; 16] =
        read_array(&mut reader).ok_or_else(|| unknown(format!("{NAME}: truncated header")))?;
    if &header[..8] != FRAMES_MAGIC {
        return Err(unknown(format!("{NAME}: bad magic")));
    }
    let declared = u64::from(u32_at(&header, 8));
    let mut spans = vec![Span::default(); planned_sessions];
    let mut position = 16_u64;
    let mut total_records = 0_u64;
    let mut previous: Option<u32> = None;
    for _ in 0..declared {
        let head: [u8; 8] = read_array(&mut reader)
            .ok_or_else(|| miscount(format!("{NAME}: truncated at byte {position}")))?;
        let session = u32_at(&head, 0);
        let count = u64::from(u32_at(&head, 4));
        position += 8;
        if previous.is_some_and(|p| session <= p) || session as usize >= planned_sessions {
            return Err(unknown(format!(
                "{NAME}: session {session} out of order or beyond the {planned_sessions} planned"
            )));
        }
        previous = Some(session);
        let bytes = count * FRAME_RECORD_BYTES;
        if bytes > length - position.min(length) {
            return Err(miscount(format!(
                "{NAME}: session {session} claims {count} frames, past the end of the file"
            )));
        }
        spans[session as usize] = Span {
            offset: position,
            bytes,
            records: count,
        };
        reader
            .seek_relative(bytes as i64)
            .map_err(|err| unknown(format!("{NAME}: seek failed: {err}")))?;
        position += bytes;
        total_records += count;
    }
    if position != length {
        return Err(miscount(format!(
            "{NAME}: {} trailing bytes after the last session",
            length - position
        )));
    }
    Ok(BinIndex {
        spans,
        total_records,
        declared,
    })
}

/// Index `inbound.bin` (§4.4) by walking every record header.
pub fn index_inbound(path: &Path, planned_sessions: usize) -> Result<BinIndex, Defect> {
    const NAME: &str = "inbound.bin";
    let (mut reader, length) = open_sized(path, NAME)?;
    let header: [u8; 16] =
        read_array(&mut reader).ok_or_else(|| unknown(format!("{NAME}: truncated header")))?;
    if &header[..8] != INBOUND_MAGIC {
        return Err(unknown(format!("{NAME}: bad magic")));
    }
    let declared = u64_at(&header, 8);
    let mut spans = vec![Span::default(); planned_sessions];
    let mut position = 16_u64;
    let mut total_records = 0_u64;
    let mut previous = 0_u32;
    while position < length {
        let head: [u8; INBOUND_HEADER_BYTES] = read_array(&mut reader)
            .ok_or_else(|| miscount(format!("{NAME}: truncated record at byte {position}")))?;
        let session = u32_at(&head, 0);
        let payload = u64::from(u32_at(&head, 12));
        let record_bytes = INBOUND_HEADER_BYTES as u64 + payload;
        if session < previous || session as usize >= planned_sessions {
            return Err(unknown(format!(
                "{NAME}: record at byte {position} has session {session}, out of order or \
                 beyond the {planned_sessions} planned"
            )));
        }
        if record_bytes > length - position {
            return Err(miscount(format!(
                "{NAME}: record at byte {position} has length {payload}, past the end of the file"
            )));
        }
        if payload > INBOUND_MAX_PAYLOAD {
            return Err(unknown(format!(
                "{NAME}: record at byte {position} has length {payload}, past the recorder's limit"
            )));
        }
        previous = session;
        let span = &mut spans[session as usize];
        if span.records == 0 {
            span.offset = position;
        }
        span.bytes += record_bytes;
        span.records += 1;
        reader
            .seek_relative(payload as i64)
            .map_err(|err| unknown(format!("{NAME}: seek failed: {err}")))?;
        position += record_bytes;
        total_records += 1;
    }
    Ok(BinIndex {
        spans,
        total_records,
        declared,
    })
}

/// Read one session's span into `out` (replacing its contents).
pub fn read_span(file: &mut File, span: Span, out: &mut Vec<u8>) -> std::io::Result<()> {
    out.clear();
    if span.bytes == 0 {
        return Ok(());
    }
    file.seek(SeekFrom::Start(span.offset))?;
    file.take(span.bytes).read_to_end(out)?;
    if out.len() as u64 != span.bytes {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

/// One witness record, with times already on the shared monotonic clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Led {
    pub fingerprint: u64,
    pub audio_bytes: u32,
    pub arrive_ns: u64,
    pub done_ns: u64,
    pub status: u8,
    /// `status == ok` and the done stage was reached.
    pub answered: bool,
    pub d_admit_us: u32,
    pub d_done_us: u32,
}

#[derive(Debug)]
pub struct LedgerFile {
    pub overflow: u64,
    pub records: Vec<Led>,
}

/// Read `ledger-<replica>.bin` (§5).
pub fn read_ledger(path: &Path, name: &str) -> Result<LedgerFile, Defect> {
    let (mut reader, length) = open_sized(path, name)?;
    let raw: [u8; ledger::HEADER_BYTES] =
        read_array(&mut reader).ok_or_else(|| unknown(format!("{name}: truncated header")))?;
    let header =
        ledger::Header::decode(&raw).ok_or_else(|| unknown(format!("{name}: bad magic")))?;
    let body = length - ledger::HEADER_BYTES as u64;
    let record_bytes = ledger::RECORD_BYTES as u64;
    if !body.is_multiple_of(record_bytes) {
        return Err(miscount(format!(
            "{name}: {body} record bytes is not a multiple of {record_bytes}"
        )));
    }
    let on_disk = body / record_bytes;
    if on_disk != header.record_count {
        return Err(Defect {
            code: "counters_mismatch",
            detail: format!(
                "{name}: header declares {} records, file holds {on_disk}",
                header.record_count
            ),
        });
    }
    let mut records = Vec::with_capacity(on_disk as usize);
    for index in 0..on_disk {
        let raw: [u8; ledger::RECORD_BYTES] = read_array(&mut reader)
            .ok_or_else(|| unknown(format!("{name}: truncated at record {index}")))?;
        let record = ledger::Record::decode(&raw);
        let arrive_ns = header
            .epoch_monotonic_ns
            .saturating_add(record.arrive_us.saturating_mul(1_000));
        let reached = record.d_done_us != ledger::NOT_REACHED;
        let done_ns = if reached {
            arrive_ns.saturating_add(u64::from(record.d_done_us) * 1_000)
        } else {
            arrive_ns
        };
        records.push(Led {
            fingerprint: record.fingerprint,
            audio_bytes: record.audio_bytes,
            arrive_ns,
            done_ns,
            status: record.status,
            answered: record.status == ledger::STATUS_OK && reached,
            d_admit_us: record.d_admit_us,
            d_done_us: record.d_done_us,
        });
    }
    Ok(LedgerFile {
        overflow: header.overflow_count,
        records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing_is_strict() {
        assert_eq!(parse_hex_u64("0x0"), Some(0));
        assert_eq!(parse_hex_u64("0xFfFfFfFfFfFfFfFf"), Some(u64::MAX));
        for bad in [
            "",
            "0x",
            "12",
            "0x+1",
            "0x10000000000000000",
            "0xzz",
            " 0x1",
        ] {
            assert_eq!(parse_hex_u64(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_plain_names_are_accepted() {
        assert!(is_plain_name("ledger-0.bin"));
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", "/etc/passwd"] {
            assert!(!is_plain_name(bad), "{bad:?}");
        }
    }
}

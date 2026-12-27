//! Writers for the recorder's half of an attempt directory
//! (`docs/HARNESS_ARTIFACT_CONTRACT.md` §2 and §4). Runs only after every
//! session task has been joined.
//!
//! A run that was stopped by a signal is written too, as far as it got, with
//! `run.json` `"completed": false` and WITHOUT `LOADGEN_MANIFEST.json`
//! (contract §7.7), so it can be looked at but never mistaken for evidence.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

use anyhow::Context;
use serde::Serialize;

use super::{
    clock::{ClockPair, ProcessUsage},
    plan::{InboundLimits, Plan},
    session::SessionRecord,
    sha256::Sha256,
};

pub const ARTIFACT_FORMAT: &str = "stt-artifact/1";
pub const MANIFEST_FORMAT: &str = "stt-manifest/1";
pub const FRAMES_MAGIC: &[u8; 8] = b"STTFRM01";
pub const INBOUND_MAGIC: &[u8; 8] = b"STTINB01";

pub const RUN_JSON: &str = "run.json";
pub const SESSIONS_JSONL: &str = "sessions.jsonl";
pub const FRAMES_BIN: &str = "frames.bin";
pub const INBOUND_BIN: &str = "inbound.bin";
pub const LOADGEN_MANIFEST: &str = "LOADGEN_MANIFEST.json";

#[derive(Debug, Serialize)]
pub struct RecorderInfo {
    pub git_sha: String,
    pub version: String,
    pub tokio_workers: usize,
}

#[derive(Debug, Serialize)]
pub struct EpochJson {
    pub monotonic_ns: u64,
    pub realtime_ns: u64,
    /// Width of the `CLOCK_MONOTONIC` bracket the epoch was read in.
    pub read_uncertainty_ns: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counters {
    pub frames_recorded: u64,
    pub inbound_records: u64,
    /// Stored payload bytes (the sum of every record's `len`).
    pub inbound_bytes: u64,
    /// Times any recording buffer had to grow or be reallocated during load.
    pub buffer_regrowths: u64,
    pub truncated_messages: u64,
}

impl Counters {
    pub fn from_sessions(sessions: &[SessionRecord]) -> Self {
        let mut counters = Self::default();
        for session in sessions {
            counters.frames_recorded += session.frames.len() as u64;
            counters.inbound_records += session.inbound.records();
            counters.inbound_bytes += session.inbound.payload_bytes;
            counters.buffer_regrowths +=
                session.frame_regrowths + session.payload_reallocs + session.inbound.regrowths;
            counters.truncated_messages += session.inbound.truncated;
        }
        counters
    }
}

/// `run.json` (§4.1), fields in contract order, then the §7.7 additions:
/// `limits` (the inbound cap every session ran under) and `completed`.
#[derive(Debug, Serialize)]
pub struct RunJson {
    pub format: &'static str,
    pub attempt_id: String,
    pub recorder: RecorderInfo,
    pub args: serde_json::Value,
    pub url: String,
    pub workload_seed: String,
    pub plan: Plan,
    pub epoch: EpochJson,
    pub clock_pairs: Vec<ClockPair>,
    pub process: ProcessUsage,
    pub counters: Counters,
    pub limits: InboundLimits,
    /// `false` when the recorder was stopped by a signal; such a directory
    /// has no `LOADGEN_MANIFEST.json`.
    pub completed: bool,
}

/// One `sessions.jsonl` line (§4.2), fields in contract order.
#[derive(Debug, Serialize)]
struct SessionLine<'a> {
    session: u32,
    planned_start_us: u64,
    connect_start_us: Option<u32>,
    connect_end_us: Option<u32>,
    start_sent_us: Option<u32>,
    first_tick_us: Option<u32>,
    frames_attempted: u64,
    frames_completed: u32,
    close_sent_us: Option<u32>,
    end_us: Option<u32>,
    outcome: &'static str,
    error: Option<&'a str>,
}

/// Formats a `u64` the way the contract writes seeds: `0x` + 16 hex digits.
pub fn hex_u64(value: u64) -> String {
    format!("{value:#018x}")
}

pub fn write_sessions_jsonl(out: &mut dyn Write, sessions: &[SessionRecord]) -> io::Result<u64> {
    for session in sessions {
        let line = SessionLine {
            session: session.session,
            planned_start_us: session.planned_start_us,
            connect_start_us: session.connect_start_us,
            connect_end_us: session.connect_end_us,
            start_sent_us: session.start_sent_us,
            first_tick_us: session.first_tick_us,
            frames_attempted: session.frames.len() as u64,
            frames_completed: session.frames_completed,
            close_sent_us: session.close_sent_us,
            end_us: session.end_us,
            outcome: session.outcome.as_str(),
            error: session.error.as_deref(),
        };
        serde_json::to_writer(&mut *out, &line)?;
        out.write_all(b"\n")?;
    }
    Ok(sessions.len() as u64)
}

pub fn write_frames_bin(out: &mut dyn Write, sessions: &[SessionRecord]) -> io::Result<u64> {
    let session_count = u32::try_from(sessions.len())
        .map_err(|_| io::Error::other("more than u32::MAX sessions"))?;
    out.write_all(FRAMES_MAGIC)?;
    out.write_all(&session_count.to_le_bytes())?;
    out.write_all(&0_u32.to_le_bytes())?;
    let mut records = 0_u64;
    for session in sessions {
        let frame_count = u32::try_from(session.frames.len())
            .map_err(|_| io::Error::other("more than u32::MAX frames in a session"))?;
        out.write_all(&session.session.to_le_bytes())?;
        out.write_all(&frame_count.to_le_bytes())?;
        for frame in &session.frames {
            let mut record = [0_u8; 12];
            record[0..4].copy_from_slice(&frame.attempt_us.to_le_bytes());
            record[4..8].copy_from_slice(&frame.done_us.to_le_bytes());
            record[8] = frame.status;
            out.write_all(&record)?;
        }
        records += u64::from(frame_count);
    }
    Ok(records)
}

pub fn write_inbound_bin(out: &mut dyn Write, sessions: &[SessionRecord]) -> io::Result<u64> {
    let records: u64 = sessions.iter().map(|s| s.inbound.records()).sum();
    out.write_all(INBOUND_MAGIC)?;
    out.write_all(&records.to_le_bytes())?;
    for session in sessions {
        // Each arena already holds its records in the on-disk layout.
        out.write_all(session.inbound.as_bytes())?;
    }
    Ok(records)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManifestEntry {
    pub bytes: u64,
    pub records: Option<u64>,
    pub sha256: String,
}

/// Field and map order are both alphabetical, so the output has sorted keys
/// regardless of serde_json features.
#[derive(Debug, Serialize)]
struct Manifest<'a> {
    files: &'a BTreeMap<String, ManifestEntry>,
    format: &'static str,
}

struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
    bytes: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.update(&buf[..written]);
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Writes `<dir>/<name>` durably: to `<name>.tmp`, fsync, rename. `body`
/// returns the file's record count (`None` for files that have none).
pub fn write_file_atomic(
    dir: &Path,
    name: &str,
    body: &mut dyn FnMut(&mut dyn Write) -> io::Result<Option<u64>>,
) -> anyhow::Result<ManifestEntry> {
    let tmp = dir.join(format!("{name}.tmp"));
    let target = dir.join(name);
    let file = File::create(&tmp).with_context(|| format!("create {tmp:?}"))?;
    let mut writer = HashingWriter {
        inner: BufWriter::with_capacity(1 << 20, file),
        hasher: Sha256::new(),
        bytes: 0,
    };
    let records = body(&mut writer).with_context(|| format!("write {tmp:?}"))?;
    let HashingWriter {
        inner,
        hasher,
        bytes,
    } = writer;
    let file = inner
        .into_inner()
        .map_err(io::IntoInnerError::into_error)
        .with_context(|| format!("flush {tmp:?}"))?;
    file.sync_all().with_context(|| format!("fsync {tmp:?}"))?;
    drop(file);
    std::fs::rename(&tmp, &target).with_context(|| format!("rename {tmp:?} to {target:?}"))?;
    Ok(ManifestEntry {
        bytes,
        records,
        sha256: hasher.finalize_hex(),
    })
}

/// Everything `seal` needs besides the session records.
pub struct RunHeader {
    pub attempt_id: String,
    pub recorder: RecorderInfo,
    pub args: serde_json::Value,
    pub url: String,
    pub workload_seed: u64,
    pub plan: Plan,
    pub epoch: EpochJson,
    pub clock_pairs: Vec<ClockPair>,
    pub process: ProcessUsage,
    pub limits: InboundLimits,
    /// `false`: the run was stopped; write the files but no manifest.
    pub completed: bool,
}

/// Writes the four recorder files, then `LOADGEN_MANIFEST.json`, each via
/// tmp + fsync + rename, then fsyncs the directory. The manifest is the last
/// thing to appear, so a directory that has one is complete.
///
/// With `header.completed == false` the four files are written the same way
/// and the manifest is not: the directory stays unsealed for good.
pub fn seal(
    dir: &Path,
    header: RunHeader,
    sessions: &[SessionRecord],
) -> anyhow::Result<(Counters, BTreeMap<String, ManifestEntry>)> {
    let completed = header.completed;
    let counters = Counters::from_sessions(sessions);
    let mut files = BTreeMap::new();

    let entry = write_file_atomic(dir, SESSIONS_JSONL, &mut |out| {
        write_sessions_jsonl(out, sessions).map(Some)
    })?;
    files.insert(SESSIONS_JSONL.to_owned(), entry);

    let entry = write_file_atomic(dir, FRAMES_BIN, &mut |out| {
        write_frames_bin(out, sessions).map(Some)
    })?;
    anyhow::ensure!(
        entry.records == Some(counters.frames_recorded),
        "frames.bin records disagree with the counters"
    );
    files.insert(FRAMES_BIN.to_owned(), entry);

    let entry = write_file_atomic(dir, INBOUND_BIN, &mut |out| {
        write_inbound_bin(out, sessions).map(Some)
    })?;
    files.insert(INBOUND_BIN.to_owned(), entry);

    let run = RunJson {
        format: ARTIFACT_FORMAT,
        attempt_id: header.attempt_id,
        recorder: header.recorder,
        args: header.args,
        url: header.url,
        workload_seed: hex_u64(header.workload_seed),
        plan: header.plan,
        epoch: header.epoch,
        clock_pairs: header.clock_pairs,
        process: header.process,
        counters,
        limits: header.limits,
        completed,
    };
    let entry = write_file_atomic(dir, RUN_JSON, &mut |out| {
        serde_json::to_writer(&mut *out, &run)?;
        out.write_all(b"\n")?;
        Ok(None)
    })?;
    files.insert(RUN_JSON.to_owned(), entry);

    if completed {
        write_file_atomic(dir, LOADGEN_MANIFEST, &mut |out| {
            let manifest = Manifest {
                files: &files,
                format: MANIFEST_FORMAT,
            };
            serde_json::to_writer(&mut *out, &manifest)?;
            out.write_all(b"\n")?;
            Ok(None)
        })?;
    }
    File::open(dir)
        .and_then(|handle| handle.sync_all())
        .with_context(|| format!("fsync directory {dir:?}"))?;
    Ok((counters, files))
}

/// Readers used by the tests in this module tree to re-parse what the
/// writers produced. Deliberately independent of the writer code paths.
#[cfg(test)]
pub mod testing {
    use std::path::{Path, PathBuf};

    use serde_json::Value;

    use super::*;
    use crate::record::sha256::sha256_hex;

    pub fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "stt-record-test-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ParsedFrame {
        pub attempt_us: u32,
        pub done_us: u32,
        pub status: u8,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ParsedInbound {
        pub session: u32,
        pub recv_us: u32,
        pub opcode: u8,
        pub flags: u8,
        pub close_code: u16,
        pub payload: Vec<u8>,
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    /// `(session id, frames)` per session, in file order.
    pub fn parse_frames(bytes: &[u8]) -> Vec<(u32, Vec<ParsedFrame>)> {
        assert_eq!(&bytes[..8], FRAMES_MAGIC);
        let session_count = u32_at(bytes, 8);
        assert_eq!(u32_at(bytes, 12), 0, "reserved");
        let mut at = 16;
        let mut sessions = Vec::new();
        for _ in 0..session_count {
            let session = u32_at(bytes, at);
            let frame_count = u32_at(bytes, at + 4);
            at += 8;
            let mut frames = Vec::new();
            for _ in 0..frame_count {
                assert_eq!(bytes[at + 9..at + 12], [0, 0, 0], "padding");
                frames.push(ParsedFrame {
                    attempt_us: u32_at(bytes, at),
                    done_us: u32_at(bytes, at + 4),
                    status: bytes[at + 8],
                });
                at += 12;
            }
            sessions.push((session, frames));
        }
        assert_eq!(at, bytes.len(), "trailing bytes in frames.bin");
        sessions
    }

    pub fn parse_inbound(bytes: &[u8]) -> Vec<ParsedInbound> {
        assert_eq!(&bytes[..8], INBOUND_MAGIC);
        let record_count = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        let mut at = 16;
        let mut records = Vec::new();
        while at < bytes.len() {
            let len = u32_at(bytes, at + 12) as usize;
            records.push(ParsedInbound {
                session: u32_at(bytes, at),
                recv_us: u32_at(bytes, at + 4),
                opcode: bytes[at + 8],
                flags: bytes[at + 9],
                close_code: u16::from_le_bytes(bytes[at + 10..at + 12].try_into().unwrap()),
                payload: bytes[at + 16..at + 16 + len].to_vec(),
            });
            at += 16 + len;
        }
        assert_eq!(at, bytes.len());
        assert_eq!(records.len() as u64, record_count);
        records
    }

    pub struct ParsedAttempt {
        pub run: Value,
        pub sessions: Vec<Value>,
        pub frames: Vec<(u32, Vec<ParsedFrame>)>,
        pub inbound: Vec<ParsedInbound>,
    }

    /// Reads a sealed attempt directory, checking that the file set is
    /// exactly the recorder's five files and that the manifest's sizes,
    /// hashes and record counts match the bytes on disk.
    pub fn read_attempt(dir: &Path) -> ParsedAttempt {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                LOADGEN_MANIFEST,
                FRAMES_BIN,
                INBOUND_BIN,
                RUN_JSON,
                SESSIONS_JSONL
            ]
        );

        let manifest_text = std::fs::read_to_string(dir.join(LOADGEN_MANIFEST)).unwrap();
        assert!(
            manifest_text.starts_with(r#"{"files":{"frames.bin":{"bytes":"#),
            "manifest keys must be sorted: {manifest_text}"
        );
        let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
        assert_eq!(manifest["format"], MANIFEST_FORMAT);
        let files = manifest["files"].as_object().unwrap();
        assert_eq!(files.len(), 4);

        let read = |name: &str| {
            let bytes = std::fs::read(dir.join(name)).unwrap();
            let entry = &files[name];
            assert_eq!(entry["bytes"], bytes.len() as u64, "{name} size");
            assert_eq!(entry["sha256"], sha256_hex(&bytes), "{name} sha256");
            bytes
        };
        let run: Value = serde_json::from_slice(&read(RUN_JSON)).unwrap();
        let sessions: Vec<Value> = String::from_utf8(read(SESSIONS_JSONL))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let frames = parse_frames(&read(FRAMES_BIN));
        let inbound = parse_inbound(&read(INBOUND_BIN));

        assert!(files[RUN_JSON]["records"].is_null());
        assert_eq!(files[SESSIONS_JSONL]["records"], sessions.len() as u64);
        let frame_records: u64 = frames.iter().map(|(_, f)| f.len() as u64).sum();
        assert_eq!(files[FRAMES_BIN]["records"], frame_records);
        assert_eq!(files[INBOUND_BIN]["records"], inbound.len() as u64);

        assert_eq!(run["format"], ARTIFACT_FORMAT);
        assert_eq!(run["completed"], true, "a sealed run is a completed run");
        let counters = &run["counters"];
        assert_eq!(counters["frames_recorded"], frame_records);
        assert_eq!(counters["inbound_records"], inbound.len() as u64);
        let payload_bytes: u64 = inbound.iter().map(|r| r.payload.len() as u64).sum();
        assert_eq!(counters["inbound_bytes"], payload_bytes);
        ParsedAttempt {
            run,
            sessions,
            frames,
            inbound,
        }
    }

    /// Reads the directory of a run that was stopped: the four recorder
    /// files and nothing else (no manifest, no leftover `.tmp`), `completed`
    /// false, and counters that still reconcile with the files.
    pub fn read_incomplete_attempt(dir: &Path) -> ParsedAttempt {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [FRAMES_BIN, INBOUND_BIN, RUN_JSON, SESSIONS_JSONL]);
        let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
        let run: Value = serde_json::from_slice(&read(RUN_JSON)).unwrap();
        let sessions: Vec<Value> = String::from_utf8(read(SESSIONS_JSONL))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let frames = parse_frames(&read(FRAMES_BIN));
        let inbound = parse_inbound(&read(INBOUND_BIN));
        assert_eq!(run["format"], ARTIFACT_FORMAT);
        assert_eq!(run["completed"], false);
        let frame_records: u64 = frames.iter().map(|(_, f)| f.len() as u64).sum();
        assert_eq!(run["counters"]["frames_recorded"], frame_records);
        assert_eq!(run["counters"]["inbound_records"], inbound.len() as u64);
        ParsedAttempt {
            run,
            sessions,
            frames,
            inbound,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::*, *};
    use crate::record::{
        clock::Epoch,
        plan::PlanArgs,
        session::{
            FrameRecord, OPCODE_CLOSE, OPCODE_TEXT, Outcome, STATUS_COMPLETED, STATUS_TIMED_OUT,
        },
    };

    fn plan() -> Plan {
        Plan::new(PlanArgs {
            sessions: 3,
            ramp_us: 0,
            spread_us: 0,
            warmup_us: 100_000,
            measure_us: 200_000,
            margin_us: 100_000,
            drain_us: 100_000,
        })
        .unwrap()
    }

    /// Session 0 ran to completion, session 1 timed out mid-send, session 2
    /// never connected.
    fn sample_sessions(plan: &Plan) -> Vec<SessionRecord> {
        let mut ok = SessionRecord::preallocate(plan, 0);
        ok.connect_start_us = Some(10);
        ok.connect_end_us = Some(900);
        ok.start_sent_us = Some(950);
        ok.first_tick_us = Some(950);
        for i in 0..3_u32 {
            ok.frames.push(FrameRecord {
                attempt_us: 950 + i * 20_000,
                done_us: 990 + i * 20_000,
                status: STATUS_COMPLETED,
            });
        }
        ok.frames_completed = 3;
        assert!(
            ok.inbound
                .push(41_000, OPCODE_TEXT, 0, br#"{"type":"partial"}"#)
        );
        assert!(ok.inbound.push(500_000, OPCODE_CLOSE, 1_000, b"done"));
        ok.close_sent_us = Some(499_000);
        ok.end_us = Some(500_001);
        ok.outcome = Outcome::Ok;

        let mut stuck = SessionRecord::preallocate(plan, 1);
        stuck.connect_start_us = Some(12);
        stuck.connect_end_us = Some(800);
        stuck.start_sent_us = Some(810);
        stuck.first_tick_us = Some(810);
        stuck.frames.push(FrameRecord {
            attempt_us: 810,
            done_us: 300_810,
            status: STATUS_TIMED_OUT,
        });
        stuck.end_us = Some(300_811);
        stuck.outcome = Outcome::SendTimeout;
        stuck.error = Some("send frame 1 timed out".to_owned());

        let mut refused = SessionRecord::preallocate(plan, 2);
        refused.connect_start_us = Some(15);
        refused.end_us = Some(400);
        refused.outcome = Outcome::ConnectError;
        refused.error = Some("connect: \"refused\"\n".to_owned());
        vec![ok, stuck, refused]
    }

    #[test]
    fn frames_bin_round_trips() {
        let plan = plan();
        let sessions = sample_sessions(&plan);
        let mut bytes = Vec::new();
        assert_eq!(write_frames_bin(&mut bytes, &sessions).unwrap(), 4);
        // Header 16, three session headers of 8, four 12-byte records.
        assert_eq!(bytes.len(), 16 + 3 * 8 + 4 * 12);
        let parsed = parse_frames(&bytes);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].0, 0);
        assert_eq!(parsed[0].1.len(), 3);
        assert_eq!(
            parsed[0].1[2],
            ParsedFrame {
                attempt_us: 40_950,
                done_us: 40_990,
                status: 1
            }
        );
        assert_eq!(
            parsed[1].1,
            [ParsedFrame {
                attempt_us: 810,
                done_us: 300_810,
                status: 2
            }]
        );
        assert_eq!(parsed[2], (2, vec![]));
    }

    #[test]
    fn inbound_bin_round_trips() {
        let plan = plan();
        let sessions = sample_sessions(&plan);
        let mut bytes = Vec::new();
        assert_eq!(write_inbound_bin(&mut bytes, &sessions).unwrap(), 2);
        let parsed = parse_inbound(&bytes);
        assert_eq!(
            parsed,
            [
                ParsedInbound {
                    session: 0,
                    recv_us: 41_000,
                    opcode: 1,
                    flags: 0,
                    close_code: 0,
                    payload: br#"{"type":"partial"}"#.to_vec(),
                },
                ParsedInbound {
                    session: 0,
                    recv_us: 500_000,
                    opcode: 8,
                    flags: 0,
                    close_code: 1_000,
                    payload: b"done".to_vec(),
                },
            ]
        );
    }

    #[test]
    fn sessions_jsonl_has_one_line_per_planned_session_with_nulls() {
        let plan = plan();
        let sessions = sample_sessions(&plan);
        let mut bytes = Vec::new();
        assert_eq!(write_sessions_jsonl(&mut bytes, &sessions).unwrap(), 3);
        let text = String::from_utf8(bytes).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0],
            r#"{"session":0,"planned_start_us":0,"connect_start_us":10,"connect_end_us":900,"start_sent_us":950,"first_tick_us":950,"frames_attempted":3,"frames_completed":3,"close_sent_us":499000,"end_us":500001,"outcome":"ok","error":null}"#
        );
        let stuck: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(stuck["outcome"], "send_timeout");
        assert_eq!(stuck["frames_attempted"], 1);
        assert_eq!(stuck["frames_completed"], 0);
        assert!(stuck["close_sent_us"].is_null());
        let refused: serde_json::Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(refused["outcome"], "connect_error");
        assert_eq!(refused["error"], "connect: \"refused\"\n");
        for key in ["connect_end_us", "start_sent_us", "first_tick_us"] {
            assert!(refused[key].is_null(), "{key}");
        }
        assert_eq!(refused["frames_attempted"], 0);
    }

    #[test]
    fn every_outcome_has_its_contract_name() {
        let names: Vec<&str> = [
            Outcome::Ok,
            Outcome::ConnectTimeout,
            Outcome::ConnectError,
            Outcome::SendTimeout,
            Outcome::CloseGraceTimeout,
            Outcome::SessionTimeout,
            Outcome::ClosedByServer,
            Outcome::WsError,
            Outcome::TaskPanic,
            Outcome::InboundOverflow,
            Outcome::Interrupted,
        ]
        .into_iter()
        .map(Outcome::as_str)
        .collect();
        assert_eq!(
            names,
            [
                "ok",
                "connect_timeout",
                "connect_error",
                "send_timeout",
                "close_grace_timeout",
                "session_timeout",
                "closed_by_server",
                "ws_error",
                "task_panic",
                "inbound_overflow",
                "interrupted"
            ]
        );
    }

    fn header(plan: Plan, epoch: &Epoch, completed: bool) -> RunHeader {
        RunHeader {
            attempt_id: "unit-3-20260101T000000Z-abcdef".to_owned(),
            recorder: RecorderInfo {
                git_sha: "deadbeef".to_owned(),
                version: "0.1.0".to_owned(),
                tokio_workers: 2,
            },
            args: serde_json::json!({"sessions": 3}),
            url: "ws://127.0.0.1:1/ws/stt".to_owned(),
            workload_seed: 0xC0FFEE,
            plan,
            epoch: EpochJson {
                monotonic_ns: epoch.monotonic_ns,
                realtime_ns: epoch.realtime_ns,
                read_uncertainty_ns: epoch.bracket_ns,
            },
            clock_pairs: vec![ClockPair {
                t_us: 0,
                monotonic_ns: epoch.monotonic_ns,
                realtime_ns: epoch.realtime_ns,
                read_uncertainty_ns: 40,
            }],
            process: ProcessUsage::default(),
            limits: plan.inbound_limits(),
            completed,
        }
    }

    #[test]
    fn seal_writes_a_verifiable_directory() {
        let plan = plan();
        let sessions = sample_sessions(&plan);
        let dir = temp_dir("seal");
        let epoch = Epoch::capture();
        let (counters, files) = seal(&dir, header(plan, &epoch, true), &sessions).unwrap();
        assert_eq!(
            counters,
            Counters {
                frames_recorded: 4,
                inbound_records: 2,
                inbound_bytes: 22,
                buffer_regrowths: 0,
                truncated_messages: 0,
            }
        );
        assert_eq!(files.len(), 4);

        let attempt = read_attempt(&dir);
        assert_eq!(attempt.sessions.len(), 3);
        assert_eq!(attempt.run["workload_seed"], "0x0000000000c0ffee");
        assert_eq!(attempt.run["attempt_id"], "unit-3-20260101T000000Z-abcdef");
        assert_eq!(attempt.run["recorder"]["tokio_workers"], 2);
        assert_eq!(attempt.run["plan"]["send_end_us"], 400_000);
        assert_eq!(attempt.run["plan"]["frame_interval_us"], 20_000);
        assert_eq!(attempt.run["plan"]["frame_bytes"], 640);
        assert_eq!(attempt.run["clock_pairs"][0]["read_uncertainty_ns"], 40);
        assert_eq!(attempt.run["epoch"]["monotonic_ns"], epoch.monotonic_ns);
        assert_eq!(
            attempt.run["epoch"]["read_uncertainty_ns"],
            epoch.bracket_ns
        );
        assert_eq!(
            attempt.run["limits"],
            serde_json::json!({"inbound_max_messages": 4_096, "inbound_max_payload_bytes": 8_388_608})
        );
        assert_eq!(attempt.run["completed"], true);
        // The top-level keys come out in contract order, additions last.
        let text = std::fs::read_to_string(dir.join(RUN_JSON)).unwrap();
        let position = |key: &str| text.find(&format!("\"{key}\":")).unwrap();
        let order = [
            "format",
            "attempt_id",
            "recorder",
            "args",
            "url",
            "workload_seed",
            "plan",
            "epoch",
            "clock_pairs",
            "process",
            "counters",
            "limits",
            "completed",
        ];
        assert!(order.windows(2).all(|w| position(w[0]) < position(w[1])));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_incomplete_run_is_written_without_a_manifest() {
        let plan = plan();
        let sessions = sample_sessions(&plan);
        let dir = temp_dir("incomplete");
        let epoch = Epoch::capture();
        let (counters, files) = seal(&dir, header(plan, &epoch, false), &sessions).unwrap();
        assert_eq!(counters.frames_recorded, 4);
        assert_eq!(files.len(), 4);
        // Exactly the four files, `completed` false, still parseable.
        let attempt = read_incomplete_attempt(&dir);
        assert_eq!(attempt.sessions.len(), 3);
        assert_eq!(attempt.inbound.len(), 2);
        assert!(!dir.join(LOADGEN_MANIFEST).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hex_u64_is_fixed_width() {
        assert_eq!(hex_u64(0), "0x0000000000000000");
        assert_eq!(hex_u64(u64::MAX), "0xffffffffffffffff");
    }
}

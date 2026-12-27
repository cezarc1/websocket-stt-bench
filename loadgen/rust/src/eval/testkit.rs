//! Test-only writer of synthetic attempt directories, independent of the
//! recorder: it follows `docs/HARNESS_ARTIFACT_CONTRACT.md` §2-§6 directly.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde_json::{Value, json};
use stt_stub::{compute_stub, fingerprint64, keyed_transcript, ledger};

use super::sha256::hex_digest;
use crate::protocol::frame_payload_seeded;

/// A temp directory removed on drop.
pub struct TestDir(pub PathBuf);

impl TestDir {
    pub fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "stt-eval-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn slo_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bench/slo.json")
}

#[derive(Debug, Clone)]
pub struct Inbound {
    pub recv: u32,
    pub opcode: u8,
    pub flags: u8,
    pub close_code: u16,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub first_tick: Option<u64>,
    pub outcome: &'static str,
    pub end_us: Option<u64>,
    /// `(attempt_us, done_us, status)`; index `i` is frame `i + 1`.
    pub frames: Vec<(u32, u32, u8)>,
    pub inbound: Vec<Inbound>,
}

#[derive(Debug, Clone)]
pub struct Ledger {
    pub epoch_ns: u64,
    pub overflow: u64,
    pub records: Vec<ledger::Record>,
}

#[derive(Debug, Clone)]
pub struct Attempt {
    pub id: String,
    pub seed: u64,
    pub secret: u64,
    pub warmup_us: u64,
    pub measure_us: u64,
    pub margin_us: u64,
    pub drain_us: u64,
    pub epoch_ns: u64,
    pub sessions: Vec<Session>,
    pub ledgers: Option<Vec<Ledger>>,
    pub exit_code: i64,
    pub exit_reason: &'static str,
    pub restarts: (u64, u64),
    pub foreign_pods: Vec<&'static str>,
    pub cpu_passes: u32,
    pub model_delay_ms: u64,
    /// Added to `counters.frames_recorded` to fake a recorder miscount.
    pub frames_recorded_skew: u64,
}

const INTERVAL: u64 = 20_000;
/// Run secret of the contract §8 reference attempt (a zero secret is INVALID
/// by §7.7).
pub const TEST_SECRET: u64 = 1;
/// Recorder epoch on the shared monotonic clock.
const EPOCH_NS: u64 = 5_000_000_000_000;
/// The simulator's ledger epoch is 3 s earlier than the recorder's.
const LEDGER_EPOCH_LEAD_US: u64 = 3_000_000;

impl Attempt {
    /// The contract §8 plan with every session's first tick at `first_tick`.
    /// Session 1's third response is an error frame unless `honest`.
    pub fn reference_at(first_tick: u64, honest: bool) -> Self {
        Self::reference_keyed(first_tick, honest, 0, TEST_SECRET)
    }

    /// `sessions` sessions on the §8 timeline with a `measure_us` window:
    /// every tick sent on schedule from 100 000 us, nothing received yet.
    pub fn planned(sessions: usize, measure_us: u64) -> Self {
        let mut attempt = Self::reference(true);
        attempt.measure_us = measure_us;
        let send_end = attempt.send_end();
        let mut template = attempt.sessions[0].clone();
        template.inbound.clear();
        template.end_us = Some(send_end + attempt.drain_us);
        template.frames = (0..)
            .map(|k| 100_000 + k * INTERVAL)
            .take_while(|sched| *sched < send_end)
            .map(|sched| (sched as u32, sched as u32 + 50, 1))
            .collect();
        attempt.sessions = vec![template; sessions];
        attempt
    }

    /// Honest partials for `ranges` of `session`, each received 100 ms after
    /// its newest frame's scheduled time.
    pub fn answer(&mut self, session: usize, ranges: &[(u64, u64)]) {
        for &(oldest, newest) in ranges {
            let recv = self.sched(session, newest) + 100_000;
            self.push_partial(session, oldest, newest, recv);
        }
    }

    /// The protocol's tiling of `1..=frames`: 45 frames, then 50 at a time.
    pub fn honest_ranges(frames: u64) -> Vec<(u64, u64)> {
        let mut ranges = vec![(1, 45.min(frames))];
        let mut oldest = 46;
        while oldest <= frames {
            ranges.push((oldest, (oldest + 49).min(frames)));
            oldest += 50;
        }
        ranges
    }

    /// [`Self::reference_at`] under a workload seed and run secret.
    pub fn reference_keyed(first_tick: u64, honest: bool, seed: u64, secret: u64) -> Self {
        let mut attempt = Self {
            id: "ref-2-20260101T000000Z-abcdef".to_string(),
            seed,
            secret,
            warmup_us: 1_000_000,
            measure_us: 2_000_000,
            margin_us: 1_000_000,
            drain_us: 1_000_000,
            epoch_ns: EPOCH_NS,
            sessions: Vec::new(),
            ledgers: None,
            exit_code: 0,
            exit_reason: "Completed",
            restarts: (0, 0),
            foreign_pods: Vec::new(),
            cpu_passes: 4,
            model_delay_ms: 75,
            frames_recorded_skew: 0,
        };
        let send_end = attempt.send_end();
        for _ in 0..2 {
            let mut frames = Vec::new();
            let mut sched = first_tick;
            while sched < send_end {
                frames.push((sched as u32, sched as u32 + 50, 1));
                sched += INTERVAL;
            }
            attempt.sessions.push(Session {
                first_tick: Some(first_tick),
                outcome: "ok",
                end_us: Some(send_end + attempt.drain_us),
                frames,
                inbound: Vec::new(),
            });
        }
        for session in 0..2 {
            for (index, (oldest, newest)) in [(1, 45), (46, 95), (96, 145), (146, 195)]
                .into_iter()
                .enumerate()
            {
                let recv = attempt.sched(session, newest) + 100_000;
                if session == 1 && index == 2 && !honest {
                    attempt.push_text(session, recv, &error_json(oldest, newest));
                } else {
                    attempt.push_partial(session, oldest, newest, recv);
                }
            }
        }
        attempt
    }

    pub fn reference(honest: bool) -> Self {
        Self::reference_at(100_000, honest)
    }

    pub const fn measure_start(&self) -> u64 {
        self.warmup_us
    }

    pub const fn send_end(&self) -> u64 {
        self.warmup_us + self.measure_us + self.margin_us
    }

    pub fn sched(&self, session: usize, seq: u64) -> u64 {
        self.sessions[session].first_tick.unwrap() + (seq - 1) * INTERVAL
    }

    /// An honest partial for `oldest..=newest` of `session`.
    pub fn partial_json(&self, session: usize, oldest: u64, newest: u64) -> Value {
        self.partial_from((oldest, newest), session, (oldest, newest))
    }

    /// A partial claiming `claim` whose values were computed from the audio
    /// of `audio` on `audio_session`.
    pub fn partial_from(
        &self,
        claim: (u64, u64),
        audio_session: usize,
        audio: (u64, u64),
    ) -> Value {
        let body = body(self.seed, audio_session, audio.0, audio.1);
        let stub = compute_stub(&body, self.cpu_passes);
        json!({
            "type": "partial",
            "oldest_frame_seq": claim.0,
            "newest_frame_seq": claim.1,
            "frames": claim.1 - claim.0 + 1,
            "rms": stub.rms,
            "zero_crossings": stub.zero_crossings,
            "checksum": stub.checksum,
            "samples": stub.samples,
            "transcript": keyed_transcript(stub.checksum, self.secret),
            "audio_bytes": stub.audio_bytes,
            "cpu_passes": self.cpu_passes,
            "model_delay_ms": self.model_delay_ms,
            "flush_lateness_ms": 0.25,
            "inflight_model_jobs": 1,
        })
    }

    pub fn push_text(&mut self, session: usize, recv: u64, value: &Value) {
        self.push_raw(session, recv, 1, value.to_string().into_bytes());
    }

    pub fn push_raw(&mut self, session: usize, recv: u64, opcode: u8, payload: Vec<u8>) {
        self.sessions[session].inbound.push(Inbound {
            recv: recv as u32,
            opcode,
            flags: 0,
            close_code: 0,
            payload,
        });
    }

    pub fn push_partial(&mut self, session: usize, oldest: u64, newest: u64, recv: u64) {
        let value = self.partial_json(session, oldest, newest);
        self.push_text(session, recv, &value);
    }

    /// Replace response `index` (0-based among the session's messages).
    pub fn replace_text(&mut self, session: usize, index: usize, value: &Value) {
        self.sessions[session].inbound[index].payload = value.to_string().into_bytes();
    }

    /// A ledger record for the honest audio of a range: arrives 90 ms before
    /// `recv`, done 80 ms later.
    pub fn ledger_record(
        &self,
        session: usize,
        oldest: u64,
        newest: u64,
        recv: u64,
    ) -> ledger::Record {
        let body = body(self.seed, session, oldest, newest);
        ledger::Record {
            arrive_us: recv - 90_000 + LEDGER_EPOCH_LEAD_US,
            d_admit_us: 100,
            d_compute_start_us: 150,
            d_compute_end_us: 400,
            d_done_us: 80_000,
            requested_delay_us: 75_000,
            fingerprint: fingerprint64(&body),
            checksum: compute_stub(&body, self.cpu_passes).checksum,
            audio_bytes: body.len() as u32,
            cpu_passes: self.cpu_passes as u16,
            status: ledger::STATUS_OK,
        }
    }

    /// One ledger holding an honest record for every text response that
    /// carries a frame range (partials and error frames alike).
    pub fn with_honest_ledger(mut self) -> Self {
        let mut records = Vec::new();
        for (session, row) in self.sessions.iter().enumerate() {
            for message in row.inbound.iter().filter(|m| m.opcode == 1) {
                let Ok(value) = serde_json::from_slice::<Value>(&message.payload) else {
                    continue;
                };
                let (Some(oldest), Some(newest)) = (
                    value["oldest_frame_seq"].as_u64(),
                    value["newest_frame_seq"].as_u64(),
                ) else {
                    continue;
                };
                records.push(self.ledger_record(session, oldest, newest, u64::from(message.recv)));
            }
        }
        records.sort_by_key(|r| r.arrive_us);
        self.ledgers = Some(vec![Ledger {
            epoch_ns: self.epoch_ns - LEDGER_EPOCH_LEAD_US * 1_000,
            overflow: 0,
            records,
        }]);
        self
    }

    pub fn write(&self, dir: &Path) {
        let measure_start = self.measure_start();
        let measure_end = measure_start + self.measure_us;
        let frames_total: usize = self.sessions.iter().map(|s| s.frames.len()).sum();
        let inbound_total: usize = self.sessions.iter().map(|s| s.inbound.len()).sum();
        let seed = format!("{:#x}", self.seed);

        let run = json!({
            "format": "stt-artifact/1",
            "attempt_id": self.id,
            "recorder": {"git_sha": "0000000", "version": "test", "tokio_workers": 1},
            "args": {},
            "url": "ws://gateway/ws/stt",
            "workload_seed": seed,
            "plan": {
                "sessions": self.sessions.len(), "ramp_us": 0, "spread_us": 0,
                "warmup_us": self.warmup_us, "measure_us": self.measure_us,
                "margin_us": self.margin_us, "drain_us": self.drain_us,
                "measure_start_us": measure_start, "measure_end_us": measure_end,
                "send_end_us": self.send_end(), "frame_interval_us": INTERVAL,
                "frame_bytes": 640,
            },
            "epoch": {"monotonic_ns": self.epoch_ns, "realtime_ns": 1_800_000_000_000_000_000_u64},
            "clock_pairs": [],
            "process": {"cpu_user_us": 1, "cpu_system_us": 1, "peak_rss_bytes": 1},
            "counters": {
                "frames_recorded": frames_total as u64 + self.frames_recorded_skew,
                "inbound_records": inbound_total,
                "inbound_bytes": 0, "buffer_regrowths": 0, "truncated_messages": 0,
            },
        });
        fs::write(dir.join("run.json"), run.to_string()).unwrap();

        let mut lines = String::new();
        for (id, s) in self.sessions.iter().enumerate() {
            let completed = s.frames.iter().filter(|f| f.2 == 1).count();
            let line = json!({
                "session": id, "planned_start_us": 0,
                "connect_start_us": s.first_tick.map(|_| 0), "connect_end_us": s.first_tick,
                "start_sent_us": s.first_tick, "first_tick_us": s.first_tick,
                "frames_attempted": s.frames.len(), "frames_completed": completed,
                "close_sent_us": s.end_us, "end_us": s.end_us,
                "outcome": s.outcome,
                "error": if s.outcome == "ok" { Value::Null } else { json!("boom") },
            });
            lines.push_str(&line.to_string());
            lines.push('\n');
        }
        fs::write(dir.join("sessions.jsonl"), lines).unwrap();

        let mut frames = b"STTFRM01".to_vec();
        frames.extend((self.sessions.len() as u32).to_le_bytes());
        frames.extend(0_u32.to_le_bytes());
        for (id, s) in self.sessions.iter().enumerate() {
            frames.extend((id as u32).to_le_bytes());
            frames.extend((s.frames.len() as u32).to_le_bytes());
            for (attempt, done, status) in &s.frames {
                frames.extend(attempt.to_le_bytes());
                frames.extend(done.to_le_bytes());
                frames.extend([*status, 0, 0, 0]);
            }
        }
        fs::write(dir.join("frames.bin"), frames).unwrap();

        let mut inbound = b"STTINB01".to_vec();
        inbound.extend((inbound_total as u64).to_le_bytes());
        for (id, s) in self.sessions.iter().enumerate() {
            for m in &s.inbound {
                inbound.extend((id as u32).to_le_bytes());
                inbound.extend(m.recv.to_le_bytes());
                inbound.extend([m.opcode, m.flags]);
                inbound.extend(m.close_code.to_le_bytes());
                inbound.extend((m.payload.len() as u32).to_le_bytes());
                inbound.extend(&m.payload);
            }
        }
        fs::write(dir.join("inbound.bin"), inbound).unwrap();

        let mut records: BTreeMap<String, u64> = BTreeMap::from([
            ("sessions.jsonl".to_string(), self.sessions.len() as u64),
            ("frames.bin".to_string(), frames_total as u64),
            ("inbound.bin".to_string(), inbound_total as u64),
        ]);
        write_manifest(
            dir,
            "LOADGEN_MANIFEST.json",
            &["run.json", "sessions.jsonl", "frames.bin", "inbound.bin"].map(str::to_string),
            &records,
        );

        let mut ledger_names = Vec::new();
        for (replica, file) in self.ledgers.iter().flatten().enumerate() {
            let name = format!("ledger-{replica}.bin");
            let header = ledger::Header {
                record_count: file.records.len() as u64,
                overflow_count: file.overflow,
                epoch_monotonic_ns: file.epoch_ns,
                epoch_realtime_ns: 1_800_000_000_000_000_000,
            };
            let mut bytes = header.encode().to_vec();
            for record in &file.records {
                bytes.extend(record.encode());
            }
            fs::write(dir.join(&name), bytes).unwrap();
            records.insert(name.clone(), file.records.len() as u64);
            ledger_names.push(name);
        }

        let runner = json!({
            "format": "stt-runner/1",
            "attempt_id": self.id,
            "label": "ref",
            "run_secret": format!("{:#x}", self.secret),
            "workload_seed": seed,
            "expected": {"cpu_passes": self.cpu_passes, "model_delay_ms": self.model_delay_ms},
            "loadgen": {"exit_code": self.exit_code, "reason": self.exit_reason,
                        "image_digest": "sha256:aa"},
            "gateway": {"image_digest": "sha256:bb", "restarts_before": self.restarts.0,
                        "restarts_after": self.restarts.1, "cpu_limit": "1", "affinity": "0,2"},
            "inference": {"image_digest": "sha256:cc", "replicas": ledger_names.len(),
                          "affinity": "12-15", "ledgers": ledger_names},
            "node": {"name": "bench", "foreign_pods": self.foreign_pods},
            "shape": "1vcpu",
        });
        fs::write(dir.join("runner.json"), runner.to_string()).unwrap();
        fs::write(dir.join("loadgen.log"), "recorder finished\n").unwrap();

        let mut all: Vec<String> = [
            "run.json",
            "sessions.jsonl",
            "frames.bin",
            "inbound.bin",
            "LOADGEN_MANIFEST.json",
            "runner.json",
            "loadgen.log",
        ]
        .map(str::to_string)
        .to_vec();
        all.extend(ledger_names);
        write_manifest(dir, "RUN_MANIFEST.json", &all, &records);
    }
}

fn body(seed: u64, session: usize, oldest: u64, newest: u64) -> Vec<u8> {
    (oldest..=newest)
        .flat_map(|seq| frame_payload_seeded(seed, session, seq))
        .collect()
}

pub fn error_json(oldest: u64, newest: u64) -> Value {
    json!({
        "type": "error", "stage": "inference_request", "kind": "timeout",
        "message": "timed out", "oldest_frame_seq": oldest, "newest_frame_seq": newest,
        "frames": newest - oldest + 1, "audio_bytes": (newest - oldest + 1) * 640,
        "oldest_age_ms": 0.0, "newest_age_ms": 0.0, "flush_lateness_ms": 0.0,
        "inference_elapsed_ms": 2000.0, "inflight_gateway_batches": 1,
        "gateway_buffer_frames": 0, "inference_status": null, "retryable": true,
    })
}

fn write_manifest(dir: &Path, name: &str, files: &[String], records: &BTreeMap<String, u64>) {
    let mut entries = serde_json::Map::new();
    for file in files {
        let bytes = fs::read(dir.join(file)).unwrap();
        entries.insert(
            file.clone(),
            json!({"bytes": bytes.len(), "sha256": hex_digest(&bytes), "records": records.get(file)}),
        );
    }
    let manifest = json!({"format": "stt-manifest/1", "files": entries});
    fs::write(dir.join(name), manifest.to_string()).unwrap();
}

/// Re-seal both manifests after a test edited files on disk, keeping each
/// entry's `records` claim. Models corruption that happened before sealing.
pub fn reseal(dir: &Path) {
    for name in ["LOADGEN_MANIFEST.json", "RUN_MANIFEST.json"] {
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(dir.join(name)).unwrap()).unwrap();
        for (file, entry) in manifest["files"].as_object_mut().unwrap() {
            let bytes = fs::read(dir.join(file)).unwrap();
            entry["bytes"] = json!(bytes.len());
            entry["sha256"] = json!(hex_digest(&bytes));
        }
        fs::write(dir.join(name), manifest.to_string()).unwrap();
    }
}

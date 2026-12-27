//! The offline judge: a pure function of an attempt directory and an SLO
//! file to a verdict (`docs/HARNESS_ARTIFACT_CONTRACT.md` §7).

use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use serde::de::DeserializeOwned;
use stt_stub::ledger;

use super::{
    artifact::{
        BinIndex, Led, MANIFEST_FORMAT, Manifest, RUN_FORMAT, RUNNER_FORMAT, RunJson, RunnerJson,
        Slo, index_frames, index_inbound, is_plain_name, parse_hex_u64, read_ledger, read_sessions,
        read_span,
    },
    expect::Keys,
    hist::ExactHist,
    json::{J, format_ms},
    session::{
        Acc, Ctx, Outcome, Reasons, Row, Scratch, Timeline, WIDE_BITS, analyze_session,
        decode_frames,
    },
    sha256,
};
use crate::{protocol::FRAME_BYTES, verify::ExpectedConfig};

/// Version of the judging rules. Part of the default verdict file name.
pub const EVALUATOR_VERSION: &str = "stt-eval-1.5.0";

const RUN_MANIFEST: &str = "RUN_MANIFEST.json";
const LOADGEN_MANIFEST: &str = "LOADGEN_MANIFEST.json";
const RECORDER_FILES: [&str; 4] = ["run.json", "sessions.jsonl", "frames.bin", "inbound.bin"];
const FRAME_INTERVAL_US: u64 = 20_000;
const SECOND_US: u64 = 1_000_000;
/// Every time in an attempt fits the `u32` microsecond fields of the binary files.
const MAX_TIME_US: u64 = u32::MAX as u64;
const MAX_WORKERS: usize = 32;

const P50: (u64, u64) = (1, 2);
const P95: (u64, u64) = (95, 100);
const P99: (u64, u64) = (99, 100);
const P999: (u64, u64) = (999, 1_000);

/// The SLO file cannot be used: unreadable, not JSON, a missing or mistyped
/// threshold, or a key the judge does not know (§7.7). The CLI exits 2.
#[derive(Debug)]
pub struct SloError(String);

impl std::fmt::Display for SloError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SloError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    Invalid,
}

impl Verdict {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Invalid => "INVALID",
        }
    }
}

/// A computed verdict: the file contents plus what the CLI prints.
#[derive(Debug, Clone)]
pub struct Evaluation {
    pub attempt_id: String,
    pub verdict: Verdict,
    pub publication_eligible: bool,
    /// Sorted by class then code, as in the verdict file.
    pub reason_codes: Vec<&'static str>,
    pub slo_sha256: String,
    /// The verdict file, byte for byte.
    pub json: String,
}

impl Evaluation {
    /// `<attempt_id> PASS|FAIL|INVALID <reason codes>`.
    #[must_use]
    pub fn summary_line(&self) -> String {
        format!(
            "{} {} {}",
            self.attempt_id,
            self.verdict.as_str(),
            self.reason_codes.join(",")
        )
        .trim_end()
        .to_string()
    }

    /// `<evaluator version>-<first 12 hex of the SLO sha256>.json`.
    #[must_use]
    pub fn default_file_name(&self) -> String {
        format!("{EVALUATOR_VERSION}-{}.json", &self.slo_sha256[..12])
    }
}

/// Lazily hashed files of the attempt directory.
struct Hashes<'a> {
    dir: &'a Path,
    cache: BTreeMap<String, Option<(u64, String)>>,
}

impl Hashes<'_> {
    fn get(&mut self, name: &str) -> Option<&(u64, String)> {
        if !self.cache.contains_key(name) {
            let hashed = sha256::hash_file(&self.dir.join(name)).ok();
            self.cache.insert(name.to_string(), hashed);
        }
        self.cache.get(name).and_then(Option::as_ref)
    }
}

/// `records` values a manifest declares, keyed by `(manifest, file)`.
type RecordClaims = Vec<(&'static str, String, u64)>;

/// Verify one manifest. Returns the manifest file's own SHA-256 when it exists.
fn check_manifest(
    manifest_name: &'static str,
    required: &[&str],
    hashes: &mut Hashes<'_>,
    reasons: &mut Reasons,
    claims: &mut RecordClaims,
) -> Option<String> {
    let Ok(bytes) = fs::read(hashes.dir.join(manifest_name)) else {
        reasons.global(
            "manifest_missing",
            1,
            format!("{manifest_name} is missing or unreadable"),
        );
        return None;
    };
    let digest = sha256::hex_digest(&bytes);
    let manifest: Manifest = match serde_json::from_slice(&bytes) {
        Ok(manifest) => manifest,
        Err(err) => {
            reasons.global(
                "manifest_mismatch",
                1,
                format!("{manifest_name}: not a manifest: {err}"),
            );
            return Some(digest);
        }
    };
    if manifest.format != MANIFEST_FORMAT {
        reasons.global(
            "format_unknown",
            1,
            format!("{manifest_name}: format {:?}", manifest.format),
        );
        return Some(digest);
    }
    for (name, entry) in &manifest.files {
        let problem = if is_plain_name(name) {
            match hashes.get(name) {
                None => Some("listed but missing or unreadable".to_string()),
                Some((size, _)) if *size != entry.bytes => {
                    Some(format!("is {size} bytes, manifest says {}", entry.bytes))
                }
                Some((_, sha)) if !sha.eq_ignore_ascii_case(&entry.sha256) => {
                    Some("sha256 differs from the manifest".to_string())
                }
                Some(_) => None,
            }
        } else {
            Some("is not a plain file name".to_string())
        };
        if let Some(problem) = problem {
            reasons.global(
                "manifest_mismatch",
                1,
                format!("{manifest_name}: {name} {problem}"),
            );
        }
        if let Some(records) = entry.records {
            claims.push((manifest_name, name.clone(), records));
        }
    }
    for name in required {
        if !manifest.files.contains_key(*name) {
            reasons.global(
                "manifest_mismatch",
                1,
                format!("{manifest_name}: {name} is not listed"),
            );
        }
    }
    Some(digest)
}

/// Read a JSON document whose `format` field must equal `format`. A missing
/// file is left to the manifest check to report.
fn load_json<T: DeserializeOwned>(
    dir: &Path,
    name: &str,
    format: &str,
    reasons: &mut Reasons,
) -> Option<T> {
    let bytes = fs::read(dir.join(name)).ok()?;
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(err) => {
            reasons.global("format_unknown", 1, format!("{name}: {err}"));
            return None;
        }
    };
    if value.get("format").and_then(serde_json::Value::as_str) != Some(format) {
        reasons.global(
            "format_unknown",
            1,
            format!("{name}: format is not {format:?}"),
        );
        return None;
    }
    match serde_json::from_value(value) {
        Ok(parsed) => Some(parsed),
        Err(err) => {
            reasons.global("format_unknown", 1, format!("{name}: {err}"));
            None
        }
    }
}

/// The keys of `runner.json` (§6): every one is required. `local` is the one
/// extra top-level key, an opaque object the local runner adds.
const RUNNER_KEYS: [&str; 11] = [
    "format",
    "attempt_id",
    "label",
    "run_secret",
    "workload_seed",
    "expected",
    "loadgen",
    "gateway",
    "inference",
    "node",
    "shape",
];
const RUNNER_SECTIONS: [(&str, &[&str]); 5] = [
    ("expected", &["cpu_passes", "model_delay_ms"]),
    ("loadgen", &["exit_code", "reason", "image_digest"]),
    (
        "gateway",
        &[
            "image_digest",
            "restarts_before",
            "restarts_after",
            "cpu_limit",
            "affinity",
        ],
    ),
    (
        "inference",
        &["image_digest", "replicas", "affinity", "ledgers"],
    ),
    ("node", &["name", "foreign_pods"]),
];

/// §7.7: a `runner.json` of the right format that lacks a key of §6 or
/// carries an unknown one is `counters_mismatch`, once, naming the keys. A
/// misspelt `ledgers` must not silently drop the witness.
fn check_runner_keys(dir: &Path, reasons: &mut Reasons) {
    let Some(runner) = fs::read(dir.join("runner.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    else {
        return;
    };
    let Some(top) = runner.as_object() else {
        return;
    };
    if top.get("format").and_then(serde_json::Value::as_str) != Some(RUNNER_FORMAT) {
        return;
    }
    let mut wrong = Vec::new();
    let mut compare =
        |prefix: &str, object: &serde_json::Map<String, serde_json::Value>, known: &[&str]| {
            for key in known {
                if !object.contains_key(*key) {
                    wrong.push(format!("missing {prefix}{key}"));
                }
            }
            for key in object.keys() {
                let allowed_extra = prefix.is_empty() && key == "local";
                if !known.contains(&key.as_str()) && !allowed_extra {
                    wrong.push(format!("unknown {prefix}{key}"));
                }
            }
        };
    compare("", top, &RUNNER_KEYS);
    for (section, known) in RUNNER_SECTIONS {
        if let Some(object) = top.get(section).and_then(serde_json::Value::as_object) {
            compare(&format!("{section}."), object, known);
        }
    }
    if !wrong.is_empty() {
        wrong.sort();
        reasons.global(
            "counters_mismatch",
            1,
            format!(
                "runner.json keys differ from stt-runner/1: {}",
                wrong.join(", ")
            ),
        );
    }
}

/// Validate the plan and rebuild the timeline it implies (§4).
fn timeline_of(run: &RunJson, reasons: &mut Reasons) -> Option<Timeline> {
    let plan = &run.plan;
    let times = [
        plan.ramp_us,
        plan.spread_us,
        plan.warmup_us,
        plan.measure_us,
        plan.margin_us,
        plan.drain_us,
        plan.measure_start_us,
        plan.measure_end_us,
        plan.send_end_us,
    ];
    if times.iter().any(|&t| t > MAX_TIME_US)
        || plan.frame_interval_us != FRAME_INTERVAL_US
        || plan.frame_bytes != FRAME_BYTES as u64
    {
        reasons.global(
            "format_unknown",
            1,
            "run.json: plan times beyond the u32 microsecond range, or frame interval/size \
             other than 20000 us / 640 bytes"
                .to_string(),
        );
        return None;
    }
    let measure_start = plan.ramp_us + plan.spread_us + plan.warmup_us;
    let measure_end = measure_start + plan.measure_us;
    let send_end = measure_end + plan.margin_us;
    if (measure_start, measure_end, send_end)
        != (plan.measure_start_us, plan.measure_end_us, plan.send_end_us)
    {
        reasons.global(
            "counters_mismatch",
            1,
            format!(
                "run.json: plan timeline {}/{}/{} does not follow from its durations \
                 ({measure_start}/{measure_end}/{send_end})",
                plan.measure_start_us, plan.measure_end_us, plan.send_end_us
            ),
        );
        return None;
    }
    // §7.7: opportunities are whole seconds of the window, so a plan with a
    // trailing fraction would measure frames nothing is offered against.
    if !plan.measure_us.is_multiple_of(SECOND_US) || !plan.warmup_us.is_multiple_of(SECOND_US) {
        reasons.global(
            "counters_mismatch",
            1,
            format!(
                "run.json: plan warmup_us {} and measure_us {} must be whole seconds",
                plan.warmup_us, plan.measure_us
            ),
        );
        return None;
    }
    Some(Timeline {
        measure_start: measure_start as i64,
        measure_end: measure_end as i64,
        send_end: send_end as i64,
        attempt_limit: (send_end + plan.drain_us) as i64,
        interval: FRAME_INTERVAL_US as i64,
        whole_secs: (plan.measure_us / SECOND_US) as usize,
    })
}

/// Load and validate `sessions.jsonl` against the plan.
fn load_rows(dir: &Path, planned: u64, reasons: &mut Reasons) -> Option<Vec<Row>> {
    let path = dir.join("sessions.jsonl");
    if !path.exists() {
        return None;
    }
    let lines = match read_sessions(&path) {
        Ok(lines) => lines,
        Err(defect) => {
            reasons.global(defect.code, 1, defect.detail);
            return None;
        }
    };
    if lines.len() as u64 != planned {
        reasons.global(
            "counters_mismatch",
            1,
            format!(
                "sessions.jsonl has {} lines, the plan has {planned} sessions",
                lines.len()
            ),
        );
        return None;
    }
    let mut rows = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        let outcome = Outcome::parse(&line.outcome);
        let first_tick_ok = line.first_tick_us.is_none_or(|t| t <= MAX_TIME_US);
        let (Some(outcome), true, true) = (outcome, first_tick_ok, line.session == index as u64)
        else {
            reasons.global(
                "format_unknown",
                1,
                format!(
                    "sessions.jsonl line {}: session id out of order, unknown outcome {:?} or \
                     first tick out of range",
                    index + 1,
                    line.outcome
                ),
            );
            return None;
        };
        rows.push(Row {
            outcome,
            first_tick: line.first_tick_us.map(|t| t as i64),
            end_us: line.end_us,
            frames_attempted: line.frames_attempted,
            frames_completed: line.frames_completed,
            connect_us: line
                .connect_start_us
                .zip(line.connect_end_us)
                .and_then(|(start, end)| i64::try_from(i128::from(end) - i128::from(start)).ok()),
        });
    }
    Some(rows)
}

/// §7.2 evidence: no recorder task may have panicked.
fn check_panics(rows: &[Row], reasons: &mut Reasons) {
    let mut panicked = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.outcome == Outcome::TaskPanic)
        .map(|(session, _)| session);
    if let Some(session) = panicked.next() {
        reasons.global(
            "task_panic",
            1 + panicked.count() as u64,
            format!("session {session}: recorder task panicked"),
        );
    }
}

/// Witness ledgers merged across replicas.
struct Witness {
    /// Sorted, so a `(fingerprint, audio_bytes)` key is one contiguous run.
    records: Vec<Led>,
    abandoned: u64,
    overflow: u64,
}

/// `None` when the runner lists no ledger (a note) or one cannot be used
/// (already an INVALID reason).
fn load_witness(dir: &Path, names: &[String], reasons: &mut Reasons) -> Option<Witness> {
    if names.is_empty() {
        reasons.global(
            "witness_missing",
            1,
            "runner.json lists no inference ledger; inference calls were not witnessed".to_string(),
        );
        return None;
    }
    let mut records = Vec::new();
    let mut overflow = 0_u64;
    let mut usable = true;
    // §7.7: one ledger listed twice would double every request it holds.
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort_unstable();
    if let Some(pair) = sorted.windows(2).find(|pair| pair[0] == pair[1]) {
        reasons.global(
            "counters_mismatch",
            1,
            format!("runner.json lists ledger {:?} more than once", pair[0]),
        );
        return None;
    }
    for name in names {
        if !is_plain_name(name) {
            reasons.global(
                "format_unknown",
                1,
                format!("runner.json: ledger name {name:?} is not a plain file name"),
            );
            usable = false;
            continue;
        }
        let path = dir.join(name);
        if !path.exists() {
            // Reported by the manifest check.
            usable = false;
            continue;
        }
        match read_ledger(&path, name) {
            Ok(file) => {
                overflow = overflow.saturating_add(file.overflow);
                records.extend(file.records);
            }
            Err(defect) => {
                reasons.global(defect.code, 1, defect.detail);
                usable = false;
            }
        }
    }
    if overflow > 0 {
        reasons.global(
            "ledger_overflow",
            overflow,
            format!("{overflow} inference requests were not recorded (ledger full)"),
        );
    }
    if !usable || records.len() > u32::MAX as usize {
        return None;
    }
    records.sort_unstable();
    let abandoned = records
        .iter()
        .filter(|r| r.status == ledger::STATUS_ABANDONED)
        .count() as u64;
    Some(Witness {
        records,
        abandoned,
        overflow,
    })
}

struct Analysis {
    acc: Acc,
    overlapping_pairs: u64,
    /// Ledger `ok` records whose fingerprint matches no response range.
    unmatched_requests: Option<u64>,
    inflight_max: Option<Vec<u64>>,
}

struct Prepared<'a> {
    dir: &'a Path,
    ctx: Ctx<'a>,
    rows: &'a [Row],
    frames: &'a BinIndex,
    inbound: &'a BinIndex,
}

fn worker(prepared: &Prepared<'_>, next: &AtomicUsize) -> Acc {
    let mut acc = Acc::new(prepared.ctx.timeline.whole_secs);
    let opened = File::open(prepared.dir.join("frames.bin"))
        .and_then(|frames| Ok((frames, File::open(prepared.dir.join("inbound.bin"))?)));
    let (mut frames_file, mut inbound_file) = match opened {
        Ok(files) => files,
        Err(err) => {
            acc.reasons.add("format_unknown", 1, (0, u64::MAX, 0), || {
                format!("cannot reopen frames.bin / inbound.bin: {err}")
            });
            return acc;
        }
    };
    let mut scratch = Scratch::default();
    let mut frame_bytes = Vec::new();
    let mut inbound_bytes = Vec::new();
    let mut frames = Vec::new();
    loop {
        let session = next.fetch_add(1, Ordering::Relaxed);
        let Some(row) = prepared.rows.get(session) else {
            break;
        };
        let read = read_span(
            &mut frames_file,
            prepared.frames.spans[session],
            &mut frame_bytes,
        )
        .and_then(|()| {
            read_span(
                &mut inbound_file,
                prepared.inbound.spans[session],
                &mut inbound_bytes,
            )
        });
        if let Err(err) = read {
            acc.reasons
                .add("format_unknown", 1, (1, session as u64, 0), || {
                    format!("session {session}: cannot read its records: {err}")
                });
            continue;
        }
        decode_frames(&frame_bytes, &mut frames);
        analyze_session(
            &prepared.ctx,
            session as u32,
            row,
            &frames,
            &inbound_bytes,
            &mut acc,
            &mut scratch,
        );
    }
    acc
}

/// Pairs of `[start, end)` intervals whose common part is longer than
/// `tolerance` (§7.5). Empty intervals never overlap anything.
fn overlapping_pairs(intervals: &mut Vec<(u64, u64)>, tolerance: u64) -> u64 {
    // The common part of a pair is inside both, so an interval no longer
    // than the tolerance is in no such pair.
    intervals.retain(|(start, end)| end.saturating_sub(*start) > tolerance);
    intervals.sort_unstable();
    let mut ends: Vec<u64> = intervals.iter().map(|(_, end)| *end).collect();
    ends.sort_unstable();
    intervals
        .iter()
        .enumerate()
        .map(|(index, (start, _))| {
            // An earlier interval reaches more than `tolerance` into this one
            // unless it ended by `start + tolerance`; every interval that
            // ended by then began before this one.
            let reach = start.saturating_add(tolerance);
            let finished = ends.partition_point(|end| *end <= reach);
            (index - finished.min(index)) as u64
        })
        .sum()
}

/// One-in-flight check: ledger records attributed to the same session must
/// not overlap in `[arrive, done)` by more than `tolerance_ns`.
fn witness_overlaps(
    witness: &Witness,
    assignments: &mut Vec<(u32, u32)>,
    tolerance_ns: u64,
    reasons: &mut Reasons,
) -> u64 {
    assignments.sort_unstable_by_key(|(record, session)| (*session, *record));
    assignments.dedup();
    let mut total = 0_u64;
    let mut first = None;
    let mut intervals = Vec::new();
    for group in assignments.chunk_by(|a, b| a.1 == b.1) {
        intervals.clear();
        intervals.extend(group.iter().filter_map(|(record, _)| {
            let led = witness.records.get(*record as usize)?;
            Some((led.arrive_ns, led.done_ns))
        }));
        let pairs = overlapping_pairs(&mut intervals, tolerance_ns);
        if pairs > 0 {
            first.get_or_insert((group[0].1, pairs));
            total += pairs;
        }
    }
    if let Some((session, pairs)) = first {
        reasons.global(
            "witness_overlap",
            total,
            format!("session {session}: {pairs} pairs of inference requests overlap in time"),
        );
    }
    total
}

/// Ledger `ok` records that no response's range accounts for. Reported, not
/// judged (§7.5).
fn unmatched_requests(witness: &Witness, assignments: &[(u32, u32)]) -> u64 {
    let mut claimed = vec![false; witness.records.len()];
    for (record, _) in assignments {
        if let Some(slot) = claimed.get_mut(*record as usize) {
            *slot = true;
        }
    }
    witness
        .records
        .iter()
        .zip(&claimed)
        .filter(|(record, claimed)| record.status == ledger::STATUS_OK && !**claimed)
        .count() as u64
}

/// Highest number of simultaneously in-flight inference requests in each
/// second of the measured window.
fn inflight_per_second(witness: &Witness, timeline: &Timeline, epoch_ns: u64) -> Vec<u64> {
    let mut events: Vec<(u64, i64)> = Vec::with_capacity(witness.records.len() * 2);
    for led in witness.records.iter().filter(|r| r.done_ns > r.arrive_ns) {
        events.push((led.arrive_ns, 1));
        events.push((led.done_ns, -1));
    }
    // At one instant, departures sort before arrivals: `[arrive, done)`.
    events.sort_unstable();
    let base = epoch_ns.saturating_add(timeline.measure_start as u64 * 1_000);
    let mut current = 0_i64;
    let mut next = 0_usize;
    let mut out = Vec::with_capacity(timeline.whole_secs);
    for second in 0..timeline.whole_secs as u64 {
        let start = base.saturating_add(second * 1_000_000_000);
        let end = start.saturating_add(1_000_000_000);
        while let Some((_, delta)) = events.get(next).filter(|(at, _)| *at < start) {
            current += delta;
            next += 1;
        }
        let mut peak = current;
        while let Some((_, delta)) = events.get(next).filter(|(at, _)| *at < end) {
            current += delta;
            peak = peak.max(current);
            next += 1;
        }
        out.push(peak.max(0) as u64);
    }
    out
}

fn analyze(
    prepared: &Prepared<'_>,
    witness: Option<&Witness>,
    overlap_tolerance_ns: u64,
    reasons: &mut Reasons,
) -> Analysis {
    let sessions = prepared.rows.len();
    let workers = thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(MAX_WORKERS)
        .min(sessions.max(1));
    let next = AtomicUsize::new(0);
    let mut acc = Acc::new(prepared.ctx.timeline.whole_secs);
    thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| scope.spawn(|| worker(prepared, &next)))
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(part) => acc.merge(part),
                Err(_) => reasons.global(
                    "format_unknown",
                    1,
                    "an analysis worker stopped unexpectedly".to_string(),
                ),
            }
        }
    });
    let mut assignments = std::mem::take(&mut acc.assignments);
    let overlapping_pairs = witness.map_or(0, |w| {
        witness_overlaps(w, &mut assignments, overlap_tolerance_ns, reasons)
    });
    let unmatched_requests = witness.map(|w| unmatched_requests(w, &assignments));
    let inflight_max =
        witness.map(|w| inflight_per_second(w, &prepared.ctx.timeline, prepared.ctx.epoch_ns));
    Analysis {
        acc,
        overlapping_pairs,
        unmatched_requests,
        inflight_max,
    }
}

fn quantile_block(hist: Option<&ExactHist>, spec: &[(&'static str, (u64, u64))], max: bool) -> J {
    let mut fields: BTreeMap<&'static str, J> = spec
        .iter()
        .map(|(name, (num, den))| (*name, J::ms(hist.and_then(|h| h.quantile(*num, *den)))))
        .collect();
    if max {
        fields.insert("max", J::ms(hist.and_then(ExactHist::max)));
    }
    J::O(fields)
}

const LATENCY_SPEC: [(&str, (u64, u64)); 4] =
    [("p50", P50), ("p95", P95), ("p99", P99), ("p999", P999)];
const HARNESS_SPEC: [(&str, (u64, u64)); 3] = [("p50", P50), ("p99", P99), ("p999", P999)];
const WITNESS_SPEC: [(&str, (u64, u64)); 2] = [("p50", P50), ("p99", P99)];
const EXPERIENCE_SPEC: [(&str, (u64, u64)); 2] = [("p50", P50), ("p99", P99)];
const P10: (u64, u64) = (10, 100);

fn ms_threshold(ms: f64) -> i64 {
    (ms * 1_000.0).round() as i64
}

/// One latency gate. A gate with no data does not pass.
fn latency_gate(
    name: &'static str,
    code: &'static str,
    value: Option<i64>,
    threshold_ms: f64,
    reasons: &mut Reasons,
) -> J {
    let threshold = ms_threshold(threshold_ms);
    let pass = value.is_some_and(|v| v <= threshold);
    if let Some(v) = value.filter(|_| !pass) {
        reasons.global(
            code,
            1,
            format!("{name} {} > {}", format_ms(v), format_ms(threshold)),
        );
    }
    J::obj([
        ("name", J::s(name)),
        ("value", J::ms(value)),
        ("threshold", J::Ms(threshold)),
        ("margin", J::ms(value.map(|v| threshold.saturating_sub(v)))),
        ("pass", J::Bool(pass)),
    ])
}

struct Inputs<'a> {
    slo: &'a Slo,
    planned: Option<u64>,
    timeline: Option<Timeline>,
    analysis: Option<&'a Analysis>,
    witness: Option<&'a Witness>,
}

fn gates(inputs: &Inputs<'_>, reasons: &mut Reasons) -> (J, Option<u64>) {
    let slo = &inputs.slo.gates;
    let acc = inputs.analysis.map(|a| &a.acc);
    if acc.is_some_and(|acc| acc.partials_measured == 0) {
        reasons.global(
            "zero_responses",
            1,
            "no partial covers a measured frame; the latency gates have no data".to_string(),
        );
    }
    let quantile = |pick: fn(&Acc) -> &ExactHist, q: (u64, u64)| {
        acc.and_then(|acc| pick(acc).quantile(q.0, q.1))
    };
    let mut out = vec![
        latency_gate(
            "newest_p50_ms",
            "gate_newest_p50",
            quantile(|a| &a.newest, P50),
            slo.newest_p50_ms,
            reasons,
        ),
        latency_gate(
            "newest_p95_ms",
            "gate_newest_p95",
            quantile(|a| &a.newest, P95),
            slo.newest_p95_ms,
            reasons,
        ),
        latency_gate(
            "oldest_p50_ms",
            "gate_oldest_p50",
            quantile(|a| &a.oldest, P50),
            slo.oldest_p50_ms,
            reasons,
        ),
        latency_gate(
            "oldest_p95_ms",
            "gate_oldest_p95",
            quantile(|a| &a.oldest, P95),
            slo.oldest_p95_ms,
            reasons,
        ),
    ];

    // §7.3: offered = planned sessions x whole seconds of the window.
    let error_rate = match (inputs.planned, inputs.timeline, acc) {
        (Some(planned), Some(timeline), Some(acc)) => {
            let offered = planned.saturating_mul(timeline.whole_secs as u64);
            // §7.3 (slo v2.4): errors = |E ∪ U|, each opportunity once.
            let errors = acc.error_opportunities;
            // §7.5: with nothing offered there is no second for a failed
            // session to owe, so the failure itself is the error.
            let failed = acc.admission_failures + acc.session_failures;
            let rate = if offered > 0 {
                errors as f64 / offered as f64
            } else if errors + failed > 0 {
                1.0
            } else {
                0.0
            };
            Some((offered, errors, rate))
        }
        _ => None,
    };
    let pass = error_rate.is_some_and(|(_, _, rate)| rate <= slo.error_rate);
    if let Some((offered, errors, _)) = error_rate.filter(|_| !pass) {
        reasons.global(
            "gate_error_rate",
            1,
            format!(
                "{errors} errors in {offered} offered opportunities exceeds {:.9}",
                slo.error_rate
            ),
        );
    }
    out.push(J::obj([
        ("name", J::s("error_rate")),
        (
            "value",
            error_rate.map_or(J::Null, |(_, _, rate)| J::Rate(rate)),
        ),
        ("threshold", J::Rate(slo.error_rate)),
        (
            "margin",
            error_rate.map_or(J::Null, |(_, _, rate)| J::Rate(slo.error_rate - rate)),
        ),
        ("pass", J::Bool(pass)),
    ]));
    // §7.7: frame-weighted, so sessions starved behind one giant late partial
    // weigh as much as the audio they held back.
    out.push(latency_gate(
        "frame_p95_ms",
        "gate_frame_p95",
        quantile(|a| &a.per_frame, P95),
        slo.frame_p95_ms,
        reasons,
    ));
    (J::A(out), error_rate.map(|(offered, _, _)| offered))
}

fn witness_block(inputs: &Inputs<'_>) -> J {
    let Some(witness) = inputs.witness else {
        return J::obj([
            ("present", J::Bool(false)),
            ("requests", J::Null),
            ("abandoned", J::Null),
            ("matched_partials", J::Null),
            ("unmatched_partials", J::Null),
            ("unmatched_requests", J::Null),
            ("overlapping_pairs", J::Null),
            ("overflow", J::Null),
            ("queue_ms", quantile_block(None, &WITNESS_SPEC, false)),
            ("service_ms", quantile_block(None, &WITNESS_SPEC, false)),
        ]);
    };
    let mut queue = ExactHist::new(WIDE_BITS);
    let mut service = ExactHist::new(WIDE_BITS);
    for led in witness.records.iter().filter(|r| r.answered) {
        if led.d_admit_us != ledger::NOT_REACHED {
            queue.record(i64::from(led.d_admit_us));
            service.record(i64::from(led.d_done_us) - i64::from(led.d_admit_us));
        }
    }
    let acc = inputs.analysis.map(|a| &a.acc);
    J::obj([
        ("present", J::Bool(true)),
        ("requests", J::U(witness.records.len() as u64)),
        ("abandoned", J::U(witness.abandoned)),
        ("matched_partials", J::u(acc.map(|a| a.witness_matched))),
        ("unmatched_partials", J::u(acc.map(|a| a.witness_unmatched))),
        (
            "unmatched_requests",
            J::u(inputs.analysis.and_then(|a| a.unmatched_requests)),
        ),
        (
            "overlapping_pairs",
            J::u(inputs.analysis.map(|a| a.overlapping_pairs)),
        ),
        ("overflow", J::U(witness.overflow)),
        (
            "queue_ms",
            quantile_block(Some(&queue), &WITNESS_SPEC, false),
        ),
        (
            "service_ms",
            quantile_block(Some(&service), &WITNESS_SPEC, false),
        ),
    ])
}

fn per_second_block(analysis: Option<&Analysis>) -> J {
    let Some(analysis) = analysis else {
        return J::Null;
    };
    let rows = analysis
        .acc
        .per_second
        .iter()
        .enumerate()
        .map(|(second, row)| {
            let inflight = analysis
                .inflight_max
                .as_ref()
                .and_then(|peaks| peaks.get(second).copied());
            J::obj([
                ("t", J::U(second as u64)),
                ("responses", J::U(row.responses)),
                ("newest_p50_ms", J::ms(row.newest.quantile(P50.0, P50.1))),
                ("errors", J::U(row.errors)),
                (
                    "send_lag_harness_p99_ms",
                    J::ms(row.lag.quantile(P99.0, P99.1)),
                ),
                ("inference_inflight_max", J::u(inflight)),
            ])
        })
        .collect();
    J::A(rows)
}

fn counts_json(planned: u64, acc: &Acc, offered: Option<u64>) -> J {
    J::obj([
        ("planned_sessions", J::U(planned)),
        ("ok_sessions", J::U(acc.ok_sessions)),
        ("admission_failures", J::U(acc.admission_failures)),
        ("session_failures", J::U(acc.session_failures)),
        ("frames_measured", J::U(acc.frames_measured)),
        ("frames_answered", J::U(acc.frames_answered)),
        ("frames_errored", J::U(acc.frames_errored)),
        ("frames_lost", J::U(acc.frames_lost)),
        ("frames_unoffered", J::U(acc.frames_unoffered)),
        ("responses_measured", J::U(acc.responses_measured)),
        ("offered_opportunities", J::u(offered)),
        ("errored_opportunities", J::U(acc.errored_opportunities)),
        ("unserved_opportunities", J::U(acc.unserved_opportunities)),
    ])
}

fn latency_json(acc: &Acc) -> J {
    let block = |hist: &ExactHist| quantile_block(Some(hist), &LATENCY_SPEC, true);
    J::obj([
        (
            "per_response",
            J::obj([
                ("newest", block(&acc.newest)),
                ("oldest", block(&acc.oldest)),
            ]),
        ),
        ("per_frame", block(&acc.per_frame)),
    ])
}

fn harness_json(acc: &Acc) -> J {
    let block = |hist: &ExactHist| quantile_block(Some(hist), &HARNESS_SPEC, true);
    J::obj([
        ("send_lag_harness_ms", block(&acc.lag_harness)),
        ("send_lag_gateway_ms", block(&acc.lag_gateway)),
        ("send_block_ms", block(&acc.send_block)),
        ("late_frames_over_1ms", J::U(acc.late_frames_over_1ms)),
    ])
}

/// §7.6: reported, not gated. `gateway_added_ms` is null without a ledger.
fn experience_json(acc: &Acc, rows: &[Row], witnessed: bool) -> J {
    let mut connect = ExactHist::new(WIDE_BITS);
    for connect_us in rows.iter().filter_map(|row| row.connect_us) {
        connect.record(connect_us);
    }
    let block = |hist: &ExactHist| quantile_block(Some(hist), &EXPERIENCE_SPEC, true);
    let frames = &acc.frames_per_partial;
    let count = |value: Option<i64>| J::u(value.and_then(|v| u64::try_from(v).ok()));
    let bad_rate = if rows.is_empty() {
        0.0
    } else {
        acc.bad_sessions as f64 / rows.len() as f64
    };
    J::obj([
        (
            "gateway_added_ms",
            if witnessed {
                quantile_block(Some(&acc.gateway_added), &LATENCY_SPEC, true)
            } else {
                J::Null
            },
        ),
        ("inter_partial_ms", block(&acc.inter_partial)),
        ("max_gap_ms_per_session", block(&acc.max_gap)),
        ("bad_session_rate", J::Rate(bad_rate)),
        ("first_partial_ms", block(&acc.first_partial)),
        ("connect_ms", block(&connect)),
        (
            "frames_per_partial",
            J::obj([
                ("p50", count(frames.quantile(P50.0, P50.1))),
                ("p10", count(frames.quantile(P10.0, P10.1))),
                ("min", count(frames.min())),
            ]),
        ),
    ])
}

/// Judge the attempt in `dir` against the SLO file at `slo_path`.
///
/// Returns `Err` only when no verdict can be computed at all: the SLO file or
/// the attempt directory cannot be read. Every defect of the attempt itself
/// becomes a reason in an INVALID verdict.
pub fn evaluate(dir: &Path, slo_path: &Path) -> anyhow::Result<Evaluation> {
    let slo_bytes = fs::read(slo_path)
        .map_err(|err| SloError(format!("reading SLO file {}: {err}", slo_path.display())))?;
    let slo: Slo = serde_json::from_slice(&slo_bytes)
        .map_err(|err| SloError(format!("SLO file {}: {err}", slo_path.display())))?;
    let slo_sha256 = sha256::hex_digest(&slo_bytes);
    anyhow::ensure!(
        dir.is_dir(),
        "attempt directory {} does not exist",
        dir.display()
    );

    let mut reasons = Reasons::default();
    let runner: Option<RunnerJson> = load_json(dir, "runner.json", RUNNER_FORMAT, &mut reasons);
    check_runner_keys(dir, &mut reasons);
    let run: Option<RunJson> = load_json(dir, "run.json", RUN_FORMAT, &mut reasons);

    // Evidence: manifests.
    let ledger_names: Vec<String> = runner
        .as_ref()
        .map(|r| r.inference.ledgers.clone())
        .unwrap_or_default();
    // §7.7: an interrupted recorder says so and writes no manifest of its own.
    if run.as_ref().is_some_and(|run| run.completed == Some(false)) {
        reasons.global(
            "loadgen_incomplete",
            1,
            "run.json: the recorder did not complete (\"completed\": false)".to_string(),
        );
    }
    let loadgen_sealed = dir.join(LOADGEN_MANIFEST).is_file();
    if !loadgen_sealed {
        reasons.global(
            "loadgen_incomplete",
            1,
            format!("{LOADGEN_MANIFEST} is missing: the recorder did not finish writing"),
        );
    }
    let mut required: Vec<&str> = RECORDER_FILES.to_vec();
    required.push("runner.json");
    if loadgen_sealed {
        required.push(LOADGEN_MANIFEST);
    }
    required.extend(
        ledger_names
            .iter()
            .map(String::as_str)
            .filter(|n| is_plain_name(n)),
    );
    let mut hashes = Hashes {
        dir,
        cache: BTreeMap::new(),
    };
    let mut claims = RecordClaims::new();
    let run_manifest_sha256 = check_manifest(
        RUN_MANIFEST,
        &required,
        &mut hashes,
        &mut reasons,
        &mut claims,
    );
    if loadgen_sealed {
        check_manifest(
            LOADGEN_MANIFEST,
            &RECORDER_FILES,
            &mut hashes,
            &mut reasons,
            &mut claims,
        );
    }

    // Evidence: what the runner observed.
    let mut keys = None;
    if let Some(runner) = &runner {
        if runner.loadgen.exit_code != 0 || runner.loadgen.reason != "Completed" {
            reasons.global(
                "loadgen_exit",
                1,
                format!(
                    "loadgen exit code {} reason {:?}",
                    runner.loadgen.exit_code, runner.loadgen.reason
                ),
            );
        }
        if runner.gateway.restarts_before != runner.gateway.restarts_after {
            reasons.global(
                "gateway_restarted",
                runner
                    .gateway
                    .restarts_after
                    .abs_diff(runner.gateway.restarts_before),
                format!(
                    "gateway restarts went from {} to {}",
                    runner.gateway.restarts_before, runner.gateway.restarts_after
                ),
            );
        }
        if !runner.node.foreign_pods.is_empty() {
            reasons.global(
                "foreign_workload",
                runner.node.foreign_pods.len() as u64,
                format!(
                    "foreign pods on the node: {}",
                    runner.node.foreign_pods.join(", ")
                ),
            );
        }
        match (
            parse_hex_u64(&runner.workload_seed),
            parse_hex_u64(&runner.run_secret),
        ) {
            (Some(seed), Some(secret)) => {
                keys = Some(Keys { seed, secret });
                // §7.7: with secret 0 the transcript is the unkeyed word any
                // gateway can compute, so the run proves no inference call.
                if secret == 0 {
                    reasons.global(
                        "counters_mismatch",
                        1,
                        "runner.json: run_secret is 0, so transcripts are not keyed".to_string(),
                    );
                }
            }
            _ => reasons.global(
                "format_unknown",
                1,
                "runner.json: workload_seed or run_secret is not 0x-prefixed hex".to_string(),
            ),
        }
    }
    if let (Some(run), Some(runner)) = (&run, &runner) {
        let seeds_agree = parse_hex_u64(&run.workload_seed).is_some()
            && parse_hex_u64(&run.workload_seed) == parse_hex_u64(&runner.workload_seed);
        if run.attempt_id != runner.attempt_id || !seeds_agree {
            keys = None;
            reasons.global(
                "counters_mismatch",
                1,
                "run.json and runner.json disagree on attempt_id or workload_seed".to_string(),
            );
        }
    }

    // Recorder files.
    let timeline = run.as_ref().and_then(|run| timeline_of(run, &mut reasons));
    let rows = run
        .as_ref()
        .and_then(|run| load_rows(dir, run.plan.sessions, &mut reasons));
    if let Some(rows) = &rows {
        check_panics(rows, &mut reasons);
    }
    let mut actual_records: BTreeMap<&str, u64> = BTreeMap::new();
    if let Some(rows) = &rows {
        actual_records.insert("sessions.jsonl", rows.len() as u64);
    }
    let mut index = |name: &'static str, reasons: &mut Reasons| -> Option<BinIndex> {
        let rows = rows.as_ref()?;
        let path = dir.join(name);
        if !path.exists() {
            return None;
        }
        let indexed = if name == "frames.bin" {
            index_frames(&path, rows.len())
        } else {
            index_inbound(&path, rows.len())
        };
        match indexed {
            Ok(index) => {
                actual_records.insert(name, index.total_records);
                Some(index)
            }
            Err(defect) => {
                reasons.global(defect.code, 1, defect.detail);
                None
            }
        }
    };
    let frames_index = index("frames.bin", &mut reasons);
    let inbound_index = index("inbound.bin", &mut reasons);
    if let (Some(run), Some(frames), Some(rows)) = (&run, &frames_index, &rows) {
        if frames.declared != rows.len() as u64 {
            reasons.global(
                "counters_mismatch",
                1,
                format!(
                    "frames.bin declares {} sessions, the plan has {}",
                    frames.declared,
                    rows.len()
                ),
            );
        }
        if frames.total_records != run.counters.frames_recorded {
            reasons.global(
                "counters_mismatch",
                1,
                format!(
                    "run.json counts {} frames recorded, frames.bin holds {}",
                    run.counters.frames_recorded, frames.total_records
                ),
            );
        }
    }
    if let (Some(run), Some(inbound)) = (&run, &inbound_index)
        && (inbound.total_records != run.counters.inbound_records
            || inbound.total_records != inbound.declared)
    {
        reasons.global(
            "counters_mismatch",
            1,
            format!(
                "inbound.bin holds {} records; its header declares {} and run.json counts {}",
                inbound.total_records, inbound.declared, run.counters.inbound_records
            ),
        );
    }

    // Witness.
    let witness = runner
        .as_ref()
        .and_then(|_| load_witness(dir, &ledger_names, &mut reasons));
    if witness.is_some() {
        for name in &ledger_names {
            if let Ok(file) = fs::metadata(dir.join(name)) {
                let records = file.len().saturating_sub(ledger::HEADER_BYTES as u64)
                    / ledger::RECORD_BYTES as u64;
                actual_records.insert(name.as_str(), records);
            }
        }
    }
    for (manifest, name, claimed) in &claims {
        if let Some(actual) = actual_records.get(name.as_str())
            && actual != claimed
        {
            reasons.global(
                "counters_mismatch",
                1,
                format!("{manifest}: {name} has {actual} records, manifest says {claimed}"),
            );
        }
    }

    // Correctness, witness matching and latency, per session.
    let analysis = match (
        &run,
        &runner,
        keys,
        timeline,
        &rows,
        &frames_index,
        &inbound_index,
    ) {
        (
            Some(run),
            Some(runner),
            Some(keys),
            Some(timeline),
            Some(rows),
            Some(frames),
            Some(inbound),
        ) => {
            let prepared = Prepared {
                dir,
                ctx: Ctx {
                    timeline,
                    keys,
                    expected: ExpectedConfig {
                        cpu_passes: runner.expected.cpu_passes,
                        model_delay_ms: runner.expected.model_delay_ms,
                    },
                    blocked_send_us: slo.harness.blocked_send_us,
                    wake_after_block_us: slo.harness.wake_after_block_us,
                    bad_latency_us: ms_threshold(slo.experience.bad_latency_ms),
                    bad_frame_us: ms_threshold(slo.gates.frame_p95_ms),
                    clock_tolerance_ns: slo.witness.clock_tolerance_us.saturating_mul(1_000),
                    epoch_ns: run.epoch.monotonic_ns,
                    ledger: witness.as_ref().map(|w| w.records.as_slice()),
                },
                rows,
                frames,
                inbound,
            };
            let mut analysis = analyze(
                &prepared,
                witness.as_ref(),
                slo.witness.overlap_tolerance_us.saturating_mul(1_000),
                &mut reasons,
            );
            reasons.merge(std::mem::take(&mut analysis.acc.reasons));
            Some(analysis)
        }
        _ => None,
    };

    // Evidence: harness-attributed send lag.
    let lag_limit = ms_threshold(slo.harness.harness_lag_p99_ms);
    if let Some(p99) = analysis
        .as_ref()
        .and_then(|a| a.acc.lag_harness.quantile(P99.0, P99.1))
        .filter(|p99| *p99 > lag_limit)
    {
        reasons.global(
            "harness_lag",
            1,
            format!(
                "harness-attributed send lag p99 {} ms > {} ms",
                format_ms(p99),
                format_ms(lag_limit)
            ),
        );
    }

    // §7.6 cadence gate: the median measured partial must cover enough frames.
    if let Some(median) = analysis
        .as_ref()
        .and_then(|a| a.acc.frames_per_partial.quantile(P50.0, P50.1))
        .filter(|median| (*median as f64) < slo.cadence.min_median_frames)
    {
        reasons.global(
            "flush_cadence",
            1,
            format!(
                "the median measured partial covers {median} frames, fewer than {}",
                slo.cadence.min_median_frames
            ),
        );
    }

    let inputs = Inputs {
        slo: &slo,
        planned: rows.as_ref().map(|rows| rows.len() as u64),
        timeline,
        analysis: analysis.as_ref(),
        witness: witness.as_ref(),
    };
    let (gates, offered) = gates(&inputs, &mut reasons);

    let verdict = if reasons.has_class("invalid") {
        Verdict::Invalid
    } else if reasons.has_class("fail") {
        Verdict::Fail
    } else {
        Verdict::Pass
    };
    let publication_eligible = verdict != Verdict::Invalid && !reasons.has_class("note");
    let attempt_id = run
        .as_ref()
        .map(|r| r.attempt_id.clone())
        .or_else(|| runner.as_ref().map(|r| r.attempt_id.clone()))
        .or_else(|| Some(dir.file_name()?.to_str()?.to_string()))
        .unwrap_or_default();

    let sorted = reasons.sorted();
    // §7.5: nothing is computed from damaged evidence. Without a complete
    // analysis these blocks are null, not partly filled.
    let (counts_block, latency_block, harness_block, experience_block) =
        match (analysis.as_ref().map(|a| &a.acc), rows.as_ref()) {
            (Some(acc), Some(rows)) => (
                counts_json(rows.len() as u64, acc, offered),
                latency_json(acc),
                harness_json(acc),
                experience_json(acc, rows, witness.is_some()),
            ),
            _ => (J::Null, J::Null, J::Null, J::Null),
        };
    let document = J::obj([
        ("format", J::s("stt-verdict/1")),
        ("attempt_id", J::s(&attempt_id)),
        ("evaluator", J::obj([("version", J::s(EVALUATOR_VERSION))])),
        (
            "slo",
            J::obj([
                ("version", J::s(&slo.version)),
                ("sha256", J::s(&slo_sha256)),
            ]),
        ),
        (
            "inputs",
            J::obj([(
                "run_manifest_sha256",
                run_manifest_sha256.map_or(J::Null, J::S),
            )]),
        ),
        ("verdict", J::s(verdict.as_str())),
        ("publication_eligible", J::Bool(publication_eligible)),
        (
            "reasons",
            J::A(
                sorted
                    .iter()
                    .map(|(class, code, count, detail)| {
                        J::obj([
                            ("class", J::s(class)),
                            ("code", J::s(code)),
                            ("count", J::U(*count)),
                            ("detail", J::s(detail)),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("gates", gates),
        ("counts", counts_block),
        ("latency_ms", latency_block),
        ("harness", harness_block),
        ("witness", witness_block(&inputs)),
        ("per_second", per_second_block(analysis.as_ref())),
        ("experience", experience_block),
    ]);

    Ok(Evaluation {
        attempt_id,
        verdict,
        publication_eligible,
        reason_codes: sorted.iter().map(|(_, code, _, _)| *code).collect(),
        slo_sha256,
        json: document.render(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_pairs_counts_every_pair_once() {
        let count = |mut v: Vec<(u64, u64)>| overlapping_pairs(&mut v, 0);
        assert_eq!(count(vec![]), 0);
        assert_eq!(count(vec![(0, 10), (10, 20), (20, 30)]), 0, "half-open");
        assert_eq!(count(vec![(0, 10), (9, 20)]), 1);
        assert_eq!(count(vec![(0, 10), (0, 10)]), 1);
        assert_eq!(count(vec![(0, 100), (10, 20), (30, 40)]), 2);
        assert_eq!(count(vec![(0, 100), (10, 90), (20, 80)]), 3);
        assert_eq!(count(vec![(5, 5), (0, 10), (5, 5)]), 0, "empty intervals");
    }

    #[test]
    fn overlapping_pairs_ignores_overlaps_within_the_tolerance() {
        let count = |mut v: Vec<(u64, u64)>| overlapping_pairs(&mut v, 5);
        assert_eq!(count(vec![(0, 100), (95, 200)]), 0, "overlap of exactly 5");
        assert_eq!(count(vec![(0, 100), (94, 200)]), 1, "overlap of 6");
        // The common part is what counts, not how far the first one reaches.
        assert_eq!(count(vec![(0, 100), (50, 55)]), 0);
        assert_eq!(count(vec![(0, 100), (50, 56)]), 1);
        assert_eq!(count(vec![(0, 100), (10, 90), (20, 80)]), 3);
        assert_eq!(count(vec![(0, 100), (0, 100), (96, 300), (97, 300)]), 2);
    }
}

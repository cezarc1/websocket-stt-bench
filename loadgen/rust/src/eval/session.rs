//! Per-session analysis: everything the judge derives from one session's
//! frame records and inbound messages (`docs/HARNESS_ARTIFACT_CONTRACT.md`
//! §7.1-§7.2). Results go into an [`Acc`] whose merge is commutative, so the
//! verdict does not depend on how sessions were spread over worker threads.

use std::collections::BTreeMap;

use super::{
    artifact::{INBOUND_HEADER_BYTES, Led},
    expect::{Keys, range_fingerprint, verify_partial_keyed},
    hist::ExactHist,
};
use crate::{
    protocol::{ErrorMessage, FRAME_BYTES, PartialMessage, ServerMessage},
    verify::{Continuity, ExpectedConfig, MAX_VERIFY_FRAMES, Mismatch, MismatchKind},
};

/// Chunk size (as a power of two, in microseconds) of the attempt-wide
/// histograms, which hold millions of closely spaced values.
pub const WIDE_BITS: u32 = 11;
/// Per-second send lag: clustered near zero.
const SECOND_LAG_BITS: u32 = 8;
/// Per-second newest latency: a few hundred scattered values per worker.
const SECOND_LATENCY_BITS: u32 = 3;
/// Frames per partial: small integers.
const FRAMES_BITS: u32 = 6;
/// Frame numbers beyond this are clamped before any time arithmetic.
const MAX_SEQ: u64 = 1 << 40;
const SECOND_US: i64 = 1_000_000;

pub const OPCODE_TEXT: u8 = 1;
pub const OPCODE_BINARY: u8 = 2;
pub const OPCODE_CLOSE: u8 = 8;
pub const OPCODE_PING: u8 = 9;
pub const OPCODE_PONG: u8 = 10;
const FLAG_TRUNCATED: u8 = 1;

pub const STATUS_COMPLETED: u8 = 1;

/// Where a reason was first seen: `(scope, session, ordinal)`. Scope 0 is
/// attempt-wide, 1 is per-session. The smallest position supplies `detail`.
pub type Position = (u8, u64, u64);

#[derive(Debug, Clone)]
struct ReasonEntry {
    count: u64,
    at: Position,
    detail: String,
}

/// Reason codes with occurrence counts and the first occurrence's detail.
#[derive(Debug, Default, Clone)]
pub struct Reasons {
    map: BTreeMap<&'static str, ReasonEntry>,
    next_global: u64,
}

pub fn class_of(code: &str) -> &'static str {
    match code {
        "manifest_missing" | "manifest_mismatch" | "format_unknown" | "counters_mismatch"
        | "task_panic" | "loadgen_exit" | "gateway_restarted" | "harness_lag"
        | "unattempted_frames" | "ledger_overflow" | "loadgen_incomplete" => "invalid",
        "witness_missing" | "foreign_workload" => "note",
        _ => "fail",
    }
}

impl Reasons {
    pub fn add(
        &mut self,
        code: &'static str,
        times: u64,
        at: Position,
        detail: impl FnOnce() -> String,
    ) {
        if times == 0 {
            return;
        }
        match self.map.get_mut(code) {
            Some(entry) => {
                entry.count += times;
                if at < entry.at {
                    entry.at = at;
                    entry.detail = detail();
                }
            }
            None => {
                self.map.insert(
                    code,
                    ReasonEntry {
                        count: times,
                        at,
                        detail: detail(),
                    },
                );
            }
        }
    }

    /// An attempt-wide reason; earlier calls win the detail.
    pub fn global(&mut self, code: &'static str, times: u64, detail: String) {
        let at = (0, 0, self.next_global);
        self.next_global += 1;
        self.add(code, times, at, || detail);
    }

    pub fn merge(&mut self, other: Self) {
        for (code, entry) in other.map {
            self.add(code, entry.count, entry.at, || entry.detail);
        }
    }

    pub fn has_class(&self, class: &str) -> bool {
        self.map.keys().any(|code| class_of(code) == class)
    }

    /// `(class, code, count, detail)` sorted by class then code.
    pub fn sorted(&self) -> Vec<(&'static str, &'static str, u64, &str)> {
        let mut out: Vec<_> = self
            .map
            .iter()
            .map(|(code, entry)| (class_of(code), *code, entry.count, entry.detail.as_str()))
            .collect();
        out.sort_unstable_by_key(|(class, code, _, _)| (*class, *code));
        out
    }
}

/// The plan's timeline in microseconds since the run epoch.
#[derive(Debug, Clone, Copy)]
pub struct Timeline {
    pub measure_start: i64,
    pub measure_end: i64,
    pub send_end: i64,
    /// `send_end + drain`: the recorder has closed by then (§7.7).
    pub attempt_limit: i64,
    pub interval: i64,
    /// `floor(measure / 1 s)`: the seconds that count as opportunities, and
    /// the number of per-second rows (§7.5: no trailing partial row).
    pub whole_secs: usize,
}

impl Timeline {
    /// Scheduled time of frame `seq` (1-based).
    pub fn sched(&self, first_tick: i64, seq: u64) -> i64 {
        let index = seq.clamp(1, MAX_SEQ) as i64 - 1;
        first_tick + index * self.interval
    }

    /// Number of frames scheduled strictly before `limit`.
    pub const fn frames_before(&self, first_tick: i64, limit: i64) -> u64 {
        if limit <= first_tick {
            0
        } else {
            ((limit - first_tick + self.interval - 1) / self.interval) as u64
        }
    }

    /// Inclusive range of measured frame numbers: scheduled in
    /// `[measure_start, measure_end)` and before `send_end`.
    pub fn measured_range(&self, first_tick: i64) -> Option<(u64, u64)> {
        let lo = self.frames_before(first_tick, self.measure_start) + 1;
        let hi = self
            .frames_before(first_tick, self.measure_end)
            .min(self.frames_before(first_tick, self.send_end));
        (lo <= hi).then_some((lo, hi))
    }

    /// Which whole second of the measured window a scheduled time falls in;
    /// `None` outside them (a trailing partial second has no row).
    fn second_of(&self, sched: i64) -> Option<usize> {
        let offset = usize::try_from((sched - self.measure_start).div_euclid(SECOND_US)).ok()?;
        (offset < self.whole_secs).then_some(offset)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    ConnectTimeout,
    ConnectError,
    SendTimeout,
    CloseGraceTimeout,
    SessionTimeout,
    ClosedByServer,
    WsError,
    TaskPanic,
    /// §7.7: the recorder's per-session inbound cap was exceeded.
    InboundOverflow,
    /// §7.7: stopped by a signal; the attempt is `loadgen_incomplete`.
    Interrupted,
}

impl Outcome {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "ok" => Self::Ok,
            "connect_timeout" => Self::ConnectTimeout,
            "connect_error" => Self::ConnectError,
            "send_timeout" => Self::SendTimeout,
            "close_grace_timeout" => Self::CloseGraceTimeout,
            "session_timeout" => Self::SessionTimeout,
            "closed_by_server" => Self::ClosedByServer,
            "ws_error" => Self::WsError,
            "task_panic" => Self::TaskPanic,
            "inbound_overflow" => Self::InboundOverflow,
            "interrupted" => Self::Interrupted,
            _ => return None,
        })
    }
}

/// One line of `sessions.jsonl`, validated.
#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub outcome: Outcome,
    pub first_tick: Option<i64>,
    pub end_us: Option<u64>,
    pub frames_attempted: Option<u64>,
    pub frames_completed: Option<u64>,
    /// `connect_end - connect_start`, when both stages were reached.
    pub connect_us: Option<i64>,
}

/// One 12-byte record of `frames.bin`.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    pub attempt: u32,
    pub done: u32,
    pub status: u8,
}

/// Decode a session's frame records. The span length is a multiple of 12 by
/// construction of the index.
pub fn decode_frames(bytes: &[u8], out: &mut Vec<Frame>) {
    out.clear();
    out.extend(bytes.chunks_exact(12).map(|raw| Frame {
        attempt: u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
        done: u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]),
        status: raw[8],
    }));
}

/// Read-only inputs shared by every worker.
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    pub timeline: Timeline,
    pub keys: Keys,
    pub expected: ExpectedConfig,
    pub blocked_send_us: i64,
    pub wake_after_block_us: i64,
    /// §7.6: a measured partial slower than this makes its session "bad".
    pub bad_latency_us: i64,
    /// §7.7: a measured frame answered later than this makes its session
    /// "bad" (`gates.frame_p95_ms`).
    pub bad_frame_us: i64,
    /// §7.5 / §7.7: a ledger record finished "before" a partial when its done
    /// time is no later than the receive time plus this, and did not precede
    /// the audio when it arrived no earlier than the newest frame's send
    /// attempt minus this.
    pub clock_tolerance_ns: u64,
    /// Recorder run epoch on `CLOCK_MONOTONIC`.
    pub epoch_ns: u64,
    /// All witness records sorted by `(fingerprint, audio_bytes, ...)`.
    pub ledger: Option<&'a [Led]>,
}

#[derive(Debug, Clone)]
pub struct SecondAcc {
    pub responses: u64,
    pub errors: u64,
    pub newest: ExactHist,
    pub lag: ExactHist,
}

/// Everything accumulated across sessions.
#[derive(Debug, Clone)]
pub struct Acc {
    pub reasons: Reasons,
    /// §7.5 / §7.7 session classes; they sum to the planned sessions.
    pub ok_sessions: u64,
    pub admission_failures: u64,
    pub session_failures: u64,
    pub frames_measured: u64,
    pub frames_answered: u64,
    pub frames_errored: u64,
    pub frames_lost: u64,
    pub frames_unoffered: u64,
    pub responses_measured: u64,
    pub partials_measured: u64,
    /// §7.3 `|E|`: `(session, second)` touched by an errored measured frame.
    pub errored_opportunities: u64,
    /// §7.3 `|U|`: `(session, second)` a failed session did not stream whole.
    pub unserved_opportunities: u64,
    /// §7.3 `|E ∪ U|`: the error count of the error-rate gate.
    pub error_opportunities: u64,
    pub late_frames_over_1ms: u64,
    pub newest: ExactHist,
    pub oldest: ExactHist,
    pub per_frame: ExactHist,
    pub lag_harness: ExactHist,
    pub lag_gateway: ExactHist,
    pub send_block: ExactHist,
    pub per_second: Vec<SecondAcc>,
    pub witness_matched: u64,
    pub witness_unmatched: u64,
    /// `(ledger record index, session)` for every record a response matched.
    pub assignments: Vec<(u32, u32)>,
    // §7.6 experience metrics.
    /// Newest latency minus the matched request's time inside the simulator.
    pub gateway_added: ExactHist,
    /// Gaps between consecutive measured responses of one session.
    pub inter_partial: ExactHist,
    /// Each session's longest such gap.
    pub max_gap: ExactHist,
    /// First response's receive time minus the session's first tick.
    pub first_partial: ExactHist,
    /// Frames covered by each measured partial (a count, not a time).
    pub frames_per_partial: ExactHist,
    pub bad_sessions: u64,
}

impl Acc {
    pub fn new(secs: usize) -> Self {
        let second = SecondAcc {
            responses: 0,
            errors: 0,
            newest: ExactHist::new(SECOND_LATENCY_BITS),
            lag: ExactHist::new(SECOND_LAG_BITS),
        };
        Self {
            reasons: Reasons::default(),
            ok_sessions: 0,
            admission_failures: 0,
            session_failures: 0,
            frames_measured: 0,
            frames_answered: 0,
            frames_errored: 0,
            frames_lost: 0,
            frames_unoffered: 0,
            responses_measured: 0,
            partials_measured: 0,
            errored_opportunities: 0,
            unserved_opportunities: 0,
            error_opportunities: 0,
            late_frames_over_1ms: 0,
            newest: ExactHist::new(WIDE_BITS),
            oldest: ExactHist::new(WIDE_BITS),
            per_frame: ExactHist::new(WIDE_BITS),
            lag_harness: ExactHist::new(WIDE_BITS),
            lag_gateway: ExactHist::new(WIDE_BITS),
            send_block: ExactHist::new(WIDE_BITS),
            per_second: vec![second; secs],
            witness_matched: 0,
            witness_unmatched: 0,
            assignments: Vec::new(),
            gateway_added: ExactHist::new(WIDE_BITS),
            inter_partial: ExactHist::new(WIDE_BITS),
            max_gap: ExactHist::new(WIDE_BITS),
            first_partial: ExactHist::new(WIDE_BITS),
            frames_per_partial: ExactHist::new(FRAMES_BITS),
            bad_sessions: 0,
        }
    }

    pub fn merge(&mut self, mut other: Self) {
        self.reasons.merge(std::mem::take(&mut other.reasons));
        self.ok_sessions += other.ok_sessions;
        self.admission_failures += other.admission_failures;
        self.session_failures += other.session_failures;
        self.frames_measured += other.frames_measured;
        self.frames_answered += other.frames_answered;
        self.frames_errored += other.frames_errored;
        self.frames_lost += other.frames_lost;
        self.frames_unoffered += other.frames_unoffered;
        self.responses_measured += other.responses_measured;
        self.partials_measured += other.partials_measured;
        self.errored_opportunities += other.errored_opportunities;
        self.unserved_opportunities += other.unserved_opportunities;
        self.error_opportunities += other.error_opportunities;
        self.late_frames_over_1ms += other.late_frames_over_1ms;
        self.newest.merge(&other.newest);
        self.oldest.merge(&other.oldest);
        self.per_frame.merge(&other.per_frame);
        self.lag_harness.merge(&other.lag_harness);
        self.lag_gateway.merge(&other.lag_gateway);
        self.send_block.merge(&other.send_block);
        for (mine, theirs) in self.per_second.iter_mut().zip(&other.per_second) {
            mine.responses += theirs.responses;
            mine.errors += theirs.errors;
            mine.newest.merge(&theirs.newest);
            mine.lag.merge(&theirs.lag);
        }
        self.witness_matched += other.witness_matched;
        self.witness_unmatched += other.witness_unmatched;
        self.assignments.append(&mut other.assignments);
        self.gateway_added.merge(&other.gateway_added);
        self.inter_partial.merge(&other.inter_partial);
        self.max_gap.merge(&other.max_gap);
        self.first_partial.merge(&other.first_partial);
        self.frames_per_partial.merge(&other.frames_per_partial);
        self.bad_sessions += other.bad_sessions;
    }
}

/// The session's measured frames: `lo..=hi`, scheduled from `first_tick`.
#[derive(Debug, Clone, Copy)]
struct Window {
    first_tick: i64,
    lo: u64,
    hi: u64,
}

const UNCOVERED: u8 = 0;
const ANSWERED: u8 = 1;
const ERRORED: u8 = 2;

/// §7.3 membership of one `(session, second)` opportunity.
const IN_E: u8 = 1;
const IN_U: u8 = 2;

/// Reusable per-worker buffers.
#[derive(Debug, Default)]
pub struct Scratch {
    pub payload: Vec<u8>,
    cover: Vec<u8>,
    /// Receive times of the session's measured responses.
    measured_recv: Vec<u32>,
    /// §7.3: per whole second of the window, whether this session's
    /// opportunity is in `E`, in `U`, or both.
    opportunities: Vec<u8>,
}

struct Walk<'a, 'c> {
    ctx: &'a Ctx<'c>,
    session: u32,
    frames: &'a [Frame],
    window: Option<Window>,
    continuity: Continuity,
    ordinal: u64,
    /// Receive time of the session's first response.
    first_recv: Option<u32>,
    /// Status code of the session's last inbound Close frame.
    close_code: Option<u16>,
    /// §7.6 / §7.7: failed, a slow measured partial, a measured frame answered
    /// too late, or an errored or lost measured frame.
    bad: bool,
    /// §7.3: an admission failure or a session failure.
    failed: bool,
    acc: &'a mut Acc,
    scratch: &'a mut Scratch,
}

/// Judge one session. `inbound` is the session's slice of `inbound.bin`.
pub fn analyze_session(
    ctx: &Ctx<'_>,
    session: u32,
    row: &Row,
    frames: &[Frame],
    inbound: &[u8],
    acc: &mut Acc,
    scratch: &mut Scratch,
) {
    let timeline = &ctx.timeline;
    let at = (1, u64::from(session), 0);
    let attempted = frames.len() as u64;
    let completed = frames
        .iter()
        .filter(|f| f.status == STATUS_COMPLETED)
        .count() as u64;
    if row.frames_attempted.is_some_and(|n| n != attempted)
        || row.frames_completed.is_some_and(|n| n != completed)
    {
        acc.reasons.add("counters_mismatch", 1, at, || {
            format!(
                "session {session}: sessions.jsonl says {:?} attempted / {:?} completed, \
                 frames.bin holds {attempted} / {completed}",
                row.frames_attempted, row.frames_completed
            )
        });
    }
    if let Some(bad) = frames.iter().find(|f| !(1..=3).contains(&f.status)) {
        acc.reasons.add("format_unknown", 1, at, || {
            format!("session {session}: frame status {}", bad.status)
        });
    }

    check_frame_records(timeline, session, row, frames, acc);

    // "Stayed alive": ended `ok`, or outlived `send_end`.
    let alive = row.outcome == Outcome::Ok
        || row
            .end_us
            .is_some_and(|end| i64::try_from(end).is_ok_and(|end| end >= timeline.send_end));
    if let Some(first_tick) = row.first_tick
        && alive
    {
        let planned = timeline.frames_before(first_tick, timeline.send_end);
        acc.reasons.add(
            "unattempted_frames",
            planned.saturating_sub(attempted),
            at,
            || {
                format!(
                    "session {session}: {planned} frames scheduled before send_end, \
                     {attempted} attempted"
                )
            },
        );
    }

    let window = row.first_tick.and_then(|first_tick| {
        timeline
            .measured_range(first_tick)
            .map(|(lo, hi)| Window { first_tick, lo, hi })
    });
    scratch.cover.clear();
    scratch.measured_recv.clear();
    scratch.opportunities.clear();
    scratch.opportunities.resize(timeline.whole_secs, 0);
    if let Some(window) = window {
        scratch
            .cover
            .resize((window.hi - window.lo + 1) as usize, UNCOVERED);
        record_send_lag(ctx, window, frames, acc);
    }
    let mut walk = Walk {
        ctx,
        session,
        frames,
        window,
        continuity: Continuity::default(),
        ordinal: 0,
        first_recv: None,
        close_code: None,
        bad: false,
        failed: false,
        acc,
        scratch,
    };
    walk.inbound(inbound, row.end_us);
    walk.classify(row);
    walk.frame_outcomes(alive);
    walk.unserved_seconds(row);
    walk.count_opportunities();
    walk.experience(row);
}

/// §7.7 internal consistency of a session's frame records: things a recorder
/// cannot write, whatever the gateway does. Each kind counts once a session.
fn check_frame_records(
    timeline: &Timeline,
    session: u32,
    row: &Row,
    frames: &[Frame],
    acc: &mut Acc,
) {
    let at = (1, u64::from(session), 0);
    if let Some((index, frame)) = frames.iter().enumerate().find(|(_, f)| f.done < f.attempt) {
        acc.reasons.add("counters_mismatch", 1, at, || {
            format!(
                "session {session} frame {}: send returned at {} us, before it started at {} us",
                index + 1,
                frame.done,
                frame.attempt
            )
        });
    }
    if let Some(index) = frames.windows(2).position(|w| w[1].attempt < w[0].attempt) {
        acc.reasons.add("counters_mismatch", 1, at, || {
            format!(
                "session {session} frame {}: attempted before frame {}",
                index + 2,
                index + 1
            )
        });
    }
    if let Some((index, frame)) = frames
        .iter()
        .enumerate()
        .find(|(_, f)| i64::from(f.attempt) > timeline.attempt_limit)
    {
        acc.reasons.add("counters_mismatch", 1, at, || {
            format!(
                "session {session} frame {}: attempted at {} us, after send_end + drain ({} us)",
                index + 1,
                frame.attempt,
                timeline.attempt_limit
            )
        });
    }
    // The schedule anchor: frame k is due at first_tick + (k-1) x 20 ms and a
    // tick never fires early, so no frame can be attempted before that.
    if let Some(first_tick) = row.first_tick
        && let Some((index, frame)) = frames
            .iter()
            .enumerate()
            .find(|(index, f)| i64::from(f.attempt) < timeline.sched(first_tick, *index as u64 + 1))
    {
        acc.reasons.add("counters_mismatch", 1, at, || {
            format!(
                "session {session} frame {}: attempted at {} us, before its scheduled time \
                 {} us (first_tick_us {first_tick})",
                index + 1,
                frame.attempt,
                timeline.sched(first_tick, index as u64 + 1)
            )
        });
    }
}

/// Send lag and send-block time of every attempted measured frame (§7.1).
fn record_send_lag(ctx: &Ctx<'_>, window: Window, frames: &[Frame], acc: &mut Acc) {
    let timeline = &ctx.timeline;
    let last = window.hi.min(frames.len() as u64);
    // Gateway-attributed: this send started right after the previous one
    // returned, and the previous one was blocked or itself gateway-attributed.
    // The chain covers the whole catch-up burst after a blocked write, so it
    // is followed from the session's first frame, not from the window's.
    let mut gateway_attributed = false;
    for seq in 1..=last {
        let frame = frames[(seq - 1) as usize];
        gateway_attributed = seq >= 2 && {
            let previous = frames[(seq - 2) as usize];
            let blocked =
                i64::from(previous.done) - i64::from(previous.attempt) > ctx.blocked_send_us;
            i64::from(frame.attempt) - i64::from(previous.done) < ctx.wake_after_block_us
                && (blocked || gateway_attributed)
        };
        if seq < window.lo {
            continue;
        }
        let sched = timeline.sched(window.first_tick, seq);
        let lag = i64::from(frame.attempt) - sched;
        acc.send_block
            .record(i64::from(frame.done) - i64::from(frame.attempt));
        if gateway_attributed {
            acc.lag_gateway.record(lag);
        } else {
            acc.lag_harness.record(lag);
            if lag > 1_000 {
                acc.late_frames_over_1ms += 1;
            }
            if let Some(second) = timeline.second_of(sched) {
                acc.per_second[second].lag.record(lag);
            }
        }
    }
}

impl Walk<'_, '_> {
    fn reason(&mut self, code: &'static str, detail: impl FnOnce() -> String) {
        let at = (1, u64::from(self.session), self.ordinal);
        self.acc.reasons.add(code, 1, at, detail);
    }

    fn inbound(&mut self, inbound: &[u8], end_us: Option<u64>) {
        let session = self.session;
        let mut position = 0_usize;
        // §7.7 internal consistency, each kind once a session.
        let mut last_recv = 0_u32;
        let (mut out_of_order, mut after_end) = (false, false);
        while position < inbound.len() {
            self.ordinal += 1;
            let ordinal = self.ordinal;
            let record = inbound
                .get(position..position + INBOUND_HEADER_BYTES)
                .and_then(|head| {
                    let length = u32::from_le_bytes([head[12], head[13], head[14], head[15]]);
                    let start = position + INBOUND_HEADER_BYTES;
                    let payload = inbound.get(start..start.checked_add(length as usize)?)?;
                    Some((head, payload))
                });
            let Some((head, payload)) = record else {
                self.reason("counters_mismatch", || {
                    format!("session {session} message {ordinal}: record overruns its span")
                });
                return;
            };
            position += INBOUND_HEADER_BYTES + payload.len();
            let recv = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
            if recv < last_recv && !out_of_order {
                out_of_order = true;
                self.reason("counters_mismatch", || {
                    format!(
                        "session {session} message {ordinal}: received at {recv} us, before the \
                         previous message at {last_recv} us"
                    )
                });
            }
            last_recv = last_recv.max(recv);
            if let Some(end) = end_us
                && u64::from(recv) > end
                && !after_end
            {
                after_end = true;
                self.reason("counters_mismatch", || {
                    format!(
                        "session {session} message {ordinal}: received at {recv} us, after the \
                         session ended at {end} us"
                    )
                });
            }
            if head[8] == OPCODE_CLOSE {
                self.close_code = Some(u16::from_le_bytes([head[10], head[11]]));
            }
            self.message(recv, head[8], head[9], payload);
        }
    }

    /// §7.5 / §7.7: count the session as ok, an admission failure or a
    /// session failure. Needs the inbound walk: a server close is judged by
    /// its close code.
    fn classify(&mut self, row: &Row) {
        let timeline = &self.ctx.timeline;
        let outlived_send_end = row
            .end_us
            .is_some_and(|end| i64::try_from(end).is_ok_and(|end| end >= timeline.send_end));
        // §7.7: a normal server close once sending is over is not a failure.
        let closed_normally = row.outcome == Outcome::ClosedByServer
            && outlived_send_end
            && self.close_code == Some(1000);
        let finished = row.outcome == Outcome::Ok || closed_normally;
        // §7.7: a session that never streamed, or began after measure_start,
        // shrank the measured load: an admission failure even when it ended ok.
        let started_in_time = row
            .first_tick
            .is_some_and(|first_tick| first_tick <= timeline.measure_start);
        if finished && started_in_time {
            self.acc.ok_sessions += 1;
        } else {
            self.bad = true;
            self.failed = true;
            if row.first_tick.is_none() || finished {
                self.acc.admission_failures += 1;
            } else {
                self.acc.session_failures += 1;
            }
        }
    }

    fn message(&mut self, recv: u32, opcode: u8, flags: u8, payload: &[u8]) {
        let (session, ordinal) = (self.session, self.ordinal);
        match opcode {
            OPCODE_TEXT if flags & FLAG_TRUNCATED != 0 => {
                self.reason("malformed_message", || {
                    format!("session {session} message {ordinal}: truncated by the recorder")
                });
            }
            OPCODE_TEXT => match serde_json::from_slice::<ServerMessage>(payload) {
                Ok(ServerMessage::Partial(partial)) => self.partial(recv, &partial),
                Ok(ServerMessage::Error(error)) => self.error(recv, &error),
                Err(err) => self.reason("malformed_message", || {
                    format!("session {session} message {ordinal}: {err}")
                }),
            },
            OPCODE_BINARY => self.reason("unexpected_binary", || {
                format!(
                    "session {session} message {ordinal}: binary message of {} bytes",
                    payload.len()
                )
            }),
            OPCODE_CLOSE | OPCODE_PING | OPCODE_PONG => {}
            other => self.reason("format_unknown", || {
                format!("session {session} message {ordinal}: opcode {other}")
            }),
        }
    }

    fn partial(&mut self, recv: u32, partial: &PartialMessage) {
        let (session, ordinal) = (self.session, self.ordinal);
        if let Err(err) = partial.validate() {
            self.reason("invalid_partial", || {
                format!("session {session} message {ordinal}: {err}")
            });
        }
        let (oldest, newest) = (partial.oldest_frame_seq, partial.newest_frame_seq);
        if oldest == 0 || newest < oldest || self.claims_too_much(oldest, newest) {
            return;
        }
        let measured = self.range(recv, oldest, newest, true);
        // Audio that was never sent has no expected value to recompute; the
        // response is already an `unsent_frame`.
        let fingerprint = if newest <= self.frames.len() as u64 {
            let checked = verify_partial_keyed(
                self.ctx.keys,
                session as usize,
                partial,
                self.ctx.expected,
                &mut self.scratch.payload,
            );
            self.mismatches(oldest, newest, &checked.mismatches);
            checked.fingerprint
        } else {
            None
        };
        // §7.7: inference cannot precede the audio it answers.
        let attempted = self
            .frames
            .get((newest - 1) as usize)
            .map_or(u32::MAX, |frame| frame.attempt);
        let witnessed = self.witness(fingerprint, oldest, newest, attempted, recv);
        let Some(window) = self.window.filter(|_| measured) else {
            return;
        };
        let timeline = &self.ctx.timeline;
        let recv_us = i64::from(recv);
        let newest_latency = recv_us - timeline.sched(window.first_tick, newest);
        let oldest_latency = recv_us - timeline.sched(window.first_tick, oldest);
        let second = timeline.second_of(timeline.sched(window.first_tick, newest.min(window.hi)));
        self.acc.responses_measured += 1;
        self.acc.partials_measured += 1;
        self.acc.newest.record(newest_latency);
        self.acc.oldest.record(oldest_latency);
        if let Some(second) = second {
            self.acc.per_second[second].responses += 1;
            self.acc.per_second[second].newest.record(newest_latency);
        }
        self.scratch.measured_recv.push(recv);
        self.acc
            .frames_per_partial
            .record((newest - oldest + 1) as i64);
        self.bad |= newest_latency > self.ctx.bad_latency_us;
        match witnessed {
            None => {}
            Some(Some(inside_us)) => {
                self.acc.witness_matched += 1;
                self.acc
                    .gateway_added
                    .record(newest_latency - i64::from(inside_us));
            }
            Some(None) => {
                self.acc.witness_unmatched += 1;
                self.reason("witness_unmatched", || {
                    format!(
                        "session {session} partial {oldest}..={newest}: no ledger record with \
                         its fingerprint and length, status ok, arrived after the audio was \
                         sent and done before the receive time"
                    )
                });
            }
        }
    }

    fn error(&mut self, recv: u32, error: &ErrorMessage) {
        let (session, ordinal) = (self.session, self.ordinal);
        let (oldest, newest) = (error.oldest_frame_seq, error.newest_frame_seq);
        if oldest == 0 || newest < oldest {
            self.reason("malformed_message", || {
                format!(
                    "session {session} message {ordinal}: error frame with range \
                     {oldest}..={newest}"
                )
            });
            return;
        }
        if self.claims_too_much(oldest, newest) {
            return;
        }
        let measured = self.range(recv, oldest, newest, false);
        // The failed batch may still have reached inference (e.g. a timeout):
        // attribute any such ledger record to this session.
        if self.ctx.ledger.is_some() && newest <= self.frames.len() as u64 {
            let fingerprint = range_fingerprint(
                self.ctx.keys.seed,
                session as usize,
                oldest,
                newest,
                &mut self.scratch.payload,
            );
            self.witness(fingerprint, oldest, newest, 0, recv);
        }
        if let Some(window) = self.window.filter(|_| measured) {
            let timeline = &self.ctx.timeline;
            let second =
                timeline.second_of(timeline.sched(window.first_tick, newest.min(window.hi)));
            self.acc.responses_measured += 1;
            if let Some(second) = second {
                self.acc.per_second[second].responses += 1;
            }
            self.scratch.measured_recv.push(recv);
        }
    }

    /// §7.5: a response claiming more than 30 000 frames is a malformed
    /// message, not a response: it tiles nothing and covers nothing.
    fn claims_too_much(&mut self, oldest: u64, newest: u64) -> bool {
        let (session, ordinal) = (self.session, self.ordinal);
        let too_much = newest - oldest >= MAX_VERIFY_FRAMES;
        if too_much {
            self.reason("malformed_message", || {
                format!(
                    "session {session} message {ordinal}: range {oldest}..={newest} claims more \
                     than {MAX_VERIFY_FRAMES} frames"
                )
            });
        }
        too_much
    }

    /// Continuity, send-completion and coverage for one response range.
    /// Returns whether it covers at least one measured frame.
    fn range(&mut self, recv: u32, oldest: u64, newest: u64, answered: bool) -> bool {
        let session = self.session;
        self.first_recv.get_or_insert(recv);
        // `Continuity` computes `last_newest + 1`; keep a hostile
        // `newest == u64::MAX` from overflowing it.
        if let Some(found) = self.continuity.observe(oldest, newest.min(u64::MAX - 1)) {
            let code = match found.kind {
                MismatchKind::ContinuityGap => Some("continuity_gap"),
                MismatchKind::ContinuityOverlap => Some("continuity_overlap"),
                _ => None,
            };
            if let Some(code) = code {
                self.reason(code, || format!("session {session}: {}", found.detail));
            }
        }

        let sent = self.frames.len() as u64;
        let unsent = newest > sent
            || self.frames[(oldest - 1) as usize..newest as usize]
                .iter()
                .any(|frame| frame.status != STATUS_COMPLETED || frame.done > recv);
        if unsent {
            self.reason("unsent_frame", || {
                format!(
                    "session {session} response {oldest}..={newest} received at {recv} us covers \
                     a frame whose send had not completed ({sent} frames attempted)"
                )
            });
        }

        let Some(window) = self.window else {
            return false;
        };
        let lo = oldest.max(window.lo);
        let hi = newest.min(window.hi);
        if lo > hi {
            return false;
        }
        for seq in lo..=hi {
            let slot = &mut self.scratch.cover[(seq - window.lo) as usize];
            if answered {
                if *slot != ANSWERED {
                    *slot = ANSWERED;
                    let latency = i64::from(recv) - self.ctx.timeline.sched(window.first_tick, seq);
                    self.acc.per_frame.record(latency);
                    self.bad |= latency > self.ctx.bad_frame_us;
                }
            } else if *slot == UNCOVERED {
                *slot = ERRORED;
            }
        }
        true
    }

    fn mismatches(&mut self, oldest: u64, newest: u64, found: &[Mismatch]) {
        let session = self.session;
        let mut seen = [false; 4];
        for mismatch in found {
            let (slot, code) = match mismatch.kind {
                MismatchKind::CpuPasses | MismatchKind::ModelDelayMs => (0, "config_mismatch"),
                MismatchKind::Transcript => (1, "transcript_mismatch"),
                MismatchKind::InvalidRange | MismatchKind::InvalidPartial => (2, "invalid_partial"),
                _ => (3, "stub_mismatch"),
            };
            if !std::mem::replace(&mut seen[slot], true) {
                self.reason(code, || {
                    format!("session {session} partial {oldest}..={newest}: {mismatch}")
                });
            }
        }
    }

    /// Attribute ledger records with this range's fingerprint to the session.
    /// `None` without a ledger; otherwise `Some(None)` when none of them is
    /// `ok`, arrived no earlier than `attempted` (the send attempt of the
    /// range's newest frame) and was done no later than `recv`, both on the
    /// shared monotonic clock and within the clock tolerance; else the time
    /// inside the simulator (`d_done_us`) of the earliest-arriving one that
    /// is (ties: the shorter request).
    fn witness(
        &mut self,
        fingerprint: Option<u64>,
        oldest: u64,
        newest: u64,
        attempted: u32,
        recv: u32,
    ) -> Option<Option<u32>> {
        let ledger = self.ctx.ledger?;
        let Some(fingerprint) = fingerprint else {
            return Some(None);
        };
        let Ok(audio_bytes) =
            u32::try_from((newest - oldest + 1).saturating_mul(FRAME_BYTES as u64))
        else {
            return Some(None);
        };
        let key = (fingerprint, audio_bytes);
        let start = ledger.partition_point(|r| (r.fingerprint, r.audio_bytes) < key);
        let recv_ns = self
            .ctx
            .epoch_ns
            .saturating_add(u64::from(recv) * 1_000)
            .saturating_add(self.ctx.clock_tolerance_ns);
        let attempted_ns = self
            .ctx
            .epoch_ns
            .saturating_add(u64::from(attempted) * 1_000);
        let mut matched = None;
        // Records of one key are sorted by arrival, then by completion.
        for (offset, record) in ledger[start..]
            .iter()
            .take_while(|r| (r.fingerprint, r.audio_bytes) == key)
            .enumerate()
        {
            let after_audio =
                record.arrive_ns.saturating_add(self.ctx.clock_tolerance_ns) >= attempted_ns;
            if matched.is_none() && record.answered && after_audio && record.done_ns <= recv_ns {
                matched = Some(record.d_done_us);
            }
            self.acc
                .assignments
                .push(((start + offset) as u32, self.session));
        }
        Some(matched)
    }

    /// §7.3 (slo v2.4) `U`: the whole seconds a failed session was not
    /// streaming for from start to end. The second starts before its first
    /// tick (or it has none), or ends after its `end_us`. A failed session
    /// that streamed through every second still owes the last one.
    fn unserved_seconds(&mut self, row: &Row) {
        if !self.failed {
            return;
        }
        let measure_start = self.ctx.timeline.measure_start;
        // §7.5 says `end_us` is always set; without one nothing shows the
        // session streamed, so no second counts as served.
        let end = row.end_us.map(|end| i64::try_from(end).unwrap_or(i64::MAX));
        let mut second_start = measure_start;
        let mut any = false;
        for mark in &mut self.scratch.opportunities {
            let second_end = second_start.saturating_add(SECOND_US);
            let began_late = row.first_tick.is_none_or(|tick| second_start < tick);
            let ended_early = end.is_none_or(|end| second_end > end);
            if began_late || ended_early {
                *mark |= IN_U;
                any = true;
            }
            second_start = second_end;
        }
        if !any && let Some(last) = self.scratch.opportunities.last_mut() {
            *last |= IN_U;
        }
    }

    /// §7.3: `|E|`, `|U|` and `|E ∪ U|` for this session; `per_second[k].errors`
    /// counts the union.
    fn count_opportunities(&mut self) {
        for (second, mark) in self.scratch.opportunities.iter().enumerate() {
            self.acc.errored_opportunities += u64::from(mark & IN_E != 0);
            self.acc.unserved_opportunities += u64::from(mark & IN_U != 0);
            if *mark != 0 {
                self.acc.error_opportunities += 1;
                self.acc.per_second[second].errors += 1;
            }
        }
    }

    /// Classify every measured frame (§7.1) and mark errored opportunities.
    fn frame_outcomes(&mut self, alive: bool) {
        let Some(window) = self.window else {
            return;
        };
        let session = self.session;
        let timeline = &self.ctx.timeline;
        let mut errored_any = false;
        let mut first_lost = None;
        let mut lost = 0_u64;
        for (index, state) in self.scratch.cover.iter().enumerate() {
            let seq = window.lo + index as u64;
            match *state {
                ANSWERED => self.acc.frames_answered += 1,
                ERRORED => {
                    self.acc.frames_errored += 1;
                    errored_any = true;
                    // §7.3 `E`: whole seconds only; a second is marked once.
                    if let Some(second) = timeline.second_of(timeline.sched(window.first_tick, seq))
                    {
                        self.scratch.opportunities[second] |= IN_E;
                    }
                }
                _ => {
                    let completed = self
                        .frames
                        .get((seq - 1) as usize)
                        .is_some_and(|frame| frame.status == STATUS_COMPLETED);
                    if completed && alive {
                        lost += 1;
                        first_lost.get_or_insert(seq);
                    } else {
                        self.acc.frames_unoffered += 1;
                    }
                }
            }
        }
        self.acc.frames_measured += self.scratch.cover.len() as u64;
        self.acc.frames_lost += lost;
        self.bad |= lost > 0 || errored_any;
        if let Some(first) = first_lost {
            let at = (1, u64::from(session), u64::MAX);
            self.acc.reasons.add("lost_audio", lost, at, || {
                format!(
                    "session {session}: {lost} measured frames sent but never covered, \
                     first is frame {first}"
                )
            });
        }
    }
}

impl Walk<'_, '_> {
    /// §7.6 per-session experience metrics, once the session is walked.
    fn experience(&mut self, row: &Row) {
        let recv = &mut self.scratch.measured_recv;
        recv.sort_unstable();
        let longest = recv
            .windows(2)
            .map(|pair| {
                let gap = i64::from(pair[1]) - i64::from(pair[0]);
                self.acc.inter_partial.record(gap);
                gap
            })
            .max();
        if let Some(longest) = longest {
            self.acc.max_gap.record(longest);
        }
        if let (Some(first_recv), Some(first_tick)) = (self.first_recv, row.first_tick) {
            self.acc
                .first_partial
                .record(i64::from(first_recv) - first_tick);
        }
        self.acc.bad_sessions += u64::from(self.bad);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn timeline() -> Timeline {
        Timeline {
            measure_start: 1_000_000,
            measure_end: 3_000_000,
            send_end: 4_000_000,
            attempt_limit: 5_000_000,
            interval: 20_000,
            whole_secs: 2,
        }
    }

    #[test]
    fn reference_plan_measures_frames_46_to_145() {
        let t = timeline();
        assert_eq!(t.measured_range(100_000), Some((46, 145)));
        assert_eq!(t.frames_before(100_000, t.send_end), 195);
        assert_eq!(t.sched(100_000, 1), 100_000);
        assert_eq!(t.sched(100_000, 195), 3_980_000);
    }

    #[test]
    fn measure_window_is_half_open_to_the_microsecond() {
        let t = timeline();
        // Frame 46 at measure_start - 1 is out; frame 146 at measure_end - 1 is in.
        assert_eq!(t.sched(99_999, 46), 999_999);
        assert_eq!(t.sched(99_999, 146), 2_999_999);
        assert_eq!(t.measured_range(99_999), Some((47, 146)));
        // Frame 46 exactly at measure_start is in; frame 146 exactly at measure_end is out.
        assert_eq!(t.measured_range(100_000), Some((46, 145)));
        // One microsecond later nothing changes: 46 at start + 1, 146 at end + 1.
        assert_eq!(t.measured_range(100_001), Some((46, 145)));
    }

    #[test]
    fn sessions_starting_late_or_never_have_no_or_fewer_measured_frames() {
        let t = timeline();
        assert_eq!(t.measured_range(3_000_000), None);
        assert_eq!(t.measured_range(2_999_999), Some((1, 1)));
        assert_eq!(t.measured_range(1_500_000), Some((1, 75)));
        assert_eq!(t.frames_before(4_000_000, t.send_end), 0);
        // Hostile frame numbers must not overflow the schedule arithmetic.
        assert!(t.sched(100_000, u64::MAX) > 0);
        assert_eq!(t.sched(100_000, 0), 100_000);
    }

    #[test]
    fn reason_detail_comes_from_the_smallest_position_in_any_merge_order() {
        let mut a = Reasons::default();
        a.add("continuity_gap", 2, (1, 7, 3), || "seven".to_string());
        let mut b = Reasons::default();
        b.add("continuity_gap", 1, (1, 2, 9), || "two".to_string());
        b.add("harness_lag", 1, (0, 0, 0), || "lag".to_string());
        let mut ab = a.clone();
        ab.merge(b.clone());
        let mut ba = b;
        ba.merge(a);
        assert_eq!(ab.sorted(), ba.sorted());
        assert_eq!(
            ab.sorted(),
            vec![
                ("fail", "continuity_gap", 3, "two"),
                ("invalid", "harness_lag", 1, "lag"),
            ]
        );
        assert!(ab.has_class("invalid") && ab.has_class("fail") && !ab.has_class("note"));
    }
}

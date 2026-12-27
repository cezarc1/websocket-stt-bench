//! The run plan: every time on the recorder's timeline, derived from the CLI
//! arguments alone so the judge can recompute it
//! (`docs/HARNESS_ARTIFACT_CONTRACT.md` §4).

use anyhow::{bail, ensure};
use serde::Serialize;

use crate::protocol::{FRAME_BYTES, FRAME_INTERVAL};

pub const FRAME_INTERVAL_US: u64 = FRAME_INTERVAL.as_micros() as u64;

/// In-memory and on-disk size of one frame record (§4.3).
pub const FRAME_RECORD_BYTES: u64 = 12;
/// Fixed part of an inbound record (§4.4): session, recv, opcode, flags,
/// close code, length.
pub const INBOUND_HEADER_BYTES: u64 = 16;

/// Inbound arena budget. A partial is ~350 bytes and arrives once a second,
/// so 1 KiB per second of session lifetime leaves ~3x headroom before the
/// arena has to grow (which is counted in `buffer_regrowths`, not fatal).
pub const INBOUND_BYTES_PER_SEC: u64 = 1_024;
pub const INBOUND_BASE_BYTES: u64 = 4_096;
pub const INBOUND_RECORDS_PER_SEC: u64 = 2;
pub const INBOUND_BASE_RECORDS: u64 = 16;
/// Inbound cap (contract §7.7): a session may receive at most
/// `max(INBOUND_CAP_MIN_MESSAGES, INBOUND_CAP_MESSAGES_PER_50_TICKS x planned
/// ticks / 50)` messages (eight per protocol flush, which sends one) and
/// `INBOUND_CAP_PAYLOAD_BYTES` of stored payload.
pub const INBOUND_CAP_MIN_MESSAGES: u64 = 4_096;
pub const INBOUND_CAP_MESSAGES_PER_50_TICKS: u64 = 8;
pub const INBOUND_CAP_PAYLOAD_BYTES: u64 = 8 * 1_024 * 1_024;

/// The most one session may receive before it is ended as
/// `inbound_overflow`. Serializes as the `limits` object of `run.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct InboundLimits {
    pub inbound_max_messages: u64,
    /// Stored payload bytes: the sum of the records' `len` (each message is
    /// already cut at 65 536 bytes).
    pub inbound_max_payload_bytes: u64,
}

/// Per-session memory outside the record buffers that the budget check
/// charges: task future, tungstenite write buffer, socket bookkeeping.
pub const SESSION_OVERHEAD_BYTES: u64 = 16 * 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanArgs {
    pub sessions: u32,
    pub ramp_us: u64,
    pub spread_us: u64,
    pub warmup_us: u64,
    pub measure_us: u64,
    pub margin_us: u64,
    pub drain_us: u64,
}

/// Serializes as the `plan` object of `run.json`, in contract order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub sessions: u32,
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

impl Plan {
    pub fn new(args: PlanArgs) -> anyhow::Result<Self> {
        ensure!(args.sessions > 0, "--sessions must be at least 1");
        let sum = |parts: &[u64]| {
            parts
                .iter()
                .try_fold(0_u64, |acc, &part| acc.checked_add(part))
        };
        let Some(measure_start_us) = sum(&[args.ramp_us, args.spread_us, args.warmup_us]) else {
            bail!("plan timeline overflows");
        };
        let Some(measure_end_us) = sum(&[measure_start_us, args.measure_us]) else {
            bail!("plan timeline overflows");
        };
        let Some(send_end_us) = sum(&[measure_end_us, args.margin_us]) else {
            bail!("plan timeline overflows");
        };
        ensure!(
            sum(&[send_end_us, args.drain_us]).is_some(),
            "plan timeline overflows"
        );
        Ok(Self {
            sessions: args.sessions,
            ramp_us: args.ramp_us,
            spread_us: args.spread_us,
            warmup_us: args.warmup_us,
            measure_us: args.measure_us,
            margin_us: args.margin_us,
            drain_us: args.drain_us,
            measure_start_us,
            measure_end_us,
            send_end_us,
            frame_interval_us: FRAME_INTERVAL_US,
            frame_bytes: FRAME_BYTES as u64,
        })
    }

    /// When session `session` starts connecting: its share of the ramp plus
    /// its share of the spread, like the legacy loadgen.
    pub fn planned_start_us(&self, session: u32) -> u64 {
        let scale = |total: u64| {
            (u128::from(total) * u128::from(session) / u128::from(self.sessions.max(1))) as u64
        };
        scale(self.ramp_us) + scale(self.spread_us)
    }

    /// When the drain window ends and the recorder sends Close.
    pub fn drain_end_us(&self) -> u64 {
        self.send_end_us + self.drain_us
    }

    /// Scheduled send time of frame `seq` (1-based) for a session whose first
    /// tick was `first_tick_us`.
    pub fn sched_us(&self, first_tick_us: u64, seq: u64) -> u64 {
        first_tick_us + (seq - 1) * self.frame_interval_us
    }

    /// Number of frames a session with this first tick sends if it stays
    /// alive: every tick strictly before `send_end`.
    pub fn frames_for_first_tick(&self, first_tick_us: u64) -> u64 {
        self.send_end_us
            .saturating_sub(first_tick_us)
            .div_ceil(self.frame_interval_us)
    }

    /// Upper bound on a session's frame count: its first tick cannot precede
    /// its planned start.
    pub fn max_frames(&self, session: u32) -> u64 {
        self.frames_for_first_tick(self.planned_start_us(session))
    }

    /// The inbound cap, the same for every session of the run so that
    /// `run.json` can state it once. "Planned ticks" is the most any session
    /// can send: one that starts at time zero.
    pub fn inbound_limits(&self) -> InboundLimits {
        let planned_ticks = self.frames_for_first_tick(0);
        InboundLimits {
            inbound_max_messages: INBOUND_CAP_MIN_MESSAGES
                .max(planned_ticks.saturating_mul(INBOUND_CAP_MESSAGES_PER_50_TICKS) / 50),
            inbound_max_payload_bytes: INBOUND_CAP_PAYLOAD_BYTES,
        }
    }

    fn lifetime_secs(&self, session: u32) -> u64 {
        self.drain_end_us()
            .saturating_sub(self.planned_start_us(session))
            .div_ceil(1_000_000)
            + 2
    }

    pub fn inbound_arena_bytes(&self, session: u32) -> u64 {
        INBOUND_BASE_BYTES + self.lifetime_secs(session) * INBOUND_BYTES_PER_SEC
    }

    pub fn inbound_index_records(&self, session: u32) -> u64 {
        INBOUND_BASE_RECORDS + self.lifetime_secs(session) * INBOUND_RECORDS_PER_SEC
    }

    /// Bytes preallocated (and pre-faulted) for the whole run, plus the
    /// per-session read buffer and fixed overhead. This is what an honest
    /// gateway costs. A session that is flooded grows its arena past this,
    /// up to [`Plan::inbound_limits`] (8 MiB of payload plus 24 bytes per
    /// message, at most doubled by `Vec` growth), and is then ended.
    pub fn buffer_bytes(&self, read_buffer_bytes: u64) -> u64 {
        (0..self.sessions)
            .map(|session| {
                self.max_frames(session) * FRAME_RECORD_BYTES
                    + self.inbound_arena_bytes(session)
                    + self.inbound_index_records(session) * 8
                    + read_buffer_bytes
                    + SESSION_OVERHEAD_BYTES
            })
            .fold(0_u64, u64::saturating_add)
    }

    pub fn check_memory_budget(
        &self,
        read_buffer_bytes: u64,
        budget_mb: u64,
    ) -> anyhow::Result<u64> {
        let needed = self.buffer_bytes(read_buffer_bytes);
        let budget = budget_mb.saturating_mul(1_024 * 1_024);
        ensure!(
            needed <= budget,
            "plan needs {needed} bytes of recording buffers ({} MiB) but --memory-budget-mb is {budget_mb}",
            needed.div_ceil(1_024 * 1_024)
        );
        Ok(needed)
    }

    /// Artifact times are `u32` microseconds, so the latest moment any
    /// session can still be running must fit.
    pub fn check_fits_u32(&self, session_deadline_us: u64) -> anyhow::Result<()> {
        ensure!(
            session_deadline_us < u64::from(u32::MAX),
            "run would last {session_deadline_us} us; artifact timestamps are u32 microseconds (max ~71 minutes)"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_plan() -> Plan {
        // Contract §8: 2 sessions, warmup 1 s, measure 2 s, margin 1 s, drain 1 s.
        Plan::new(PlanArgs {
            sessions: 2,
            ramp_us: 0,
            spread_us: 0,
            warmup_us: 1_000_000,
            measure_us: 2_000_000,
            margin_us: 1_000_000,
            drain_us: 1_000_000,
        })
        .unwrap()
    }

    #[test]
    fn timeline_matches_the_contract_reference_attempt() {
        let plan = reference_plan();
        assert_eq!(plan.measure_start_us, 1_000_000);
        assert_eq!(plan.measure_end_us, 3_000_000);
        assert_eq!(plan.send_end_us, 4_000_000);
        assert_eq!(plan.drain_end_us(), 5_000_000);
        assert_eq!(plan.frame_interval_us, 20_000);
        assert_eq!(plan.frame_bytes, 640);
        // first_tick 100 000: frames 1..=195, ticks at 0.1 s ... 3.98 s.
        assert_eq!(plan.frames_for_first_tick(100_000), 195);
        assert_eq!(plan.sched_us(100_000, 1), 100_000);
        assert_eq!(plan.sched_us(100_000, 195), 3_980_000);
        assert!(plan.sched_us(100_000, 196) >= plan.send_end_us);
    }

    #[test]
    fn ticks_strictly_before_send_end_are_counted() {
        let plan = reference_plan();
        // A tick landing exactly on send_end is not sent.
        assert_eq!(plan.frames_for_first_tick(0), 200);
        assert_eq!(plan.frames_for_first_tick(1), 200);
        assert_eq!(plan.frames_for_first_tick(19_999), 200);
        assert_eq!(plan.frames_for_first_tick(20_000), 199);
        assert_eq!(plan.frames_for_first_tick(3_999_999), 1);
        assert_eq!(plan.frames_for_first_tick(4_000_000), 0);
        assert_eq!(plan.frames_for_first_tick(9_000_000), 0);
    }

    #[test]
    fn ramp_and_spread_stagger_planned_starts() {
        let plan = Plan::new(PlanArgs {
            sessions: 4,
            ramp_us: 2_000_000,
            spread_us: 20_000,
            warmup_us: 500_000,
            measure_us: 1_000_000,
            margin_us: 0,
            drain_us: 0,
        })
        .unwrap();
        assert_eq!(plan.measure_start_us, 2_520_000);
        let starts: Vec<u64> = (0..4).map(|s| plan.planned_start_us(s)).collect();
        assert_eq!(starts, [0, 505_000, 1_010_000, 1_515_000]);
        // Later sessions have less time, so fewer frames to hold.
        assert!(plan.max_frames(3) < plan.max_frames(0));
        assert_eq!(plan.max_frames(0), 176);
    }

    #[test]
    fn inbound_cap_follows_the_contract_formula() {
        // 4 s of sending is 200 ticks: 8 x 200 / 50 = 32, so the floor rules.
        let limits = reference_plan().inbound_limits();
        assert_eq!(limits.inbound_max_messages, 4_096);
        assert_eq!(limits.inbound_max_payload_bytes, 8 * 1_024 * 1_024);
        // 60 min of sending is 180 000 ticks: 8 x 180 000 / 50 = 28 800.
        let long = Plan::new(PlanArgs {
            sessions: 5,
            ramp_us: 60_000_000,
            spread_us: 0,
            warmup_us: 0,
            measure_us: 3_540_000_000,
            margin_us: 0,
            drain_us: 0,
        })
        .unwrap();
        assert_eq!(long.inbound_limits().inbound_max_messages, 28_800);
        // The boundary: 25 600 ticks is exactly 4 096; one more 50 adds 8.
        let at = |send_secs: u64| {
            Plan::new(PlanArgs {
                sessions: 1,
                ramp_us: 0,
                spread_us: 0,
                warmup_us: 0,
                measure_us: send_secs * 1_000_000,
                margin_us: 0,
                drain_us: 0,
            })
            .unwrap()
            .inbound_limits()
            .inbound_max_messages
        };
        assert_eq!(at(512), 4_096);
        assert_eq!(at(513), 4_104);
    }

    #[test]
    fn rejects_empty_and_overflowing_plans() {
        let args = PlanArgs {
            sessions: 0,
            ramp_us: 0,
            spread_us: 0,
            warmup_us: 0,
            measure_us: 1,
            margin_us: 0,
            drain_us: 0,
        };
        assert!(Plan::new(args).is_err());
        assert!(
            Plan::new(PlanArgs {
                sessions: 1,
                measure_us: u64::MAX,
                margin_us: 1,
                ..args
            })
            .is_err()
        );
        let plan = reference_plan();
        assert!(plan.check_fits_u32(5_000_000).is_ok());
        assert!(plan.check_fits_u32(u64::from(u32::MAX)).is_err());
    }

    #[test]
    fn memory_budget_rejects_plans_that_do_not_fit() {
        let plan = Plan::new(PlanArgs {
            sessions: 8_000,
            ramp_us: 0,
            spread_us: 0,
            warmup_us: 15_000_000,
            measure_us: 90_000_000,
            margin_us: 5_000_000,
            drain_us: 5_000_000,
        })
        .unwrap();
        let needed = plan.buffer_bytes(4_096);
        // 5 500 frames x 12 bytes + ~122 KiB of inbound arena per session.
        let per_session = needed / 8_000;
        assert!(
            (180_000..260_000).contains(&per_session),
            "per session {per_session}"
        );
        assert_eq!(plan.check_memory_budget(4_096, 3_072).unwrap(), needed);
        let error = plan.check_memory_budget(4_096, 1_024).unwrap_err();
        assert!(error.to_string().contains("--memory-budget-mb"), "{error}");
        // The boundary is inclusive.
        let exact_mb = needed.div_ceil(1_024 * 1_024);
        assert!(plan.check_memory_budget(4_096, exact_mb).is_ok());
        assert!(plan.check_memory_budget(4_096, exact_mb - 1).is_err());
    }
}

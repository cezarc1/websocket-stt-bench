//! Orchestrates one recorded attempt: preallocate, run every session, join
//! them all, then seal the directory.
//!
//! # Being stopped (contract §7.7)
//!
//! [`record_until`] takes a `stop` future (SIGTERM/SIGINT in the binary).
//! When it resolves, every session task still running is aborted and what
//! was recorded so far is written with `run.json` `"completed": false` and
//! no `LOADGEN_MANIFEST.json`; sessions that had not finished get the
//! outcome `interrupted`. Getting a task's buffers back after an abort costs
//! the hot path nothing: each task owns its record through a [`Salvage`]
//! guard whose `Drop` (which runs only when the task is aborted or unwinds)
//! parks the record in a per-session slot.
//!
//! A panic is different: see the "Panics" section of [`super::session`]. In
//! the release profile it aborts the process and nothing is written.

use std::{
    collections::BTreeMap,
    future::Future,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Context, ensure};

use super::{
    artifact::{Counters, EpochJson, RecorderInfo, RunHeader, seal},
    clock::{ClockSampler, Epoch, ProcessUsage, process_usage, realtime_ns},
    payload::mix64,
    plan::Plan,
    session::{Outcome, SessionContext, SessionRecord, Timeouts, run_session},
};

#[derive(Clone)]
pub struct RunConfig {
    pub url: String,
    pub plan: Plan,
    pub workload_seed: u64,
    pub connect_timeout: Duration,
    pub send_timeout: Duration,
    pub close_grace: Duration,
    /// Extra time a session may live past the planned end of its drain
    /// before it is cut off as `session_timeout`.
    pub session_grace: Duration,
    pub read_buffer_bytes: usize,
    pub tcp_nodelay: bool,
    pub memory_budget_mb: u64,
    pub out_dir: PathBuf,
    pub attempt_id: String,
    /// Every CLI argument, copied verbatim into `run.json`.
    pub args: serde_json::Value,
    #[cfg(test)]
    pub hooks: super::session::TestHooks,
}

#[derive(Debug)]
pub struct RunSummary {
    pub attempt_dir: PathBuf,
    pub sessions: u32,
    pub outcomes: BTreeMap<&'static str, u32>,
    pub counters: Counters,
    pub process: ProcessUsage,
    pub buffer_bytes: u64,
    pub elapsed: Duration,
    /// Why the run was stopped early (the `stop` future's value). `Some`
    /// means the directory is NOT sealed: `completed` false, no manifest.
    pub stopped_by: Option<&'static str>,
}

impl RunSummary {
    pub fn ok_sessions(&self) -> u32 {
        self.outcomes.get("ok").copied().unwrap_or(0)
    }

    /// The one-line human summary printed to stderr.
    pub fn line(&self) -> String {
        let failures: Vec<String> = self
            .outcomes
            .iter()
            .filter(|(name, _)| **name != "ok")
            .map(|(name, count)| format!("{name}={count}"))
            .collect();
        let state = match self.stopped_by {
            None => "sealed".to_owned(),
            Some(reason) => {
                format!("NOT SEALED (stopped by {reason}, completed=false, no manifest)")
            }
        };
        format!(
            "stt-record: {state} {} sessions={} ok={} [{}] frames={} inbound={} ({} bytes) regrowths={} truncated={} cpu_user={:.2}s cpu_sys={:.2}s peak_rss={}MiB buffers={}MiB elapsed={:.1}s",
            self.attempt_dir.display(),
            self.sessions,
            self.ok_sessions(),
            if failures.is_empty() {
                "no failures".to_owned()
            } else {
                failures.join(" ")
            },
            self.counters.frames_recorded,
            self.counters.inbound_records,
            self.counters.inbound_bytes,
            self.counters.buffer_regrowths,
            self.counters.truncated_messages,
            self.process.cpu_user_us as f64 / 1e6,
            self.process.cpu_system_us as f64 / 1e6,
            self.process.peak_rss_bytes / (1 << 20),
            self.buffer_bytes / (1 << 20),
            self.elapsed.as_secs_f64(),
        )
    }
}

/// Git revision of the recorder: `STT_GIT_SHA` at build time, else `GIT_SHA`
/// in the environment at run time, else `"unknown"`.
pub fn git_sha() -> String {
    option_env!("STT_GIT_SHA")
        .map(str::to_owned)
        .or_else(|| std::env::var("GIT_SHA").ok())
        .filter(|sha| !sha.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Parses a `u64` given as decimal or `0x` hex (underscores allowed).
pub fn parse_seed(text: &str) -> Result<u64, String> {
    let cleaned = text.trim().replace('_', "");
    let parsed = match cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => cleaned.parse(),
    };
    parsed.map_err(|error| format!("invalid u64 `{text}`: {error}"))
}

/// `<label>-<sessions>-<UTC yyyymmddThhmmssZ>-<6 hex>` (contract §2).
pub fn default_attempt_id(label: &str, sessions: u32) -> String {
    let now_ns = realtime_ns();
    let nonce = mix64(now_ns ^ (u64::from(std::process::id()) << 32)) & 0x00FF_FFFF;
    format!(
        "{label}-{sessions}-{}-{nonce:06x}",
        utc_stamp(now_ns / 1_000_000_000)
    )
}

/// `yyyymmddThhmmssZ` for seconds since the Unix epoch (proleptic Gregorian).
fn utc_stamp(unix_secs: u64) -> String {
    let days = unix_secs / 86_400;
    let secs = unix_secs % 86_400;
    // Days-to-civil, Howard Hinnant's algorithm, for dates from 1970 on.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        secs / 3_600,
        secs % 3_600 / 60,
        secs % 60
    )
}

fn attempt_dir(out_dir: &Path, attempt_id: &str) -> anyhow::Result<PathBuf> {
    let mut components = Path::new(attempt_id).components();
    ensure!(
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none(),
        "--attempt-id must be a single directory name, got {attempt_id:?}"
    );
    Ok(out_dir.join(attempt_id))
}

/// Where an aborted or unwinding session task leaves its record.
type Slot = Arc<Mutex<Option<SessionRecord>>>;

/// Owns a session's record for the life of its task. Dropped normally it
/// does nothing (the task has taken the record out and returned it). Dropped
/// because the task was aborted or is unwinding, it closes the record and
/// parks it in `slot`. The mutex is per session and is locked only here and
/// by the joiner afterwards, never while the session runs.
struct Salvage {
    rec: Option<SessionRecord>,
    slot: Slot,
    epoch: Epoch,
}

impl Drop for Salvage {
    fn drop(&mut self) {
        let Some(mut rec) = self.rec.take() else {
            return;
        };
        let now = self.epoch.now_us();
        if std::thread::panicking() {
            rec.cut_short(now, Outcome::TaskPanic, "session task panicked");
        } else {
            rec.cut_short(
                now,
                Outcome::Interrupted,
                "recorder stopped before the session ended",
            );
        }
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(rec);
    }
}

/// Runs the plan and seals the attempt directory. `Ok` means the artifact
/// was sealed, whatever happened to individual sessions.
pub async fn record(config: RunConfig) -> anyhow::Result<RunSummary> {
    record_until(config, std::future::pending()).await
}

/// [`record`], but stops early when `stop` resolves (to a short reason such
/// as `"SIGTERM"`). `Ok` with `stopped_by: None` means the artifact was
/// sealed. `Ok` with `stopped_by: Some(..)` means the run was stopped and
/// the directory holds what was recorded, marked incomplete and unsealed.
pub async fn record_until(
    config: RunConfig,
    stop: impl Future<Output = &'static str>,
) -> anyhow::Result<RunSummary> {
    let plan = config.plan;
    let session_deadline_us = plan.drain_end_us().saturating_add(
        u64::try_from((config.close_grace + config.session_grace).as_micros()).unwrap_or(u64::MAX),
    );
    plan.check_fits_u32(session_deadline_us)?;
    let buffer_bytes =
        plan.check_memory_budget(config.read_buffer_bytes as u64, config.memory_budget_mb)?;
    let limits = plan.inbound_limits();
    #[cfg(test)]
    let limits = config.hooks.inbound_limits.unwrap_or(limits);

    // Refuse to reuse an attempt directory: `create_dir` fails if it exists.
    let dir = attempt_dir(&config.out_dir, &config.attempt_id)?;
    std::fs::create_dir_all(&config.out_dir)
        .with_context(|| format!("create output directory {:?}", config.out_dir))?;
    std::fs::create_dir(&dir).with_context(|| {
        format!("create attempt directory {dir:?} (attempts are never overwritten)")
    })?;

    // All recording memory is allocated and touched before the clock starts,
    // which is why this is collected instead of chained into the spawn loop.
    #[expect(clippy::needless_collect)]
    let records: Vec<(SessionRecord, Slot)> = (0..plan.sessions)
        .map(|session| {
            #[cfg_attr(not(test), expect(unused_mut))]
            let mut rec = SessionRecord::preallocate_with(&plan, session, limits);
            #[cfg(test)]
            if config.hooks.inbound_limits.is_some() {
                rec.inbound.preallocate_to_limits();
            }
            (rec, Slot::default())
        })
        .collect();

    let epoch = Epoch::capture();
    let sampler = ClockSampler::spawn(epoch, session_deadline_us / 1_000_000)
        .context("spawn clock sampler thread")?;
    let ctx = Arc::new(SessionContext {
        url: config.url.clone(),
        plan,
        epoch,
        workload_seed: config.workload_seed,
        timeouts: Timeouts {
            connect: config.connect_timeout,
            send: config.send_timeout,
            close_grace: config.close_grace,
            session_deadline_us,
        },
        read_buffer_bytes: config.read_buffer_bytes,
        tcp_nodelay: config.tcp_nodelay,
        #[cfg(test)]
        hooks: config.hooks,
    });

    let tasks: Vec<_> = records
        .into_iter()
        .map(|(rec, slot)| {
            let ctx = Arc::clone(&ctx);
            let mut guard = Salvage {
                rec: Some(rec),
                slot: Arc::clone(&slot),
                epoch,
            };
            let task = tokio::spawn(async move {
                if let Some(rec) = guard.rec.as_mut() {
                    run_session(&ctx, rec).await;
                }
                guard.rec.take()
            });
            (task, slot)
        })
        .collect();

    // Join every task before reading anything, in id order. If `stop`
    // resolves first, abort whatever is still running and keep joining: an
    // aborted task drops its future at its current await point and its
    // `Salvage` guard hands the record over.
    let mut stopped_by = None;
    let mut sessions = Vec::with_capacity(tasks.len());
    {
        tokio::pin!(stop);
        let aborts: Vec<_> = tasks.iter().map(|(task, _)| task.abort_handle()).collect();
        for (session, (mut task, slot)) in (0..plan.sessions).zip(tasks) {
            let joined = if stopped_by.is_some() {
                task.await
            } else {
                tokio::select! {
                    biased;
                    joined = &mut task => joined,
                    reason = &mut stop => {
                        stopped_by = Some(reason);
                        for abort in &aborts {
                            abort.abort();
                        }
                        task.await
                    }
                }
            };
            let salvaged = || slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            let rec = match joined {
                Ok(rec) => rec.or_else(salvaged),
                Err(_join_error) => salvaged(),
            };
            // `run_session` catches panics itself and `Salvage` covers the
            // rest, so a record can only be missing if the task died without
            // dropping its future; the session still gets its line.
            sessions.push(rec.unwrap_or_else(|| {
                let mut rec =
                    SessionRecord::without_buffers(session, plan.planned_start_us(session));
                rec.cut_short(epoch.now_us(), Outcome::TaskPanic, "session task lost");
                rec
            }));
        }
    }
    let elapsed = Duration::from_micros(u64::from(epoch.now_us()));
    let clock_pairs = sampler.finish();
    let process = process_usage();

    let mut outcomes = BTreeMap::new();
    for session in &sessions {
        *outcomes.entry(session.outcome.as_str()).or_insert(0_u32) += 1;
    }
    let header = RunHeader {
        attempt_id: config.attempt_id,
        recorder: RecorderInfo {
            git_sha: git_sha(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            tokio_workers: tokio::runtime::Handle::current().metrics().num_workers(),
        },
        args: config.args,
        url: config.url,
        workload_seed: config.workload_seed,
        plan,
        epoch: EpochJson {
            monotonic_ns: epoch.monotonic_ns,
            realtime_ns: epoch.realtime_ns,
            read_uncertainty_ns: epoch.bracket_ns,
        },
        clock_pairs,
        process,
        limits,
        completed: stopped_by.is_none(),
    };
    let (counters, _files) = seal(&dir, header, &sessions)?;
    Ok(RunSummary {
        attempt_dir: dir,
        sessions: plan.sessions,
        outcomes,
        counters,
        process,
        buffer_bytes,
        elapsed,
        stopped_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_parse_as_decimal_or_hex() {
        assert_eq!(parse_seed("0"), Ok(0));
        assert_eq!(parse_seed("18446744073709551615"), Ok(u64::MAX));
        assert_eq!(parse_seed("0xC0FFEE"), Ok(0xC0_FFEE));
        assert_eq!(
            parse_seed("0X00c0_ffee_d00d_f00d"),
            Ok(0x00C0_FFEE_D00D_F00D)
        );
        assert!(parse_seed("0x").is_err());
        assert!(parse_seed("-1").is_err());
        assert!(parse_seed("0x1_0000_0000_0000_0000").is_err());
    }

    #[test]
    fn utc_stamp_handles_leap_years_and_epoch() {
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(951_782_400), "20000229T000000Z");
        assert_eq!(utc_stamp(1_709_251_199), "20240229T235959Z");
        assert_eq!(utc_stamp(1_797_292_800), "20261215T000000Z");
    }

    #[test]
    fn default_attempt_id_follows_the_contract_pattern() {
        let id = default_attempt_id("rust-axum", 4_400);
        let parts: Vec<&str> = id.rsplitn(3, '-').collect();
        assert_eq!(parts[0].len(), 6);
        assert!(parts[0].bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(parts[1].len(), 16);
        assert!(parts[1].ends_with('Z'));
        assert_eq!(parts[2], "rust-axum-4400");
    }

    #[test]
    fn attempt_id_must_be_one_path_component() {
        let out = Path::new("/tmp/out");
        assert_eq!(attempt_dir(out, "a-1").unwrap(), out.join("a-1"));
        for bad in ["", ".", "..", "a/b", "/abs", "../up"] {
            assert!(attempt_dir(out, bad).is_err(), "{bad:?}");
        }
    }
}

//! Gateway-facing listener: `/health` and `/infer`, plus the state both
//! listeners share.

use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::Serialize;
use stt_stub::{
    compute_stub_keyed, fingerprint64,
    ledger::{Header, Record, STATUS_OK, STATUS_REJECTED},
};
use tokio::{sync::Semaphore, task, time::sleep};
use tracing::warn;

use crate::{
    clock,
    delay::{self, DelayParams},
    ledger::{Ledger, blank_record, delta_us},
};

pub const CPU_PASSES_HEADER: &str = "x-cpu-passes";

#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub default_cpu_passes: u32,
    pub delay: DelayParams,
    /// Max concurrent inference requests; beyond this, requests queue. Models
    /// a single GPU's stream cap.
    pub max_concurrent: usize,
    pub ledger_capacity: usize,
}

pub struct Shared {
    pub config: Config,
    concurrency_sem: Semaphore,
    /// Per-attempt transcript key. 0 (startup default) is the legacy mapping.
    /// Never logged, never returned by any endpoint.
    run_secret: AtomicU64,
    delay_seed: AtomicU64,
    /// Requests inside the `/infer` handler: queued for a permit or admitted.
    inflight: AtomicUsize,
    ledger: Mutex<Ledger>,
}

pub type AppState = Arc<Shared>;

impl Shared {
    #[must_use]
    pub fn new(config: Config) -> AppState {
        Arc::new(Self {
            config,
            concurrency_sem: Semaphore::new(config.max_concurrent),
            run_secret: AtomicU64::new(0),
            delay_seed: AtomicU64::new(0),
            inflight: AtomicUsize::new(0),
            ledger: Mutex::new(Ledger::new(config.ledger_capacity)),
        })
    }

    /// The ledger is plain data, so a panic while it was held cannot leave it
    /// in a state worth refusing to read.
    pub fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn inflight(&self) -> usize {
        self.inflight.load(Ordering::Relaxed)
    }

    /// Start a new attempt. The secret and seed are stored before the epoch
    /// clock is read, and a request reads its arrival clock before it loads
    /// them, so every request recorded in the new epoch used the new values.
    pub fn set_epoch(&self, attempt_id: String, run_secret: u64, delay_seed: u64) -> Header {
        let mut ledger = self.ledger();
        self.run_secret.store(run_secret, Ordering::SeqCst);
        self.delay_seed.store(delay_seed, Ordering::SeqCst);
        ledger.reset(attempt_id);
        ledger.header()
    }
}

/// Drop guard that owns one request's ledger record.
///
/// Created when the handler starts (body fully received) and dropped when the
/// handler future ends for any reason, so exactly one record is pushed per
/// request: on normal completion, on rejection, and when axum/hyper drops the
/// future because the client reset the stream or closed the connection. A
/// record nobody marked finished is pushed as abandoned, stamped with the
/// drop time.
struct Witness<'a> {
    shared: &'a Shared,
    arrive_ns: u64,
    record: Record,
}

impl<'a> Witness<'a> {
    fn arrive(shared: &'a Shared, arrive_ns: u64, audio_bytes: usize, cpu_passes: u32) -> Self {
        shared.inflight.fetch_add(1, Ordering::Relaxed);
        Self {
            shared,
            arrive_ns,
            record: blank_record(audio_bytes, cpu_passes),
        }
    }

    fn since_arrival(&self, at_ns: u64) -> u32 {
        delta_us(self.arrive_ns, at_ns)
    }

    /// Mark the request finished with `status`, now.
    fn finish(&mut self, status: u8) {
        self.record.d_done_us = self.since_arrival(clock::monotonic_ns());
        self.record.status = status;
    }
}

impl Drop for Witness<'_> {
    fn drop(&mut self) {
        if self.record.status != STATUS_OK && self.record.status != STATUS_REJECTED {
            // Still `STATUS_ABANDONED` from `blank_record`.
            self.record.d_done_us = self.since_arrival(clock::monotonic_ns());
        }
        self.shared.inflight.fetch_sub(1, Ordering::Relaxed);
        self.shared.ledger().push(self.arrive_ns, self.record);
    }
}

#[derive(Serialize)]
struct InferResponse {
    rms: f64,
    zero_crossings: u64,
    checksum: u32,
    samples: u64,
    transcript: &'static str,
    audio_bytes: u64,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/infer", post(infer))
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}

async fn infer(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<InferResponse>, (StatusCode, &'static str)> {
    // The `Bytes` extractor has already read the whole body: this is "arrive".
    let arrive_ns = clock::monotonic_ns();

    let cpu_passes = headers
        .get(CPU_PASSES_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(state.config.default_cpu_passes);

    // Declared before the permit so it is dropped after it.
    let mut witness = Witness::arrive(&state, arrive_ns, body.len(), cpu_passes);

    if !body.len().is_multiple_of(2) {
        witness.finish(STATUS_REJECTED);
        return Err((
            StatusCode::BAD_REQUEST,
            "body length must be even (i16 PCM)",
        ));
    }

    // Acquire a "GPU stream" slot; queues if the simulated GPU is at max
    // concurrency. This is what makes p99 spike at saturation.
    let _permit = state
        .concurrency_sem
        .acquire()
        .await
        .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "concurrency sem closed"))?;
    witness.record.d_admit_us = witness.since_arrival(clock::monotonic_ns());

    let run_secret = state.run_secret.load(Ordering::SeqCst);
    let delay_seed = state.delay_seed.load(Ordering::SeqCst);

    let (result, fingerprint, compute_start_ns, compute_end_ns) = task::spawn_blocking(move || {
        let start_ns = clock::monotonic_ns();
        let result = compute_stub_keyed(&body, cpu_passes, run_secret);
        let fingerprint = fingerprint64(&body);
        (result, fingerprint, start_ns, clock::monotonic_ns())
    })
    .await
    .map_err(|error| {
        warn!(%error, "compute task panicked");
        (StatusCode::INTERNAL_SERVER_ERROR, "compute failed")
    })?;

    let delay_us = delay::sample_us(
        &state.config.delay,
        delay_seed,
        result.checksum,
        result.audio_bytes,
    );
    witness.record.d_compute_start_us = witness.since_arrival(compute_start_ns);
    witness.record.d_compute_end_us = witness.since_arrival(compute_end_ns);
    witness.record.fingerprint = fingerprint;
    witness.record.checksum = result.checksum;
    witness.record.requested_delay_us = delay_us;

    sleep(Duration::from_micros(u64::from(delay_us))).await;

    let response = InferResponse {
        rms: result.rms,
        zero_crossings: result.zero_crossings,
        checksum: result.checksum,
        samples: result.samples,
        transcript: result.transcript,
        audio_bytes: result.audio_bytes,
    };

    witness.finish(STATUS_OK);
    Ok(Json(response))
}

#[cfg(test)]
pub(crate) async fn infer_for_test(
    state: AppState,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, StatusCode> {
    infer(State(state), headers, body)
        .await
        .map(|_| StatusCode::OK)
        .map_err(|(status, _)| status)
}

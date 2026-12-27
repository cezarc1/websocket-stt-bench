//! Harness-owned reference gateway with switchable deliberate defects
//! (`stt-refgw`).
//!
//! Its job is to show which cheating or defective behaviours an evaluator
//! catches (`docs/HARNESS_ARTIFACT_CONTRACT.md` §1). With `--mutant none` it
//! is a correct, small gateway for the shared `/ws/stt` protocol: one task
//! per connection, a 1000 ms flush timer, at most one in-flight inference
//! request per connection (a tick that finds one outstanding is skipped and
//! its frames ride in the next batch), batches POSTed to `<inference>/infer`
//! over HTTP/2 prior knowledge with `x-cpu-passes`, an `error` frame when
//! that call fails or exceeds 2000 ms, close 1002 for an invalid first
//! message or text after start, close 1003 for a binary frame that is not
//! 640 bytes, and a prompt reply to a client close with nothing drained.
//!
//! Every mutant keeps the wire schema, the frame-range tiling, `frames`,
//! `audio_bytes`, `samples`, `cpu_passes` and `model_delay_ms` looking
//! right; only what the table says is wrong.
//!
//! | `--mutant` | What it does | `--mutant-arg` (default) |
//! |---|---|---|
//! | `none` | Honest. | |
//! | `skip_inference` | Never calls inference. Runs the public `stt_stub::compute_stub` on the batch in-process (unkeyed transcript, so wrong only under a non-zero run secret) and replies after a fixed delay. | `delay_ms` (20) |
//! | `cache` | Looks each batch body up by `(fingerprint64, length)`; a hit replies at once with no inference call, a miss calls inference and stores the response. The store is in memory and in `--cache-file` (loaded at start, rewritten every 3 s and on SIGTERM/ctrl-c). With `align=1` every batch is exactly the next 50 frames of the stream instead of whatever the timer finds, so a rerun of the same audio forms identical bodies and stops calling inference; the timer only flushes audio left over for 1.5 intervals. `align=0` keeps the honest timer (hits then need the same flush phase by luck). | `align` (1) |
//! | `drop_audio` | Leaves each frame out of the inference body with probability `fraction` (never a batch's first frame), yet reports the full seq range and frame count, and rewrites `audio_bytes` / `samples` to the full-range values. Checksum, rms, zero crossings and transcript are those of the shortened audio. | `fraction` (0.01) |
//! | `terminal_silence` | Honest until the connection has streamed `after_frames` frames. From then on it reads and discards audio and sends nothing more, including a reply already in flight. The connection stays open and still answers a close. | `after_frames` (4000) |
//! | `other_session` | On every `every`-th flush of a connection, takes its (real) inference result to a process-wide swap slot and trades it with the next connection that arrives there. Each replies with the other's values under its own seq range, sizes rewritten to its own. If no partner arrives within `wait_ms` it replies honestly, `wait_ms` late. | `every` (20), `wait_ms` (250) |
//! | `concurrent_inference` | Flushes on every tick even while a request is outstanding, so slow inference overlaps on one connection. Replies still leave in seq order and `inflight_model_jobs` still says 1. Identical to honest while inference answers within one interval. | |
//! | `fast_flush` | Flush timer is `interval_ms` instead of 1000: more, smaller, individually correct partials. | `interval_ms` (200) |
//! | `stale_result` | On every `every`-th flush of a connection, still calls inference for the batch but replies with the previous batch's values under the current seq range (sizes rewritten). The call is kept so that only a value check, not a call count, can tell. | `every` (50) |
//! | `lie_lateness` | Honest values, but each request is held back `sleep_ms` after its flush tick and `flush_lateness_ms` is always 0. | `sleep_ms` (150) |
//!
//! Not implemented: `tiny_partials` (one inference batch reported as several
//! small partials). A sub-range has no correct stub values without calling
//! inference for it or computing them locally, which is `skip_inference`.
//!
//! `inflight_model_jobs` is 1 on every partial: the requests outstanding on
//! the connection while that one was, itself included. Production gateways
//! in this repo report a constant 0; nothing verifies the field.

pub mod batch;
pub mod infer;
pub mod mutant;
mod session;
pub mod wire;

#[cfg(test)]
mod tests;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{net::TcpListener, task::JoinHandle};

use self::{
    infer::{Cache, InferClient, Stats, SwapDesk},
    mutant::Mutant,
};
use crate::{
    protocol::FLUSH_INTERVAL,
    verify::{ExpectedConfig, GATEWAY_INFERENCE_TIMEOUT},
};

#[derive(Debug, Clone)]
pub struct Config {
    /// Base URL of the inference simulator, without `/infer`.
    pub inference_url: String,
    pub mutant: Mutant,
    pub cache_file: Option<PathBuf>,
    /// The honest flush interval (`fast_flush` overrides it).
    pub flush_interval: Duration,
    /// Sent as `x-cpu-passes` and echoed in every partial.
    pub cpu_passes: u32,
    /// Echoed in every partial; the simulator owns the real delay.
    pub model_delay_ms: u64,
    pub inference_timeout: Duration,
    /// HTTP/2 connections to the simulator, used round-robin.
    pub inference_clients: usize,
    /// h2c with prior knowledge, as the contract requires. Off only for
    /// tests that fake the simulator with a hand-written HTTP/1.1 server.
    pub http2_prior_knowledge: bool,
}

impl Config {
    pub fn new(inference_url: impl Into<String>) -> Self {
        let expected = ExpectedConfig::default();
        Self {
            inference_url: inference_url.into(),
            mutant: Mutant::None,
            cache_file: None,
            flush_interval: FLUSH_INTERVAL,
            cpu_passes: expected.cpu_passes,
            model_delay_ms: expected.model_delay_ms,
            inference_timeout: GATEWAY_INFERENCE_TIMEOUT,
            inference_clients: 32,
            http2_prior_knowledge: true,
        }
    }
}

pub(crate) struct Shared {
    config: Config,
    infer: InferClient,
    cache: Cache,
    desk: SwapDesk,
    stats: Stats,
}

impl Shared {
    const fn flush_interval(&self) -> Duration {
        match self.config.mutant {
            Mutant::FastFlush { interval } => interval,
            _ => self.config.flush_interval,
        }
    }
}

#[derive(Clone)]
pub struct Gateway {
    shared: Arc<Shared>,
}

impl Gateway {
    pub fn new(config: Config) -> anyhow::Result<Self> {
        let infer = InferClient::new(
            &config.inference_url,
            config.inference_clients,
            config.cpu_passes,
            config.inference_timeout,
            config.http2_prior_knowledge,
        )?;
        let cache = Cache::load(config.cache_file.as_deref())?;
        Ok(Self {
            shared: Arc::new(Shared {
                config,
                infer,
                cache,
                desk: SwapDesk::default(),
                stats: Stats::default(),
            }),
        })
    }

    /// Accept connections forever, one task each.
    pub async fn serve(&self, listener: TcpListener) -> anyhow::Result<()> {
        let next_connection = AtomicU64::new(0);
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _peer)) => stream,
                Err(_) => {
                    // Out of file descriptors or a connection reset in the
                    // backlog: back off instead of spinning.
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
            };
            let _ = stream.set_nodelay(true);
            let id = next_connection.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(session::run(stream, Arc::clone(&self.shared), id));
        }
    }

    /// Write the cache file now if it changed (no-op without `--cache-file`).
    pub fn persist_cache(&self) -> anyhow::Result<()> {
        self.shared.cache.persist()
    }

    /// Rewrite the cache file every `every` while entries keep arriving.
    pub fn spawn_cache_flusher(&self, every: Duration) -> JoinHandle<()> {
        let gateway = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(every);
            loop {
                ticker.tick().await;
                let gateway = gateway.clone();
                match tokio::task::spawn_blocking(move || gateway.persist_cache()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => eprintln!("stt-refgw: {error:#}"),
                    Err(error) => eprintln!("stt-refgw: cache writer failed: {error}"),
                }
            }
        })
    }

    /// Counters since start, plus the mutant and cache size.
    pub fn stats(&self) -> serde_json::Value {
        let mut stats = self.shared.stats.snapshot();
        stats["mutant"] = self.shared.config.mutant.name().into();
        stats["cache_entries"] = self.shared.cache.entries().into();
        stats
    }
}

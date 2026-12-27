//! STT inference server for the websocket-stt-bench harness.
//!
//! Every gateway implementation calls this service over HTTP/2 (h2c,
//! cleartext) instead of computing inline. Centralizing the deterministic
//! compute here:
//!
//! 1. Eliminates cross-runtime algorithm drift — one canonical FNV/RMS/ZC
//!    implementation, shared by construction.
//! 2. Reframes the gateway benchmarks around what production gateways actually
//!    do: buffer frames, hand off to a model service, forward results.
//! 3. Decouples gateway compute pressure from model latency simulation.
//!
//! The server is sized in Compose with `cpus: 8` so it has structural CPU
//! headroom over any single gateway profile (cpus: 1.0 / 4.0). Combined with
//! the compute being only ~30k integer ops per request, the server should
//! never become the bottleneck under the benchmark's intended load. If it
//! does, the witness ledger shows it: `d_admit_us` (time queued for a permit)
//! and `d_compute_end_us - d_compute_start_us` grow, and `GET /admin/status`
//! reports `inflight` above `max_concurrent`.
//!
//! It is also the benchmark's independent witness
//! (`docs/HARNESS_ARTIFACT_CONTRACT.md` §3 and §5): every request leaves one
//! record in an in-memory ledger that the runner collects from a separate
//! admin port, the transcript is keyed by a per-attempt run secret, and the
//! simulated delay is a deterministic function of a per-attempt seed.

mod admin;
mod clock;
mod delay;
mod ledger;
mod server;
#[cfg(test)]
mod tests;

use std::{env, net::SocketAddr};

use tracing::info;
use tracing_subscriber::{EnvFilter, fmt};

use crate::{
    delay::DelayParams,
    server::{Config, Shared},
};

const DEFAULT_CPU_PASSES: u32 = 4;
const DEFAULT_MODEL_DELAY_MS: f64 = 75.0;
const DEFAULT_JITTER_SIGMA: f64 = 0.15;
const DEFAULT_LONGTAIL_PROB: f64 = 0.01;
const DEFAULT_LONGTAIL_MULT: f64 = 3.0;
const DEFAULT_BATCH_WAIT_MAX_MS: f64 = 20.0;
const DEFAULT_MAX_CONCURRENT: usize = 64;
const DEFAULT_PORT: u16 = 9000;
const DEFAULT_ADMIN_PORT: u16 = 9001;

fn main() {
    let workers = resolve_worker_threads();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        // compute_stub runs via spawn_blocking; default pool is 512. Raise
        // headroom so the inference server is never the bottleneck under
        // benchmark load — at 500 sessions ~150 blocking tasks are in flight,
        // 8192 leaves room for 50× scale-up before queueing.
        .max_blocking_threads(8192)
        .enable_all()
        .build()
        .expect("build tokio runtime")
        .block_on(async_main(workers));
}

async fn async_main(workers: usize) {
    fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse().unwrap()))
        .init();

    let config = Config {
        default_cpu_passes: env_parsed::<u32>("CPU_PASSES", DEFAULT_CPU_PASSES),
        delay: DelayParams {
            model_delay_ms: env_parsed::<f64>("MODEL_DELAY_MS", DEFAULT_MODEL_DELAY_MS),
            jitter_sigma: env_parsed::<f64>("MODEL_JITTER_SIGMA", DEFAULT_JITTER_SIGMA),
            longtail_prob: env_parsed::<f64>("MODEL_LONGTAIL_PROB", DEFAULT_LONGTAIL_PROB),
            longtail_mult: env_parsed::<f64>("MODEL_LONGTAIL_MULT", DEFAULT_LONGTAIL_MULT),
            batch_wait_max_ms: env_parsed::<f64>(
                "MODEL_BATCH_WAIT_MAX_MS",
                DEFAULT_BATCH_WAIT_MAX_MS,
            ),
        },
        max_concurrent: env_parsed::<usize>("MODEL_MAX_CONCURRENT", DEFAULT_MAX_CONCURRENT).max(1),
        ledger_capacity: env_parsed::<usize>("LEDGER_CAPACITY", ledger::DEFAULT_CAPACITY),
    };
    let state = Shared::new(config);

    info!(
        runtime = "stt-inference-server",
        rust = env!("CARGO_PKG_RUST_VERSION"),
        worker_threads = workers,
        default_cpu_passes = config.default_cpu_passes,
        model_delay_ms = config.delay.model_delay_ms,
        jitter_sigma = config.delay.jitter_sigma,
        longtail_prob = config.delay.longtail_prob,
        longtail_mult = config.delay.longtail_mult,
        batch_wait_max_ms = config.delay.batch_wait_max_ms,
        max_concurrent = config.max_concurrent,
        ledger_capacity = config.ledger_capacity,
        "runtime_versions"
    );

    let addr = SocketAddr::from(([0, 0, 0, 0], env_parsed::<u16>("PORT", DEFAULT_PORT)));
    let admin_addr = SocketAddr::from((
        [0, 0, 0, 0],
        env_parsed::<u16>("ADMIN_PORT", DEFAULT_ADMIN_PORT),
    ));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind listener");
    let admin_listener = tokio::net::TcpListener::bind(admin_addr)
        .await
        .expect("bind admin listener");

    info!(%addr, %admin_addr, "listening");
    let admin = tokio::spawn({
        let app = admin::router(state.clone());
        async move { axum::serve(admin_listener, app).await }
    });
    tokio::select! {
        result = axum::serve(listener, server::router(state)) => result.expect("serve axum"),
        result = admin => result.expect("admin task").expect("serve admin"),
    }
}

fn resolve_worker_threads() -> usize {
    let configured = env_parsed::<usize>("WORKER_THREADS", 0);
    if configured > 0 {
        return configured;
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

fn env_parsed<T: std::str::FromStr>(name: &str, default: T) -> T {
    env::var(name)
        .ok()
        .and_then(|value| value.parse::<T>().ok())
        .unwrap_or(default)
}

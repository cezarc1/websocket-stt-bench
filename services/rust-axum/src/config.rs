use std::{env, time::Duration};

pub(crate) const DEFAULT_FLUSH_INTERVAL_MS: u64 = 1000;
pub(crate) const DEFAULT_CPU_PASSES: u32 = 4;
pub(crate) const DEFAULT_MODEL_DELAY: Duration = Duration::from_millis(75);
pub(crate) const DEFAULT_FLUSH_PHASE_JITTER_MS: u64 = 0;
pub(crate) const DEFAULT_INFERENCE_HTTP_CLIENTS: usize = 512;
pub(crate) const DEFAULT_INFERENCE_URL: &str = "http://inference-server:9000";

pub(crate) const AXUM_VERSION: &str = "0.8.9";
pub(crate) const TOKIO_VERSION: &str = "1.53.3";
pub(crate) const REQWEST_VERSION: &str = "0.12.27";

pub(crate) fn env_parsed<T: std::str::FromStr>(name: &str, default: T) -> T {
    env::var(name)
        .ok()
        .and_then(|value| value.parse::<T>().ok())
        .unwrap_or(default)
}

pub(crate) fn resolve_worker_threads() -> usize {
    let configured = env_parsed::<usize>("WORKER_THREADS", 0);
    if configured > 0 {
        return configured;
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

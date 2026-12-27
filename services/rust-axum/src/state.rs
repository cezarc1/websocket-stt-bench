use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::http::HeaderValue;
use tracing::info;

use crate::config::{
    AXUM_VERSION, DEFAULT_CPU_PASSES, DEFAULT_FLUSH_INTERVAL_MS, DEFAULT_FLUSH_PHASE_JITTER_MS,
    DEFAULT_INFERENCE_HTTP_CLIENTS, DEFAULT_INFERENCE_URL, DEFAULT_MODEL_DELAY, REQWEST_VERSION,
    TOKIO_VERSION, env_parsed,
};

#[derive(Clone)]
pub(crate) struct AppContext {
    pub(crate) clients: Arc<[reqwest::Client]>,
    pub(crate) next_client: Arc<AtomicUsize>,
    pub(crate) inference_url: Arc<str>,
    pub(crate) cpu_passes_header: HeaderValue,
    pub(crate) cpu_passes: u32,
    pub(crate) model_delay: Duration,
    pub(crate) flush_interval: Duration,
    pub(crate) flush_phase_jitter: Duration,
}

impl AppContext {
    pub(crate) fn from_env(workers: usize) -> Self {
        let inference_url =
            env::var("INFERENCE_URL").unwrap_or_else(|_| DEFAULT_INFERENCE_URL.to_owned());
        let cpu_passes = env_parsed::<u32>("CPU_PASSES", DEFAULT_CPU_PASSES);
        let model_delay = Duration::from_millis(env_parsed::<u64>(
            "MODEL_DELAY_MS",
            DEFAULT_MODEL_DELAY.as_millis() as u64,
        ));
        let flush_interval = Duration::from_millis(
            env_parsed::<u64>("FLUSH_INTERVAL_MS", DEFAULT_FLUSH_INTERVAL_MS).max(1),
        );
        let flush_phase_jitter = Duration::from_millis(env_parsed::<u64>(
            "FLUSH_PHASE_JITTER_MS",
            DEFAULT_FLUSH_PHASE_JITTER_MS,
        ));
        let inference_http_clients =
            env_parsed::<usize>("INFERENCE_HTTP_CLIENTS", DEFAULT_INFERENCE_HTTP_CLIENTS).max(1);
        let clients: Arc<[reqwest::Client]> = (0..inference_http_clients)
            .map(|_| build_inference_client())
            .collect::<Vec<_>>()
            .into();

        info!(
            runtime = "rust-axum",
            rust = env!("CARGO_PKG_RUST_VERSION"),
            axum = AXUM_VERSION,
            tokio = TOKIO_VERSION,
            reqwest = REQWEST_VERSION,
            worker_threads = workers,
            inference_http_clients,
            inference_url = %inference_url,
            flush_interval_ms = flush_interval.as_millis(),
            "runtime_versions"
        );
        Self {
            clients,
            next_client: Arc::new(AtomicUsize::new(0)),
            inference_url: format!("{}/infer", inference_url.trim_end_matches('/')).into(),
            cpu_passes_header: HeaderValue::from(cpu_passes),
            cpu_passes,
            model_delay,
            flush_interval,
            flush_phase_jitter,
        }
    }

    pub(crate) fn inference_client(&self) -> &reqwest::Client {
        let index = self.next_client.fetch_add(1, Ordering::Relaxed) % self.clients.len();
        &self.clients[index]
    }
}

fn build_inference_client() -> reqwest::Client {
    reqwest::Client::builder()
        .http2_prior_knowledge()
        .pool_idle_timeout(Duration::from_secs(60))
        .http2_keep_alive_interval(Duration::from_secs(15))
        .http2_keep_alive_while_idle(true)
        .connect_timeout(Duration::from_secs(1))
        .timeout(Duration::from_secs(2))
        .build()
        .expect("build reqwest client")
}

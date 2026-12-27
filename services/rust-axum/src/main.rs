use std::net::SocketAddr;

use axum::{Json, Router, routing::get};
use serde::Serialize;
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::{EnvFilter, fmt};

mod config;
mod inference;
mod protocol;
mod session;
mod state;

use crate::config::{env_parsed, resolve_worker_threads};
use crate::session::ws_handler;
use crate::state::AppContext;

fn main() {
    let workers = resolve_worker_threads();
    let mut builder = if workers == 1 {
        tokio::runtime::Builder::new_current_thread()
    } else {
        let mut builder = tokio::runtime::Builder::new_multi_thread();
        builder.worker_threads(workers);
        builder
    };
    builder
        .enable_all()
        .build()
        .expect("build tokio runtime")
        .block_on(async_main(workers));
}

async fn async_main(workers: usize) {
    fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse().unwrap()))
        .init();
    let context = AppContext::from_env(workers);
    let app = router(context);
    let addr = SocketAddr::from(([0, 0, 0, 0], env_parsed::<u16>("PORT", 3000)));
    let listener = TcpListener::bind(addr).await.expect("bind listener");
    info!(%addr, "listening");
    axum::serve(listener, app).await.expect("serve axum");
}

fn router(context: AppContext) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ws/stt", get(ws_handler))
        .with_state(context)
}

#[derive(Serialize)]
struct HealthResponse {
    ok: bool,
    runtime: &'static str,
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        ok: true,
        runtime: "rust-axum",
    })
}

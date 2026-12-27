//! `stt-refgw`: the harness-owned reference gateway. Honest by default;
//! `--mutant` switches on one deliberate defect. See `stt_loadgen::refgw`
//! for what each mutant does.

use std::{net::SocketAddr, path::PathBuf, process::ExitCode, time::Duration};

use anyhow::Context;
use clap::Parser;
use stt_loadgen::refgw::{Config, Gateway, mutant::Mutant};
use tokio::net::TcpListener;

const CACHE_FLUSH_EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Parser)]
struct Args {
    #[arg(long)]
    port: u16,
    /// Base URL of the inference simulator (h2c), without `/infer`.
    #[arg(long, default_value = "http://127.0.0.1:9000")]
    inference_url: String,
    /// One of: none, skip_inference, cache, drop_audio, terminal_silence,
    /// other_session, concurrent_inference, fast_flush, stale_result,
    /// lie_lateness.
    #[arg(long, default_value = "none")]
    mutant: String,
    /// `key=value` for the chosen mutant; repeatable.
    #[arg(long = "mutant-arg")]
    mutant_args: Vec<String>,
    /// Where the `cache` mutant keeps its store between runs.
    #[arg(long)]
    cache_file: Option<PathBuf>,
    /// HTTP/2 connections to the simulator, used round-robin.
    #[arg(long, default_value_t = 32)]
    inference_clients: usize,
}

async fn shutdown_signal() -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate()).context("install SIGTERM handler")?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result.context("wait for ctrl-c"),
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await.context("wait for ctrl-c")
    }
}

async fn serve(args: Args) -> anyhow::Result<()> {
    let mutant = Mutant::parse(&args.mutant, &args.mutant_args)?;
    let mut config = Config::new(args.inference_url);
    config.mutant = mutant;
    config.cache_file = args.cache_file;
    config.inference_clients = args.inference_clients;
    let gateway = Gateway::new(config)?;

    let addr = SocketAddr::from(([0, 0, 0, 0], args.port));
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind {addr}"))?;
    eprintln!("stt-refgw: listening on {addr}, mutant {mutant:?}");
    let flusher = gateway.spawn_cache_flusher(CACHE_FLUSH_EVERY);

    let result = tokio::select! {
        result = gateway.serve(listener) => result,
        result = shutdown_signal() => result,
    };
    flusher.abort();
    let persisted = gateway.persist_cache();
    eprintln!("stt-refgw: stats {}", gateway.stats());
    result.and(persisted)
}

fn main() -> ExitCode {
    let args = Args::parse();
    // Worker count comes from TOKIO_WORKER_THREADS, like the loadgen.
    let outcome = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")
        .and_then(|runtime| runtime.block_on(serve(args)));
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("stt-refgw: {error:#}");
            ExitCode::FAILURE
        }
    }
}

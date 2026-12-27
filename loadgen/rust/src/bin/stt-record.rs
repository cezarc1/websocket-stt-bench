//! `stt-record`: record-only load generator. Writes the recorder's half of an
//! attempt directory (`docs/HARNESS_ARTIFACT_CONTRACT.md` §4) and judges
//! nothing. Exit status is 0 if and only if the artifact was sealed.
//!
//! SIGTERM or SIGINT (contract §7.7) stops the run: every session is cut
//! off, what was recorded is written with `run.json` `"completed": false`
//! and no `LOADGEN_MANIFEST.json`, and the exit status is 143 or 130. A
//! signal that arrives while the files are being written is ignored.
//!
//! A panic is not handled: the release profile is `panic = "abort"`, so the
//! process dies at once and leaves the attempt directory without `run.json`
//! or a manifest (see `record::session`, "Panics").

use std::{future::Future, path::PathBuf, process::ExitCode, time::Duration};

use anyhow::Context;
use clap::Parser;
use serde::Serialize;
use stt_loadgen::record::{
    plan::{Plan, PlanArgs},
    run::{RunConfig, RunSummary, default_attempt_id, parse_seed, record_until},
};
use tokio::signal::unix::{SignalKind, signal};

#[derive(Debug, Parser, Serialize)]
#[command(name = "stt-record")]
struct Args {
    #[arg(long)]
    url: String,
    #[arg(long)]
    sessions: u32,
    /// Session starts are staggered evenly over this long.
    #[arg(long, default_value_t = 0)]
    ramp_secs: u64,
    /// Additional even stagger, to de-phase the 20 ms send ticks.
    #[arg(long, default_value_t = 0)]
    spread_ms: u64,
    #[arg(long, default_value_t = 15)]
    warmup_secs: u64,
    #[arg(long, default_value_t = 90)]
    measure_secs: u64,
    /// Keep sending this long after the measured window.
    #[arg(long, default_value_t = 5)]
    margin_secs: u64,
    /// After sending stops, keep receiving this long before closing.
    #[arg(long, default_value_t = 5)]
    drain_secs: u64,
    /// Seeds the audio payloads; decimal or 0x hex.
    #[arg(long, default_value = "0", value_parser = parse_seed)]
    workload_seed: u64,
    /// Parent directory of the attempt directory.
    #[arg(long)]
    out_dir: PathBuf,
    /// Attempt directory name. Must not exist yet. Defaults to
    /// `<label>-<sessions>-<UTC time>-<6 hex>`.
    #[arg(long)]
    attempt_id: Option<String>,
    #[arg(long, default_value = "attempt")]
    label: String,
    /// The run is refused if its preallocated buffers would exceed this.
    #[arg(long, default_value_t = 3072)]
    memory_budget_mb: u64,
    #[arg(long, default_value_t = 5_000)]
    connect_timeout_ms: u64,
    #[arg(long, default_value_t = 5_000)]
    send_timeout_ms: u64,
    #[arg(long, default_value_t = 5_000)]
    close_grace_ms: u64,
    /// A session still running this long after its drain and close grace
    /// should have ended is cut off as `session_timeout`.
    #[arg(long, default_value_t = 15)]
    session_grace_secs: u64,
    /// WebSocket read buffer per session (tungstenite zero-fills it before
    /// every read; partials are well under 4 KiB).
    #[arg(long, default_value_t = 4096)]
    read_buffer_bytes: usize,
    /// Set TCP_NODELAY on each client socket.
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    tcp_nodelay: bool,
}

fn config(mut args: Args) -> anyhow::Result<RunConfig> {
    let secs = |value: u64| value.checked_mul(1_000_000).context("duration overflows");
    let plan = Plan::new(PlanArgs {
        sessions: args.sessions,
        ramp_us: secs(args.ramp_secs)?,
        spread_us: args
            .spread_ms
            .checked_mul(1_000)
            .context("duration overflows")?,
        warmup_us: secs(args.warmup_secs)?,
        measure_us: secs(args.measure_secs)?,
        margin_us: secs(args.margin_secs)?,
        drain_us: secs(args.drain_secs)?,
    })?;
    let attempt_id = args
        .attempt_id
        .get_or_insert_with(|| default_attempt_id(&args.label, args.sessions))
        .clone();
    Ok(RunConfig {
        url: args.url.clone(),
        plan,
        workload_seed: args.workload_seed,
        connect_timeout: Duration::from_millis(args.connect_timeout_ms),
        send_timeout: Duration::from_millis(args.send_timeout_ms),
        close_grace: Duration::from_millis(args.close_grace_ms),
        session_grace: Duration::from_secs(args.session_grace_secs),
        read_buffer_bytes: args.read_buffer_bytes,
        tcp_nodelay: args.tcp_nodelay,
        memory_budget_mb: args.memory_budget_mb,
        out_dir: args.out_dir.clone(),
        attempt_id,
        args: serde_json::to_value(&args).context("serialize arguments")?,
    })
}

/// Resolves to the name of the first SIGTERM or SIGINT. The handlers are
/// installed when this is called, not when the future is first polled, so
/// call it before anything is created on disk.
fn stop_signal() -> std::io::Result<impl Future<Output = &'static str>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => "SIGTERM",
            _ = interrupt.recv() => "SIGINT",
        }
    })
}

fn run(args: Args) -> anyhow::Result<RunSummary> {
    let config = config(args)?;
    // Worker count comes from TOKIO_WORKER_THREADS, like the legacy loadgen.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?;
    runtime.block_on(async {
        let stop = stop_signal().context("install signal handlers")?;
        record_until(config, stop).await
    })
}

/// Runs the recorder and returns the process exit status: 0 sealed; 143 or
/// 130 stopped by SIGTERM or SIGINT (files written, `completed` false, no
/// manifest); 1 anything else.
fn run_to_status(args: Args) -> u8 {
    match run(args) {
        Ok(summary) => {
            eprintln!("{}", summary.line());
            match summary.stopped_by {
                None => 0,
                Some("SIGINT") => 128 + 2,
                Some(_) => 128 + 15,
            }
        }
        Err(error) => {
            eprintln!("stt-record: NOT SEALED: {error:#}");
            1
        }
    }
}

fn main() -> ExitCode {
    ExitCode::from(run_to_status(Args::parse()))
}

/// The signal test runs the real recorder as a child process and signals it.
/// Cargo does not build the plain `stt-record` executable for unit tests, so
/// the child is this test executable re-run with one test selected,
/// [`tests::recorder_child`], which calls [`run_to_status`] (everything
/// `main` does after parsing the command line) and exits with its status.
#[cfg(test)]
mod tests {
    use std::{
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        },
        time::{Duration, Instant},
    };

    use futures_util::StreamExt;
    use serde_json::Value;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    use super::*;

    const CHILD_ARGS: &str = "STT_RECORD_TEST_CHILD_ARGS";

    /// Not a test of its own: the recorder process of the tests below.
    #[test]
    fn recorder_child() {
        let Ok(raw) = std::env::var(CHILD_ARGS) else {
            return;
        };
        let args: Vec<String> = serde_json::from_str(&raw).unwrap();
        let args = Args::parse_from(std::iter::once("stt-record".to_owned()).chain(args));
        std::process::exit(i32::from(run_to_status(args)));
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("stt-record-bin-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn json(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// Starts a 3-session, 30-second recording against a server that only
    /// counts audio frames, sends `signal` once the sessions are streaming,
    /// and checks what the recorder left behind.
    async fn stopped_by(signal: libc::c_int, name: &str, status: i32) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let frames = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&frames);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let counter = Arc::clone(&counter);
                tokio::spawn(async move {
                    let mut ws = accept_async(stream).await.unwrap();
                    while let Some(Ok(message)) = ws.next().await {
                        if matches!(message, Message::Binary(_)) {
                            counter.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                });
            }
        });

        let out = temp_dir(name);
        let args = [
            "--url",
            &format!("ws://{addr}/ws/stt"),
            "--sessions",
            "3",
            "--warmup-secs",
            "5",
            "--measure-secs",
            "20",
            "--out-dir",
            out.to_str().unwrap(),
            "--attempt-id",
            "attempt",
        ];
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::recorder_child", "--nocapture"])
            .env(CHILD_ARGS, serde_json::to_string(&args).unwrap())
            .env("TOKIO_WORKER_THREADS", "2")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = libc::pid_t::try_from(child.id()).unwrap();

        // Mid-run: every session has been streaming for a while.
        let started = Instant::now();
        while frames.load(Ordering::Relaxed) < 60 {
            if started.elapsed() > Duration::from_secs(15) || child.try_wait().unwrap().is_some() {
                let _ = child.kill();
                let output = child.wait_with_output().unwrap();
                panic!(
                    "recorder never got going: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // SAFETY: `pid` is this test's own child, still running and not yet
        // waited for, so the id cannot have been reused.
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        let signalled = Instant::now();
        let exited = loop {
            if let Some(exited) = child.try_wait().unwrap() {
                break exited;
            }
            if signalled.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("recorder still running 10 s after {name}");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let stop_took = signalled.elapsed();
        let stderr =
            String::from_utf8_lossy(&child.wait_with_output().unwrap().stderr).into_owned();

        // It exited by itself, promptly, with the conventional status, and
        // said so.
        assert_eq!(exited.code(), Some(status), "{exited:?}: {stderr}");
        assert!(stop_took < Duration::from_secs(3), "took {stop_took:?}");
        assert!(
            stderr.contains(&format!("NOT SEALED (stopped by {name}")),
            "{stderr}"
        );

        // The attempt directory holds the four files and no manifest.
        let dir = out.join("attempt");
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["frames.bin", "inbound.bin", "run.json", "sessions.jsonl"]
        );
        let run = json(&dir.join("run.json"));
        assert_eq!(run["completed"], false);
        assert_eq!(run["format"], "stt-artifact/1");
        assert_eq!(run["plan"]["sessions"], 3);
        assert_eq!(run["limits"]["inbound_max_messages"], 4_096);

        // What was recorded before the signal is there: three sessions cut
        // off mid-stream, and as many frame records as run.json counts.
        let sessions = std::fs::read_to_string(dir.join("sessions.jsonl")).unwrap();
        let sessions: Vec<Value> = sessions
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(sessions.len(), 3);
        let mut attempted = 0;
        for line in &sessions {
            assert_eq!(line["outcome"], "interrupted", "{line}");
            assert!(line["frames_attempted"].as_u64().unwrap() >= 10, "{line}");
            assert!(line["end_us"].as_u64().unwrap() < 20_000_000, "{line}");
            attempted += line["frames_attempted"].as_u64().unwrap();
        }
        assert_eq!(run["counters"]["frames_recorded"], attempted);
        let frames_bin = std::fs::read(dir.join("frames.bin")).unwrap();
        assert_eq!(&frames_bin[..8], b"STTFRM01");
        assert_eq!(frames_bin.len() as u64, 16 + 3 * 8 + attempted * 12);
        std::fs::remove_dir_all(&out).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sigterm_mid_run_leaves_an_incomplete_run_json_and_no_manifest() {
        stopped_by(libc::SIGTERM, "SIGTERM", 143).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sigint_mid_run_leaves_an_incomplete_run_json_and_no_manifest() {
        stopped_by(libc::SIGINT, "SIGINT", 130).await;
    }
}

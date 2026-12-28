//! End-to-end tests: the recorder against small in-process WebSocket servers,
//! then the sealed directory is re-parsed from disk.
//!
//! Servers listen on real loopback TCP sockets unless a test has to hold a
//! send blocked on demand, which kernel buffers do not allow portably; those
//! use the in-memory transport and say so.
//!
//! What is NOT covered here: the release profile's `panic = "abort"` (a panic
//! there kills the process; see `session`'s module docs) and anything at
//! scale. The signal test that spawns the real binary lives in
//! `src/bin/stt-record.rs`.

use std::{
    future::Future,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::DuplexStream,
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{
    WebSocketStream, accept_async,
    tungstenite::{
        Message,
        protocol::{
            CloseFrame,
            frame::{
                Frame,
                coding::{CloseCode, Data, OpCode},
            },
        },
    },
};

use super::{
    artifact::testing::{
        ParsedAttempt, ParsedFrame, ParsedInbound, read_attempt, read_incomplete_attempt, temp_dir,
    },
    clock::monotonic_ns,
    plan::{InboundLimits, Plan, PlanArgs},
    run::{RunConfig, RunSummary, record, record_until},
    session::{
        CLOSE_CODE_NO_STATUS, DuplexTransport, FLAG_TRUNCATED, MAX_STORED_PAYLOAD, OPCODE_BINARY,
        OPCODE_CLOSE, OPCODE_PING, OPCODE_PONG, OPCODE_TEXT, STATUS_COMPLETED, STATUS_FAILED,
        STATUS_TIMED_OUT, TestHooks,
    },
};
use crate::protocol::{FRAME_BYTES, ServerMessage, frame_payload_seeded};

const SEED: u64 = 0x00C0_FFEE_D00D_F00D;

fn plan(sessions: u32, spread_ms: u64, warmup_ms: u64, measure_ms: u64, margin_ms: u64) -> Plan {
    Plan::new(PlanArgs {
        sessions,
        ramp_us: 0,
        spread_us: spread_ms * 1_000,
        warmup_us: warmup_ms * 1_000,
        measure_us: measure_ms * 1_000,
        margin_us: margin_ms * 1_000,
        drain_us: 200_000,
    })
    .unwrap()
}

/// A plan that sends for `send_ms` after the ramp and spread.
fn plan_with(sessions: u32, ramp_ms: u64, spread_ms: u64, send_ms: u64, drain_ms: u64) -> Plan {
    Plan::new(PlanArgs {
        sessions,
        ramp_us: ramp_ms * 1_000,
        spread_us: spread_ms * 1_000,
        warmup_us: 0,
        measure_us: send_ms * 1_000,
        margin_us: 0,
        drain_us: drain_ms * 1_000,
    })
    .unwrap()
}

fn config(addr: SocketAddr, plan: Plan, out_dir: &Path) -> RunConfig {
    RunConfig {
        url: format!("ws://{addr}/ws/stt"),
        plan,
        workload_seed: SEED,
        connect_timeout: Duration::from_millis(2_000),
        send_timeout: Duration::from_millis(5_000),
        close_grace: Duration::from_millis(2_000),
        session_grace: Duration::from_secs(5),
        read_buffer_bytes: 4_096,
        tcp_nodelay: true,
        memory_budget_mb: 64,
        out_dir: out_dir.to_path_buf(),
        attempt_id: "attempt".to_owned(),
        args: serde_json::json!({"test": true}),
        hooks: TestHooks::default(),
    }
}

/// Accepts connections forever, running `handler` on each.
fn serve<H, F>(listener: TcpListener, handler: H)
where
    H: Fn(TcpStream) -> F + Send + 'static,
    F: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(handler(stream));
        }
    });
}

async fn listen() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    (listener, addr)
}

/// Config for a run over the in-memory transport: each direction holds 4 KiB
/// (six frames), so a server that stops reading blocks the sender at once.
fn duplex_config<H, F>(plan: Plan, out_dir: &Path, handler: H) -> RunConfig
where
    H: Fn(DuplexStream) -> F + Send + Sync + 'static,
    F: Future<Output = ()> + Send + 'static,
{
    let mut config = config("127.0.0.1:1".parse().unwrap(), plan, out_dir);
    config.hooks.duplex = Some(DuplexTransport {
        capacity: 4_096,
        serve: Arc::new(move |stream| {
            tokio::spawn(handler(stream));
        }),
    });
    config
}

fn partial_json(oldest: u64, newest: u64) -> String {
    let frames = newest - oldest + 1;
    format!(
        r#"{{"type":"partial","oldest_frame_seq":{oldest},"newest_frame_seq":{newest},"frames":{frames},"rms":1.5,"zero_crossings":3,"checksum":7,"samples":{},"transcript":"quick","audio_bytes":{},"cpu_passes":4,"model_delay_ms":75,"flush_lateness_ms":0.25,"inflight_model_jobs":0}}"#,
        frames * 320,
        frames * 640
    )
}

/// First two audio frames of every connection, in arrival order.
type SeenFrames = Arc<Mutex<Vec<[Vec<u8>; 2]>>>;

/// Speaks the protocol: expects `start`, answers every 50 frames with a
/// well-formed partial, and completes the close handshake.
async fn partial_server(stream: TcpStream, seen: SeenFrames) {
    let mut ws = accept_async(stream).await.unwrap();
    let Some(Ok(Message::Text(start))) = ws.next().await else {
        panic!("first message must be the start text");
    };
    assert_eq!(start.as_str(), r#"{"type":"start"}"#);
    let mut frames = 0_u64;
    let mut head = Vec::new();
    while let Some(Ok(message)) = ws.next().await {
        if let Message::Binary(data) = message {
            assert_eq!(data.len(), FRAME_BYTES);
            frames += 1;
            if head.len() < 2 {
                head.push(data.to_vec());
                if let Ok(pair) = <[Vec<u8>; 2]>::try_from(head.clone()) {
                    seen.lock().unwrap().push(pair);
                }
            }
            if frames.is_multiple_of(50) {
                let partial = partial_json(frames - 49, frames);
                ws.send(Message::Text(partial.into())).await.unwrap();
            }
        }
    }
}

type ServerWs = WebSocketStream<TcpStream>;

/// Completes the handshake, reads `start` and the first audio frame, and
/// works out from that frame's seeded payload which session this is.
async fn accept_session(stream: TcpStream, sessions: usize) -> (ServerWs, usize) {
    let mut ws = accept_async(stream).await.unwrap();
    let Some(Ok(Message::Text(start))) = ws.next().await else {
        panic!("first message must be the start text");
    };
    assert_eq!(start.as_str(), r#"{"type":"start"}"#);
    let Some(Ok(Message::Binary(first))) = ws.next().await else {
        panic!("second message must be audio");
    };
    let session = (0..sessions)
        .find(|&session| frame_payload_seeded(SEED, session, 1) == first[..])
        .expect("first frame is some session's seeded payload");
    (ws, session)
}

/// The honest remainder of a connection that has already delivered
/// `frames` audio frames: a partial per 50 frames until the client closes.
async fn answer_partials(mut ws: ServerWs, mut frames: u64) {
    while let Some(Ok(message)) = ws.next().await {
        if matches!(message, Message::Binary(_)) {
            frames += 1;
            if frames.is_multiple_of(50) {
                let partial = partial_json(frames - 49, frames);
                ws.send(Message::Text(partial.into())).await.unwrap();
            }
        }
    }
}

/// Reads `count` more messages.
async fn read_messages(ws: &mut ServerWs, count: usize) {
    for _ in 0..count {
        ws.next().await.unwrap().unwrap();
    }
}

/// Reads until the client goes away, completing a close handshake if it
/// starts one.
async fn read_to_end(ws: &mut ServerWs) {
    while let Some(Ok(_)) = ws.next().await {}
}

/// How late each frame's send started, in microseconds after its scheduled
/// time. Panics if any started early.
fn send_lags_us(plan: &Plan, first_tick_us: u64, frames: &[ParsedFrame]) -> Vec<u64> {
    (1_u64..)
        .zip(frames)
        .map(|(seq, frame)| {
            let sched = plan.sched_us(first_tick_us, seq);
            u64::from(frame.attempt_us)
                .checked_sub(sched)
                .unwrap_or_else(|| panic!("frame {seq} sent before its scheduled time"))
        })
        .collect()
}

fn median(values: &[u64]) -> u64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 2]
}

/// The session's sends followed the absolute 20 ms schedule.
///
/// * No drift: the last 20 frames are no later than the first 20 (medians).
///   A timer re-armed relative to the previous send falls behind by its
///   wake-up latency on every frame, about a millisecond each, so 100 ms by
///   frame 100.
/// * Bounded lag: the median under 10 ms, at least 95% of the frames within
///   50 ms and none beyond 250 ms. Run alone these tests see a worst lag of
///   3 to 5 ms; the 5% allowance and the 250 ms ceiling are for the fully
///   parallel test suite on a busy machine, where an unflooded session was
///   seen 55 ms late once. A session whose sends stall behind its reads (the
///   defect this guards against) is late by the length of the stall on every
///   frame scheduled inside it.
fn assert_on_schedule(what: &str, lags_us: &[u64]) {
    let late = lags_us.iter().filter(|&&lag| lag >= 50_000).count();
    let worst = lags_us.iter().copied().max().unwrap_or(0);
    assert!(
        median(lags_us) < 10_000 && late * 20 <= lags_us.len() && worst < 250_000,
        "{what}: off schedule: median lag {} us, {late} of {} frames 50 ms late or more, worst {worst} us; lags {lags_us:?}",
        median(lags_us),
        lags_us.len(),
    );
    if lags_us.len() >= 60 {
        let head = median(&lags_us[..20]);
        let tail = median(&lags_us[lags_us.len() - 20..]);
        assert!(
            tail < 10_000 && tail < head + 5_000,
            "{what}: schedule drifts: median lag {head} us over the first 20 frames, {tail} us over the last 20"
        );
    }
}

async fn run_sealed(config: RunConfig) -> (RunSummary, ParsedAttempt) {
    let summary = record(config).await.expect("artifact must be sealed");
    let attempt = read_attempt(&summary.attempt_dir);
    (summary, attempt)
}

fn inbound_of(attempt: &ParsedAttempt, session: u32) -> Vec<&ParsedInbound> {
    attempt
        .inbound
        .iter()
        .filter(|record| record.session == session)
        .collect()
}

fn us(value: &serde_json::Value) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("expected a time, got {value}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn records_three_sessions_end_to_end() {
    let (listener, addr) = listen().await;
    let seen = SeenFrames::default();
    let server_seen = Arc::clone(&seen);
    serve(listener, move |stream| {
        partial_server(stream, Arc::clone(&server_seen))
    });

    let out = temp_dir("e2e");
    // 30 ms spread, 0.2 s warmup, 1.8 s measured, 0.2 s margin, 0.2 s drain.
    let plan = plan(3, 30, 200, 1_800, 200);
    let (summary, attempt) = run_sealed(config(addr, plan, &out)).await;

    assert_eq!(summary.ok_sessions(), 3, "{}", summary.line());
    assert_eq!(attempt.run["counters"]["buffer_regrowths"], 0);
    assert_eq!(attempt.run["counters"]["truncated_messages"], 0);
    assert_eq!(attempt.run["workload_seed"], "0x00c0ffeed00df00d");
    assert_eq!(attempt.run["url"], format!("ws://{addr}/ws/stt"));
    assert_eq!(attempt.run["args"]["test"], true);
    assert_eq!(attempt.run["recorder"]["tokio_workers"], 2);
    assert_eq!(attempt.run["plan"]["measure_start_us"], 230_000);
    assert_eq!(attempt.run["plan"]["send_end_us"], 2_230_000);
    assert!(attempt.run["process"]["peak_rss_bytes"].as_u64().unwrap() > 0);
    let pairs = attempt.run["clock_pairs"].as_array().unwrap();
    assert!(pairs.len() >= 2, "clock pairs: {}", pairs.len());
    assert!(us(&pairs[0]["monotonic_ns"]) >= us(&attempt.run["epoch"]["monotonic_ns"]));

    assert_eq!(attempt.sessions.len(), 3);
    assert_eq!(attempt.frames.len(), 3);
    for (id, line) in (0_u32..).zip(&attempt.sessions) {
        assert_eq!(line["session"], id);
        assert_eq!(line["outcome"], "ok", "{line}");
        assert!(line["error"].is_null());
        assert_eq!(line["planned_start_us"], u64::from(id) * 10_000);

        // Stages happen in order.
        let stages = [
            "connect_start_us",
            "connect_end_us",
            "start_sent_us",
            "first_tick_us",
            "close_sent_us",
            "end_us",
        ]
        .map(|key| us(&line[key]));
        assert!(stages.is_sorted(), "{line}");
        assert!(stages[0] >= us(&line["planned_start_us"]));
        assert!(us(&line["close_sent_us"]) >= plan.drain_end_us());

        // Frame count is exactly what the plan implies for this first tick.
        let first_tick = us(&line["first_tick_us"]);
        let expected = plan.frames_for_first_tick(first_tick);
        assert!(
            (100..=112).contains(&expected),
            "expected frames {expected}"
        );
        let (frame_session, frames) = &attempt.frames[id as usize];
        assert_eq!(*frame_session, id);
        assert_eq!(frames.len() as u64, expected);
        assert_eq!(line["frames_attempted"], expected);
        assert_eq!(line["frames_completed"], expected);
        for (seq, frame) in (1_u64..).zip(frames) {
            assert_eq!(frame.status, STATUS_COMPLETED);
            assert!(frame.done_us >= frame.attempt_us);
            assert!(plan.sched_us(first_tick, seq) < plan.send_end_us);
        }
        // Never early, not late beyond scheduling noise, and the last frames
        // are no later than the first: the schedule is absolute.
        let lags = send_lags_us(&plan, first_tick, frames);
        assert_on_schedule(&format!("session {id}"), &lags);

        // Every message the server sent is there, in order: one partial per
        // 50 frames, then the close reply.
        let inbound = inbound_of(&attempt, id);
        assert_eq!(inbound.len() as u64, expected / 50 + 1, "{inbound:?}");
        assert!(inbound.is_sorted_by_key(|record| record.recv_us));
        let (close, partials) = inbound.split_last().unwrap();
        for (index, record) in (0_u64..).zip(partials) {
            assert_eq!((record.opcode, record.flags), (OPCODE_TEXT, 0));
            assert_eq!(record.close_code, 0);
            let ServerMessage::Partial(partial) =
                serde_json::from_slice(&record.payload).expect("stored payload is the raw JSON")
            else {
                panic!("expected a partial");
            };
            assert_eq!(partial.oldest_frame_seq, index * 50 + 1);
            assert_eq!(partial.newest_frame_seq, index * 50 + 50);
            // Received after its newest frame was sent.
            let newest = frames[(partial.newest_frame_seq - 1) as usize];
            assert!(record.recv_us >= newest.attempt_us);
        }
        assert_eq!(close.opcode, OPCODE_CLOSE);
        assert_eq!(close.close_code, CLOSE_CODE_NO_STATUS);
        assert!(u64::from(close.recv_us) >= us(&line["close_sent_us"]));
        assert!(u64::from(close.recv_us) <= us(&line["end_us"]));
    }
    // inbound.bin is grouped by session in id order.
    assert!(attempt.inbound.is_sorted_by_key(|record| record.session));

    // The audio on the wire is the seeded payload for (session, seq).
    let mut seen = seen.lock().unwrap().clone();
    seen.sort();
    let mut expected: Vec<[Vec<u8>; 2]> = (0..3)
        .map(|session| [1, 2].map(|seq| frame_payload_seeded(SEED, session, seq)))
        .collect();
    expected.sort();
    assert_eq!(seen, expected);
    std::fs::remove_dir_all(&out).unwrap();
}

/// Reads `start` and 25 frames, then stops reading for a second while still
/// sending a timestamped marker every 100 ms, then reads again until close.
async fn stalling_server(stream: DuplexStream) {
    let mut ws = accept_async(stream).await.unwrap();
    for _ in 0..26 {
        ws.next().await.unwrap().unwrap();
    }
    for marker in 0..10 {
        let text = format!("{marker} {}", monotonic_ns());
        ws.send(Message::Text(text.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    while let Some(Ok(_)) = ws.next().await {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_sends_do_not_delay_receive_timestamps() {
    let out = temp_dir("stall");
    let plan = plan(1, 0, 200, 2_000, 300);
    let (summary, attempt) = run_sealed(duplex_config(plan, &out, stalling_server)).await;
    assert_eq!(summary.ok_sessions(), 1, "{}", summary.line());

    let line = &attempt.sessions[0];
    let frames = &attempt.frames[0].1;
    // Nothing was skipped: the stalled ticks were sent late (catch-up).
    assert_eq!(
        frames.len() as u64,
        plan.frames_for_first_tick(us(&line["first_tick_us"]))
    );
    assert!(frames.iter().all(|frame| frame.status == STATUS_COMPLETED));
    let blocked: Vec<_> = frames
        .iter()
        .filter(|frame| frame.done_us - frame.attempt_us >= 100_000)
        .collect();
    assert!(
        !blocked.is_empty(),
        "no send blocked for 100 ms; longest {} us",
        frames
            .iter()
            .map(|frame| frame.done_us - frame.attempt_us)
            .max()
            .unwrap()
    );

    // Every marker was stamped within 50 ms of the server sending it, and
    // half of them within 5 ms, on the shared monotonic clock, including the
    // ones that arrived while a send was blocked. (In-memory transport: only
    // it can hold a send blocked for a chosen time. The bounds are scheduling
    // noise of a debug build under a parallel test run, not the recorder's
    // precision; a stamp taken after the blocked send returned would be
    // hundreds of milliseconds late.)
    let epoch_ns = us(&attempt.run["epoch"]["monotonic_ns"]);
    let markers: Vec<&ParsedInbound> = attempt
        .inbound
        .iter()
        .filter(|record| record.opcode == OPCODE_TEXT)
        .collect();
    assert_eq!(markers.len(), 10);
    let mut during_blocked_send = 0;
    let mut delays_us = Vec::new();
    for (index, record) in markers.iter().enumerate() {
        let text = std::str::from_utf8(&record.payload).unwrap();
        let (marker, sent_ns) = text.split_once(' ').unwrap();
        assert_eq!(marker, index.to_string());
        let sent_ns: u64 = sent_ns.parse().unwrap();
        let recv_ns = epoch_ns + u64::from(record.recv_us) * 1_000;
        let delay_ms = (recv_ns as f64 - sent_ns as f64) / 1e6;
        assert!(
            (-1.0..50.0).contains(&delay_ms),
            "marker {index} stamped {delay_ms:.3} ms after it was sent"
        );
        delays_us.push((delay_ms.max(0.0) * 1e3) as u64);
        during_blocked_send += usize::from(blocked.iter().any(|frame| {
            frame.attempt_us + 10_000 < record.recv_us && record.recv_us + 10_000 < frame.done_us
        }));
    }
    assert!(
        median(&delays_us) < 5_000,
        "marker stamp delays {delays_us:?} us"
    );
    assert!(
        during_blocked_send >= 2,
        "only {during_blocked_send} markers arrived strictly inside a blocked send"
    );
    std::fs::remove_dir_all(&out).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_that_never_answers_yields_connect_timeouts() {
    // Bound and listening, but nothing ever accepts: TCP connects into the
    // backlog and the WebSocket handshake never completes.
    let (listener, addr) = listen().await;
    let out = temp_dir("timeout");
    let mut config = config(addr, plan(3, 30, 100, 300, 100), &out);
    config.connect_timeout = Duration::from_millis(300);
    let (summary, attempt) = run_sealed(config).await;
    drop(listener);

    assert_eq!(summary.outcomes.get("connect_timeout"), Some(&3));
    assert_eq!(attempt.sessions.len(), 3);
    assert_eq!(attempt.frames.len(), 3);
    assert!(attempt.inbound.is_empty());
    for (id, line) in (0_u32..).zip(&attempt.sessions) {
        assert_eq!(line["session"], id);
        assert_eq!(line["outcome"], "connect_timeout");
        assert!(line["error"].as_str().unwrap().contains("timed out"));
        let started = us(&line["connect_start_us"]);
        assert!(started >= us(&line["planned_start_us"]));
        assert!(us(&line["end_us"]) >= started + 300_000);
        for key in [
            "connect_end_us",
            "start_sent_us",
            "first_tick_us",
            "close_sent_us",
        ] {
            assert!(line[key].is_null(), "{key} must be null: {line}");
        }
        assert_eq!(line["frames_attempted"], 0);
        assert_eq!(attempt.frames[id as usize], (id, vec![]));
    }
    std::fs::remove_dir_all(&out).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_connections_yield_connect_errors_and_ids_are_not_reused() {
    let (listener, addr) = listen().await;
    drop(listener);
    let out = temp_dir("refused");
    let config = config(addr, plan(2, 0, 100, 300, 100), &out);
    let (summary, attempt) = run_sealed(config.clone()).await;
    assert_eq!(summary.outcomes.get("connect_error"), Some(&2));
    for line in &attempt.sessions {
        assert_eq!(line["outcome"], "connect_error");
        assert!(line["error"].as_str().unwrap().starts_with("connect: "));
        assert!(line["connect_end_us"].is_null());
        assert!(!line["end_us"].is_null());
    }

    // The same attempt id again is refused, and the sealed files are intact.
    let error = record(config).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("never overwritten"),
        "{error:#}"
    );
    read_attempt(&summary.attempt_dir);
    std::fs::remove_dir_all(&out).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_plan_is_rejected_before_anything_is_created() {
    let (listener, addr) = listen().await;
    drop(listener);
    let out = temp_dir("budget");
    let mut config = config(addr, plan(4_000, 0, 100, 60_000, 100), &out);
    config.memory_budget_mb = 8;
    let error = record(config).await.unwrap_err();
    assert!(error.to_string().contains("--memory-budget-mb"), "{error}");
    assert!(!out.join("attempt").exists());
    std::fs::remove_dir_all(&out).unwrap();
}

/// Closes with 1003 after ten frames.
async fn closing_server(stream: TcpStream) {
    let mut ws = accept_async(stream).await.unwrap();
    for _ in 0..11 {
        ws.next().await.unwrap().unwrap();
    }
    let frame = CloseFrame {
        code: CloseCode::Unsupported,
        reason: "bad frame".into(),
    };
    ws.send(Message::Close(Some(frame))).await.unwrap();
    while let Some(Ok(_)) = ws.next().await {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_close_is_recorded_with_code_and_reason() {
    let (listener, addr) = listen().await;
    serve(listener, closing_server);
    let out = temp_dir("closed");
    let (summary, attempt) = run_sealed(config(addr, plan(1, 0, 100, 800, 100), &out)).await;
    assert_eq!(summary.outcomes.get("closed_by_server"), Some(&1));

    let line = &attempt.sessions[0];
    assert_eq!(line["outcome"], "closed_by_server");
    assert!(line["close_sent_us"].is_null());
    let frames = &attempt.frames[0].1;
    // It stopped well short of the 50 frames the plan allowed.
    assert!((10..30).contains(&frames.len()), "frames {}", frames.len());
    assert_eq!(line["frames_attempted"], frames.len() as u64);
    assert!(
        frames[..10]
            .iter()
            .all(|frame| frame.status == STATUS_COMPLETED)
    );
    let close = attempt.inbound.last().unwrap();
    assert_eq!(
        (close.opcode, close.close_code, close.payload.as_slice()),
        (OPCODE_CLOSE, 1_003, b"bad frame".as_slice())
    );
    std::fs::remove_dir_all(&out).unwrap();
}

/// Covers the `task_panic` path, which exists only where panics unwind: the
/// dev and test profiles. The release profile is `panic = "abort"`, where a
/// panic kills the recorder and nothing below applies; this test is not
/// compiled there and says nothing about it.
#[cfg(panic = "unwind")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_an_unwinding_build_a_panicking_session_is_reported_and_keeps_its_records() {
    let (listener, addr) = listen().await;
    let seen = SeenFrames::default();
    serve(listener, move |stream| {
        partial_server(stream, Arc::clone(&seen))
    });
    let out = temp_dir("panic");
    let mut config = config(addr, plan(3, 30, 100, 300, 100), &out);
    config.hooks.panic_session = Some(1);
    let (summary, attempt) = run_sealed(config).await;

    assert_eq!(summary.outcomes.get("task_panic"), Some(&1));
    assert_eq!(summary.ok_sessions(), 2);
    let line = &attempt.sessions[1];
    assert_eq!(line["outcome"], "task_panic");
    assert!(line["error"].as_str().unwrap().contains("injected"));
    // The frame sent before the panic is still in the artifact.
    assert_eq!(line["frames_attempted"], 1);
    assert_eq!(attempt.frames[1].1.len(), 1);
    assert_eq!(attempt.frames[1].1[0].status, STATUS_COMPLETED);
    assert!(!line["end_us"].is_null());
    std::fs::remove_dir_all(&out).unwrap();
}

/// Accepts the WebSocket, then never reads and never answers.
async fn silent_server(stream: DuplexStream) {
    let ws = accept_async(stream).await.unwrap();
    tokio::time::sleep(Duration::from_secs(30)).await;
    drop(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_that_stays_blocked_times_out_with_status_2() {
    let out = temp_dir("sendtimeout");
    let mut config = duplex_config(plan(1, 0, 100, 3_000, 100), &out, silent_server);
    config.send_timeout = Duration::from_millis(300);
    let (summary, attempt) = run_sealed(config).await;
    assert_eq!(
        summary.outcomes.get("send_timeout"),
        Some(&1),
        "{}",
        summary.line()
    );

    let frames = &attempt.frames[0].1;
    let (last, sent) = frames.split_last().unwrap();
    assert!(sent.iter().all(|frame| frame.status == STATUS_COMPLETED));
    assert_eq!(last.status, STATUS_TIMED_OUT);
    assert_ne!(last.status, STATUS_FAILED);
    assert!(last.done_us - last.attempt_us >= 300_000);
    let line = &attempt.sessions[0];
    assert_eq!(line["frames_attempted"], frames.len() as u64);
    assert_eq!(line["frames_completed"], sent.len() as u64);
    std::fs::remove_dir_all(&out).unwrap();
}

/// A session's index, as the test servers and `inbound_of` name it.
const FLOODED: usize = 0;
const NEIGHBOUR: usize = 1;

/// The timed flood stops after this many messages even if its time is not
/// up, so the test that lifts the cap knows how much room to preallocate.
const FLOOD_MAX_MESSAGES: u64 = 1_200_000;

/// Session 0: 25 frames of audio, then small text frames as fast as the
/// socket takes them, for `flood_for` or [`FLOOD_MAX_MESSAGES`] (with
/// `None`: until the client hangs up), then quiet. Every other session is
/// answered honestly.
async fn flood_server(stream: TcpStream, sessions: usize, flood_for: Option<Duration>) {
    let (mut ws, session) = accept_session(stream, sessions).await;
    if session != FLOODED {
        return answer_partials(ws, 1).await;
    }
    read_messages(&mut ws, 24).await;
    let started = Instant::now();
    let mut sent = 0_u64;
    'flood: while flood_for
        .is_none_or(|limit| started.elapsed() < limit && sent < FLOOD_MAX_MESSAGES)
    {
        sent += 64;
        for _ in 0..64 {
            if ws.feed(Message::Text("x".into())).await.is_err() {
                break 'flood;
            }
        }
        if ws.flush().await.is_err() {
            break;
        }
    }
    read_to_end(&mut ws).await;
}

fn frames_of(attempt: &ParsedAttempt, session: usize) -> &[ParsedFrame] {
    &attempt.frames[session].1
}

fn lags_of(attempt: &ParsedAttempt, plan: &Plan, session: usize) -> Vec<u64> {
    let first_tick = us(&attempt.sessions[session]["first_tick_us"]);
    send_lags_us(plan, first_tick, frames_of(attempt, session))
}

/// Contract §7.7, fairness: a socket that stays readable must not stop the
/// send timer. Real TCP; the inbound cap is lifted so the flood can last.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flooded_session_keeps_sending_on_schedule() {
    let (listener, addr) = listen().await;
    serve(listener, |stream| {
        flood_server(stream, 2, Some(Duration::from_millis(1_000)))
    });
    let out = temp_dir("flood");
    let plan = plan_with(2, 0, 10, 2_500, 200);
    let mut config = config(addr, plan, &out);
    // Room for the whole flood plus the honest traffic, preallocated, so no
    // buffer grows while the schedule is being measured.
    config.hooks.inbound_limits = Some(InboundLimits {
        inbound_max_messages: FLOOD_MAX_MESSAGES + 1_024,
        inbound_max_payload_bytes: 4 * 1_024 * 1_024,
    });
    let (summary, attempt) = run_sealed(config).await;
    assert_eq!(summary.ok_sessions(), 2, "{}", summary.line());
    assert_eq!(summary.counters.buffer_regrowths, 0);

    // It was a flood: tens of thousands of messages, back to back, for a
    // large multiple of the 50 ms the sends are held to below.
    let flood = inbound_of(&attempt, FLOODED as u32);
    let flood: Vec<&ParsedInbound> = flood
        .into_iter()
        .filter(|record| record.opcode == OPCODE_TEXT && record.payload == b"x")
        .collect();
    let (first, last) = (flood[0].recv_us, flood[flood.len() - 1].recv_us);
    let window_us = u64::from(last - first);
    assert!(
        flood.len() >= 20_000 && window_us >= 300_000,
        "not much of a flood: {} messages over {window_us} us",
        flood.len()
    );

    // Throughout it the flooded session stayed on schedule, so one frame per
    // 20 ms went out inside the window. On a slow machine the backlog is still
    // being read after the last planned frame, so the window ends there.
    let frames = frames_of(&attempt, FLOODED);
    assert_eq!(
        frames.len() as u64,
        plan.frames_for_first_tick(us(&attempt.sessions[FLOODED]["first_tick_us"]))
    );
    assert!(frames.iter().all(|frame| frame.status == STATUS_COMPLETED));
    let lags = lags_of(&attempt, &plan, FLOODED);
    let sent_during_flood = frames
        .iter()
        .filter(|frame| (first..=last).contains(&frame.attempt_us))
        .count() as u64;
    eprintln!(
        "flood: {} messages over {:.0} ms; flooded session lag max {} us, median {} us; {} frames sent during the flood; neighbour lag max {} us",
        flood.len(),
        window_us as f64 / 1e3,
        lags.iter().max().unwrap(),
        median(&lags),
        sent_during_flood,
        lags_of(&attempt, &plan, NEIGHBOUR).iter().max().unwrap(),
    );
    assert_on_schedule("flooded session", &lags);
    let sending_us = u64::from(last.min(frames[frames.len() - 1].attempt_us) - first);
    assert!(
        sending_us >= 300_000,
        "only {sending_us} us of sending overlaps the flood"
    );
    assert!(
        sent_during_flood + 3 >= sending_us / 20_000,
        "only {sent_during_flood} frames sent in the {sending_us} us of sending during the flood"
    );

    // The neighbour never noticed.
    let neighbour = lags_of(&attempt, &plan, NEIGHBOUR);
    assert_on_schedule("neighbour", &neighbour);
    assert_eq!(
        inbound_of(&attempt, NEIGHBOUR as u32).len(),
        frames_of(&attempt, NEIGHBOUR).len() / 50 + 1
    );
    std::fs::remove_dir_all(&out).unwrap();
}

/// Contract §7.7, inbound cap, with the production limits and real TCP: an
/// endless flood ends that session as `inbound_overflow` with exactly the
/// cap recorded, and the session next to it is unaffected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_endless_flood_ends_the_session_at_the_inbound_cap() {
    let (listener, addr) = listen().await;
    serve(listener, |stream| flood_server(stream, 2, None));
    let out = temp_dir("overflow");
    let plan = plan_with(2, 0, 10, 2_500, 200);
    let (summary, attempt) = run_sealed(config(addr, plan, &out)).await;
    assert_eq!(summary.outcomes.get("inbound_overflow"), Some(&1));
    assert_eq!(summary.ok_sessions(), 1, "{}", summary.line());

    // The cap is in run.json and is the contract's max(4096, 8 x ticks / 50).
    assert_eq!(
        attempt.run["limits"],
        serde_json::json!({"inbound_max_messages": 4_096, "inbound_max_payload_bytes": 8_388_608})
    );

    let line = &attempt.sessions[FLOODED];
    assert_eq!(line["outcome"], "inbound_overflow", "{line}");
    let error = line["error"].as_str().unwrap();
    assert!(error.contains("4096 messages"), "{error}");
    assert!(line["close_sent_us"].is_null());

    // Bounded records and bytes: exactly the cap, nothing of the rest.
    let flood = inbound_of(&attempt, FLOODED as u32);
    assert_eq!(flood.len(), 4_096);
    assert!(flood.iter().all(|record| record.payload == b"x"));
    let inbound_bin = std::fs::metadata(summary.attempt_dir.join("inbound.bin")).unwrap();
    assert!(inbound_bin.len() < 100_000, "{} bytes", inbound_bin.len());
    assert!(summary.counters.inbound_bytes < 10_000);

    // It ended when the cap was hit, not at the end of the plan, and until
    // then it was on schedule.
    let end_us = us(&line["end_us"]);
    let overflow_after_us = end_us - u64::from(flood[0].recv_us);
    assert!(end_us >= u64::from(flood[4_095].recv_us));
    assert!(end_us < 1_500_000, "ended at {end_us} us");
    let frames = frames_of(&attempt, FLOODED);
    assert!((25..60).contains(&frames.len()), "frames {}", frames.len());
    assert_on_schedule("flooded session", &lags_of(&attempt, &plan, FLOODED));

    // The neighbour ran its whole plan, on schedule, and got every partial.
    let neighbour = &attempt.sessions[NEIGHBOUR];
    assert_eq!(neighbour["outcome"], "ok", "{neighbour}");
    let frames = frames_of(&attempt, NEIGHBOUR);
    assert_eq!(
        frames.len() as u64,
        plan.frames_for_first_tick(us(&neighbour["first_tick_us"]))
    );
    assert!(frames.iter().all(|frame| frame.status == STATUS_COMPLETED));
    let lags = lags_of(&attempt, &plan, NEIGHBOUR);
    assert_on_schedule("neighbour", &lags);
    assert_eq!(
        inbound_of(&attempt, NEIGHBOUR as u32).len(),
        frames.len() / 50 + 1
    );
    eprintln!(
        "overflow: flooded session ended {overflow_after_us} us after the flood began with {} records, inbound.bin {} bytes, peak RSS {} MiB; neighbour lag max {} us",
        flood.len(),
        inbound_bin.len(),
        summary.process.peak_rss_bytes >> 20,
        lags.iter().max().unwrap(),
    );
    std::fs::remove_dir_all(&out).unwrap();
}

/// 200 binary messages of 64 KiB after five frames.
async fn big_message_server(stream: TcpStream) {
    let (mut ws, _session) = accept_session(stream, 1).await;
    read_messages(&mut ws, 4).await;
    for _ in 0..200 {
        let big = vec![0xAB_u8; MAX_STORED_PAYLOAD];
        if ws.send(Message::Binary(big.into())).await.is_err() {
            break;
        }
    }
    read_to_end(&mut ws).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_inbound_cap_also_limits_payload_bytes() {
    let (listener, addr) = listen().await;
    serve(listener, big_message_server);
    let out = temp_dir("bytecap");
    let (summary, attempt) = run_sealed(config(addr, plan_with(1, 0, 0, 2_000, 200), &out)).await;
    assert_eq!(summary.outcomes.get("inbound_overflow"), Some(&1));
    // 8 MiB is exactly 128 messages of 64 KiB; the 129th is refused.
    assert_eq!(attempt.inbound.len(), 128);
    assert_eq!(summary.counters.inbound_bytes, 8 * 1_024 * 1_024);
    assert_eq!(summary.counters.truncated_messages, 0);
    assert!(
        attempt
            .inbound
            .iter()
            .all(|record| record.opcode == OPCODE_BINARY && record.flags == 0)
    );
    std::fs::remove_dir_all(&out).unwrap();
}

/// Once no audio has arrived for 100 ms the client has stopped sending and
/// is draining: close normally, with a reason.
async fn closes_during_drain_server(stream: TcpStream) {
    let (mut ws, _session) = accept_session(stream, 1).await;
    while let Ok(Some(Ok(_))) = tokio::time::timeout(Duration::from_millis(100), ws.next()).await {}
    let frame = CloseFrame {
        code: CloseCode::Normal,
        reason: "done".into(),
    };
    ws.send(Message::Close(Some(frame))).await.unwrap();
    read_to_end(&mut ws).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_close_during_the_drain_is_recorded_as_such() {
    let (listener, addr) = listen().await;
    serve(listener, closes_during_drain_server);
    let out = temp_dir("drainclose");
    // 0.6 s of sending, then a 1.5 s drain for the close to land in.
    let plan = plan_with(1, 0, 0, 600, 1_500);
    let (summary, attempt) = run_sealed(config(addr, plan, &out)).await;
    assert_eq!(summary.outcomes.get("closed_by_server"), Some(&1));

    let line = &attempt.sessions[0];
    assert_eq!(line["outcome"], "closed_by_server");
    assert_eq!(line["error"], "server sent close");
    // The recorder had not sent its own Close; the session ended inside the
    // drain window, after every planned frame had been sent.
    assert!(line["close_sent_us"].is_null());
    let end_us = us(&line["end_us"]);
    assert!(
        (plan.send_end_us..plan.drain_end_us()).contains(&end_us),
        "ended at {end_us} us"
    );
    let frames = frames_of(&attempt, 0);
    assert_eq!(
        frames.len() as u64,
        plan.frames_for_first_tick(us(&line["first_tick_us"]))
    );
    assert!(frames.iter().all(|frame| frame.status == STATUS_COMPLETED));
    let close = attempt.inbound.last().unwrap();
    assert_eq!(
        (close.opcode, close.close_code, close.payload.as_slice()),
        (OPCODE_CLOSE, 1_000, b"done".as_slice())
    );
    assert!(u64::from(close.recv_us) >= plan.send_end_us);
    assert!(u64::from(close.recv_us) <= end_us);
    std::fs::remove_dir_all(&out).unwrap();
}

/// What the odd-message server observed coming back from the recorder.
type SawPong = Arc<Mutex<Option<Vec<u8>>>>;

/// After five frames: a 70 000-byte text, a ping, an unsolicited pong, and a
/// text split over three WebSocket frames. Then honest partials.
async fn odd_message_server(stream: TcpStream, saw_pong: SawPong) {
    let (mut ws, _session) = accept_session(stream, 1).await;
    read_messages(&mut ws, 4).await;
    let long = "a".repeat(70_000);
    ws.send(Message::Text(long.into())).await.unwrap();
    ws.send(Message::Ping(b"hb".as_slice().into()))
        .await
        .unwrap();
    ws.send(Message::Pong(b"unasked".as_slice().into()))
        .await
        .unwrap();
    let text = OpCode::Data(Data::Text);
    let more = OpCode::Data(Data::Continue);
    for (piece, opcode, last) in [
        ("frag", text, false),
        ("men", more, false),
        ("ted", more, true),
    ] {
        let frame = Frame::message(piece.as_bytes().to_vec(), opcode, last);
        ws.send(Message::Frame(frame)).await.unwrap();
    }
    let mut frames = 5_u64;
    while let Some(Ok(message)) = ws.next().await {
        match message {
            Message::Pong(data) => *saw_pong.lock().unwrap() = Some(data.to_vec()),
            Message::Binary(_) => {
                frames += 1;
                if frames.is_multiple_of(50) {
                    let partial = partial_json(frames - 49, frames);
                    ws.send(Message::Text(partial.into())).await.unwrap();
                }
            }
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn truncated_ping_pong_and_fragmented_messages_are_recorded_raw() {
    let (listener, addr) = listen().await;
    let saw_pong = SawPong::default();
    let server_saw_pong = Arc::clone(&saw_pong);
    serve(listener, move |stream| {
        odd_message_server(stream, Arc::clone(&server_saw_pong))
    });
    let out = temp_dir("odd");
    let plan = plan_with(1, 0, 0, 1_100, 200);
    let (summary, attempt) = run_sealed(config(addr, plan, &out)).await;
    assert_eq!(summary.ok_sessions(), 1, "{}", summary.line());
    assert_eq!(summary.counters.truncated_messages, 1);
    assert_eq!(attempt.run["counters"]["truncated_messages"], 1);

    let inbound = &attempt.inbound;
    assert!(inbound.is_sorted_by_key(|record| record.recv_us));
    // Truncated: flagged, cut at exactly 64 KiB, the kept bytes intact.
    let long = &inbound[0];
    assert_eq!((long.opcode, long.flags), (OPCODE_TEXT, FLAG_TRUNCATED));
    assert_eq!(long.payload.len(), MAX_STORED_PAYLOAD);
    assert!(long.payload.iter().all(|&byte| byte == b'a'));
    // Ping and pong: recorded with their payloads, not flagged.
    assert_eq!(
        (inbound[1].opcode, inbound[1].flags, &inbound[1].payload[..]),
        (OPCODE_PING, 0, b"hb".as_slice())
    );
    assert_eq!(
        (inbound[2].opcode, inbound[2].flags, &inbound[2].payload[..]),
        (OPCODE_PONG, 0, b"unasked".as_slice())
    );
    // Fragments arrive as the one message they are.
    assert_eq!(
        (inbound[3].opcode, inbound[3].flags, &inbound[3].payload[..]),
        (OPCODE_TEXT, 0, b"fragmented".as_slice())
    );
    // The session carried on: one partial (50 frames), then the close reply.
    assert_eq!(inbound.len(), 6, "{:?}", &inbound[4..]);
    assert_eq!(inbound[4].opcode, OPCODE_TEXT);
    assert!(inbound[4].payload.starts_with(br#"{"type":"partial""#));
    assert_eq!(inbound[5].opcode, OPCODE_CLOSE);
    // And the ping was answered on the wire, with the ping's payload.
    assert_eq!(saw_pong.lock().unwrap().as_deref(), Some(b"hb".as_slice()));
    let frames = frames_of(&attempt, 0);
    assert!(frames.iter().all(|frame| frame.status == STATUS_COMPLETED));
    assert_on_schedule("session", &lags_of(&attempt, &plan, 0));
    std::fs::remove_dir_all(&out).unwrap();
}

/// Takes the handshake and `start`, then never reads again and never
/// answers, so the recorder's Close gets no reply. Loopback buffers absorb
/// the second of audio these tests send.
async fn deaf_server(stream: TcpStream) {
    let (ws, _session) = accept_session(stream, 1).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    drop(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unanswered_close_ends_as_close_grace_timeout() {
    let (listener, addr) = listen().await;
    serve(listener, deaf_server);
    let out = temp_dir("closegrace");
    let plan = plan_with(1, 0, 0, 500, 200);
    let mut config = config(addr, plan, &out);
    config.close_grace = Duration::from_millis(300);
    let (summary, attempt) = run_sealed(config).await;
    assert_eq!(
        summary.outcomes.get("close_grace_timeout"),
        Some(&1),
        "{}",
        summary.line()
    );

    let line = &attempt.sessions[0];
    assert!(line["error"].as_str().unwrap().contains("did not close"));
    let close_sent = us(&line["close_sent_us"]);
    let waited = us(&line["end_us"]) - close_sent;
    assert!(close_sent >= plan.drain_end_us());
    assert!((300_000..500_000).contains(&waited), "waited {waited} us");
    // Every frame went out and nothing came back.
    let frames = frames_of(&attempt, 0);
    assert_eq!(
        frames.len() as u64,
        plan.frames_for_first_tick(us(&line["first_tick_us"]))
    );
    assert!(frames.iter().all(|frame| frame.status == STATUS_COMPLETED));
    assert!(attempt.inbound.is_empty());
    std::fs::remove_dir_all(&out).unwrap();
}

/// In-memory transport (a send has to stay blocked): the peer stops reading,
/// the send timeout is longer than the run, so the whole-session deadline is
/// what ends it, with a frame still in flight.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_past_its_deadline_ends_as_session_timeout() {
    let out = temp_dir("sessiontimeout");
    let plan = plan_with(1, 0, 0, 500, 200);
    let mut config = duplex_config(plan, &out, silent_server);
    config.send_timeout = Duration::from_secs(30);
    config.close_grace = Duration::from_millis(100);
    config.session_grace = Duration::ZERO;
    let (summary, attempt) = run_sealed(config).await;
    assert_eq!(
        summary.outcomes.get("session_timeout"),
        Some(&1),
        "{}",
        summary.line()
    );

    // Deadline: drain end + close grace + session grace.
    let deadline_us = plan.drain_end_us() + 100_000;
    let line = &attempt.sessions[0];
    assert_eq!(line["error"], "whole-session deadline elapsed");
    let end_us = us(&line["end_us"]);
    assert!(
        (deadline_us..deadline_us + 200_000).contains(&end_us),
        "ended at {end_us} us, deadline {deadline_us}"
    );
    assert!(line["close_sent_us"].is_null());
    // The frame that was blocked when the deadline came is recorded as
    // timed out at that moment; the ones before it had completed.
    let (last, sent) = frames_of(&attempt, 0).split_last().unwrap();
    assert!(sent.iter().all(|frame| frame.status == STATUS_COMPLETED));
    assert_eq!(last.status, STATUS_TIMED_OUT);
    assert_eq!(u64::from(last.done_us), end_us);
    assert_eq!(line["frames_completed"], sent.len() as u64);
    std::fs::remove_dir_all(&out).unwrap();
}

/// Contract §7.7: a stopped run writes what it has, marked incomplete, with
/// no manifest. Three sessions ramped a second apart are stopped at 1.5 s:
/// two are streaming, one has not started. (The signal itself is tested
/// against the real binary in `src/bin/stt-record.rs`.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_run_writes_what_it_has_without_a_manifest() {
    let (listener, addr) = listen().await;
    let seen = SeenFrames::default();
    serve(listener, move |stream| {
        partial_server(stream, Arc::clone(&seen))
    });
    let out = temp_dir("stopped");
    let plan = plan_with(3, 3_000, 0, 20_000, 5_000);
    let started = Instant::now();
    let stop = async {
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        "TEST"
    };
    let summary = record_until(config(addr, plan, &out), stop).await.unwrap();
    // It stopped when told to, not 28 s later.
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(summary.stopped_by, Some("TEST"));
    assert_eq!(summary.outcomes.get("interrupted"), Some(&3));
    assert!(summary.line().contains("NOT SEALED"), "{}", summary.line());

    let attempt = read_incomplete_attempt(&summary.attempt_dir);
    assert_eq!(attempt.sessions.len(), 3);
    for (id, line) in attempt.sessions.iter().enumerate() {
        assert_eq!(line["outcome"], "interrupted", "{line}");
        assert_eq!(line["error"], "recorder stopped before the session ended");
        let end_us = us(&line["end_us"]);
        assert!((1_500_000..2_500_000).contains(&end_us), "{line}");
        assert!(line["close_sent_us"].is_null());
        assert_eq!(line["frames_attempted"], frames_of(&attempt, id).len());
    }
    // Session 0 had been streaming for 1.5 s (75 ticks) and had its first
    // partial; session 1 for 0.5 s; session 2 was still waiting to start.
    let counts: Vec<usize> = (0..3).map(|id| frames_of(&attempt, id).len()).collect();
    assert!((60..=80).contains(&counts[0]), "{counts:?}");
    assert!((10..=30).contains(&counts[1]), "{counts:?}");
    assert_eq!(counts[2], 0);
    assert!(attempt.sessions[2]["connect_start_us"].is_null());
    let partials = inbound_of(&attempt, 0);
    assert_eq!(partials.len(), 1);
    assert!(partials[0].payload.starts_with(br#"{"type":"partial""#));
    // Frames recorded before the stop are intact; at most the last one of a
    // session was in flight and is marked failed.
    for id in 0..2 {
        let (last, sent) = frames_of(&attempt, id).split_last().unwrap();
        assert!(sent.iter().all(|frame| frame.status == STATUS_COMPLETED));
        assert!(matches!(last.status, STATUS_COMPLETED | STATUS_FAILED));
    }
    std::fs::remove_dir_all(&out).unwrap();
}

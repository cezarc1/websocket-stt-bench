//! In-process tests: both listeners bound to port 0, driven over real TCP
//! with a minimal HTTP/1.1 client (no client crate, so closing the socket
//! mid-request is exactly what a timed-out gateway does).

use std::{collections::HashMap, net::SocketAddr, time::Duration};

use axum::{
    body::Bytes,
    http::{HeaderMap, StatusCode},
};
use stt_stub::{
    compute_stub, fingerprint64, keyed_transcript,
    ledger::{
        HEADER_BYTES, Header, NOT_REACHED, RECORD_BYTES, Record, STATUS_ABANDONED, STATUS_OK,
        STATUS_REJECTED,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

use crate::{
    admin, clock,
    delay::{self, DelayParams},
    server::{self, AppState, Config, Shared, infer_for_test},
};

struct TestServer {
    infer: SocketAddr,
    admin: SocketAddr,
    state: AppState,
}

fn config(model_delay_ms: f64, max_concurrent: usize, ledger_capacity: usize) -> Config {
    Config {
        default_cpu_passes: 4,
        delay: DelayParams {
            model_delay_ms,
            jitter_sigma: 0.15,
            longtail_prob: 0.0,
            longtail_mult: 3.0,
            batch_wait_max_ms: 2.0,
        },
        max_concurrent,
        ledger_capacity,
    }
}

async fn start(config: Config) -> TestServer {
    let state = Shared::new(config);
    let infer_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let admin_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let infer = infer_listener.local_addr().expect("addr");
    let admin = admin_listener.local_addr().expect("addr");
    tokio::spawn({
        let app = server::router(state.clone());
        async move { axum::serve(infer_listener, app).await }
    });
    tokio::spawn({
        let app = admin::router(state.clone());
        async move { axum::serve(admin_listener, app).await }
    });
    TestServer {
        infer,
        admin,
        state,
    }
}

/// Deterministic 16-bit PCM, different for every `tag`.
fn pcm(tag: u64, samples: usize) -> Vec<u8> {
    let mut state = tag.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..samples)
        .flat_map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 48) as i16).to_le_bytes()
        })
        .collect()
}

async fn send_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nhost: test\r\nconnection: close\r\ncontent-length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.expect("write head");
    stream.write_all(body).await.expect("write body");
    stream
}

/// One request on its own connection; returns status, lowercased headers, body.
async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let mut stream = send_request(addr, method, path, headers, body).await;
    let mut raw = Vec::new();
    // A server that answers without reading the request body (a 404) may
    // reset the connection after its response; what was received before the
    // reset is still checked against content-length below.
    if let Err(error) = stream.read_to_end(&mut raw).await {
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
    }
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("header terminator");
    let head = std::str::from_utf8(&raw[..split]).expect("utf-8 head");
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .expect("status line");
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let body = raw[split + 4..].to_vec();
    if let Some(length) = headers.get("content-length") {
        assert_eq!(length.parse::<usize>().expect("length"), body.len());
    }
    (status, headers, body)
}

async fn infer(server: &TestServer, body: &[u8]) -> (u16, serde_json::Value) {
    let (status, _, raw) = http(server.infer, "POST", "/infer", &[], body).await;
    let json = serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null);
    (status, json)
}

async fn set_epoch(server: &TestServer, body: &str) -> (u16, Vec<u8>) {
    let (status, _, raw) = http(server.admin, "POST", "/admin/epoch", &[], body.as_bytes()).await;
    (status, raw)
}

async fn status(server: &TestServer) -> serde_json::Value {
    let (code, _, raw) = http(server.admin, "GET", "/admin/status", &[], &[]).await;
    assert_eq!(code, 200);
    serde_json::from_slice(&raw).expect("status json")
}

async fn fetch_ledger(server: &TestServer) -> (Header, Vec<Record>) {
    let (code, headers, raw) = http(server.admin, "GET", "/admin/ledger", &[], &[]).await;
    assert_eq!(code, 200);
    assert_eq!(headers["content-type"], "application/octet-stream");
    let (head, rest) = raw.split_at(HEADER_BYTES);
    let header = Header::decode(head.try_into().expect("40 bytes")).expect("magic");
    assert_eq!(rest.len() % RECORD_BYTES, 0);
    let records: Vec<Record> = rest
        .chunks_exact(RECORD_BYTES)
        .map(|chunk| {
            assert_eq!(chunk[47], 0, "reserved byte");
            Record::decode(chunk.try_into().expect("48 bytes"))
        })
        .collect();
    assert_eq!(header.record_count as usize, records.len());
    (header, records)
}

async fn wait_for_records(server: &TestServer, wanted: u64) {
    for _ in 0..400 {
        if status(server).await["records"] == wanted {
            return;
        }
        sleep(Duration::from_millis(5)).await;
    }
    panic!("ledger never reached {wanted} records");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn default_response_is_todays_stub_output() {
    let server = start(config(1.0, 64, 16)).await;
    let body = pcm(1, 16_000);
    let expected = compute_stub(&body, 4);

    let (code, json) = infer(&server, &body).await;
    assert_eq!(code, 200);
    assert_eq!(
        json,
        serde_json::json!({
            "rms": expected.rms,
            "zero_crossings": expected.zero_crossings,
            "checksum": expected.checksum,
            "samples": expected.samples,
            "transcript": expected.transcript,
            "audio_bytes": expected.audio_bytes,
        })
    );
    // Same key set as before the witness was added: the schema is unchanged.
    assert_eq!(json.as_object().expect("object").len(), 6);

    // One 640-byte frame of silence: the conformance golden's shape.
    let frame = vec![0_u8; 640];
    let (_, json) = infer(&server, &frame).await;
    assert_eq!(json["transcript"], compute_stub(&frame, 4).transcript);

    // `x-cpu-passes` still overrides the default.
    let (code, _, raw) = http(
        server.infer,
        "POST",
        "/infer",
        &[("x-cpu-passes", "1")],
        &body,
    )
    .await;
    assert_eq!(code, 200);
    let json: serde_json::Value = serde_json::from_slice(&raw).expect("json");
    assert_eq!(json["checksum"], compute_stub(&body, 1).checksum);
    assert_eq!(json["samples"], 16_000);

    let (code, _, raw) = http(server.infer, "GET", "/health", &[], &[]).await;
    assert_eq!((code, raw.as_slice()), (200, &b"ok"[..]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ledger_witnesses_every_request() {
    let server = start(config(5.0, 64, 1_000)).await;
    let secret = 0x5EED_CAFE_F00D_1234_u64;
    let seed = 0x0000_0000_00C0_FFEE_u64;

    // A request from before the epoch must not survive the reset.
    assert_eq!(infer(&server, &pcm(99, 320)).await.0, 200);
    assert_eq!(status(&server).await["records"], 1);

    let before_ns = clock::monotonic_ns();
    let before_real_ns = clock::realtime_ns();
    let (code, raw) = set_epoch(
        &server,
        r#"{"attempt_id":"itest-1","run_secret":"0x5EEDCAFEF00D1234","delay_seed":"12648430"}"#,
    )
    .await;
    assert_eq!(code, 200);
    let after_ns = clock::monotonic_ns();
    let reply = String::from_utf8(raw).expect("utf-8");
    // The secret never comes back, in hex or decimal.
    assert!(!reply.to_ascii_lowercase().contains("5eedcafe"));
    assert!(!reply.contains(&secret.to_string()));

    let bodies: Vec<Vec<u8>> = (0..6_u64)
        .map(|i| pcm(i, 16_000 + 320 * i as usize))
        .collect();
    let mut keyed_differs = 0;
    for body in &bodies {
        let (code, json) = infer(&server, body).await;
        assert_eq!(code, 200);
        let stub = compute_stub(body, 4);
        assert_eq!(json["checksum"], stub.checksum);
        assert_eq!(json["transcript"], keyed_transcript(stub.checksum, secret));
        keyed_differs += usize::from(json["transcript"] != stub.transcript);
    }
    assert!(keyed_differs >= 3, "the secret must change the transcripts");

    let odd = vec![1_u8; 641];
    let (code, _, _) = http(
        server.infer,
        "POST",
        "/infer",
        &[("x-cpu-passes", "2")],
        &odd,
    )
    .await;
    assert_eq!(code, 400);

    let counters = status(&server).await;
    assert_eq!(
        counters,
        serde_json::json!({
            "attempt_id": "itest-1",
            "records": 7,
            "overflow": 0,
            "capacity": 1_000,
            "inflight": 0,
            "max_concurrent": 64,
        })
    );

    let (header, records) = fetch_ledger(&server).await;
    assert_eq!(header.overflow_count, 0);
    assert!((before_ns..=after_ns).contains(&header.epoch_monotonic_ns));
    assert!(header.epoch_realtime_ns >= before_real_ns);
    assert_eq!(records.len(), 7);

    // Sequential requests: push order is arrival order.
    assert!(
        records
            .windows(2)
            .all(|pair| pair[0].arrive_us <= pair[1].arrive_us)
    );
    let now_us = (clock::monotonic_ns() - header.epoch_monotonic_ns) / 1_000;

    for (body, record) in bodies.iter().zip(&records) {
        let stub = compute_stub(body, 4);
        assert_eq!(record.status, STATUS_OK);
        assert_eq!(record.fingerprint, fingerprint64(body));
        assert_eq!(record.checksum, stub.checksum);
        assert_eq!(record.audio_bytes as usize, body.len());
        assert_eq!(record.cpu_passes, 4);
        assert_eq!(
            record.requested_delay_us,
            delay::sample_us(
                &server.state.config.delay,
                seed,
                stub.checksum,
                stub.audio_bytes
            )
        );
        assert!(record.d_admit_us <= record.d_compute_start_us);
        assert!(record.d_compute_start_us <= record.d_compute_end_us);
        assert!(record.d_compute_end_us <= record.d_done_us);
        assert_ne!(record.d_done_us, NOT_REACHED);
        // The simulated delay really was slept, after the compute.
        assert!(record.d_done_us - record.d_compute_end_us >= record.requested_delay_us);
        assert!(record.requested_delay_us >= 2_000, "{record:?}");
        assert!(record.arrive_us + u64::from(record.d_done_us) <= now_us);
    }

    let rejected = records[6];
    assert_eq!(rejected.status, STATUS_REJECTED);
    assert_eq!(rejected.audio_bytes, 641);
    assert_eq!(rejected.cpu_passes, 2);
    assert_eq!(rejected.d_admit_us, NOT_REACHED);
    assert_eq!(rejected.d_compute_start_us, NOT_REACHED);
    assert_eq!(rejected.d_compute_end_us, NOT_REACHED);
    assert_eq!(rejected.requested_delay_us, NOT_REACHED);
    assert!(rejected.d_done_us < 1_000_000);
    assert_eq!((rejected.fingerprint, rejected.checksum), (0, 0));

    // A new epoch clears everything and goes back to the legacy transcript.
    let (code, _) = set_epoch(
        &server,
        r#"{"attempt_id":"itest-2","run_secret":"0","delay_seed":"0x0"}"#,
    )
    .await;
    assert_eq!(code, 200);
    let (second, records) = fetch_ledger(&server).await;
    assert!(records.is_empty());
    assert!(second.epoch_monotonic_ns > header.epoch_monotonic_ns);
    let (_, json) = infer(&server, &bodies[0]).await;
    assert_eq!(json["transcript"], compute_stub(&bodies[0], 4).transcript);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_epoch_body_changes_nothing_and_echoes_nothing() {
    let server = start(config(1.0, 64, 16)).await;
    assert_eq!(infer(&server, &pcm(3, 320)).await.0, 200);
    let (code, raw) = set_epoch(
        &server,
        r#"{"attempt_id":"x","run_secret":"0xNOTHEX5EC2E7","delay_seed":"1"}"#,
    )
    .await;
    assert_eq!(code, 400);
    assert!(!String::from_utf8_lossy(&raw).contains("5EC2E7"));
    let counters = status(&server).await;
    assert_eq!(counters["records"], 1);
    assert_eq!(counters["attempt_id"], "");

    // The admin routes are not reachable on the gateway-facing port.
    for path in ["/admin/status", "/admin/ledger"] {
        assert_eq!(http(server.infer, "GET", path, &[], &[]).await.0, 404);
    }
    assert_eq!(
        http(server.infer, "POST", "/admin/epoch", &[], b"{}")
            .await
            .0,
        404
    );
    assert_eq!(
        http(server.admin, "POST", "/infer", &[], &[0, 0]).await.0,
        404
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_cancelled_mid_sleep_is_recorded_as_abandoned() {
    // ~800 ms simulated delay; the client hangs up after 100 ms.
    let server = start(config(800.0, 64, 16)).await;
    let body = pcm(7, 16_000);
    let stream = send_request(server.infer, "POST", "/infer", &[], &body).await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(status(&server).await["inflight"], 1);
    assert_eq!(status(&server).await["records"], 0);
    drop(stream);

    wait_for_records(&server, 1).await;
    let (_, records) = fetch_ledger(&server).await;
    let record = records[0];
    assert_eq!(record.status, STATUS_ABANDONED);
    // It got through compute before the client went away…
    assert_eq!(record.fingerprint, fingerprint64(&body));
    assert_eq!(record.checksum, compute_stub(&body, 4).checksum);
    assert!(record.d_admit_us <= record.d_compute_start_us);
    assert!(record.d_compute_start_us <= record.d_compute_end_us);
    assert_ne!(record.d_compute_end_us, NOT_REACHED);
    // …and was dropped during the sleep: done is the abandonment time.
    assert!(record.requested_delay_us > 400_000, "{record:?}");
    assert!(record.d_done_us >= 100_000, "{record:?}");
    assert!(
        record.d_done_us - record.d_compute_end_us < record.requested_delay_us,
        "{record:?}"
    );
    assert_eq!(status(&server).await["inflight"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_dropped_while_queued_never_reaches_admit_and_frees_nothing_it_did_not_hold() {
    let server = start(config(300.0, 1, 16)).await;
    let first_body = pcm(11, 320);
    let queued_body = pcm(12, 320);

    // Holds the only permit for ~300 ms.
    let first = tokio::spawn(infer_for_test(
        server.state.clone(),
        HeaderMap::new(),
        Bytes::from(first_body.clone()),
    ));
    sleep(Duration::from_millis(50)).await;

    // Queued behind it; the caller gives up (the future is dropped).
    let queued = infer_for_test(
        server.state.clone(),
        HeaderMap::new(),
        Bytes::from(queued_body.clone()),
    );
    assert!(timeout(Duration::from_millis(50), queued).await.is_err());

    assert_eq!(first.await.expect("join"), Ok(StatusCode::OK));
    let (_, records) = fetch_ledger(&server).await;
    assert_eq!(records.len(), 2);

    // Pushed in finishing order: the abandoned one first.
    let abandoned = records[0];
    assert_eq!(abandoned.status, STATUS_ABANDONED);
    assert_eq!(abandoned.audio_bytes, 640);
    assert_eq!(abandoned.d_admit_us, NOT_REACHED);
    assert_eq!(abandoned.d_compute_start_us, NOT_REACHED);
    assert_eq!(abandoned.d_compute_end_us, NOT_REACHED);
    assert_eq!(abandoned.requested_delay_us, NOT_REACHED);
    assert!(
        (40_000..2_000_000).contains(&abandoned.d_done_us),
        "{abandoned:?}"
    );

    let ok = records[1];
    assert_eq!(ok.status, STATUS_OK);
    assert_eq!(ok.fingerprint, fingerprint64(&first_body));
    assert!(ok.arrive_us < abandoned.arrive_us);

    // The single permit is free again: a third request is admitted at once.
    assert_eq!(
        infer_for_test(
            server.state.clone(),
            HeaderMap::new(),
            Bytes::from(queued_body)
        )
        .await,
        Ok(StatusCode::OK)
    );
    let (_, records) = fetch_ledger(&server).await;
    assert!(records[2].d_admit_us < 50_000, "{:?}", records[2]);
    assert_eq!(status(&server).await["inflight"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overflow_is_counted_and_the_ledger_does_not_grow() {
    let server = start(config(1.0, 64, 3)).await;
    let allocated = server.state.ledger().allocated();
    let bodies: Vec<Vec<u8>> = (0..8_u64).map(|i| pcm(100 + i, 320)).collect();
    for body in &bodies {
        // Requests keep being served when the ledger is full.
        assert_eq!(infer(&server, body).await.0, 200);
    }
    let counters = status(&server).await;
    assert_eq!(counters["records"], 3);
    assert_eq!(counters["overflow"], 5);
    assert_eq!(counters["capacity"], 3);

    let (header, records) = fetch_ledger(&server).await;
    assert_eq!((header.record_count, header.overflow_count), (3, 5));
    for (body, record) in bodies.iter().zip(&records) {
        assert_eq!(record.fingerprint, fingerprint64(body));
    }
    assert_eq!(server.state.ledger().allocated(), allocated);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_each_leave_exactly_one_record_and_the_download_spans_chunks() {
    // 20 000 records makes /admin/ledger cross several 8 192-record chunks.
    let server = start(config(1.0, 64, 30_000)).await;
    {
        let mut ledger = server.state.ledger();
        let epoch = ledger.header().epoch_monotonic_ns;
        for i in 0..19_900_u64 {
            let mut record = crate::ledger::blank_record(640, 4);
            record.fingerprint = i;
            ledger.push(epoch + i * 1_000, record);
        }
    }
    let bodies: Vec<Vec<u8>> = (0..100_u64).map(|i| pcm(1_000 + i, 320)).collect();
    let tasks: Vec<_> = bodies
        .iter()
        .cloned()
        .map(|body| {
            let addr = server.infer;
            tokio::spawn(async move { http(addr, "POST", "/infer", &[], &body).await.0 })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.expect("join"), 200);
    }

    let (header, records) = fetch_ledger(&server).await;
    assert_eq!(header.record_count, 20_000);
    for (i, record) in records[..19_900].iter().enumerate() {
        assert_eq!(record.fingerprint, i as u64);
        assert_eq!(record.arrive_us, i as u64);
    }
    let mut seen: Vec<u64> = records[19_900..].iter().map(|r| r.fingerprint).collect();
    let mut expected: Vec<u64> = bodies.iter().map(|body| fingerprint64(body)).collect();
    seen.sort_unstable();
    expected.sort_unstable();
    assert_eq!(seen, expected);
    assert!(records[19_900..].iter().all(|r| r.status == STATUS_OK));
}

/// Not a correctness test: prints the per-request cost the witness adds.
/// `cargo test -p stt-inference-server --release -- --ignored --nocapture witness_overhead`
#[test]
#[ignore = "timing; run with --release --ignored --nocapture"]
fn witness_overhead() {
    use std::{hint::black_box, sync::Arc, time::Instant};

    use stt_stub::compute_stub_keyed;

    use crate::ledger::{blank_record, delta_us};

    let body = pcm(5, 16_000); // 32 000 bytes: 50 frames, one 1 s flush.
    let params = config(75.0, 64, 0).delay;
    let rounds = 5_000_u32;
    let per = |elapsed: Duration, n: u32| elapsed.as_nanos() as f64 / f64::from(n);
    let mut sink = 0_u64;

    // Best of five passes each, to shed scheduler noise.
    let best = |f: &mut dyn FnMut() -> Duration| (0..5).map(|_| f()).min().expect("five");

    let baseline = best(&mut || {
        let start = Instant::now();
        for _ in 0..rounds {
            sink ^= u64::from(compute_stub(black_box(&body), 4).checksum);
        }
        start.elapsed()
    });

    let fingerprint_only = best(&mut || {
        let start = Instant::now();
        for _ in 0..rounds {
            sink ^= fingerprint64(black_box(&body));
        }
        start.elapsed()
    });

    // Everything the handler now does on the CPU for one request: four clock
    // reads on the async side, two in the closure, keyed stub, fingerprint,
    // seeded delay, record bookkeeping and the locked push.
    let state = Shared::new(config(75.0, 64, rounds as usize * 5));
    let witnessed = best(&mut || {
        let start = Instant::now();
        for _ in 0..rounds {
            let arrive = clock::monotonic_ns();
            let mut record = blank_record(body.len(), 4);
            record.d_admit_us = delta_us(arrive, clock::monotonic_ns());
            let compute_start = clock::monotonic_ns();
            let result = compute_stub_keyed(black_box(&body), 4, 0x5EED);
            record.fingerprint = fingerprint64(black_box(&body));
            let compute_end = clock::monotonic_ns();
            record.d_compute_start_us = delta_us(arrive, compute_start);
            record.d_compute_end_us = delta_us(arrive, compute_end);
            record.checksum = result.checksum;
            record.requested_delay_us =
                delay::sample_us(&params, 42, result.checksum, result.audio_bytes);
            record.d_done_us = delta_us(arrive, clock::monotonic_ns());
            record.status = STATUS_OK;
            state.ledger().push(arrive, record);
            sink ^= u64::from(result.checksum);
        }
        start.elapsed()
    });

    let delay_only = best(&mut || {
        let start = Instant::now();
        for i in 0..rounds {
            sink ^= u64::from(delay::sample_us(black_box(&params), 42, i, 32_000));
        }
        start.elapsed()
    });

    let clock_only = best(&mut || {
        let start = Instant::now();
        for _ in 0..rounds {
            sink ^= clock::monotonic_ns();
        }
        start.elapsed()
    });

    let pushes = 1_000_000_u32;
    let state = Shared::new(config(75.0, 64, pushes as usize));
    let epoch = state.ledger().header().epoch_monotonic_ns;
    let record = blank_record(32_000, 4);
    let start = Instant::now();
    for i in 0..pushes {
        state.ledger().push(epoch + u64::from(i), black_box(record));
    }
    let uncontended = start.elapsed();
    assert_eq!(state.ledger().header().record_count, u64::from(pushes));

    // Second pass over the same (now faulted-in) buffer.
    state.set_epoch("warm".to_owned(), 0, 0);
    let epoch = state.ledger().header().epoch_monotonic_ns;
    let start = Instant::now();
    for i in 0..pushes {
        state.ledger().push(epoch + u64::from(i), black_box(record));
    }
    let warm = start.elapsed();

    let threads = 8_u32;
    let state = Shared::new(config(75.0, 64, pushes as usize));
    state.set_epoch("contended".to_owned(), 0, 0);
    let epoch = state.ledger().header().epoch_monotonic_ns;
    let start = Instant::now();
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let state = Arc::clone(&state);
            std::thread::spawn(move || {
                for i in 0..pushes / threads {
                    state.ledger().push(epoch + u64::from(i), black_box(record));
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join");
    }
    let contended = start.elapsed();
    assert_eq!(state.ledger().header().record_count, u64::from(pushes));

    let base = per(baseline, rounds);
    let with = per(witnessed, rounds);
    println!("32 KB body, 4 passes, per request (best of 5 x {rounds}):");
    println!("  compute_stub alone (before)          {:>10.0} ns", base);
    println!(
        "  stub + fingerprint + clocks + delay + push (after) {:>10.0} ns",
        with
    );
    println!(
        "  added                                {:>10.0} ns ({:.1} %)",
        with - base,
        (with - base) / base * 100.0
    );
    println!(
        "  fingerprint64 alone                  {:>10.0} ns",
        per(fingerprint_only, rounds)
    );
    println!(
        "  seeded delay alone                   {:>10.1} ns",
        per(delay_only, rounds)
    );
    println!(
        "  one CLOCK_MONOTONIC read             {:>10.1} ns",
        per(clock_only, rounds)
    );
    println!("ledger push (lock + encode + 48-byte store), {pushes} pushes:");
    println!(
        "  1 thread, first touch of the buffer  {:>10.1} ns",
        per(uncontended, pushes)
    );
    println!(
        "  1 thread, buffer already faulted in  {:>10.1} ns",
        per(warm, pushes)
    );
    println!(
        "  {threads} threads hammering one mutex (wall / push) {:>10.1} ns",
        per(contended, pushes)
    );
    println!("({sink})");
}

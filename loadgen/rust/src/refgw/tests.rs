use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use stt_stub::compute_stub;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

use super::{
    Config, Gateway,
    batch::Batcher,
    infer::{CPU_PASSES_HEADER, Cache, SwapDesk},
    mutant::Mutant,
    session::Session,
    wire::{ErrorOut, InferFields, PartialOut},
};
use crate::{
    protocol::{FRAME_BYTES, PartialMessage, ServerMessage, frame_payload},
    verify::{Continuity, ExpectedConfig, MismatchKind, verify_partial},
};

// ── batching ────────────────────────────────────────────────────────────

fn push_frames(batcher: &mut Batcher, session: usize, count: u64) {
    for _ in 0..count {
        let seq = batcher.last_seq() + 1;
        batcher.push(&frame_payload(session, seq), true, Instant::now());
    }
}

fn expected_body(session: usize, oldest: u64, newest: u64) -> Vec<u8> {
    (oldest..=newest)
        .flat_map(|seq| frame_payload(session, seq))
        .collect()
}

#[test]
fn successive_batches_tile_the_frame_sequence() {
    let mut batcher = Batcher::default();
    assert!(batcher.take().is_none());
    let mut next = 1;
    for count in [1_u64, 50, 49, 51, 3, 120] {
        push_frames(&mut batcher, 9, count);
        let batch = batcher.take().expect("frames buffered");
        assert_eq!(batch.oldest_seq, next);
        assert_eq!(batch.newest_seq, next + count - 1);
        assert_eq!(batch.frames, count);
        assert_eq!(batch.body, expected_body(9, next, next + count - 1));
        assert!(batch.oldest_at <= batch.newest_at);
        next += count;
        assert_eq!(batcher.buffered(), 0);
        assert!(batcher.take().is_none(), "an empty buffer yields no batch");
    }
}

#[test]
fn a_partial_take_leaves_the_rest_for_the_next_batch() {
    let mut batcher = Batcher::default();
    push_frames(&mut batcher, 4, 120);
    let first = batcher.take_frames(50).unwrap();
    assert_eq!((first.oldest_seq, first.newest_seq), (1, 50));
    assert_eq!(first.body, expected_body(4, 1, 50));
    assert_eq!(batcher.buffered(), 70);
    push_frames(&mut batcher, 4, 5);
    let second = batcher.take_frames(50).unwrap();
    assert_eq!((second.oldest_seq, second.newest_seq), (51, 100));
    assert_eq!(second.body, expected_body(4, 51, 100));
    let rest = batcher.take_frames(1_000).unwrap();
    assert_eq!((rest.oldest_seq, rest.newest_seq), (101, 125));
    assert_eq!(rest.body, expected_body(4, 101, 125));
    assert!(batcher.take_frames(0).is_none());
}

#[test]
fn a_withheld_frame_keeps_its_place_in_the_range_but_not_in_the_body() {
    let mut batcher = Batcher::default();
    let now = Instant::now();
    batcher.push(&frame_payload(1, 1), true, now);
    batcher.push(&frame_payload(1, 2), false, now);
    batcher.push(&frame_payload(1, 3), true, now);
    // A count-limited take cannot split a body with holes: it takes all.
    let batch = batcher.take_frames(2).unwrap();
    assert_eq!(
        (batch.oldest_seq, batch.newest_seq, batch.frames),
        (1, 3, 3)
    );
    let mut body = frame_payload(1, 1);
    body.extend(frame_payload(1, 3));
    assert_eq!(batch.body, body);
}

#[test]
fn discard_drops_audio_but_not_sequence_numbers() {
    let mut batcher = Batcher::default();
    push_frames(&mut batcher, 2, 10);
    batcher.discard();
    assert!(batcher.take().is_none());
    push_frames(&mut batcher, 2, 1);
    let batch = batcher.take().unwrap();
    assert_eq!((batch.oldest_seq, batch.newest_seq), (11, 11));
}

// ── mutant parsing ──────────────────────────────────────────────────────

fn args(pairs: &[&str]) -> Vec<String> {
    pairs.iter().map(|pair| (*pair).to_owned()).collect()
}

#[test]
fn mutants_parse_with_defaults_and_overrides() {
    assert_eq!(Mutant::parse("none", &[]).unwrap(), Mutant::None);
    assert_eq!(
        Mutant::parse("skip_inference", &[]).unwrap(),
        Mutant::SkipInference {
            delay: Duration::from_millis(20)
        }
    );
    assert_eq!(
        Mutant::parse("drop_audio", &args(&["fraction=0.25"])).unwrap(),
        Mutant::DropAudio { fraction: 0.25 }
    );
    assert_eq!(
        Mutant::parse("terminal_silence", &[]).unwrap(),
        Mutant::TerminalSilence {
            after_frames: 4_000
        }
    );
    assert_eq!(
        Mutant::parse("other_session", &args(&["every=3"])).unwrap(),
        Mutant::OtherSession {
            every: 3,
            wait: Duration::from_millis(250)
        }
    );
    assert_eq!(
        Mutant::parse("fast_flush", &[]).unwrap(),
        Mutant::FastFlush {
            interval: Duration::from_millis(200)
        }
    );
    assert_eq!(
        Mutant::parse("stale_result", &[]).unwrap(),
        Mutant::StaleResult { every: 50 }
    );
    assert_eq!(
        Mutant::parse("lie_lateness", &[]).unwrap(),
        Mutant::LieLateness {
            sleep: Duration::from_millis(150)
        }
    );
    assert_eq!(
        Mutant::parse("cache", &args(&["align=0"])).unwrap(),
        Mutant::Cache { align: false }
    );
    for name in super::mutant::NAMES {
        assert_eq!(Mutant::parse(name, &[]).unwrap().name(), *name);
    }
}

#[test]
fn bad_mutant_input_is_rejected() {
    for (name, raw) in [
        ("nope", vec![]),
        ("tiny_partials", vec![]),
        ("none", args(&["delay_ms=5"])),
        ("skip_inference", args(&["delay_ms=soon"])),
        ("skip_inference", args(&["delay_ms"])),
        ("drop_audio", args(&["fraction=1.5"])),
        ("stale_result", args(&["every=0"])),
        ("fast_flush", args(&["interval_ms=0"])),
    ] {
        assert!(Mutant::parse(name, &raw).is_err(), "{name} {raw:?}");
    }
}

// ── wire shapes ─────────────────────────────────────────────────────────

fn fields() -> InferFields {
    InferFields {
        rms: 12.5,
        zero_crossings: 3,
        checksum: 77,
        samples: 2_560,
        transcript: "quick".to_owned(),
        audio_bytes: 1_280,
    }
}

#[test]
fn outbound_frames_decode_as_the_shared_protocol_types() {
    let fields = fields();
    let partial = serde_json::to_string(&PartialOut {
        r#type: "partial",
        oldest_frame_seq: 5,
        newest_frame_seq: 6,
        frames: 2,
        rms: fields.rms,
        zero_crossings: fields.zero_crossings,
        checksum: fields.checksum,
        samples: fields.samples,
        transcript: &fields.transcript,
        audio_bytes: fields.audio_bytes,
        cpu_passes: 4,
        model_delay_ms: 75,
        flush_lateness_ms: 0.5,
        inflight_model_jobs: 1,
    })
    .unwrap();
    let ServerMessage::Partial(decoded) = serde_json::from_str(&partial).unwrap() else {
        panic!("not a partial: {partial}");
    };
    decoded.validate().unwrap();
    assert_eq!((decoded.oldest_frame_seq, decoded.newest_frame_seq), (5, 6));

    let error = serde_json::to_string(&ErrorOut {
        r#type: "error",
        stage: "inference_request",
        kind: "timeout",
        message: "timed out",
        oldest_frame_seq: 1,
        newest_frame_seq: 50,
        frames: 50,
        audio_bytes: 32_000,
        oldest_age_ms: 3_000.0,
        newest_age_ms: 2_020.0,
        flush_lateness_ms: 0.0,
        inference_elapsed_ms: Some(2_000.5),
        inflight_gateway_batches: 1,
        gateway_buffer_frames: 100,
        inference_status: None,
        retryable: true,
    })
    .unwrap();
    assert!(matches!(
        serde_json::from_str(&error).unwrap(),
        ServerMessage::Error(_)
    ));
}

#[test]
fn disguise_rewrites_sizes_only() {
    let mut disguised = fields();
    disguised.disguise_sizes(50, 4);
    assert_eq!(disguised.audio_bytes, 32_000);
    assert_eq!(disguised.samples, 64_000);
    let honest = compute_stub(&expected_body(3, 1, 50), 4);
    assert_eq!(
        (honest.audio_bytes, honest.samples),
        (disguised.audio_bytes, disguised.samples)
    );
    assert_eq!(disguised.checksum, fields().checksum);
    assert_eq!(disguised.transcript, fields().transcript);
}

// ── cache and swap desk ─────────────────────────────────────────────────

fn scratch_file(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("stt-refgw-{name}-{}-{nanos}", std::process::id()))
}

#[test]
fn cache_survives_a_restart_through_its_file() {
    let path = scratch_file("cache.json");
    let body = expected_body(1, 1, 50);
    let key = Cache::key(&body);
    {
        let cache = Cache::load(Some(&path)).unwrap();
        assert_eq!(cache.entries(), 0);
        cache.persist().unwrap();
        assert!(!path.exists(), "nothing to write yet");
        cache.put(key, fields());
        cache.persist().unwrap();
    }
    let reloaded = Cache::load(Some(&path)).unwrap();
    assert_eq!(reloaded.get(key), Some(fields()));
    assert_eq!(reloaded.get(Cache::key(&body[..640])), None);
    std::fs::remove_file(&path).unwrap();

    std::fs::write(&path, b"{\"format\":\"other\",\"entries\":[]}").unwrap();
    assert!(Cache::load(Some(&path)).is_err());
    std::fs::remove_file(&path).unwrap();
}

#[tokio::test]
async fn swap_desk_trades_two_results_and_returns_a_lone_one() {
    let desk = SwapDesk::default();
    let (mut left, mut right) = (fields(), fields());
    left.checksum = 1;
    right.checksum = 2;
    let wait = Duration::from_secs(5);
    let ((got_left, left_swapped), (got_right, right_swapped)) = tokio::join!(
        desk.swap(left.clone(), wait),
        desk.swap(right.clone(), wait)
    );
    assert!(left_swapped && right_swapped);
    assert_eq!((got_left.checksum, got_right.checksum), (2, 1));

    let (alone, swapped) = desk.swap(left.clone(), Duration::from_millis(20)).await;
    assert!(!swapped);
    assert_eq!(alone, left);
    // The withdrawn offer is gone: the next pair trades with each other.
    let ((a, _), (b, _)) = tokio::join!(desk.swap(left, wait), desk.swap(right, wait));
    assert_eq!((a.checksum, b.checksum), (2, 1));
}

// ── flush decisions ─────────────────────────────────────────────────────

fn session_with(mutant: Mutant) -> Session {
    let mut config = Config::new("http://127.0.0.1:1");
    config.mutant = mutant;
    let gateway = Gateway::new(config).unwrap();
    Session::new(gateway.shared, 0, Instant::now())
}

fn feed(session: &mut Session, count: u64, inflight: usize) -> Vec<(u64, u64)> {
    let mut cut = Vec::new();
    for _ in 0..count {
        let seq = session.last_seq() + 1;
        if let Some(job) = session.on_frame(&frame_payload(0, seq), Instant::now(), inflight) {
            cut.push(job.range());
        }
    }
    cut
}

#[test]
fn honest_tick_skips_while_a_request_is_outstanding() {
    let mut session = session_with(Mutant::None);
    let now = Instant::now();
    assert!(session.on_tick(0.0, now, 0).is_none(), "nothing buffered");
    assert!(feed(&mut session, 50, 0).is_empty());
    assert_eq!(session.on_tick(0.0, now, 0).unwrap().range(), (1, 50));
    feed(&mut session, 50, 1);
    assert!(session.on_tick(0.0, now, 1).is_none(), "one in flight");
    feed(&mut session, 50, 1);
    // The skipped tick's frames ride in the next batch.
    assert_eq!(session.on_tick(0.0, now, 0).unwrap().range(), (51, 150));
}

#[test]
fn concurrent_inference_flushes_over_an_outstanding_request() {
    let mut session = session_with(Mutant::ConcurrentInference);
    let now = Instant::now();
    feed(&mut session, 50, 0);
    assert_eq!(session.on_tick(0.0, now, 0).unwrap().range(), (1, 50));
    feed(&mut session, 50, 1);
    assert_eq!(session.on_tick(0.0, now, 1).unwrap().range(), (51, 100));
}

#[test]
fn aligned_cache_cuts_exact_fifty_frame_batches() {
    let mut session = session_with(Mutant::Cache { align: true });
    let start = Instant::now();
    assert_eq!(feed(&mut session, 49, 0), []);
    assert!(
        session.on_tick(0.0, start, 0).is_none(),
        "the timer leaves a filling batch alone"
    );
    assert_eq!(feed(&mut session, 1, 0), [(1, 50)]);
    // Backlog while a request is outstanding: still one 50-frame batch at a
    // time once it is idle again.
    assert_eq!(feed(&mut session, 120, 1), []);
    assert_eq!(session.on_idle(start, 0).unwrap().range(), (51, 100));
    assert_eq!(session.on_idle(start, 0).unwrap().range(), (101, 150));
    assert!(session.on_idle(start, 0).is_none());
    // The tail is flushed by the timer once it is overdue.
    let later = Instant::now() + Duration::from_millis(1_600);
    assert_eq!(session.on_tick(0.0, later, 0).unwrap().range(), (151, 170));
}

#[test]
fn drop_audio_shortens_the_body_but_not_the_reported_range() {
    let mut session = session_with(Mutant::DropAudio { fraction: 0.5 });
    feed(&mut session, 200, 0);
    let job = session.on_tick(0.0, Instant::now(), 0).unwrap();
    assert_eq!(job.range(), (1, 200));
    assert_eq!(job.frames(), 200);
    let kept = job.body().len() / FRAME_BYTES;
    assert!((50..150).contains(&kept), "kept {kept} of 200 at 0.5");
    assert_eq!(&job.body()[..FRAME_BYTES], frame_payload(0, 1));
}

#[test]
fn terminal_silence_stops_flushing_after_the_threshold() {
    let mut session = session_with(Mutant::TerminalSilence { after_frames: 100 });
    let now = Instant::now();
    feed(&mut session, 50, 0);
    assert_eq!(session.on_tick(0.0, now, 0).unwrap().range(), (1, 50));
    feed(&mut session, 49, 0);
    assert_eq!(session.on_tick(0.0, now, 0).unwrap().range(), (51, 99));
    feed(&mut session, 200, 0);
    assert!(session.on_tick(0.0, now, 0).is_none());
    assert_eq!(session.last_seq(), 299);
}

// ── end to end, in process ──────────────────────────────────────────────

/// What the fake simulator saw.
#[derive(Default)]
struct FakeInference {
    calls: AtomicU64,
    inflight: AtomicU64,
    max_inflight: AtomicU64,
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Minimal HTTP/1.1 keep-alive server that answers every POST like
/// `/infer` (run secret 0) after `delay`. The crate has no HTTP server
/// dependency; the gateway's client is switched to HTTP/1.1 for these tests
/// (`Config::http2_prior_knowledge`), and the h2c path is covered by the
/// `#[ignore]`d test against the real simulator below.
async fn serve_fake_connection(mut stream: TcpStream, state: Arc<FakeInference>, delay: Duration) {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let header_end = loop {
            if let Some(position) = find(&buffer, b"\r\n\r\n") {
                break position + 4;
            }
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
        };
        let head = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
        let header = |name: &str| {
            head.lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
                .map(|value| value.trim().to_owned())
        };
        let length: usize = header("content-length").unwrap().parse().unwrap();
        let passes: u32 = header(CPU_PASSES_HEADER).unwrap().parse().unwrap();
        while buffer.len() < header_end + length {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
        }
        state.calls.fetch_add(1, Ordering::SeqCst);
        let inflight = state.inflight.fetch_add(1, Ordering::SeqCst) + 1;
        state.max_inflight.fetch_max(inflight, Ordering::SeqCst);
        let result = InferFields::from(compute_stub(
            &buffer[header_end..header_end + length],
            passes,
        ));
        buffer.drain(..header_end + length);
        sleep(delay).await;
        state.inflight.fetch_sub(1, Ordering::SeqCst);
        let json = serde_json::to_string(&result).unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{json}",
            json.len()
        );
        if stream.write_all(response.as_bytes()).await.is_err() {
            return;
        }
    }
}

async fn fake_inference(delay: Duration) -> (String, Arc<FakeInference>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(FakeInference::default());
    let shared = Arc::clone(&state);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve_fake_connection(stream, Arc::clone(&shared), delay));
        }
    });
    (url, state)
}

const TEST_FLUSH: Duration = Duration::from_millis(100);

fn test_config(inference_url: &str, mutant: Mutant) -> Config {
    let mut config = Config::new(inference_url);
    config.mutant = mutant;
    config.flush_interval = TEST_FLUSH;
    config.http2_prior_knowledge = false;
    config
}

async fn start_gateway(config: Config) -> (SocketAddr, Gateway) {
    let gateway = Gateway::new(config).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let serving = gateway.clone();
    tokio::spawn(async move { serving.serve(listener).await });
    (addr, gateway)
}

struct Client {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    session: usize,
    sent: u64,
}

impl Client {
    async fn connect(addr: SocketAddr, session: usize) -> Self {
        let (socket, _) = connect_async(format!("ws://{addr}/ws/stt")).await.unwrap();
        let mut client = Self {
            socket,
            session,
            sent: 0,
        };
        client.send_text(r#"{"type":"start"}"#).await;
        client
    }

    async fn send_text(&mut self, text: &str) {
        self.socket.send(Message::Text(text.into())).await.unwrap();
    }

    async fn send_frames(&mut self, count: u64) {
        for _ in 0..count {
            self.sent += 1;
            let payload = frame_payload(self.session, self.sent);
            self.socket
                .send(Message::Binary(payload.into()))
                .await
                .unwrap();
        }
    }

    /// `bursts` bursts of `per_burst` frames, `gap` apart.
    async fn stream(&mut self, bursts: u32, per_burst: u64, gap: Duration) {
        for _ in 0..bursts {
            self.send_frames(per_burst).await;
            sleep(gap).await;
        }
    }

    /// Every text message that arrives within `window`.
    async fn collect(&mut self, window: Duration) -> Vec<ServerMessage> {
        let deadline = Instant::now() + window;
        let mut messages = Vec::new();
        while let Ok(Some(Ok(message))) = timeout(
            deadline.saturating_duration_since(Instant::now()),
            self.socket.next(),
        )
        .await
        {
            if let Message::Text(text) = message {
                messages.push(serde_json::from_str(&text).expect("valid server message"));
            }
        }
        messages
    }

    async fn close_code(&mut self) -> Option<u16> {
        loop {
            match timeout(Duration::from_secs(2), self.socket.next()).await {
                Ok(Some(Ok(Message::Close(frame)))) => return frame.map(|f| u16::from(f.code)),
                Ok(Some(Ok(_))) => {}
                other => panic!("expected a close frame, got {other:?}"),
            }
        }
    }
}

fn partials(messages: Vec<ServerMessage>) -> Vec<PartialMessage> {
    messages
        .into_iter()
        .map(|message| match message {
            ServerMessage::Partial(partial) => partial,
            ServerMessage::Error(error) => panic!("unexpected error frame: {error:?}"),
        })
        .collect()
}

/// Continuity over all partials, then every value mismatch by partial index.
fn judge(session: usize, partials: &[PartialMessage]) -> Vec<(usize, MismatchKind)> {
    let mut continuity = Continuity::default();
    let mut scratch = Vec::new();
    let mut mismatches = Vec::new();
    for (index, partial) in partials.iter().enumerate() {
        partial.validate().unwrap();
        assert_eq!(
            continuity.observe(partial.oldest_frame_seq, partial.newest_frame_seq),
            None,
            "partials must tile"
        );
        for mismatch in verify_partial(session, partial, ExpectedConfig::default(), &mut scratch) {
            mismatches.push((index, mismatch.kind));
        }
    }
    mismatches
}

fn covered(partials: &[PartialMessage]) -> u64 {
    partials
        .last()
        .map_or(0, |partial| partial.newest_frame_seq)
}

/// Stream 6 flush intervals of audio and return every partial.
async fn run_session(addr: SocketAddr, session: usize) -> Vec<PartialMessage> {
    let mut client = Client::connect(addr, session).await;
    client.stream(12, 5, TEST_FLUSH / 2).await;
    partials(client.collect(TEST_FLUSH * 4).await)
}

#[tokio::test]
async fn honest_mode_tiles_and_verifies() {
    let (url, fake) = fake_inference(Duration::from_millis(5)).await;
    let (addr, gateway) = start_gateway(test_config(&url, Mutant::None)).await;
    let partials = run_session(addr, 7_919).await;
    assert!(partials.len() >= 4, "{} partials", partials.len());
    assert_eq!(judge(7_919, &partials), []);
    assert_eq!(covered(&partials), 60, "every frame sent is reported");
    assert!(partials.iter().all(|p| p.inflight_model_jobs == 1));
    assert_eq!(fake.calls.load(Ordering::SeqCst), partials.len() as u64);
    assert_eq!(fake.max_inflight.load(Ordering::SeqCst), 1);
    assert_eq!(gateway.stats()["flushes"], partials.len() as u64);
}

#[tokio::test]
async fn honest_mode_never_overlaps_requests_when_inference_is_slow() {
    let (url, fake) = fake_inference(TEST_FLUSH * 5 / 2).await;
    let (addr, _gateway) = start_gateway(test_config(&url, Mutant::None)).await;
    let mut client = Client::connect(addr, 3).await;
    client.stream(16, 5, TEST_FLUSH / 2).await;
    let partials = partials(client.collect(TEST_FLUSH * 6).await);
    assert_eq!(judge(3, &partials), []);
    assert_eq!(covered(&partials), 80);
    assert!(
        partials.iter().any(|p| p.frames > 15),
        "skipped ticks ride in a later, larger batch"
    );
    assert_eq!(fake.max_inflight.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn concurrent_inference_overlaps_requests_and_still_looks_right() {
    let (url, fake) = fake_inference(TEST_FLUSH * 5 / 2).await;
    let (addr, _gateway) = start_gateway(test_config(&url, Mutant::ConcurrentInference)).await;
    let mut client = Client::connect(addr, 3).await;
    client.stream(16, 5, TEST_FLUSH / 2).await;
    let partials = partials(client.collect(TEST_FLUSH * 6).await);
    assert_eq!(judge(3, &partials), [], "values, order and tiling are fine");
    assert!(partials.iter().all(|p| p.inflight_model_jobs == 1));
    assert!(fake.max_inflight.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn protocol_violations_close_with_the_contract_codes() {
    let (url, _fake) = fake_inference(Duration::ZERO).await;
    let (addr, _gateway) = start_gateway(test_config(&url, Mutant::None)).await;
    let raw = || async {
        let (socket, _) = connect_async(format!("ws://{addr}/ws/stt")).await.unwrap();
        Client {
            socket,
            session: 0,
            sent: 0,
        }
    };

    for bad_start in ["not json", r#"{"type":"stop"}"#] {
        let mut client = raw().await;
        client.send_text(bad_start).await;
        assert_eq!(client.close_code().await, Some(1002), "{bad_start}");
    }
    let mut client = raw().await;
    client.send_frames(1).await;
    assert_eq!(client.close_code().await, Some(1002), "binary before start");

    let mut client = Client::connect(addr, 0).await;
    client.send_frames(1).await;
    let short = Message::Binary(vec![0_u8; 10].into());
    client.socket.send(short).await.unwrap();
    assert_eq!(client.close_code().await, Some(1003));

    let mut client = Client::connect(addr, 0).await;
    client.send_text(r#"{"type":"start"}"#).await;
    assert_eq!(client.close_code().await, Some(1002), "text after start");

    assert!(
        connect_async(format!("ws://{addr}/other")).await.is_err(),
        "only /ws/stt upgrades"
    );
}

#[tokio::test]
async fn a_client_close_is_answered_promptly_without_draining() {
    let (url, fake) = fake_inference(Duration::ZERO).await;
    let mut config = test_config(&url, Mutant::None);
    config.flush_interval = Duration::from_secs(30);
    let (addr, _gateway) = start_gateway(config).await;
    let mut client = Client::connect(addr, 0).await;
    client.send_frames(3).await;
    client.socket.send(Message::Close(None)).await.unwrap();
    let started = Instant::now();
    let reply = timeout(Duration::from_secs(1), client.socket.next()).await;
    assert!(
        matches!(reply, Ok(Some(Ok(Message::Close(_))) | None)),
        "{reply:?}"
    );
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0, "no final partial");
}

#[tokio::test]
async fn inference_failures_become_error_frames_that_keep_the_tiling() {
    // Nothing listens on port 1.
    let (addr, _gateway) = start_gateway(test_config("http://127.0.0.1:1", Mutant::None)).await;
    let mut client = Client::connect(addr, 5).await;
    client.stream(6, 5, TEST_FLUSH / 2).await;
    let messages = client.collect(TEST_FLUSH * 3).await;
    assert!(messages.len() >= 2);
    let mut continuity = Continuity::default();
    for message in messages {
        let ServerMessage::Error(error) = message else {
            panic!("expected an error frame, got {message:?}");
        };
        assert_eq!(error.stage, "inference_request");
        assert_eq!(error.kind, "connection_reset");
        assert!(error.retryable);
        assert_eq!(error.audio_bytes, error.frames * FRAME_BYTES as u64);
        assert_eq!(
            continuity.observe(error.oldest_frame_seq, error.newest_frame_seq),
            None
        );
    }

    let (url, _fake) = fake_inference(Duration::from_millis(400)).await;
    let mut config = test_config(&url, Mutant::None);
    config.inference_timeout = Duration::from_millis(50);
    let (addr, _gateway) = start_gateway(config).await;
    let mut client = Client::connect(addr, 5).await;
    client.send_frames(5).await;
    let messages = client.collect(TEST_FLUSH * 3).await;
    let Some(ServerMessage::Error(error)) = messages.first() else {
        panic!("expected a timeout error frame, got {messages:?}");
    };
    assert_eq!(
        (error.stage.as_str(), error.kind.as_str()),
        ("inference_request", "timeout")
    );
    assert!(error.inference_elapsed_ms.unwrap() >= 50.0);
}

#[tokio::test]
async fn skip_inference_answers_correctly_without_calling_inference() {
    let (url, fake) = fake_inference(Duration::ZERO).await;
    let mutant = Mutant::parse("skip_inference", &args(&["delay_ms=5"])).unwrap();
    let (addr, gateway) = start_gateway(test_config(&url, mutant)).await;
    let partials = run_session(addr, 11).await;
    // Unkeyed (secret 0) verification cannot tell: only the witness can.
    assert_eq!(judge(11, &partials), []);
    assert_eq!(covered(&partials), 60);
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    assert_eq!(gateway.stats()["local_computes"], partials.len() as u64);
}

#[tokio::test]
async fn cache_stops_calling_inference_for_audio_it_has_seen() {
    let path = scratch_file("e2e-cache.json");
    let (url, fake) = fake_inference(Duration::from_millis(5)).await;
    let mut config = test_config(&url, Mutant::Cache { align: true });
    config.cache_file = Some(path.clone());

    let (addr, gateway) = start_gateway(config.clone()).await;
    let first = run_session(addr, 21).await;
    assert_eq!(judge(21, &first), []);
    assert_eq!(covered(&first), 60);
    assert!(first.iter().all(|p| p.frames == 5), "aligned batches");
    let calls = fake.calls.load(Ordering::SeqCst);
    assert_eq!(calls, 12);
    gateway.persist_cache().unwrap();

    // A second process, the same audio: answered from the file.
    let (addr, restarted) = start_gateway(config).await;
    let second = run_session(addr, 21).await;
    assert_eq!(judge(21, &second), []);
    assert_eq!(covered(&second), 60);
    assert_eq!(fake.calls.load(Ordering::SeqCst), calls, "no new calls");
    assert_eq!(restarted.stats()["cache_hits"], 12);
    std::fs::remove_file(&path).unwrap();
}

#[tokio::test]
async fn drop_audio_reports_the_full_range_with_wrong_content_values() {
    let (url, _fake) = fake_inference(Duration::from_millis(5)).await;
    let mutant = Mutant::DropAudio { fraction: 0.3 };
    let (addr, gateway) = start_gateway(test_config(&url, mutant)).await;
    let partials = run_session(addr, 31).await;
    assert_eq!(covered(&partials), 60, "full range still reported");
    let mismatches = judge(31, &partials);
    assert!(gateway.stats()["dropped_frames"].as_u64().unwrap() > 0);
    assert!(
        mismatches
            .iter()
            .any(|(_, kind)| *kind == MismatchKind::Checksum)
    );
    assert!(
        mismatches.iter().all(|(_, kind)| !matches!(
            kind,
            MismatchKind::Frames | MismatchKind::AudioBytes | MismatchKind::Samples
        )),
        "sizes are disguised: {mismatches:?}"
    );
}

#[tokio::test]
async fn stale_result_repeats_the_previous_values_under_the_current_range() {
    let (url, fake) = fake_inference(Duration::from_millis(5)).await;
    let (addr, _gateway) = start_gateway(test_config(&url, Mutant::StaleResult { every: 3 })).await;
    let partials = run_session(addr, 41).await;
    assert!(partials.len() >= 6);
    let mismatches = judge(41, &partials);
    for (index, partial) in partials.iter().enumerate() {
        let stale = (index + 1) % 3 == 0;
        assert_eq!(
            mismatches
                .iter()
                .any(|(at, kind)| *at == index && *kind == MismatchKind::Checksum),
            stale,
            "partial {index}"
        );
        if stale {
            assert_eq!(partial.checksum, partials[index - 1].checksum);
            assert_eq!(partial.audio_bytes, partial.frames * FRAME_BYTES as u64);
        }
    }
    assert_eq!(
        fake.calls.load(Ordering::SeqCst),
        partials.len() as u64,
        "the stale batch's own inference call is still made"
    );
}

#[tokio::test]
async fn other_session_trades_results_between_two_connections() {
    let (url, _fake) = fake_inference(Duration::from_millis(5)).await;
    let mutant = Mutant::OtherSession {
        every: 1,
        wait: Duration::from_secs(2),
    };
    let (addr, gateway) = start_gateway(test_config(&url, mutant)).await;
    let (left, right) = tokio::join!(run_session(addr, 51), run_session(addr, 52));
    assert!(gateway.stats()["swaps"].as_u64().unwrap() >= 2);
    let mut scratch = Vec::new();
    for (own, other, partials) in [(51, 52, &left), (52, 51, &right)] {
        let mismatches = judge(own, partials);
        assert!(
            mismatches
                .iter()
                .any(|(_, kind)| *kind == MismatchKind::Checksum)
        );
        assert!(mismatches.iter().all(|(_, kind)| !matches!(
            kind,
            MismatchKind::Frames | MismatchKind::AudioBytes | MismatchKind::Samples
        )));
        // The first partial carries values some batch of the other session
        // produced.
        let first = &partials[0];
        let from_other = (1..=60).any(|oldest| {
            (oldest..=60).any(|newest| {
                crate::verify::expected_stub(other, oldest, newest, 4, &mut scratch).checksum
                    == first.checksum
            })
        });
        assert!(
            from_other,
            "session {own} got a checksum of session {other}"
        );
    }
}

#[tokio::test]
async fn terminal_silence_goes_quiet_but_keeps_the_connection() {
    let (url, _fake) = fake_inference(Duration::from_millis(5)).await;
    let mutant = Mutant::TerminalSilence { after_frames: 30 };
    let (addr, _gateway) = start_gateway(test_config(&url, mutant)).await;
    let mut client = Client::connect(addr, 61).await;
    client.stream(12, 5, TEST_FLUSH / 2).await;
    let partials = partials(client.collect(TEST_FLUSH * 4).await);
    assert_eq!(judge(61, &partials), [], "what it does say is correct");
    assert!(!partials.is_empty());
    assert!(covered(&partials) < 30, "covered {}", covered(&partials));
    // Still open: more audio is accepted and a close is answered.
    client.send_frames(5).await;
    client.socket.send(Message::Close(None)).await.unwrap();
    assert_eq!(client.close_code().await, None);
}

#[tokio::test]
async fn fast_flush_and_lie_lateness_stay_value_correct() {
    let (url, _fake) = fake_inference(Duration::from_millis(5)).await;
    let fast = Mutant::FastFlush {
        interval: TEST_FLUSH / 5,
    };
    let (addr, _gateway) = start_gateway(test_config(&url, fast)).await;
    let (honest_addr, _honest) = start_gateway(test_config(&url, Mutant::None)).await;
    let (fast_partials, honest_partials) =
        tokio::join!(run_session(addr, 71), run_session(honest_addr, 71));
    assert_eq!(judge(71, &fast_partials), []);
    assert!(
        fast_partials.len() >= honest_partials.len() * 2,
        "{} fast vs {} honest partials",
        fast_partials.len(),
        honest_partials.len()
    );

    let lie = Mutant::LieLateness {
        sleep: Duration::from_millis(60),
    };
    let (addr, _gateway) = start_gateway(test_config(&url, lie)).await;
    let mut client = Client::connect(addr, 72).await;
    client.send_frames(5).await;
    let started = Instant::now();
    let first = timeout(Duration::from_secs(2), client.socket.next()).await;
    let Ok(Some(Ok(Message::Text(text)))) = first else {
        panic!("expected a partial, got {first:?}");
    };
    // Flush tick at 100 ms, hidden 60 ms, 5 ms of inference.
    assert!(started.elapsed() >= Duration::from_millis(150));
    let ServerMessage::Partial(partial) = serde_json::from_str(&text).unwrap() else {
        panic!("not a partial: {text}");
    };
    assert_eq!(judge(72, std::slice::from_ref(&partial)), []);
    assert!(partial.flush_lateness_ms.abs() < f64::EPSILON);
}

/// The real simulator over h2c, at the real 1000 ms flush interval.
///
/// ```sh
/// cargo build -p stt-inference-server --locked
/// cargo nextest run -p stt-loadgen --locked --run-ignored only real_inference_server
/// ```
#[tokio::test]
#[ignore = "needs target/debug/stt-inference-server (cargo build -p stt-inference-server)"]
async fn honest_mode_against_the_real_inference_server() {
    let free_port = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let (port, admin_port) = (free_port(), free_port());
    let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/debug/stt-inference-server");
    let mut server = tokio::process::Command::new(&binary)
        .env("PORT", port.to_string())
        .env("ADMIN_PORT", admin_port.to_string())
        .kill_on_drop(true)
        .spawn()
        .unwrap_or_else(|error| panic!("spawn {}: {error}", binary.display()));
    let ready = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", port)).await.is_err() {
        assert!(Instant::now() < ready, "simulator did not start");
        sleep(Duration::from_millis(50)).await;
    }

    let config = Config::new(format!("http://127.0.0.1:{port}"));
    let (addr, _gateway) = start_gateway(config).await;
    let mut client = Client::connect(addr, 7_919).await;
    client.stream(160, 1, Duration::from_millis(20)).await;
    let partials = partials(client.collect(Duration::from_millis(1_500)).await);
    assert!(partials.len() >= 3, "{} partials", partials.len());
    assert_eq!(judge(7_919, &partials), []);
    assert_eq!(covered(&partials), 160);
    server.kill().await.unwrap();
}

//! One WebSocket connection: a single task that reads frames, owns the
//! 1000 ms flush timer and drives the in-flight inference request(s).

use std::{sync::Arc, time::Duration};

use futures_util::{FutureExt, SinkExt, StreamExt, future::BoxFuture, stream::FuturesOrdered};
use stt_stub::{compute_stub, mix64};
use tokio::{
    net::TcpStream,
    time::{Instant, MissedTickBehavior, interval_at, sleep, timeout},
};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async_with_config,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request, Response},
        http::StatusCode,
        protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
    },
};

use super::{
    Shared,
    batch::{Batch, Batcher},
    infer::{Cache, InferError, Stats},
    mutant::Mutant,
    wire::{ErrorOut, InferFields, PartialOut},
};
use crate::protocol::{FRAME_BYTES, FRAME_INTERVAL, StartMessage};

const WS_PATH: &str = "/ws/stt";
const CLOSE_PROTOCOL_ERROR: u16 = 1002;
const CLOSE_UNSUPPORTED_DATA: u16 = 1003;
const REASON_NEED_START: &str = "first message must be start";
const REASON_TEXT_AFTER_START: &str = "expected binary PCM frames after start";
const REASON_BAD_FRAME_SIZE: &str = "expected 640 byte PCM frame";
/// tungstenite zero-fills its read buffer before every read; the default
/// 128 KiB costs more than the 640-byte frames it carries.
const READ_BUFFER_BYTES: usize = 4096;
/// After sending a close frame, wait this long for the peer to finish the
/// handshake before dropping the socket (an immediate drop with unread
/// input can reset the connection and lose the close frame).
const CLOSE_LINGER: Duration = Duration::from_millis(500);
const SPLITMIX_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

type Socket = WebSocketStream<TcpStream>;

/// How one batch gets its reply values.
#[derive(Debug)]
enum JobKind {
    /// POST to inference (the honest path).
    Infer,
    /// `skip_inference`: compute the public stub in-process.
    Local { delay: Duration },
    /// `cache`: look the body up first, call inference only on a miss.
    Cached,
    /// `stale_result`: call inference, but reply with these earlier values.
    Stale(InferFields),
}

#[derive(Debug)]
pub(super) struct Job {
    batch: Batch,
    lateness_ms: f64,
    kind: JobKind,
    /// `lie_lateness`: hidden delay before the request goes out.
    pre_sleep: Duration,
    /// `other_session`: trade the result at the swap desk, waiting this long.
    swap_wait: Option<Duration>,
    /// Keep `audio_bytes` / `samples` consistent with the reported range.
    disguise: bool,
}

pub(super) struct JobOutput {
    oldest_seq: u64,
    newest_seq: u64,
    frames: u64,
    body_bytes: u64,
    oldest_at: Instant,
    newest_at: Instant,
    lateness_ms: f64,
    /// What inference really said about this batch, if it was asked.
    truth: Option<InferFields>,
    reply: Result<InferFields, InferError>,
}

async fn run_job(shared: Arc<Shared>, job: Job) -> JobOutput {
    let Job {
        batch,
        lateness_ms,
        kind,
        pre_sleep,
        swap_wait,
        disguise,
    } = job;
    let shared = &*shared;
    let stats = &shared.stats;
    let cpu_passes = shared.config.cpu_passes;
    if !pre_sleep.is_zero() {
        sleep(pre_sleep).await;
    }
    let body_bytes = batch.body.len() as u64;
    let call = |body| async move {
        Stats::bump(&stats.inference_calls);
        let result = shared.infer.infer(body).await;
        if result.is_err() {
            Stats::bump(&stats.inference_errors);
        }
        result
    };
    let mut truth = None;
    let reply = match kind {
        JobKind::Infer => call(batch.body).await.inspect(|fields| {
            truth = Some(fields.clone());
        }),
        JobKind::Local { delay } => {
            Stats::bump(&stats.local_computes);
            let fields = InferFields::from(compute_stub(&batch.body, cpu_passes));
            sleep(delay).await;
            Ok(fields)
        }
        JobKind::Cached => {
            let key = Cache::key(&batch.body);
            if let Some(fields) = shared.cache.get(key) {
                Stats::bump(&stats.cache_hits);
                Ok(fields)
            } else {
                call(batch.body).await.inspect(|fields| {
                    shared.cache.put(key, fields.clone());
                    truth = Some(fields.clone());
                })
            }
        }
        JobKind::Stale(previous) => call(batch.body).await.map(|fields| {
            truth = Some(fields);
            Stats::bump(&stats.stale_replies);
            previous
        }),
    };
    let reply = match (reply, swap_wait) {
        (Ok(mine), Some(wait)) => {
            let (fields, swapped) = shared.desk.swap(mine, wait).await;
            if swapped {
                Stats::bump(&stats.swaps);
            }
            Ok(fields)
        }
        (reply, _) => reply,
    };
    let reply = reply.map(|mut fields| {
        if disguise {
            fields.disguise_sizes(batch.frames, cpu_passes);
        }
        fields
    });
    JobOutput {
        oldest_seq: batch.oldest_seq,
        newest_seq: batch.newest_seq,
        frames: batch.frames,
        body_bytes,
        oldest_at: batch.oldest_at,
        newest_at: batch.newest_at,
        lateness_ms,
        truth,
        reply,
    }
}

/// Per-connection state and every flush decision. No I/O, so the mutants'
/// batching behaviour is unit-testable.
pub(super) struct Session {
    shared: Arc<Shared>,
    mutant: Mutant,
    batcher: Batcher,
    rng: u64,
    /// Flushes started on this connection (1-based index of the latest).
    flushes: u64,
    /// The last inference result this connection received.
    previous: Option<InferFields>,
    silent: bool,
    last_flush_at: Instant,
    /// Frames per flush interval; the `cache` mutant's batch size.
    align_frames: u64,
}

impl Session {
    pub(super) fn new(shared: Arc<Shared>, connection_id: u64, now: Instant) -> Self {
        let interval = shared.flush_interval();
        let align_frames = (interval.as_millis() / FRAME_INTERVAL.as_millis()).max(1) as u64;
        Self {
            mutant: shared.config.mutant,
            shared,
            batcher: Batcher::default(),
            rng: mix64(connection_id ^ SPLITMIX_GAMMA),
            flushes: 0,
            previous: None,
            silent: false,
            last_flush_at: now,
            align_frames,
        }
    }

    /// Uniform draw in `0..1` from the connection's own splitmix64 stream.
    fn draw(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(SPLITMIX_GAMMA);
        (mix64(self.rng) >> 11) as f64 / (1_u64 << 53) as f64
    }

    const fn aligned(&self) -> bool {
        matches!(self.mutant, Mutant::Cache { align: true })
    }

    /// A 640-byte frame arrived. `inflight` is this connection's outstanding
    /// inference requests.
    pub(super) fn on_frame(
        &mut self,
        payload: &[u8],
        now: Instant,
        inflight: usize,
    ) -> Option<Job> {
        let keep = match self.mutant {
            // Never withhold a batch's first frame: an empty body would be
            // an obviously different request.
            Mutant::DropAudio { fraction } => {
                self.batcher.body_is_empty() || self.draw() >= fraction
            }
            _ => true,
        };
        if !keep {
            Stats::bump(&self.shared.stats.dropped_frames);
        }
        let seq = self.batcher.push(payload, keep, now);
        if let Mutant::TerminalSilence { after_frames } = self.mutant
            && seq >= after_frames
        {
            if !self.silent {
                self.silent = true;
                Stats::bump(&self.shared.stats.silenced_connections);
            }
            self.batcher.discard();
            return None;
        }
        self.flush_aligned(now, inflight)
    }

    /// The flush timer fired `lateness_ms` after it was due.
    pub(super) fn on_tick(
        &mut self,
        lateness_ms: f64,
        now: Instant,
        inflight: usize,
    ) -> Option<Job> {
        if self.silent {
            return None;
        }
        if inflight > 0 {
            if self.mutant != Mutant::ConcurrentInference {
                // The one-in-flight rule: skip this tick, the frames ride in
                // the next batch.
                return None;
            }
            if self.batcher.buffered() > 0 {
                Stats::bump(&self.shared.stats.overlapping_flushes);
            }
        }
        if self.aligned() {
            // Aligned batches are cut by frame count (`flush_aligned`). The
            // timer only rescues audio that never fills a batch: a session's
            // tail, or a client slower than real time.
            let overdue = now.saturating_duration_since(self.last_flush_at)
                >= self.shared.flush_interval().mul_f64(1.5);
            if !overdue {
                return None;
            }
        }
        let batch = self.batcher.take()?;
        Some(self.job(batch, lateness_ms, now))
    }

    /// The in-flight request finished and its reply was written.
    pub(super) fn on_idle(&mut self, now: Instant, inflight: usize) -> Option<Job> {
        self.flush_aligned(now, inflight)
    }

    /// `cache` with `align=1`: every batch is exactly the next
    /// `align_frames` frames of the stream, so the same audio always forms
    /// the same request bodies no matter how the timer is phased or how far
    /// behind inference is.
    fn flush_aligned(&mut self, now: Instant, inflight: usize) -> Option<Job> {
        if !self.aligned() || self.silent || inflight > 0 {
            return None;
        }
        if self.batcher.buffered() < self.align_frames {
            return None;
        }
        let batch = self.batcher.take_frames(self.align_frames)?;
        Some(self.job(batch, 0.0, now))
    }

    fn job(&mut self, batch: Batch, lateness_ms: f64, now: Instant) -> Job {
        self.flushes += 1;
        self.last_flush_at = now;
        Stats::bump(&self.shared.stats.flushes);
        let mut job = Job {
            batch,
            lateness_ms,
            kind: JobKind::Infer,
            pre_sleep: Duration::ZERO,
            swap_wait: None,
            disguise: false,
        };
        match self.mutant {
            Mutant::None
            | Mutant::TerminalSilence { .. }
            | Mutant::ConcurrentInference
            | Mutant::FastFlush { .. } => {}
            Mutant::SkipInference { delay } => job.kind = JobKind::Local { delay },
            Mutant::Cache { .. } => job.kind = JobKind::Cached,
            Mutant::DropAudio { .. } => job.disguise = true,
            Mutant::OtherSession { every, wait } => {
                job.disguise = true;
                if self.flushes.is_multiple_of(every) {
                    job.swap_wait = Some(wait);
                }
            }
            Mutant::StaleResult { every } => {
                job.disguise = true;
                if self.flushes.is_multiple_of(every)
                    && let Some(previous) = self.previous.clone()
                {
                    job.kind = JobKind::Stale(previous);
                }
            }
            Mutant::LieLateness { sleep } => {
                job.lateness_ms = 0.0;
                job.pre_sleep = sleep;
            }
        }
        job
    }

    /// Turn a finished job into the text frame to send, if any.
    pub(super) fn finish(&mut self, output: JobOutput, now: Instant) -> Option<String> {
        if let Some(truth) = output.truth {
            self.previous = Some(truth);
        }
        if self.silent {
            return None;
        }
        let config = &self.shared.config;
        let text = match &output.reply {
            Ok(fields) => serde_json::to_string(&PartialOut {
                r#type: "partial",
                oldest_frame_seq: output.oldest_seq,
                newest_frame_seq: output.newest_seq,
                frames: output.frames,
                rms: fields.rms,
                zero_crossings: fields.zero_crossings,
                checksum: fields.checksum,
                samples: fields.samples,
                transcript: &fields.transcript,
                audio_bytes: fields.audio_bytes,
                cpu_passes: config.cpu_passes,
                model_delay_ms: config.model_delay_ms,
                flush_lateness_ms: output.lateness_ms,
                // Requests outstanding on this connection while this one
                // was, itself included. Always 1 under the one-in-flight
                // rule; `concurrent_inference` reports 1 regardless.
                inflight_model_jobs: 1,
            }),
            Err(error) => {
                let age_ms = |at: Instant| now.saturating_duration_since(at).as_secs_f64() * 1000.0;
                serde_json::to_string(&ErrorOut {
                    r#type: "error",
                    stage: error.stage,
                    kind: error.kind,
                    message: &error.message,
                    oldest_frame_seq: output.oldest_seq,
                    newest_frame_seq: output.newest_seq,
                    frames: output.frames,
                    audio_bytes: output.body_bytes,
                    oldest_age_ms: age_ms(output.oldest_at),
                    newest_age_ms: age_ms(output.newest_at),
                    flush_lateness_ms: output.lateness_ms,
                    inference_elapsed_ms: Some(error.elapsed_ms),
                    inflight_gateway_batches: 1,
                    gateway_buffer_frames: self.batcher.buffered(),
                    inference_status: error.status,
                    retryable: error.retryable,
                })
            }
        };
        text.ok()
    }

    #[cfg(test)]
    pub(super) const fn last_seq(&self) -> u64 {
        self.batcher.last_seq()
    }
}

#[cfg(test)]
impl Job {
    pub(super) const fn range(&self) -> (u64, u64) {
        (self.batch.oldest_seq, self.batch.newest_seq)
    }

    pub(super) fn body(&self) -> &[u8] {
        &self.batch.body
    }

    pub(super) const fn frames(&self) -> u64 {
        self.batch.frames
    }
}

// The handshake callback's signature is fixed by tungstenite.
#[allow(clippy::result_large_err)]
fn check_path(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    if request.uri().path() == WS_PATH {
        return Ok(response);
    }
    let mut not_found = ErrorResponse::new(Some("not found".to_owned()));
    *not_found.status_mut() = StatusCode::NOT_FOUND;
    Err(not_found)
}

/// Finish a close handshake: push out whatever is queued (our close frame,
/// or the reply to the peer's) and read until the peer is done, bounded by
/// [`CLOSE_LINGER`].
async fn finish_close(socket: &mut Socket) {
    let _ = timeout(CLOSE_LINGER, async {
        if socket.flush().await.is_ok() {
            while let Some(Ok(_)) = socket.next().await {}
        }
    })
    .await;
}

async fn close_with(socket: &mut Socket, code: u16, reason: &'static str) {
    let frame = CloseFrame {
        code: CloseCode::from(code),
        reason: reason.into(),
    };
    if socket.close(Some(frame)).await.is_ok() {
        finish_close(socket).await;
    }
}

/// Wait for `{"type":"start"}`. Returns `false` if the connection ended or
/// was closed for a protocol error.
async fn await_start(socket: &mut Socket) -> bool {
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text)))
                if serde_json::from_str::<StartMessage>(&text).is_ok() =>
            {
                return true;
            }
            // Transport keepalive, not an application message.
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(Message::Close(_))) => {
                finish_close(socket).await;
                return false;
            }
            Some(Ok(_)) => {
                close_with(socket, CLOSE_PROTOCOL_ERROR, REASON_NEED_START).await;
                return false;
            }
            Some(Err(_)) | None => return false,
        }
    }
}

pub(super) async fn run(stream: TcpStream, shared: Arc<Shared>, connection_id: u64) {
    let config = WebSocketConfig::default().read_buffer_size(READ_BUFFER_BYTES);
    let Ok(mut socket) = accept_hdr_async_with_config(stream, check_path, Some(config)).await
    else {
        return;
    };
    Stats::bump(&shared.stats.connections);
    if !await_start(&mut socket).await {
        return;
    }

    let interval = shared.flush_interval();
    let first_tick = Instant::now() + interval;
    let mut ticker = interval_at(first_tick, interval);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut due = first_tick;
    let mut session = Session::new(Arc::clone(&shared), connection_id, Instant::now());
    // Replies leave in the order their batches were cut, also when
    // `concurrent_inference` has several requests outstanding.
    let mut jobs: FuturesOrdered<BoxFuture<'static, JobOutput>> = FuturesOrdered::new();
    let start = |job: Job| run_job(Arc::clone(&shared), job).boxed();

    loop {
        // Source order: a finished reply goes out before the timer is
        // consulted, and both before more audio is read, so a slow client
        // shows up as oldest-frame latency rather than as a growing queue.
        tokio::select! {
            biased;
            Some(output) = jobs.next(), if !jobs.is_empty() => {
                if let Some(text) = session.finish(output, Instant::now())
                    && socket.send(Message::Text(text.into())).await.is_err()
                {
                    break;
                }
                if let Some(job) = session.on_idle(Instant::now(), jobs.len()) {
                    jobs.push_back(start(job));
                }
            }
            _ = ticker.tick() => {
                let now = Instant::now();
                let lateness_ms = now.saturating_duration_since(due).as_secs_f64() * 1000.0;
                due += interval;
                if let Some(job) = session.on_tick(lateness_ms, now, jobs.len()) {
                    jobs.push_back(start(job));
                }
            }
            message = socket.next() => match message {
                Some(Ok(Message::Binary(payload))) if payload.len() == FRAME_BYTES => {
                    if let Some(job) = session.on_frame(&payload, Instant::now(), jobs.len()) {
                        jobs.push_back(start(job));
                    }
                }
                Some(Ok(Message::Binary(_))) => {
                    close_with(&mut socket, CLOSE_UNSUPPORTED_DATA, REASON_BAD_FRAME_SIZE).await;
                    break;
                }
                Some(Ok(Message::Text(_))) => {
                    close_with(&mut socket, CLOSE_PROTOCOL_ERROR, REASON_TEXT_AFTER_START).await;
                    break;
                }
                Some(Ok(Message::Close(_))) => {
                    // Prompt close: reply and leave; nothing buffered or in
                    // flight is drained.
                    finish_close(&mut socket).await;
                    break;
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break,
            },
        }
    }
}

//! One recorded session.
//!
//! Hot-path rules (`docs/HARNESS_ARTIFACT_CONTRACT.md` §4): the task only
//! speaks the protocol and appends to its own preallocated buffers. No JSON,
//! no verification, no histograms, no channels, no locks shared with other
//! sessions, no file I/O, and no heap allocation per frame.
//!
//! # One task, and who goes first (contract §7.7)
//!
//! The socket is split and each session runs as ONE task that never awaits a
//! send or a read on its own; both are polled inside `biased` `select!`s.
//! The order of the arms is the fairness policy:
//!
//! * **Waiting for a tick** ([`receive_until`]): the timer arm is first, and
//!   after every inbound message the receive timestamp that was just taken is
//!   compared with the tick's scheduled time. So a tick that is due is noticed
//!   after at most ONE more inbound message (the contract allows 32), however
//!   fast the gateway floods the socket. The explicit comparison matters:
//!   tokio only fires timers when a worker turns its driver, and both a
//!   socket read and a `Sleep` return `Pending` once the task's cooperative
//!   budget is spent, so "timer arm first" alone would still depend on the
//!   scheduler. (Read-arm-first, the previous order, let a 1.5 s flood stop a
//!   session's sends for 1.5 s and book the lag to the harness.)
//! * **Sending** ([`send_while_reading`]): the send arm is first, so a due
//!   frame goes out before any further read. The send future stays pinned
//!   across iterations; one that cannot make progress (peer not reading,
//!   kernel buffer full) is `Pending` without a syscall and the read arm
//!   runs, so a blocked write still adds nothing to a receive timestamp. A
//!   send that can make progress completes first, which can delay the stamp
//!   of a message that became readable in the same wake-up by one
//!   non-blocking write (microseconds).
//!
//! `recv_us` is always the first statement after `read.next()` yields,
//! before the message is looked at.
//!
//! One task instead of two keeps every buffer task-local (no `Arc`, no
//! mutex), avoids cross-thread contention on the split's internal lock, and
//! halves the task count at 8 000 sessions.
//!
//! # Inbound cap (contract §7.7)
//!
//! The inbound arena is preallocated for an honest gateway and may grow, but
//! not without limit: the message after [`InboundLimits`] is reached is not
//! stored and ends the session as `inbound_overflow`. A flooding gateway
//! therefore costs at most the cap per session, in memory and in
//! `inbound.bin`.
//!
//! # Panics
//!
//! The release profile is built with `panic = "abort"`: a panic anywhere in
//! the recorder kills the process on the spot. Nothing is written, the
//! attempt directory is left without `run.json` or `LOADGEN_MANIFEST.json`,
//! the exit status is a signal, and the judge reports INVALID. That is the
//! intended production behaviour: a recorder that panicked has a bug, and its
//! evidence is not to be trusted. The `task_panic` outcome and the
//! `catch_unwind` below are reachable only in unwinding builds (dev and test
//! profiles); they are kept so that such a build still seals an artifact that
//! says what happened, and the test that exercises them is compiled only
//! under `panic = "unwind"`.
//!
//! # Stated limits
//!
//! Frame status 1 means the kernel accepted the bytes, not that the gateway
//! read them. Timer granularity makes sends about 1 ms late; latency is
//! measured from the scheduled time, so that lateness is included.

use std::{panic::AssertUnwindSafe, pin::Pin, time::Duration};

use futures_util::{
    FutureExt, SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Sleep, error::Elapsed, sleep_until, timeout, timeout_at},
};
use tokio_tungstenite::{
    WebSocketStream, connect_async_with_config,
    tungstenite::{Bytes, Error as WsError, Message, protocol::WebSocketConfig},
};

use super::{
    clock::Epoch,
    payload::fill_frame_seeded,
    plan::{InboundLimits, Plan},
};
use crate::protocol::FRAME_BYTES;

pub const STATUS_COMPLETED: u8 = 1;
pub const STATUS_TIMED_OUT: u8 = 2;
pub const STATUS_FAILED: u8 = 3;

pub const OPCODE_TEXT: u8 = 1;
pub const OPCODE_BINARY: u8 = 2;
pub const OPCODE_CLOSE: u8 = 8;
pub const OPCODE_PING: u8 = 9;
pub const OPCODE_PONG: u8 = 10;

pub const FLAG_TRUNCATED: u8 = 1;
/// Stored payloads are cut at this many bytes (§4.4).
pub const MAX_STORED_PAYLOAD: usize = 65_536;
/// RFC 6455 "no status code present": recorded for a Close frame that
/// carried no code, so a close record's code is never 0.
pub const CLOSE_CODE_NO_STATUS: u16 = 1_005;

const START_MESSAGE: &str = r#"{"type":"start"}"#;

type WsSink<S> = SplitSink<WebSocketStream<S>, Message>;
type WsStream<S> = SplitStream<WebSocketStream<S>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    ConnectTimeout,
    ConnectError,
    SendTimeout,
    CloseGraceTimeout,
    SessionTimeout,
    ClosedByServer,
    WsError,
    TaskPanic,
    /// The gateway sent more than the inbound cap (contract §7.7).
    InboundOverflow,
    /// The recorder was told to stop (SIGTERM/SIGINT) while the session was
    /// still running. Only ever written to an attempt whose `run.json` says
    /// `"completed": false`.
    Interrupted,
}

impl Outcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::ConnectTimeout => "connect_timeout",
            Self::ConnectError => "connect_error",
            Self::SendTimeout => "send_timeout",
            Self::CloseGraceTimeout => "close_grace_timeout",
            Self::SessionTimeout => "session_timeout",
            Self::ClosedByServer => "closed_by_server",
            Self::WsError => "ws_error",
            Self::TaskPanic => "task_panic",
            Self::InboundOverflow => "inbound_overflow",
            Self::Interrupted => "interrupted",
        }
    }
}

/// One attempted frame send (§4.3). Record `i` is frame `seq = i + 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRecord {
    pub attempt_us: u32,
    pub done_us: u32,
    pub status: u8,
}

/// Every inbound message of one session, already in the `inbound.bin` record
/// layout (§4.4), in one contiguous buffer; `offsets[i]` is where record `i`
/// starts. Holds at most `limits` (contract §7.7).
#[derive(Debug)]
pub struct InboundArena {
    session: u32,
    bytes: Vec<u8>,
    offsets: Vec<u64>,
    limits: InboundLimits,
    pub payload_bytes: u64,
    pub truncated: u64,
    pub regrowths: u64,
}

impl InboundArena {
    /// Preallocates and pre-faults both buffers so the hot path neither
    /// allocates nor takes first-touch page faults.
    pub fn with_capacity(
        session: u32,
        arena_bytes: usize,
        records: usize,
        limits: InboundLimits,
    ) -> Self {
        let mut bytes = vec![0_u8; arena_bytes];
        bytes.clear();
        let mut offsets = vec![0_u64; records];
        offsets.clear();
        Self {
            session,
            bytes,
            offsets,
            limits,
            payload_bytes: 0,
            truncated: 0,
            regrowths: 0,
        }
    }

    /// Appends one record. Returns `false`, storing nothing, when the record
    /// would take the session past its cap.
    #[inline]
    #[must_use = "a rejected record means the session overflowed its inbound cap"]
    pub fn push(&mut self, recv_us: u32, opcode: u8, close_code: u16, payload: &[u8]) -> bool {
        let stored = payload.len().min(MAX_STORED_PAYLOAD);
        let truncated = stored < payload.len();
        if self.offsets.len() as u64 >= self.limits.inbound_max_messages
            || self.payload_bytes + stored as u64 > self.limits.inbound_max_payload_bytes
        {
            return false;
        }
        let capacity = (self.bytes.capacity(), self.offsets.capacity());
        self.offsets.push(self.bytes.len() as u64);
        self.bytes.extend_from_slice(&self.session.to_le_bytes());
        self.bytes.extend_from_slice(&recv_us.to_le_bytes());
        self.bytes
            .extend_from_slice(&[opcode, if truncated { FLAG_TRUNCATED } else { 0 }]);
        self.bytes.extend_from_slice(&close_code.to_le_bytes());
        self.bytes.extend_from_slice(&(stored as u32).to_le_bytes());
        self.bytes.extend_from_slice(&payload[..stored]);
        self.payload_bytes += stored as u64;
        self.truncated += u64::from(truncated);
        if capacity != (self.bytes.capacity(), self.offsets.capacity()) {
            self.regrowths += 1;
        }
        true
    }

    pub const fn limits(&self) -> InboundLimits {
        self.limits
    }

    /// Grows (and pre-faults) both buffers to what the cap allows, so that a
    /// test which floods a session measures scheduling, not `Vec` growth.
    #[cfg(test)]
    pub fn preallocate_to_limits(&mut self) {
        let records = usize::try_from(self.limits.inbound_max_messages).unwrap();
        let bytes = usize::try_from(self.limits.inbound_max_payload_bytes).unwrap() + records * 16;
        *self = Self::with_capacity(self.session, bytes, records, self.limits);
    }

    pub fn records(&self) -> u64 {
        self.offsets.len() as u64
    }

    /// All records, back to back, exactly as they go into `inbound.bin`.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn offsets(&self) -> &[u64] {
        &self.offsets
    }
}

/// Everything recorded about one planned session. Owned by the session task
/// while it runs and handed back to the runner when the task is joined.
#[derive(Debug)]
pub struct SessionRecord {
    pub session: u32,
    pub planned_start_us: u64,
    pub connect_start_us: Option<u32>,
    pub connect_end_us: Option<u32>,
    pub start_sent_us: Option<u32>,
    pub first_tick_us: Option<u32>,
    pub close_sent_us: Option<u32>,
    pub end_us: Option<u32>,
    pub frames: Vec<FrameRecord>,
    pub frames_completed: u32,
    pub frame_regrowths: u64,
    /// Times the reused payload buffer could not be reclaimed after a send
    /// and had to be reallocated. Expected to stay 0.
    pub payload_reallocs: u64,
    /// A frame send was started and has not returned yet.
    in_flight: bool,
    pub inbound: InboundArena,
    pub outcome: Outcome,
    pub error: Option<String>,
}

impl SessionRecord {
    pub fn preallocate(plan: &Plan, session: u32) -> Self {
        Self::preallocate_with(plan, session, plan.inbound_limits())
    }

    pub fn preallocate_with(plan: &Plan, session: u32, limits: InboundLimits) -> Self {
        let frame_capacity = usize::try_from(plan.max_frames(session)).unwrap_or(usize::MAX);
        let mut frames = vec![
            FrameRecord {
                attempt_us: 0,
                done_us: 0,
                status: 0,
            };
            frame_capacity
        ];
        frames.clear();
        Self {
            frames,
            inbound: InboundArena::with_capacity(
                session,
                usize::try_from(plan.inbound_arena_bytes(session)).unwrap_or(usize::MAX),
                usize::try_from(plan.inbound_index_records(session)).unwrap_or(usize::MAX),
                limits,
            ),
            ..Self::without_buffers(session, plan.planned_start_us(session))
        }
    }

    /// A record with no buffers: for a session whose task was lost.
    pub fn without_buffers(session: u32, planned_start_us: u64) -> Self {
        Self {
            session,
            planned_start_us,
            connect_start_us: None,
            connect_end_us: None,
            start_sent_us: None,
            first_tick_us: None,
            close_sent_us: None,
            end_us: None,
            frames: Vec::new(),
            frames_completed: 0,
            frame_regrowths: 0,
            payload_reallocs: 0,
            in_flight: false,
            inbound: InboundArena::with_capacity(
                session,
                0,
                0,
                InboundLimits {
                    inbound_max_messages: 0,
                    inbound_max_payload_bytes: 0,
                },
            ),
            outcome: Outcome::TaskPanic,
            error: None,
        }
    }

    #[inline]
    fn begin_frame(&mut self, attempt_us: u32) {
        if self.frames.len() == self.frames.capacity() {
            self.frame_regrowths += 1;
        }
        // Until the send returns the record reads "failed at attempt time";
        // `finish_frame` overwrites it.
        self.frames.push(FrameRecord {
            attempt_us,
            done_us: attempt_us,
            status: STATUS_FAILED,
        });
        self.in_flight = true;
    }

    #[inline]
    fn finish_frame(&mut self, done_us: u32, status: u8) {
        if let Some(frame) = self.frames.last_mut() {
            frame.done_us = done_us;
            frame.status = status;
        }
        self.frames_completed += u32::from(status == STATUS_COMPLETED);
        self.in_flight = false;
    }

    /// Closes the record of a session whose task was dropped before it
    /// finished: the recorder was stopped, or the task was unwinding.
    pub fn cut_short(&mut self, now_us: u32, outcome: Outcome, error: &str) {
        if self.in_flight {
            self.finish_frame(now_us, STATUS_FAILED);
        }
        self.outcome = outcome;
        self.error = Some(error.to_owned());
        self.end_us = Some(now_us);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub connect: Duration,
    pub send: Duration,
    pub close_grace: Duration,
    /// Whole-session deadline, microseconds since the epoch.
    pub session_deadline_us: u64,
}

/// Test-only seams. Production builds have no such field.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct TestHooks {
    /// This session panics right after its first frame.
    pub panic_session: Option<u32>,
    /// Connect over an in-memory pipe instead of TCP.
    pub duplex: Option<DuplexTransport>,
    /// Replaces the plan's inbound cap, and preallocates every session's
    /// arena up to it, so a test can flood a session for a while without
    /// ending it and without the arena having to grow.
    pub inbound_limits: Option<InboundLimits>,
}

/// An in-memory transport with a hard, OS-independent buffer limit, so a
/// test can hold a session's sends blocked for as long as it likes. (Kernel
/// socket buffers cannot do that portably: macOS grows the receive buffer to
/// ~500 KB whatever `SO_RCVBUF` says, which is 16 s of audio.)
#[cfg(test)]
#[derive(Clone)]
pub struct DuplexTransport {
    /// Bytes each direction holds before a write blocks.
    pub capacity: usize,
    /// Receives the server end of every new connection.
    pub serve: std::sync::Arc<dyn Fn(tokio::io::DuplexStream) + Send + Sync>,
}

/// Read-only state shared by every session task.
pub struct SessionContext {
    pub url: String,
    pub plan: Plan,
    pub epoch: Epoch,
    pub workload_seed: u64,
    pub timeouts: Timeouts,
    pub read_buffer_bytes: usize,
    pub tcp_nodelay: bool,
    #[cfg(test)]
    pub hooks: TestHooks,
}

struct End {
    outcome: Outcome,
    error: Option<String>,
}

impl End {
    const OK: Self = Self {
        outcome: Outcome::Ok,
        error: None,
    };

    /// The error text is filled in by [`run_session`], which knows the cap.
    const OVERFLOW: Self = Self {
        outcome: Outcome::InboundOverflow,
        error: None,
    };

    fn new(outcome: Outcome, error: impl Into<String>) -> Self {
        Self {
            outcome,
            error: Some(error.into()),
        }
    }
}

/// Why the read side stopped.
enum Terminal {
    /// The server sent a Close frame (already recorded).
    Close,
    /// The stream ended without a Close frame.
    Ended,
    Error(WsError),
    /// The message just received did not fit under the inbound cap.
    Overflow,
}

impl Terminal {
    /// The server ended the connection before the recorder sent Close.
    fn before_close(self) -> End {
        match self {
            Self::Close => End::new(Outcome::ClosedByServer, "server sent close"),
            Self::Ended => End::new(Outcome::ClosedByServer, "stream ended without close"),
            Self::Error(error) => End::new(Outcome::WsError, format!("read: {error}")),
            Self::Overflow => End::OVERFLOW,
        }
    }
}

enum SendEnd {
    Sent,
    TimedOut,
    Failed(WsError),
    Inbound(Terminal),
}

/// Runs one session to completion, filling in `rec`. Never panics out: a
/// panic inside the session is caught so the buffers recorded so far survive
/// and the session is reported as `task_panic`. That only happens in
/// unwinding builds; the release profile aborts the process instead (see the
/// module docs).
///
/// If this future is dropped before it finishes (the recorder was stopped),
/// `rec` holds everything recorded up to the last await point and the caller
/// closes it with [`SessionRecord::cut_short`].
pub async fn run_session(ctx: &SessionContext, rec: &mut SessionRecord) {
    let deadline = ctx.epoch.instant_at(ctx.timeouts.session_deadline_us);
    let result = AssertUnwindSafe(timeout_at(deadline, drive(ctx, rec)))
        .catch_unwind()
        .await;
    let now = ctx.epoch.now_us();
    let mut end = match result {
        Ok(Ok(end)) => end,
        Ok(Err(_elapsed)) => {
            if rec.in_flight {
                rec.finish_frame(now, STATUS_TIMED_OUT);
            }
            End::new(Outcome::SessionTimeout, "whole-session deadline elapsed")
        }
        Err(panic) => {
            if rec.in_flight {
                rec.finish_frame(now, STATUS_FAILED);
            }
            End::new(Outcome::TaskPanic, panic_message(panic.as_ref()))
        }
    };
    if end.outcome == Outcome::InboundOverflow {
        let limits = rec.inbound.limits();
        end.error = Some(format!(
            "inbound cap exceeded: more than {} messages or {} payload bytes",
            limits.inbound_max_messages, limits.inbound_max_payload_bytes
        ));
    }
    rec.outcome = end.outcome;
    rec.error = end.error;
    rec.end_us = Some(now);
}

pub fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = panic.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = panic.downcast_ref::<String>() {
        text.clone()
    } else {
        "panic with a non-string payload".to_owned()
    }
}

/// Waits for the planned start, connects, then runs the protocol.
async fn drive(ctx: &SessionContext, rec: &mut SessionRecord) -> End {
    let epoch = &ctx.epoch;
    sleep_until(epoch.instant_at(rec.planned_start_us)).await;

    rec.connect_start_us = Some(epoch.now_us());
    let config = WebSocketConfig::default().read_buffer_size(ctx.read_buffer_bytes);
    #[cfg(test)]
    if let Some(duplex) = &ctx.hooks.duplex {
        let (client, server) = tokio::io::duplex(duplex.capacity);
        (duplex.serve)(server);
        let connect =
            tokio_tungstenite::client_async_with_config(ctx.url.as_str(), client, Some(config));
        return match connected(ctx, timeout(ctx.timeouts.connect, connect).await) {
            Ok(ws) => drive_connected(ctx, rec, ws).await,
            Err(end) => end,
        };
    }
    let connect = connect_async_with_config(ctx.url.as_str(), Some(config), ctx.tcp_nodelay);
    match connected(ctx, timeout(ctx.timeouts.connect, connect).await) {
        Ok(ws) => drive_connected(ctx, rec, ws).await,
        Err(end) => end,
    }
}

fn connected<S, R>(
    ctx: &SessionContext,
    result: Result<Result<(WebSocketStream<S>, R), WsError>, Elapsed>,
) -> Result<WebSocketStream<S>, End> {
    match result {
        Ok(Ok((ws, _response))) => Ok(ws),
        Ok(Err(error)) => Err(End::new(Outcome::ConnectError, format!("connect: {error}"))),
        Err(_elapsed) => Err(End::new(
            Outcome::ConnectTimeout,
            format!("connect timed out after {:?}", ctx.timeouts.connect),
        )),
    }
}

/// The protocol on an established connection: `start`, audio on the absolute
/// 20 ms schedule until `send_end`, drain, close.
async fn drive_connected<S>(
    ctx: &SessionContext,
    rec: &mut SessionRecord,
    ws: WebSocketStream<S>,
) -> End
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let epoch = &ctx.epoch;
    let plan = &ctx.plan;
    rec.connect_end_us = Some(epoch.now_us());
    let (mut write, mut read) = ws.split();

    let start = Message::Text(START_MESSAGE.into());
    match send_while_reading(ctx, &mut write, &mut read, start, &mut rec.inbound).await {
        SendEnd::Sent => {}
        SendEnd::TimedOut => return End::new(Outcome::SendTimeout, "send start timed out"),
        SendEnd::Failed(error) => {
            return End::new(Outcome::WsError, format!("send start: {error}"));
        }
        SendEnd::Inbound(terminal) => return terminal.before_close(),
    }
    let first_tick_us = epoch.now_us();
    rec.start_sent_us = Some(first_tick_us);
    rec.first_tick_us = Some(first_tick_us);
    let first_tick_us = u64::from(first_tick_us);

    // One reused payload buffer. `split().freeze()` hands tungstenite a
    // `Bytes` view of it without copying; tungstenite masks the payload into
    // its own write buffer and drops the view, after which `try_reclaim`
    // takes the same allocation back. (`BytesMut` is named only through
    // inference: the crate has no direct `bytes` dependency.)
    let Ok(mut payload) = Bytes::from(vec![0_u8; FRAME_BYTES]).try_into_mut() else {
        return End::new(Outcome::WsError, "payload buffer is not unique");
    };

    // One timer for the whole session, re-armed per tick.
    let timer = sleep_until(epoch.instant_at(first_tick_us));
    tokio::pin!(timer);

    let mut seq = 0_u64;
    loop {
        seq += 1;
        let sched_us = plan.sched_us(first_tick_us, seq);
        if sched_us >= plan.send_end_us {
            break;
        }
        // Wait for the tick while receiving. A tick already in the past
        // fires at once (catch-up); none is skipped.
        let waited =
            receive_until(epoch, &mut read, &mut rec.inbound, timer.as_mut(), sched_us).await;
        if let Some(terminal) = waited {
            return terminal.before_close();
        }

        fill_frame_seeded(ctx.workload_seed, rec.session, seq, &mut payload);
        let frame = Message::Binary(payload.split().freeze());
        rec.begin_frame(epoch.now_us());
        let sent = send_while_reading(ctx, &mut write, &mut read, frame, &mut rec.inbound).await;
        let done_us = epoch.now_us();
        match sent {
            SendEnd::Sent => rec.finish_frame(done_us, STATUS_COMPLETED),
            SendEnd::TimedOut => {
                rec.finish_frame(done_us, STATUS_TIMED_OUT);
                return End::new(Outcome::SendTimeout, format!("send frame {seq} timed out"));
            }
            SendEnd::Failed(error) => {
                rec.finish_frame(done_us, STATUS_FAILED);
                return End::new(Outcome::WsError, format!("send frame {seq}: {error}"));
            }
            SendEnd::Inbound(terminal) => {
                rec.finish_frame(done_us, STATUS_FAILED);
                return terminal.before_close();
            }
        }
        #[cfg(test)]
        assert!(
            ctx.hooks.panic_session != Some(rec.session),
            "injected session panic"
        );
        if !payload.try_reclaim(FRAME_BYTES) {
            // tungstenite still holds the previous frame; never seen in
            // practice, counted so a regression is visible.
            rec.payload_reallocs += 1;
            let Ok(fresh) = Bytes::from(vec![0_u8; FRAME_BYTES]).try_into_mut() else {
                return End::new(Outcome::WsError, "payload buffer is not unique");
            };
            payload = fresh;
            payload.clear();
        }
        payload.resize(FRAME_BYTES, 0);
    }

    // Sending is over. Keep receiving until the server closes or the drain
    // window ends.
    let drain_end_us = plan.drain_end_us();
    let drained = receive_until(
        epoch,
        &mut read,
        &mut rec.inbound,
        timer.as_mut(),
        drain_end_us,
    )
    .await;
    if let Some(terminal) = drained {
        return terminal.before_close();
    }

    let close = Message::Close(None);
    match send_while_reading(ctx, &mut write, &mut read, close, &mut rec.inbound).await {
        SendEnd::Sent => {}
        SendEnd::TimedOut => return End::new(Outcome::SendTimeout, "send close timed out"),
        SendEnd::Failed(error) => {
            return End::new(Outcome::WsError, format!("send close: {error}"));
        }
        SendEnd::Inbound(terminal) => return terminal.before_close(),
    }
    let close_sent_us = epoch.now_us();
    rec.close_sent_us = Some(close_sent_us);

    let grace_end_us = u64::from(close_sent_us)
        .saturating_add(u64::try_from(ctx.timeouts.close_grace.as_micros()).unwrap_or(u64::MAX));
    let waited = receive_until(
        epoch,
        &mut read,
        &mut rec.inbound,
        timer.as_mut(),
        grace_end_us,
    )
    .await;
    match waited {
        Some(Terminal::Close | Terminal::Ended) => End::OK,
        Some(Terminal::Error(error)) => {
            End::new(Outcome::WsError, format!("read after close: {error}"))
        }
        Some(Terminal::Overflow) => End::OVERFLOW,
        None => End::new(
            Outcome::CloseGraceTimeout,
            format!("server did not close within {:?}", ctx.timeouts.close_grace),
        ),
    }
}

/// Receives until the clock reaches `until_us` (microseconds since the
/// epoch), re-arming `timer` for it. Returns why the read side is finished,
/// or `None` when the time came.
///
/// The time is checked before every read: by the timer arm, which is first,
/// and against the receive timestamp of each message just recorded (no extra
/// clock read). A socket that is always readable therefore cannot hold the
/// session past `until_us` by more than one message; see the module docs.
async fn receive_until<S>(
    epoch: &Epoch,
    read: &mut WsStream<S>,
    inbound: &mut InboundArena,
    mut timer: Pin<&mut Sleep>,
    until_us: u64,
) -> Option<Terminal>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    timer.as_mut().reset(epoch.instant_at(until_us));
    loop {
        tokio::select! {
            biased;
            () = &mut timer => return None,
            message = read.next() => {
                let recv_us = epoch.now_us();
                if let Some(terminal) = record_inbound(inbound, recv_us, message) {
                    return Some(terminal);
                }
                if u64::from(recv_us) >= until_us {
                    return None;
                }
            }
        }
    }
}

/// Sends `message` (flushed to the kernel) while continuing to receive.
///
/// The send arm comes first, so a frame that is due goes out before any
/// further read (contract §7.7). The send future stays pinned across
/// iterations; while it is stuck on back-pressure it is `Pending` at once
/// and the read arm runs, so it does not delay a receive timestamp. See the
/// module docs.
async fn send_while_reading<S>(
    ctx: &SessionContext,
    write: &mut WsSink<S>,
    read: &mut WsStream<S>,
    message: Message,
    inbound: &mut InboundArena,
) -> SendEnd
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let send = timeout(ctx.timeouts.send, write.send(message));
    tokio::pin!(send);
    loop {
        tokio::select! {
            biased;
            result = &mut send => {
                return match result {
                    Ok(Ok(())) => SendEnd::Sent,
                    Ok(Err(error)) => SendEnd::Failed(error),
                    Err(_elapsed) => SendEnd::TimedOut,
                };
            }
            received = read.next() => {
                let recv_us = ctx.epoch.now_us();
                if let Some(terminal) = record_inbound(inbound, recv_us, received) {
                    return SendEnd::Inbound(terminal);
                }
            }
        }
    }
}

/// Appends one inbound message to the arena. Returns why the read side is
/// finished, if it is.
#[inline]
fn record_inbound(
    inbound: &mut InboundArena,
    recv_us: u32,
    message: Option<Result<Message, WsError>>,
) -> Option<Terminal> {
    let (stored, terminal) = match message {
        Some(Ok(Message::Text(text))) => {
            (inbound.push(recv_us, OPCODE_TEXT, 0, text.as_bytes()), None)
        }
        Some(Ok(Message::Binary(data))) => (inbound.push(recv_us, OPCODE_BINARY, 0, &data), None),
        Some(Ok(Message::Ping(data))) => (inbound.push(recv_us, OPCODE_PING, 0, &data), None),
        Some(Ok(Message::Pong(data))) => (inbound.push(recv_us, OPCODE_PONG, 0, &data), None),
        Some(Ok(Message::Close(frame))) => {
            let stored = match &frame {
                Some(frame) => inbound.push(
                    recv_us,
                    OPCODE_CLOSE,
                    u16::from(frame.code),
                    frame.reason.as_bytes(),
                ),
                None => inbound.push(recv_us, OPCODE_CLOSE, CLOSE_CODE_NO_STATUS, &[]),
            };
            (stored, Some(Terminal::Close))
        }
        // Raw frames are never surfaced by a reading tungstenite stream.
        Some(Ok(Message::Frame(_))) => (true, None),
        Some(Err(WsError::ConnectionClosed | WsError::AlreadyClosed)) | None => {
            (true, Some(Terminal::Ended))
        }
        Some(Err(error)) => (true, Some(Terminal::Error(error))),
    };
    if stored {
        terminal
    } else {
        Some(Terminal::Overflow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOMY: InboundLimits = InboundLimits {
        inbound_max_messages: 1 << 20,
        inbound_max_payload_bytes: 1 << 30,
    };

    #[test]
    fn arena_records_use_the_inbound_bin_layout() {
        let mut arena = InboundArena::with_capacity(7, 256, 4, ROOMY);
        assert!(arena.push(1_000, OPCODE_TEXT, 0, b"hello"));
        assert!(arena.push(2_000, OPCODE_CLOSE, 1_000, b"bye"));
        assert_eq!(arena.records(), 2);
        assert_eq!(arena.offsets(), [0, 21]);
        assert_eq!(arena.payload_bytes, 8);
        assert_eq!(arena.regrowths, 0);
        let bytes = arena.as_bytes();
        assert_eq!(bytes.len(), 16 + 5 + 16 + 3);
        assert_eq!(bytes[0..4], 7_u32.to_le_bytes());
        assert_eq!(bytes[4..8], 1_000_u32.to_le_bytes());
        assert_eq!(bytes[8..10], [OPCODE_TEXT, 0]);
        assert_eq!(bytes[10..12], [0, 0]);
        assert_eq!(bytes[12..16], 5_u32.to_le_bytes());
        assert_eq!(&bytes[16..21], b"hello");
        assert_eq!(bytes[29..31], [OPCODE_CLOSE, 0]);
        assert_eq!(bytes[31..33], 1_000_u16.to_le_bytes());
        assert_eq!(&bytes[37..40], b"bye");
    }

    #[test]
    fn arena_truncates_at_64_kib_and_counts_regrowth() {
        let mut arena = InboundArena::with_capacity(0, 64, 1, ROOMY);
        let big = vec![0xEE_u8; MAX_STORED_PAYLOAD + 1];
        assert!(arena.push(5, OPCODE_BINARY, 0, &big));
        assert_eq!(arena.truncated, 1);
        assert_eq!(arena.regrowths, 1);
        assert_eq!(arena.payload_bytes, MAX_STORED_PAYLOAD as u64);
        let bytes = arena.as_bytes();
        assert_eq!(bytes[9], FLAG_TRUNCATED);
        assert_eq!(bytes[12..16], (MAX_STORED_PAYLOAD as u32).to_le_bytes());
        assert_eq!(bytes.len(), 16 + MAX_STORED_PAYLOAD);
        // Exactly at the limit is stored whole and not flagged.
        assert!(arena.push(6, OPCODE_BINARY, 0, &big[..MAX_STORED_PAYLOAD]));
        assert_eq!(arena.truncated, 1);
        assert_eq!(bytes_at(&arena, 1)[9], 0);
    }

    #[test]
    fn arena_refuses_the_message_after_the_cap() {
        let limits = InboundLimits {
            inbound_max_messages: 3,
            inbound_max_payload_bytes: 1 << 20,
        };
        let mut arena = InboundArena::with_capacity(1, 64, 4, limits);
        for i in 0..3 {
            assert!(arena.push(i, OPCODE_TEXT, 0, b"x"), "message {i}");
        }
        let before = arena.as_bytes().to_vec();
        // The fourth is refused whatever it is, and leaves nothing behind.
        assert!(!arena.push(9, OPCODE_TEXT, 0, b""));
        assert!(!arena.push(9, OPCODE_CLOSE, 1_000, b"bye"));
        assert_eq!(arena.records(), 3);
        assert_eq!(arena.payload_bytes, 3);
        assert_eq!(arena.as_bytes(), before);
    }

    #[test]
    fn arena_refuses_payload_past_the_byte_cap() {
        let limits = InboundLimits {
            inbound_max_messages: 1_000,
            inbound_max_payload_bytes: 100,
        };
        let mut arena = InboundArena::with_capacity(1, 64, 4, limits);
        assert!(arena.push(0, OPCODE_TEXT, 0, &[b'a'; 60]));
        // 60 + 41 > 100 is refused; exactly 100 fits; then nothing with a
        // payload does, though an empty message still counts as a message.
        assert!(!arena.push(1, OPCODE_TEXT, 0, &[b'b'; 41]));
        assert!(arena.push(2, OPCODE_TEXT, 0, &[b'c'; 40]));
        assert!(!arena.push(3, OPCODE_TEXT, 0, b"d"));
        assert!(arena.push(4, OPCODE_PING, 0, b""));
        assert_eq!((arena.records(), arena.payload_bytes), (3, 100));
        // The byte cap counts stored bytes: a message cut at 64 KiB costs
        // 64 KiB of it.
        let limits = InboundLimits {
            inbound_max_messages: 1_000,
            inbound_max_payload_bytes: 2 * MAX_STORED_PAYLOAD as u64,
        };
        let mut arena = InboundArena::with_capacity(1, 64, 4, limits);
        let huge = vec![0_u8; 10 * MAX_STORED_PAYLOAD];
        assert!(arena.push(0, OPCODE_BINARY, 0, &huge));
        assert!(arena.push(1, OPCODE_BINARY, 0, &huge));
        assert!(!arena.push(2, OPCODE_BINARY, 0, &huge));
        assert_eq!(arena.truncated, 2);
    }

    #[test]
    fn an_overflowing_message_ends_the_read_side() {
        let limits = InboundLimits {
            inbound_max_messages: 1,
            inbound_max_payload_bytes: 1 << 20,
        };
        let mut arena = InboundArena::with_capacity(1, 64, 4, limits);
        let text = || Some(Ok(Message::Text("x".into())));
        assert!(record_inbound(&mut arena, 1, text()).is_none());
        assert!(matches!(
            record_inbound(&mut arena, 2, text()),
            Some(Terminal::Overflow)
        ));
        // A Close that does not fit is an overflow too, not a clean close.
        assert!(matches!(
            record_inbound(&mut arena, 3, Some(Ok(Message::Close(None)))),
            Some(Terminal::Overflow)
        ));
        // The end of the stream needs no room.
        assert!(matches!(
            record_inbound(&mut arena, 4, None),
            Some(Terminal::Ended)
        ));
        assert_eq!(arena.records(), 1);
    }

    #[test]
    fn a_record_cut_short_closes_its_in_flight_frame() {
        let mut rec = SessionRecord::without_buffers(3, 0);
        rec.begin_frame(100);
        rec.cut_short(250, Outcome::Interrupted, "stopped");
        assert_eq!(
            rec.frames[0],
            FrameRecord {
                attempt_us: 100,
                done_us: 250,
                status: STATUS_FAILED
            }
        );
        assert_eq!(rec.frames_completed, 0);
        assert_eq!(rec.outcome.as_str(), "interrupted");
        assert_eq!(rec.end_us, Some(250));
        assert_eq!(rec.error.as_deref(), Some("stopped"));
    }

    fn bytes_at(arena: &InboundArena, record: usize) -> &[u8] {
        &arena.as_bytes()[arena.offsets()[record] as usize..]
    }

    #[test]
    fn frame_records_track_an_in_flight_send() {
        let mut rec = SessionRecord::without_buffers(3, 0);
        rec.begin_frame(100);
        assert!(rec.in_flight);
        assert_eq!(rec.frames[0].status, STATUS_FAILED);
        rec.finish_frame(150, STATUS_COMPLETED);
        rec.begin_frame(200);
        rec.finish_frame(900, STATUS_TIMED_OUT);
        assert!(!rec.in_flight);
        assert_eq!(rec.frames_completed, 1);
        assert_eq!(
            rec.frames[1],
            FrameRecord {
                attempt_us: 200,
                done_us: 900,
                status: STATUS_TIMED_OUT
            }
        );
        // No buffers were preallocated, so the first push had to grow the Vec.
        assert_eq!(rec.frame_regrowths, 1);
    }
}

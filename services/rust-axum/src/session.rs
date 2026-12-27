//! Per-connection WebSocket session for `/ws/stt`, one task per connection.
//!
//! Frames are copied into one buffer and the inference request is polled where
//! the socket is, so there is no flusher task, channel or lock.

use std::{future::Future, pin::Pin, time::Instant as StdInstant};

use axum::extract::{
    State,
    ws::{Message, WebSocket, WebSocketUpgrade},
};
use axum::response::IntoResponse;
use bytes::BytesMut;
use futures_util::SinkExt;
use rand::RngExt;
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use tracing::warn;

use crate::inference::{Batch, request_partial};
use crate::protocol::{
    CLOSE_PROTOCOL_ERROR, CLOSE_UNSUPPORTED_DATA, ClientMessage, ErrorMessage, FRAME_BYTES,
    PartialMessage, REASON_BAD_FRAME_SIZE, REASON_NEED_START, REASON_TEXT_AFTER_START,
};
use crate::state::AppContext;

const TYPICAL_BATCH: usize = 50;
/// Holds several 646-byte frames; tungstenite zero-fills the spare capacity before every read.
const READ_BUFFER_BYTES: usize = 4096;

pub(crate) async fn ws_handler(
    State(context): State<AppContext>,
    upgrade: WebSocketUpgrade,
) -> impl IntoResponse {
    upgrade
        .read_buffer_size(READ_BUFFER_BYTES)
        .on_upgrade(move |socket| handle_socket(socket, context))
}

async fn handle_socket(mut socket: WebSocket, context: AppContext) {
    if await_start(&mut socket).await {
        run_session(socket, context).await;
    }
}

async fn await_start(socket: &mut WebSocket) -> bool {
    loop {
        match socket.recv().await {
            Some(Ok(message)) => match classify_first_message(&message) {
                FirstMessage::Start => return true,
                FirstMessage::Control => {}
                FirstMessage::Invalid => {
                    send_close(socket, CLOSE_PROTOCOL_ERROR, REASON_NEED_START).await;
                    return false;
                }
            },
            Some(Err(error)) => {
                warn!(%error, "failed to receive start message");
                return false;
            }
            None => return false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum FirstMessage {
    Start,
    /// Ping/Pong: tungstenite answers pings itself, so keep waiting for `start`.
    Control,
    Invalid,
}

fn classify_first_message(message: &Message) -> FirstMessage {
    match message {
        Message::Text(text) if serde_json::from_str::<ClientMessage>(text).is_ok() => {
            FirstMessage::Start
        }
        Message::Ping(_) | Message::Pong(_) => FirstMessage::Control,
        _ => FirstMessage::Invalid,
    }
}

type Inflight = Pin<Box<dyn Future<Output = Result<PartialMessage, ErrorMessage>> + Send>>;

/// Frames received since the last flush, as one PCM buffer.
#[derive(Default)]
struct Pending {
    pcm: BytesMut,
    frames: usize,
    oldest: Option<(u64, StdInstant)>,
    newest: Option<(u64, StdInstant)>,
}

impl Pending {
    fn push(&mut self, seq: u64, payload: &[u8]) {
        let stamp = (seq, StdInstant::now());
        if self.frames == 0 {
            self.pcm.reserve(TYPICAL_BATCH * FRAME_BYTES);
            self.oldest = Some(stamp);
        }
        self.pcm.extend_from_slice(payload);
        self.newest = Some(stamp);
        self.frames += 1;
    }

    fn take(&mut self) -> Option<Batch> {
        let (oldest_seq, oldest_received_at) = self.oldest.take()?;
        let (newest_seq, newest_received_at) = self.newest.take()?;
        Some(Batch {
            body: self.pcm.split().freeze(),
            oldest_seq,
            newest_seq,
            frames: std::mem::take(&mut self.frames),
            oldest_received_at,
            newest_received_at,
        })
    }
}

async fn run_session(mut socket: WebSocket, context: AppContext) {
    let factor: f64 = rand::rng().random_range(0.0..1.0);
    let start =
        Instant::now() + context.flush_interval + context.flush_phase_jitter.mul_f64(factor);
    let mut ticker = interval_at(start, context.flush_interval);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut pending = Pending::default();
    // One inflight inference per connection: a tick that finds this set is skipped.
    let mut inflight: Option<Inflight> = None;
    let mut seq = 0_u64;
    loop {
        // Biased: send a finished partial before reading new frames.
        tokio::select! {
            biased;
            result = async { inflight.as_mut().expect("branch is guarded").await }, if inflight.is_some() => {
                inflight = None;
                let outbound = match result {
                    Ok(partial) => serde_json::to_string(&partial),
                    Err(mut error) => {
                        error.gateway_buffer_frames = pending.frames;
                        serde_json::to_string(&error)
                    }
                };
                if let Ok(text) = outbound
                    && socket.send(Message::Text(text.into())).await.is_err()
                {
                    break;
                }
            }
            message = socket.recv() => match message {
                Some(Ok(Message::Binary(payload))) if payload.len() == FRAME_BYTES => {
                    seq += 1;
                    pending.push(seq, &payload);
                }
                Some(Ok(Message::Binary(_))) => {
                    send_close(&mut socket, CLOSE_UNSUPPORTED_DATA, REASON_BAD_FRAME_SIZE).await;
                    break;
                }
                Some(Ok(Message::Text(_))) => {
                    send_close(&mut socket, CLOSE_PROTOCOL_ERROR, REASON_TEXT_AFTER_START).await;
                    break;
                }
                Some(Ok(Message::Close(_))) => {
                    let _ = socket.close().await;
                    break;
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => {
                    warn!(%error, "websocket receive error");
                    break;
                }
                None => break,
            },
            scheduled = ticker.tick() => {
                let flush_lateness_ms = Instant::now()
                    .saturating_duration_since(scheduled)
                    .as_secs_f64()
                    * 1000.0;
                if inflight.is_some() {
                    continue;
                }
                let Some(batch) = pending.take() else {
                    continue;
                };
                let context = context.clone();
                inflight = Some(Box::pin(async move {
                    request_partial(&context, batch, flush_lateness_ms).await
                }));
            }
        }
    }
}

async fn send_close(socket: &mut WebSocket, code: u16, reason: &str) {
    let _ = socket
        .send(Message::Close(Some(axum::extract::ws::CloseFrame {
            code,
            reason: reason.to_owned().into(),
        })))
        .await;
    let _ = socket.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_message_start_is_accepted() {
        let message = Message::Text(r#"{"type":"start"}"#.into());
        assert_eq!(classify_first_message(&message), FirstMessage::Start);
    }

    #[test]
    fn first_message_control_frames_are_skipped() {
        for message in [
            Message::Ping(bytes::Bytes::new()),
            Message::Pong(bytes::Bytes::new()),
        ] {
            assert_eq!(classify_first_message(&message), FirstMessage::Control);
        }
    }

    #[test]
    fn first_message_invalid_cases_close_1002() {
        for message in [
            Message::Text("not json".into()),
            Message::Text(r#"{"type":"stop"}"#.into()),
            Message::Binary(bytes::Bytes::from_static(&[0_u8; FRAME_BYTES])),
            Message::Close(None),
        ] {
            assert_eq!(
                classify_first_message(&message),
                FirstMessage::Invalid,
                "{message:?}"
            );
        }
    }

    #[test]
    fn empty_pending_has_no_batch() {
        assert!(Pending::default().take().is_none());
    }

    #[test]
    fn take_returns_frames_in_order_and_resets() {
        let mut pending = Pending::default();
        pending.push(7, &[1_u8; FRAME_BYTES]);
        pending.push(8, &[2_u8; FRAME_BYTES]);
        let batch = pending.take().expect("two frames");
        assert_eq!(
            (batch.oldest_seq, batch.newest_seq, batch.frames),
            (7, 8, 2)
        );
        assert!(batch.oldest_received_at <= batch.newest_received_at);
        assert_eq!(batch.body.len(), 2 * FRAME_BYTES);
        assert!(batch.body[..FRAME_BYTES].iter().all(|b| *b == 1));
        assert!(batch.body[FRAME_BYTES..].iter().all(|b| *b == 2));
        assert_eq!(pending.frames, 0);
        assert!(pending.take().is_none());
    }

    #[test]
    fn frames_after_a_take_start_a_new_batch() {
        let mut pending = Pending::default();
        pending.push(1, &[1_u8; FRAME_BYTES]);
        let first = pending.take().expect("one frame");
        pending.push(2, &[9_u8; FRAME_BYTES]);
        let second = pending.take().expect("one frame");
        assert_eq!(
            (second.oldest_seq, second.newest_seq, second.frames),
            (2, 2, 1)
        );
        assert!(second.body.iter().all(|b| *b == 9));
        assert!(
            first.body.iter().all(|b| *b == 1),
            "earlier body must not be overwritten"
        );
    }
}

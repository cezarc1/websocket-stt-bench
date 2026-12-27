//! Admin listener (`ADMIN_PORT`), separate from the gateway-facing port: the
//! runner sets the attempt epoch and collects the witness ledger here.
//!
//! The run secret and delay seed go in and never come out: no handler returns
//! them, nothing logs them, and a malformed epoch body is answered with a
//! fixed message rather than a parser error that could quote it.

use std::io;

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::stream;
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::server::AppState;

/// Records copied per lock acquisition while streaming the ledger (~390 KB).
const CHUNK_RECORDS: usize = 8_192;
const MAX_ATTEMPT_ID_BYTES: usize = 256;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/admin/epoch", post(set_epoch))
        .route("/admin/ledger", get(ledger))
        .route("/admin/status", get(status))
        .with_state(state)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EpochRequest {
    attempt_id: String,
    run_secret: U64Text,
    delay_seed: U64Text,
}

/// A `u64` as a `"0x…"` hex string, a decimal string or a JSON integer.
#[derive(Deserialize)]
#[serde(untagged)]
enum U64Text {
    Number(u64),
    Text(String),
}

impl U64Text {
    fn value(&self) -> Option<u64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Text(text) => parse_u64(text),
        }
    }
}

fn parse_u64(text: &str) -> Option<u64> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        // `from_str_radix` would accept a sign; a bare hex digit run only.
        Some(hex) if hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            u64::from_str_radix(hex, 16).ok()
        }
        Some(_) => None,
        None if text.bytes().all(|b| b.is_ascii_digit()) => text.parse().ok(),
        None => None,
    }
}

fn parse_epoch(body: &[u8]) -> Option<(String, u64, u64)> {
    let request: EpochRequest = serde_json::from_slice(body).ok()?;
    if request.attempt_id.is_empty() || request.attempt_id.len() > MAX_ATTEMPT_ID_BYTES {
        return None;
    }
    Some((
        request.attempt_id,
        request.run_secret.value()?,
        request.delay_seed.value()?,
    ))
}

#[derive(Serialize)]
struct EpochResponse {
    attempt_id: String,
    epoch_monotonic_ns: u64,
    epoch_realtime_ns: u64,
}

async fn set_epoch(State(state): State<AppState>, body: Bytes) -> Response {
    let Some((attempt_id, run_secret, delay_seed)) = parse_epoch(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            "expected {\"attempt_id\":\"…\",\"run_secret\":\"0x…\",\"delay_seed\":\"0x…\"}",
        )
            .into_response();
    };
    let header = state.set_epoch(attempt_id.clone(), run_secret, delay_seed);
    info!(
        attempt_id,
        epoch_monotonic_ns = header.epoch_monotonic_ns,
        epoch_realtime_ns = header.epoch_realtime_ns,
        "ledger epoch set"
    );
    Json(EpochResponse {
        attempt_id,
        epoch_monotonic_ns: header.epoch_monotonic_ns,
        epoch_realtime_ns: header.epoch_realtime_ns,
    })
    .into_response()
}

/// Header, then the records that existed when the header was read, copied
/// out chunk by chunk so the ledger lock is never held for long and the file
/// is never built whole in memory. Records pushed during the download are
/// not included; an epoch reset during it aborts the response.
async fn ledger(State(state): State<AppState>) -> Response {
    let ledger_header = state.ledger().header();
    let total = usize::try_from(ledger_header.record_count).unwrap_or(usize::MAX);
    let epoch = ledger_header.epoch_monotonic_ns;
    let encoded = ledger_header.encode();
    let content_length =
        encoded.len() as u64 + ledger_header.record_count * stt_stub::ledger::RECORD_BYTES as u64;

    let head = std::iter::once(Ok(Bytes::copy_from_slice(&encoded)));
    let chunks = (0..total).step_by(CHUNK_RECORDS).map(move |start| {
        let end = (start + CHUNK_RECORDS).min(total);
        state
            .ledger()
            .chunk(epoch, start, end)
            .ok_or_else(|| io::Error::other("ledger epoch was reset during the download"))
    });

    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_LENGTH, content_length.to_string()),
        ],
        Body::from_stream(stream::iter(head.chain(chunks))),
    )
        .into_response()
}

#[derive(Serialize)]
struct StatusResponse {
    attempt_id: String,
    records: u64,
    overflow: u64,
    capacity: u64,
    inflight: u64,
    max_concurrent: u64,
}

async fn status(State(state): State<AppState>) -> Json<StatusResponse> {
    let counters = state.ledger().counters();
    Json(StatusResponse {
        attempt_id: counters.attempt_id,
        records: counters.records,
        overflow: counters.overflow,
        capacity: counters.capacity,
        inflight: state.inflight() as u64,
        max_concurrent: state.config.max_concurrent as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn u64_accepts_hex_and_decimal_only() {
        assert_eq!(parse_u64("0x10"), Some(16));
        assert_eq!(parse_u64("0XfFfFfFfFfFfFfFfF"), Some(u64::MAX));
        assert_eq!(parse_u64("18446744073709551615"), Some(u64::MAX));
        assert_eq!(parse_u64("0"), Some(0));
        for bad in [
            "",
            "0x",
            "0x1g",
            "-1",
            "+1",
            "0x+1",
            "1e3",
            "0x10000000000000000",
        ] {
            assert_eq!(parse_u64(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn epoch_body_is_strict() {
        let ok = br#"{"attempt_id":"a-1","run_secret":"0xFF","delay_seed":"7"}"#;
        assert_eq!(parse_epoch(ok), Some(("a-1".to_owned(), 255, 7)));
        let numbers = br#"{"attempt_id":"a-1","run_secret":3,"delay_seed":4}"#;
        assert_eq!(parse_epoch(numbers), Some(("a-1".to_owned(), 3, 4)));
        for bad in [
            &br#"{"attempt_id":"a","run_secret":"0x1"}"#[..],
            br#"{"attempt_id":"a","secret":"0x1","delay_seed":"1"}"#,
            br#"{"attempt_id":"a","run_secret":"0x1","delay_seed":"1","extra":1}"#,
            br#"{"attempt_id":"","run_secret":"0x1","delay_seed":"1"}"#,
            br#"{"attempt_id":"a","run_secret":-1,"delay_seed":"1"}"#,
            b"not json",
        ] {
            assert_eq!(parse_epoch(bad), None);
        }
    }
}

use std::time::Instant;

use bytes::Bytes;

use crate::protocol::{
    CPU_PASSES_HEADER, ERROR_TYPE, ErrorKind, ErrorMessage, ErrorStage, InferResponse,
    PartialContext, PartialMessage,
};
use crate::state::AppContext;

/// One flush worth of audio and what its partial reports about it.
pub(crate) struct Batch {
    pub(crate) body: Bytes,
    pub(crate) oldest_seq: u64,
    pub(crate) newest_seq: u64,
    pub(crate) frames: usize,
    pub(crate) oldest_received_at: Instant,
    pub(crate) newest_received_at: Instant,
}

/// On error, `gateway_buffer_frames` is left at 0 for the session to fill in.
pub(crate) async fn request_partial(
    context: &AppContext,
    batch: Batch,
    flush_lateness_ms: f64,
) -> Result<PartialMessage, ErrorMessage> {
    let Batch {
        body,
        oldest_seq,
        newest_seq,
        frames,
        oldest_received_at,
        newest_received_at,
    } = batch;
    let body_len = body.len() as u64;
    let partial_context = PartialContext {
        oldest_frame_seq: oldest_seq,
        newest_frame_seq: newest_seq,
        frames,
        flush_lateness_ms,
    };

    let started_at = Instant::now();
    let meta = BatchMeta {
        oldest_seq,
        newest_seq,
        frames,
        body_len,
        oldest_received_at,
        newest_received_at,
        started_at,
        flush_lateness_ms,
    };
    let response = match context
        .inference_client()
        .post(context.inference_url.as_ref())
        .header(CPU_PASSES_HEADER, context.cpu_passes_header.clone())
        .body(body)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            let (kind, retryable) = classify_request_error(&error);
            return Err(build_error(
                &meta,
                ErrorStage::InferenceRequest,
                kind,
                error.to_string(),
                None,
                retryable,
            ));
        }
    };

    let status = response.status();
    if !status.is_success() {
        let (kind, retryable) = classify_status(status.as_u16());
        return Err(build_error(
            &meta,
            ErrorStage::InferenceRequest,
            kind,
            format!("inference returned status {status}"),
            Some(status.as_u16()),
            retryable,
        ));
    }

    let infer: InferResponse = match response.json().await {
        Ok(infer) => infer,
        Err(error) => {
            return Err(build_error(
                &meta,
                ErrorStage::InferenceResponseParse,
                ErrorKind::ParseError,
                error.to_string(),
                Some(status.as_u16()),
                false,
            ));
        }
    };

    Ok(PartialMessage::new(
        infer,
        partial_context,
        context.cpu_passes,
        context.model_delay,
    ))
}

struct BatchMeta {
    oldest_seq: u64,
    newest_seq: u64,
    frames: usize,
    body_len: u64,
    oldest_received_at: Instant,
    newest_received_at: Instant,
    started_at: Instant,
    flush_lateness_ms: f64,
}

fn build_error(
    meta: &BatchMeta,
    stage: ErrorStage,
    kind: ErrorKind,
    message: String,
    inference_status: Option<u16>,
    retryable: bool,
) -> ErrorMessage {
    let now = Instant::now();
    ErrorMessage {
        r#type: ERROR_TYPE,
        stage,
        kind,
        message,
        oldest_frame_seq: meta.oldest_seq,
        newest_frame_seq: meta.newest_seq,
        frames: meta.frames,
        audio_bytes: meta.body_len,
        oldest_age_ms: duration_ms(now, meta.oldest_received_at),
        newest_age_ms: duration_ms(now, meta.newest_received_at),
        flush_lateness_ms: meta.flush_lateness_ms,
        inference_elapsed_ms: Some(duration_ms(now, meta.started_at)),
        // One inflight request per connection.
        inflight_gateway_batches: 1,
        gateway_buffer_frames: 0,
        inference_status,
        retryable,
    }
}

fn duration_ms(now: Instant, earlier: Instant) -> f64 {
    now.saturating_duration_since(earlier).as_secs_f64() * 1000.0
}

fn classify_request_error(error: &reqwest::Error) -> (ErrorKind, bool) {
    if error.is_timeout() {
        return (ErrorKind::Timeout, true);
    }
    if error.is_connect() {
        return (ErrorKind::ConnectionReset, true);
    }
    if error.is_decode() {
        return (ErrorKind::ParseError, false);
    }
    (ErrorKind::ConnectionReset, true)
}

fn classify_status(status: u16) -> (ErrorKind, bool) {
    if status == 429 {
        return (ErrorKind::Http429, true);
    }
    if (500..600).contains(&status) {
        return (ErrorKind::Http5xx, true);
    }
    (ErrorKind::Http5xx, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_status_maps_codes() {
        assert!(matches!(classify_status(429), (ErrorKind::Http429, true)));
        assert!(matches!(classify_status(500), (ErrorKind::Http5xx, true)));
        assert!(matches!(classify_status(599), (ErrorKind::Http5xx, true)));
        assert!(matches!(classify_status(404), (ErrorKind::Http5xx, false)));
    }

    #[test]
    fn classify_request_error_connect_is_retryable_reset() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let error = runtime
            .block_on(
                reqwest::Client::builder()
                    .no_proxy()
                    .build()
                    .expect("client")
                    .get("http://127.0.0.1:1/")
                    .send(),
            )
            .expect_err("nothing listens on port 1");
        assert!(matches!(
            classify_request_error(&error),
            (ErrorKind::ConnectionReset, true)
        ));
    }

    #[test]
    fn error_message_json_shape() {
        let now = Instant::now();
        let meta = BatchMeta {
            oldest_seq: 1,
            newest_seq: 50,
            frames: 50,
            body_len: 32_000,
            oldest_received_at: now,
            newest_received_at: now,
            started_at: now,
            flush_lateness_ms: 2.5,
        };
        let error = build_error(
            &meta,
            ErrorStage::InferenceRequest,
            ErrorKind::Http429,
            "busy".to_owned(),
            Some(429),
            true,
        );
        let value = serde_json::to_value(&error).expect("serialize");
        assert_eq!(value["type"], "error");
        assert_eq!(value["stage"], "inference_request");
        assert_eq!(value["kind"], "http_429");
        assert_eq!(value["oldest_frame_seq"], 1);
        assert_eq!(value["newest_frame_seq"], 50);
        assert_eq!(value["audio_bytes"], 32_000);
        assert_eq!(value["inflight_gateway_batches"], 1);
        assert_eq!(value["gateway_buffer_frames"], 0);
        assert_eq!(value["inference_status"], 429);
        assert_eq!(value["retryable"], true);
    }
}

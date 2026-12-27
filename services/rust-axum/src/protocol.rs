use std::time::Duration;

use serde::{Deserialize, Serialize};

pub(crate) const PARTIAL_TYPE: &str = "partial";
pub(crate) const ERROR_TYPE: &str = "error";

pub(crate) const FRAME_BYTES: usize = 640;
pub(crate) const CPU_PASSES_HEADER: &str = "x-cpu-passes";
pub(crate) const CLOSE_PROTOCOL_ERROR: u16 = 1002;
pub(crate) const CLOSE_UNSUPPORTED_DATA: u16 = 1003;
pub(crate) const REASON_NEED_START: &str = "first message must be start";
pub(crate) const REASON_TEXT_AFTER_START: &str = "expected binary PCM frames after start";
pub(crate) const REASON_BAD_FRAME_SIZE: &str = "expected 640 byte PCM frame";

#[derive(Debug, Clone, Copy)]
pub(crate) struct PartialContext {
    pub(crate) oldest_frame_seq: u64,
    pub(crate) newest_frame_seq: u64,
    pub(crate) frames: usize,
    pub(crate) flush_lateness_ms: f64,
}

#[derive(Deserialize)]
pub(crate) struct InferResponse {
    pub(crate) rms: f64,
    pub(crate) zero_crossings: u64,
    pub(crate) checksum: u32,
    pub(crate) samples: u64,
    pub(crate) transcript: String,
    pub(crate) audio_bytes: u64,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ClientMessage {
    Start,
}

#[derive(Debug, Serialize)]
pub(crate) struct PartialMessage {
    pub(crate) r#type: &'static str,
    pub(crate) oldest_frame_seq: u64,
    pub(crate) newest_frame_seq: u64,
    pub(crate) frames: usize,
    pub(crate) rms: f64,
    pub(crate) zero_crossings: u64,
    pub(crate) checksum: u32,
    pub(crate) samples: u64,
    pub(crate) transcript: String,
    pub(crate) audio_bytes: u64,
    pub(crate) cpu_passes: u32,
    pub(crate) model_delay_ms: u64,
    pub(crate) flush_lateness_ms: f64,
    pub(crate) inflight_model_jobs: usize,
}

impl PartialMessage {
    pub(crate) fn new(
        infer: InferResponse,
        context: PartialContext,
        cpu_passes: u32,
        model_delay: Duration,
    ) -> Self {
        Self {
            r#type: PARTIAL_TYPE,
            oldest_frame_seq: context.oldest_frame_seq,
            newest_frame_seq: context.newest_frame_seq,
            frames: context.frames,
            rms: infer.rms,
            zero_crossings: infer.zero_crossings,
            checksum: infer.checksum,
            samples: infer.samples,
            transcript: infer.transcript,
            audio_bytes: infer.audio_bytes,
            cpu_passes,
            model_delay_ms: model_delay.as_millis() as u64,
            flush_lateness_ms: context.flush_lateness_ms,
            inflight_model_jobs: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ErrorStage {
    InferenceRequest,
    InferenceResponseParse,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ErrorKind {
    Timeout,
    #[serde(rename = "http_5xx")]
    Http5xx,
    #[serde(rename = "http_429")]
    Http429,
    ConnectionReset,
    ParseError,
}

#[derive(Debug, Serialize)]
pub(crate) struct ErrorMessage {
    pub(crate) r#type: &'static str,
    pub(crate) stage: ErrorStage,
    pub(crate) kind: ErrorKind,
    pub(crate) message: String,
    pub(crate) oldest_frame_seq: u64,
    pub(crate) newest_frame_seq: u64,
    pub(crate) frames: usize,
    pub(crate) audio_bytes: u64,
    pub(crate) oldest_age_ms: f64,
    pub(crate) newest_age_ms: f64,
    pub(crate) flush_lateness_ms: f64,
    pub(crate) inference_elapsed_ms: Option<f64>,
    pub(crate) inflight_gateway_batches: usize,
    pub(crate) gateway_buffer_frames: usize,
    pub(crate) inference_status: Option<u16>,
    pub(crate) retryable: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_message_json_shape() {
        let infer = InferResponse {
            rms: 0.5,
            zero_crossings: 3,
            checksum: 9,
            samples: 320,
            transcript: "word".to_owned(),
            audio_bytes: 640,
        };
        let context = PartialContext {
            oldest_frame_seq: 1,
            newest_frame_seq: 50,
            frames: 50,
            flush_lateness_ms: 1.5,
        };
        let message = PartialMessage::new(infer, context, 4, Duration::from_millis(75));
        let value = serde_json::to_value(&message).expect("serialize");
        assert_eq!(value["type"], "partial");
        assert_eq!(value["oldest_frame_seq"], 1);
        assert_eq!(value["newest_frame_seq"], 50);
        assert_eq!(value["frames"], 50);
        assert_eq!(value["transcript"], "word");
        assert_eq!(value["cpu_passes"], 4);
        assert_eq!(value["model_delay_ms"], 75);
        assert_eq!(value["flush_lateness_ms"], 1.5);
        assert_eq!(value["inflight_model_jobs"], 0);
    }
}

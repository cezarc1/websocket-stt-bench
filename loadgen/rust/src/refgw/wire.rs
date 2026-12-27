//! Wire shapes the reference gateway emits and the inference response it
//! consumes. Field sets match `crate::protocol::{PartialMessage,
//! ErrorMessage}` exactly (both are `deny_unknown_fields` on the client).

use serde::{Deserialize, Serialize};
use stt_stub::StubResult;

use crate::protocol::{FRAME_BYTES, SAMPLES_PER_FRAME};

/// The six fields `/infer` returns and a partial forwards verbatim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InferFields {
    pub rms: f64,
    pub zero_crossings: u64,
    pub checksum: u32,
    pub samples: u64,
    pub transcript: String,
    pub audio_bytes: u64,
}

impl InferFields {
    /// Rewrite the two size fields to what an honest call over `frames`
    /// frames would have returned. Mutants that reply with values computed
    /// over different audio use this so `frames`, `audio_bytes` and
    /// `samples` stay mutually consistent and only the content-derived
    /// values (`checksum`, `rms`, `zero_crossings`, `transcript`) are wrong.
    pub fn disguise_sizes(&mut self, frames: u64, cpu_passes: u32) {
        self.audio_bytes = frames * FRAME_BYTES as u64;
        self.samples = frames * SAMPLES_PER_FRAME as u64 * u64::from(cpu_passes);
    }
}

impl From<StubResult> for InferFields {
    fn from(stub: StubResult) -> Self {
        Self {
            rms: stub.rms,
            zero_crossings: stub.zero_crossings,
            checksum: stub.checksum,
            samples: stub.samples,
            transcript: stub.transcript.to_owned(),
            audio_bytes: stub.audio_bytes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PartialOut<'a> {
    pub r#type: &'static str,
    pub oldest_frame_seq: u64,
    pub newest_frame_seq: u64,
    pub frames: u64,
    pub rms: f64,
    pub zero_crossings: u64,
    pub checksum: u32,
    pub samples: u64,
    pub transcript: &'a str,
    pub audio_bytes: u64,
    pub cpu_passes: u32,
    pub model_delay_ms: u64,
    pub flush_lateness_ms: f64,
    pub inflight_model_jobs: u64,
}

#[derive(Debug, Serialize)]
pub struct ErrorOut<'a> {
    pub r#type: &'static str,
    pub stage: &'static str,
    pub kind: &'static str,
    pub message: &'a str,
    pub oldest_frame_seq: u64,
    pub newest_frame_seq: u64,
    pub frames: u64,
    pub audio_bytes: u64,
    pub oldest_age_ms: f64,
    pub newest_age_ms: f64,
    pub flush_lateness_ms: f64,
    pub inference_elapsed_ms: Option<f64>,
    pub inflight_gateway_batches: u64,
    pub gateway_buffer_frames: u64,
    pub inference_status: Option<u16>,
    pub retryable: bool,
}

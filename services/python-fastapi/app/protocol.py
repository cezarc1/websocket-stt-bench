from dataclasses import dataclass
from enum import StrEnum
from typing import Literal

from pydantic import BaseModel, ConfigDict

FRAME_BYTES = 640


class ErrorStage(StrEnum):
    INFERENCE_REQUEST = "inference_request"
    INFERENCE_RESPONSE_PARSE = "inference_response_parse"


class ErrorKind(StrEnum):
    TIMEOUT = "timeout"
    HTTP_5XX = "http_5xx"
    HTTP_429 = "http_429"
    CONNECTION_RESET = "connection_reset"
    PARSE_ERROR = "parse_error"


@dataclass(slots=True, frozen=True)
class Frame:
    seq: int
    payload: bytes
    received_at: float = 0.0


class MessageType(StrEnum):
    START = "start"
    PARTIAL = "partial"
    ERROR = "error"


class StartMessage(BaseModel):
    model_config = ConfigDict(extra="forbid")

    type: Literal[MessageType.START]


class Prediction(BaseModel):
    model_config = ConfigDict(extra="forbid")

    rms: float
    zero_crossings: int
    checksum: int
    samples: int
    transcript: str
    audio_bytes: int


class PartialMessage(BaseModel):
    model_config = ConfigDict(extra="forbid")

    type: MessageType = MessageType.PARTIAL
    oldest_frame_seq: int
    newest_frame_seq: int
    frames: int
    rms: float
    zero_crossings: int
    checksum: int
    samples: int
    transcript: str
    audio_bytes: int
    cpu_passes: int
    model_delay_ms: int
    flush_lateness_ms: float
    inflight_model_jobs: int


class ErrorMessage(BaseModel):
    model_config = ConfigDict(extra="forbid")

    type: MessageType = MessageType.ERROR
    stage: ErrorStage
    kind: ErrorKind
    message: str
    oldest_frame_seq: int
    newest_frame_seq: int
    frames: int
    audio_bytes: int
    oldest_age_ms: float
    newest_age_ms: float
    flush_lateness_ms: float
    inference_elapsed_ms: float
    inflight_gateway_batches: int
    gateway_buffer_frames: int
    inference_status: int | None
    retryable: bool

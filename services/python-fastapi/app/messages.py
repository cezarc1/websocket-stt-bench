from pydantic_core import to_json

from app.batcher import BatchContext
from app.inference import InferenceError
from app.protocol import ErrorMessage, Prediction


def build_partial(ctx: BatchContext, pred: Prediction, cpu_passes: int, model_delay_ms: int) -> str:
    # Same keys, order and types as PartialMessage; `pred` is already validated.
    return to_json(
        {
            "type": "partial",
            "oldest_frame_seq": ctx.oldest_seq,
            "newest_frame_seq": ctx.newest_seq,
            "frames": ctx.frames,
            "rms": pred.rms,
            "zero_crossings": pred.zero_crossings,
            "checksum": pred.checksum,
            "samples": pred.samples,
            "transcript": pred.transcript,
            "audio_bytes": pred.audio_bytes,
            "cpu_passes": cpu_passes,
            "model_delay_ms": model_delay_ms,
            "flush_lateness_ms": round(ctx.flush_lateness_ms, 3),
            "inflight_model_jobs": 0,
        },
        inf_nan_mode="null",
    ).decode()


def build_error(ctx: BatchContext, err: InferenceError, buffered_frames: int, now: float) -> str:
    return ErrorMessage(
        stage=err.stage,
        kind=err.kind,
        message=err.message,
        oldest_frame_seq=ctx.oldest_seq,
        newest_frame_seq=ctx.newest_seq,
        frames=ctx.frames,
        audio_bytes=len(ctx.body),
        oldest_age_ms=round((now - ctx.oldest_at) * 1000, 3),
        newest_age_ms=round((now - ctx.newest_at) * 1000, 3),
        flush_lateness_ms=round(ctx.flush_lateness_ms, 3),
        inference_elapsed_ms=round((now - ctx.started_at) * 1000, 3),
        # One inflight request per connection.
        inflight_gateway_batches=1,
        gateway_buffer_frames=buffered_frames,
        inference_status=err.inference_status,
        retryable=err.retryable,
    ).model_dump_json()

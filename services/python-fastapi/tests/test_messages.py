import pytest

from app.batcher import BatchContext
from app.messages import build_partial
from app.protocol import PartialMessage, Prediction

PREDICTIONS = [
    Prediction(rms=0, zero_crossings=0, checksum=0, samples=0, transcript="", audio_bytes=0),
    Prediction(
        rms=8_412.123456789,
        zero_crossings=7_321,
        checksum=0xFFFF_FFFF,
        samples=16_000,
        transcript="hello",
        audio_bytes=32_000,
    ),
    Prediction(
        rms=1e-7, zero_crossings=1, checksum=1, samples=1, transcript='é "q"\n', audio_bytes=2
    ),
    Prediction(rms=1e20, zero_crossings=2, checksum=3, samples=4, transcript="x", audio_bytes=640),
]


@pytest.mark.parametrize("pred", PREDICTIONS)
@pytest.mark.parametrize("lateness", [0.0, 1.23456, 987.0004999])
def test_partial_json_matches_validated_model(pred: Prediction, lateness: float) -> None:
    ctx = BatchContext(
        body=b"\0" * 640 * 3,
        frames=3,
        oldest_seq=48,
        newest_seq=50,
        oldest_at=1.0,
        newest_at=1.04,
        flush_lateness_ms=lateness,
        started_at=1.1,
    )
    old = PartialMessage(
        oldest_frame_seq=48,
        newest_frame_seq=50,
        frames=3,
        cpu_passes=4,
        model_delay_ms=75,
        flush_lateness_ms=round(lateness, 3),
        inflight_model_jobs=0,
        **pred.model_dump(),
    ).model_dump_json()
    assert build_partial(ctx, pred, 4, 75) == old

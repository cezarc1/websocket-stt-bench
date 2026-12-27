import array
import math
import struct
from collections.abc import Iterable

import numpy as np

from app.protocol import Frame
from app.stub import StubResult

_FNV_OFFSET = 2_166_136_261
_FNV_PRIME = 16_777_619
_U32_MASK = 0xFFFF_FFFF
_U16_MASK = 0xFFFF


def compute_stub_memoryview(frames: Iterable[Frame], passes: int) -> StubResult:
    payload = b"".join(frame.payload for frame in frames)
    view = memoryview(payload)
    n_samples = len(view) // 2

    checksum = _FNV_OFFSET
    zero_crossings = 0
    sum_squares = 0
    sample_count = 0
    previous = 0

    for pass_index in range(passes):
        for i in range(n_samples):
            (sample,) = struct.unpack_from("<h", view, i * 2)
            if sample_count > 0 and (sample < 0 <= previous or previous < 0 <= sample):
                zero_crossings += 1
            adjusted = sample + 32_768 + pass_index
            checksum ^= adjusted & _U16_MASK
            checksum = (checksum * _FNV_PRIME) & _U32_MASK
            sum_squares += sample * sample
            sample_count += 1
            previous = sample

    if sample_count == 0:
        return StubResult(rms=0.0, zero_crossings=0, checksum=checksum, samples=0)
    return StubResult(
        rms=math.sqrt(sum_squares / sample_count),
        zero_crossings=zero_crossings,
        checksum=checksum,
        samples=sample_count,
    )


def compute_stub_array(frames: Iterable[Frame], passes: int) -> StubResult:
    payload = b"".join(frame.payload for frame in frames)
    samples = array.array("h")
    samples.frombytes(payload)

    checksum = _FNV_OFFSET
    zero_crossings = 0
    sum_squares = 0
    sample_count = 0
    previous = 0

    for pass_index in range(passes):
        for sample in samples:
            if sample_count > 0 and (sample < 0 <= previous or previous < 0 <= sample):
                zero_crossings += 1
            adjusted = sample + 32_768 + pass_index
            checksum ^= adjusted & _U16_MASK
            checksum = (checksum * _FNV_PRIME) & _U32_MASK
            sum_squares += sample * sample
            sample_count += 1
            previous = sample

    if sample_count == 0:
        return StubResult(rms=0.0, zero_crossings=0, checksum=checksum, samples=0)
    return StubResult(
        rms=math.sqrt(sum_squares / sample_count),
        zero_crossings=zero_crossings,
        checksum=checksum,
        samples=sample_count,
    )


def compute_stub_split(frames: Iterable[Frame], passes: int) -> StubResult:
    payload = b"".join(frame.payload for frame in frames)
    if not payload:
        return StubResult(rms=0.0, zero_crossings=0, checksum=_FNV_OFFSET, samples=0)

    arr = np.frombuffer(payload, dtype=np.int16)
    n = arr.size

    sum_squares_per_pass = int(np.sum(arr.astype(np.int64) ** 2))

    if n >= 2:
        prev = arr[:-1]
        cur = arr[1:]
        crossings_intra = int(np.sum(((cur < 0) & (prev >= 0)) | ((prev < 0) & (cur >= 0))))
    else:
        crossings_intra = 0
    if n >= 1:
        last, first = int(arr[-1]), int(arr[0])
        boundary = int((first < 0 and last >= 0) or (last < 0 and first >= 0))
    else:
        boundary = 0
    zero_crossings = passes * crossings_intra + (passes - 1) * boundary

    sum_squares = passes * sum_squares_per_pass
    sample_count = passes * n

    checksum = _FNV_OFFSET
    samples_list = arr.tolist()
    for pass_index in range(passes):
        for sample in samples_list:
            adjusted = sample + 32_768 + pass_index
            checksum ^= adjusted & _U16_MASK
            checksum = (checksum * _FNV_PRIME) & _U32_MASK

    if sample_count == 0:
        return StubResult(rms=0.0, zero_crossings=0, checksum=checksum, samples=0)
    return StubResult(
        rms=math.sqrt(sum_squares / sample_count),
        zero_crossings=zero_crossings,
        checksum=checksum,
        samples=sample_count,
    )


ALT_IMPLS = (
    ("memoryview", compute_stub_memoryview),
    ("array", compute_stub_array),
    ("split", compute_stub_split),
)

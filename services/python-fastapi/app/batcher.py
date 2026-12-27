import random
import time
from dataclasses import dataclass


@dataclass(slots=True, frozen=True)
class BatchContext:
    body: bytes
    frames: int
    oldest_seq: int
    newest_seq: int
    oldest_at: float
    newest_at: float
    flush_lateness_ms: float
    started_at: float


class FlushBatcher:
    __slots__ = ("_interval_s", "_jitter_s", "_next_due", "buffer", "newest_at", "oldest_at", "seq")

    def __init__(self, flush_interval_ms: int, flush_phase_jitter_ms: int) -> None:
        self._interval_s = flush_interval_ms / 1000.0
        self._jitter_s = flush_phase_jitter_ms / 1000.0
        self._next_due = 0.0
        self.buffer: list[bytes] = []
        self.seq = 0
        self.oldest_at = 0.0
        self.newest_at = 0.0

    def start(self) -> None:
        initial_jitter_s = random.uniform(0, self._jitter_s)
        self._next_due = time.perf_counter() + self._interval_s + initial_jitter_s

    def push(self, payload: bytes) -> None:
        self.newest_at = time.perf_counter()
        if not self.buffer:
            self.oldest_at = self.newest_at
        self.buffer.append(payload)
        self.seq += 1

    def sleep_s(self) -> float:
        return max(0.0, self._next_due - time.perf_counter())

    def tick(self) -> float:
        flush_lateness_ms = max(0.0, (time.perf_counter() - self._next_due) * 1000)
        self._next_due += self._interval_s
        return flush_lateness_ms

    def drain(self, flush_lateness_ms: float) -> BatchContext | None:
        frames = len(self.buffer)
        if not frames:
            return None
        ctx = BatchContext(
            body=b"".join(self.buffer),
            frames=frames,
            oldest_seq=self.seq - frames + 1,
            newest_seq=self.seq,
            oldest_at=self.oldest_at,
            newest_at=self.newest_at,
            flush_lateness_ms=flush_lateness_ms,
            started_at=time.perf_counter(),
        )
        self.buffer = []
        return ctx

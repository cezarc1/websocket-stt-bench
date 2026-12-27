import os
from dataclasses import dataclass
from functools import cache

DEFAULT_FLUSH_INTERVAL_MS = 1000
DEFAULT_CPU_PASSES = 4
DEFAULT_MODEL_DELAY_MS = 75
DEFAULT_FLUSH_PHASE_JITTER_MS = 0
DEFAULT_INFERENCE_URL = "http://inference-server:9000"
PARTIAL_CHANNEL_DEPTH = 4


def settings_int(name: str, default: int) -> int:
    raw = os.getenv(name)
    if raw is None:
        return default
    value = int(raw)
    if value < 0:
        raise ValueError(f"{name} must be non-negative")
    return value


@dataclass(slots=True, frozen=True)
class Settings:
    cpu_passes: int
    model_delay_ms: int
    flush_interval_ms: int
    flush_phase_jitter_ms: int
    worker_threads: int
    inference_url: str

    @classmethod
    def from_env(cls) -> Settings:
        return cls(
            cpu_passes=settings_int("CPU_PASSES", DEFAULT_CPU_PASSES),
            model_delay_ms=settings_int("MODEL_DELAY_MS", DEFAULT_MODEL_DELAY_MS),
            flush_interval_ms=max(1, settings_int("FLUSH_INTERVAL_MS", DEFAULT_FLUSH_INTERVAL_MS)),
            flush_phase_jitter_ms=settings_int(
                "FLUSH_PHASE_JITTER_MS", DEFAULT_FLUSH_PHASE_JITTER_MS
            ),
            worker_threads=settings_int("WORKER_THREADS", 1),
            inference_url=os.getenv("INFERENCE_URL", DEFAULT_INFERENCE_URL).rstrip("/"),
        )


@cache
def get_settings() -> Settings:
    return Settings.from_env()

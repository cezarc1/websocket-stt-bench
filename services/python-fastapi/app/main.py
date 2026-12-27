import asyncio
import logging
import sys
from collections.abc import AsyncGenerator
from concurrent.futures import ThreadPoolExecutor
from contextlib import asynccontextmanager
from typing import Any

from fastapi import FastAPI, WebSocket
from pydantic import ValidationError
from starlette.types import Message

from app.config import get_settings
from app.dependencies import InferenceClientDep, close_inference_client
from app.protocol import StartMessage
from app.runtime import assert_runtime, log_runtime_versions
from app.session import SttSession


def configure_logging() -> None:
    package_logger = logging.getLogger("app")
    package_logger.setLevel(logging.INFO)
    package_logger.propagate = False
    if not package_logger.handlers:
        _handler = logging.StreamHandler(sys.stderr)
        _handler.setFormatter(logging.Formatter("%(asctime)s %(levelname)s %(name)s: %(message)s"))
        package_logger.addHandler(_handler)


logger = logging.getLogger(__name__)


@asynccontextmanager
async def lifespan(app_: FastAPI) -> AsyncGenerator[None]:
    configure_logging()
    logger.info("Server starting...")
    assert_runtime()
    log_runtime_versions(logger)

    # Caps the per-loop default executor (min(32, cpu+4) threads per Granian loop).
    workers = get_settings().worker_threads
    executor = ThreadPoolExecutor(max_workers=workers, thread_name_prefix="app-worker-")
    asyncio.get_running_loop().set_default_executor(executor)
    logger.info("Server started w/ %d workers", workers)

    yield

    logger.warning("Server stopping...")
    await close_inference_client()
    executor.shutdown(wait=False, cancel_futures=True)


app = FastAPI(title="websocket-stt-bench FastAPI", lifespan=lifespan)


def is_start_message(message: Message) -> bool:
    # A binary first frame has no "text" key.
    text = message.get("text")
    if text is None:
        return False
    try:
        StartMessage.model_validate_json(text)
    except ValidationError:
        return False
    return True


@app.get("/health")
async def health() -> dict[str, Any]:
    return {"ok": True, "runtime": "python-fastapi"}


@app.websocket("/ws/stt")
async def stt_socket(websocket: WebSocket, inference_client: InferenceClientDep) -> None:
    await websocket.accept()
    message = await websocket.receive()
    if message["type"] == "websocket.disconnect":
        return
    if not is_start_message(message):
        logger.warning("invalid start message")
        await websocket.close(code=1002, reason="first message must be start")
        return
    settings = get_settings()
    await SttSession(
        websocket,
        inference_client,
        cpu_passes=settings.cpu_passes,
        model_delay_ms=settings.model_delay_ms,
        flush_interval_ms=settings.flush_interval_ms,
        flush_phase_jitter_ms=settings.flush_phase_jitter_ms,
    ).run()

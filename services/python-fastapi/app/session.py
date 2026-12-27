import asyncio
import logging
import time
from dataclasses import InitVar, dataclass, field

import aiohttp
from fastapi import WebSocket

from app.batcher import BatchContext, FlushBatcher
from app.config import PARTIAL_CHANNEL_DEPTH
from app.inference import InferenceError, run_inference
from app.messages import build_error, build_partial
from app.protocol import FRAME_BYTES

logger = logging.getLogger(__name__)


@dataclass(slots=True)
class SttSession:
    websocket: WebSocket
    inference_client: aiohttp.ClientSession
    cpu_passes: int
    model_delay_ms: int
    flush_interval_ms: InitVar[int]
    flush_phase_jitter_ms: InitVar[int]
    batcher: FlushBatcher = field(init=False)
    outbox: asyncio.Queue[str] = field(
        default_factory=lambda: asyncio.Queue(maxsize=PARTIAL_CHANNEL_DEPTH), init=False
    )
    inflight: asyncio.Task[None] | None = field(default=None, init=False)
    sending: bool = field(default=False, init=False)
    closing: bool = field(default=False, init=False)

    def __post_init__(self, flush_interval_ms: int, flush_phase_jitter_ms: int) -> None:
        self.batcher = FlushBatcher(flush_interval_ms, flush_phase_jitter_ms)

    async def run(self) -> None:
        async with asyncio.TaskGroup() as tg:
            flusher = tg.create_task(self._flush_loop())
            writer = tg.create_task(self._writer_loop())
            # Starlette's receive() only re-checks message types and client_state after
            # start; nothing else reads client_state, so await the ASGI callable directly.
            receive = self.websocket._receive
            try:
                while not self.closing:
                    message = await receive()
                    # Granian omits "bytes" on text frames.
                    payload = message.get("bytes")
                    if payload is None:
                        if message["type"] != "websocket.disconnect":
                            await self.websocket.close(code=1002, reason="text after start")
                        return
                    if len(payload) != FRAME_BYTES:
                        await self.websocket.close(code=1003, reason="expected 640 byte PCM frame")
                        return
                    self.batcher.push(payload)
            finally:
                self.closing = True
                flusher.cancel()
                # Don't return while Granian still runs a send for this socket: a
                # cancelled send can detach the transport and skip the close frame. Let
                # the current send finish, then cancel the writer parked on the outbox.
                if self.sending:
                    await asyncio.wait((writer,))
                writer.cancel()
                if self.inflight is not None and self.inflight.cancel():
                    try:
                        async with asyncio.timeout(5.0):
                            await self.inflight
                    except TimeoutError:
                        logger.warning("inflight inference did not cancel within 5s; abandoning")
                    except asyncio.CancelledError:
                        pass
                self.inflight = None

    async def _flush_loop(self) -> None:
        self.batcher.start()
        while True:
            await asyncio.sleep(self.batcher.sleep_s())
            flush_lateness_ms = self.batcher.tick()
            if self.inflight is not None and not self.inflight.done():
                continue

            ctx = self.batcher.drain(flush_lateness_ms)
            if ctx is None:
                continue
            self.inflight = asyncio.create_task(self._process_batch(ctx))

    async def _writer_loop(self) -> None:
        while not self.closing:
            text = await self.outbox.get()
            self.sending = True
            try:
                await self.websocket.send_text(text)
            except Exception:
                # Don't fail the TaskGroup: that would cancel a pending receive()
                # mid-flight. The receive loop sees `closing` and returns.
                self.closing = True
                return
            finally:
                self.sending = False

    async def _process_batch(self, ctx: BatchContext) -> None:
        try:
            pred = await run_inference(self.inference_client, ctx.body)
        except InferenceError as err:
            logger.exception(
                "inference request failed stage=%s kind=%s: %s", err.stage, err.kind, err.message
            )
            await self.outbox.put(
                build_error(ctx, err, len(self.batcher.buffer), time.perf_counter())
            )
            return
        await self.outbox.put(build_partial(ctx, pred, self.cpu_passes, self.model_delay_ms))

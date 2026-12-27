import asyncio
import threading
import weakref
from typing import Annotated

import aiohttp
from fastapi import Depends

from app.config import get_settings

_clients: weakref.WeakKeyDictionary[asyncio.AbstractEventLoop, aiohttp.ClientSession] = (
    weakref.WeakKeyDictionary()
)
_clients_lock = threading.Lock()


def _new_inference_client() -> aiohttp.ClientSession:
    # Absolute URL per request (no base_url join); headers fixed per process; one 2 s
    # total deadline instead of a sock_read timer re-armed on every chunk.
    return aiohttp.ClientSession(
        connector=aiohttp.TCPConnector(limit=1024, limit_per_host=1024, keepalive_timeout=60.0),
        timeout=aiohttp.ClientTimeout(total=2.0, connect=1.0, sock_connect=1.0),
        headers={
            "x-cpu-passes": str(get_settings().cpu_passes),
            "Accept-Encoding": "identity",
        },
        cookie_jar=aiohttp.DummyCookieJar(),
        auto_decompress=False,
    )


async def get_inference_client() -> aiohttp.ClientSession:
    loop = asyncio.get_running_loop()
    with _clients_lock:
        client = _clients.get(loop)
        if client is None or client.closed:
            client = _new_inference_client()
            _clients[loop] = client
        return client


async def close_inference_client() -> None:
    loop = asyncio.get_running_loop()
    with _clients_lock:
        client = _clients.pop(loop, None)
    if client is not None:
        await client.close()


type InferenceClientDep = Annotated[aiohttp.ClientSession, Depends(get_inference_client)]

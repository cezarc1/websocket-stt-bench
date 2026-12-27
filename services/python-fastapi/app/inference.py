from dataclasses import dataclass
from functools import cache

import aiohttp
from pydantic import ValidationError
from yarl import URL

from app.config import get_settings
from app.protocol import ErrorKind, ErrorStage, Prediction


@cache
def infer_url() -> URL:
    return URL(get_settings().inference_url + "/infer")


def _http_kind(status: int) -> tuple[ErrorKind, bool]:
    if status == 429:
        return ErrorKind.HTTP_429, True
    if 500 <= status < 600:
        return ErrorKind.HTTP_5XX, True
    return ErrorKind.HTTP_5XX, False


@dataclass(slots=True, frozen=True)
class InferenceError(Exception):
    stage: ErrorStage
    kind: ErrorKind
    message: str
    inference_status: int | None
    retryable: bool

    def __post_init__(self) -> None:
        super().__init__(self.message)

    @classmethod
    def from_status(cls, status: int, message: str) -> InferenceError:
        kind, retryable = _http_kind(status)
        return cls(
            stage=ErrorStage.INFERENCE_REQUEST,
            kind=kind,
            message=message,
            inference_status=status,
            retryable=retryable,
        )

    @classmethod
    def from_exception(cls, exc: Exception) -> InferenceError:
        message = str(exc) or exc.__class__.__name__
        if isinstance(exc, TimeoutError):
            return cls._without_status(ErrorKind.TIMEOUT, message)
        if isinstance(exc, aiohttp.ClientResponseError):
            return cls.from_status(exc.status, message)
        if isinstance(exc, ValidationError):
            return cls(
                stage=ErrorStage.INFERENCE_RESPONSE_PARSE,
                kind=ErrorKind.PARSE_ERROR,
                message=message,
                inference_status=None,
                retryable=False,
            )
        return cls._without_status(ErrorKind.CONNECTION_RESET, message)

    @classmethod
    def _without_status(cls, kind: ErrorKind, message: str) -> InferenceError:
        return cls(
            stage=ErrorStage.INFERENCE_REQUEST,
            kind=kind,
            message=message,
            inference_status=None,
            retryable=True,
        )


async def run_inference(inference_client: aiohttp.ClientSession, body: bytes) -> Prediction:
    try:
        async with inference_client.post(infer_url(), data=body) as response:
            status = response.status
            payload = await response.read() if 200 <= status < 300 else None
        if payload is not None:
            return Prediction.model_validate_json(payload)
    except Exception as exc:
        raise InferenceError.from_exception(exc) from exc
    raise InferenceError.from_status(status, f"HTTP {status}")

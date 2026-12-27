import aiohttp
import pytest
from multidict import CIMultiDict, CIMultiDictProxy
from pydantic import ValidationError
from yarl import URL

from app.inference import InferenceError
from app.protocol import ErrorKind, ErrorStage, Prediction


def response_error(status: int) -> aiohttp.ClientResponseError:
    url = URL("http://inference/infer")
    info = aiohttp.RequestInfo(url, "POST", CIMultiDictProxy(CIMultiDict()), url)
    return aiohttp.ClientResponseError(info, (), status=status, message="m")


def parse_error() -> ValidationError:
    try:
        Prediction.model_validate_json(b"{")
    except ValidationError as exc:
        return exc
    raise AssertionError("expected ValidationError")


REQUEST = ErrorStage.INFERENCE_REQUEST


@pytest.mark.parametrize(
    ("status", "kind", "retryable"),
    [
        (429, ErrorKind.HTTP_429, True),
        (500, ErrorKind.HTTP_5XX, True),
        (503, ErrorKind.HTTP_5XX, True),
        (599, ErrorKind.HTTP_5XX, True),
        (400, ErrorKind.HTTP_5XX, False),
        (404, ErrorKind.HTTP_5XX, False),
        (302, ErrorKind.HTTP_5XX, False),
        (600, ErrorKind.HTTP_5XX, False),
    ],
)
def test_from_status(status: int, kind: ErrorKind, retryable: bool) -> None:
    err = InferenceError.from_status(status, f"HTTP {status}")
    assert (err.stage, err.kind, err.inference_status, err.retryable) == (
        REQUEST,
        kind,
        status,
        retryable,
    )
    assert err.message == f"HTTP {status}"


@pytest.mark.parametrize(
    ("exc", "stage", "kind", "status", "retryable"),
    [
        (TimeoutError(), REQUEST, ErrorKind.TIMEOUT, None, True),
        (aiohttp.ServerTimeoutError(), REQUEST, ErrorKind.TIMEOUT, None, True),
        (response_error(429), REQUEST, ErrorKind.HTTP_429, 429, True),
        (response_error(502), REQUEST, ErrorKind.HTTP_5XX, 502, True),
        (response_error(400), REQUEST, ErrorKind.HTTP_5XX, 400, False),
        (aiohttp.ClientConnectionError(), REQUEST, ErrorKind.CONNECTION_RESET, None, True),
        (OSError("x"), REQUEST, ErrorKind.CONNECTION_RESET, None, True),
        (
            parse_error(),
            ErrorStage.INFERENCE_RESPONSE_PARSE,
            ErrorKind.PARSE_ERROR,
            None,
            False,
        ),
    ],
)
def test_from_exception(
    exc: Exception, stage: ErrorStage, kind: ErrorKind, status: int | None, retryable: bool
) -> None:
    err = InferenceError.from_exception(exc)
    assert (err.stage, err.kind, err.inference_status, err.retryable) == (
        stage,
        kind,
        status,
        retryable,
    )
    assert err.message == (str(exc) or exc.__class__.__name__)

"""Transport-agnostic synchronous IQL client.

Supply a callable that accepts one newline-terminated request frame and
returns one response frame. Socket/HTTP transports can be added separately.
"""
from __future__ import annotations

from collections.abc import Callable, Mapping
from typing import Any

from .protocol import IQLProtocolError, decode_response, encode_request


class IQLTransportError(RuntimeError):
    """Raised when the supplied transport fails."""


class IQLClient:
    def __init__(self, transport: Callable[[bytes], bytes | str]):
        if not callable(transport):
            raise TypeError("transport must be callable")
        self._transport = transport
        self._counter = 0

    def request(
        self, operation: str, payload: Mapping[str, Any] | None = None
    ) -> Any:
        self._counter += 1
        request_id = f"py-{self._counter}"
        frame = encode_request(operation, payload, request_id=request_id)
        try:
            raw_response = self._transport(frame)
        except Exception as exc:
            raise IQLTransportError(f"IQL transport failed: {exc}") from exc
        response = decode_response(raw_response)
        if response["request_id"] != request_id:
            raise IQLProtocolError("response request_id does not match request")
        if not response["ok"]:
            error = response["error"]
            raise IQLRemoteError(
                str(error.get("code", "remote_error")),
                str(error.get("message", "IQL request failed")),
            )
        return response.get("result")


class IQLRemoteError(RuntimeError):
    def __init__(self, code: str, message: str):
        self.code = code
        self.message = message
        super().__init__(f"{code}: {message}")

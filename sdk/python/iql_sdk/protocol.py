"""IQLP/1 JSON-line framing and envelope validation.

This module intentionally implements framing only. It does not open sockets
or assume a particular server deployment.
"""
from __future__ import annotations

import json
from typing import Any, Mapping

PROTOCOL_VERSION = "IQLP/1"
MAX_FRAME_BYTES = 1024 * 1024
MAX_REQUEST_ID_BYTES = 128
MAX_OPERATION_BYTES = 128


class IQLProtocolError(ValueError):
    """Raised when an IQLP frame or envelope is invalid."""


def _json_bytes(value: Mapping[str, Any]) -> bytes:
    try:
        return json.dumps(
            value, ensure_ascii=False, separators=(",", ":"), allow_nan=False
        ).encode("utf-8")
    except (TypeError, ValueError) as exc:
        raise IQLProtocolError(f"cannot encode JSON envelope: {exc}") from exc


def encode_request(
    operation: str,
    payload: Mapping[str, Any] | None = None,
    *,
    request_id: str,
) -> bytes:
    if not isinstance(request_id, str) or not request_id.strip():
        raise IQLProtocolError("request_id is required")
    if len(request_id.encode("utf-8")) > MAX_REQUEST_ID_BYTES:
        raise IQLProtocolError("request_id exceeds protocol limit")
    if not isinstance(operation, str) or not operation.strip():
        raise IQLProtocolError("operation is required")
    if len(operation.encode("utf-8")) > MAX_OPERATION_BYTES:
        raise IQLProtocolError("operation exceeds protocol limit")
    if payload is not None and not isinstance(payload, Mapping):
        raise IQLProtocolError("payload must be a mapping")
    envelope = {
        "protocol": PROTOCOL_VERSION,
        "type": "request",
        "request_id": request_id,
        "operation": operation,
        "payload": dict(payload or {}),
    }
    frame = _json_bytes(envelope) + b"\n"
    if len(frame) > MAX_FRAME_BYTES:
        raise IQLProtocolError("frame exceeds protocol limit")
    return frame


def decode_response(frame: bytes | bytearray | str) -> dict[str, Any]:
    if isinstance(frame, str):
        raw = frame.encode("utf-8")
    elif isinstance(frame, (bytes, bytearray)):
        raw = bytes(frame)
    else:
        raise IQLProtocolError("frame must be bytes or text")
    if len(raw) > MAX_FRAME_BYTES:
        raise IQLProtocolError("frame exceeds protocol limit")
    raw = raw.rstrip(b"\r\n")
    try:
        value = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise IQLProtocolError(f"invalid response JSON: {exc}") from exc
    if not isinstance(value, dict):
        raise IQLProtocolError("response envelope must be an object")
    if value.get("protocol") != PROTOCOL_VERSION or value.get("type") != "response":
        raise IQLProtocolError("invalid response protocol or type")
    if not isinstance(value.get("request_id"), str) or not value["request_id"].strip():
        raise IQLProtocolError("response request_id is required")
    if not isinstance(value.get("ok"), bool):
        raise IQLProtocolError("response ok must be boolean")
    if value["ok"] and value.get("error") is not None:
        raise IQLProtocolError("successful response cannot contain an error")
    if not value["ok"] and not isinstance(value.get("error"), dict):
        raise IQLProtocolError("failed response must contain an error object")
    return value

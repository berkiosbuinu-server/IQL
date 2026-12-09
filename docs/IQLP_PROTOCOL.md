# IQLP/1 — Protocol Envelope

IQLP/1 currently defines a newline-delimited JSON request/response envelope.
This crate is a protocol codec, not yet a network server.

## Request
Required fields: `protocol`, `type=request`, `request_id`, `operation`.
Optional payload is JSON.

## Limits
- Maximum frame: 1 MiB.
- Request ID: 128 UTF-8 bytes.
- Operation: 128 UTF-8 bytes.

## Response invariants
- `type=response`, matching protocol version and non-empty request ID.
- Successful responses cannot contain an error.
- Failed responses must contain an error.

TLS, authentication, multiplexing, streaming, server implementation and
cross-language conformance remain future milestones.


## Python SDK status (0.6.0)

The first Python SDK wraps the IQLP/1 JSON-line envelope and validates response
correlation. It is transport-agnostic: callers supply an exchange function.
This is not a claim that a TCP/TLS server is already implemented.


## Stream server core (0.7.0)

`iqlp::server::serve_stream` reads bounded newline-delimited frames from a
`BufRead`, validates each request and writes one response per request. The
application implements `RequestHandler` to dispatch operations. The function
is transport-agnostic and can be used with a TCP stream, but this crate does not
provide TLS, authentication, authorization, rate limiting or a production
listener lifecycle. Those must be supplied by the hosting application or a
trusted reverse proxy.

Oversized frames are rejected before unbounded buffering. A malformed envelope
receives an `BAD_REQUEST` response with a neutral request identifier.

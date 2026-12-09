# IQL SDK strategy

All SDKs are thin clients over the stable IQLP protocol. They should not reimplement parsing, semantic inference, authorization policy or autonomous planning.

| Priority | SDK | Target environments | Status in this foundation |
|---|---|---|---|
| 1 | Python | Python 3.10+; AI/data ecosystem | Existing Python SDK is reference; later point it at Rust server |
| 1 | TypeScript | Node.js and browsers where transport permits | Existing TS SDK is reference |
| 1 | JavaScript | Node.js / ESM / CJS | Same package as TypeScript, publish JS artifacts |
| 1 | Dart | Flutter, mobile, desktop, server | Planned new SDK |
| 2 | Rust | Native embedding and server-side integration | Workspace crates are native API |
| 2 | Go | Services and infrastructure | Existing SDK reference |
| 2 | Java | Enterprise applications | Existing SDK reference |
| 3 | C#/.NET, Kotlin, Swift, PHP, Ruby | Ecosystem expansion | Generated from protocol spec and conformance vectors |

Each SDK must implement request/response framing, timeout, max frame size, request ID validation, typed server errors, TLS configuration and shared conformance vectors. For browsers, use a WebSocket or HTTPS transport gateway; raw TCP IQLP is not directly available to browser JavaScript.

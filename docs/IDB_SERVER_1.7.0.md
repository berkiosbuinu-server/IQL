# IDB Server — 1.7.0

## Scope

`idb-server` is a single-process TCP server for IQLP/1. It opens each configured
tenant database once, authenticates each request with a tenant-specific bearer
token carried in the request payload, derives the tenant namespace from that
credential, and exposes a deliberately small document API.

Supported operations:

- `ping`
- `document.put` (`id`, `value`)
- `document.get` (`id`)
- `document.delete` (`id`)
- `database.stats`

All requests must include `token`. A client-supplied tenant ID is not accepted
as an authority. Document IDs are transformed with `TenantScope` before any
IDB operation. JSON values are serialized into opaque IDB document payloads.

## Configuration

Run with `cargo run -p idb-server --bin idb-server -- server.json`.

Example (replace tokens with independently generated random secrets):

```json
{
  "bind": "127.0.0.1:7400",
  "max_connections": 256,
  "max_requests_per_tenant": 32,
  "tenants": [
    {
      "id": "pharmacy_001",
      "token": "replace-with-a-random-secret-at-least-24-chars",
      "database_path": "data/pharmacy_001.idb"
    },
    {
      "id": "school_001",
      "token": "replace-with-another-random-secret-at-least-24-chars",
      "database_path": "data/school_001.idb"
    }
  ]
}
```

The process creates one database per tenant and holds its exclusive writer
lease for its lifetime. Each tenant's database mutex serializes operations for
that tenant. Network sessions run on bounded dedicated threads. Read and write
timeouts are applied to sockets.

## Security deployment requirements

This transport is plain TCP, not TLS. Bind to loopback/private interfaces and
place it behind a TLS-terminating reverse proxy or a trusted private network.
Do not expose it directly to the public internet. Protect `server.json` because
it contains bearer credentials; use filesystem permissions and a secret
manager in production. Rotate tokens by controlled deployment. Do not log
request tokens.

## Current limitations

- One server process owns each tenant database; horizontal multi-process
  sharing of a database file is not supported.
- One mutex serializes all operations for a tenant, including reads. This
  preserves the current `Database` single-writer API but limits per-tenant
  parallelism.
- Tenant configuration is static at startup; no live tenant provisioning or
  token rotation API.
- No TLS implementation, token hashing/expiry, role-based authorization,
  distributed admission control, async runtime, graceful shutdown, streaming
  scans, or query API in this milestone.
- The configured maximum bounds accepted connection threads. Capacity for
  thousands of concurrent users must be established with load/soak tests on
  target hardware; this version does not certify a throughput number.
- Rust compilation and test execution must be performed in a Rust toolchain
  environment before production deployment.

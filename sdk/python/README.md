# IQL Python SDK — 0.6.0

A small, transport-agnostic Python client for IQLP/1.

## Requirements

- Python 3.10+
- No third-party runtime dependencies

## Usage

```python
from iql_sdk import IQLClient

# Your adapter sends the frame to an IQLP/1 server and returns its response.
def transport(frame: bytes) -> bytes:
    return my_connection.exchange(frame)

client = IQLClient(transport)
result = client.request("intent.list", {"domain": "pharmacy"})
```

The SDK provides JSON-line encoding, envelope validation, request/response ID
correlation and remote error mapping. It deliberately does not pretend that a
TCP/TLS server exists yet; the application supplies the transport callable.

# IQL 0.8.0 — Implementation notes

## Parameterized query

```rust
use iql_core::{parse_query, Scalar};
use std::collections::BTreeMap;

let query = parse_query(
    "FIND INTENTS\\nWHERE DOMAIN = $domain AND PRIORITY >= $minimum"
)?;
let parameters = BTreeMap::from([
    ("domain".to_string(), Scalar::Text("pharmacy".to_string())),
    ("minimum".to_string(), Scalar::Number(80.0)),
]);
let bound = query.bind_parameters(&parameters)?;
let native = bound.to_idb_query()?;
# let _ = native;
# Ok::<(), Box<dyn std::error::Error>>(())
```

Bind typed values; do not build IQL source by interpolating untrusted strings.

## JavaScript SDK

The `sdk/javascript` package exports `IQLClient`, `encodeRequest`,
`decodeResponse` and protocol constants. Supply an asynchronous transport
function that exchanges one request frame for one response frame.

## Persistent autonomous rules

Event rules are stored and indexed by domain. An application still owns the
event loop, matching policy, permissions, approval and execution.

# IQL JavaScript / TypeScript SDK — 0.8.0

Node.js 18+ package implementing IQLP/1 JSON-line framing and a
transport-agnostic asynchronous client. No third-party runtime dependency.

```js
import { IQLClient } from "@iql/sdk";

const client = new IQLClient(async (frame) => connection.exchange(frame));
const result = await client.request("intent.list", { domain: "pharmacy" });
```

The supplied transport must exchange one request frame for one response
frame. This SDK does not open a socket or claim a deployed server endpoint.
Type declarations are included. Run `npm test` from this directory.

# IQL SDKs

SDK rollout is staged. The first implementation is the dependency-free Python
IQLP/1 client in `sdk/python`. Other language SDKs must conform to the
contracts in `docs/SDK_CONFORMANCE.md`.

The Python client accepts an application-provided transport callable; no
production network server is included in this release.


The JavaScript/TypeScript SDK is available in `javascript` as `@iql/sdk`
(Node.js 18+). Both language SDKs use the same IQLP/1 envelope contract and
require an application-provided transport adapter.

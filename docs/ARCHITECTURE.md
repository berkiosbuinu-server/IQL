# Architecture — IQL / IDB

## 1. Logical stack

```text
Applications / IDE / agents / admin console
                │
       IQL SDKs (Python, TS/JS, Dart, Go, Java, ...)
                │
          IQLP transport (Rust)
          IDB Server (authenticated TCP adapter)
                │
     IQL Natural ── Semantic model adapters
                │
       IQL Autonomous Runtime
       ├── persistent goal manager
       ├── event and condition router
       ├── planning / dependency graph
       ├── policy / approval gate
       ├── action adapter registry
       └── execution monitor + audit
                │
             IQL Core
       ├── IQL parser / AST / validator
       ├── intent and knowledge APIs
       ├── query / relation / reasoning APIs
       └── compatibility layer
                │
              IDB Core
       ├── transaction manager
       ├── indexes / query planner
       ├── page & record manager
       ├── WAL / recovery / snapshots
       └── file format / concurrency
                │
          Native .idb storage
```

## 2. Three IQL layers

### IQL Core — technical language and intent engine

Strict typed language for manipulating intents, facts, evidence, relations, knowledge, queries, policies and plans. It must remain deterministic and safe to parse. Core operations must not invoke an LLM implicitly.

### IQL Natural — semantic understanding

Transforms real-world observations (text, structured events, documents, sensor observations or application state) into **candidate** typed intents. Pipeline:

1. ingest source and provenance;
2. normalize locale, entities, units and timestamps;
3. extract entities, events, goals, constraints and actors;
4. resolve references against authorized IDB context;
5. detect ambiguity, missing facts and contradictions;
6. attach evidence and confidence with calibration metadata;
7. produce candidate intents and explainable rationale;
8. request clarification/approval when confidence or risk requires it.

Providers are adapters: local model, hosted LLM, domain model or deterministic rules. The adapter must return structured output validated by IQL Core. No model output is trusted as executable code.

### IQL Autonomous — persistent objectives and controlled action

Maintains user-approved objectives over time; subscribes to events; evaluates conditions; creates dependency-aware plans; simulates plans; checks policies and permissions; requests approval; dispatches registered adapters; verifies results; records evidence; retries only according to explicit retry policy; and stops safely on failures or ambiguity.

Autonomy levels should be explicit: `OBSERVE`, `RECOMMEND`, `PREPARE`, `EXECUTE_WITH_APPROVAL`, `EXECUTE_WITHIN_POLICY`. Default is `RECOMMEND`; high-impact actions require approval.

## 3. Rust crate ownership

- `idb-core`: physical persistence and transaction correctness.
- `iql-core`: domain model, language grammar, query validation, stable public API.
- `iql-natural`: provider-neutral semantic contracts and normalization.
- `iql-autonomous`: long-running goal/event/plan orchestration.
- `iqlp`: versioned network envelopes and bounded stream processing.
- `idb-server`: authenticated multi-tenant TCP adapter over IQLP/1; current access is serialized per tenant.
- `iql-sdk-*`: thin language clients over IQLP; no duplicated business logic.

## 4. Non-functional requirements

- typed errors; no panic on malformed user input;
- bounded parser depth, query limits, graph traversal and payload sizes;
- tenant scoping enforced in storage/query layer, not just SDK metadata;
- audit trail for identity, policy decisions, approvals and actions;
- transaction atomicity across records and indexes;
- explicit durability guarantees and crash recovery;
- concurrency contract documented per isolation level;
- versioned file format and protocol compatibility;
- model-provider abstraction with privacy controls and optional on-premise operation;
- observability: explain plans, trace IDs, metrics and structured logs.

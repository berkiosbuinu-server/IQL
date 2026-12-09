# Python v8.1 → Rust migration plan

The Python package is the behavioral specification. Port feature-by-feature; do not rewrite names only and call it parity.

| Phase | Scope | Exit criteria |
|---|---|---|
| 0 | Workspace, IDB Rust v0.6 integration, crate boundaries | Cargo workspace compiles; IDB regression suite passes |
| 1 | IQL Core data model, relations, query AST, full lexer/Pratt parser | All Python query and DSL vectors pass in Rust |
| 2 | IQL storage facade, transactions, indexes, persistence integration | Atomicity, recovery, revision conflict and reopen tests pass |
| 3 | Reasoning, intelligence, knowledge, memory, cognitive decisions | Ported API behavior and golden tests match Python reference |
| 4 | Planning, actions, events, autonomous execution | Dry-run, policy, permission, preflight and audit tests pass |
| 5 | Security, tenant isolation, identity, RBAC, audit | Isolation/security tests; threat model reviewed |
| 6 | IQLP/1 server + client + protocol conformance | Existing vectors and cross-language integration pass |
| 7 | IQL Natural semantic engine | Structured outputs, provenance, ambiguity and confidence tests |
| 8 | SDKs and tooling | Python, TS/JS, Dart, Go, Java SDKs pass shared conformance |
| 9 | Production hardening | fuzzing, benchmarks, chaos/recovery, docs and release process |

## Required source parity inventory (Python v8.1)

- Models and validation: `models.py`.
- Query model, boolean DSL, resolver and explain plans: `query.py`, `dsl.py`, `dsl_engine.py`, `engine.py`, `resolver.py`.
- Relations and reasoning: `relations.py`, `relationship_engine.py`, `reasoning.py`, `reasoning_dsl.py`, `intelligence.py`.
- Planning and execution: `planning.py`, `actions.py`, `events.py`, `execution.py`, `runtime.py`.
- Persistence and transactions: `idb.py`, `persistence.py`.
- Knowledge, memory and cognition: `knowledge.py`, `memory.py`, `cognitive.py`, `agents.py`.
- Security and network: `security.py`, `protocol.py`, `server.py`, `client.py`.
- CLI and Studio: `cli_iql.py`, `cli_idb.py`, `studio.py`, `studio_page.py`.

The 0.3.0 Rust foundation implements typed intent/evidence/relation models, a quote-aware boolean-expression parser for the documented subset, translation of supported indexed predicates into IDB query AST, atomic intent writes, relation record persistence, a structured-facts semantic adapter, autonomous goal/plan safety primitives, and IQLP/1 envelope structs. Full Python v8.1 parity and all other listed subsystems remain migration work.

## Compatibility rules

- Preserve IQL v8.1 command semantics and error classes where practical.
- Preserve IQLP/1 envelope, operation names, error codes and protocol revision behavior.
- Keep existing `.idb` files readable. Any new IDB format must be versioned and include an offline migration/rollback utility.
- Retain Python SDK as a supported client during transition; eventually it speaks IQLP to the Rust server rather than embedding a second engine.

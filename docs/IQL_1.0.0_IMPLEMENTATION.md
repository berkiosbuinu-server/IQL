# IQL 1.0.0 implementation notes

## IDB revision-bound transactions

`Database::revision()` returns the current durable WAL-record count. A caller can
capture this value after reading, stage multiple operations through
`transaction_if_revision(observed_revision)`, and commit. Commit checks the
revision before appending the batch frame. If a write has changed the revision,
it returns `StoreError::RevisionConflict` and does not append or apply the staged
operations. The ordinary `transaction()` API remains available.

This is optimistic concurrency within the existing single-writer database
handle/process model; it is not multi-writer concurrency control.

## Bounded conversation memory

`ConversationMemory` is a provider-neutral in-memory buffer with explicit
`tenant_id`, `actor_id`, `session_id` and `locale`. Callers configure maximum
turns and maximum characters. `push_turn` rejects empty or individually
oversized turns and evicts oldest turns until both limits are met.

The host application remains responsible for persistence, encryption, retention,
session authorization and deciding which turns may be passed to a model. This
module does not call an LLM and does not claim semantic recall or durable memory.

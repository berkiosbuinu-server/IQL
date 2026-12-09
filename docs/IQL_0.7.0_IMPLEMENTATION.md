# IQL 0.7.0 — Implementation notes

## IQLP stream server

Implement `iqlp::server::RequestHandler` in the host application and call
`iqlp::server::serve_stream` with a buffered reader and writer. The handler
is responsible for operation allowlists, authentication, authorization,
tenant boundaries, audit logging and business logic. Do not expose an
unauthenticated listener directly to the public internet.

## Autonomous persistence

```rust
use iql_autonomous::{GoalStatus, PersistentGoal};
use iql_autonomous::persistence::AutonomousStore;

let store = AutonomousStore::open("./data/autonomous.idb")?;
let goal = PersistentGoal {
    id: "goal-001".into(),
    intent_id: "intent-001".into(),
    status: GoalStatus::Active,
    owner: "account-001".into(),
    next_review_at: None,
};
store.save_goal(&goal)?;
let active = store.goals_by_status(GoalStatus::Active)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

This persists autonomous records using the existing IDB WAL/snapshot and
index implementation. It does not add multi-writer support or a new storage
page format. Use one writer process per IDB file in this release.

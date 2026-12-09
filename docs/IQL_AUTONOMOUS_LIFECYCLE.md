# IQL Autonomous — Goal and Execution Lifecycle

## Lifecycle
`WorldEvent -> EventRule -> Intent candidate -> PersistentGoal -> ExecutionPlan -> Approval -> Permission check -> Host action adapter`

The autonomous crate validates plans and permissions. It does not execute
external actions and does not grant permissions.

## 0.4.0 capabilities
- Deterministic dependency-safe topological ordering.
- Unknown dependency and duplicate step rejection.
- Dependency cycle detection.
- Explicit plan approval requirement.
- Per-step permission checks against caller-granted permissions.
- Exact-match event rules by domain, event type and required facts.

## Security boundary
The host application remains responsible for authentication, tenant isolation,
permission issuance, audit logs, idempotency, rate limits and execution of
external side effects. An event match is only a trigger signal, never an
authorization to execute an action.


## Durable records (0.7.0)

`iql-autonomous::persistence::AutonomousStore` stores goals, plans and world
events in IDB. Records are namespaced (`autonomous:goal:`, `autonomous:plan:`,
`autonomous:event:`) and carry secondary-index metadata for status, intent,
owner, goal association, event type and domain. The repository supports reopen
and indexed retrieval. It does not execute plans, schedule triggers, or grant
permissions; the existing approval and permission gates remain mandatory.


## Persisted event rules (0.8.0)

`AutonomousStore::save_event_rule` persists a declarative event rule in IDB,
and `event_rules_by_domain` retrieves rules through a native domain index.
The rule still requires a host event loop to evaluate incoming events and
decide what to do. No background scheduler or automatic action execution is
introduced in this release.


## Event rule evaluation (0.9.0)

After persisting declarative rules, the host can call
`AutonomousStore::matching_event_rules(&event)`. IQL retrieves rules for the
event's domain and checks event type plus exact required fact values. The result
is a list of matching rule IDs. The application must still apply tenant and
policy checks, request approval where required, and decide whether any action
should run. This release does not include a scheduler or action executor.

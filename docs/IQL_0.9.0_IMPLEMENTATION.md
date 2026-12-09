# IQL 0.9.0 — Implementation notes

## Ordered IDB lookups

```rust
let matching_skus = database.find_by_index_prefix("sku", "MED-");
let priorities = database.find_by_index_range(
    "priority",
    Some("050"),
    Some("090"),
);
```

Range comparison is lexical. Encode numeric values in a sortable fixed-width
representation when numeric ordering is required.

## Persistent event rules

```rust
let matching_rule_ids = store.matching_event_rules(&event)?;
```

This evaluates stored rule predicates and returns rule IDs. It does not
schedule work, grant permissions, or execute external actions.

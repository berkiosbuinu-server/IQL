# IQL Core Compiler — 0.5.0

## Compilation pipeline
`IQL source -> parser -> logical IqlQuery AST -> IDB lowering -> native IDB Query`

`IqlCompiler::compile` returns:
- the original source;
- the logical IQL query representation;
- the lowered native IDB query.

Unsupported operations are rejected explicitly. In this milestone, graph
traversal (`FOLLOW RELATION`) and substring `CONTAINS` are not lowered to IDB.
They are not silently ignored or approximated.

## Query execution
`IqlDatabase::query_intents` executes a supported logical IQL query using
IDB's native query engine and returns decoded intents together with the native
execution plan. `explain_intents` returns the native plan without decoding
payloads.

The IDB plan reports candidate selection, indexes used, matched/returned
document counts, sort and pagination information. These are runtime plan
observations, not cost-based optimizer estimates.

## Current constraints
- IQL query clauses remain limited to `FIND INTENTS`, `WHERE`, `FOLLOW RELATION`,
  `ORDER BY` and `LIMIT`.
- `FOLLOW RELATION` is parsed but not yet executed.
- `CONTAINS` is parsed but not yet lowered.
- The native IDB engine retains its v0.6 storage and concurrency limitations.


## Typed query parameters (0.8.0)

Queries can use `$name` placeholders in comparison and `IN` value positions:

```iql
FIND INTENTS
WHERE DOMAIN = $domain AND PRIORITY >= $minimum
LIMIT 50
```

Bind values as typed `Scalar` values using `IqlQuery::bind_parameters` and a
`BTreeMap<String, Scalar>`. Binding works on a cloned AST; it does not modify or
concatenate the original query source. Missing parameters, unused bindings,
parameter-to-parameter chaining and compilation of unbound placeholders are
rejected. This is the preferred way to pass external values into IQL queries.

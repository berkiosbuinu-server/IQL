# IDB server query operations (2.3.0)

Three read-only operations added to `idb-server`. Each runs on **one MVCC snapshot** of the tenant
(`snapshot_revision` in the payload, otherwise the current one; it is returned in every response).
They scan the tenant's documents in memory: **no secondary index is used**, cost is O(documents of the
tenant). Fine for thousands to a few hundred thousand small documents; not for huge datasets.
Always pass `prefix` (e.g. `"don:"`) so unrelated documents are skipped before JSON decoding.

Common payload fields: `token`, optional `prefix` (string), `where` (array, AND-ed), optional `snapshot_revision`.

## Predicates
`{"field":"adresse.ville","op":"eq","value":"Lomé"}` — dot paths, numeric segment = array index.
Ops: `eq ne gt gte lt lte in contains prefix exists`.
Numbers compare with numbers (int/float mixed), strings with strings, bools with bools; incomparable
types never match `gt/gte/lt/lte/eq`. A missing field: `ne` true, `exists` per its value, all others false.
`contains` = case-insensitive substring (strings) or element membership (arrays). `exists` default value true.

## document.query
`order_by` (object or array of `{field, desc}`), `limit` (1..1000, default 100), `offset` (default 0).
Response: `{"documents":[{"id","value"}],"total","limit","offset","snapshot_revision"}`.
`total` is the match count before paging. Sort order: null < bool < number < string < array < object,
missing last (first when `desc`), ties broken by id.

## document.count
Response: `{"count","snapshot_revision"}`.

## document.aggregate
`group_by` (string or up to 4 fields), `aggregates` = `[{"fn":"count|sum|avg|min|max","field":"montant","as":"total"}]`
(default `[count]`; default name `fn_field`). `count` without field counts documents; with a field counts non-null values.
Response: `{"groups":[{"group":{field:value|null},"values":{name:value}}],"snapshot_revision"}`, ordered by group key.
Without `group_by` exactly one group is returned, even when nothing matches. Integer sums stay integers
(promoted to float on overflow or when a float is present); `avg` is always a float, `null` when no numeric value.

Errors (codes are the IQLP/1 set shared with the Python server): `INVALID_ARGUMENT` (bad operator, limit, field…), `INTERNAL` (corrupt document), `UNAUTHENTICATED`, `FORBIDDEN`, `RATE_LIMITED`.

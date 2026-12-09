# IDB ordered secondary-index access

## 0.9.0 APIs

- `find_by_index(name, value)` performs exact lookup.
- `find_by_index_prefix(name, prefix)` returns IDs for values beginning
  with the prefix.
- `find_by_index_range(name, lower, upper)` returns IDs in an inclusive
  lexical value range. Either bound may be omitted.

Results are deterministic: index values are traversed lexicographically,
then IDs within each value are traversed lexicographically.

The current implementation uses in-memory `BTreeMap`/`BTreeSet` indexes
rebuilt from the snapshot and WAL. This is not yet a disk-resident B-Tree
page engine. Numeric ordering requires callers to use normalized,
lexicographically sortable index encodings (for example, fixed-width
zero-padded non-negative integers).

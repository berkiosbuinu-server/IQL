# Native file extensions — IQL 2.1.0

IQL and IDB use distinct native file extensions:

| Extension | Purpose | Example |
|---|---|---|
| `.idb` | Persistent IDB database | `ecole_db.idb`, `pharmacie.idb` |
| `.iql` | IQL source/query text | `rechercher_eleves.iql`, `gestion_ecole.iql` |

## IDB

Use `Database::open_idb`, `ConcurrentDatabase::open_idb`, or `MvccDatabase::open_idb` to open a native `.idb` file. These strict APIs reject other extensions. The older `Database::open` API remains available for compatibility with legacy directory-mode stores.

An `.idb` file is the database container. Its current persistence implementation uses the file as the append-only WAL and companion `.snapshot` and `.lock` files alongside it. Since IDB 2.2, MVCC may also maintain a rebuildable `.idb.mvcc-index` sidecar. The WAL-backed `.idb` remains authoritative; the MVCC sidecar can be regenerated. Do not manually edit these files.

## IQL

Use `IqlCompiler::compile_file("path/to/query.iql")` to read and compile an IQL source file. The method rejects files that do not use `.iql`. `IqlCompiler::compile(&str)` remains available for in-memory source.

## Example

```rust
use idb_core::MvccDatabase;
use iql_core::IqlCompiler;

let db = MvccDatabase::open_idb("ecole_db.idb", 256)?;
let query = IqlCompiler::compile_file("examples/rechercher_eleves.iql")?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

The query compiler produces the native query representation; execution against a selected database is performed by the application's IQL/IDB data-access layer.

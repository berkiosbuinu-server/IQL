# IQL 2.1.0

- Formalized native file extensions: `.idb` for IDB database files and `.iql` for IQL source files.
- Added strict `open_idb` entry points for IDB, concurrent IDB and MVCC databases while retaining legacy-compatible `open` APIs.
- Added `IqlCompiler::compile_file` with `.iql` extension validation.
- Added an ordered in-memory MVCC version index rebuilt from durable records on open and updated after successful commits. Historical point reads now use ordered revision lookup instead of scanning every stored document.
- Added index statistics and regression tests for index lookup/rebuild and file-extension validation.

## Deliberate limitations

- MVCC version history is not vacuumed in this release. Safe reclamation requires durable/registered active-snapshot tracking and a recovery protocol; deleting old versions based on a guessed age or revision could break historical readers.
- The version index is rebuilt in memory at open; it is not yet a separately persisted on-disk index. Full scans still traverse the in-memory ordered index.
- Concurrent writers are multiple client threads submitting to one serialized WAL actor per database process. This does not enable independent multi-process or multi-host writers.
- Rust compilation and tests must be run in a Rust toolchain environment before deployment.

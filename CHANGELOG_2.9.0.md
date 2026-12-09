# IQL 2.9.0

- Added an append-only, checksummed MVCC delta journal beside paged index files.
- Added monotonic commit revision checks and sorted record validation.
- Added journal replay on reopen, including truncation of an incomplete final frame.
- Added detection of complete-frame checksum corruption and base/journal lineage mismatch.
- Added `effective_revision`, `append_changes`, and consuming `compact` APIs.
- Added `MvccDatabase::sync_paged_version_index` to derive and append committed changes.
- Added tests for replay, compaction, torn-tail recovery and non-monotonic revision rejection.

## Limitations

The delta overlay is held in memory until compaction. The paged index is still an
opt-in read path; the normal MVCC `VersionIndex` remains in memory. WAL and
derived index journal are recoverable but not a single atomic file transaction.
No cross-process journal lock, multi-primary mode, or vacuum is provided.
Rust compilation and tests must be run with a Rust toolchain.

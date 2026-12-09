# IQL 3.0.0

- Added RAII snapshot leases with automatic release on drop.
- Added oldest active snapshot inspection.
- Added conservative MVCC vacuum eligibility planning bounded by active leases.
- Added tests for lease-bound floors, release behavior, future-floor rejection and anchor preservation.
- Physical history deletion remains disabled; the existing in-memory MVCC index and 2.9 paged delta journal architecture remain unchanged.
- Rust compilation and runtime tests were not run in this environment.
- Lease registry is process-local; it does not coordinate multiple processes.

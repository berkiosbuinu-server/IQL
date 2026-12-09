//! IDB Core: a native document and intent-data storage engine.
//!
//! Native `.idb` file containers are opened explicitly with `open_idb`, boolean query expressions, and explainable candidate-set planning over opaque document payloads.
//! The implementation inherits checksummed snapshots, WAL recovery and a
//! single-writer process lease from earlier releases. `ConcurrentDatabase`
//! provides concurrent client submissions through a bounded, serial commit actor.

mod admission;
mod mvcc;
mod mvcc_disk_index;
mod concurrent;
mod tenant;
mod btree;
mod buffer_pool;
mod lock;
mod page_manager;
mod query;
mod log;
mod meta;
mod snapshot;
mod store;

pub use concurrent::{BatchOperation, ConcurrentDatabase};
pub use mvcc::{MvccDatabase, MvccScanPage, MvccTransaction, MvccVacuumPlan, MvccVacuumReport, Snapshot, SnapshotLease};
pub use mvcc_disk_index::{DiskIndexPage, DiskMvccIndex, DiskVersionRecord, DiskVersionState};
pub use admission::{AdmissionController, AdmissionError, AdmissionLimits, AdmissionPermit};
pub use tenant::{TenantError, TenantId, TenantScope};
pub use btree::{BTreeError, DiskBTree};
pub use buffer_pool::{BufferPool, BufferPoolError, BufferPoolStats, FrameHandle};
pub use page_manager::{Page, PageManager, PageManagerError, PageManagerStats, IDB_PAGE_SIZE};
pub use query::{Expr, PlanNode, Predicate, Query, QueryError, QueryPlan, QueryResult, SortBy, SortDirection, SortSpec};
pub use store::{
    CheckpointReport, Database, Document, Id, IndexEntry, IntegrityReport,
    SnapshotReport, StoreError, StoreStats, Transaction,
};

/// Current IDB Core version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Unique identifier for temporary test files: process id, a per-process
/// counter and the clock. The clock alone can collide between tests that run
/// in parallel, which made unrelated tests share (and lock) the same file.
#[cfg(test)]
pub(crate) fn test_unique_id() -> u128 {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos() as u64;
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    ((std::process::id() as u128) << 96) | ((count as u128) << 64) | nanos as u128
}

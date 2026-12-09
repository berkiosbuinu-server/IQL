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

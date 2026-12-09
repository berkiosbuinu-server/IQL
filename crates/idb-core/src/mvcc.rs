//! Snapshot-isolated, versioned document access built on atomic IDB WAL batches.
//!
//! Every MVCC commit stores immutable versions under reserved internal keys.
//! The underlying WAL batch is the atomic commit boundary. An ordered version
//! index is checkpointed to a checksummed sidecar; the WAL remains authoritative
//! and stale/corrupt index checkpoints are rebuilt automatically. Snapshot leases
//! bound physical vacuum; the paged index is an optional read path.
use crate::{BatchOperation, ConcurrentDatabase, Document, StoreError};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::sync::atomic::{AtomicU64, Ordering};
use std::ops::Bound::{Excluded, Unbounded};

/// Reserved namespace for immutable MVCC versions.
const PREFIX: &str = "__iql_mvcc_v1__";
const TOMBSTONE: &[u8] = b"\0IQL_MVCC_TOMBSTONE\0";

#[derive(Clone)]
pub struct MvccDatabase {
    database: ConcurrentDatabase,
    // Ordered logical-id -> revision -> payload index. Rebuilt from durable
    // records on open and updated only after a successful WAL commit.
    version_index: Arc<RwLock<VersionIndex>>,
    index_file: Arc<PathBuf>,
    paged_index_file: Arc<PathBuf>,
    checkpoint_lock: Arc<Mutex<()>>,
    /// Serializes commits from the WAL batch through the derived paged-index
    /// append, so sidecar revisions are appended in strictly increasing order.
    commit_order: Arc<Mutex<()>>,
    snapshot_leases: Arc<SnapshotLeaseRegistry>,
    paged_index: Arc<RwLock<Option<Arc<Mutex<crate::DiskMvccIndex>>>>>,
}

/// State of one immutable version. The payload itself is **not** kept in memory: it is read from the
/// underlying database on demand, so the index costs O(versions), not O(payload bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ver {
    /// Stored under the versioned key `version_key(id, revision)`.
    Live,
    /// Revision-zero value written directly under the plain id by IDB 1.x.
    Legacy,
    Tombstone,
}

impl Ver {
    fn byte(self) -> u8 { match self { Ver::Live => 1, Ver::Legacy => 2, Ver::Tombstone => 3 } }
    fn from_byte(b: u8) -> Option<Self> { match b { 1 => Some(Ver::Live), 2 => Some(Ver::Legacy), 3 => Some(Ver::Tombstone), _ => None } }
}

type VersionIndex = BTreeMap<String, BTreeMap<u64, Ver>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: u64,
}

/// RAII pin for a stable MVCC snapshot. Dropping the lease releases its pin.
pub struct SnapshotLease {
    snapshot: Snapshot,
    registry: Arc<SnapshotLeaseRegistry>,
    lease_id: u64,
}
impl SnapshotLease {
    pub fn snapshot(&self) -> Snapshot { self.snapshot }
}
impl Drop for SnapshotLease {
    fn drop(&mut self) {
        if let Ok(mut active) = self.registry.active.lock() {
            active.remove(&self.lease_id);
        }
    }
}
#[derive(Default)]
struct SnapshotLeaseRegistry {
    next_id: AtomicU64,
    active: Mutex<BTreeMap<u64, u64>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MvccVacuumPlan {
    pub requested_floor: u64,
    pub safe_floor: u64,
    pub oldest_active_snapshot: Option<u64>,
    pub removable_versions: Vec<(String, u64)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MvccVacuumReport {
    pub requested_floor: u64,
    pub safe_floor: u64,
    pub oldest_active_snapshot: Option<u64>,
    pub removed_versions: usize,
    pub committed_revision: u64,
    pub storage_compacted: bool,
}

/// One bounded page of MVCC documents. `next_cursor` is the last returned ID;
/// pass it as `after_id` to continue the same snapshot without repeating rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MvccScanPage {
    pub documents: Vec<Document>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

pub struct MvccTransaction {
    database: MvccDatabase,
    snapshot: Snapshot,
    staged: BTreeMap<String, Option<Vec<u8>>>,
    // Keeps the transaction's read view alive while vacuum runs.
    _snapshot_lease: SnapshotLease,
}

impl MvccDatabase {
    pub fn open(path: impl AsRef<Path>, queue_capacity: usize) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        let index_file = PathBuf::from(format!("{}.mvcc-index", path.display()));
        let paged_index_file = PathBuf::from(format!("{}.mvcc-paged", path.display()));
        Self::open_inner(ConcurrentDatabase::open(&path, queue_capacity)?, index_file, paged_index_file)
    }

    /// Open a native `.idb` database file.
    pub fn open_idb(path: impl AsRef<Path>, queue_capacity: usize) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        let index_file = PathBuf::from(format!("{}.mvcc-index", path.display()));
        let paged_index_file = PathBuf::from(format!("{}.mvcc-paged", path.display()));
        Self::open_inner(ConcurrentDatabase::open_idb(&path, queue_capacity)?, index_file, paged_index_file)
    }

    fn open_inner(database: ConcurrentDatabase, index_file: PathBuf, paged_index_file: PathBuf) -> Result<Self, StoreError> {
        let current_revision = database.stats()?.log_records;
        let loaded = load_version_index(&index_file)
            .filter(|(revision, _)| *revision == current_revision)
            .map(|(_, index)| index);

        let index = match loaded {
            Some(index) => index,
            None => {
                let mut rebuilt = VersionIndex::new();
                for (key, len) in database.entries()? {
                    // Only a payload with the tombstone's exact length can be a tombstone: read just those.
                    let tombstone = len as usize == TOMBSTONE.len()
                        && database.get(key.as_str())?.map_or(false, |d| d.payload == TOMBSTONE);
                    if let Some((id, revision)) = decode_version_key(&key) {
                        rebuilt.entry(id).or_default().insert(revision, if tombstone { Ver::Tombstone } else { Ver::Live });
                    } else {
                        // Legacy 1.x direct-key records are revision-zero values.
                        rebuilt.entry(key).or_default().entry(0).or_insert(if tombstone { Ver::Tombstone } else { Ver::Legacy });
                    }
                }
                rebuilt
            }
        };
        let db = Self {
            database,
            version_index: Arc::new(RwLock::new(index)),
            index_file: Arc::new(index_file),
            paged_index_file: Arc::new(paged_index_file),
            checkpoint_lock: Arc::new(Mutex::new(())),
            commit_order: Arc::new(Mutex::new(())),
            snapshot_leases: Arc::new(SnapshotLeaseRegistry::default()),
            paged_index: Arc::new(RwLock::new(None)),
        };
        // A missing, stale or invalid derived index is reconstructed from the
        // authoritative WAL-backed store and checkpointed. Failure to write the
        // cache does not make the database unavailable.
        let _ = db.checkpoint_version_index();
        // The paged sidecar is the default read path. Reuse its durable base
        // and delta journal when valid; otherwise rebuild it from the WAL-
        // recovered in-memory directory. The WAL remains authoritative.
        let recovered = crate::DiskMvccIndex::open_with_journal(&*db.paged_index_file, 64)
            .ok()
            .and_then(|index| db.install_paged_version_index(index).ok());
        if recovered.is_none() {
            if let Ok(index) = db.checkpoint_paged_version_index(&*db.paged_index_file, 64) {
                let _ = db.install_paged_version_index(index);
            }
        }
        Ok(db)
    }

    /// Number of logical documents that exist (are not deleted) at the latest revision. Reads no payload.
    pub fn live_document_count(&self) -> usize {
        let index = self.version_index.read().expect("MVCC version index poisoned");
        index.values().filter(|v| v.values().next_back().map_or(false, |s| *s != Ver::Tombstone)).count()
    }

    /// Number of indexed logical documents and immutable versions.
    pub fn version_index_stats(&self) -> (usize, usize) {
        let index = self.version_index.read().expect("MVCC version index poisoned");
        (index.len(), index.values().map(BTreeMap::len).sum())
    }

    /// Persist a rebuildable checkpoint of the ordered MVCC index.
    ///
    /// The WAL remains authoritative. If the checkpoint is missing, stale or
    /// corrupt, opening the database rebuilds the index from durable records.
    pub fn checkpoint_version_index(&self) -> Result<u64, StoreError> {
        // Lock the index before reading the WAL revision. MVCC commits acquire
        // the index write lock before submitting their WAL batch, so this gives
        // the checkpoint a matching (revision, index) pair.
        let index = self.version_index.read().expect("MVCC version index poisoned");
        let revision = self.snapshot()?.revision;
        let _checkpoint = self.checkpoint_lock.lock().expect("MVCC checkpoint lock poisoned");
        write_version_index(&self.index_file, revision, &index)?;
        Ok(revision)
    }

    /// Capture the latest committed WAL revision for a stable read view.
    pub fn snapshot(&self) -> Result<Snapshot, StoreError> {
        Ok(Snapshot { revision: self.database.stats()?.log_records })
    }

    /// Pin the current revision so future vacuum planning cannot discard
    /// versions visible to this reader. The returned lease releases on Drop.
    pub fn lease_snapshot(&self) -> Result<SnapshotLease, StoreError> {
        // Serialize lease registration with vacuum floor selection.
        let mut active = self.snapshot_leases.active.lock()
            .map_err(|_| StoreError::Corrupt("snapshot lease registry poisoned".into()))?;
        let snapshot = self.snapshot()?;
        let lease_id = self.snapshot_leases.next_id.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        active.insert(lease_id, snapshot.revision);
        Ok(SnapshotLease { snapshot, registry: self.snapshot_leases.clone(), lease_id })
    }

    /// Pin a previously captured revision for the lifetime of a read or transaction.
    pub fn lease_snapshot_at(&self, snapshot: Snapshot) -> Result<SnapshotLease, StoreError> {
        let mut active = self.snapshot_leases.active.lock()
            .map_err(|_| StoreError::Corrupt("snapshot lease registry poisoned".into()))?;
        self.validate_snapshot(snapshot)?;
        let lease_id = self.snapshot_leases.next_id.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        active.insert(lease_id, snapshot.revision);
        Ok(SnapshotLease { snapshot, registry: self.snapshot_leases.clone(), lease_id })
    }

    /// Earliest revision currently pinned by a live SnapshotLease.
    pub fn oldest_active_snapshot(&self) -> Result<Option<u64>, StoreError> {
        let active = self.snapshot_leases.active.lock()
            .map_err(|_| StoreError::Corrupt("snapshot lease registry poisoned".into()))?;
        Ok(active.values().copied().min())
    }

    /// Compute versions that would be safe to reclaim below `requested_floor`.
    /// For every document, the newest version at or below the safe floor is
    /// retained as the anchor visible to snapshots at/after that floor.
    /// This is a dry-run API; `vacuum` performs the corresponding WAL deletion
    /// and payload/WAL compaction attempt.
    pub fn plan_vacuum(&self, requested_floor: u64) -> Result<MvccVacuumPlan, StoreError> {
        let active = self.snapshot_leases.active.lock()
            .map_err(|_| StoreError::Corrupt("snapshot lease registry poisoned".into()))?;
        let index = self.version_index.read().expect("MVCC version index poisoned");
        let current = self.snapshot()?.revision;
        if requested_floor > current {
            return Err(StoreError::InvalidInput("vacuum floor is newer than the database".into()));
        }
        let oldest = active.values().copied().min();
        let safe_floor = oldest.map_or(requested_floor, |pinned| requested_floor.min(pinned));
        Ok(MvccVacuumPlan {
            requested_floor, safe_floor, oldest_active_snapshot: oldest,
            removable_versions: vacuum_candidates(&index, safe_floor),
        })
    }

    /// Physically remove historical MVCC payload records older than the retained
    /// visibility anchor. Active SnapshotLease handles cap the reclamation floor.
    /// Deletions are committed as one WAL batch before the in-memory directory is
    /// changed. The default paged sidecar is rebuilt against the post-vacuum
    /// directory before it is reactivated.
    pub fn vacuum(&self, requested_floor: u64) -> Result<MvccVacuumReport, StoreError> {
        let active = self.snapshot_leases.active.lock()
            .map_err(|_| StoreError::Corrupt("snapshot lease registry poisoned".into()))?;
        let mut index = self.version_index.write().expect("MVCC version index poisoned");
        let current = self.snapshot()?.revision;
        if requested_floor > current {
            return Err(StoreError::InvalidInput("vacuum floor is newer than the database".into()));
        }
        let oldest = active.values().copied().min();
        let safe_floor = oldest.map_or(requested_floor, |pinned| requested_floor.min(pinned));
        let candidates = vacuum_candidates(&index, safe_floor);
        if candidates.is_empty() {
            return Ok(MvccVacuumReport { requested_floor, safe_floor,
                oldest_active_snapshot: oldest, removed_versions: 0, committed_revision: current,
                storage_compacted: false });
        }
        let operations = candidates.iter().map(|(id, revision)| {
            BatchOperation::Delete { id: if *revision == 0 { id.clone() } else { version_key(id, *revision) } }
        }).collect();
        let (removed, committed_revision) = self.database.batch(operations)?;
        if removed != candidates.len() {
            return Err(StoreError::Corrupt("vacuum WAL batch removed an unexpected number of versions".into()));
        }
        for (id, revision) in &candidates {
            if let Some(versions) = index.get_mut(id) {
                versions.remove(revision);
                if versions.is_empty() { index.remove(id); }
            }
        }
        *self.paged_index.write().expect("paged MVCC index lock poisoned") = None;
        // Rewrite live payloads and checkpoint/reset the WAL. This reclaims
        // obsolete payload bytes and old WAL frames, not merely index entries.
        let storage_compacted = self.database.compact().is_ok();
        let _checkpoint = self.checkpoint_lock.lock().expect("MVCC checkpoint lock poisoned");
        let _ = write_version_index(&self.index_file, committed_revision, &index);
        // The prior paged base may still contain reclaimed versions. Replace it
        // with a checkpoint matching the post-vacuum WAL revision before reuse.
        let records: Vec<crate::DiskVersionRecord> = index.iter().flat_map(|(id, versions)| {
            versions.iter().map(move |(revision, state)| crate::DiskVersionRecord {
                id: id.clone(), revision: *revision,
                state: match state { Ver::Live => crate::DiskVersionState::Live,
                    Ver::Legacy => crate::DiskVersionState::Legacy,
                    Ver::Tombstone => crate::DiskVersionState::Tombstone },
            })
        }).collect();
        let delta_path = PathBuf::from(format!("{}.delta", self.paged_index_file.display()));
        let _ = std::fs::remove_file(&delta_path);
        if crate::DiskMvccIndex::build_at(&*self.paged_index_file, committed_revision, &records).is_ok() {
            if let Ok(paged) = crate::DiskMvccIndex::open_with_journal(&*self.paged_index_file, 64) {
                *self.paged_index.write().expect("paged MVCC index lock poisoned") = Some(Arc::new(Mutex::new(paged)));
            }
        }
        Ok(MvccVacuumReport { requested_floor, safe_floor,
            oldest_active_snapshot: oldest, removed_versions: removed,
            committed_revision, storage_compacted })
    }

    /// Read the latest committed version.
    pub fn get(&self, id: &str) -> Result<Option<Document>, StoreError> {
        let snapshot = self.snapshot()?;
        self.get_at(snapshot, id)
    }

    /// Read the version visible at the supplied snapshot revision (the payload is read from disk).
    /// Build an on-disk paged MVCC index checkpoint from the current in-memory
    /// index. The returned handle can serve indexed reads at snapshots no newer
    /// than the captured source revision. Rebuilding also resets the paired
    /// delta journal so it matches the new base checkpoint.
    pub fn checkpoint_paged_version_index(
        &self,
        path: impl AsRef<Path>,
        cache_capacity: usize,
    ) -> Result<crate::DiskMvccIndex, StoreError> {
        let index = self.version_index.read().expect("MVCC version index poisoned");
        // Hold the read lock while capturing the WAL revision so a concurrent
        // commit cannot make the checkpoint contain records newer than its header.
        let snapshot = self.snapshot()?;
        let mut records = Vec::new();
        for (id, versions) in index.iter() {
            for (revision, state) in versions {
                records.push(crate::DiskVersionRecord {
                    id: id.clone(),
                    revision: *revision,
                    state: match state {
                        Ver::Live => crate::DiskVersionState::Live,
                        Ver::Legacy => crate::DiskVersionState::Legacy,
                        Ver::Tombstone => crate::DiskVersionState::Tombstone,
                    },
                });
            }
        }
        let path = path.as_ref();
        let delta_path = PathBuf::from(format!("{}.delta", path.display()));
        match std::fs::remove_file(&delta_path) {
            Ok(()) => {},
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => return Err(error.into()),
        }
        crate::DiskMvccIndex::build_at(path, snapshot.revision, &records)?;
        drop(index);
        Ok(crate::DiskMvccIndex::open_with_journal(path, cache_capacity)?)
    }

    /// Append committed MVCC version metadata since the paged index's current
    /// revision. Call after WAL commits; the WAL remains authoritative if this
    /// derived-index update is interrupted or fails.
    pub fn sync_paged_version_index(
        &self,
        disk_index: &crate::DiskMvccIndex,
    ) -> Result<u64, StoreError> {
        let indexed_revision = disk_index.effective_revision().ok_or_else(|| {
            StoreError::InvalidInput("paged MVCC index has no source revision".into())
        })?;
        let snapshot = self.snapshot()?;
        if indexed_revision > snapshot.revision {
            return Err(StoreError::InvalidInput("paged index is ahead of the database".into()));
        }
        if indexed_revision == snapshot.revision {
            return Ok(snapshot.revision);
        }
        let index = self.version_index.read().expect("MVCC version index poisoned");
        let mut records = Vec::new();
        for (id, versions) in index.iter() {
            for (revision, state) in versions.range((std::ops::Bound::Excluded(indexed_revision), std::ops::Bound::Included(snapshot.revision))) {
                records.push(crate::DiskVersionRecord {
                    id: id.clone(),
                    revision: *revision,
                    state: match state {
                        Ver::Live => crate::DiskVersionState::Live,
                        Ver::Legacy => crate::DiskVersionState::Legacy,
                        Ver::Tombstone => crate::DiskVersionState::Tombstone,
                    },
                });
            }
        }
        disk_index.append_changes(snapshot.revision, &records)?;
        Ok(snapshot.revision)
    }

    /// Install a paged MVCC index as the preferred point-read path.
    /// The index is synchronized to the current WAL-backed version directory
    /// before it becomes active. A failed synchronization leaves the old path active.
    pub fn install_paged_version_index(
        &self,
        disk_index: crate::DiskMvccIndex,
    ) -> Result<u64, StoreError> {
        self.sync_paged_version_index(&disk_index)?;
        let revision = disk_index.effective_revision().ok_or_else(|| {
            StoreError::InvalidInput("paged MVCC index has no source revision".into())
        })?;
        let mut active = self.paged_index.write().expect("paged MVCC index lock poisoned");
        *active = Some(Arc::new(Mutex::new(disk_index)));
        Ok(revision)
    }

    /// Build and activate a paged index from the current MVCC directory.
    pub fn enable_paged_version_index(
        &self,
        path: impl AsRef<Path>,
        cache_capacity: usize,
    ) -> Result<u64, StoreError> {
        let index = self.checkpoint_paged_version_index(path, cache_capacity)?;
        self.install_paged_version_index(index)
    }

    /// Disable the optional paged point-read path. The in-memory index remains
    /// authoritative for this process and no durable data is changed.
    pub fn disable_paged_version_index(&self) {
        *self.paged_index.write().expect("paged MVCC index lock poisoned") = None;
    }

    /// Retry synchronization after a sidecar I/O failure or process restart.
    pub fn sync_active_paged_version_index(&self) -> Result<Option<u64>, StoreError> {
        let active = self.paged_index.read().expect("paged MVCC index lock poisoned").clone();
        let Some(handle) = active else { return Ok(None); };
        let index = handle.lock().map_err(|_| StoreError::Corrupt("paged MVCC index lock poisoned".into()))?;
        self.sync_paged_version_index(&index).map(Some)
    }

    /// Read a document using a paged on-disk MVCC index checkpoint.
    /// Returns an error if the requested snapshot is newer than the index.
    pub fn get_at_paged(
        &self,
        snapshot: Snapshot,
        id: &str,
        disk_index: &crate::DiskMvccIndex,
    ) -> Result<Option<Document>, StoreError> {
        self.validate_snapshot(snapshot)?;
        validate_logical_id(id)?;
        let indexed_revision = disk_index.source_revision().ok_or_else(|| {
            StoreError::InvalidInput("legacy paged MVCC index has no source revision; rebuild it with checkpoint_paged_version_index".into())
        })?;
        if snapshot.revision > indexed_revision {
            return Err(StoreError::InvalidInput(format!(
                "paged MVCC index is at revision {indexed_revision}, requested snapshot is {}",
                snapshot.revision
            )));
        }
        let Some(version) = disk_index.get_visible(id, snapshot.revision)? else { return Ok(None); };
        let key = match version.state {
            crate::DiskVersionState::Live => version_key(id, version.revision),
            crate::DiskVersionState::Legacy => id.to_owned(),
            crate::DiskVersionState::Tombstone => return Ok(None),
        };
        match self.database.get(key)? {
            Some(document) => Ok(Some(Document { id: id.to_owned(), payload: document.payload })),
            None => Err(StoreError::Corrupt(format!("version of '{id}' is indexed but missing from storage"))),
        }
    }

    pub fn get_at(&self, snapshot: Snapshot, id: &str) -> Result<Option<Document>, StoreError> {
        self.validate_snapshot(snapshot)?;
        validate_logical_id(id)?;
        let active_paged = self.paged_index.read().expect("paged MVCC index lock poisoned").clone();
        if let Some(handle) = active_paged {
            let index = handle.lock().map_err(|_| StoreError::Corrupt("paged MVCC index lock poisoned".into()))?;
            if index.effective_revision().map_or(false, |revision| revision >= snapshot.revision) {
                return self.get_at_paged(snapshot, id, &index);
            }
        }
        let key = {
            let index = self.version_index.read().expect("MVCC version index poisoned");
            let Some(versions) = index.get(id) else { return Ok(None); };
            match versions.range(..=snapshot.revision).next_back() {
                Some((revision, Ver::Live)) => version_key(id, *revision),
                Some((_, Ver::Legacy)) => id.to_owned(),
                Some((_, Ver::Tombstone)) | None => return Ok(None),
            }
        };
        match self.database.get(key)? {
            Some(document) => Ok(Some(Document { id: id.to_owned(), payload: document.payload })),
            None => Err(StoreError::Corrupt(format!("version of '{id}' is indexed but missing from storage"))),
        }
    }

    /// Ids of the logical documents visible at a snapshot, in id order. Reads no payload.
    pub fn ids_at(&self, snapshot: Snapshot) -> Result<Vec<String>, StoreError> {
        self.validate_snapshot(snapshot)?;
        let active_paged = self.paged_index.read().expect("paged MVCC index lock poisoned").clone();
        if let Some(handle) = active_paged {
            let index = handle.lock().map_err(|_| StoreError::Corrupt("paged MVCC index lock poisoned".into()))?;
            if index.effective_revision().map_or(false, |revision| revision >= snapshot.revision) {
                return Ok(index.visible_records(snapshot.revision)?
                    .into_iter()
                    .filter(|record| record.state != crate::DiskVersionState::Tombstone)
                    .map(|record| record.id)
                    .collect());
            }
        }
        let index = self.version_index.read().expect("MVCC version index poisoned");
        Ok(index.iter().filter_map(|(id, versions)| {
            match versions.range(..=snapshot.revision).next_back() {
                Some((_, state)) if *state != Ver::Tombstone => Some(id.clone()),
                _ => None,
            }
        }).collect())
    }

    /// Enumerate logical documents visible at a snapshot, in ID order. **Loads every payload into memory**;
    /// use [`MvccDatabase::ids_at`] with [`MvccDatabase::get_at`] to stream large databases.
    pub fn scan_at(&self, snapshot: Snapshot) -> Result<Vec<Document>, StoreError> {
        let mut out = Vec::new();
        for id in self.ids_at(snapshot)? {
            if let Some(document) = self.get_at(snapshot, &id)? { out.push(document); }
        }
        Ok(out)
    }

    /// Read a bounded page from a stable MVCC snapshot.
    ///
    /// `after_id` is an exclusive, lexicographic cursor. `limit` must be between
    /// 1 and 10,000. At most `limit` payloads are materialized; one additional
    /// visible ID may be inspected to determine `has_more`. Keep the same
    /// `Snapshot` across requests to obtain a consistent multi-page scan.
    pub fn scan_page_at(
        &self,
        snapshot: Snapshot,
        after_id: Option<&str>,
        limit: usize,
    ) -> Result<MvccScanPage, StoreError> {
        self.validate_snapshot(snapshot)?;
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::InvalidInput("MVCC page limit must be between 1 and 10000".into()));
        }

        let ids = {
            let index = self.version_index.read().expect("MVCC version index poisoned");
            let range = match after_id {
                Some(cursor) => index.range::<str, _>((Excluded(cursor), Unbounded)),
                None => index.range::<str, _>((Unbounded, Unbounded)),
            };
            let mut ids = Vec::with_capacity(limit.saturating_add(1));
            for (id, versions) in range {
                let visible = matches!(versions.range(..=snapshot.revision).next_back(),
                    Some((_, state)) if *state != Ver::Tombstone);
                if visible {
                    ids.push(id.clone());
                    if ids.len() > limit { break; }
                }
            }
            ids
        };

        let has_more = ids.len() > limit;
        let page_ids = ids.into_iter().take(limit).collect::<Vec<_>>();
        let mut documents = Vec::with_capacity(page_ids.len());
        for id in page_ids {
            if let Some(document) = self.get_at(snapshot, &id)? {
                documents.push(document);
            }
        }
        let next_cursor = documents.last().map(|document| document.id.clone());
        Ok(MvccScanPage { documents, next_cursor, has_more })
    }

    fn validate_snapshot(&self, snapshot: Snapshot) -> Result<(), StoreError> {
        let current = self.snapshot()?.revision;
        if snapshot.revision > current {
            return Err(StoreError::InvalidInput(format!(
                "snapshot revision {} is newer than current revision {}",
                snapshot.revision, current
            )));
        }
        Ok(())
    }

    pub fn scan(&self) -> Result<Vec<Document>, StoreError> {
        let snapshot = self.snapshot()?;
        self.scan_at(snapshot)
    }

    pub fn begin(&self) -> Result<MvccTransaction, StoreError> {
        let lease = self.lease_snapshot()?;
        let snapshot = lease.snapshot();
        Ok(MvccTransaction {
            database: self.clone(), snapshot, staged: BTreeMap::new(),
            _snapshot_lease: lease,
        })
    }

    /// Begin a transaction against a previously captured and now pinned revision.
    pub fn begin_at(&self, snapshot: Snapshot) -> Result<MvccTransaction, StoreError> {
        let lease = self.lease_snapshot_at(snapshot)?;
        Ok(MvccTransaction {
            database: self.clone(), snapshot, staged: BTreeMap::new(),
            _snapshot_lease: lease,
        })
    }

    pub fn put(&self, id: impl Into<String>, payload: impl Into<Vec<u8>>) -> Result<u64, StoreError> {
        let id = id.into();
        let payload = payload.into();
        for _ in 0..64 {
            let mut tx = self.begin()?;
            tx.put(id.clone(), payload.clone())?;
            match tx.commit() {
                Ok((_, revision)) => return Ok(revision),
                Err(StoreError::RevisionConflict { .. }) => std::thread::yield_now(),
                Err(error) => return Err(error),
            }
        }
        Err(StoreError::InvalidInput("MVCC write retry limit reached under contention".into()))
    }

    pub fn delete(&self, id: &str) -> Result<(bool, u64), StoreError> {
        for _ in 0..64 {
            let mut tx = self.begin()?;
            let existed = tx.get(id)?.is_some();
            tx.delete(id)?;
            match tx.commit() {
                Ok((_, revision)) => return Ok((existed, revision)),
                Err(StoreError::RevisionConflict { .. }) => std::thread::yield_now(),
                Err(error) => return Err(error),
            }
        }
        Err(StoreError::InvalidInput("MVCC delete retry limit reached under contention".into()))
    }

    pub fn stats(&self) -> Result<crate::StoreStats, StoreError> {
        self.database.stats()
    }
}

impl MvccTransaction {
    pub fn snapshot(&self) -> Snapshot { self.snapshot }

    pub fn get(&self, id: &str) -> Result<Option<Document>, StoreError> {
        if let Some(value) = self.staged.get(id) {
            return Ok(value.as_ref().map(|payload| Document { id:id.to_owned(), payload:payload.clone() }));
        }
        self.database.get_at(self.snapshot, id)
    }

    pub fn put(&mut self, id: impl Into<String>, payload: impl Into<Vec<u8>>) -> Result<(), StoreError> {
        let id = id.into();
        validate_logical_id(&id)?;
        self.staged.insert(id, Some(payload.into()));
        Ok(())
    }

    pub fn delete(&mut self, id: impl Into<String>) -> Result<(), StoreError> {
        let id = id.into();
        validate_logical_id(&id)?;
        self.staged.insert(id, None);
        Ok(())
    }

    /// Commit all staged versions in one WAL batch. If another writer has
    /// committed since this snapshot was opened, the whole transaction conflicts.
    pub fn commit(self) -> Result<(usize, u64), StoreError> {
        if self.staged.is_empty() {
            return Ok((0, self.database.snapshot()?.revision));
        }
        // Hold the commit-order lock until the derived paged index has been
        // updated. Releasing it earlier lets a later revision reach the sidecar
        // first; `append_changes` then rejects the earlier revision and the
        // sidecar would silently miss a committed document.
        let _commit_order = self.database.commit_order.lock().expect("MVCC commit order lock poisoned");
        let version = self.snapshot.revision.saturating_add(1);
        let staged = self.staged;
        let operations = staged.iter().map(|(id, value)| {
            let payload = value.clone().unwrap_or_else(|| TOMBSTONE.to_vec());
            BatchOperation::Put {
                id: version_key(id, version),
                payload,
                indexes: Vec::new(),
            }
        }).collect();
        let mut index = self.database.version_index.write().expect("MVCC version index poisoned");
        let result = self.database.database.batch_if_revision(self.snapshot.revision, operations)?;
        let disk_changes: Vec<crate::DiskVersionRecord> = staged.iter().map(|(id, value)| {
            crate::DiskVersionRecord {
                id: id.clone(),
                revision: version,
                state: if value.is_some() { crate::DiskVersionState::Live } else { crate::DiskVersionState::Tombstone },
            }
        }).collect();
        for (id, value) in staged {
            index.entry(id).or_default().insert(version, if value.is_some() { Ver::Live } else { Ver::Tombstone });
        }
        // Periodic checkpoints amortize the O(index-size) serialization cost.
        // A failed cache write is non-fatal: the WAL is already committed and
        // the index can always be rebuilt during the next open.
        if result.1 % 128 == 0 {
            let _checkpoint = self.database.checkpoint_lock.lock().expect("MVCC checkpoint lock poisoned");
            let _ = write_version_index(&self.database.index_file, result.1, &index);
        }
        // Release the in-memory directory before taking the paged-index lock.
        // This keeps lock ordering consistent with explicit synchronization.
        drop(index);
        // WAL is authoritative. Keep the optional derived paged index caught up
        // when possible; a sidecar failure never rolls back an already committed WAL batch.
        let active_paged = self.database.paged_index.read().expect("paged MVCC index lock poisoned").clone();
        if let Some(handle) = active_paged {
            let appended = match handle.lock() {
                Ok(paged) => paged.append_changes(result.1, &disk_changes).is_ok(),
                Err(_) => false,
            };
            if !appended {
                // The sidecar can no longer be trusted to contain every committed
                // version. Fall back to the authoritative in-memory directory; the
                // next open rebuilds or resynchronizes the sidecar from the WAL.
                *self.database.paged_index.write().expect("paged MVCC index lock poisoned") = None;
            }
        }
        Ok(result)
    }
}


fn vacuum_candidates(index: &VersionIndex, safe_floor: u64) -> Vec<(String, u64)> {
    let mut candidates = Vec::new();
    for (id, versions) in index.iter() {
        let anchor = versions.range(..=safe_floor).next_back().map(|(revision, _)| *revision);
        for revision in versions.keys().copied().filter(|revision| *revision < safe_floor) {
            if Some(revision) != anchor { candidates.push((id.clone(), revision)); }
        }
    }
    candidates
}


const INDEX_MAGIC: &[u8; 8] = b"IQLMVI24";
const INDEX_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;

fn checksum64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn push_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
fn push_u64(out: &mut Vec<u8>, value: u64) { out.extend_from_slice(&value.to_le_bytes()); }

fn write_version_index(path: &Path, revision: u64, index: &VersionIndex) -> Result<(), StoreError> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(INDEX_MAGIC);
    push_u64(&mut bytes, revision);
    push_u64(&mut bytes, index.len() as u64);
    for (id, versions) in index {
        let id_bytes = id.as_bytes();
        if id_bytes.len() > u32::MAX as usize || versions.len() > u32::MAX as usize {
            return Err(StoreError::InvalidInput("MVCC index entry exceeds checkpoint format limits".into()));
        }
        push_u32(&mut bytes, id_bytes.len() as u32);
        bytes.extend_from_slice(id_bytes);
        push_u32(&mut bytes, versions.len() as u32);
        for (version, state) in versions {
            push_u64(&mut bytes, *version);
            bytes.push(state.byte());
        }
    }
    let checksum = checksum64(&bytes);
    push_u64(&mut bytes, checksum);

    if bytes.len() as u64 > INDEX_MAX_BYTES {
        return Err(StoreError::InvalidInput("MVCC index checkpoint exceeds 8 GiB".into()));
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temp = PathBuf::from(format!("{}.tmp", path.display()));
    {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    match std::fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows does not replace an existing destination with rename.
            // The checkpoint is a disposable cache; if replacement fails, a
            // missing/stale cache is safely rebuilt from the WAL on next open.
            if path.exists() {
                std::fs::remove_file(path)?;
                std::fs::rename(&temp, path)?;
                Ok(())
            } else {
                let _ = std::fs::remove_file(&temp);
                Err(StoreError::Io(first))
            }
        }
    }
}

fn load_version_index(path: &Path) -> Option<(u64, VersionIndex)> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() < 24 || metadata.len() > INDEX_MAX_BYTES { return None; }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    std::fs::File::open(path).ok()?.read_to_end(&mut bytes).ok()?;
    let data_len = bytes.len().checked_sub(8)?;
    let stored_checksum = u64::from_le_bytes(bytes.get(data_len..)?.try_into().ok()?);
    if checksum64(&bytes[..data_len]) != stored_checksum { return None; }

    let mut cursor = 0usize;
    if bytes.get(..8)? != INDEX_MAGIC { return None; }
    cursor += 8;
    let revision = read_u64(&bytes, &mut cursor, data_len)?;
    let logical_count = read_u64(&bytes, &mut cursor, data_len)?;
    if logical_count > 100_000_000 { return None; }
    let mut index = VersionIndex::new();
    for _ in 0..logical_count {
        let id_len = read_u32(&bytes, &mut cursor, data_len)? as usize;
        let id_end = cursor.checked_add(id_len)?;
        let id = String::from_utf8(bytes.get(cursor..id_end)?.to_vec()).ok()?;
        cursor = id_end;
        let version_count = read_u32(&bytes, &mut cursor, data_len)? as usize;
        if version_count > 100_000_000 { return None; }
        let mut versions = BTreeMap::new();
        for _ in 0..version_count {
            let version = read_u64(&bytes, &mut cursor, data_len)?;
            if cursor >= data_len { return None; }
            let state = Ver::from_byte(bytes[cursor])?;
            cursor += 1;
            if versions.insert(version, state).is_some() { return None; }
        }
        if index.insert(id, versions).is_some() { return None; }
    }
    if cursor != data_len { return None; }
    Some((revision, index))
}

fn read_u32(bytes: &[u8], cursor: &mut usize, end: usize) -> Option<u32> {
    let next = cursor.checked_add(4)?;
    if next > end { return None; }
    let value = u32::from_le_bytes(bytes.get(*cursor..next)?.try_into().ok()?);
    *cursor = next;
    Some(value)
}
fn read_u64(bytes: &[u8], cursor: &mut usize, end: usize) -> Option<u64> {
    let next = cursor.checked_add(8)?;
    if next > end { return None; }
    let value = u64::from_le_bytes(bytes.get(*cursor..next)?.try_into().ok()?);
    *cursor = next;
    Some(value)
}

fn validate_logical_id(id: &str) -> Result<(), StoreError> {
    if id.trim().is_empty() {
        return Err(StoreError::InvalidInput("MVCC document id must not be empty".into()));
    }
    if id.len() > 1024 * 1024 {
        return Err(StoreError::InvalidInput("MVCC document id exceeds 1 MiB".into()));
    }
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8;16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len()*2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(value: &str) -> Option<Vec<u8>> {
    if value.len()%2 != 0 { return None; }
    let mut out=Vec::with_capacity(value.len()/2);
    for pair in value.as_bytes().chunks_exact(2) {
        let digit=|b:u8| match b { b'0'..=b'9'=>Some(b-b'0'), b'a'..=b'f'=>Some(b-b'a'+10), _=>None };
        out.push((digit(pair[0])? << 4) | digit(pair[1])?);
    }
    Some(out)
}

fn version_prefix(id: &str) -> String {
    format!("{PREFIX}{}__", hex_encode(id.as_bytes()))
}

fn version_key(id: &str, revision: u64) -> String {
    format!("{}{revision:020}", version_prefix(id))
}

fn decode_version_key(key: &str) -> Option<(String,u64)> {
    let rest=key.strip_prefix(PREFIX)?;
    let (hex, revision)=rest.split_once("__")?;
    let id=String::from_utf8(hex_decode(hex)?).ok()?;
    let revision=revision.parse().ok()?;
    Some((id,revision))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, time::{SystemTime,UNIX_EPOCH}};

    fn path()->PathBuf {
        std::env::temp_dir().join(format!("iql-mvcc-{}.idb",
            crate::test_unique_id()))
    }
    fn cleanup(path:&Path) {
        let _=std::fs::remove_file(path);
        let _=std::fs::remove_file(format!("{}.snapshot",path.display()));
        let _=std::fs::remove_file(format!("{}.lock",path.display()));
        let _=std::fs::remove_file(format!("{}.mvcc-index",path.display()));
        let _=std::fs::remove_file(format!("{}.mvcc-index.tmp",path.display()));
    }

    #[test]
    fn old_snapshot_reads_old_value_after_new_commit() {
        let path=path();
        let db=MvccDatabase::open(&path,32).unwrap();
        let mut first=db.begin().unwrap();
        first.put("customer/1",b"old".to_vec()).unwrap();
        first.commit().unwrap();
        let old_snapshot=db.snapshot().unwrap();
        let mut second=db.begin().unwrap();
        second.put("customer/1",b"new".to_vec()).unwrap();
        second.commit().unwrap();
        assert_eq!(db.get_at(old_snapshot,"customer/1").unwrap().unwrap().payload,b"old");
        assert_eq!(db.get("customer/1").unwrap().unwrap().payload,b"new");
        drop(db); cleanup(&path);
    }

    #[test]
    fn stale_snapshot_transaction_conflicts_without_partial_commit() {
        let path=path();
        let db=MvccDatabase::open(&path,32).unwrap();
        let mut stale=db.begin().unwrap();
        stale.put("a",b"1".to_vec()).unwrap();
        let mut fresh=db.begin().unwrap();
        fresh.put("b",b"2".to_vec()).unwrap();
        fresh.commit().unwrap();
        assert!(matches!(stale.commit(),Err(StoreError::RevisionConflict{..})));
        assert!(db.get("a").unwrap().is_none());
        assert_eq!(db.get("b").unwrap().unwrap().payload,b"2");
        drop(db); cleanup(&path);
    }

    #[test]
    fn tombstone_hides_document_only_from_newer_snapshots() {
        let path=path();
        let db=MvccDatabase::open(&path,32).unwrap();
        let mut put=db.begin().unwrap(); put.put("a",b"x".to_vec()).unwrap(); put.commit().unwrap();
        let before=db.snapshot().unwrap();
        let mut del=db.begin().unwrap(); del.delete("a").unwrap(); del.commit().unwrap();
        assert!(db.get("a").unwrap().is_none());
        assert_eq!(db.get_at(before,"a").unwrap().unwrap().payload,b"x");
        drop(db); cleanup(&path);
    }

    #[test]
    fn versions_survive_reopen() {
        let path=path();
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            let mut tx=db.begin().unwrap(); tx.put("persisted",b"durable".to_vec()).unwrap(); tx.commit().unwrap();
        }
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            assert_eq!(db.get("persisted").unwrap().unwrap().payload,b"durable");
        }
        cleanup(&path);
    }

    #[test]
    fn legacy_direct_documents_remain_readable_until_rewritten() {
        let path=path();
        {
            let mut legacy=crate::Database::open(&path).unwrap();
            legacy.put("legacy-id",b"old".to_vec()).unwrap();
        }
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            let old=db.snapshot().unwrap();
            assert_eq!(db.get("legacy-id").unwrap().unwrap().payload,b"old");
            db.put("legacy-id",b"new".to_vec()).unwrap();
            assert_eq!(db.get_at(old,"legacy-id").unwrap().unwrap().payload,b"old");
            assert_eq!(db.get("legacy-id").unwrap().unwrap().payload,b"new");
        }
        cleanup(&path);
    }


    #[test]
    fn ordered_version_index_tracks_commits_and_reopen() {
        let path=path();
        {
            let db=MvccDatabase::open_idb(&path,32).unwrap();
            db.put("student/1",b"one".to_vec()).unwrap();
            let old=db.snapshot().unwrap();
            db.put("student/1",b"two".to_vec()).unwrap();
            assert_eq!(db.version_index_stats(),(1,2));
            assert_eq!(db.get_at(old,"student/1").unwrap().unwrap().payload,b"one");
            assert_eq!(db.scan().unwrap().len(),1);
        }
        {
            let db=MvccDatabase::open_idb(&path,32).unwrap();
            assert_eq!(db.version_index_stats(),(1,2));
            assert_eq!(db.get("student/1").unwrap().unwrap().payload,b"two");
        }
        cleanup(&path);
    }

    #[test]
    fn paginated_scan_uses_exclusive_cursor_and_stable_snapshot() {
        let path = path();
        let db = MvccDatabase::open(&path, 32).unwrap();
        for id in ["a", "b", "c", "d", "e"] { db.put(id, id.as_bytes().to_vec()).unwrap(); }
        let snapshot = db.snapshot().unwrap();
        db.delete("c").unwrap();
        db.put("f", b"f".to_vec()).unwrap();

        let first = db.scan_page_at(snapshot, None, 2).unwrap();
        assert_eq!(first.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        assert!(first.has_more);
        let second = db.scan_page_at(snapshot, first.next_cursor.as_deref(), 2).unwrap();
        assert_eq!(second.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["c", "d"]);
        assert!(second.has_more);
        let third = db.scan_page_at(snapshot, second.next_cursor.as_deref(), 2).unwrap();
        assert_eq!(third.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["e"]);
        assert!(!third.has_more);
        drop(db);
        cleanup(&path);
    }

    #[test]
    fn paginated_scan_rejects_zero_and_oversized_limits() {
        let path = path();
        let db = MvccDatabase::open(&path, 16).unwrap();
        let snapshot = db.snapshot().unwrap();
        assert!(db.scan_page_at(snapshot, None, 0).is_err());
        assert!(db.scan_page_at(snapshot, None, 10_001).is_err());
        drop(db);
        cleanup(&path);
    }

    #[test]
    fn strict_idb_open_rejects_other_extensions() {
        let path=std::env::temp_dir().join("not-a-database.iql");
        assert!(MvccDatabase::open_idb(&path,8).is_err());
    }

    #[test]
    fn persistent_version_index_is_loaded_when_revision_matches() {
        let path=path();
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            db.put("persisted-index",b"v1".to_vec()).unwrap();
            db.put("persisted-index",b"v2".to_vec()).unwrap();
            let checkpoint_revision=db.checkpoint_version_index().unwrap();
            assert_eq!(checkpoint_revision, db.snapshot().unwrap().revision);
            assert!(PathBuf::from(format!("{}.mvcc-index",path.display())).exists());
        }
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            assert_eq!(db.get("persisted-index").unwrap().unwrap().payload,b"v2");
            assert_eq!(db.version_index_stats(),(1,2));
        }
        cleanup(&path);
    }

    #[test]
    fn stale_or_corrupt_index_checkpoint_is_rebuilt_from_wal() {
        let path=path();
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            db.put("rebuild-me",b"one".to_vec()).unwrap();
            db.checkpoint_version_index().unwrap();
            db.put("rebuild-me",b"two".to_vec()).unwrap();
        }
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            assert_eq!(db.get("rebuild-me").unwrap().unwrap().payload,b"two");
            assert_eq!(db.version_index_stats(),(1,2));
            std::fs::write(format!("{}.mvcc-index",path.display()),b"corrupt").unwrap();
        }
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            assert_eq!(db.get("rebuild-me").unwrap().unwrap().payload,b"two");
        }
        cleanup(&path);
    }

    #[test]
    fn history_tombstones_and_listing_survive_checkpoint_compaction_and_index_rebuild() {
        let path=path();
        let (rev_one, rev_two);
        {
            let db=MvccDatabase::open(&path,32).unwrap();
            db.put("a",b"a1".to_vec()).unwrap();
            db.put("b",b"b1".to_vec()).unwrap();
            rev_one=db.snapshot().unwrap();
            db.put("a",b"a2".to_vec()).unwrap();
            db.delete("b").unwrap();
            rev_two=db.snapshot().unwrap();
            assert_eq!(db.live_document_count(),1);
            assert_eq!(db.ids_at(rev_one).unwrap(),vec!["a".to_string(),"b".to_string()]);
            assert_eq!(db.ids_at(rev_two).unwrap(),vec!["a".to_string()]);
        }
        // reopen without the derived index: it is rebuilt from storage (tombstones found by length + content)
        std::fs::remove_file(format!("{}.mvcc-index",path.display())).unwrap();
        let db=MvccDatabase::open(&path,32).unwrap();
        assert_eq!(db.get_at(rev_one,"a").unwrap().unwrap().payload,b"a1");
        assert_eq!(db.get_at(rev_one,"b").unwrap().unwrap().payload,b"b1");
        assert_eq!(db.get_at(rev_two,"a").unwrap().unwrap().payload,b"a2");
        assert!(db.get_at(rev_two,"b").unwrap().is_none());
        assert_eq!(db.live_document_count(),1);
        assert_eq!(db.scan_at(rev_one).unwrap().len(),2);
        drop(db);
        cleanup(&path);
    }

    #[test]
    fn concurrent_mvcc_writers_retry_revision_conflicts() {
        let path=path();
        let db=MvccDatabase::open(&path,128).unwrap();
        let mut joins=Vec::new();
        for worker in 0..8 {
            let client=db.clone();
            joins.push(std::thread::spawn(move || {
                for n in 0..20 {
                    client.put(format!("w{worker}-{n}"),b"v".to_vec()).unwrap();
                }
            }));
        }
        for join in joins { join.join().unwrap(); }
        assert_eq!(db.scan().unwrap().len(),160);
        drop(db); cleanup(&path);
    }



    /// Deterministic regression: if the derived paged sidecar cannot accept a
    /// commit (here it is artificially ahead of the WAL), it must be deactivated
    /// so reads fall back to the authoritative directory. Previously the append
    /// error was ignored and the stale sidecar kept serving scans that missed
    /// committed documents.
    #[test]
    fn failed_sidecar_append_deactivates_paged_index_instead_of_hiding_documents() {
        let path = path();
        let db = MvccDatabase::open(&path, 32).unwrap();
        db.put("a", b"1".to_vec()).unwrap();
        let handle = db.paged_index.read().unwrap().clone().expect("paged index active after open");
        {
            let paged = handle.lock().unwrap();
            let ahead = paged.effective_revision().unwrap() + 1_000;
            paged.append_changes(ahead, &[]).unwrap();
        }
        db.put("b", b"2".to_vec()).unwrap();
        assert!(db.paged_index.read().unwrap().is_none(), "stale sidecar must be deactivated");
        let docs = db.scan().unwrap();
        assert_eq!(docs.len(), 2);
        assert!(db.get("b").unwrap().is_some());
        drop(handle);
        drop(db);
        let _ = std::fs::remove_file(format!("{}.mvcc-paged", path.display()));
        let _ = std::fs::remove_file(format!("{}.mvcc-paged.delta", path.display()));
        cleanup(&path);
    }

    /// Regression: commits that raced past each other used to reach the paged
    /// sidecar out of order; `append_changes` rejected the earlier revision and
    /// the error was ignored, so `scan()` silently missed committed documents.
    #[test]
    fn concurrent_commits_keep_paged_sidecar_complete_across_reopen() {
        let path = path();
        let expected = 12 * 40;
        {
            let db = MvccDatabase::open(&path, 128).unwrap();
            let mut joins = Vec::new();
            for worker in 0..12 {
                let client = db.clone();
                joins.push(std::thread::spawn(move || {
                    for n in 0..40 {
                        client.put(format!("w{worker:02}-{n:02}"), b"v".to_vec()).unwrap();
                    }
                }));
            }
            for join in joins { join.join().unwrap(); }
            assert_eq!(db.scan().unwrap().len(), expected);
            assert_eq!(db.scan_at(db.snapshot().unwrap()).unwrap().len(), expected);
            for worker in 0..12 {
                for n in 0..40 {
                    assert!(db.get(&format!("w{worker:02}-{n:02}")).unwrap().is_some());
                }
            }
        }
        // The durable sidecar must also be complete after a restart.
        let reopened = MvccDatabase::open(&path, 128).unwrap();
        assert_eq!(reopened.scan().unwrap().len(), expected);
        drop(reopened);
        let _ = std::fs::remove_file(format!("{}.mvcc-paged", path.display()));
        let _ = std::fs::remove_file(format!("{}.mvcc-paged.delta", path.display()));
        cleanup(&path);
    }

    #[test]
    fn paged_index_checkpoint_serves_historical_reads_and_rejects_newer_snapshot() {
        let path = path();
        let paged_path = PathBuf::from(format!("{}.mvcc-paged", path.display()));
        let db = MvccDatabase::open(&path, 32).unwrap();
        db.put("customer/42", b"v1".to_vec()).unwrap();
        let first = db.snapshot().unwrap();
        db.put("customer/42", b"v2".to_vec()).unwrap();
        let disk = db.checkpoint_paged_version_index(&paged_path, 4).unwrap();
        assert_eq!(disk.source_revision(), Some(db.snapshot().unwrap().revision));
        assert_eq!(db.get_at_paged(first, "customer/42", &disk).unwrap().unwrap().payload, b"v1");
        let current = db.snapshot().unwrap();
        assert_eq!(db.get_at_paged(current, "customer/42", &disk).unwrap().unwrap().payload, b"v2");
        db.delete("customer/42").unwrap();
        let newer = db.snapshot().unwrap();
        assert!(db.get_at_paged(newer, "customer/42", &disk).is_err());
        drop(disk);
        drop(db);
        let _ = std::fs::remove_file(&paged_path);
        cleanup(&path);
    }



    #[test]
    fn paged_index_delta_journal_replays_and_compacts() {
        let path = path();
        let paged_path = PathBuf::from(format!("{}.mvcc-paged", path.display()));
        let first;
        {
            let db = MvccDatabase::open(&path, 32).unwrap();
            db.put("account/1", b"one".to_vec()).unwrap();
            let disk = db.checkpoint_paged_version_index(&paged_path, 8).unwrap();
            first = db.snapshot().unwrap();
            db.put("account/1", b"two".to_vec()).unwrap();
            db.put("account/2", b"new".to_vec()).unwrap();
            // Simulate a process stopping after WAL commits but before the
            // derived paged index is synchronized.
            drop(disk);
        }
        let db = MvccDatabase::open(&path, 32).unwrap();
        let reopened = crate::DiskMvccIndex::open_with_journal(&paged_path, 8).unwrap();
        let latest = db.snapshot().unwrap();
        // Since 3.3.0, `open` recovers and synchronizes the paged sidecar
        // automatically, so the reopened index is already current.
        assert_eq!(reopened.effective_revision(), Some(latest.revision));
        assert!(latest.revision > first.revision);
        db.sync_paged_version_index(&reopened).unwrap();
        assert_eq!(reopened.effective_revision(), Some(latest.revision));
        assert_eq!(db.get_at_paged(latest, "account/1", &reopened).unwrap().unwrap().payload, b"two");
        assert_eq!(db.get_at_paged(first, "account/1", &reopened).unwrap().unwrap().payload, b"one");
        assert_eq!(reopened.get_visible("account/2", latest.revision).unwrap().unwrap().state, crate::DiskVersionState::Live);
        let compacted = reopened.compact().unwrap();
        assert_eq!(compacted.effective_revision(), Some(latest.revision));
        // account/1 was last written by the commit right after `first`;
        // account/2 was written afterwards, so `latest` is a later revision.
        assert_eq!(compacted.get_visible("account/1", latest.revision).unwrap().unwrap().revision, first.revision + 1);
        drop(compacted);
        drop(db);
        let _ = std::fs::remove_file(format!("{}.delta", paged_path.display()));
        let _ = std::fs::remove_file(&paged_path);
        cleanup(&path);
    }



    #[test]
    fn physical_vacuum_respects_snapshot_lease_and_preserves_anchor() {
        let path = path();
        let db = MvccDatabase::open(&path, 64).unwrap();
        db.put("customer/1", b"v1".to_vec()).unwrap();
        db.put("customer/1", b"v2".to_vec()).unwrap();
        let lease = db.lease_snapshot().unwrap();
        let pinned = lease.snapshot();
        db.put("customer/1", b"v3".to_vec()).unwrap();

        let report = db.vacuum(db.snapshot().unwrap().revision).unwrap();
        assert_eq!(report.safe_floor, pinned.revision);
        assert_eq!(report.removed_versions, 1);
        assert_eq!(db.get_at(pinned, "customer/1").unwrap().unwrap().payload, b"v2");
        assert_eq!(db.get("customer/1").unwrap().unwrap().payload, b"v3");

        drop(lease);
        let latest = db.snapshot().unwrap();
        let report = db.vacuum(latest.revision).unwrap();
        assert_eq!(report.removed_versions, 1);
        assert!(report.storage_compacted);
        assert_eq!(db.get("customer/1").unwrap().unwrap().payload, b"v3");
        assert_eq!(db.version_index_stats(), (1, 1));
        drop(db);
        cleanup(&path);
    }

    #[test]
    fn active_paged_index_is_disabled_after_physical_vacuum() {
        let path = path();
        let paged_path = PathBuf::from(format!("{}.vacuum-paged", path.display()));
        let db = MvccDatabase::open(&path, 32).unwrap();
        db.put("doc", b"old".to_vec()).unwrap();
        db.put("doc", b"new".to_vec()).unwrap();
        db.enable_paged_version_index(&paged_path, 4).unwrap();
        let current = db.snapshot().unwrap();
        let report = db.vacuum(current.revision).unwrap();
        assert_eq!(report.removed_versions, 1);
        assert!(report.storage_compacted);
        assert_eq!(db.get("doc").unwrap().unwrap().payload, b"new");
        drop(db);
        let _ = std::fs::remove_file(format!("{}.delta", paged_path.display()));
        let _ = std::fs::remove_file(&paged_path);
        cleanup(&path);
    }



    #[test]
    fn paged_index_drives_historical_scans_when_active() {
        let path = path();
        let paged_path = PathBuf::from(format!("{}.scan-paged", path.display()));
        let db = MvccDatabase::open(&path, 32).unwrap();
        db.put("a", b"a1".to_vec()).unwrap();
        db.put("b", b"b1".to_vec()).unwrap();
        let old = db.snapshot().unwrap();
        db.put("a", b"a2".to_vec()).unwrap();
        db.delete("b").unwrap();
        db.enable_paged_version_index(&paged_path, 2).unwrap();
        assert_eq!(db.ids_at(old).unwrap(), vec!["a".to_string(), "b".to_string()]);
        assert_eq!(db.scan_at(old).unwrap().len(), 2);
        assert_eq!(db.ids_at(db.snapshot().unwrap()).unwrap(), vec!["a".to_string()]);
        drop(db);
        let _ = std::fs::remove_file(format!("{}.delta", paged_path.display()));
        let _ = std::fs::remove_file(&paged_path);
        cleanup(&path);
    }

    #[test]
    fn paged_index_is_automatically_recovered_and_used_after_reopen() {
        let path = path();
        let paged_path = PathBuf::from(format!("{}.mvcc-paged", path.display()));
        {
            let db = MvccDatabase::open(&path, 32).unwrap();
            db.put("durable/a", b"one".to_vec()).unwrap();
            db.put("durable/a", b"two".to_vec()).unwrap();
            assert!(paged_path.exists());
            assert!(db.paged_index.read().unwrap().is_some());
        }
        let reopened = MvccDatabase::open(&path, 32).unwrap();
        assert!(reopened.paged_index.read().unwrap().is_some());
        assert_eq!(reopened.get("durable/a").unwrap().unwrap().payload, b"two");
        assert_eq!(reopened.ids_at(reopened.snapshot().unwrap()).unwrap(), vec!["durable/a".to_string()]);
        drop(reopened);
        let _ = std::fs::remove_file(format!("{}.delta", paged_path.display()));
        let _ = std::fs::remove_file(&paged_path);
        cleanup(&path);
    }

    #[test]
    fn corrupt_paged_checkpoint_is_rebuilt_from_wal_on_open() {
        let path = path();
        let paged_path = PathBuf::from(format!("{}.mvcc-paged", path.display()));
        {
            let db = MvccDatabase::open(&path, 32).unwrap();
            db.put("recovery/a", b"payload".to_vec()).unwrap();
        }
        std::fs::write(&paged_path, b"corrupt-index").unwrap();
        let reopened = MvccDatabase::open(&path, 32).unwrap();
        assert_eq!(reopened.get("recovery/a").unwrap().unwrap().payload, b"payload");
        assert!(reopened.paged_index.read().unwrap().is_some());
        drop(reopened);
        let _ = std::fs::remove_file(format!("{}.delta", paged_path.display()));
        let _ = std::fs::remove_file(&paged_path);
        cleanup(&path);
    }

    #[test]
    fn physical_vacuum_survives_reopen_and_rebuilds_index() {
        let path = path();
        {
            let db = MvccDatabase::open(&path, 32).unwrap();
            db.put("a", b"one".to_vec()).unwrap();
            db.put("a", b"two".to_vec()).unwrap();
            let current = db.snapshot().unwrap();
            let report = db.vacuum(current.revision).unwrap();
            assert_eq!(report.removed_versions, 1);
            assert!(report.storage_compacted);
        }
        let reopened = MvccDatabase::open(&path, 32).unwrap();
        assert_eq!(reopened.get("a").unwrap().unwrap().payload, b"two");
        assert_eq!(reopened.version_index_stats(), (1, 1));
        drop(reopened);
        cleanup(&path);
    }



    #[test]
    fn mvcc_transaction_automatically_pins_its_snapshot_for_vacuum() {
        let path = path();
        let db = MvccDatabase::open(&path, 32).unwrap();
        db.put("tx-doc", b"one".to_vec()).unwrap();
        db.put("tx-doc", b"two".to_vec()).unwrap();
        let snapshot = db.snapshot().unwrap();
        let tx = db.begin_at(snapshot).unwrap();
        db.put("tx-doc", b"three".to_vec()).unwrap();

        let report = db.vacuum(db.snapshot().unwrap().revision).unwrap();
        assert_eq!(report.safe_floor, snapshot.revision);
        assert_eq!(report.removed_versions, 1);
        assert_eq!(tx.get("tx-doc").unwrap().unwrap().payload, b"two");
        drop(tx);

        let latest = db.snapshot().unwrap();
        let report = db.vacuum(latest.revision).unwrap();
        assert_eq!(report.removed_versions, 1);
        assert!(report.storage_compacted);
        drop(db);
        cleanup(&path);
    }


    #[test]
    fn snapshot_leases_bound_vacuum_planning_and_release_on_drop() {
        let path = path();
        let db = MvccDatabase::open(&path, 32).unwrap();
        db.put("customer/1", b"v1".to_vec()).unwrap();
        db.put("customer/1", b"v2".to_vec()).unwrap();
        let lease = db.lease_snapshot().unwrap();
        let pinned_revision = lease.snapshot().revision;
        db.put("customer/1", b"v3".to_vec()).unwrap();

        let blocked = db.plan_vacuum(db.snapshot().unwrap().revision).unwrap();
        assert_eq!(blocked.oldest_active_snapshot, Some(pinned_revision));
        assert_eq!(blocked.safe_floor, pinned_revision);
        assert_eq!(blocked.removable_versions, vec![("customer/1".to_string(), 1)]);

        drop(lease);
        let released = db.plan_vacuum(db.snapshot().unwrap().revision).unwrap();
        assert_eq!(released.oldest_active_snapshot, None);
        assert_eq!(released.removable_versions, vec![
            ("customer/1".to_string(), 1),
            ("customer/1".to_string(), 2),
        ]);
        drop(db);
        cleanup(&path);
    }

    #[test]
    fn vacuum_planner_rejects_future_floor_and_keeps_anchor_version() {
        let path = path();
        let db = MvccDatabase::open(&path, 32).unwrap();
        db.put("a", b"one".to_vec()).unwrap();
        db.put("a", b"two".to_vec()).unwrap();
        let current = db.snapshot().unwrap().revision;
        assert!(db.plan_vacuum(current + 1).is_err());
        let plan = db.plan_vacuum(current).unwrap();
        assert_eq!(plan.safe_floor, current);
        assert_eq!(plan.removable_versions, vec![("a".to_string(), 1)]);
        drop(db);
        cleanup(&path);
    }


    #[test]
    fn active_paged_index_serves_reads_and_tracks_new_commits() {
        let path = path();
        let paged_path = PathBuf::from(format!("{}.active-paged", path.display()));
        let db = MvccDatabase::open(&path, 32).unwrap();
        db.put("orders/1", b"first".to_vec()).unwrap();
        let activated = db.enable_paged_version_index(&paged_path, 4).unwrap();
        assert_eq!(activated, db.snapshot().unwrap().revision);

        let historical = db.snapshot().unwrap();
        db.put("orders/1", b"second".to_vec()).unwrap();
        db.put("orders/2", b"new".to_vec()).unwrap();
        let latest = db.snapshot().unwrap();
        assert_eq!(db.get_at(historical, "orders/1").unwrap().unwrap().payload, b"first");
        assert_eq!(db.get_at(latest, "orders/1").unwrap().unwrap().payload, b"second");
        assert_eq!(db.get_at(latest, "orders/2").unwrap().unwrap().payload, b"new");
        assert_eq!(db.sync_active_paged_version_index().unwrap(), Some(latest.revision));
        db.disable_paged_version_index();
        assert_eq!(db.get("orders/1").unwrap().unwrap().payload, b"second");
        drop(db);
        let _ = std::fs::remove_file(format!("{}.delta", paged_path.display()));
        let _ = std::fs::remove_file(&paged_path);
        cleanup(&path);
    }


}

use crate::btree::{BTreeError, DiskBTree};
use crate::lock::WriterLock;
use crate::log::{payload_sum, Log, Operation, Recovered};
use crate::meta::{self, DocRef, Place};
use crate::snapshot;
use crate::query::{Expr, PlanNode, Predicate, Query, QueryError, QueryPlan, QueryResult, SortBy, SortDirection};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Stable UTF-8 document identifier.
pub type Id = String;

/// An opaque document stored by IDB. Payload serialization is client-owned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub id: Id,
    pub payload: Vec<u8>,
}

/// A persistent secondary-index entry attached to a document write.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndexEntry {
    pub name: String,
    pub value: String,
}

impl IndexEntry {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self { name: name.into(), value: value.into() }
    }

    /// Build an unambiguous composite key from ordered UTF-8 components.
    pub fn composite<I, S>(name: impl Into<String>, parts: I) -> Self
    where I: IntoIterator<Item = S>, S: AsRef<str> {
        let mut value = String::new();
        for part in parts {
            let part = part.as_ref();
            value.push_str(&part.len().to_string());
            value.push(':');
            value.push_str(part);
        }
        Self { name: name.into(), value }
    }
}

/// Errors returned by the IDB Core API.
#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    InvalidInput(String),
    Corrupt(String),
    Locked(String),
    RevisionConflict { expected: u64, actual: u64 },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "IDB I/O error: {e}"),
            Self::InvalidInput(e) => write!(f, "invalid IDB input: {e}"),
            Self::Corrupt(e) => write!(f, "corrupt IDB store: {e}"),
            Self::Locked(e) => write!(f, "IDB database is locked: {e}"),
            Self::RevisionConflict { expected, actual } => write!(f, "IDB revision conflict: expected {expected}, actual {actual}"),
        }
    }
}
impl std::error::Error for StoreError {}
impl From<std::io::Error> for StoreError {
    fn from(value: std::io::Error) -> Self {
        if value.kind() == std::io::ErrorKind::InvalidData { Self::Corrupt(value.to_string()) }
        else { Self::Io(value) }
    }
}

/// Append-only data file holding checkpointed payloads (`<db>.data.<epoch>`).
struct DataFile {
    reader: Mutex<File>,
    /// Committed length: bytes beyond it are garbage from an interrupted checkpoint.
    len: u64,
}

/// Durable store: write-ahead log + payload data file + in-memory *directory*.
///
/// Memory use is O(documents + index entries), **not** O(payload bytes): the RAM directory keeps, for each
/// document, only where its payload lives (WAL or data file), its length and a checksum. Payloads are read
/// from disk on demand and verified. A `Database` handle is single-writer and must not be shared concurrently.
pub struct Database {
    path: PathBuf,
    file_mode: bool,
    storage_file: PathBuf,
    snapshot_file: PathBuf,
    _writer_lock: WriterLock,
    log: Log,
    documents: BTreeMap<Id, DocRef>,
    indexes: BTreeMap<String, BTreeMap<String, BTreeSet<Id>>>,
    /// Reverse map document -> its index entries, so replacing or deleting a document costs O(its entries)
    /// instead of a scan of every index.
    memberships: BTreeMap<Id, Vec<(String, String)>>,
    log_records: u64,
    wal_reader: Mutex<File>,
    data: Option<DataFile>,
    epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreStats {
    pub documents: usize,
    pub index_names: usize,
    pub index_entries: usize,
    pub log_records: u64,
    /// Sum of the lengths of all live payloads.
    pub live_payload_bytes: u64,
    /// Size of the payload data file (live + overwritten/deleted payloads not yet compacted).
    pub data_file_bytes: u64,
}

impl Database {
    /// Open or create a native `.idb` database file. Unlike `open`, this
    /// strict entry point never falls back to legacy directory mode.
    pub fn open_idb(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        let is_idb = path.extension().and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("idb")).unwrap_or(false);
        if !is_idb {
            return Err(StoreError::InvalidInput(format!(
                "native IDB database filename must end with .idb: {}", path.display()
            )));
        }
        Self::open(path)
    }

    /// Open or create a database. A `.idb` path is a native database file; other paths retain legacy directory mode.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        let file_mode = path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("idb")).unwrap_or(false);
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;
        if !file_mode { std::fs::create_dir_all(&path)?; }
        let storage_file = if file_mode { path.clone() } else { path.join("idb.wal") };
        let snapshot_file = if file_mode { PathBuf::from(format!("{}.snapshot", path.display())) } else { path.join("idb.snapshot") };
        let lock_file = if file_mode { PathBuf::from(format!("{}.lock", path.display())) } else { path.join("idb.writer.lock") };
        let writer_lock = WriterLock::acquire_at(&lock_file).map_err(|e| {
            if e.kind() == std::io::ErrorKind::WouldBlock { StoreError::Locked(e.to_string()) }
            else { StoreError::Io(e) }
        })?;
        let mut base_meta = None;
        let mut legacy = None;
        if snapshot_file.exists() {
            if meta::is_meta(&snapshot_file)? { base_meta = Some(meta::load(&snapshot_file)?); }
            else { legacy = snapshot::load(&snapshot_file)?; }
        }
        let snapshot_base = base_meta.as_ref().map(|m| m.applied_records)
            .or_else(|| legacy.as_ref().map(|s| s.applied_records)).unwrap_or(0);
        let (log, frames, total_records) = Log::open(&storage_file, snapshot_base)?;
        let wal_reader = File::open(&storage_file)?;
        let mut db = Self {
            path,
            file_mode,
            storage_file,
            snapshot_file,
            _writer_lock: writer_lock,
            log,
            documents: BTreeMap::new(),
            indexes: BTreeMap::new(),
            memberships: BTreeMap::new(),
            log_records: total_records,
            wal_reader: Mutex::new(wal_reader),
            data: None,
            epoch: 0,
        };
        if let Some(m) = base_meta {
            db.documents = m.documents;
            db.indexes = m.indexes;
            db.rebuild_memberships();
            db.open_data(m.epoch, m.data_len)?;
        } else if let Some(s) = legacy {
            db.migrate_legacy(s)?;
            db.rebuild_memberships();
        }
        for frame in frames { db.apply(frame); }
        Ok(db)
    }

    fn rebuild_memberships(&mut self) {
        let mut memberships: BTreeMap<Id, Vec<(String, String)>> = BTreeMap::new();
        for (name, values) in &self.indexes {
            for (value, ids) in values {
                for id in ids { memberships.entry(id.clone()).or_default().push((name.clone(), value.clone())); }
            }
        }
        self.memberships = memberships;
    }

    fn data_path(&self, epoch: u64) -> PathBuf {
        if self.file_mode { PathBuf::from(format!("{}.data.{epoch}", self.path.display())) }
        else { self.path.join(format!("idb.data.{epoch}")) }
    }

    /// Remove data files of other epochs (left by an interrupted compaction or a replaced generation).
    fn remove_stale_data_files(&self, keep: u64) {
        let (dir, prefix) = if self.file_mode {
            let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            (self.path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).to_path_buf(), format!("{name}.data."))
        } else { (self.path.clone(), "idb.data.".to_string()) };
        let Ok(entries) = std::fs::read_dir(&dir) else { return; };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(epoch) = name.strip_prefix(&prefix).and_then(|e| e.parse::<u64>().ok()) {
                if epoch != keep { let _ = std::fs::remove_file(entry.path()); }
            }
        }
    }

    fn open_data(&mut self, epoch: u64, data_len: u64) -> Result<(), StoreError> {
        self.epoch = epoch;
        if epoch == 0 {
            if data_len != 0 { return Err(StoreError::Corrupt("snapshot declares data without a data file".into())); }
            self.remove_stale_data_files(0);
            return Ok(());
        }
        let path = self.data_path(epoch);
        let file = OpenOptions::new().read(true).write(true).open(&path)
            .map_err(|e| StoreError::Corrupt(format!("data file {} is unavailable: {e}", path.display())))?;
        let actual = file.metadata()?.len();
        if actual < data_len { return Err(StoreError::Corrupt(format!("data file {} is shorter than the snapshot declares", path.display()))); }
        if actual > data_len { file.set_len(data_len)?; file.sync_all()?; } // garbage from an interrupted checkpoint
        drop(file);
        self.data = Some(DataFile { reader: Mutex::new(File::open(&path)?), len: data_len });
        self.remove_stale_data_files(epoch);
        Ok(())
    }

    /// One-time migration of a pre-2.4 snapshot (payloads inside the snapshot) to data file + metadata snapshot.
    fn migrate_legacy(&mut self, legacy: snapshot::Snapshot) -> Result<(), StoreError> {
        let epoch = 1;
        let path = self.data_path(epoch);
        let mut file = OpenOptions::new().create(true).truncate(true).write(true).open(&path)?;
        let mut refs = BTreeMap::new();
        let mut pos = 0u64;
        {
            let mut out = BufWriter::with_capacity(1 << 20, &mut file);
            for (id, payload) in &legacy.documents {
                out.write_all(payload)?;
                refs.insert(id.clone(), DocRef { place: Place::Data, off: pos, len: payload.len() as u32, sum: payload_sum(payload) });
                pos += payload.len() as u64;
            }
            out.flush()?;
        }
        file.sync_all()?;
        drop(file);
        self.documents = refs;
        self.indexes = legacy.indexes;
        self.epoch = epoch;
        self.data = Some(DataFile { reader: Mutex::new(File::open(&path)?), len: pos });
        self.write_meta(legacy.applied_records)?;
        self.remove_stale_data_files(epoch);
        Ok(())
    }

    fn write_meta(&self, applied_records: u64) -> Result<u64, StoreError> {
        let data_len = self.data.as_ref().map(|d| d.len).unwrap_or(0);
        Ok(meta::write_atomic(&self.snapshot_file, applied_records, self.epoch, data_len, &self.documents, &self.indexes)?)
    }

    /// Read and verify one payload from disk.
    fn read_payload(&self, r: &DocRef) -> Result<Vec<u8>, StoreError> {
        let mut buf = vec![0u8; r.len as usize];
        let file = match r.place {
            Place::Wal => &self.wal_reader,
            Place::Data => &self.data.as_ref().ok_or_else(|| StoreError::Corrupt("payload refers to a missing data file".into()))?.reader,
        };
        {
            let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
            file.seek(SeekFrom::Start(r.off))?;
            file.read_exact(&mut buf).map_err(|e| StoreError::Corrupt(format!("payload at byte {} cannot be read: {e}", r.off)))?;
        }
        if payload_sum(&buf) != r.sum { return Err(StoreError::Corrupt(format!("payload checksum mismatch at byte {}", r.off))); }
        Ok(buf)
    }

    /// Insert or replace a document, without secondary-index entries.
    pub fn put(&mut self, id: impl Into<String>, payload: impl Into<Vec<u8>>) -> Result<(), StoreError> {
        self.put_indexed(id, payload, &[])
    }

    /// Insert or replace a document and atomically append its index metadata
    /// in the same log frame. Existing index memberships for this ID are replaced.
    pub fn put_indexed(
        &mut self,
        id: impl Into<String>,
        payload: impl Into<Vec<u8>>,
        indexes: &[IndexEntry],
    ) -> Result<(), StoreError> {
        let id = id.into();
        let payload = payload.into();
        validate_id(&id)?;
        let mut unique = BTreeSet::new();
        for entry in indexes {
            if entry.name.is_empty() || entry.value.is_empty() {
                return Err(StoreError::InvalidInput("index name and value must not be empty".into()));
            }
            unique.insert((entry.name.clone(), entry.value.clone()));
        }
        let indexes: Vec<(String, String)> = unique.into_iter().collect();
        let operation = Operation::Put { id, payload, indexes };
        let recovered = self.log.append(&operation)?;
        self.apply(recovered);
        self.log_records += 1;
        Ok(())
    }

    /// Monotonic store revision (number of durable WAL records applied).
    /// Use it as an optimistic concurrency token for read-modify-write workflows.
    pub fn revision(&self) -> u64 { self.log_records }

    /// Insert or replace a document only if the observed store revision is current.
    pub fn put_if_revision(
        &mut self,
        expected_revision: u64,
        id: impl Into<String>,
        payload: impl Into<Vec<u8>>,
        indexes: &[IndexEntry],
    ) -> Result<(), StoreError> {
        self.check_revision(expected_revision)?;
        self.put_indexed(id, payload, indexes)
    }

    /// Delete a document only if the observed store revision is current.
    pub fn delete_if_revision(&mut self, expected_revision: u64, id: &str) -> Result<bool, StoreError> {
        self.check_revision(expected_revision)?;
        self.delete(id)
    }

    fn check_revision(&self, expected: u64) -> Result<(), StoreError> {
        if expected != self.log_records {
            return Err(StoreError::RevisionConflict { expected, actual: self.log_records });
        }
        Ok(())
    }

    /// Retrieve one document by its exact identifier, reading its payload from disk.
    pub fn try_get(&self, id: &str) -> Result<Option<Document>, StoreError> {
        match self.documents.get(id) {
            Some(r) => Ok(Some(Document { id: id.to_owned(), payload: self.read_payload(r)? })),
            None => Ok(None),
        }
    }

    /// Like [`Database::try_get`] but panics if the payload cannot be read or fails its checksum.
    /// Prefer `try_get` in code that must survive a damaged disk.
    pub fn get(&self, id: &str) -> Option<Document> {
        self.try_get(id).unwrap_or_else(|e| panic!("IDB could not read document '{id}': {e}"))
    }

    /// Whether a document exists (no disk access).
    pub fn contains(&self, id: &str) -> bool { self.documents.contains_key(id) }

    /// Number of documents (no disk access).
    pub fn len(&self) -> usize { self.documents.len() }
    pub fn is_empty(&self) -> bool { self.documents.is_empty() }

    /// Document ids with their payload length, in id order, without reading any payload.
    pub fn entries(&self) -> Vec<(Id, u32)> {
        self.documents.iter().map(|(id, r)| (id.clone(), r.len)).collect()
    }

    /// Delete a document. Returns `true` only when it existed.
    pub fn delete(&mut self, id: &str) -> Result<bool, StoreError> {
        validate_id(id)?;
        if !self.documents.contains_key(id) { return Ok(false); }
        let operation = Operation::Delete { id: id.to_owned() };
        let recovered = self.log.append(&operation)?;
        self.apply(recovered);
        self.log_records += 1;
        Ok(true)
    }

    /// Visit every document in id order, one payload in memory at a time. Stop early by returning `false`.
    pub fn for_each(&self, mut visit: impl FnMut(&str, Vec<u8>) -> bool) -> Result<(), StoreError> {
        for (id, r) in &self.documents {
            if !visit(id, self.read_payload(r)?) { break; }
        }
        Ok(())
    }

    /// All documents in id order, **loaded into memory**: use [`Database::for_each`] for large stores.
    pub fn try_scan(&self) -> Result<Vec<Document>, StoreError> {
        let mut out = Vec::with_capacity(self.documents.len());
        for (id, r) in &self.documents { out.push(Document { id: id.clone(), payload: self.read_payload(r)? }); }
        Ok(out)
    }

    /// Like [`Database::try_scan`] but panics on a read failure.
    pub fn scan(&self) -> Vec<Document> {
        self.try_scan().unwrap_or_else(|e| panic!("IDB could not scan documents: {e}"))
    }

    /// Find document IDs matching an exact secondary-index name and value.
    pub fn find_by_index(&self, name: &str, value: &str) -> Vec<Id> {
        self.indexes.get(name)
            .and_then(|values| values.get(value))
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Find IDs whose indexed value begins with `prefix`, in index-value order.
    /// The ordered in-memory index is traversed from the prefix lower bound.
    pub fn find_by_index_prefix(&self, name: &str, prefix: &str) -> Vec<Id> {
        use std::ops::Bound::{Included, Unbounded};
        let Some(values) = self.indexes.get(name) else { return Vec::new(); };
        values.range((Included(prefix.to_owned()), Unbounded))
            .take_while(|(value, _)| value.starts_with(prefix))
            .flat_map(|(_, ids)| ids.iter().cloned())
            .collect()
    }

    /// Find IDs whose indexed value is within the optional inclusive bounds.
    /// Results are ordered by indexed value, then document ID.
    pub fn find_by_index_range(
        &self,
        name: &str,
        lower_inclusive: Option<&str>,
        upper_inclusive: Option<&str>,
    ) -> Vec<Id> {
        use std::ops::Bound::{Included, Unbounded};
        let Some(values) = self.indexes.get(name) else { return Vec::new(); };
        let lower = lower_inclusive.map(|v| Included(v.to_owned())).unwrap_or(Unbounded);
        let upper = upper_inclusive.map(|v| Included(v.to_owned())).unwrap_or(Unbounded);
        if let (Some(a), Some(b)) = (lower_inclusive, upper_inclusive) {
            if a > b { return Vec::new(); }
        }
        values.range((lower, upper))
            .flat_map(|(_, ids)| ids.iter().cloned())
            .collect()
    }

    /// Execute an IDB-native query. Predicates are combined with AND semantics.
    /// Index predicates are evaluated against persistent secondary-index metadata;
    /// document payloads remain opaque to IDB.
    pub fn query(&self, query: &Query) -> Result<QueryResult, QueryError> {
        let (candidate_ids, used_indexes, tree) = self.query_candidates(query)?;
        let candidate_documents = candidate_ids.len();
        let mut matched: Vec<Id> = candidate_ids.into_iter()
            .filter(|id| query.predicates.iter().all(|predicate| self.matches_predicate(id, predicate))
                && query.expression.as_ref().map(|expr| self.matches_expr(id, expr)).unwrap_or(true))
            .collect();
        let matched_documents = matched.len();

        match &query.sort {
            None | Some(crate::query::SortSpec { by: SortBy::Id, direction: SortDirection::Asc }) => {
                matched.sort();
            }
            Some(crate::query::SortSpec { by: SortBy::Id, direction: SortDirection::Desc }) => {
                matched.sort_by(|a, b| b.cmp(a));
            }
            Some(crate::query::SortSpec { by: SortBy::IndexValue(name), direction }) => {
                matched.sort_by(|a, b| {
                    let av = self.index_value_for_id(name, a);
                    let bv = self.index_value_for_id(name, b);
                    let order = av.cmp(&bv).then_with(|| a.cmp(b));
                    if *direction == SortDirection::Desc { order.reverse() } else { order }
                });
            }
        }

        let start = query.offset.min(matched.len());
        let end = query.limit.map(|limit| start.saturating_add(limit).min(matched.len())).unwrap_or(matched.len());
        let selected = &matched[start..end];
        let mut documents = Vec::with_capacity(selected.len());
        for id in selected {
            if let Some(document) = self.try_get(id).map_err(|e| QueryError(e.to_string()))? { documents.push(document); }
        }
        let strategy = match &tree { PlanNode::FullScan { .. } => "full-scan", PlanNode::IndexLookup { .. } => "index-lookup", PlanNode::Intersect { .. } => "index-intersection", PlanNode::Union { .. } => "index-union", PlanNode::Complement { .. } => "index-complement" }.to_string();
        let plan = QueryPlan {
            strategy,
            estimated_candidates: candidate_documents,
            tree,
            used_indexes,
            candidate_documents,
            matched_documents,
            returned_documents: documents.len(),
            offset: query.offset,
            limit: query.limit,
            sort: query.sort.clone(),
        };
        Ok(QueryResult { documents, plan })
    }

    /// Produce the same deterministic plan and counters as execution without returning payloads.
    pub fn explain_query(&self, query: &Query) -> Result<QueryPlan, QueryError> {
        let result = self.query(query)?;
        Ok(result.plan)
    }

    fn query_candidates(&self, query: &Query) -> Result<(BTreeSet<Id>, Vec<String>, PlanNode), QueryError> {
        for predicate in &query.predicates {
            if predicate.index_name().trim().is_empty() { return Err(QueryError("index name must not be empty".into())); }
        }
        let mut used = BTreeSet::new();
        let mut sets: Vec<(BTreeSet<Id>, PlanNode)> = Vec::new();
        for predicate in &query.predicates {
            used.insert(predicate.index_name().to_owned());
            let set = self.candidate_set(predicate);
            let node = PlanNode::IndexLookup { index: predicate.index_name().to_owned(), estimated_documents: set.len() };
            sets.push((set, node));
        }
        if let Some(expr) = &query.expression {
            let (set, node, indexes) = self.expr_candidates(expr)?;
            used.extend(indexes);
            sets.push((set, node));
        }
        if sets.is_empty() {
            let all: BTreeSet<_> = self.documents.keys().cloned().collect();
            let count = all.len();
            return Ok((all, Vec::new(), PlanNode::FullScan { estimated_documents: count }));
        }
        sets.sort_by_key(|(set, _)| set.len());
        let (mut candidates, first_node) = sets.remove(0);
        let mut nodes = vec![first_node];
        for (set, node) in sets { candidates.retain(|id| set.contains(id)); nodes.push(node); }
        let tree = if nodes.len() == 1 { nodes.remove(0) } else { PlanNode::Intersect { children: nodes, estimated_documents: candidates.len() } };
        Ok((candidates, used.into_iter().collect(), tree))
    }

    fn expr_candidates(&self, expr: &Expr) -> Result<(BTreeSet<Id>, PlanNode, BTreeSet<String>), QueryError> {
        match expr {
            Expr::Predicate(predicate) => {
                if predicate.index_name().trim().is_empty() { return Err(QueryError("index name must not be empty".into())); }
                let set = self.candidate_set(predicate);
                let mut used = BTreeSet::new(); used.insert(predicate.index_name().to_owned());
                let node = PlanNode::IndexLookup { index: predicate.index_name().to_owned(), estimated_documents: set.len() };
                Ok((set, node, used))
            }
            Expr::And(children) => {
                if children.is_empty() { let all: BTreeSet<_> = self.documents.keys().cloned().collect(); let n=all.len(); return Ok((all, PlanNode::FullScan { estimated_documents:n }, BTreeSet::new())); }
                let mut parts = Vec::new(); let mut used = BTreeSet::new();
                for child in children { let (set,node,indexes)=self.expr_candidates(child)?; used.extend(indexes); parts.push((set,node)); }
                parts.sort_by_key(|(set,_)| set.len());
                let (mut result, first)=parts.remove(0); let mut nodes=vec![first];
                for (set,node) in parts { result.retain(|id| set.contains(id)); nodes.push(node); }
                let n=result.len(); Ok((result, PlanNode::Intersect { children:nodes, estimated_documents:n }, used))
            }
            Expr::Or(children) => {
                let mut result = BTreeSet::new(); let mut nodes=Vec::new(); let mut used=BTreeSet::new();
                for child in children { let (set,node,indexes)=self.expr_candidates(child)?; result.extend(set); nodes.push(node); used.extend(indexes); }
                let n=result.len(); Ok((result, PlanNode::Union { children:nodes, estimated_documents:n }, used))
            }
            Expr::Not(child) => {
                let (excluded,node,used)=self.expr_candidates(child)?;
                let mut result: BTreeSet<_> = self.documents.keys().cloned().collect();
                result.retain(|id| !excluded.contains(id)); let n=result.len();
                Ok((result, PlanNode::Complement { child:Box::new(node), estimated_documents:n }, used))
            }
        }
    }

    fn matches_expr(&self, id: &str, expr: &Expr) -> bool {
        match expr {
            Expr::Predicate(predicate) => self.matches_predicate(id, predicate),
            Expr::And(children) => children.iter().all(|child| self.matches_expr(id, child)),
            Expr::Or(children) => children.iter().any(|child| self.matches_expr(id, child)),
            Expr::Not(child) => !self.matches_expr(id, child),
        }
    }

    fn candidate_set(&self, predicate: &Predicate) -> BTreeSet<Id> {
        let mut result = BTreeSet::new();
        let Some(values) = self.indexes.get(predicate.index_name()) else {
            if matches!(predicate, Predicate::NotEq { .. }) {
                result.extend(self.documents.keys().cloned());
            }
            return result;
        };
        match predicate {
            Predicate::Eq { value, .. } => {
                if let Some(ids) = values.get(value) { result.extend(ids.iter().cloned()); }
            }
            Predicate::NotEq { value, .. } => {
                result.extend(self.documents.keys().filter(|id| !values.get(value).map(|ids| ids.contains(*id)).unwrap_or(false)).cloned());
            }
            Predicate::In { values: wanted, .. } => {
                for value in wanted { if let Some(ids) = values.get(value) { result.extend(ids.iter().cloned()); } }
            }
            Predicate::Prefix { prefix, .. } => {
                for (value, ids) in values {
                    if value.starts_with(prefix.as_str()) { result.extend(ids.iter().cloned()); }
                }
            }
            Predicate::Exists { .. } => {
                for ids in values.values() { result.extend(ids.iter().cloned()); }
            }
            Predicate::Gt { value, .. } => {
                for (_, ids) in values.range((std::ops::Bound::Excluded(value.clone()), std::ops::Bound::Unbounded)) { result.extend(ids.iter().cloned()); }
            }
            Predicate::Gte { value, .. } => {
                for (_, ids) in values.range((std::ops::Bound::Included(value.clone()), std::ops::Bound::Unbounded)) { result.extend(ids.iter().cloned()); }
            }
            Predicate::Lt { value, .. } => {
                for (_, ids) in values.range(..value.clone()) { result.extend(ids.iter().cloned()); }
            }
            Predicate::Lte { value, .. } => {
                for (_, ids) in values.range(..=value.clone()) { result.extend(ids.iter().cloned()); }
            }
        }
        result
    }

    fn matches_predicate(&self, id: &str, predicate: &Predicate) -> bool {
        let Some(values) = self.indexes.get(predicate.index_name()) else {
            return matches!(predicate, Predicate::NotEq { .. });
        };
        let has = |value: &str| values.get(value).map(|ids| ids.contains(id)).unwrap_or(false);
        match predicate {
            Predicate::Eq { value, .. } => has(value),
            Predicate::NotEq { value, .. } => !has(value),
            Predicate::In { values, .. } => values.iter().any(|value| has(value)),
            Predicate::Prefix { prefix, .. } => values.iter().any(|(value, ids)| value.starts_with(prefix.as_str()) && ids.contains(id)),
            Predicate::Exists { .. } => values.values().any(|ids| ids.contains(id)),
            Predicate::Gt { value, .. } => values.iter().any(|(v, ids)| v.as_str() > value.as_str() && ids.contains(id)),
            Predicate::Gte { value, .. } => values.iter().any(|(v, ids)| v.as_str() >= value.as_str() && ids.contains(id)),
            Predicate::Lt { value, .. } => values.iter().any(|(v, ids)| v.as_str() < value.as_str() && ids.contains(id)),
            Predicate::Lte { value, .. } => values.iter().any(|(v, ids)| v.as_str() <= value.as_str() && ids.contains(id)),
        }
    }

    fn index_value_for_id(&self, name: &str, id: &str) -> Option<String> {
        self.indexes.get(name)?.iter()
            .find_map(|(value, ids)| if ids.contains(id) { Some(value.clone()) } else { None })
    }

    /// Build a disk-resident ordered B-Tree from all current secondary-index memberships.
    ///
    /// The composite key is length-prefixed as (index name, indexed value, document ID),
    /// so components cannot collide through delimiter ambiguity. The returned tree is
    /// an independently persisted index artifact and can be reopened with `DiskBTree`.
    pub fn build_persistent_index(&self, path: impl AsRef<Path>) -> Result<DiskBTree, StoreError> {
        let mut tree = DiskBTree::open(path).map_err(map_btree_error)?;
        let entries = self.indexes.iter().flat_map(|(name, values)| {
            values.iter().flat_map(move |(value, ids)| {
                ids.iter().map(move |id| {
                    let mut key = Vec::new();
                    for part in [name.as_bytes(), value.as_bytes(), id.as_bytes()] {
                        key.extend_from_slice(&(part.len() as u32).to_be_bytes());
                        key.extend_from_slice(part);
                    }
                    (key, id.as_bytes().to_vec())
                })
            })
        }).collect::<Vec<_>>();
        tree.replace_all(entries).map_err(map_btree_error)?;
        Ok(tree)
    }

    /// Query an exported persistent secondary index without loading its complete key/value set.
    /// The index must have been produced by `build_persistent_index` and uses the same composite-key format.
    pub fn find_in_persistent_index(
        path: impl AsRef<Path>, name: &str, value: &str,
    ) -> Result<Vec<Id>, StoreError> {
        if name.is_empty() || value.is_empty() {
            return Err(StoreError::InvalidInput("index name and value must not be empty".into()));
        }
        let tree = DiskBTree::open(path).map_err(map_btree_error)?;
        let mut prefix = Vec::new();
        for part in [name.as_bytes(), value.as_bytes()] {
            let len = u32::try_from(part.len()).map_err(|_| StoreError::InvalidInput("persistent index key component is too large".into()))?;
            prefix.extend_from_slice(&len.to_be_bytes());
            prefix.extend_from_slice(part);
        }
        let mut upper = prefix.clone();
        let mut i = upper.len();
        while i > 0 {
            i -= 1;
            if upper[i] != 0xff { upper[i] += 1; upper.truncate(i + 1); break; }
        }
        let rows_result = if upper == prefix { tree.try_range(Some(&prefix), None) }
            else { tree.try_range(Some(&prefix), Some(&upper)) };
        let rows = rows_result.map_err(map_btree_error)?;
        let mut ids = Vec::new();
        for (key, stored_id) in rows {
            if !key.starts_with(&prefix) { continue; }
            let id = String::from_utf8(stored_id)
                .map_err(|_| StoreError::Corrupt("persistent secondary index contains a non-UTF-8 document id".into()))?;
            ids.push(id);
        }
        Ok(ids)
    }

    /// Return basic store counters.
    pub fn stats(&self) -> StoreStats {
        StoreStats {
            documents: self.documents.len(),
            index_names: self.indexes.len(),
            index_entries: self.indexes.values().map(|values| values.values().map(BTreeSet::len).sum::<usize>()).sum(),
            log_records: self.log_records,
            live_payload_bytes: self.documents.values().map(|r| r.len as u64).sum(),
            data_file_bytes: self.data.as_ref().map(|d| d.len).unwrap_or(0),
        }
    }

    /// Begin an atomic transaction. Changes remain staged until `commit`.
    pub fn transaction(&mut self) -> Transaction<'_> {
        Transaction { database: self, operations: Vec::new(), expected_revision: None }
    }

    /// Begin an atomic transaction that commits only if the database revision
    /// still equals the revision observed by the caller.
    pub fn transaction_if_revision(&mut self, expected_revision: u64) -> Transaction<'_> {
        Transaction {
            database: self,
            operations: Vec::new(),
            expected_revision: Some(expected_revision),
        }
    }

    /// Check that every secondary-index membership references an existing document.
    pub fn integrity_check(&self) -> IntegrityReport {
        let mut rebuilt: BTreeMap<String, BTreeMap<String, BTreeSet<Id>>> = BTreeMap::new();
        // The current document format stores opaque payloads; index metadata is retained
        // in the WAL, so the live index is validated for internal referential consistency.
        let mut dangling = Vec::new();
        for (name, values) in &self.indexes {
            for (value, ids) in values {
                for id in ids {
                    if !self.documents.contains_key(id) { dangling.push(format!("{name}={value} -> {id}")); }
                    rebuilt.entry(name.clone()).or_default().entry(value.clone()).or_default().insert(id.clone());
                }
            }
        }
        IntegrityReport { ok: dangling.is_empty(), checked_documents: self.documents.len(), checked_index_memberships: rebuilt.values().map(|v| v.values().map(BTreeSet::len).sum::<usize>()).sum(), issues: dangling }
    }

    /// Persist a full database snapshot, then rotate the WAL to the snapshot checkpoint.
    /// If the process stops after the snapshot is committed but before WAL rotation,
    /// recovery skips the already-checkpointed legacy WAL records.
    /// Move every payload still in the WAL to the data file, write the metadata snapshot and reset the WAL.
    /// Cost is proportional to the WAL size, not to the database size.
    pub fn checkpoint(&mut self) -> Result<CheckpointReport, StoreError> { self.checkpoint_inner(false) }

    /// Rewrite the data file keeping only live payloads (reclaims space of overwritten and deleted documents),
    /// then checkpoint. Cost is proportional to the live data; memory stays O(one payload).
    pub fn compact(&mut self) -> Result<CheckpointReport, StoreError> { self.checkpoint_inner(true) }

    fn checkpoint_inner(&mut self, rewrite: bool) -> Result<CheckpointReport, StoreError> {
        let wal_bytes_before = std::fs::metadata(&self.storage_file).map(|m| m.len()).unwrap_or(0);
        let applied = self.log_records;
        let to_copy: Vec<Id> = self.documents.iter()
            .filter(|(_, r)| rewrite || r.place == Place::Wal).map(|(id, _)| id.clone()).collect();
        if rewrite || !to_copy.is_empty() {
            let creating = rewrite || self.data.is_none();
            let epoch = if creating { self.epoch + 1 } else { self.epoch };
            let path = self.data_path(epoch);
            let mut file = if creating {
                OpenOptions::new().create(true).truncate(true).write(true).open(&path)?
            } else {
                let f = OpenOptions::new().write(true).open(&path)?;
                f.set_len(self.data.as_ref().map(|d| d.len).unwrap_or(0))?; // drop garbage of an earlier failed attempt
                f
            };
            let mut pos = if creating { 0 } else { self.data.as_ref().map(|d| d.len).unwrap_or(0) };
            file.seek(SeekFrom::Start(pos))?;
            let mut refs = Vec::with_capacity(to_copy.len());
            {
                let mut out = BufWriter::with_capacity(1 << 20, &mut file);
                for id in &to_copy {
                    let r = self.documents[id];
                    out.write_all(&self.read_payload(&r)?)?;
                    refs.push((id.clone(), DocRef { place: Place::Data, off: pos, len: r.len, sum: r.sum }));
                    pos += r.len as u64;
                }
                out.flush()?;
            }
            file.sync_all()?;
            drop(file);
            // The payloads are durable in the data file; switch the directory over (the WAL still holds them too).
            let reader = File::open(&path)?;
            for (id, r) in refs { self.documents.insert(id, r); }
            if creating { self.epoch = epoch; self.data = Some(DataFile { reader: Mutex::new(reader), len: pos }); }
            else if let Some(d) = self.data.as_mut() { d.len = pos; }
        }
        let snapshot_bytes = self.write_meta(applied)?;
        self.log.reset(applied)?;
        self.remove_stale_data_files(self.epoch);
        let wal_bytes_after = std::fs::metadata(&self.storage_file)?.len();
        Ok(CheckpointReport { checkpointed_records: applied, documents: self.documents.len(), snapshot_bytes, wal_bytes_before, wal_bytes_after })
    }

    pub fn verify_snapshot(&self) -> Result<SnapshotReport, StoreError> {
        if !self.snapshot_file.exists() { return Err(StoreError::InvalidInput("no snapshot exists".into())); }
        if meta::is_meta(&self.snapshot_file)? {
            let m = meta::load(&self.snapshot_file)?;
            return Ok(SnapshotReport { applied_records: m.applied_records, documents: m.documents.len(), index_memberships: m.indexes.values().map(|v| v.values().map(BTreeSet::len).sum::<usize>()).sum() });
        }
        let snapshot = snapshot::load(&self.snapshot_file)?.ok_or_else(|| StoreError::InvalidInput("no snapshot exists".into()))?;
        Ok(SnapshotReport { applied_records: snapshot.applied_records, documents: snapshot.documents.len(), index_memberships: snapshot.indexes.values().map(|v| v.values().map(BTreeSet::len).sum::<usize>()).sum() })
    }

    /// Read every payload once and verify its checksum. Returns `(documents, payload bytes)`.
    pub fn verify_payloads(&self) -> Result<(usize, u64), StoreError> {
        let mut bytes = 0u64;
        for r in self.documents.values() { self.read_payload(r)?; bytes += r.len as u64; }
        Ok((self.documents.len(), bytes))
    }

    pub fn path(&self) -> &Path { &self.path }

    fn apply(&mut self, records: Vec<Recovered>) {
        for record in records {
            match record {
                Recovered::Put { id, off, len, sum, indexes } => {
                    self.remove_index_memberships(&id);
                    self.documents.insert(id.clone(), DocRef { place: Place::Wal, off, len, sum });
                    for (name, value) in &indexes {
                        self.indexes.entry(name.clone()).or_default().entry(value.clone()).or_default().insert(id.clone());
                    }
                    if !indexes.is_empty() { self.memberships.insert(id, indexes); }
                }
                Recovered::Delete { id } => {
                    self.documents.remove(&id);
                    self.remove_index_memberships(&id);
                }
            }
        }
    }

    fn remove_index_memberships(&mut self, id: &str) {
        let Some(entries) = self.memberships.remove(id) else { return; };
        for (name, value) in entries {
            let Some(values) = self.indexes.get_mut(&name) else { continue; };
            if let Some(ids) = values.get_mut(&value) {
                ids.remove(id);
                if ids.is_empty() { values.remove(&value); }
            }
            if values.is_empty() { self.indexes.remove(&name); }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointReport {
    pub checkpointed_records: u64,
    pub documents: usize,
    pub snapshot_bytes: u64,
    pub wal_bytes_before: u64,
    pub wal_bytes_after: u64,
}

/// Metadata returned after validating a snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotReport {
    pub applied_records: u64,
    pub documents: usize,
    pub index_memberships: usize,
}

/// Result of an IDB consistency check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrityReport {
    pub ok: bool,
    pub checked_documents: usize,
    pub checked_index_memberships: usize,
    pub issues: Vec<String>,
}

/// A staged atomic batch. Dropping it without commit rolls it back.
pub struct Transaction<'a> {
    database: &'a mut Database,
    operations: Vec<Operation>,
    expected_revision: Option<u64>,
}

impl<'a> Transaction<'a> {
    pub fn put(&mut self, id: impl Into<String>, payload: impl Into<Vec<u8>>) -> Result<(), StoreError> {
        self.put_indexed(id, payload, &[])
    }

    pub fn put_indexed(&mut self, id: impl Into<String>, payload: impl Into<Vec<u8>>, indexes: &[IndexEntry]) -> Result<(), StoreError> {
        let id = id.into();
        validate_id(&id)?;
        let mut unique = BTreeSet::new();
        for entry in indexes {
            if entry.name.is_empty() || entry.value.is_empty() {
                return Err(StoreError::InvalidInput("index name and value must not be empty".into()));
            }
            unique.insert((entry.name.clone(), entry.value.clone()));
        }
        self.operations.push(Operation::Put { id, payload: payload.into(), indexes: unique.into_iter().collect() });
        Ok(())
    }

    pub fn delete(&mut self, id: impl Into<String>) -> Result<(), StoreError> {
        let id = id.into();
        validate_id(&id)?;
        self.operations.push(Operation::Delete { id });
        Ok(())
    }

    /// Durably append the complete batch as one checksummed WAL frame, then apply it.
    pub fn commit(self) -> Result<usize, StoreError> {
        if let Some(expected) = self.expected_revision {
            self.database.check_revision(expected)?;
        }
        if self.operations.is_empty() { return Ok(0); }
        let count = self.operations.len();
        let operation = Operation::Batch(self.operations);
        let recovered = self.database.log.append(&operation)?;
        self.database.apply(recovered);
        self.database.log_records += 1;
        Ok(count)
    }

    pub fn staged_len(&self) -> usize { self.operations.len() }
}

fn map_btree_error(error: BTreeError) -> StoreError {
    StoreError::InvalidInput(error.to_string())
}

fn validate_id(id: &str) -> Result<(), StoreError> {
    if id.trim().is_empty() { return Err(StoreError::InvalidInput("document id must not be empty".into())); }
    if id.len() > 1024 * 1024 { return Err(StoreError::InvalidInput("document id exceeds 1 MiB".into())); }
    Ok(())
}

#[cfg(test)]
mod optimistic_transaction_tests {
    use super::*;

    fn temp_path() -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("iql-idb-optimistic-{stamp}.idb"))
    }

    #[test]
    fn revision_bound_batch_commits_when_revision_is_current() {
        let path = temp_path();
        let mut db = Database::open(&path).unwrap();
        db.put("first", b"1".to_vec()).unwrap();
        let observed = db.revision();
        let mut tx = db.transaction_if_revision(observed);
        tx.put("second", b"2".to_vec()).unwrap();
        tx.put("third", b"3".to_vec()).unwrap();
        assert_eq!(tx.commit().unwrap(), 2);
        assert_eq!(db.revision(), observed + 1);
        assert!(db.get("second").is_some());
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }

    #[test]
    fn stale_revision_rejects_entire_batch_without_partial_write() {
        let path = temp_path();
        let mut db = Database::open(&path).unwrap();
        db.put("first", b"1".to_vec()).unwrap();
        let observed = db.revision();
        db.put("concurrent", b"newer".to_vec()).unwrap();
        let mut tx = db.transaction_if_revision(observed);
        tx.put("second", b"2".to_vec()).unwrap();
        let error = tx.commit().unwrap_err();
        assert!(matches!(error, StoreError::RevisionConflict { expected, actual } if expected == observed && actual == observed + 1));
        assert!(db.get("second").is_none());
        assert!(db.get("concurrent").is_some());
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }
}

#[cfg(test)]
mod ordered_index_tests {
    use super::*;

    fn temp_path() -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("iql-idb-ordered-index-{stamp}.idb"))
    }

    #[test]
    fn prefix_lookup_uses_ordered_index_values() {
        let path = temp_path();
        let mut db = Database::open(&path).unwrap();
        for (id, sku) in [("a", "MED-001"), ("b", "MED-010"), ("c", "SUP-001")] {
            db.put_indexed(id, b"{}".to_vec(), &[IndexEntry::new("sku", sku)]).unwrap();
        }
        assert_eq!(db.find_by_index_prefix("sku", "MED-"), vec!["a".to_string(), "b".to_string()]);
        assert_eq!(db.find_by_index_prefix("sku", "NO-"), Vec::<String>::new());
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }

    #[test]
    fn exports_secondary_index_memberships_to_disk_btree() {
        let path = temp_path();
        let tree_path = PathBuf::from(format!("{}.btree", path.display()));
        let mut db = Database::open(&path).unwrap();
        db.put_indexed("med-1", b"{}".to_vec(), &[IndexEntry::new("sku", "A-001")]).unwrap();
        db.put_indexed("med-2", b"{}".to_vec(), &[IndexEntry::new("sku", "A-002")]).unwrap();
        let tree = db.build_persistent_index(&tree_path).unwrap();
        assert_eq!(tree.len(), 2);
        drop(tree);
        let reopened = DiskBTree::open(&tree_path).unwrap();
        assert_eq!(reopened.len(), 2);
        assert_eq!(Database::find_in_persistent_index(&tree_path, "sku", "A-001").unwrap(), vec!["med-1".to_string()]);
        assert_eq!(Database::find_in_persistent_index(&tree_path, "sku", "A-999").unwrap(), Vec::<String>::new());
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&tree_path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }

    #[test]
    fn inclusive_index_range_is_bounded_and_ordered() {
        let path = temp_path();
        let mut db = Database::open(&path).unwrap();
        for (id, priority) in [("p1", "010"), ("p2", "050"), ("p3", "080"), ("p4", "100")] {
            db.put_indexed(id, b"{}".to_vec(), &[IndexEntry::new("priority", priority)]).unwrap();
        }
        assert_eq!(
            db.find_by_index_range("priority", Some("050"), Some("080")),
            vec!["p2".to_string(), "p3".to_string()]
        );
        assert!(db.find_by_index_range("priority", Some("090"), Some("020")).is_empty());
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }

    #[test]
    fn strict_open_idb_requires_native_extension() {
        let path = std::env::temp_dir().join("wrong_extension.iql");
        assert!(Database::open_idb(&path).is_err());
    }

}

#[cfg(test)]
mod legacy_migration_tests {
    use super::*;

    #[test]
    fn pre_2_4_snapshot_is_migrated_to_the_data_file_and_survives_reopen() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("iql-legacy-migration-{stamp}.idb"));
        let snapshot_file = PathBuf::from(format!("{}.snapshot", path.display()));
        // a snapshot in the old format: payloads inside the snapshot, applied_records = 2
        let mut docs = snapshot::Documents::new();
        docs.insert("old-a".into(), b"payload-a".to_vec());
        docs.insert("old-b".into(), b"payload-b".to_vec());
        let mut idx = snapshot::Indexes::new();
        idx.entry("kind".into()).or_default().entry("legacy".into()).or_default().insert("old-a".into());
        snapshot::write_atomic(&snapshot_file, 2, &docs, &idx).unwrap();
        {
            let mut db = Database::open(&path).unwrap();
            assert_eq!(db.revision(), 2);
            assert_eq!(db.get("old-a").unwrap().payload, b"payload-a");
            assert_eq!(db.find_by_index("kind", "legacy"), vec!["old-a".to_string()]);
            db.put("new", b"fresh".to_vec()).unwrap();
        }
        assert!(meta::is_meta(&snapshot_file).unwrap(), "snapshot must now be in the metadata format");
        let db = Database::open(&path).unwrap();
        assert_eq!(db.revision(), 3);
        assert_eq!(db.get("old-b").unwrap().payload, b"payload-b");
        assert_eq!(db.get("new").unwrap().payload, b"fresh");
        drop(db);
        let dir = path.parent().unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.file_name().to_string_lossy().starts_with(&name) { let _ = std::fs::remove_file(e.path()); }
        }
    }
}

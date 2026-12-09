//! Bounded multi-client writer actor for a single IDB database.
//!
//! Multiple callers may submit writes concurrently. A single owner thread
//! serializes commits to the append-only WAL, preserving a linearizable order
//! and the current single-writer storage invariant.
use crate::{CheckpointReport, Database, Document, IndexEntry, StoreError, StoreStats};
use std::{
    path::Path,
    sync::{mpsc::{self, SyncSender}, Arc},
    thread::{self, JoinHandle},
};

enum Command {
    Put { id: String, payload: Vec<u8>, indexes: Vec<IndexEntry>, reply: mpsc::Sender<Result<u64, StoreError>> },
    Delete { id: String, reply: mpsc::Sender<Result<(bool, u64), StoreError>> },
    Get { id: String, reply: mpsc::Sender<Result<Option<Document>, StoreError>> },
    Entries { reply: mpsc::Sender<Vec<(String, u32)>> },
    Batch { operations: Vec<BatchOperation>, reply: mpsc::Sender<Result<(usize, u64), StoreError>> },
    Stats { reply: mpsc::Sender<StoreStats> },
    Compact { reply: mpsc::Sender<Result<CheckpointReport, StoreError>> },
    Scan { reply: mpsc::Sender<Result<Vec<Document>, StoreError>> },
    BatchIfRevision { expected: u64, operations: Vec<BatchOperation>, reply: mpsc::Sender<Result<(usize, u64), StoreError>> },
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum BatchOperation {
    Put { id: String, payload: Vec<u8>, indexes: Vec<IndexEntry> },
    Delete { id: String },
}

struct Inner {
    sender: SyncSender<Command>,
    worker: Option<JoinHandle<()>>,
}

/// Cloneable handle for concurrent writer clients. All commits are serialized
/// by one bounded actor, so concurrent submissions receive a deterministic WAL
/// order. Queue capacity provides backpressure instead of unbounded memory use.
#[derive(Clone)]
pub struct ConcurrentDatabase {
    inner: Arc<Inner>,
}

impl ConcurrentDatabase {
    /// Open a native `.idb` file, rejecting directory-mode or other extensions.
    pub fn open_idb(path: impl AsRef<Path>, queue_capacity: usize) -> Result<Self, StoreError> {
        if queue_capacity == 0 {
            return Err(StoreError::InvalidInput("writer queue capacity must be positive".into()));
        }
        let database = Database::open_idb(path)?;
        Self::from_database(database, queue_capacity)
    }

    pub fn open(path: impl AsRef<Path>, queue_capacity: usize) -> Result<Self, StoreError> {
        if queue_capacity == 0 {
            return Err(StoreError::InvalidInput("writer queue capacity must be positive".into()));
        }
        let database = Database::open(path)?;
        Self::from_database(database, queue_capacity)
    }

    fn from_database(database: Database, queue_capacity: usize) -> Result<Self, StoreError> {
        if queue_capacity == 0 {
            return Err(StoreError::InvalidInput("writer queue capacity must be positive".into()));
        }
        let (sender, receiver) = mpsc::sync_channel(queue_capacity);
        let worker = thread::Builder::new().name("idb-writer".into()).spawn(move || {
            let mut db = database;
            while let Ok(command) = receiver.recv() {
                match command {
                    Command::Put { id, payload, indexes, reply } => {
                        let result = db.put_indexed(id, payload, &indexes).map(|_| db.revision());
                        let _ = reply.send(result);
                    }
                    Command::Delete { id, reply } => {
                        let result = db.delete(&id).map(|deleted| (deleted, db.revision()));
                        let _ = reply.send(result);
                    }
                    Command::Get { id, reply } => { let _ = reply.send(db.try_get(&id)); }
                    Command::Entries { reply } => { let _ = reply.send(db.entries()); }
                    Command::Batch { operations, reply } => {
                        let result = (|| {
                            let mut tx = db.transaction();
                            for operation in operations {
                                match operation {
                                    BatchOperation::Put { id, payload, indexes } => tx.put_indexed(id, payload, &indexes)?,
                                    BatchOperation::Delete { id } => tx.delete(id)?,
                                }
                            }
                            let count = tx.commit()?;
                            Ok((count, db.revision()))
                        })();
                        let _ = reply.send(result);
                    }
                    Command::Stats { reply } => { let _ = reply.send(db.stats()); }
                    Command::Compact { reply } => { let _ = reply.send(db.compact()); }
                    Command::Scan { reply } => { let _ = reply.send(db.try_scan()); }
                    Command::BatchIfRevision { expected, operations, reply } => {
                        let result = (|| {
                            let mut tx = db.transaction_if_revision(expected);
                            for operation in operations {
                                match operation {
                                    BatchOperation::Put { id, payload, indexes } => tx.put_indexed(id, payload, &indexes)?,
                                    BatchOperation::Delete { id } => tx.delete(id)?,
                                }
                            }
                            let count = tx.commit()?;
                            Ok((count, db.revision()))
                        })();
                        let _ = reply.send(result);
                    }
                    Command::Shutdown => break,
                }
            }
        }).map_err(StoreError::Io)?;
        Ok(Self { inner: Arc::new(Inner { sender, worker: Some(worker) }) })
    }

    pub fn put(&self, id: impl Into<String>, payload: impl Into<Vec<u8>>, indexes: &[IndexEntry]) -> Result<u64, StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::Put { id:id.into(), payload:payload.into(), indexes:indexes.to_vec(), reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))?
    }

    pub fn delete(&self, id: impl Into<String>) -> Result<(bool, u64), StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::Delete { id:id.into(), reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))?
    }

    pub fn get(&self, id: impl Into<String>) -> Result<Option<Document>, StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::Get { id:id.into(), reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))?
    }

    /// Document ids with their payload length (no payload is read), in id order.
    pub fn entries(&self) -> Result<Vec<(String, u32)>, StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::Entries { reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))
    }

    pub fn batch(&self, operations: Vec<BatchOperation>) -> Result<(usize, u64), StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::Batch { operations, reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))?
    }

    pub fn stats(&self) -> Result<StoreStats, StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::Stats { reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))
    }

    /// Compact the WAL and payload data while preserving the current live set.
    pub fn compact(&self) -> Result<CheckpointReport, StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::Compact { reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))?
    }

    /// Read a consistent copy of the current document set through the writer actor (loads every payload).
    pub fn scan(&self) -> Result<Vec<Document>, StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::Scan { reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))?
    }

    /// Atomically commit a batch only if the WAL revision still matches.
    pub fn batch_if_revision(&self, expected: u64, operations: Vec<BatchOperation>) -> Result<(usize, u64), StoreError> {
        let (tx, rx) = mpsc::channel();
        self.inner.sender.send(Command::BatchIfRevision { expected, operations, reply:tx })
            .map_err(|_| StoreError::InvalidInput("IDB writer worker has stopped".into()))?;
        rx.recv().map_err(|_| StoreError::InvalidInput("IDB writer response channel closed".into()))?
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.sender.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, time::{SystemTime, UNIX_EPOCH}};

    fn path() -> PathBuf {
        std::env::temp_dir().join(format!("idb-concurrent-{}.idb",
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()))
    }

    #[test]
    fn concurrent_writer_handles_commit_without_lost_updates() {
        let path = path();
        let db = ConcurrentDatabase::open(&path, 64).unwrap();
        let mut joins = Vec::new();
        for worker in 0..8 {
            let client = db.clone();
            joins.push(std::thread::spawn(move || {
                for n in 0..25 {
                    client.put(format!("{worker}-{n}"), b"value".to_vec(), &[]).unwrap();
                }
            }));
        }
        for join in joins { join.join().unwrap(); }
        assert_eq!(db.stats().unwrap().documents, 200);
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }

    #[test]
    fn batch_is_one_atomic_wal_revision() {
        let path = path();
        let db = ConcurrentDatabase::open(&path, 8).unwrap();
        let (count, revision) = db.batch(vec![
            BatchOperation::Put { id:"a".into(), payload:b"1".to_vec(), indexes:vec![] },
            BatchOperation::Put { id:"b".into(), payload:b"2".to_vec(), indexes:vec![] },
        ]).unwrap();
        assert_eq!(count, 2);
        assert_eq!(revision, 1);
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }

    #[test]
    fn database_writer_lease_excludes_a_second_process_owner() {
        let path = path();
        let first = ConcurrentDatabase::open(&path, 8).unwrap();
        let second = ConcurrentDatabase::open(&path, 8);
        assert!(matches!(second, Err(StoreError::Locked(_))));
        first.put("owner", b"first".to_vec(), &[]).unwrap();
        drop(first);
        let reopened = ConcurrentDatabase::open(&path, 8).unwrap();
        assert_eq!(reopened.get("owner").unwrap().unwrap().payload, b"first");
        drop(reopened);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }



    #[test]
    fn writer_lease_child_process_probe() {
        let Ok(path) = std::env::var("IQL_WRITER_LEASE_PROBE_PATH") else { return; };
        let result = ConcurrentDatabase::open(path, 4);
        assert!(matches!(result, Err(StoreError::Locked(_))));
    }

    #[test]
    fn writer_lease_excludes_a_separate_process() {
        let path = path();
        let owner = ConcurrentDatabase::open(&path, 8).unwrap();
        let executable = std::env::current_exe().unwrap();
        let status = std::process::Command::new(executable)
            .arg("--exact")
            .arg("concurrent::tests::writer_lease_child_process_probe")
            .arg("--nocapture")
            .env("IQL_WRITER_LEASE_PROBE_PATH", &path)
            .status()
            .unwrap();
        assert!(status.success());
        owner.put("owner", b"still-held".to_vec(), &[]).unwrap();
        drop(owner);
        let reopened = ConcurrentDatabase::open(&path, 8).unwrap();
        assert_eq!(reopened.get("owner").unwrap().unwrap().payload, b"still-held");
        drop(reopened);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
        let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    }


}

//! Payloads live on disk, not in RAM: checkpoint, compaction, corruption, crash leftovers.
use idb_core::{Database, IndexEntry, StoreError};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("idb-disk-{label}-{}-{}.idb", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}
fn cleanup(path: &PathBuf) {
    let dir = path.parent().unwrap();
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.file_name().to_string_lossy().starts_with(&name) { let _ = std::fs::remove_file(entry.path()); }
    }
}
fn data_file(path: &PathBuf, epoch: u64) -> PathBuf { PathBuf::from(format!("{}.data.{epoch}", path.display())) }
fn payload(n: usize, byte: u8) -> Vec<u8> { vec![byte; n] }

#[test]
fn checkpoint_moves_payloads_to_the_data_file_and_resets_the_wal() {
    let path = temp("move");
    let mut db = Database::open(&path).unwrap();
    for i in 0..50u8 { db.put_indexed(format!("doc-{i:02}"), payload(10_000, i), &[IndexEntry::new("k", format!("{}", i % 5))]).unwrap(); }
    let report = db.checkpoint().unwrap();
    assert!(report.wal_bytes_after < 100, "wal was {} bytes", report.wal_bytes_after);
    let stats = db.stats();
    assert_eq!(stats.live_payload_bytes, 500_000);
    assert_eq!(stats.data_file_bytes, 500_000);
    assert_eq!(std::fs::metadata(data_file(&path, 1)).unwrap().len(), 500_000);
    for i in 0..50u8 { assert_eq!(db.get(&format!("doc-{i:02}")).unwrap().payload, payload(10_000, i)); }
    drop(db);
    let db = Database::open(&path).unwrap();
    assert_eq!(db.len(), 50);
    assert_eq!(db.get("doc-07").unwrap().payload, payload(10_000, 7));
    assert_eq!(db.find_by_index("k", "2").len(), 10);
    assert_eq!(db.verify_payloads().unwrap(), (50, 500_000));
    drop(db);
    cleanup(&path);
}

#[test]
fn second_checkpoint_appends_only_new_payloads_and_compaction_reclaims_space() {
    let path = temp("append");
    let mut db = Database::open(&path).unwrap();
    for i in 0..20u8 { db.put(format!("d{i:02}"), payload(5_000, i)).unwrap(); }
    db.checkpoint().unwrap();
    assert_eq!(db.stats().data_file_bytes, 100_000);
    // overwrite 10 documents, delete 5, add 5
    for i in 0..10u8 { db.put(format!("d{i:02}"), payload(5_000, 100 + i)).unwrap(); }
    for i in 10..15u8 { db.delete(&format!("d{i:02}")).unwrap(); }
    for i in 20..25u8 { db.put(format!("d{i:02}"), payload(5_000, i)).unwrap(); }
    db.checkpoint().unwrap();
    // appended: 10 overwritten + 5 new = 15 payloads; the old versions stay as garbage
    assert_eq!(db.stats().data_file_bytes, 100_000 + 15 * 5_000);
    assert_eq!(db.stats().live_payload_bytes, 20 * 5_000);
    let report = db.compact().unwrap();
    assert_eq!(report.documents, 20);
    assert_eq!(db.stats().data_file_bytes, 100_000);
    assert!(!data_file(&path, 1).exists(), "old epoch must be removed");
    assert!(data_file(&path, 2).exists());
    assert_eq!(db.get("d03").unwrap().payload, payload(5_000, 103));
    assert!(db.get("d12").is_none());
    assert_eq!(db.get("d22").unwrap().payload, payload(5_000, 22));
    drop(db);
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get("d03").unwrap().payload, payload(5_000, 103));
    assert_eq!(db.verify_payloads().unwrap(), (20, 100_000));
    drop(db);
    cleanup(&path);
}

#[test]
fn flipped_payload_byte_is_detected_on_read_and_by_verify() {
    let path = temp("corrupt");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("a", payload(1000, 7)).unwrap();
        db.put("b", payload(1000, 8)).unwrap();
        db.checkpoint().unwrap();
    }
    let data = data_file(&path, 1);
    let mut bytes = std::fs::read(&data).unwrap();
    bytes[1500] ^= 0x10; // inside "b"
    std::fs::write(&data, bytes).unwrap();
    let db = Database::open(&path).unwrap();
    assert_eq!(db.try_get("a").unwrap().unwrap().payload, payload(1000, 7));
    assert!(matches!(db.try_get("b"), Err(StoreError::Corrupt(_))));
    assert!(matches!(db.verify_payloads(), Err(StoreError::Corrupt(_))));
    drop(db);
    cleanup(&path);
}

#[test]
fn wal_payload_corruption_is_rejected_at_open() {
    let path = temp("wal-corrupt");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("a", payload(1000, 7)).unwrap();
    }
    let mut bytes = std::fs::read(&path).unwrap();
    let n = bytes.len();
    bytes[n - 10] ^= 0x01;
    std::fs::write(&path, bytes).unwrap();
    assert!(Database::open(&path).is_err());
    cleanup(&path);
}

#[test]
fn garbage_after_the_committed_length_and_stale_epochs_are_cleaned_on_open() {
    let path = temp("leftovers");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("a", payload(100, 1)).unwrap();
        db.checkpoint().unwrap();
    }
    // interrupted checkpoint: bytes appended to the data file, and a half-written next-epoch file
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(data_file(&path, 1)).unwrap();
    f.write_all(&payload(777, 9)).unwrap();
    drop(f);
    std::fs::write(data_file(&path, 2), b"half written compaction").unwrap();
    let mut db = Database::open(&path).unwrap();
    assert_eq!(std::fs::metadata(data_file(&path, 1)).unwrap().len(), 100);
    assert!(!data_file(&path, 2).exists());
    assert_eq!(db.get("a").unwrap().payload, payload(100, 1));
    db.put("b", payload(50, 2)).unwrap();
    db.checkpoint().unwrap();
    assert_eq!(db.stats().data_file_bytes, 150);
    drop(db);
    cleanup(&path);
}

#[test]
fn missing_or_short_data_file_is_reported_as_corruption() {
    let path = temp("missing-data");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("a", payload(100, 1)).unwrap();
        db.checkpoint().unwrap();
    }
    std::fs::write(data_file(&path, 1), payload(10, 0)).unwrap();
    assert!(matches!(Database::open(&path), Err(StoreError::Corrupt(_))));
    std::fs::remove_file(data_file(&path, 1)).unwrap();
    assert!(matches!(Database::open(&path), Err(StoreError::Corrupt(_))));
    cleanup(&path);
}

#[test]
fn for_each_streams_in_id_order_and_can_stop_early() {
    let path = temp("stream");
    let mut db = Database::open(&path).unwrap();
    for i in 0..10u8 { db.put(format!("k{i}"), payload(10, i)).unwrap(); }
    db.checkpoint().unwrap();
    db.put("k5", payload(10, 55)).unwrap(); // one payload in the WAL, the rest in the data file
    let mut seen = Vec::new();
    db.for_each(|id, bytes| { seen.push((id.to_string(), bytes[0])); seen.len() < 7 }).unwrap();
    assert_eq!(seen.len(), 7);
    assert_eq!(seen[5], ("k5".to_string(), 55));
    assert_eq!(db.entries().len(), 10);
    drop(db);
    cleanup(&path);
}

#[test]
fn directory_mode_uses_the_same_data_file_layout() {
    let path = std::env::temp_dir().join(format!("idb-disk-dir-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    {
        let mut db = Database::open(&path).unwrap();
        db.put("a", payload(100, 3)).unwrap();
        db.checkpoint().unwrap();
        assert!(path.join("idb.data.1").is_file());
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get("a").unwrap().payload, payload(100, 3));
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn resident_memory_does_not_grow_with_payload_bytes() {
    // Linux only: compares the process RSS before and after holding ~300 MB of payloads in the database.
    fn rss_kb() -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        status.lines().find(|l| l.starts_with("VmRSS:"))?.split_whitespace().nth(1)?.parse().ok()
    }
    let Some(before) = rss_kb() else { return; };
    let path = temp("rss");
    let chunk = vec![0xABu8; 1_000_000];
    {
        let mut db = Database::open(&path).unwrap();
        for batch in 0..3 {
            for i in 0..100 { db.put(format!("doc-{batch}-{i:03}"), chunk.clone()).unwrap(); }
            db.checkpoint().unwrap();
        }
        assert_eq!(db.stats().live_payload_bytes, 300_000_000);
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.len(), 300);
    assert_eq!(db.get("doc-2-050").unwrap().payload.len(), 1_000_000);
    let after = rss_kb().unwrap();
    assert!(after < before + 60_000, "RSS grew from {before} kB to {after} kB while holding 300 MB of payloads");
    drop(db);
    cleanup(&path);
}

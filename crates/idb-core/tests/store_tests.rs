use idb_core::{Database, Expr, IndexEntry, Predicate, Query};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);
fn temp_store(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("idb-core-{label}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}

#[test]
fn create_put_get_and_scan() {
    let path = temp_store("crud");
    let mut db = Database::open(&path).unwrap();
    db.put("intent-1", b"inspect warehouse".to_vec()).unwrap();
    assert_eq!(db.get("intent-1").unwrap().payload, b"inspect warehouse");
    assert_eq!(db.scan().len(), 1);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn index_is_persisted_and_replaced() {
    let path = temp_store("index");
    {
        let mut db = Database::open(&path).unwrap();
        db.put_indexed("a", b"A".to_vec(), &[IndexEntry::new("domain", "robotics")]).unwrap();
        db.put_indexed("a", b"A2".to_vec(), &[IndexEntry::new("domain", "finance")]).unwrap();
        assert!(db.find_by_index("domain", "robotics").is_empty());
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.find_by_index("domain", "finance"), vec!["a".to_string()]);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn delete_is_replayed() {
    let path = temp_store("delete");
    {
        let mut db = Database::open(&path).unwrap();
        db.put_indexed("a", b"payload".to_vec(), &[IndexEntry::new("kind", "task")]).unwrap();
        assert!(db.delete("a").unwrap());
    }
    let db = Database::open(&path).unwrap();
    assert!(db.get("a").is_none());
    assert!(db.find_by_index("kind", "task").is_empty());
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn incomplete_tail_is_discarded_on_reopen() {
    let path = temp_store("tail");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("safe", b"persisted".to_vec()).unwrap();
    }
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().append(true).open(path.join("idb.wal")).unwrap();
    file.write_all(b"IDB1\x10\x00").unwrap();
    drop(file);
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get("safe").unwrap().payload, b"persisted");
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn rejects_empty_ids() {
    let path = temp_store("invalid");
    let mut db = Database::open(&path).unwrap();
    assert!(db.put("  ", b"x".to_vec()).is_err());
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}


#[test]
fn transaction_commits_as_one_durable_batch() {
    let path = temp_store("transaction");
    {
        let mut db = Database::open(&path).unwrap();
        let mut tx = db.transaction();
        tx.put_indexed("a", b"alpha".to_vec(), &[IndexEntry::new("kind", "task")]).unwrap();
        tx.put("b", b"beta".to_vec()).unwrap();
        assert_eq!(tx.staged_len(), 2);
        assert_eq!(tx.commit().unwrap(), 2);
        assert_eq!(db.stats().log_records, 1);
        assert_eq!(db.scan().len(), 2);
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get("a").unwrap().payload, b"alpha");
    assert_eq!(db.get("b").unwrap().payload, b"beta");
    assert_eq!(db.find_by_index("kind", "task"), vec!["a".to_string()]);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn dropping_transaction_rolls_back_staged_changes() {
    let path = temp_store("rollback");
    let mut db = Database::open(&path).unwrap();
    {
        let mut tx = db.transaction();
        tx.put("never", b"committed".to_vec()).unwrap();
    }
    assert!(db.get("never").is_none());
    assert_eq!(db.stats().log_records, 0);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn composite_index_components_are_unambiguous() {
    let path = temp_store("composite");
    let mut db = Database::open(&path).unwrap();
    let first = IndexEntry::composite("tenant_subject", ["ab", "c"]);
    let second = IndexEntry::composite("tenant_subject", ["a", "bc"]);
    assert_ne!(first.value, second.value);
    db.put_indexed("one", b"1".to_vec(), &[first.clone()]).unwrap();
    db.put_indexed("two", b"2".to_vec(), &[second.clone()]).unwrap();
    assert_eq!(db.find_by_index("tenant_subject", &first.value), vec!["one".to_string()]);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn integrity_check_reports_consistent_store() {
    let path = temp_store("integrity");
    let mut db = Database::open(&path).unwrap();
    db.put_indexed("a", b"payload".to_vec(), &[IndexEntry::new("domain", "robotics")]).unwrap();
    let report = db.integrity_check();
    assert!(report.ok);
    assert_eq!(report.checked_documents, 1);
    assert_eq!(report.checked_index_memberships, 1);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}


#[test]
fn checkpoint_compacts_wal_and_recovers_documents_and_indexes() {
    let path = temp_store("checkpoint");
    {
        let mut db = Database::open(&path).unwrap();
        db.put_indexed("robot-1", b"inspection-1".to_vec(), &[IndexEntry::new("tenant", "north"), IndexEntry::new("kind", "robot")]).unwrap();
        db.put("report-1", b"complete".to_vec()).unwrap();
        let report = db.checkpoint().unwrap();
        assert_eq!(report.checkpointed_records, 2);
        assert_eq!(report.documents, 2);
        assert!(report.snapshot_bytes > 24);
        assert!(report.wal_bytes_after < report.wal_bytes_before);
        assert_eq!(db.verify_snapshot().unwrap().documents, 2);
        db.put("after-checkpoint", b"new".to_vec()).unwrap();
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get("robot-1").unwrap().payload, b"inspection-1");
    assert_eq!(db.get("after-checkpoint").unwrap().payload, b"new");
    assert_eq!(db.find_by_index("tenant", "north"), vec!["robot-1".to_string()]);
    assert!(db.integrity_check().ok);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn checkpoint_is_safe_when_legacy_wal_is_still_present() {
    let path = temp_store("checkpoint-legacy-wal");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("a", b"old".to_vec()).unwrap();
        db.put("a", b"new".to_vec()).unwrap();
        // Simulate the crash window after snapshot rename but before WAL rotation:
        // checkpoint creates the snapshot and rotates WAL; restore a copy of the old WAL
        // to emulate that pre-rotation legacy file.
        let old_wal = std::fs::read(path.join("idb.wal")).unwrap();
        db.checkpoint().unwrap();
        std::fs::write(path.join("idb.wal"), old_wal).unwrap();
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get("a").unwrap().payload, b"new");
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn snapshot_checksum_corruption_is_rejected() {
    let path = temp_store("snapshot-corrupt");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("a", b"payload".to_vec()).unwrap();
        db.checkpoint().unwrap();
    }
    let snapshot = path.join("idb.snapshot");
    let mut bytes = std::fs::read(&snapshot).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x55;
    std::fs::write(&snapshot, bytes).unwrap();
    assert!(Database::open(&path).is_err());
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn repeated_checkpoints_and_empty_database_recovery() {
    let path = temp_store("checkpoint-repeat");
    {
        let mut db = Database::open(&path).unwrap();
        db.checkpoint().unwrap();
        db.put("x", b"1".to_vec()).unwrap();
        db.checkpoint().unwrap();
        db.delete("x").unwrap();
        db.checkpoint().unwrap();
    }
    let db = Database::open(&path).unwrap();
    assert!(db.get("x").is_none());
    assert_eq!(db.stats().log_records, 2);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn partial_checkpoint_header_is_rebuilt_from_durable_snapshot() {
    let path = temp_store("partial-checkpoint-header");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("stable", b"snapshot-value".to_vec()).unwrap();
        db.checkpoint().unwrap();
    }
    // Simulate interruption while the new WAL checkpoint header is being written.
    std::fs::write(path.join("idb.wal"), b"IDBW\x01").unwrap();
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get("stable").unwrap().payload, b"snapshot-value");
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn exclusive_writer_lock_prevents_second_open() {
    let path = temp_store("writer-lock");
    let first = Database::open(&path).unwrap();
    let second = Database::open(&path);
    assert!(matches!(second, Err(idb_core::StoreError::Locked(_))));
    drop(first);
    let reopened = Database::open(&path).unwrap();
    drop(reopened);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn optimistic_revision_rejects_stale_write() {
    let path = temp_store("revision");
    let mut db = Database::open(&path).unwrap();
    let observed = db.revision();
    db.put("first", b"one".to_vec()).unwrap();
    let result = db.put_if_revision(observed, "second", b"two".to_vec(), &[]);
    assert!(matches!(result, Err(idb_core::StoreError::RevisionConflict { expected: 0, actual: 1 })));
    assert!(db.get("second").is_none());
    let current = db.revision();
    db.put_if_revision(current, "second", b"two".to_vec(), &[]).unwrap();
    assert_eq!(db.revision(), 2);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn revision_survives_checkpoint_and_reopen() {
    let path = temp_store("revision-checkpoint");
    {
        let mut db = Database::open(&path).unwrap();
        db.put("a", b"1".to_vec()).unwrap();
        db.put("b", b"2".to_vec()).unwrap();
        db.checkpoint().unwrap();
        assert_eq!(db.revision(), 2);
    }
    let mut db = Database::open(&path).unwrap();
    assert_eq!(db.revision(), 2);
    db.put_if_revision(2, "c", b"3".to_vec(), &[]).unwrap();
    assert_eq!(db.revision(), 3);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn native_query_uses_exact_index_and_returns_plan() {
    use idb_core::{Predicate, Query};
    let path = temp_store("query-eq");
    let mut db = Database::open(&path).unwrap();
    db.put_indexed("a", b"opaque-a".to_vec(), &[IndexEntry::new("domain", "robotics")]).unwrap();
    db.put_indexed("b", b"opaque-b".to_vec(), &[IndexEntry::new("domain", "finance")]).unwrap();
    let result = db.query(&Query::new().filter(Predicate::eq("domain", "robotics"))).unwrap();
    assert_eq!(result.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["a"]);
    assert_eq!(result.documents[0].payload, b"opaque-a");
    assert_eq!(result.plan.strategy, "index-lookup");
    assert_eq!(result.plan.candidate_documents, 1);
    assert_eq!(db.explain_query(&Query::new().filter(Predicate::eq("domain", "robotics"))).unwrap().returned_documents, 1);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn native_query_intersects_multiple_indexes() {
    use idb_core::{Predicate, Query};
    let path = temp_store("query-and");
    let mut db = Database::open(&path).unwrap();
    db.put_indexed("a", b"A".to_vec(), &[IndexEntry::new("domain", "robotics"), IndexEntry::new("status", "ready")]).unwrap();
    db.put_indexed("b", b"B".to_vec(), &[IndexEntry::new("domain", "robotics"), IndexEntry::new("status", "busy")]).unwrap();
    db.put_indexed("c", b"C".to_vec(), &[IndexEntry::new("domain", "finance"), IndexEntry::new("status", "ready")]).unwrap();
    let q = Query::new().filter(Predicate::eq("domain", "robotics")).filter(Predicate::eq("status", "ready"));
    let result = db.query(&q).unwrap();
    assert_eq!(result.documents.len(), 1);
    assert_eq!(result.documents[0].id, "a");
    assert_eq!(result.plan.strategy, "index-intersection");
    assert_eq!(result.plan.used_indexes, vec!["domain", "status"]);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn native_query_supports_in_prefix_exists_and_lexical_ranges() {
    use idb_core::{Predicate, Query};
    let path = temp_store("query-ops");
    let mut db = Database::open(&path).unwrap();
    for (id, code) in [("a", "A-100"), ("b", "B-200"), ("c", "C-300")] {
        db.put_indexed(id, id.as_bytes().to_vec(), &[IndexEntry::new("code", code), IndexEntry::new("kind", "item")]).unwrap();
    }
    assert_eq!(db.query(&Query::new().filter(Predicate::one_of("code", ["A-100", "C-300"]))).unwrap().documents.len(), 2);
    assert_eq!(db.query(&Query::new().filter(Predicate::prefix("code", "B-"))).unwrap().documents[0].id, "b");
    assert_eq!(db.query(&Query::new().filter(Predicate::exists("kind"))).unwrap().documents.len(), 3);
    assert_eq!(db.query(&Query::new().filter(Predicate::gt("code", "A-100"))).unwrap().documents.len(), 2);
    assert_eq!(db.query(&Query::new().filter(Predicate::gte("code", "B-200"))).unwrap().documents.len(), 2);
    assert_eq!(db.query(&Query::new().filter(Predicate::lt("code", "C-300"))).unwrap().documents.len(), 2);
    assert_eq!(db.query(&Query::new().filter(Predicate::lte("code", "B-200"))).unwrap().documents.len(), 2);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn native_query_supports_not_equal_and_missing_index_values() {
    use idb_core::{Predicate, Query};
    let path = temp_store("query-not-eq");
    let mut db = Database::open(&path).unwrap();
    db.put_indexed("a", b"A".to_vec(), &[IndexEntry::new("status", "ready")]).unwrap();
    db.put_indexed("b", b"B".to_vec(), &[IndexEntry::new("status", "busy")]).unwrap();
    db.put("c", b"C".to_vec()).unwrap();
    let result = db.query(&Query::new().filter(Predicate::not_eq("status", "ready"))).unwrap();
    assert_eq!(result.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["b", "c"]);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn native_query_sort_offset_and_limit_are_deterministic() {
    use idb_core::{Predicate, Query, SortBy, SortDirection};
    let path = temp_store("query-page");
    let mut db = Database::open(&path).unwrap();
    for id in ["c", "a", "b", "d"] {
        db.put_indexed(id, id.as_bytes().to_vec(), &[IndexEntry::new("group", "all")]).unwrap();
    }
    let q = Query::new()
        .filter(Predicate::eq("group", "all"))
        .sort_by(SortBy::Id, SortDirection::Asc)
        .offset(1)
        .limit(2);
    let result = db.query(&q).unwrap();
    assert_eq!(result.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["b", "c"]);
    assert_eq!(result.plan.matched_documents, 4);
    assert_eq!(result.plan.returned_documents, 2);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn query_without_predicates_is_a_deterministic_full_scan() {
    use idb_core::Query;
    let path = temp_store("query-scan");
    let mut db = Database::open(&path).unwrap();
    db.put("z", b"Z".to_vec()).unwrap();
    db.put("a", b"A".to_vec()).unwrap();
    let result = db.query(&Query::new()).unwrap();
    assert_eq!(result.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["a", "z"]);
    assert_eq!(result.plan.strategy, "full-scan");
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn native_query_sorts_by_index_value_and_validates_index_name() {
    use idb_core::{Predicate, Query, SortBy, SortDirection};
    let path = temp_store("query-sort-index");
    let mut db = Database::open(&path).unwrap();
    db.put_indexed("c", b"C".to_vec(), &[IndexEntry::new("rank", "30")]).unwrap();
    db.put_indexed("a", b"A".to_vec(), &[IndexEntry::new("rank", "10")]).unwrap();
    db.put_indexed("b", b"B".to_vec(), &[IndexEntry::new("rank", "20")]).unwrap();
    let q = Query::new()
        .filter(Predicate::exists("rank"))
        .sort_by(SortBy::IndexValue("rank".into()), SortDirection::Desc);
    let result = db.query(&q).unwrap();
    assert_eq!(result.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["c", "b", "a"]);
    assert!(db.query(&Query::new().filter(Predicate::eq("", "x"))).is_err());
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}


#[test]
fn native_idb_file_persists_and_reopens() {
    let path = std::env::temp_dir().join(format!("idb-native-{}-{}.idb", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    {
        let mut db = Database::open(&path).unwrap();
        db.put_indexed("student-1", b"opaque-student".to_vec(), &[IndexEntry::new("class", "6A")]).unwrap();
        db.checkpoint().unwrap();
        assert!(path.is_file());
        assert!(std::path::PathBuf::from(format!("{}.snapshot", path.display())).is_file());
    }
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get("student-1").unwrap().payload, b"opaque-student");
    drop(db);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
}

#[test]
fn boolean_or_and_not_query_expression() {
    let path = temp_store("boolean-query");
    let mut db = Database::open(&path).unwrap();
    db.put_indexed("a", b"A".to_vec(), &[IndexEntry::new("class", "6A"), IndexEntry::new("status", "active")]).unwrap();
    db.put_indexed("b", b"B".to_vec(), &[IndexEntry::new("class", "6B"), IndexEntry::new("status", "inactive")]).unwrap();
    db.put_indexed("c", b"C".to_vec(), &[IndexEntry::new("class", "6A"), IndexEntry::new("status", "inactive")]).unwrap();
    let expr = Expr::and([
        Expr::or([
            Expr::atom(Predicate::eq("class", "6A")),
            Expr::atom(Predicate::eq("class", "6B")),
        ]),
        Expr::not(Expr::atom(Predicate::eq("status", "inactive"))),
    ]);
    let result = db.query(&Query::new().where_expr(expr)).unwrap();
    assert_eq!(result.documents.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["a"]);
    assert!(matches!(result.plan.tree, idb_core::PlanNode::Intersect { .. }));
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn empty_boolean_expression_semantics_are_defined() {
    let path = temp_store("empty-expr");
    let mut db = Database::open(&path).unwrap();
    db.put("one", b"1".to_vec()).unwrap();
    assert_eq!(db.query(&Query::new().where_expr(Expr::and(Vec::<Expr>::new()))).unwrap().documents.len(), 1);
    assert_eq!(db.query(&Query::new().where_expr(Expr::or(Vec::<Expr>::new()))).unwrap().documents.len(), 0);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

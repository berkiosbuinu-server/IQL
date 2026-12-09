//! Load test: `cargo run --release --example large_store -- <documents> <payload_kib> [checkpoint_every] [unique]`
//! Writes `documents x payload_kib` of data, reopens, reads samples, and prints process RSS (Linux).
use idb_core::{Database, IndexEntry};
use std::time::Instant;

fn rss_mib() -> f64 {
    std::fs::read_to_string("/proc/self/status").ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()))
        .map(|kb| kb / 1024.0).unwrap_or(f64::NAN)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let docs: usize = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(1000);
    let kib: usize = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(100);
    let every: usize = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(500);
    let unique = args.get(4).map_or(false, |v| v == "unique"); // one distinct index value per document
    let path = std::env::temp_dir().join(format!("idb-large-{}.idb", std::process::id()));
    let payload = vec![0x5Au8; kib * 1024];
    println!("start: rss {:.0} MiB", rss_mib());
    let t = Instant::now();
    {
        let mut db = Database::open(&path).unwrap();
        for i in 0..docs {
            db.put_indexed(format!("doc-{i:08}"), payload.clone(), &[IndexEntry::new("bucket", if unique { format!("{i:08}") } else { format!("{:04}", i % 1000) })]).unwrap();
            if (i + 1) % every == 0 { db.checkpoint().unwrap(); }
        }
        db.checkpoint().unwrap();
        let s = db.stats();
        println!("written {} docs, {:.2} GiB live payload, data file {:.2} GiB in {:.1}s, rss {:.0} MiB",
            s.documents, s.live_payload_bytes as f64 / 1073741824.0, s.data_file_bytes as f64 / 1073741824.0, t.elapsed().as_secs_f64(), rss_mib());
    }
    let t = Instant::now();
    let db = Database::open(&path).unwrap();
    println!("reopened in {:.2}s, rss {:.0} MiB", t.elapsed().as_secs_f64(), rss_mib());
    let t = Instant::now();
    for i in (0..docs).step_by((docs / 50).max(1)) { assert_eq!(db.get(&format!("doc-{i:08}")).unwrap().payload.len(), payload.len()); }
    println!("50 random reads in {:.3}s, rss {:.0} MiB", t.elapsed().as_secs_f64(), rss_mib());
    let t = Instant::now();
    let (n, bytes) = db.verify_payloads().unwrap();
    println!("verified {n} payloads ({:.2} GiB) in {:.1}s, rss {:.0} MiB", bytes as f64 / 1073741824.0, t.elapsed().as_secs_f64(), rss_mib());
    drop(db);
    let base = path.file_name().unwrap().to_string_lossy().into_owned();
    for e in std::fs::read_dir(path.parent().unwrap()).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with(&base) { let _ = std::fs::remove_file(e.path()); }
    }
}

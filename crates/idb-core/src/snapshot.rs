use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
#[cfg(test)]
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek};
#[cfg(test)]
use std::io::Write;
use std::path::Path;

const LEGACY_MAGIC: &[u8; 4] = b"IDS1";
const PAGE_MAGIC: &[u8; 4] = b"IDPG";
const LEGACY_HEADER_LEN: usize = 24;
const PAGE_SIZE: usize = 4096;
const PAGE_HEADER_LEN: usize = 24;
const FIRST_PAGE_META: usize = 20;
const MAX_SNAPSHOT: u64 = 512 * 1024 * 1024;
const MAX_ITEMS: usize = 10_000_000;

pub(crate) type Documents = BTreeMap<String, Vec<u8>>;
pub(crate) type Indexes = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

pub(crate) struct Snapshot {
    pub applied_records: u64,
    pub documents: Documents,
    pub indexes: Indexes,
}

pub(crate) fn load(path: &Path) -> io::Result<Option<Snapshot>> {
    if !path.exists() { return Ok(None); }
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len < 4 || len > MAX_SNAPSHOT + (MAX_SNAPSHOT / (PAGE_SIZE - PAGE_HEADER_LEN) as u64) * PAGE_HEADER_LEN as u64 {
        return Err(invalid("snapshot size is invalid"));
    }
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)?;
    if &magic == LEGACY_MAGIC {
        return load_legacy(file, len);
    }
    if &magic != PAGE_MAGIC {
        return Err(invalid("unknown snapshot format"));
    }
    load_pages(file, len)
}

fn load_legacy(mut file: File, len: u64) -> io::Result<Option<Snapshot>> {
    if len < LEGACY_HEADER_LEN as u64 || len > MAX_SNAPSHOT {
        return Err(invalid("legacy snapshot size is invalid"));
    }
    file.seek(std::io::SeekFrom::Start(0))?;
    let mut header = [0u8; LEGACY_HEADER_LEN];
    file.read_exact(&mut header)?;
    let applied_records = u64::from_le_bytes(header[4..12].try_into().unwrap());
    let body_len = u64::from_le_bytes(header[12..20].try_into().unwrap());
    let expected = u32::from_le_bytes(header[20..24].try_into().unwrap());
    if body_len != len - LEGACY_HEADER_LEN as u64 { return Err(invalid("legacy snapshot length mismatch")); }
    let mut body = vec![0u8; body_len as usize];
    file.read_exact(&mut body)?;
    if checksum32(&body) != expected { return Err(invalid("legacy snapshot checksum mismatch")); }
    let (documents, indexes) = decode_body(&body)?;
    Ok(Some(Snapshot { applied_records, documents, indexes }))
}

fn load_pages(mut file: File, len: u64) -> io::Result<Option<Snapshot>> {
    file.seek(std::io::SeekFrom::Start(0))?;
    if len == 0 || len % PAGE_SIZE as u64 != 0 {
        return Err(invalid("page snapshot length is not a whole number of pages"));
    }
    let page_count = (len / PAGE_SIZE as u64) as usize;
    if page_count == 0 || page_count > 200_000 {
        return Err(invalid("page snapshot page count is invalid"));
    }
    let mut body = Vec::new();
    let mut generation = None;
    let mut applied_records = None;
    let mut declared_body_len = None;
    for page_id in 0..page_count {
        let mut page = vec![0u8; PAGE_SIZE];
        file.read_exact(&mut page)?;
        if &page[..4] != PAGE_MAGIC { return Err(invalid("invalid page snapshot magic")); }
        let found_id = u32::from_le_bytes(page[4..8].try_into().unwrap()) as usize;
        let found_generation = u64::from_le_bytes(page[8..16].try_into().unwrap());
        let used = u32::from_le_bytes(page[16..20].try_into().unwrap()) as usize;
        let expected_checksum = u32::from_le_bytes(page[20..24].try_into().unwrap());
        if found_id != page_id { return Err(invalid("page snapshot page sequence is invalid")); }
        if let Some(expected_generation) = generation {
            if found_generation != expected_generation { return Err(invalid("page snapshot generation mismatch")); }
        } else {
            generation = Some(found_generation);
        }
        let capacity = PAGE_SIZE - PAGE_HEADER_LEN;
        if used > capacity { return Err(invalid("page snapshot used length exceeds page capacity")); }
        let payload = &page[PAGE_HEADER_LEN..PAGE_HEADER_LEN + used];
        if page_checksum(found_id as u32, found_generation, used as u32, payload) != expected_checksum {
            return Err(invalid("page snapshot checksum mismatch"));
        }
        // The checksum covers only the `used` bytes; the writer zero-fills the rest of the page,
        // so any non-zero padding byte means the page was altered or damaged.
        if page[PAGE_HEADER_LEN + used..].iter().any(|byte| *byte != 0) {
            return Err(invalid("page snapshot padding is not zero"));
        }
        if page_id == 0 {
            if used < FIRST_PAGE_META { return Err(invalid("page snapshot metadata is truncated")); }
            applied_records = Some(u64::from_le_bytes(payload[0..8].try_into().unwrap()));
            declared_body_len = Some(u64::from_le_bytes(payload[8..16].try_into().unwrap()));
            let declared_pages = u32::from_le_bytes(payload[16..20].try_into().unwrap()) as usize;
            if declared_pages != page_count { return Err(invalid("page snapshot page count mismatch")); }
            body.extend_from_slice(&payload[FIRST_PAGE_META..]);
        } else {
            body.extend_from_slice(payload);
        }
    }
    let body_len = declared_body_len.ok_or_else(|| invalid("page snapshot metadata missing"))?;
    if body_len > MAX_SNAPSHOT || body.len() as u64 != body_len {
        return Err(invalid("page snapshot body length mismatch"));
    }
    let (documents, indexes) = decode_body(&body)?;
    Ok(Some(Snapshot {
        applied_records: applied_records.unwrap_or(0),
        documents,
        indexes,
    }))
}

#[cfg(test)]
pub(crate) fn write_atomic(
    target: &Path,
    applied_records: u64,
    documents: &Documents,
    indexes: &Indexes,
) -> io::Result<()> {
    let body = encode_body(documents, indexes)?;
    if body.len() as u64 > MAX_SNAPSHOT {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "snapshot exceeds 512 MiB limit"));
    }
    let first_capacity = PAGE_SIZE - PAGE_HEADER_LEN - FIRST_PAGE_META;
    let other_capacity = PAGE_SIZE - PAGE_HEADER_LEN;
    let remaining = body.len().saturating_sub(first_capacity);
    let page_count = 1 + (remaining + other_capacity - 1) / other_capacity;
    if page_count > 200_000 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "snapshot page count exceeds safety limit"));
    }
    let generation = applied_records;
    let temp = target.with_extension("idb.snapshot.tmp");
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    {
        let mut file = OpenOptions::new().create(true).truncate(true).write(true).open(&temp)?;
        let mut offset = 0usize;
        for page_id in 0..page_count {
            let mut payload = Vec::new();
            if page_id == 0 {
                payload.extend_from_slice(&applied_records.to_le_bytes());
                payload.extend_from_slice(&(body.len() as u64).to_le_bytes());
                payload.extend_from_slice(&(page_count as u32).to_le_bytes());
                let take = first_capacity.min(body.len());
                payload.extend_from_slice(&body[..take]);
                offset = take;
            } else {
                let take = other_capacity.min(body.len() - offset);
                payload.extend_from_slice(&body[offset..offset + take]);
                offset += take;
            }
            let used = payload.len() as u32;
            let mut page = vec![0u8; PAGE_SIZE];
            page[..4].copy_from_slice(PAGE_MAGIC);
            page[4..8].copy_from_slice(&(page_id as u32).to_le_bytes());
            page[8..16].copy_from_slice(&generation.to_le_bytes());
            page[16..20].copy_from_slice(&used.to_le_bytes());
            let sum = page_checksum(page_id as u32, generation, used, &payload);
            page[20..24].copy_from_slice(&sum.to_le_bytes());
            page[PAGE_HEADER_LEN..PAGE_HEADER_LEN + payload.len()].copy_from_slice(&payload);
            file.write_all(&page)?;
        }
        file.sync_all()?;
    }
    if target.exists() {
        #[cfg(windows)] {
            let backup = target.with_extension("idb.snapshot.bak");
            if backup.exists() { fs::remove_file(&backup)?; }
            fs::rename(target, &backup)?;
            if let Err(e) = fs::rename(&temp, target) {
                let _ = fs::rename(&backup, target);
                return Err(e);
            }
            let _ = fs::remove_file(backup);
        }
        #[cfg(not(windows))]
        fs::rename(&temp, target)?;
    } else {
        fs::rename(&temp, target)?;
    }
    sync_dir(dir);
    Ok(())
}

fn page_checksum(page_id: u32, generation: u64, used: u32, payload: &[u8]) -> u32 {
    let mut bytes = Vec::with_capacity(16 + payload.len());
    bytes.extend_from_slice(&page_id.to_le_bytes());
    bytes.extend_from_slice(&generation.to_le_bytes());
    bytes.extend_from_slice(&used.to_le_bytes());
    bytes.extend_from_slice(payload);
    checksum32(&bytes)
}

#[cfg(test)]
fn encode_body(docs: &Documents, indexes: &Indexes) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    put_u64(&mut out, docs.len() as u64);
    for (id, payload) in docs {
        put_bytes(&mut out, id.as_bytes())?;
        put_bytes(&mut out, payload)?;
    }
    let count: usize = indexes.values().map(|v| v.values().map(BTreeSet::len).sum::<usize>()).sum();
    put_u64(&mut out, count as u64);
    for (name, values) in indexes {
        for (value, ids) in values {
            for id in ids {
                put_bytes(&mut out, name.as_bytes())?;
                put_bytes(&mut out, value.as_bytes())?;
                put_bytes(&mut out, id.as_bytes())?;
            }
        }
    }
    Ok(out)
}

fn decode_body(bytes: &[u8]) -> io::Result<(Documents, Indexes)> {
    let mut c = Cursor { bytes, pos: 0 };
    let doc_count = c.u64()? as usize;
    if doc_count > MAX_ITEMS { return Err(invalid("too many snapshot documents")); }
    let mut docs = Documents::new();
    for _ in 0..doc_count {
        let id = c.string()?;
        let payload = c.bytes()?.to_vec();
        if id.trim().is_empty() || docs.insert(id, payload).is_some() { return Err(invalid("invalid or duplicate snapshot document id")); }
    }
    let index_count = c.u64()? as usize;
    if index_count > MAX_ITEMS { return Err(invalid("too many snapshot index memberships")); }
    let mut indexes = Indexes::new();
    for _ in 0..index_count {
        let name = c.string()?;
        let value = c.string()?;
        let id = c.string()?;
        if name.is_empty() || value.is_empty() || !docs.contains_key(&id) { return Err(invalid("invalid snapshot index membership")); }
        indexes.entry(name).or_default().entry(value).or_default().insert(id);
    }
    c.finish()?;
    Ok((docs, indexes))
}

#[cfg(test)]
fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> io::Result<()> {
    let len = u32::try_from(bytes.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "snapshot field too large"))?;
    out.extend_from_slice(&len.to_le_bytes()); out.extend_from_slice(bytes); Ok(())
}
#[cfg(test)]
fn put_u64(out: &mut Vec<u8>, n: u64) { out.extend_from_slice(&n.to_le_bytes()); }
fn checksum32(bytes: &[u8]) -> u32 {
    let mut h = 0x811c9dc5u32;
    for b in bytes { h ^= *b as u32; h = h.wrapping_mul(0x01000193); }
    h
}
fn invalid(msg: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, msg) }
#[cfg(test)]
fn sync_dir(dir: &Path) { if let Ok(f) = File::open(dir) { let _ = f.sync_all(); } }
struct Cursor<'a> { bytes: &'a [u8], pos: usize }
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| invalid("snapshot length overflow"))?;
        if end > self.bytes.len() { return Err(invalid("truncated snapshot")); }
        let v = &self.bytes[self.pos..end]; self.pos = end; Ok(v)
    }
    fn u64(&mut self) -> io::Result<u64> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn bytes(&mut self) -> io::Result<&'a [u8]> { let n = u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize; self.take(n) }
    fn string(&mut self) -> io::Result<String> { String::from_utf8(self.bytes()?.to_vec()).map_err(|_| invalid("snapshot string is not UTF-8")) }
    fn finish(&self) -> io::Result<()> { if self.pos == self.bytes.len() { Ok(()) } else { Err(invalid("trailing snapshot bytes")) } }
}

#[cfg(test)]
mod page_snapshot_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file() -> std::path::PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("iql-pages-{stamp}.snapshot"))
    }

    #[test]
    fn writes_fixed_size_pages_and_round_trips_multiple_pages() {
        let path = temp_file();
        let mut docs = Documents::new();
        docs.insert("alpha".into(), vec![7u8; 9000]);
        docs.insert("beta".into(), b"payload".to_vec());
        let mut indexes = Indexes::new();
        indexes.entry("kind".into()).or_default().entry("record".into()).or_default().insert("alpha".into());
        write_atomic(&path, 42, &docs, &indexes).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();
        assert_eq!(len % PAGE_SIZE as u64, 0);
        assert!(len >= (PAGE_SIZE * 3) as u64);
        let loaded = load(&path).unwrap().unwrap();
        assert_eq!(loaded.applied_records, 42);
        assert_eq!(loaded.documents, docs);
        assert_eq!(loaded.indexes, indexes);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_corrupted_page_checksum() {
        let path = temp_file();
        let docs = Documents::new();
        let indexes = Indexes::new();
        write_atomic(&path, 7, &docs, &indexes).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[PAGE_HEADER_LEN + FIRST_PAGE_META] ^= 0x40;
        std::fs::write(&path, bytes).unwrap();
        assert!(load(&path).is_err());
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn reads_legacy_ids1_snapshot_before_migration() {
        let path = temp_file();
        let mut body = Vec::new();
        put_u64(&mut body, 1);
        put_bytes(&mut body, b"old").unwrap();
        put_bytes(&mut body, b"legacy-payload").unwrap();
        put_u64(&mut body, 0);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(LEGACY_MAGIC);
        bytes.extend_from_slice(&5u64.to_le_bytes());
        bytes.extend_from_slice(&(body.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&checksum32(&body).to_le_bytes());
        bytes.extend_from_slice(&body);
        std::fs::write(&path, bytes).unwrap();
        let loaded = load(&path).unwrap().unwrap();
        assert_eq!(loaded.applied_records, 5);
        assert_eq!(loaded.documents.get("old").unwrap(), b"legacy-payload");
        let _ = std::fs::remove_file(path);
    }

}

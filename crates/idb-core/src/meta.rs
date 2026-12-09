//! Metadata snapshot (`IDM1`): document locations and secondary indexes, **without payload bytes**.
//!
//! Payloads live in the write-ahead log and in the append-only data file (`<db>.data.<epoch>`); the snapshot only
//! records where each payload is (`offset`, `length`, `checksum`). It is written and read as a stream (memory is
//! O(one entry), not O(file)), protected by a whole-file FNV-1a-64 trailer, and replaced atomically.
//! There is no size cap other than the 64-bit offsets.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

pub(crate) const MAGIC: &[u8; 4] = b"IDM1";
const MAX_ID: usize = 1024 * 1024;
const MAX_PART: usize = 8 * 1024;
const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place { Wal, Data }

/// Where one document payload is stored, and how to verify it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DocRef { pub place: Place, pub off: u64, pub len: u32, pub sum: u32 }

pub(crate) type Documents = BTreeMap<String, DocRef>;
pub(crate) type Indexes = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

pub(crate) struct Meta {
    pub applied_records: u64,
    pub epoch: u64,
    pub data_len: u64,
    pub documents: Documents,
    pub indexes: Indexes,
}

fn invalid(msg: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, msg) }

/// `true` when the file starts with the `IDM1` magic.
pub(crate) fn is_meta(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 4];
    match file.read_exact(&mut magic) {
        Ok(()) => Ok(&magic == MAGIC),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

struct HashWriter<W: Write> { inner: W, hash: u64 }
impl<W: Write> Write for HashWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        for b in &buf[..n] { self.hash ^= *b as u64; self.hash = self.hash.wrapping_mul(FNV_PRIME); }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> { self.inner.flush() }
}

struct HashReader<R: Read> { inner: R, hash: u64, pos: u64 }
impl<R: Read> HashReader<R> {
    fn exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_exact(buf)?;
        for b in buf.iter() { self.hash ^= *b as u64; self.hash = self.hash.wrapping_mul(FNV_PRIME); }
        self.pos += buf.len() as u64;
        Ok(())
    }
    fn u32(&mut self) -> io::Result<u32> { let mut b = [0u8; 4]; self.exact(&mut b)?; Ok(u32::from_le_bytes(b)) }
    fn u64(&mut self) -> io::Result<u64> { let mut b = [0u8; 8]; self.exact(&mut b)?; Ok(u64::from_le_bytes(b)) }
    fn string(&mut self, max: usize) -> io::Result<String> {
        let len = self.u32()? as usize;
        if len > max { return Err(invalid("metadata snapshot field exceeds safety limit")); }
        let mut buf = vec![0u8; len];
        self.exact(&mut buf)?;
        String::from_utf8(buf).map_err(|_| invalid("metadata snapshot string is not UTF-8"))
    }
}

fn put_str<W: Write>(w: &mut W, s: &str) -> io::Result<()> {
    let len = u32::try_from(s.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "metadata field too large"))?;
    w.write_all(&len.to_le_bytes())?;
    w.write_all(s.as_bytes())
}

/// Write the metadata snapshot atomically (temp file, fsync, rename). Returns the file size.
pub(crate) fn write_atomic(target: &Path, applied_records: u64, epoch: u64, data_len: u64, documents: &Documents, indexes: &Indexes) -> io::Result<u64> {
    let temp = PathBuf::from(format!("{}.tmp", target.display()));
    let file = File::create(&temp)?;
    let mut w = HashWriter { inner: BufWriter::with_capacity(1 << 20, file), hash: FNV_OFFSET };
    let result = (|| -> io::Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&applied_records.to_le_bytes())?;
        w.write_all(&epoch.to_le_bytes())?;
        w.write_all(&data_len.to_le_bytes())?;
        w.write_all(&(documents.len() as u64).to_le_bytes())?;
        for (id, r) in documents {
            if r.place != Place::Data {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "metadata snapshot refers to a payload that is still in the log"));
            }
            put_str(&mut w, id)?;
            w.write_all(&r.off.to_le_bytes())?;
            w.write_all(&r.len.to_le_bytes())?;
            w.write_all(&r.sum.to_le_bytes())?;
        }
        w.write_all(&(indexes.len() as u64).to_le_bytes())?;
        for (name, values) in indexes {
            put_str(&mut w, name)?;
            w.write_all(&(values.len() as u64).to_le_bytes())?;
            for (value, ids) in values {
                put_str(&mut w, value)?;
                w.write_all(&(ids.len() as u64).to_le_bytes())?;
                for id in ids { put_str(&mut w, id)?; }
            }
        }
        Ok(())
    })();
    if let Err(e) = result { let _ = fs::remove_file(&temp); return Err(e); }
    let hash = w.hash;
    let mut buffered = w.inner;
    buffered.write_all(&hash.to_le_bytes())?;
    buffered.flush()?;
    let file = buffered.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    let size = file.metadata()?.len();
    drop(file);
    replace_atomic(&temp, target)?;
    Ok(size)
}

/// Load and fully verify a metadata snapshot.
pub(crate) fn load(path: &Path) -> io::Result<Meta> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    if len < 4 + 8 * 5 + 8 { return Err(invalid("metadata snapshot is truncated")); }
    let body_len = len - 8;
    let mut r = HashReader { inner: BufReader::with_capacity(1 << 20, file), hash: FNV_OFFSET, pos: 0 };
    let mut magic = [0u8; 4];
    r.exact(&mut magic)?;
    if &magic != MAGIC { return Err(invalid("not a metadata snapshot")); }
    let applied_records = r.u64()?;
    let epoch = r.u64()?;
    let data_len = r.u64()?;
    let doc_count = r.u64()?;
    let mut documents = Documents::new();
    for _ in 0..doc_count {
        let id = r.string(MAX_ID)?;
        let off = r.u64()?;
        let plen = r.u32()?;
        let sum = r.u32()?;
        if id.trim().is_empty() { return Err(invalid("blank document id in metadata snapshot")); }
        if off.checked_add(plen as u64).map_or(true, |end| end > data_len) {
            return Err(invalid("document payload lies outside the data file"));
        }
        if documents.insert(id, DocRef { place: Place::Data, off, len: plen, sum }).is_some() {
            return Err(invalid("duplicate document id in metadata snapshot"));
        }
        if r.pos > body_len { return Err(invalid("metadata snapshot is truncated")); }
    }
    let name_count = r.u64()?;
    let mut indexes = Indexes::new();
    for _ in 0..name_count {
        let name = r.string(MAX_PART)?;
        if name.is_empty() { return Err(invalid("empty index name in metadata snapshot")); }
        let value_count = r.u64()?;
        let mut values: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for _ in 0..value_count {
            let value = r.string(MAX_PART)?;
            if value.is_empty() { return Err(invalid("empty index value in metadata snapshot")); }
            let id_count = r.u64()?;
            let mut ids = BTreeSet::new();
            for _ in 0..id_count {
                let id = r.string(MAX_ID)?;
                if !documents.contains_key(&id) { return Err(invalid("index membership refers to an unknown document")); }
                ids.insert(id);
            }
            if ids.is_empty() || values.insert(value, ids).is_some() { return Err(invalid("invalid index value in metadata snapshot")); }
            if r.pos > body_len { return Err(invalid("metadata snapshot is truncated")); }
        }
        if values.is_empty() || indexes.insert(name, values).is_some() { return Err(invalid("invalid index name in metadata snapshot")); }
    }
    if r.pos != body_len { return Err(invalid("trailing bytes in metadata snapshot")); }
    let computed = r.hash;
    let mut trailer = [0u8; 8];
    r.inner.read_exact(&mut trailer)?;
    if u64::from_le_bytes(trailer) != computed { return Err(invalid("metadata snapshot checksum mismatch")); }
    Ok(Meta { applied_records, epoch, data_len, documents, indexes })
}

/// Replace `target` with `temp` (Windows cannot rename over an existing file).
pub(crate) fn replace_atomic(temp: &Path, target: &Path) -> io::Result<()> {
    let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    if target.exists() {
        #[cfg(windows)]
        {
            let backup = PathBuf::from(format!("{}.bak", target.display()));
            if backup.exists() { fs::remove_file(&backup)?; }
            fs::rename(target, &backup)?;
            if let Err(e) = fs::rename(temp, target) {
                let _ = fs::rename(&backup, target);
                return Err(e);
            }
            let _ = fs::remove_file(backup);
        }
        #[cfg(not(windows))]
        fs::rename(temp, target)?;
    } else {
        fs::rename(temp, target)?;
    }
    if let Ok(f) = File::open(dir) { let _ = f.sync_all(); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("iql-meta-{n}.snapshot"))
    }

    #[test]
    fn round_trips_and_detects_any_flipped_byte() {
        let path = temp();
        let mut docs = Documents::new();
        docs.insert("a".into(), DocRef { place: Place::Data, off: 0, len: 5, sum: 1 });
        docs.insert("b".into(), DocRef { place: Place::Data, off: 5, len: 7, sum: 2 });
        let mut idx = Indexes::new();
        idx.entry("kind".into()).or_default().entry("x".into()).or_default().insert("a".into());
        write_atomic(&path, 9, 3, 12, &docs, &idx).unwrap();
        let m = load(&path).unwrap();
        assert_eq!((m.applied_records, m.epoch, m.data_len), (9, 3, 12));
        assert_eq!(m.documents, docs);
        assert_eq!(m.indexes, idx);
        let original = std::fs::read(&path).unwrap();
        for i in 0..original.len() {
            let mut bytes = original.clone();
            bytes[i] ^= 0x01;
            std::fs::write(&path, &bytes).unwrap();
            assert!(load(&path).is_err(), "flipping byte {i} was not detected");
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rejects_payload_outside_data_file_and_wal_refs() {
        let path = temp();
        let mut docs = Documents::new();
        docs.insert("a".into(), DocRef { place: Place::Wal, off: 0, len: 1, sum: 0 });
        assert!(write_atomic(&path, 1, 1, 10, &docs, &Indexes::new()).is_err());
        docs.insert("a".into(), DocRef { place: Place::Data, off: 8, len: 5, sum: 0 });
        write_atomic(&path, 1, 1, 10, &docs, &Indexes::new()).unwrap();
        assert!(load(&path).is_err()); // 8 + 5 > data_len 10
        let _ = std::fs::remove_file(&path);
    }
}

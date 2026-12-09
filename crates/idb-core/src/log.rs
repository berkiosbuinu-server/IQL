use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAGIC: &[u8; 4] = b"IDB1";
const WAL_MAGIC: &[u8; 4] = b"IDBW";
const WAL_HEADER_LEN: u64 = 12;
const HEADER_LEN: u64 = 20;
const MAX_ID: u32 = 1024 * 1024;
const MAX_PAYLOAD: u64 = 64 * 1024 * 1024;
const MAX_INDEXES: u32 = 1_024;
const MAX_INDEX_PART: u32 = 8 * 1024;

#[derive(Clone, Debug)]
pub(crate) enum Operation {
    Put { id: String, payload: Vec<u8>, indexes: Vec<(String, String)> },
    Delete { id: String },
    Batch(Vec<Operation>),
}

/// A decoded log record that does not carry its payload: the payload stays in the log file and is
/// addressed by its absolute byte offset, so recovery and replay use O(keys) memory, not O(data).
#[derive(Clone, Debug)]
pub(crate) enum Recovered {
    Put { id: String, off: u64, len: u32, sum: u32, indexes: Vec<(String, String)> },
    Delete { id: String },
}

pub(crate) struct Log {
    file: File,
}

impl Log {
    pub(crate) fn open(path: &Path, snapshot_base: u64) -> io::Result<(Self, Vec<Vec<Recovered>>, u64)> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new().create(true).read(true).write(true).open(path)?;
        let mut len = file.metadata()?.len();
        // A crash during initial WAL creation or checkpoint rotation can leave a short header.
        // No complete WAL frame can fit in fewer than 12 bytes; rebuild from the snapshot base.
        if len > 0 && len < WAL_HEADER_LEN {
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            write_wal_header(&mut file, snapshot_base)?;
            len = WAL_HEADER_LEN;
        }
        let (wal_base, start) = if len == 0 {
            write_wal_header(&mut file, snapshot_base)?;
            (snapshot_base, WAL_HEADER_LEN)
        } else {
            let mut prefix = [0u8; 4];
            file.seek(SeekFrom::Start(0))?;
            file.read_exact(&mut prefix)?;
            if &prefix == WAL_MAGIC {
                let mut raw = [0u8; 8];
                file.read_exact(&mut raw)?;
                let base = u64::from_le_bytes(raw);
                // base == snapshot_base: normal case. base < snapshot_base: the process stopped after the
                // snapshot was committed but before the WAL was rotated; the first
                // `snapshot_base - base` frames are already contained in the snapshot and are skipped below.
                // base > snapshot_base: the WAL is ahead of the snapshot (snapshot lost or stale) -> corrupt.
                if base > snapshot_base {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "WAL base does not match snapshot checkpoint"));
                }
                (base, WAL_HEADER_LEN)
            } else if &prefix == MAGIC {
                (0, 0)
            } else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "unknown IDB WAL format"));
            }
        };
        let all = recover(&mut file, start)?;
        let skip = (snapshot_base - wal_base) as usize;
        if skip > all.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "legacy WAL is shorter than snapshot checkpoint"));
        }
        let operations = all.into_iter().skip(skip).collect::<Vec<_>>();
        file.seek(SeekFrom::End(0))?;
        let total_records = snapshot_base + operations.len() as u64;
        Ok((Self { file }, operations, total_records))
    }

    pub(crate) fn reset(&mut self, base_records: u64) -> io::Result<()> {
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        write_wal_header(&mut self.file, base_records)?;
        self.file.sync_all()?;
        Ok(())
    }

    /// Append one frame and return its decoded records (with absolute payload offsets).
    pub(crate) fn append(&mut self, operation: &Operation) -> io::Result<Vec<Recovered>> {
        let frame = encode(operation)?;
        let start = self.file.seek(SeekFrom::End(0))?;
        if let Err(error) = self.file.write_all(&frame).and_then(|_| self.file.sync_data()) {
            // Best-effort rollback prevents a partial frame from poisoning later appends.
            let _ = self.file.set_len(start);
            let _ = self.file.seek(SeekFrom::Start(start));
            let _ = self.file.sync_data();
            return Err(error);
        }
        decode_located(&frame[HEADER_LEN as usize..], start + HEADER_LEN)
    }
}

fn encode(operation: &Operation) -> io::Result<Vec<u8>> {
    let body = encode_body(operation)?;
    let checksum = checksum(&body);
    let mut frame = Vec::with_capacity(HEADER_LEN as usize + body.len());
    frame.extend_from_slice(MAGIC);
    put_u64(&mut frame, body.len() as u64);
    put_u64(&mut frame, checksum);
    frame.extend_from_slice(&body);
    Ok(frame)
}

fn encode_body(operation: &Operation) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    match operation {
        Operation::Put { id, payload, indexes } => {
            check_len(id.len(), MAX_ID as usize, "id")?;
            check_len(payload.len(), MAX_PAYLOAD as usize, "payload")?;
            if indexes.len() > MAX_INDEXES as usize {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many index entries"));
            }
            body.push(1);
            put_u32(&mut body, id.len() as u32);
            put_u64(&mut body, payload.len() as u64);
            put_u32(&mut body, indexes.len() as u32);
            body.extend_from_slice(id.as_bytes());
            body.extend_from_slice(payload);
            for (name, value) in indexes {
                check_len(name.len(), MAX_INDEX_PART as usize, "index name")?;
                check_len(value.len(), MAX_INDEX_PART as usize, "index value")?;
                put_u32(&mut body, name.len() as u32);
                put_u32(&mut body, value.len() as u32);
                body.extend_from_slice(name.as_bytes());
                body.extend_from_slice(value.as_bytes());
            }
        }
        Operation::Delete { id } => {
            check_len(id.len(), MAX_ID as usize, "id")?;
            body.push(2);
            put_u32(&mut body, id.len() as u32);
            put_u64(&mut body, 0);
            put_u32(&mut body, 0);
            body.extend_from_slice(id.as_bytes());
        }
        Operation::Batch(operations) => {
            if operations.is_empty() || operations.len() > 100_000 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "batch must contain 1..=100000 operations"));
            }
            body.push(3);
            put_u32(&mut body, operations.len() as u32);
            for operation in operations {
                if matches!(operation, Operation::Batch(_)) {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "nested batches are not supported"));
                }
                let encoded = encode_body(operation)?;
                put_u32(&mut body, encoded.len() as u32);
                body.extend_from_slice(&encoded);
            }
        }
    }
    if body.len() as u64 > 96 * 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "IDB log frame exceeds 96 MiB safety limit"));
    }
    Ok(body)
}

fn recover(file: &mut File, start: u64) -> io::Result<Vec<Vec<Recovered>>> {
    file.seek(SeekFrom::Start(start))?;
    let file_len = file.metadata()?.len();
    let mut offset = start;
    let mut operations = Vec::new();
    while offset < file_len {
        if file_len - offset < HEADER_LEN {
            file.set_len(offset)?;
            break;
        }
        let mut header = [0u8; HEADER_LEN as usize];
        file.read_exact(&mut header)?;
        if &header[..4] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("invalid IDB log magic at byte {offset}")));
        }
        let body_len = read_u64(&header[4..12]);
        let expected = read_u64(&header[12..20]);
        if body_len > 96 * 1024 * 1024 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "IDB log frame exceeds 96 MiB safety limit"));
        }
        if file_len - offset - HEADER_LEN < body_len {
            file.set_len(offset)?;
            break;
        }
        let mut body = vec![0u8; body_len as usize];
        file.read_exact(&mut body)?;
        if checksum(&body) != expected {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("IDB checksum mismatch at byte {offset}")));
        }
        operations.push(decode_located(&body, offset + HEADER_LEN)?);
        offset += HEADER_LEN + body_len;
    }
    Ok(operations)
}

fn bad(message: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }

/// Decode one frame body into payload-free records. `base` is the absolute file offset of `body[0]`.
fn decode_located(body: &[u8], base: u64) -> io::Result<Vec<Recovered>> {
    let mut c = Cursor { bytes: body, pos: 0 };
    let op = c.u8()?;
    if op == 3 {
        let count = c.u32()? as usize;
        if count == 0 || count > 100_000 { return Err(bad("invalid batch operation count")); }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let len = c.u32()? as usize;
            let start = c.pos;
            let nested = c.take(len)?;
            out.push(decode_single_located(nested, base + start as u64)?);
        }
        c.finish()?;
        return Ok(out);
    }
    Ok(vec![decode_single_located(body, base)?])
}

fn decode_single_located(body: &[u8], base: u64) -> io::Result<Recovered> {
    let mut c = Cursor { bytes: body, pos: 0 };
    let op = c.u8()?;
    if op == 3 { return Err(bad("nested batch in log")); }
    let id_len = c.u32()? as usize;
    let payload_len = c.u64()? as usize;
    let index_count = c.u32()? as usize;
    if id_len > MAX_ID as usize || payload_len > MAX_PAYLOAD as usize || index_count > MAX_INDEXES as usize {
        return Err(bad("IDB record exceeds safety limit"));
    }
    let id = String::from_utf8(c.take(id_len)?.to_vec()).map_err(|_| bad("document id is not UTF-8"))?;
    match op {
        1 => {
            let off = base + c.pos as u64;
            let payload = c.take(payload_len)?;
            let sum = payload_sum(payload);
            let mut indexes = Vec::with_capacity(index_count);
            for _ in 0..index_count {
                let nl = c.u32()? as usize;
                let vl = c.u32()? as usize;
                if nl > MAX_INDEX_PART as usize || vl > MAX_INDEX_PART as usize { return Err(bad("index entry exceeds safety limit")); }
                let name = String::from_utf8(c.take(nl)?.to_vec()).map_err(invalid_utf8)?;
                let value = String::from_utf8(c.take(vl)?.to_vec()).map_err(invalid_utf8)?;
                indexes.push((name, value));
            }
            c.finish()?;
            Ok(Recovered::Put { id, off, len: payload_len as u32, sum, indexes })
        }
        2 => {
            if payload_len != 0 || index_count != 0 { return Err(bad("invalid delete record")); }
            c.finish()?;
            Ok(Recovered::Delete { id })
        }
        _ => Err(bad("unknown IDB operation")),
    }
}

/// 32-bit FNV-1a of a payload, stored next to its location and verified on every read.
pub(crate) fn payload_sum(bytes: &[u8]) -> u32 {
    let mut h = 0x811c9dc5u32;
    for b in bytes { h ^= *b as u32; h = h.wrapping_mul(0x01000193); }
    h
}

fn invalid_utf8(_: std::string::FromUtf8Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "index text is not UTF-8")
}
fn check_len(actual: usize, max: usize, label: &str) -> io::Result<()> {
    if actual > max { Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{label} exceeds size limit"))) } else { Ok(()) }
}
fn checksum(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes { hash ^= *byte as u64; hash = hash.wrapping_mul(0x100000001b3); }
    hash
}
fn put_u32(out: &mut Vec<u8>, n: u32) { out.extend_from_slice(&n.to_le_bytes()); }
fn put_u64(out: &mut Vec<u8>, n: u64) { out.extend_from_slice(&n.to_le_bytes()); }
fn read_u64(bytes: &[u8]) -> u64 { u64::from_le_bytes(bytes.try_into().expect("fixed width")) }

struct Cursor<'a> { bytes: &'a [u8], pos: usize }
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "record length overflow"))?;
        if end > self.bytes.len() { return Err(io::Error::new(io::ErrorKind::InvalidData, "truncated IDB record")); }
        let result = &self.bytes[self.pos..end]; self.pos = end; Ok(result)
    }
    fn u8(&mut self) -> io::Result<u8> { Ok(self.take(1)?[0]) }
    fn u32(&mut self) -> io::Result<u32> { Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("fixed width"))) }
    fn u64(&mut self) -> io::Result<u64> { Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("fixed width"))) }
    fn finish(&self) -> io::Result<()> { if self.pos == self.bytes.len() { Ok(()) } else { Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes in IDB record")) } }
}

fn write_wal_header(file: &mut File, base_records: u64) -> io::Result<()> {
    file.write_all(WAL_MAGIC)?;
    file.write_all(&base_records.to_le_bytes())?;
    file.sync_all()?;
    Ok(())
}

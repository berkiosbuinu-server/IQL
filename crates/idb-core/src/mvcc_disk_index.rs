//! Experimental paged on-disk MVCC version index.
//!
//! The file stores sorted `(document_id, revision, state)` records in bounded
//! pages. Opening it retains only a sparse page directory in memory. The
//! authoritative document payloads and commit log remain in the IDB WAL.
//! This module is an opt-in index format; it does not silently replace the
//! legacy in-memory MVCC index yet.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;

const MAGIC: &[u8; 8] = b"IQLMVPG2";
const LEGACY_MAGIC: &[u8; 8] = b"IQLMVPG1";
const DELTA_MAGIC: &[u8; 8] = b"IQLMVDL1";
const PAGE_SIZE: usize = 4096;
const MAX_ID: usize = 1024 * 1024;
const MAX_PAGES: u64 = 100_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DiskVersionState {
    Live = 1,
    Legacy = 2,
    Tombstone = 3,
}

impl DiskVersionState {
    fn decode(value: u8) -> Option<Self> {
        match value { 1 => Some(Self::Live), 2 => Some(Self::Legacy), 3 => Some(Self::Tombstone), _ => None }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskVersionRecord {
    pub id: String,
    pub revision: u64,
    pub state: DiskVersionState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskIndexPage {
    pub records: Vec<DiskVersionRecord>,
    pub next_page: Option<u64>,
}

#[derive(Clone, Debug)]
struct DirectoryEntry {
    first_id: String,
    first_revision: u64,
    offset: u64,
    length: u32,
    checksum: u64,
}

/// Paged MVCC index. RAM usage on open is proportional to page count, not
/// version count. Each lookup reads only the candidate page(s).
pub struct DiskMvccIndex {
    path: PathBuf,
    directory: Vec<DirectoryEntry>,
    record_count: u64,
    source_revision: Option<u64>,
    cache: Mutex<PageCache>,
    delta: Option<Mutex<DeltaState>>,
}

struct DeltaState {
    path: PathBuf,
    base_revision: u64,
    current_revision: u64,
    records: BTreeMap<String, BTreeMap<u64, DiskVersionState>>,
}

impl DeltaState {
    fn new(path: PathBuf, base_revision: u64) -> Self {
        Self { path, base_revision, current_revision: base_revision, records: BTreeMap::new() }
    }
}

struct PageCache {
    capacity: usize,
    pages: HashMap<usize, DiskIndexPage>,
    lru: VecDeque<usize>,
    hits: u64,
    misses: u64,
}

impl PageCache {
    fn new(capacity: usize) -> Self {
        Self { capacity, pages: HashMap::new(), lru: VecDeque::new(), hits: 0, misses: 0 }
    }
    fn get(&mut self, page: usize) -> Option<DiskIndexPage> {
        if let Some(value) = self.pages.get(&page).cloned() {
            self.hits = self.hits.saturating_add(1);
            if let Some(pos) = self.lru.iter().position(|candidate| *candidate == page) {
                self.lru.remove(pos);
            }
            self.lru.push_back(page);
            Some(value)
        } else {
            self.misses = self.misses.saturating_add(1);
            None
        }
    }
    fn insert(&mut self, page: usize, value: DiskIndexPage) {
        if self.capacity == 0 { return; }
        if self.pages.contains_key(&page) {
            self.pages.insert(page, value);
            if let Some(pos) = self.lru.iter().position(|candidate| *candidate == page) {
                self.lru.remove(pos);
            }
            self.lru.push_back(page);
            return;
        }
        while self.pages.len() >= self.capacity {
            if let Some(oldest) = self.lru.pop_front() { self.pages.remove(&oldest); } else { break; }
        }
        self.pages.insert(page, value);
        self.lru.push_back(page);
    }
}

impl DiskMvccIndex {
    /// Build a new sorted index through a synced temporary file. Input records must be ordered by
    /// `(id, revision)` and must not contain duplicate pairs.
    pub fn build(path: impl AsRef<Path>, records: &[DiskVersionRecord]) -> std::io::Result<()> {
        Self::build_at(path, 0, records)
    }

    /// Build an index checkpoint tied to a committed MVCC source revision.
    pub fn build_at(path: impl AsRef<Path>, source_revision: u64, records: &[DiskVersionRecord]) -> std::io::Result<()> {
        let path = path.as_ref();
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let temp = PathBuf::from(format!("{}.tmp", path.display()));
        let mut pages: Vec<(String, u64, Vec<u8>)> = Vec::new();
        let mut current = Vec::new();
        let mut first: Option<(String, u64)> = None;
        let mut previous: Option<(String, u64)> = None;

        for record in records {
            if record.id.is_empty() || record.id.len() > MAX_ID { return Err(invalid("invalid document id length")); }
            let key = (record.id.clone(), record.revision);
            if let Some(prev) = &previous {
                if key <= *prev { return Err(invalid("records must be strictly ordered by id and revision")); }
            }
            let encoded_len = 4 + record.id.len() + 8 + 1;
            if encoded_len > PAGE_SIZE { return Err(invalid("one MVCC index record exceeds the page size")); }
            if !current.is_empty() && current.len() + encoded_len > PAGE_SIZE {
                let (id, rev) = first.take().unwrap();
                pages.push((id, rev, std::mem::take(&mut current)));
            }
            if first.is_none() { first = Some(key.clone()); }
            put_u32(&mut current, record.id.len() as u32);
            current.extend_from_slice(record.id.as_bytes());
            put_u64(&mut current, record.revision);
            current.push(record.state as u8);
            previous = Some(key);
        }
        if !current.is_empty() {
            let (id, rev) = first.take().unwrap();
            pages.push((id, rev, current));
        }

        let mut writer = BufWriter::new(File::create(&temp)?);
        writer.write_all(MAGIC)?;
        writer.write_all(&source_revision.to_le_bytes())?;
        writer.write_all(&(records.len() as u64).to_le_bytes())?;
        writer.write_all(&(pages.len() as u64).to_le_bytes())?;
        let directory_bytes = pages.iter().map(|(id, _, _)| 4 + id.len() + 8 + 8 + 4 + 8).sum::<usize>();
        let mut offset = 32u64 + directory_bytes as u64;
        let mut directory = Vec::with_capacity(pages.len());
        for (id, revision, data) in &pages {
            let checksum = hash64(data);
            directory.push((id, *revision, offset, data.len() as u32, checksum));
            offset += data.len() as u64;
        }
        for (id, revision, page_offset, length, checksum) in &directory {
            put_u32_writer(&mut writer, id.len() as u32)?;
            writer.write_all(id.as_bytes())?;
            writer.write_all(&revision.to_le_bytes())?;
            writer.write_all(&page_offset.to_le_bytes())?;
            writer.write_all(&length.to_le_bytes())?;
            writer.write_all(&checksum.to_le_bytes())?;
        }
        for (_, _, data) in &pages { writer.write_all(data)?; }
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        replace_file(&temp, path)?;
        Ok(())
    }

    /// Open and validate the header and sparse directory. Page bodies are
    /// checksum-validated lazily when read.
    pub fn open(path: impl AsRef<Path>) -> std::io::Result<Self> {
        Self::open_with_cache(path, 64)
    }

    /// Open with a bounded page cache. A zero capacity disables caching.
    pub fn open_with_cache(path: impl AsRef<Path>, cache_capacity: usize) -> std::io::Result<Self> {
        let path = path.as_ref();
        let mut reader = BufReader::new(File::open(path)?);
        let mut magic = [0u8; 8]; reader.read_exact(&mut magic)?;
        let (source_revision, record_count, page_count, header_len) = if &magic == MAGIC {
            (Some(read_u64_reader(&mut reader)?), read_u64_reader(&mut reader)?, read_u64_reader(&mut reader)?, 32u64)
        } else if &magic == LEGACY_MAGIC {
            (None, read_u64_reader(&mut reader)?, read_u64_reader(&mut reader)?, 24u64)
        } else {
            return Err(invalid("invalid MVCC paged-index magic"));
        };
        if page_count > MAX_PAGES { return Err(invalid("MVCC paged-index page count exceeds limit")); }
        let mut directory = Vec::with_capacity(page_count as usize);
        let mut previous: Option<(String, u64)> = None;
        for _ in 0..page_count {
            let id_len = read_u32_reader(&mut reader)? as usize;
            if id_len == 0 || id_len > MAX_ID { return Err(invalid("invalid page directory id length")); }
            let mut id = vec![0; id_len]; reader.read_exact(&mut id)?;
            let id = String::from_utf8(id).map_err(|_| invalid("page directory id is not UTF-8"))?;
            let revision = read_u64_reader(&mut reader)?;
            let offset = read_u64_reader(&mut reader)?;
            let length = read_u32_reader(&mut reader)?;
            let checksum = read_u64_reader(&mut reader)?;
            if length as usize > PAGE_SIZE || length == 0 { return Err(invalid("invalid MVCC index page length")); }
            let key = (id.clone(), revision);
            if previous.as_ref().map_or(false, |p| key <= *p) { return Err(invalid("unordered MVCC page directory")); }
            previous = Some(key);
            directory.push(DirectoryEntry { first_id: id, first_revision: revision, offset, length, checksum });
        }
        let directory_end = reader.seek(SeekFrom::Current(0))?;
        if directory_end < header_len { return Err(invalid("truncated MVCC index header")); }
        let file_len = reader.get_ref().metadata()?.len();
        let mut previous_end = directory_end;
        for entry in &directory {
            let end = entry.offset.checked_add(entry.length as u64)
                .ok_or_else(|| invalid("MVCC index page offset overflow"))?;
            if entry.offset < directory_end || entry.offset < previous_end || end > file_len {
                return Err(invalid("MVCC index page offsets overlap or extend beyond file"));
            }
            previous_end = end;
        }
        Ok(Self {
            path: path.to_path_buf(),
            directory,
            record_count,
            source_revision,
            cache: Mutex::new(PageCache::new(cache_capacity.min(4096))),
            delta: None,
        })
    }

    /// Open the base index together with its append-only delta journal.
    /// The journal is a derived cache and is replayed into a bounded-since-compaction
    /// overlay. A torn final frame is truncated; a checksum failure in a complete
    /// frame is treated as corruption.
    pub fn open_with_journal(path: impl AsRef<Path>, cache_capacity: usize) -> std::io::Result<Self> {
        let mut index = Self::open_with_cache(path, cache_capacity)?;
        let base_revision = index.source_revision.ok_or_else(|| invalid("legacy index cannot be opened with a delta journal; rebuild as v2"))?;
        let journal_path = PathBuf::from(format!("{}.delta", index.path.display()));
        let delta = load_delta_journal(&journal_path, base_revision)?;
        index.delta = Some(Mutex::new(delta));
        Ok(index)
    }

    /// Append one committed revision's index changes. This is called after the
    /// authoritative WAL commit. The frame is checksummed and fsynced before
    /// the in-memory overlay is advanced. Repeated or out-of-order revisions
    /// are rejected. Multiple document changes from one commit share one frame.
    pub fn append_changes(
        &self,
        committed_revision: u64,
        records: &[DiskVersionRecord],
    ) -> std::io::Result<()> {
        let delta_lock = self.delta.as_ref().ok_or_else(|| invalid("index was not opened with a delta journal"))?;
        let mut delta = delta_lock.lock().map_err(|_| invalid("delta journal lock poisoned"))?;
        if committed_revision <= delta.current_revision {
            return Err(invalid("delta revision must advance monotonically"));
        }
        let mut previous: Option<(String, u64)> = None;
        for record in records {
            if record.id.is_empty() || record.id.len() > MAX_ID ||
                record.revision <= delta.current_revision || record.revision > committed_revision {
                return Err(invalid("delta record is outside the new committed revision range"));
            }
            let key = (record.id.clone(), record.revision);
            if previous.as_ref().map_or(false, |p| key <= *p) {
                return Err(invalid("delta records must be strictly ordered by id and revision"));
            }
            previous = Some(key);
        }
        let frame = encode_delta_frame(committed_revision, records)?;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&delta.path)?;
        file.write_all(&frame)?;
        file.sync_all()?;
        for record in records {
            delta.records.entry(record.id.clone()).or_default().insert(record.revision, record.state);
        }
        delta.current_revision = committed_revision;
        Ok(())
    }

    /// Current revision represented by the base checkpoint plus its delta log.
    pub fn effective_revision(&self) -> Option<u64> {
        if let Some(delta) = &self.delta {
            return delta.lock().ok().map(|d| d.current_revision);
        }
        self.source_revision
    }

    /// Compact the delta overlay into a new base checkpoint and reset the journal.
    /// Consumes the old handle so no reader can retain stale page offsets.
    pub fn compact(self) -> std::io::Result<Self> {
        let capacity = self.cache_stats().2;
        let mut records = Vec::with_capacity(self.record_count as usize);
        for page_no in 0..self.directory.len() {
            records.extend(self.read_page(page_no)?.records);
        }
        let path = self.path.clone();
        let delta_mutex = self.delta.ok_or_else(|| invalid("index was not opened with a delta journal"))?;
        let delta = delta_mutex.into_inner().map_err(|_| invalid("delta journal lock poisoned"))?;
        for (id, versions) in delta.records.iter() {
            for (revision, state) in versions {
                records.push(DiskVersionRecord { id: id.clone(), revision: *revision, state: *state });
            }
        }
        records.sort_by(|a, b| (&a.id, a.revision).cmp(&(&b.id, b.revision)));
        records.dedup_by(|a, b| a.id == b.id && a.revision == b.revision);
        let revision = delta.current_revision;
        Self::build_at(&path, revision, &records)?;
        reset_delta_journal(&delta.path, revision)?;
        Self::open_with_journal(&path, capacity)
    }

    pub fn record_count(&self) -> u64 { self.record_count }
    pub fn page_count(&self) -> usize { self.directory.len() }
    /// Source MVCC revision captured by `build_at`; `None` for legacy v1 files.
    pub fn source_revision(&self) -> Option<u64> { self.effective_revision() }

    /// Number of page bodies currently retained in the bounded cache.
    pub fn cached_pages(&self) -> usize {
        self.cache.lock().map(|cache| cache.pages.len()).unwrap_or(0)
    }

    /// `(hits, misses, capacity)` for the page cache.
    pub fn cache_stats(&self) -> (u64, u64, usize) {
        self.cache.lock().map(|cache| (cache.hits, cache.misses, cache.capacity)).unwrap_or((0, 0, 0))
    }

    /// Find the newest state for `id` visible at `snapshot_revision`.
    pub fn get_visible(&self, id: &str, snapshot_revision: u64) -> std::io::Result<Option<DiskVersionRecord>> {
        let mut best = None;
        if let Some(delta) = &self.delta {
            let delta = delta.lock().map_err(|_| invalid("delta journal lock poisoned"))?;
            if let Some(versions) = delta.records.get(id) {
                if let Some((revision, state)) = versions.range(..=snapshot_revision).next_back() {
                    best = Some(DiskVersionRecord { id: id.to_owned(), revision: *revision, state: *state });
                }
            }
        }
        let upper = self.directory.partition_point(|entry| entry.first_id.as_str() < id);
        let start = upper.saturating_sub(1);
        for i in start..self.directory.len() {
            let entry = &self.directory[i];
            if entry.first_id.as_str() > id { break; }
            let page = self.read_page(i)?;
            for record in page.records {
                if record.id == id && record.revision <= snapshot_revision {
                    if best.as_ref().map_or(true, |b: &DiskVersionRecord| record.revision > b.revision) { best = Some(record); }
                }
            }
        }
        Ok(best)
    }

    /// Enumerate the newest version of every logical document visible at a
    /// snapshot. Pages are streamed one at a time; only the resulting visible
    /// directory is retained by the caller.
    pub fn visible_records(&self, snapshot_revision: u64) -> std::io::Result<Vec<DiskVersionRecord>> {
        let mut visible: BTreeMap<String, DiskVersionRecord> = BTreeMap::new();
        for page_no in 0..self.directory.len() {
            for record in self.read_page(page_no)?.records {
                if record.revision <= snapshot_revision {
                    let replace = visible.get(&record.id)
                        .map_or(true, |current| record.revision > current.revision);
                    if replace { visible.insert(record.id.clone(), record); }
                }
            }
        }
        if let Some(delta) = &self.delta {
            let delta = delta.lock().map_err(|_| invalid("delta journal lock poisoned"))?;
            for (id, versions) in &delta.records {
                if let Some((revision, state)) = versions.range(..=snapshot_revision).next_back() {
                    let replace = visible.get(id).map_or(true, |current| *revision > current.revision);
                    if replace {
                        visible.insert(id.clone(), DiskVersionRecord {
                            id: id.clone(), revision: *revision, state: *state,
                        });
                    }
                }
            }
        }
        Ok(visible.into_values().collect())
    }

    /// Read one page by its zero-based page number.
    pub fn read_page(&self, page_number: usize) -> std::io::Result<DiskIndexPage> {
        let entry = self.directory.get(page_number).ok_or_else(|| invalid("MVCC index page out of range"))?;
        if let Ok(mut cache) = self.cache.lock() {
            if let Some(page) = cache.get(page_number) { return Ok(page); }
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(entry.offset))?;
        let mut data = vec![0; entry.length as usize];
        file.read_exact(&mut data)?;
        if hash64(&data) != entry.checksum { return Err(invalid("MVCC index page checksum mismatch")); }
        let records = decode_records(&data)?;
        let page = DiskIndexPage { records, next_page: if page_number + 1 < self.directory.len() { Some((page_number + 1) as u64) } else { None } };
        if let Ok(mut cache) = self.cache.lock() { cache.insert(page_number, page.clone()); }
        Ok(page)
    }
}


fn encode_delta_frame(committed_revision: u64, records: &[DiskVersionRecord]) -> std::io::Result<Vec<u8>> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&committed_revision.to_le_bytes());
    put_u32(&mut payload, records.len() as u32);
    for record in records {
        if record.id.len() > MAX_ID { return Err(invalid("delta document id exceeds limit")); }
        put_u32(&mut payload, record.id.len() as u32);
        payload.extend_from_slice(record.id.as_bytes());
        put_u64(&mut payload, record.revision);
        payload.push(record.state as u8);
    }
    if payload.len() > 64 * 1024 * 1024 {
        return Err(invalid("MVCC delta frame exceeds 64 MiB"));
    }
    let checksum = hash64(&payload);
    let mut frame = Vec::with_capacity(4 + payload.len() + 8);
    put_u32(&mut frame, payload.len() as u32);
    frame.extend_from_slice(&payload);
    put_u64(&mut frame, checksum);
    Ok(frame)
}

fn reset_delta_journal(path: &Path, base_revision: u64) -> std::io::Result<()> {
    let temp = PathBuf::from(format!("{}.tmp", path.display()));
    {
        let mut file = File::create(&temp)?;
        file.write_all(DELTA_MAGIC)?;
        file.write_all(&base_revision.to_le_bytes())?;
        file.sync_all()?;
    }
    replace_file(&temp, path)
}

fn load_delta_journal(path: &Path, expected_base_revision: u64) -> std::io::Result<DeltaState> {
    if !path.exists() { reset_delta_journal(path, expected_base_revision)?; }
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let mut header = [0u8; 16];
    file.read_exact(&mut header)?;
    if &header[..8] != DELTA_MAGIC { return Err(invalid("invalid MVCC delta journal magic")); }
    let base_revision = u64::from_le_bytes(header[8..16].try_into().unwrap());
    let mut state = DeltaState::new(path.to_path_buf(), base_revision);
    let mut valid_end = 16u64;
    loop {
        let frame_start = file.seek(SeekFrom::Current(0))?;
        let mut len_bytes = [0u8; 4];
        match file.read_exact(&mut len_bytes) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                file.set_len(valid_end)?;
                break;
            }
            Err(error) => return Err(error),
        }
        let len = u32::from_le_bytes(len_bytes) as usize;
        if len > 64 * 1024 * 1024 { return Err(invalid("MVCC delta frame exceeds 64 MiB")); }
        let mut payload = vec![0; len];
        if let Err(error) = file.read_exact(&mut payload) {
            if error.kind() == std::io::ErrorKind::UnexpectedEof { file.set_len(valid_end)?; break; }
            return Err(error);
        }
        let mut checksum_bytes = [0u8; 8];
        if let Err(error) = file.read_exact(&mut checksum_bytes) {
            if error.kind() == std::io::ErrorKind::UnexpectedEof { file.set_len(valid_end)?; break; }
            return Err(error);
        }
        let expected = u64::from_le_bytes(checksum_bytes);
        if hash64(&payload) != expected { return Err(invalid("MVCC delta frame checksum mismatch")); }
        let mut cursor = 0usize;
        let revision = take_u64(&payload, &mut cursor)?;
        if revision <= state.current_revision { return Err(invalid("non-monotonic revision in MVCC delta journal")); }
        let count = take_u32(&payload, &mut cursor)? as usize;
        let mut previous_key: Option<(String, u64)> = None;
        for _ in 0..count {
            let id_len = take_u32(&payload, &mut cursor)? as usize;
            if id_len == 0 || id_len > MAX_ID { return Err(invalid("invalid delta id length")); }
            let end = cursor.checked_add(id_len).ok_or_else(|| invalid("delta id offset overflow"))?;
            let id = String::from_utf8(payload.get(cursor..end).ok_or_else(|| invalid("truncated delta id"))?.to_vec())
                .map_err(|_| invalid("delta id is not UTF-8"))?;
            cursor = end;
            let record_revision = take_u64(&payload, &mut cursor)?;
            if record_revision <= state.current_revision || record_revision > revision {
                return Err(invalid("delta record revision outside journal frame"));
            }
            let byte = *payload.get(cursor).ok_or_else(|| invalid("truncated delta state"))?;
            cursor += 1;
            let version_state = DiskVersionState::decode(byte).ok_or_else(|| invalid("invalid delta state"))?;
            let key = (id.clone(), record_revision);
            if previous_key.as_ref().map_or(false, |previous| key <= *previous) {
                return Err(invalid("unordered or duplicate records in MVCC delta frame"));
            }
            previous_key = Some(key);
            state.records.entry(id).or_default().insert(record_revision, version_state);
        }
        if cursor != payload.len() { return Err(invalid("trailing bytes in MVCC delta frame")); }
        state.current_revision = revision;
        valid_end = file.seek(SeekFrom::Current(0))?;
        if valid_end <= frame_start { return Err(invalid("MVCC delta journal made no progress")); }
    }
    drop(file);
    if base_revision != expected_base_revision {
        if expected_base_revision >= state.current_revision {
            // A newer base checkpoint was atomically installed before a crash
            // could reset its old journal. Its contents already subsume that log.
            reset_delta_journal(path, expected_base_revision)?;
            return Ok(DeltaState::new(path.to_path_buf(), expected_base_revision));
        }
        return Err(invalid("delta journal is newer than its base checkpoint"));
    }
    Ok(state)
}

fn decode_records(data: &[u8]) -> std::io::Result<Vec<DiskVersionRecord>> {
    let mut cursor = 0usize;
    let mut out = Vec::new();
    while cursor < data.len() {
        let id_len = take_u32(data, &mut cursor)? as usize;
        if id_len == 0 || id_len > MAX_ID { return Err(invalid("invalid MVCC record id length")); }
        let end = cursor.checked_add(id_len).ok_or_else(|| invalid("MVCC record length overflow"))?;
        let id = String::from_utf8(data.get(cursor..end).ok_or_else(|| invalid("truncated MVCC record id"))?.to_vec())
            .map_err(|_| invalid("MVCC record id is not UTF-8"))?;
        cursor = end;
        let revision = take_u64(data, &mut cursor)?;
        let state = *data.get(cursor).ok_or_else(|| invalid("truncated MVCC record state"))?;
        cursor += 1;
        out.push(DiskVersionRecord { id, revision, state: DiskVersionState::decode(state).ok_or_else(|| invalid("unknown MVCC version state"))? });
    }
    Ok(out)
}

fn take_u32(data: &[u8], c: &mut usize) -> std::io::Result<u32> {
    let end = c.checked_add(4).ok_or_else(|| invalid("offset overflow"))?;
    let v = u32::from_le_bytes(data.get(*c..end).ok_or_else(|| invalid("truncated u32"))?.try_into().unwrap()); *c=end; Ok(v)
}
fn take_u64(data: &[u8], c: &mut usize) -> std::io::Result<u64> {
    let end = c.checked_add(8).ok_or_else(|| invalid("offset overflow"))?;
    let v = u64::from_le_bytes(data.get(*c..end).ok_or_else(|| invalid("truncated u64"))?.try_into().unwrap()); *c=end; Ok(v)
}
fn put_u32(v: &mut Vec<u8>, n: u32) { v.extend_from_slice(&n.to_le_bytes()); }
fn put_u64(v: &mut Vec<u8>, n: u64) { v.extend_from_slice(&n.to_le_bytes()); }
fn put_u32_writer(w: &mut impl Write, n: u32) -> std::io::Result<()> { w.write_all(&n.to_le_bytes()) }
fn read_u32_reader(r: &mut impl Read) -> std::io::Result<u32> { let mut b=[0;4]; r.read_exact(&mut b)?; Ok(u32::from_le_bytes(b)) }
fn read_u64_reader(r: &mut impl Read) -> std::io::Result<u64> { let mut b=[0;8]; r.read_exact(&mut b)?; Ok(u64::from_le_bytes(b)) }
fn hash64(bytes: &[u8]) -> u64 { let mut h=0xcbf29ce484222325u64; for b in bytes { h^=*b as u64; h=h.wrapping_mul(0x100000001b3); } h }
fn invalid(message: &str) -> std::io::Error { std::io::Error::new(std::io::ErrorKind::InvalidData, message) }
fn replace_file(temp: &Path, target: &Path) -> std::io::Result<()> {
    match std::fs::rename(temp, target) {
        Ok(()) => Ok(()),
        Err(first) if target.exists() => { std::fs::remove_file(target)?; std::fs::rename(temp, target).map_err(|_| first) },
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paged_index_build_open_and_lookup() {
        let path = std::env::temp_dir().join(format!("iql-mvcc-paged-{}.idx", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let records = vec![
            DiskVersionRecord { id:"a".into(), revision:1, state:DiskVersionState::Live },
            DiskVersionRecord { id:"a".into(), revision:3, state:DiskVersionState::Tombstone },
            DiskVersionRecord { id:"b".into(), revision:2, state:DiskVersionState::Legacy },
        ];
        DiskMvccIndex::build(&path, &records).unwrap();
        let index = DiskMvccIndex::open(&path).unwrap();
        assert_eq!(index.record_count(), 3);
        assert_eq!(index.get_visible("a", 2).unwrap().unwrap().revision, 1);
        assert_eq!(index.get_visible("a", 3).unwrap().unwrap().state, DiskVersionState::Tombstone);
        assert_eq!(index.get_visible("missing", 9).unwrap(), None);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn sparse_directory_reads_large_multi_page_index() {
        let path = std::env::temp_dir().join(format!("iql-mvcc-paged-many-{}.idx", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let records: Vec<_> = (0..2000).map(|n| DiskVersionRecord {
            id: format!("doc-{n:05}"), revision: 1, state: DiskVersionState::Live,
        }).collect();
        DiskMvccIndex::build(&path, &records).unwrap();
        let index = DiskMvccIndex::open(&path).unwrap();
        assert!(index.page_count() > 1);
        assert_eq!(index.get_visible("doc-01999", 1).unwrap().unwrap().id, "doc-01999");
        assert_eq!(index.get_visible("doc-01000", 0).unwrap(), None);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn corrupted_page_is_rejected_on_read() {
        let path = std::env::temp_dir().join(format!("iql-mvcc-paged-corrupt-{}.idx", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let records = vec![DiskVersionRecord { id:"doc".into(), revision:1, state:DiskVersionState::Live }];
        DiskMvccIndex::build(&path, &records).unwrap();
        let index = DiskMvccIndex::open(&path).unwrap();
        let offset = index.directory[0].offset;
        let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(&[0xff]).unwrap();
        drop(file);
        assert!(index.read_page(0).is_err());
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn page_cache_is_bounded_and_reuses_reads() {
        let path = std::env::temp_dir().join(format!("iql-mvcc-paged-cache-{}.idx", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let records: Vec<_> = (0..2000).map(|n| DiskVersionRecord {
            id: format!("cache-doc-{n:05}"), revision: 1, state: DiskVersionState::Live,
        }).collect();
        DiskMvccIndex::build(&path, &records).unwrap();
        let index = DiskMvccIndex::open_with_cache(&path, 2).unwrap();
        index.read_page(0).unwrap();
        index.read_page(0).unwrap();
        assert_eq!(index.cached_pages(), 1);
        let (hits, misses, capacity) = index.cache_stats();
        assert!(hits >= 1);
        assert!(misses >= 1);
        assert_eq!(capacity, 2);
        if index.page_count() > 2 {
            index.read_page(1).unwrap();
            index.read_page(2).unwrap();
            assert!(index.cached_pages() <= 2);
        }
        let _ = std::fs::remove_file(path);
    }


    #[test]
    fn delta_journal_recovers_torn_tail_after_restart() {
        let path = std::env::temp_dir().join(format!("iql-mvcc-delta-tail-{}.idx", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.delta", path.display()));
        DiskMvccIndex::build_at(&path, 5, &[
            DiskVersionRecord { id: "doc".into(), revision: 5, state: DiskVersionState::Live },
        ]).unwrap();
        {
            let index = DiskMvccIndex::open_with_journal(&path, 4).unwrap();
            index.append_changes(6, &[
                DiskVersionRecord { id: "doc".into(), revision: 6, state: DiskVersionState::Tombstone },
            ]).unwrap();
        }
        {
            let mut journal = std::fs::OpenOptions::new().append(true)
                .open(format!("{}.delta", path.display())).unwrap();
            journal.write_all(&[0x20, 0x00]).unwrap();
            journal.sync_all().unwrap();
        }
        let reopened = DiskMvccIndex::open_with_journal(&path, 4).unwrap();
        assert_eq!(reopened.effective_revision(), Some(6));
        assert_eq!(reopened.get_visible("doc", 6).unwrap().unwrap().state, DiskVersionState::Tombstone);
        drop(reopened);
        let _ = std::fs::remove_file(format!("{}.delta", path.display()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn delta_journal_rejects_non_monotonic_updates() {
        let path = std::env::temp_dir().join(format!("iql-mvcc-delta-order-{}.idx", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.delta", path.display()));
        DiskMvccIndex::build_at(&path, 10, &[]).unwrap();
        let index = DiskMvccIndex::open_with_journal(&path, 2).unwrap();
        assert!(index.append_changes(10, &[]).is_err());
        index.append_changes(11, &[]).unwrap();
        assert!(index.append_changes(11, &[]).is_err());
        drop(index);
        let _ = std::fs::remove_file(format!("{}.delta", path.display()));
        let _ = std::fs::remove_file(path);
    }

}

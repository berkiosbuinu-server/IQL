//! Fixed-size IDB page file with persistent allocation and redo-WAL recovery.
//!
//! Each page mutation is recorded as a checksummed after-image in a sidecar WAL.
//! The WAL is synced before the data page and metadata header are changed. On
//! reopen, a complete committed record is replayed before the file is exposed.
//! This provides atomic recovery for one PageManager page mutation at a time;
//! it is not a multi-page transaction manager.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const IDB_PAGE_SIZE: usize = 4096;
const HEADER_MAGIC: &[u8; 4] = b"IDPM";
const PAGE_MAGIC: &[u8; 4] = b"IDPG";
const WAL_MAGIC: &[u8; 4] = b"IDWL";
const FORMAT_VERSION: u8 = 1;
const PAGE_HEADER: usize = 24;
const CHECKSUM_OFFSET: usize = 20;
const MAX_PAGES: u32 = 1_000_000;
const WAL_RECORD_SIZE: usize = 4 + 1 + 3 + 4 + IDB_PAGE_SIZE + IDB_PAGE_SIZE + 4;

#[derive(Debug)]
pub enum PageManagerError {
    Io(io::Error),
    Corrupt(String),
    InvalidPageId(u32),
    InvalidPageType(u8),
    PayloadTooLarge,
}
impl std::fmt::Display for PageManagerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "IDB page manager I/O error: {e}"),
            Self::Corrupt(s) => write!(f, "corrupt IDB page file: {s}"),
            Self::InvalidPageId(id) => write!(f, "invalid IDB page id: {id}"),
            Self::InvalidPageType(t) => write!(f, "invalid IDB page type: {t}"),
            Self::PayloadTooLarge => write!(f, "IDB page payload exceeds capacity"),
        }
    }
}
impl std::error::Error for PageManagerError {}
impl From<io::Error> for PageManagerError {
    fn from(e: io::Error) -> Self { Self::Io(e) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub id: u32,
    pub page_type: u8,
    pub generation: u64,
    pub payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageManagerStats {
    pub page_count: u32,
    pub free_pages: u32,
    pub allocated_pages: u32,
    pub generation: u64,
}

pub struct PageManager {
    path: PathBuf,
    wal_path: PathBuf,
    file: File,
    page_count: u32,
    free_head: u32,
    generation: u64,
}

impl PageManager {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PageManagerError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let wal_path = path.with_extension("wal");
        let mut file = OpenOptions::new().create(true).read(true).write(true).open(&path)?;

        // A complete WAL after-image is durable before its corresponding data
        // writes. Replay it first, including when the main file is empty/torn.
        recover_wal(&mut file, &wal_path)?;

        if file.metadata()?.len() == 0 {
            let header = encode_header(0, 0, 0);
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&header)?;
            file.sync_all()?;
        }
        let (page_count, free_head, generation) = read_header(&mut file)?;
        let expected_len = IDB_PAGE_SIZE as u64 + page_count as u64 * IDB_PAGE_SIZE as u64;
        if file.metadata()?.len() != expected_len {
            return Err(PageManagerError::Corrupt("file length does not match page count".into()));
        }
        let mut manager = Self { path, wal_path, file, page_count, free_head, generation };
        manager.validate_free_list()?;
        Ok(manager)
    }

    pub fn path(&self) -> &Path { &self.path }
    pub fn wal_path(&self) -> &Path { &self.wal_path }

    pub fn stats(&mut self) -> Result<PageManagerStats, PageManagerError> {
        let mut free = 0u32;
        let mut next = self.free_head;
        while next != 0 {
            free = free.saturating_add(1);
            if free > self.page_count {
                return Err(PageManagerError::Corrupt("free-list cycle".into()));
            }
            next = self.read_free_next(next)?;
        }
        Ok(PageManagerStats {
            page_count: self.page_count,
            free_pages: free,
            allocated_pages: self.page_count - free,
            generation: self.generation,
        })
    }

    pub fn allocate_page(&mut self, page_type: u8) -> Result<u32, PageManagerError> {
        if page_type == 0 { return Err(PageManagerError::InvalidPageType(page_type)); }
        let (id, next_free, page_count) = if self.free_head != 0 {
            (self.free_head, self.read_free_next(self.free_head)?, self.page_count)
        } else {
            if self.page_count >= MAX_PAGES {
                return Err(PageManagerError::Corrupt("page limit reached".into()));
            }
            (self.page_count + 1, 0, self.page_count + 1)
        };
        let generation = self.generation.saturating_add(1);
        let page_image = encode_page(id, page_type, generation, &[])?;
        self.commit_page_image(id, page_image, page_count, next_free, generation)?;
        Ok(id)
    }

    pub fn read_page(&mut self, id: u32) -> Result<Page, PageManagerError> {
        self.check_id(id)?;
        let raw = self.read_raw_page(id)?;
        decode_page(id, &raw)
    }

    pub fn write_page(&mut self, id: u32, page_type: u8, payload: &[u8]) -> Result<(), PageManagerError> {
        self.check_id(id)?;
        if page_type == 0 { return Err(PageManagerError::InvalidPageType(page_type)); }
        let _ = self.read_page(id)?;
        let generation = self.generation.saturating_add(1);
        let image = encode_page(id, page_type, generation, payload)?;
        self.commit_page_image(id, image, self.page_count, self.free_head, generation)
    }

    pub fn free_page(&mut self, id: u32) -> Result<(), PageManagerError> {
        self.check_id(id)?;
        let _ = self.read_page(id)?;
        let generation = self.generation.saturating_add(1);
        let mut payload = vec![0u8; IDB_PAGE_SIZE - PAGE_HEADER];
        payload[..4].copy_from_slice(&self.free_head.to_le_bytes());
        let image = encode_page(id, 0, generation, &payload)?;
        self.commit_page_image(id, image, self.page_count, id, generation)
    }

    pub fn sync(&mut self) -> Result<(), PageManagerError> {
        self.file.sync_all()?;
        if self.wal_path.exists() {
            OpenOptions::new().read(true).write(true).open(&self.wal_path)?.sync_all()?;
        }
        Ok(())
    }

    fn commit_page_image(
        &mut self,
        id: u32,
        page_image: Vec<u8>,
        page_count: u32,
        free_head: u32,
        generation: u64,
    ) -> Result<(), PageManagerError> {
        let header_image = encode_header(page_count, free_head, generation);
        append_wal_record(&self.wal_path, id, &page_image, &header_image)?;

        // Redo order: page image, then header image. A crash at either point
        // leaves the synced WAL available for replay on the next open.
        write_at(&mut self.file, Self::page_offset(id), &page_image)?;
        write_at(&mut self.file, 0, &header_image)?;
        self.file.sync_all()?;

        // Truncation happens only after both after-images are durable.
        let wal = OpenOptions::new().create(true).write(true).truncate(true).open(&self.wal_path)?;
        wal.sync_all()?;
        self.page_count = page_count;
        self.free_head = free_head;
        self.generation = generation;
        Ok(())
    }

    fn check_id(&self, id: u32) -> Result<(), PageManagerError> {
        if id == 0 || id > self.page_count {
            Err(PageManagerError::InvalidPageId(id))
        } else {
            Ok(())
        }
    }
    fn page_offset(id: u32) -> u64 {
        IDB_PAGE_SIZE as u64 + (id as u64 - 1) * IDB_PAGE_SIZE as u64
    }
    fn read_raw_page(&mut self, id: u32) -> Result<Vec<u8>, PageManagerError> {
        let mut raw = vec![0u8; IDB_PAGE_SIZE];
        self.file.seek(SeekFrom::Start(Self::page_offset(id)))?;
        self.file.read_exact(&mut raw)?;
        Ok(raw)
    }
    fn read_free_next(&mut self, id: u32) -> Result<u32, PageManagerError> {
        self.check_id(id)?;
        let raw = self.read_raw_page(id)?;
        if &raw[..4] != PAGE_MAGIC || raw[5] != 0
            || u32::from_le_bytes(raw[8..12].try_into().unwrap()) != id {
            return Err(PageManagerError::Corrupt(format!("invalid free-list page {id}")));
        }
        let expected = u32::from_le_bytes(raw[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].try_into().unwrap());
        if expected != page_checksum(&raw) {
            return Err(PageManagerError::Corrupt(format!("free-page checksum mismatch at {id}")));
        }
        let next = u32::from_le_bytes(raw[PAGE_HEADER..PAGE_HEADER + 4].try_into().unwrap());
        if next > self.page_count {
            return Err(PageManagerError::Corrupt(format!("free-list pointer out of range at {id}")));
        }
        Ok(next)
    }
    fn validate_free_list(&mut self) -> Result<(), PageManagerError> {
        let mut seen = std::collections::BTreeSet::new();
        let mut next = self.free_head;
        while next != 0 {
            if !seen.insert(next) {
                return Err(PageManagerError::Corrupt("free-list cycle".into()));
            }
            next = self.read_free_next(next)?;
        }
        Ok(())
    }
}

fn encode_header(page_count: u32, free_head: u32, generation: u64) -> Vec<u8> {
    let mut header = vec![0u8; IDB_PAGE_SIZE];
    header[..4].copy_from_slice(HEADER_MAGIC);
    header[4] = FORMAT_VERSION;
    header[8..12].copy_from_slice(&(IDB_PAGE_SIZE as u32).to_le_bytes());
    header[12..16].copy_from_slice(&page_count.to_le_bytes());
    header[16..20].copy_from_slice(&free_head.to_le_bytes());
    header[20..28].copy_from_slice(&generation.to_le_bytes());
    let sum = checksum(&header[..28]);
    header[28..32].copy_from_slice(&sum.to_le_bytes());
    header
}

fn read_header(file: &mut File) -> Result<(u32, u32, u64), PageManagerError> {
    let mut header = vec![0u8; IDB_PAGE_SIZE];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut header)
        .map_err(|e| PageManagerError::Corrupt(format!("truncated metadata header: {e}")))?;
    if &header[..4] != HEADER_MAGIC || header[4] != FORMAT_VERSION {
        return Err(PageManagerError::Corrupt("unsupported metadata header".into()));
    }
    if u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize != IDB_PAGE_SIZE {
        return Err(PageManagerError::Corrupt("unexpected page size".into()));
    }
    let expected = u32::from_le_bytes(header[28..32].try_into().unwrap());
    if expected != checksum(&header[..28]) {
        return Err(PageManagerError::Corrupt("metadata checksum mismatch".into()));
    }
    let page_count = u32::from_le_bytes(header[12..16].try_into().unwrap());
    let free_head = u32::from_le_bytes(header[16..20].try_into().unwrap());
    let generation = u64::from_le_bytes(header[20..28].try_into().unwrap());
    if page_count > MAX_PAGES || free_head > page_count {
        return Err(PageManagerError::Corrupt("invalid allocation metadata".into()));
    }
    Ok((page_count, free_head, generation))
}

fn encode_page(id: u32, page_type: u8, generation: u64, payload: &[u8]) -> Result<Vec<u8>, PageManagerError> {
    if payload.len() > IDB_PAGE_SIZE - PAGE_HEADER {
        return Err(PageManagerError::PayloadTooLarge);
    }
    let mut raw = vec![0u8; IDB_PAGE_SIZE];
    raw[..4].copy_from_slice(PAGE_MAGIC);
    raw[4] = FORMAT_VERSION;
    raw[5] = page_type;
    raw[8..12].copy_from_slice(&id.to_le_bytes());
    raw[12..20].copy_from_slice(&generation.to_le_bytes());
    raw[PAGE_HEADER..PAGE_HEADER + payload.len()].copy_from_slice(payload);
    let sum = page_checksum(&raw);
    raw[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].copy_from_slice(&sum.to_le_bytes());
    Ok(raw)
}

fn decode_page(id: u32, raw: &[u8]) -> Result<Page, PageManagerError> {
    if raw.len() != IDB_PAGE_SIZE || &raw[..4] != PAGE_MAGIC || raw[4] != FORMAT_VERSION {
        return Err(PageManagerError::Corrupt(format!("invalid page header at {id}")));
    }
    let stored_id = u32::from_le_bytes(raw[8..12].try_into().unwrap());
    if stored_id != id {
        return Err(PageManagerError::Corrupt(format!("page id mismatch at {id}")));
    }
    let expected = u32::from_le_bytes(raw[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].try_into().unwrap());
    if expected != page_checksum(raw) {
        return Err(PageManagerError::Corrupt(format!("page checksum mismatch at {id}")));
    }
    let page_type = raw[5];
    if page_type == 0 {
        return Err(PageManagerError::InvalidPageId(id));
    }
    let generation = u64::from_le_bytes(raw[12..20].try_into().unwrap());
    Ok(Page { id, page_type, generation, payload: raw[PAGE_HEADER..].to_vec() })
}

fn append_wal_record(
    wal_path: &Path,
    page_id: u32,
    page_image: &[u8],
    header_image: &[u8],
) -> Result<(), PageManagerError> {
    if page_image.len() != IDB_PAGE_SIZE || header_image.len() != IDB_PAGE_SIZE {
        return Err(PageManagerError::Corrupt("invalid WAL after-image size".into()));
    }
    let mut record = Vec::with_capacity(WAL_RECORD_SIZE);
    record.extend_from_slice(WAL_MAGIC);
    record.push(FORMAT_VERSION);
    record.extend_from_slice(&[0u8; 3]);
    record.extend_from_slice(&page_id.to_le_bytes());
    record.extend_from_slice(page_image);
    record.extend_from_slice(header_image);
    let sum = checksum(&record);
    record.extend_from_slice(&sum.to_le_bytes());
    let mut wal = OpenOptions::new().create(true).append(true).open(wal_path)?;
    wal.write_all(&record)?;
    wal.sync_all()?;
    Ok(())
}

fn recover_wal(file: &mut File, wal_path: &Path) -> Result<(), PageManagerError> {
    if !wal_path.exists() {
        return Ok(());
    }
    let mut wal = OpenOptions::new().read(true).write(true).open(wal_path)?;
    let len = wal.metadata()?.len() as usize;
    if len == 0 {
        return Ok(());
    }
    if len < WAL_RECORD_SIZE {
        // A partial tail was never a complete synced commit record.
        wal.set_len(0)?;
        wal.sync_all()?;
        return Ok(());
    }
    if len != WAL_RECORD_SIZE {
        return Err(PageManagerError::Corrupt("unexpected WAL length; refusing ambiguous replay".into()));
    }
    let mut record = vec![0u8; WAL_RECORD_SIZE];
    wal.seek(SeekFrom::Start(0))?;
    wal.read_exact(&mut record)?;
    if &record[..4] != WAL_MAGIC || record[4] != FORMAT_VERSION {
        return Err(PageManagerError::Corrupt("unsupported WAL record".into()));
    }
    let stored = u32::from_le_bytes(record[WAL_RECORD_SIZE - 4..].try_into().unwrap());
    if stored != checksum(&record[..WAL_RECORD_SIZE - 4]) {
        return Err(PageManagerError::Corrupt("WAL checksum mismatch".into()));
    }
    let page_id = u32::from_le_bytes(record[8..12].try_into().unwrap());
    if page_id == 0 || page_id > MAX_PAGES {
        return Err(PageManagerError::Corrupt("WAL page id out of range".into()));
    }
    let page_start = 12;
    let header_start = page_start + IDB_PAGE_SIZE;
    let page_image = &record[page_start..header_start];
    let header_image = &record[header_start..header_start + IDB_PAGE_SIZE];
    decode_page_any(page_id, page_image)?;
    let (page_count, free_head, _) = decode_header_image(header_image)?;
    if page_id > page_count || free_head > page_count {
        return Err(PageManagerError::Corrupt("WAL allocation metadata is inconsistent".into()));
    }
    write_at(file, IDB_PAGE_SIZE as u64 + (page_id as u64 - 1) * IDB_PAGE_SIZE as u64, page_image)?;
    write_at(file, 0, header_image)?;
    file.sync_all()?;
    wal.set_len(0)?;
    wal.sync_all()?;
    Ok(())
}

fn decode_page_any(id: u32, raw: &[u8]) -> Result<(), PageManagerError> {
    if raw.len() != IDB_PAGE_SIZE || &raw[..4] != PAGE_MAGIC || raw[4] != FORMAT_VERSION
        || u32::from_le_bytes(raw[8..12].try_into().unwrap()) != id {
        return Err(PageManagerError::Corrupt("invalid WAL page after-image".into()));
    }
    let stored = u32::from_le_bytes(raw[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].try_into().unwrap());
    if stored != page_checksum(raw) {
        return Err(PageManagerError::Corrupt("WAL page after-image checksum mismatch".into()));
    }
    Ok(())
}

fn decode_header_image(raw: &[u8]) -> Result<(u32, u32, u64), PageManagerError> {
    if raw.len() != IDB_PAGE_SIZE || &raw[..4] != HEADER_MAGIC || raw[4] != FORMAT_VERSION
        || u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize != IDB_PAGE_SIZE {
        return Err(PageManagerError::Corrupt("invalid WAL header after-image".into()));
    }
    let stored = u32::from_le_bytes(raw[28..32].try_into().unwrap());
    if stored != checksum(&raw[..28]) {
        return Err(PageManagerError::Corrupt("WAL header after-image checksum mismatch".into()));
    }
    let count = u32::from_le_bytes(raw[12..16].try_into().unwrap());
    let head = u32::from_le_bytes(raw[16..20].try_into().unwrap());
    let generation = u64::from_le_bytes(raw[20..28].try_into().unwrap());
    if count > MAX_PAGES || head > count {
        return Err(PageManagerError::Corrupt("invalid WAL allocation after-image".into()));
    }
    Ok((count, head, generation))
}

fn write_at(file: &mut File, offset: u64, bytes: &[u8]) -> Result<(), PageManagerError> {
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(bytes)?;
    Ok(())
}

fn checksum(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c9dc5u32;
    for byte in bytes {
        hash ^= *byte as u32;
        hash = hash.wrapping_mul(0x01000193);
    }
    hash
}
fn page_checksum(raw: &[u8]) -> u32 {
    let mut copy = raw.to_vec();
    copy[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].fill(0);
    checksum(&copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> PathBuf {
        let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("iql-page-manager-{name}-{n}.idb"))
    }

    #[test]
    fn allocate_write_read_and_reopen() {
        let path = temp_path("roundtrip");
        let id;
        {
            let mut pm = PageManager::open(&path).unwrap();
            id = pm.allocate_page(7).unwrap();
            pm.write_page(id, 7, b"intent payload").unwrap();
            assert_eq!(&pm.read_page(id).unwrap().payload[..14], b"intent payload");
        }
        let mut pm = PageManager::open(&path).unwrap();
        assert_eq!(&pm.read_page(id).unwrap().payload[..14], b"intent payload");
        assert_eq!(pm.stats().unwrap().allocated_pages, 1);
        cleanup(&path);
    }

    #[test]
    fn free_pages_are_reused() {
        let path = temp_path("reuse");
        let mut pm = PageManager::open(&path).unwrap();
        let first = pm.allocate_page(1).unwrap();
        let second = pm.allocate_page(1).unwrap();
        pm.free_page(first).unwrap();
        assert_eq!(pm.stats().unwrap().free_pages, 1);
        assert_eq!(pm.allocate_page(2).unwrap(), first);
        assert_eq!(pm.stats().unwrap().allocated_pages, 2);
        assert_ne!(first, second);
        drop(pm);
        cleanup(&path);
    }

    #[test]
    fn detects_page_corruption() {
        let path = temp_path("corrupt");
        let mut pm = PageManager::open(&path).unwrap();
        let id = pm.allocate_page(3).unwrap();
        drop(pm);
        let mut f = OpenOptions::new().write(true).open(&path).unwrap();
        f.seek(SeekFrom::Start(IDB_PAGE_SIZE as u64 + (id as u64 - 1) * IDB_PAGE_SIZE as u64 + 40)).unwrap();
        f.write_all(&[0xAA]).unwrap();
        drop(f);
        let mut pm = PageManager::open(&path).unwrap();
        assert!(matches!(pm.read_page(id), Err(PageManagerError::Corrupt(_))));
        drop(pm);
        cleanup(&path);
    }

    #[test]
    fn replays_complete_wal_after_page_write_interruption() {
        let path = temp_path("recovery");
        let wal_path = path.with_extension("wal");
        let pm = PageManager::open(&path).unwrap();
        let id = 1;
        let generation = 1;
        let page_image = encode_page(id, 9, generation, b"recovered intent").unwrap();
        let header_image = encode_header(1, 0, generation);
        append_wal_record(&wal_path, id, &page_image, &header_image).unwrap();
        // Simulate a crash before the main data file receives either after-image.
        drop(pm);
        let mut reopened = PageManager::open(&path).unwrap();
        assert_eq!(&reopened.read_page(id).unwrap().payload[..16], b"recovered intent");
        assert_eq!(reopened.stats().unwrap().generation, 1);
        assert_eq!(std::fs::metadata(&wal_path).unwrap().len(), 0);
        drop(reopened);
        cleanup(&path);
    }

    #[test]
    fn discards_incomplete_wal_tail() {
        let path = temp_path("partial-wal");
        let wal_path = path.with_extension("wal");
        let _pm = PageManager::open(&path).unwrap();
        let mut wal = OpenOptions::new().create(true).write(true).open(&wal_path).unwrap();
        wal.write_all(b"IDWLpartial").unwrap();
        drop(wal);
        let reopened = PageManager::open(&path).unwrap();
        assert_eq!(reopened.page_count, 0);
        assert_eq!(std::fs::metadata(&wal_path).unwrap().len(), 0);
        drop(reopened);
        cleanup(&path);
    }

    fn cleanup(path: &Path) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path.with_extension("wal"));
    }
}

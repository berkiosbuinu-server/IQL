//! Bounded in-memory cache for IDB fixed-size pages.
//!
//! The buffer pool owns a `PageManager`, pins frames while callers use them,
//! evicts the least-recently-used unpinned frame, and writes dirty pages back
//! through the page manager (therefore through its single-page redo WAL).
//! This first implementation is single-threaded; it does not provide latches
//! or concurrent access synchronization.

use crate::page_manager::{Page, PageManager, PageManagerError};
use std::fmt;

#[derive(Debug)]
pub enum BufferPoolError {
    Storage(PageManagerError),
    Full,
    InvalidHandle,
    NotPinned,
    InvalidCapacity,
}

impl fmt::Display for BufferPoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(e) => write!(f, "IDB buffer pool storage error: {e}"),
            Self::Full => write!(f, "IDB buffer pool is full: all frames are pinned"),
            Self::InvalidHandle => write!(f, "stale or invalid IDB buffer frame handle"),
            Self::NotPinned => write!(f, "IDB buffer frame is not pinned"),
            Self::InvalidCapacity => write!(f, "IDB buffer pool capacity must be positive"),
        }
    }
}
impl std::error::Error for BufferPoolError {}
impl From<PageManagerError> for BufferPoolError {
    fn from(value: PageManagerError) -> Self { Self::Storage(value) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameHandle {
    frame_index: usize,
    page_id: u32,
    token: u64,
}

impl FrameHandle {
    pub fn page_id(&self) -> u32 { self.page_id }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BufferPoolStats {
    pub capacity: usize,
    pub resident_pages: usize,
    pub pinned_frames: usize,
    pub dirty_frames: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

struct Frame {
    page: Option<Page>,
    pin_count: u32,
    dirty: bool,
    last_used: u64,
    token: u64,
}

impl Frame {
    fn empty() -> Self {
        Self { page: None, pin_count: 0, dirty: false, last_used: 0, token: 0 }
    }
}

/// A single-threaded bounded page cache. Handles must be unpinned explicitly.
pub struct BufferPool {
    manager: PageManager,
    frames: Vec<Frame>,
    clock: u64,
    next_token: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl BufferPool {
    pub fn new(manager: PageManager, capacity: usize) -> Result<Self, BufferPoolError> {
        if capacity == 0 { return Err(BufferPoolError::InvalidCapacity); }
        Ok(Self {
            manager,
            frames: (0..capacity).map(|_| Frame::empty()).collect(),
            clock: 0,
            next_token: 1,
            hits: 0,
            misses: 0,
            evictions: 0,
        })
    }

    pub fn fetch_page(&mut self, page_id: u32) -> Result<FrameHandle, BufferPoolError> {
        self.clock = self.clock.saturating_add(1);
        if let Some(index) = self.frames.iter().position(|frame| {
            frame.page.as_ref().map(|page| page.id) == Some(page_id)
        }) {
            self.hits = self.hits.saturating_add(1);
            let frame = &mut self.frames[index];
            frame.pin_count = frame.pin_count.saturating_add(1);
            frame.last_used = self.clock;
            return Ok(FrameHandle { frame_index: index, page_id, token: frame.token });
        }

        self.misses = self.misses.saturating_add(1);
        let index = if let Some(index) = self.frames.iter().position(|frame| frame.page.is_none()) {
            index
        } else {
            self.frames.iter().enumerate()
                .filter(|(_, frame)| frame.pin_count == 0)
                .min_by_key(|(_, frame)| frame.last_used)
                .map(|(index, _)| index)
                .ok_or(BufferPoolError::Full)?
        };

        if self.frames[index].page.is_some() {
            self.flush_frame(index)?;
            self.evictions = self.evictions.saturating_add(1);
        }

        let page = self.manager.read_page(page_id)?;
        let token = self.next_token;
        self.next_token = self.next_token.saturating_add(1);
        let frame = &mut self.frames[index];
        frame.page = Some(page);
        frame.pin_count = 1;
        frame.dirty = false;
        frame.last_used = self.clock;
        frame.token = token;
        Ok(FrameHandle { frame_index: index, page_id, token })
    }

    pub fn page(&self, handle: FrameHandle) -> Result<&Page, BufferPoolError> {
        let frame = self.frame_for(handle)?;
        if frame.pin_count == 0 { return Err(BufferPoolError::NotPinned); }
        frame.page.as_ref().ok_or(BufferPoolError::InvalidHandle)
    }

    /// Returns mutable payload bytes and marks the frame dirty. Page identity
    /// and page type remain controlled by the buffer manager.
    pub fn page_payload_mut(&mut self, handle: FrameHandle) -> Result<&mut [u8], BufferPoolError> {
        let frame = self.frame_for_mut(handle)?;
        if frame.pin_count == 0 { return Err(BufferPoolError::NotPinned); }
        frame.dirty = true;
        let page = frame.page.as_mut().ok_or(BufferPoolError::InvalidHandle)?;
        Ok(page.payload.as_mut_slice())
    }

    pub fn unpin_page(&mut self, handle: FrameHandle) -> Result<(), BufferPoolError> {
        let frame = self.frame_for_mut(handle)?;
        if frame.pin_count == 0 { return Err(BufferPoolError::NotPinned); }
        frame.pin_count -= 1;
        Ok(())
    }

    pub fn flush_page(&mut self, page_id: u32) -> Result<bool, BufferPoolError> {
        let Some(index) = self.frames.iter().position(|frame| {
            frame.page.as_ref().map(|page| page.id) == Some(page_id)
        }) else {
            return Ok(false);
        };
        self.flush_frame(index)?;
        Ok(true)
    }

    pub fn flush_all(&mut self) -> Result<(), BufferPoolError> {
        for index in 0..self.frames.len() {
            self.flush_frame(index)?;
        }
        self.manager.sync()?;
        Ok(())
    }

    pub fn stats(&self) -> BufferPoolStats {
        BufferPoolStats {
            capacity: self.frames.len(),
            resident_pages: self.frames.iter().filter(|f| f.page.is_some()).count(),
            pinned_frames: self.frames.iter().filter(|f| f.pin_count > 0).count(),
            dirty_frames: self.frames.iter().filter(|f| f.dirty).count(),
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
        }
    }

    pub fn manager(&self) -> &PageManager { &self.manager }
    pub fn manager_mut(&mut self) -> &mut PageManager { &mut self.manager }

    fn flush_frame(&mut self, index: usize) -> Result<(), BufferPoolError> {
        if !self.frames[index].dirty { return Ok(()); }
        let page = self.frames[index].page.as_ref().ok_or(BufferPoolError::InvalidHandle)?;
        self.manager.write_page(page.id, page.page_type, &page.payload)?;
        self.frames[index].dirty = false;
        Ok(())
    }

    fn frame_for(&self, handle: FrameHandle) -> Result<&Frame, BufferPoolError> {
        let frame = self.frames.get(handle.frame_index).ok_or(BufferPoolError::InvalidHandle)?;
        if frame.token != handle.token
            || frame.page.as_ref().map(|page| page.id) != Some(handle.page_id) {
            return Err(BufferPoolError::InvalidHandle);
        }
        Ok(frame)
    }

    fn frame_for_mut(&mut self, handle: FrameHandle) -> Result<&mut Frame, BufferPoolError> {
        let frame = self.frames.get_mut(handle.frame_index).ok_or(BufferPoolError::InvalidHandle)?;
        if frame.token != handle.token
            || frame.page.as_ref().map(|page| page.id) != Some(handle.page_id) {
            return Err(BufferPoolError::InvalidHandle);
        }
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page_manager::PageManager;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn path(name: &str) -> PathBuf {
        let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("iql-buffer-pool-{name}-{n}.idb"))
    }
    fn cleanup(path: &PathBuf) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path.with_extension("wal"));
    }

    #[test]
    fn dirty_page_flushes_and_survives_reopen() {
        let file = path("flush");
        let mut manager = PageManager::open(&file).unwrap();
        let page_id = manager.allocate_page(5).unwrap();
        {
            let mut pool = BufferPool::new(manager, 2).unwrap();
            let handle = pool.fetch_page(page_id).unwrap();
            pool.page_payload_mut(handle).unwrap()[..12].copy_from_slice(b"buffer-cache");
            assert_eq!(pool.stats().dirty_frames, 1);
            pool.unpin_page(handle).unwrap();
            pool.flush_all().unwrap();
            assert_eq!(pool.stats().dirty_frames, 0);
        }
        let mut reopened = PageManager::open(&file).unwrap();
        assert_eq!(&reopened.read_page(page_id).unwrap().payload[..12], b"buffer-cache");
        cleanup(&file);
    }

    #[test]
    fn pinned_frames_prevent_eviction_and_lru_evicts_unpinned() {
        let file = path("lru");
        let mut manager = PageManager::open(&file).unwrap();
        let first = manager.allocate_page(1).unwrap();
        let second = manager.allocate_page(1).unwrap();
        let mut pool = BufferPool::new(manager, 1).unwrap();
        let first_handle = pool.fetch_page(first).unwrap();
        pool.page_payload_mut(first_handle).unwrap()[..8].copy_from_slice(b"evict-ok");
        assert!(matches!(pool.fetch_page(second), Err(BufferPoolError::Full)));
        pool.unpin_page(first_handle).unwrap();
        let second_handle = pool.fetch_page(second).unwrap();
        assert_eq!(pool.stats().evictions, 1);
        assert!(matches!(pool.page(first_handle), Err(BufferPoolError::InvalidHandle)));
        pool.unpin_page(second_handle).unwrap();
        pool.flush_all().unwrap();
        drop(pool);
        let mut reopened = PageManager::open(&file).unwrap();
        assert_eq!(&reopened.read_page(first).unwrap().payload[..8], b"evict-ok");
        cleanup(&file);
    }

    #[test]
    fn cache_hit_reuses_resident_frame() {
        let file = path("hit");
        let mut manager = PageManager::open(&file).unwrap();
        let page_id = manager.allocate_page(2).unwrap();
        let mut pool = BufferPool::new(manager, 1).unwrap();
        let first = pool.fetch_page(page_id).unwrap();
        let second = pool.fetch_page(page_id).unwrap();
        assert_eq!(pool.stats().hits, 1);
        assert_eq!(pool.stats().misses, 1);
        pool.unpin_page(first).unwrap();
        pool.unpin_page(second).unwrap();
        drop(pool);
        cleanup(&file);
    }
}

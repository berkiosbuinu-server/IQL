use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const PAGE_SIZE: usize = 4096;
const HEADER_SIZE: usize = 24;
const MAGIC: &[u8; 4] = b"IDBT";
const VERSION: u8 = 1;
const LEAF: u8 = 1;
const INTERNAL: u8 = 2;
const MAX_PAGES: usize = 1_000_000;
const MAX_KEY: usize = 1024;
const MAX_VALUE: usize = PAGE_SIZE - HEADER_SIZE - 6;

/// Disk-backed ordered key/value index.
///
/// Opening the tree validates its pages and keeps only a sparse directory of leaf
/// page boundaries in memory. Point reads and ranges load only the required leaf
/// pages. Mutations currently rebuild the immutable page generation (the full
/// entry set is materialized temporarily during a write); steady-state reads do
/// not retain one allocation per key/value.
pub struct DiskBTree {
    path: PathBuf,
    generation: u64,
    root_page: u32,
    page_count: u32,
    entry_count: usize,
    leaves: Vec<LeafMeta>,
    cache: std::sync::Mutex<std::collections::VecDeque<(u32, Vec<(Vec<u8>, Vec<u8>)>)>>,
    cache_capacity: usize,
}

#[derive(Clone, Debug)]
struct LeafMeta {
    page_id: u32,
    first_key: Vec<u8>,
    last_key: Vec<u8>,
}

#[derive(Debug)]
pub enum BTreeError {
    Io(io::Error),
    Invalid(String),
    KeyTooLarge,
    ValueTooLarge,
    CachePoisoned,
}
impl std::fmt::Display for BTreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "IDB B-Tree I/O error: {e}"),
            Self::Invalid(e) => write!(f, "invalid IDB B-Tree: {e}"),
            Self::KeyTooLarge => write!(f, "B-Tree key exceeds 1024 bytes"),
            Self::ValueTooLarge => write!(f, "B-Tree value exceeds page capacity"),
            Self::CachePoisoned => write!(f, "IDB B-Tree page cache is unavailable"),
        }
    }
}
impl std::error::Error for BTreeError {}
impl From<io::Error> for BTreeError {
    fn from(value: io::Error) -> Self { Self::Io(value) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Child { max_key: Vec<u8>, page_id: u32 }

impl DiskBTree {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, BTreeError> {
        let path = path.as_ref().to_path_buf();
        if !path.exists() {
            let mut tree = Self { path, generation: 0, root_page: 0, page_count: 0,
                entry_count: 0, leaves: Vec::new(), cache: std::sync::Mutex::new(std::collections::VecDeque::new()), cache_capacity: 64 };
            tree.flush_entries(Vec::new())?;
            return Ok(tree);
        }
        let (generation, root_page, page_count, entry_count, leaves) = inspect_tree(&path)?;
        Ok(Self { path, generation, root_page, page_count, entry_count, leaves,
            cache: std::sync::Mutex::new(std::collections::VecDeque::new()), cache_capacity: 64 })
    }

    pub fn len(&self) -> usize { self.entry_count }
    pub fn is_empty(&self) -> bool { self.entry_count == 0 }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn page_count(&self) -> u32 { self.page_count }
    pub fn root_page(&self) -> Option<u32> { if self.page_count == 0 { None } else { Some(self.root_page) } }
    pub fn cached_pages(&self) -> usize { self.cache.lock().map(|c| c.len()).unwrap_or(0) }
    /// Number of leaf-page descriptors retained by the sparse in-memory directory.
    pub fn leaf_pages_in_directory(&self) -> usize { self.leaves.len() }

    /// Fallible point lookup. Only one leaf page is read (or served from cache).
    pub fn try_get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, BTreeError> {
        if self.leaves.is_empty() { return Ok(None); }
        let pos = self.leaves.partition_point(|leaf| leaf.last_key.as_slice() < key);
        let Some(leaf) = self.leaves.get(pos) else { return Ok(None); };
        if key < leaf.first_key.as_slice() { return Ok(None); }
        let items = self.read_leaf(leaf.page_id)?;
        Ok(items.binary_search_by(|(k, _)| k.as_slice().cmp(key)).ok().map(|i| items[i].1.clone()))
    }

    /// Compatibility convenience wrapper. Panics on an I/O/corruption error; use `try_get` in services.
    pub fn get(&self, key: &[u8]) -> Option<Vec<u8>> { self.try_get(key).expect("IDB B-Tree read failed") }

    pub fn for_each_range(
        &self, lower: Option<&[u8]>, upper: Option<&[u8]>,
        mut visit: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), BTreeError> {
        if let (Some(a), Some(b)) = (lower, upper) { if a > b { return Ok(()); } }
        for leaf in &self.leaves {
            if lower.map_or(false, |v| leaf.last_key.as_slice() < v) { continue; }
            if upper.map_or(false, |v| leaf.first_key.as_slice() > v) { break; }
            for (key, value) in self.read_leaf(leaf.page_id)? {
                if lower.map_or(true, |v| key.as_slice() >= v) && upper.map_or(true, |v| key.as_slice() <= v) {
                    if !visit(&key, &value) { return Ok(()); }
                }
            }
        }
        Ok(())
    }

    pub fn try_range(&self, lower: Option<&[u8]>, upper: Option<&[u8]>) -> Result<Vec<(Vec<u8>, Vec<u8>)>, BTreeError> {
        let mut out = Vec::new();
        self.for_each_range(lower, upper, |key, value| { out.push((key.to_vec(), value.to_vec())); true })?;
        Ok(out)
    }
    /// Compatibility convenience wrapper. Panics on an I/O/corruption error; use `try_range` in services.
    pub fn range(&self, lower: Option<&[u8]>, upper: Option<&[u8]>) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.try_range(lower, upper).expect("IDB B-Tree range read failed")
    }

    pub fn insert(&mut self, key: impl Into<Vec<u8>>, value: impl Into<Vec<u8>>) -> Result<Option<Vec<u8>>, BTreeError> {
        let key = key.into(); let value = value.into(); validate_entry(&key, &value)?;
        let mut entries = self.collect_all()?;
        let previous = entries.insert(key, value);
        self.flush_entries(entries.into_iter().collect())?;
        Ok(previous)
    }
    pub fn replace_all<I, K, V>(&mut self, items: I) -> Result<usize, BTreeError>
    where I: IntoIterator<Item=(K,V)>, K: Into<Vec<u8>>, V: Into<Vec<u8>> {
        let mut entries = std::collections::BTreeMap::new();
        for (key, value) in items { let key=key.into(); let value=value.into(); validate_entry(&key,&value)?; entries.insert(key,value); }
        let count=entries.len(); self.flush_entries(entries.into_iter().collect())?; Ok(count)
    }
    pub fn insert_many<I,K,V>(&mut self, items:I)->Result<usize,BTreeError>
    where I:IntoIterator<Item=(K,V)>,K:Into<Vec<u8>>,V:Into<Vec<u8>> {
        let mut entries=self.collect_all()?; let mut count=0;
        for (key,value) in items { let key=key.into(); let value=value.into(); validate_entry(&key,&value)?; entries.insert(key,value); count+=1; }
        if count>0 { self.flush_entries(entries.into_iter().collect())?; } Ok(count)
    }
    pub fn remove(&mut self,key:&[u8])->Result<Option<Vec<u8>>,BTreeError>{
        let mut entries=self.collect_all()?; let previous=entries.remove(key);
        if previous.is_some(){self.flush_entries(entries.into_iter().collect())?;} Ok(previous)
    }
    pub fn remove_many<'a,I>(&mut self,keys:I)->Result<usize,BTreeError> where I:IntoIterator<Item=&'a [u8]>{
        let mut entries=self.collect_all()?; let mut removed=0;
        for key in keys {if entries.remove(key).is_some(){removed+=1;}}
        if removed>0 {self.flush_entries(entries.into_iter().collect())?;} Ok(removed)
    }

    fn read_leaf(&self, page_id:u32)->Result<Vec<(Vec<u8>,Vec<u8>)>,BTreeError>{
        {
            let mut cache=self.cache.lock().map_err(|_|BTreeError::CachePoisoned)?;
            if let Some(pos)=cache.iter().position(|(id,_)|*id==page_id){
                let item=cache.remove(pos).unwrap(); let result=item.1.clone(); cache.push_front(item); return Ok(result);
            }
        }
        let mut file=File::open(&self.path)?; file.seek(std::io::SeekFrom::Start(PAGE_SIZE as u64 + (page_id as u64-1)*PAGE_SIZE as u64))?;
        let mut page=vec![0u8;PAGE_SIZE]; file.read_exact(&mut page)?;
        let items=decode_leaf_page(page_id,&page)?;
        let mut cache=self.cache.lock().map_err(|_|BTreeError::CachePoisoned)?;
        cache.push_front((page_id,items.clone())); while cache.len()>self.cache_capacity {cache.pop_back();}
        Ok(items)
    }
    fn collect_all(&self)->Result<std::collections::BTreeMap<Vec<u8>,Vec<u8>>,BTreeError>{
        let mut all=std::collections::BTreeMap::new();
        for leaf in &self.leaves {for (k,v) in self.read_leaf(leaf.page_id)? {all.insert(k,v);}}
        Ok(all)
    }
    fn flush_entries(&mut self, entries:Vec<(Vec<u8>,Vec<u8>)>)->Result<(),BTreeError>{
        let map:std::collections::BTreeMap<_,_>=entries.into_iter().collect();
        let pages=build_pages(&map)?; if pages.len()>MAX_PAGES{return Err(BTreeError::Invalid("page count exceeds safety limit".into()));}
        let generation=self.generation.saturating_add(1); let root=pages.last().map(|p|p.0).unwrap_or(0);
        let temp=self.path.with_extension("idb.btree.tmp");
        if let Some(parent)=self.path.parent().filter(|p|!p.as_os_str().is_empty()){fs::create_dir_all(parent)?;}
        {let mut file=OpenOptions::new().create(true).truncate(true).write(true).open(&temp)?;
            let mut header=vec![0u8;PAGE_SIZE]; header[..4].copy_from_slice(MAGIC); header[4]=VERSION;
            header[8..16].copy_from_slice(&generation.to_le_bytes()); header[16..20].copy_from_slice(&(pages.len() as u32).to_le_bytes()); header[20..24].copy_from_slice(&root.to_le_bytes());
            let sum=checksum(&header[..24]); header[24..28].copy_from_slice(&sum.to_le_bytes()); file.write_all(&header)?;
            for (_,page) in &pages{file.write_all(page)?;} file.sync_all()?; }
        if self.path.exists(){
            #[cfg(windows)] {let backup=self.path.with_extension("idb.btree.bak"); if backup.exists(){fs::remove_file(&backup)?;} fs::rename(&self.path,&backup)?;
                if let Err(e)=fs::rename(&temp,&self.path){let _=fs::rename(&backup,&self.path);return Err(BTreeError::Io(e));} let _=fs::remove_file(backup);}
            #[cfg(not(windows))] fs::rename(&temp,&self.path)?;
        } else {fs::rename(&temp,&self.path)?;}
        if let Some(parent)=self.path.parent().filter(|p|!p.as_os_str().is_empty()){if let Ok(dir)=File::open(parent){let _=dir.sync_all();}}
        let (g,r,pc,ec,leaves)=inspect_tree(&self.path)?;
        self.generation=g;self.root_page=r;self.page_count=pc;self.entry_count=ec;self.leaves=leaves;
        self.cache.lock().map_err(|_|BTreeError::CachePoisoned)?.clear(); Ok(())
    }
}

fn validate_entry(key:&[u8],value:&[u8])->Result<(),BTreeError>{
    if key.is_empty()||key.len()>MAX_KEY{return Err(BTreeError::KeyTooLarge);}
    if value.len()>MAX_VALUE{return Err(BTreeError::ValueTooLarge);} Ok(())
}

fn build_pages(entries: &BTreeMap<Vec<u8>, Vec<u8>>) -> Result<Vec<(u32, Vec<u8>)>, BTreeError> {
    let mut pages: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut leaves = Vec::new();
    let mut current = Vec::new();
    let mut used = 0usize;
    for (key, value) in entries {
        let need = 2 + key.len() + 4 + value.len();
        if need > PAGE_SIZE - HEADER_SIZE { return Err(BTreeError::ValueTooLarge); }
        if !current.is_empty() && used + need > PAGE_SIZE - HEADER_SIZE {
            let id = pages.len() as u32 + 1;
            let page = encode_page(id, 0, LEAF, &current)?;
            let max_key = current.last().unwrap().0.clone();
            pages.push((id, page));
            leaves.push(Child { max_key, page_id: id });
            current.clear();
            used = 0;
        }
        current.push((key.clone(), value.clone()));
        used += need;
    }
    if !current.is_empty() {
        let id = pages.len() as u32 + 1;
        let page = encode_page(id, 0, LEAF, &current)?;
        let max_key = current.last().unwrap().0.clone();
        pages.push((id, page));
        leaves.push(Child { max_key, page_id: id });
    }
    if leaves.is_empty() { return Ok(pages); }

    let mut level = 1u8;
    let mut children = leaves;
    while children.len() > 1 {
        let mut next = Vec::new();
        for chunk in children.chunks((PAGE_SIZE - HEADER_SIZE) / (2 + MAX_KEY + 4).min(1024)) {
            let id = pages.len() as u32 + 1;
            let items: Vec<(Vec<u8>, Vec<u8>)> = chunk.iter()
                .map(|child| (child.max_key.clone(), child.page_id.to_le_bytes().to_vec()))
                .collect();
            let page = encode_page(id, level, INTERNAL, &items)?;
            let max_key = chunk.last().unwrap().max_key.clone();
            pages.push((id, page));
            next.push(Child { max_key, page_id: id });
        }
        children = next;
        level = level.saturating_add(1);
        if level > 32 { return Err(BTreeError::Invalid("tree depth exceeds 32 levels".into())); }
    }
    Ok(pages)
}

fn encode_page(
    page_id: u32,
    level: u8,
    kind: u8,
    items: &[(Vec<u8>, Vec<u8>)],
) -> Result<Vec<u8>, BTreeError> {
    let mut page = vec![0u8; PAGE_SIZE];
    page[..4].copy_from_slice(MAGIC);
    page[4] = VERSION;
    page[5] = kind;
    page[6] = level;
    page[8..12].copy_from_slice(&page_id.to_le_bytes());
    page[12..16].copy_from_slice(&(items.len() as u32).to_le_bytes());
    let mut payload = Vec::new();
    for (key, value) in items {
        if key.len() > u16::MAX as usize || value.len() > u32::MAX as usize {
            return Err(BTreeError::ValueTooLarge);
        }
        payload.extend_from_slice(&(key.len() as u16).to_le_bytes());
        payload.extend_from_slice(key);
        payload.extend_from_slice(&(value.len() as u32).to_le_bytes());
        payload.extend_from_slice(value);
    }
    if payload.len() > PAGE_SIZE - HEADER_SIZE { return Err(BTreeError::ValueTooLarge); }
    page[HEADER_SIZE..HEADER_SIZE + payload.len()].copy_from_slice(&payload);
    page[16..20].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    let sum = checksum(&page[..20].iter().copied().chain(payload.iter().copied()).collect::<Vec<_>>());
    page[20..24].copy_from_slice(&sum.to_le_bytes());
    Ok(page)
}

fn inspect_tree(path: &Path) -> Result<(u64,u32,u32,usize,Vec<LeafMeta>), BTreeError> {
    let mut file=File::open(path)?; let len=file.metadata()?.len();
    if len<PAGE_SIZE as u64||len%PAGE_SIZE as u64!=0{return Err(BTreeError::Invalid("file is not a whole number of B-Tree pages".into()));}
    let mut header=vec![0u8;PAGE_SIZE];file.read_exact(&mut header)?;
    if &header[..4]!=MAGIC||header[4]!=VERSION{return Err(BTreeError::Invalid("invalid B-Tree header".into()));}
    if checksum(&header[..24])!=u32::from_le_bytes(header[24..28].try_into().unwrap()){return Err(BTreeError::Invalid("B-Tree header checksum mismatch".into()));}
    let generation=u64::from_le_bytes(header[8..16].try_into().unwrap());
    let page_count=u32::from_le_bytes(header[16..20].try_into().unwrap());
    let root=u32::from_le_bytes(header[20..24].try_into().unwrap());
    if len!=(page_count as u64+1)*PAGE_SIZE as u64{return Err(BTreeError::Invalid("B-Tree page count does not match file length".into()));}
    if (page_count==0&&root!=0)||(page_count>0&&(root==0||root>page_count)){return Err(BTreeError::Invalid("B-Tree root page is invalid".into()));}
    let mut leaves=Vec::new();let mut entry_count=0usize;
    for expected_id in 1..=page_count {
        let mut page=vec![0u8;PAGE_SIZE];file.read_exact(&mut page)?;
        if &page[..4]!=MAGIC||page[4]!=VERSION{return Err(BTreeError::Invalid("invalid B-Tree page header".into()));}
        let id=u32::from_le_bytes(page[8..12].try_into().unwrap());
        if id!=expected_id{return Err(BTreeError::Invalid("B-Tree page sequence mismatch".into()));}
        let kind=page[5];let count=u32::from_le_bytes(page[12..16].try_into().unwrap()) as usize;
        let used=u32::from_le_bytes(page[16..20].try_into().unwrap()) as usize;
        if used>PAGE_SIZE-HEADER_SIZE{return Err(BTreeError::Invalid("B-Tree page payload length is invalid".into()));}
        let payload=&page[HEADER_SIZE..HEADER_SIZE+used];let mut sum_input=page[..20].to_vec();sum_input.extend_from_slice(payload);
        if checksum(&sum_input)!=u32::from_le_bytes(page[20..24].try_into().unwrap()){return Err(BTreeError::Invalid("B-Tree page checksum mismatch".into()));}
        if kind==LEAF {
            let items=decode_leaf_page(id,&page)?;
            if items.len()!=count{return Err(BTreeError::Invalid("B-Tree leaf item count mismatch".into()));}
            if let (Some((first,_)),Some((last,_)))=(items.first(),items.last()){
                if leaves.last().map_or(false,|prior:&LeafMeta|prior.last_key.as_slice()>=first.as_slice()){return Err(BTreeError::Invalid("B-Tree leaf pages are not globally ordered".into()));}
                leaves.push(LeafMeta{page_id:id,first_key:first.clone(),last_key:last.clone()});
            }
            entry_count=entry_count.checked_add(items.len()).ok_or_else(||BTreeError::Invalid("B-Tree entry count overflow".into()))?;
        } else if kind==INTERNAL {
            let mut cursor=0usize;let mut prior:Option<Vec<u8>>=None;
            for _ in 0..count {
                let key_len=take_u16(payload,&mut cursor)? as usize;let key=take(payload,&mut cursor,key_len)?.to_vec();
                let value_len=take_u32(payload,&mut cursor)? as usize;if value_len!=4{return Err(BTreeError::Invalid("invalid B-Tree child reference length".into()));}
                let child=take_u32(payload,&mut cursor)?;
                if key.is_empty()||child==0||child>=id||prior.as_ref().map_or(false,|p|p>=&key){return Err(BTreeError::Invalid("invalid B-Tree internal separator".into()));}
                prior=Some(key);
            }
            if cursor!=payload.len(){return Err(BTreeError::Invalid("trailing B-Tree internal bytes".into()));}
        } else {return Err(BTreeError::Invalid("unknown B-Tree page kind".into()));}
    }
    Ok((generation,root,page_count,entry_count,leaves))
}

fn decode_leaf_page(page_id:u32,page:&[u8])->Result<Vec<(Vec<u8>,Vec<u8>)>,BTreeError>{
    if page.len()!=PAGE_SIZE||&page[..4]!=MAGIC||page[4]!=VERSION||page[5]!=LEAF
        ||u32::from_le_bytes(page[8..12].try_into().unwrap())!=page_id{return Err(BTreeError::Invalid("invalid B-Tree leaf page".into()));}
    let count=u32::from_le_bytes(page[12..16].try_into().unwrap()) as usize;
    let used=u32::from_le_bytes(page[16..20].try_into().unwrap()) as usize;
    if used>PAGE_SIZE-HEADER_SIZE{return Err(BTreeError::Invalid("B-Tree leaf payload length is invalid".into()));}
    let payload=&page[HEADER_SIZE..HEADER_SIZE+used];let mut sum_input=page[..20].to_vec();sum_input.extend_from_slice(payload);
    if checksum(&sum_input)!=u32::from_le_bytes(page[20..24].try_into().unwrap()){return Err(BTreeError::Invalid(format!("B-Tree page checksum mismatch at {page_id}")));}
    let mut cursor=0usize;let mut out=Vec::with_capacity(count);let mut previous:Option<Vec<u8>>=None;
    for _ in 0..count {
        let key_len=take_u16(payload,&mut cursor)? as usize;let key=take(payload,&mut cursor,key_len)?.to_vec();
        let value_len=take_u32(payload,&mut cursor)? as usize;let value=take(payload,&mut cursor,value_len)?.to_vec();
        if key.is_empty()||previous.as_ref().map_or(false,|p|p>=&key){return Err(BTreeError::Invalid("B-Tree leaf keys are not strictly ordered".into()));}
        previous=Some(key.clone());out.push((key,value));
    }
    if cursor!=payload.len(){return Err(BTreeError::Invalid("trailing B-Tree leaf bytes".into()));}
    Ok(out)
}

fn take<'a>(bytes: &'a [u8], cursor: &mut usize, n: usize) -> Result<&'a [u8], BTreeError> {
    let end = cursor.checked_add(n).ok_or_else(|| BTreeError::Invalid("B-Tree length overflow".into()))?;
    if end > bytes.len() { return Err(BTreeError::Invalid("truncated B-Tree page".into())); }
    let result = &bytes[*cursor..end];
    *cursor = end;
    Ok(result)
}
fn take_u16(bytes: &[u8], cursor: &mut usize) -> Result<u16, BTreeError> {
    Ok(u16::from_le_bytes(take(bytes, cursor, 2)?.try_into().unwrap()))
}
fn take_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, BTreeError> {
    Ok(u32::from_le_bytes(take(bytes, cursor, 4)?.try_into().unwrap()))
}
fn checksum(bytes: &[u8]) -> u32 {
    let mut h = 0x811c9dc5u32;
    for b in bytes { h ^= *b as u32; h = h.wrapping_mul(0x01000193); }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    fn path() -> PathBuf {
        let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("iql-btree-{n}.idbt"))
    }

    #[test]
    fn inserts_searches_ranges_and_reopens_multi_level_tree() {
        let p = path();
        let mut tree = DiskBTree::open(&p).unwrap();
        let items = (0..600u32).map(|i| (format!("key-{i:04}").into_bytes(), i.to_le_bytes().to_vec()));
        assert_eq!(tree.insert_many(items).unwrap(), 600);
        assert!(tree.page_count() > 2);
        assert_eq!(tree.get(b"key-0317").unwrap(), 317u32.to_le_bytes().to_vec());
        assert_eq!(tree.range(Some(b"key-0100"), Some(b"key-0109")).len(), 10);
        let mut visited = 0;
        tree.for_each_range(Some(b"key-0100"), Some(b"key-0199"), |_, _| { visited += 1; visited < 3 }).unwrap();
        assert_eq!(visited, 3);
        let reopened = DiskBTree::open(&p).unwrap();
        assert_eq!(reopened.len(), 600);
        assert_eq!(reopened.get(b"key-0599").unwrap(), 599u32.to_le_bytes().to_vec());
        let _ = fs::remove_file(p);
    }

    #[test]
    fn deleting_entries_rebuilds_and_collapses_tree() {
        let p = path();
        let mut tree = DiskBTree::open(&p).unwrap();
        let items = (0..300u32).map(|i| (format!("k-{i:04}").into_bytes(), vec![i as u8]));
        tree.insert_many(items).unwrap();
        let before = tree.page_count();
        let keys: Vec<Vec<u8>> = (0..300u32).map(|i| format!("k-{i:04}").into_bytes()).collect();
        tree.remove_many(keys.iter().map(|key| key.as_slice())).unwrap();
        assert!(tree.page_count() < before);
        assert!(tree.is_empty());
        assert_eq!(tree.page_count(), 0);
        let _ = fs::remove_file(p);
    }

    #[test]
    fn reopened_tree_keeps_only_sparse_directory_and_bounded_page_cache() {
        let p = path();
        let mut tree = DiskBTree::open(&p).unwrap();
        let items = (0..20_000u32).map(|i| (format!("doc-{i:06}").into_bytes(), i.to_le_bytes().to_vec()));
        assert_eq!(tree.insert_many(items).unwrap(), 20_000);
        drop(tree);
        let reopened = DiskBTree::open(&p).unwrap();
        assert_eq!(reopened.len(), 20_000);
        assert!(reopened.leaf_pages_in_directory() < reopened.len());
        for i in 0..20_000u32 {
            let key = format!("doc-{i:06}");
            assert_eq!(reopened.try_get(key.as_bytes()).unwrap().unwrap(), i.to_le_bytes().to_vec());
        }
        assert!(reopened.cached_pages() <= 64);
        let _ = fs::remove_file(p);
    }

    #[test]
    fn fallible_lookup_reports_corruption_in_a_leaf_page() {
        let p = path();
        let mut tree = DiskBTree::open(&p).unwrap();
        tree.insert_many((0..500u32).map(|i| (format!("k-{i:04}").into_bytes(), vec![i as u8]))).unwrap();
        drop(tree);
        let reopened = DiskBTree::open(&p).unwrap();
        let mut bytes = fs::read(&p).unwrap();
        bytes[PAGE_SIZE + HEADER_SIZE] ^= 0x20;
        fs::write(&p, bytes).unwrap();
        assert!(reopened.try_get(b"k-0000").is_err());
        let _ = fs::remove_file(p);
    }

    #[test]
    fn rejects_corrupt_page_checksum() {
        let p = path();
        let mut tree = DiskBTree::open(&p).unwrap();
        tree.insert(b"a".to_vec(), b"one".to_vec()).unwrap();
        let mut bytes = fs::read(&p).unwrap();
        bytes[PAGE_SIZE + HEADER_SIZE] ^= 1;
        fs::write(&p, bytes).unwrap();
        assert!(DiskBTree::open(&p).is_err());
        let _ = fs::remove_file(p);
    }
}

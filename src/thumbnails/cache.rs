//! Bounded thumbnail caches: an in-memory LRU for decoded thumbnails and a
//! size-capped on-disk cache under `$XDG_CACHE_HOME/alloy/thumbnails`.
//!
//! The disk cache is shared by the worker threads; the memory cache lives on
//! the main thread.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::thumbnails::{PixelFormat, Thumbnail, ThumbnailKey};

/// Byte-bounded LRU cache.
pub struct LruCache {
    capacity: usize,
    bytes: usize,
    entries: HashMap<ThumbnailKey, (Rc<Thumbnail>, u64)>,
    order: VecDeque<(ThumbnailKey, u64)>,
    tick: u64,
}

impl LruCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
            tick: 0,
        }
    }

    /// Looks a thumbnail up and marks it as the most recently used.
    pub fn get(&mut self, key: &ThumbnailKey) -> Option<Rc<Thumbnail>> {
        let (thumbnail, _) = self.entries.get(key)?.clone();
        self.tick += 1;
        if let Some(entry) = self.entries.get_mut(key) {
            entry.1 = self.tick;
        }
        self.order.push_back((key.clone(), self.tick));
        Some(thumbnail)
    }

    pub fn insert(&mut self, thumbnail: Rc<Thumbnail>) {
        let key = thumbnail.key.clone();
        let size = thumbnail.pixels.len();
        if size > self.capacity {
            // A single item larger than the whole cache would evict everything.
            return;
        }

        if let Some((old, _)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.pixels.len());
        }

        self.tick += 1;
        self.entries.insert(key.clone(), (thumbnail, self.tick));
        self.order.push_back((key, self.tick));
        self.bytes += size;
        self.evict();
    }

    fn evict(&mut self) {
        while self.bytes > self.capacity {
            let Some((key, tick)) = self.order.pop_front() else {
                break;
            };
            let is_current = self
                .entries
                .get(&key)
                .map(|(_, current)| *current == tick)
                .unwrap_or(false);
            if is_current && let Some((thumbnail, _)) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(thumbnail.pixels.len());
            }
        }
    }
}

/// Size-capped cache of raw decoded thumbnails on disk.
pub struct DiskCache {
    root: PathBuf,
    capacity: u64,
    writes: AtomicU64,
}

const MAGIC: &[u8; 4] = b"AFMT";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 28;

impl DiskCache {
    pub fn new(root: PathBuf, capacity: u64) -> Self {
        Self {
            root,
            capacity,
            writes: AtomicU64::new(0),
        }
    }

    pub fn get(&self, key: &ThumbnailKey) -> Option<Thumbnail> {
        let data = fs::read(self.file_path(key)).ok()?;
        if data.len() < HEADER_LEN || &data[0..4] != MAGIC || data[4] != VERSION {
            return None;
        }

        let format = match data[5] {
            0 => PixelFormat::Straight,
            1 => PixelFormat::Premultiplied,
            _ => return None,
        };
        let width = u32::from_le_bytes(data[8..12].try_into().ok()?);
        let height = u32::from_le_bytes(data[12..16].try_into().ok()?);
        let mtime = i64::from_le_bytes(data[16..24].try_into().ok()?);
        let size_px = u32::from_le_bytes(data[24..28].try_into().ok()?);

        // Guard against stale entries and hash collisions.
        if mtime != key.mtime || size_px != key.size_px {
            return None;
        }
        let expected = width as usize * height as usize * 4;
        if expected == 0 || data.len() != HEADER_LEN + expected {
            return None;
        }

        Some(Thumbnail {
            key: key.clone(),
            width,
            height,
            format,
            pixels: data[HEADER_LEN..].to_vec(),
        })
    }

    pub fn put(&self, thumbnail: &Thumbnail) {
        if fs::create_dir_all(&self.root).is_err() {
            return;
        }

        let mut data = Vec::with_capacity(HEADER_LEN + thumbnail.pixels.len());
        data.extend_from_slice(MAGIC);
        data.push(VERSION);
        data.push(match thumbnail.format {
            PixelFormat::Straight => 0,
            PixelFormat::Premultiplied => 1,
        });
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(&thumbnail.width.to_le_bytes());
        data.extend_from_slice(&thumbnail.height.to_le_bytes());
        data.extend_from_slice(&thumbnail.key.mtime.to_le_bytes());
        data.extend_from_slice(&thumbnail.key.size_px.to_le_bytes());
        data.extend_from_slice(&thumbnail.pixels);

        if fs::write(self.file_path(&thumbnail.key), data).is_err() {
            return;
        }

        let writes = self.writes.fetch_add(1, Ordering::Relaxed);
        if writes.is_multiple_of(128) {
            self.prune();
        }
    }

    fn file_path(&self, key: &ThumbnailKey) -> PathBuf {
        self.root.join(format!("{:016x}.afmt", hash_key(key)))
    }

    fn prune(&self) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = entries
            .flatten()
            .filter_map(|entry| {
                let metadata = entry.metadata().ok()?;
                if !metadata.is_file() {
                    return None;
                }
                Some((entry.path(), metadata.len(), metadata.modified().ok()?))
            })
            .collect();

        let total: u64 = files.iter().map(|(_, len, _)| *len).sum();
        if total <= self.capacity {
            return;
        }

        files.sort_by_key(|(_, _, modified)| *modified);
        let target = self.capacity / 10 * 9;
        let mut remaining = total;
        for (path, len, _) in files {
            if remaining <= target {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                remaining = remaining.saturating_sub(len);
            }
        }
    }
}

fn hash_key(key: &ThumbnailKey) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.path.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    for byte in key.mtime.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    for byte in key.size_px.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn thumbnail(path: &str, size: usize) -> Rc<Thumbnail> {
        Rc::new(Thumbnail {
            key: ThumbnailKey::new(PathBuf::from(path), 0, 32),
            width: (size / 4) as u32,
            height: 1,
            format: PixelFormat::Straight,
            pixels: vec![0x7f; size],
        })
    }

    #[test]
    fn lru_evicts_the_least_recently_used() {
        let mut cache = LruCache::new(8);

        let a = thumbnail("/a", 4);
        let b = thumbnail("/b", 4);
        cache.insert(a.clone());
        cache.insert(b.clone());
        assert_eq!(cache.entries.len(), 2);

        // Touch `a` so `b` becomes the oldest entry.
        assert!(cache.get(&a.key).is_some());

        let c = thumbnail("/c", 4);
        cache.insert(c.clone());

        assert!(cache.get(&a.key).is_some());
        assert!(cache.get(&b.key).is_none());
        assert!(cache.get(&c.key).is_some());
        assert_eq!(cache.bytes, 8);
    }

    #[test]
    fn lru_skips_items_larger_than_the_cache() {
        let mut cache = LruCache::new(4);
        cache.insert(thumbnail("/big", 16));

        assert_eq!(cache.entries.len(), 0);
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn lru_replacing_the_same_key_does_not_double_count() {
        let mut cache = LruCache::new(16);
        cache.insert(thumbnail("/a", 4));
        cache.insert(thumbnail("/a", 4));

        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, 4);
    }

    #[test]
    fn disk_cache_round_trips() {
        let dir = tempdir().unwrap();
        let cache = DiskCache::new(dir.path().to_path_buf(), 1024 * 1024);
        let thumbnail = thumbnail("/a", 16);

        cache.put(&thumbnail);
        let loaded = cache.get(&thumbnail.key).unwrap();

        assert_eq!(loaded.width, thumbnail.width);
        assert_eq!(loaded.height, thumbnail.height);
        assert_eq!(loaded.format, thumbnail.format);
        assert_eq!(loaded.pixels, thumbnail.pixels);
    }

    #[test]
    fn disk_cache_rejects_mismatched_keys_and_corruption() {
        let dir = tempdir().unwrap();
        let cache = DiskCache::new(dir.path().to_path_buf(), 1024 * 1024);
        let thumbnail = thumbnail("/a", 16);
        cache.put(&thumbnail);

        let other = ThumbnailKey::new(PathBuf::from("/a"), 99, 32);
        assert!(cache.get(&other).is_none());

        let path = cache.file_path(&thumbnail.key);
        fs::write(&path, b"garbage").unwrap();
        assert!(cache.get(&thumbnail.key).is_none());
    }

    #[test]
    fn disk_cache_prunes_to_its_capacity() {
        let dir = tempdir().unwrap();
        let cache = DiskCache::new(dir.path().to_path_buf(), 64);

        for index in 0..4 {
            let thumbnail = thumbnail(&format!("/{index}"), 32);
            cache.put(&thumbnail);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cache.prune();

        let total: u64 = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.metadata().unwrap().len())
            .sum();
        assert!(total <= 64, "cache kept {total} bytes");
    }
}

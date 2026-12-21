//! Asynchronous thumbnail generation with bounded caches.
//!
//! Only rows that are actually visible request thumbnails. Workers decode
//! images and hand raw RGBA bytes back to the main thread through an async
//! channel; GDK textures are created in the UI layer.

pub mod cache;
pub mod worker;

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crate::thumbnails::cache::{DiskCache, LruCache};
use crate::thumbnails::worker::JobQueue;

const WORKERS: usize = 2;

/// Identifies a thumbnail: source file, modification time and requested size.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbnailKey {
    pub path: PathBuf,
    pub mtime: i64,
    pub size_px: u32,
}

impl ThumbnailKey {
    pub fn new(path: PathBuf, mtime: i64, size_px: u32) -> Self {
        Self {
            path,
            mtime,
            size_px: size_px.max(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Straight,
    Premultiplied,
}

/// A decoded image, tightly packed as RGBA8.
#[derive(Debug)]
pub struct Thumbnail {
    pub key: ThumbnailKey,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub pixels: Vec<u8>,
}

impl Thumbnail {
    pub fn stride(&self) -> i32 {
        (self.width * 4) as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Low,
    Normal,
    High,
}

/// What the workers send back: either a decoded thumbnail or the error.
pub struct ThumbnailResult {
    pub key: ThumbnailKey,
    pub thumbnail: Result<Thumbnail, String>,
}

/// Main-thread handle to the thumbnail pipeline and its memory cache.
pub struct Service {
    memory: RefCell<LruCache>,
    queue: Arc<JobQueue>,
    results: async_channel::Receiver<ThumbnailResult>,
    pending: RefCell<HashSet<ThumbnailKey>>,
    failed: RefCell<HashSet<ThumbnailKey>>,
}

impl Service {
    /// Constructor with explicit limits, used by the app and by tests.
    pub fn with_cache_dir(
        cache_dir: PathBuf,
        memory_capacity: usize,
        disk_capacity: u64,
    ) -> Rc<Self> {
        let disk = Arc::new(DiskCache::new(cache_dir, disk_capacity));
        let queue = Arc::new(JobQueue::new());
        let (sender, results) = async_channel::unbounded();
        worker::start_workers(WORKERS, Arc::clone(&queue), sender, disk);

        Rc::new(Self {
            memory: RefCell::new(LruCache::new(memory_capacity)),
            queue,
            results,
            pending: RefCell::new(HashSet::new()),
            failed: RefCell::new(HashSet::new()),
        })
    }

    /// Returns a cached thumbnail without scheduling any work.
    pub fn cached(&self, key: &ThumbnailKey) -> Option<Rc<Thumbnail>> {
        self.memory.borrow_mut().get(key)
    }

    /// Schedules a decode unless it is cached, queued or known to fail.
    pub fn request(&self, key: ThumbnailKey, priority: Priority) {
        if self.memory.borrow_mut().get(&key).is_some() {
            return;
        }
        if self.failed.borrow().contains(&key) {
            return;
        }
        if !self.pending.borrow_mut().insert(key.clone()) {
            return;
        }
        self.queue.push(worker::Job { key }, priority);
    }

    /// Consumes a worker result. Returns the thumbnail when it decoded.
    pub fn accept(&self, result: ThumbnailResult) -> Option<Rc<Thumbnail>> {
        self.pending.borrow_mut().remove(&result.key);
        match result.thumbnail {
            Ok(thumbnail) => {
                self.failed.borrow_mut().remove(&result.key);
                let thumbnail = Rc::new(thumbnail);
                self.memory.borrow_mut().insert(Rc::clone(&thumbnail));
                Some(thumbnail)
            }
            Err(_) => {
                self.failed.borrow_mut().insert(result.key);
                None
            }
        }
    }

    pub fn results(&self) -> async_channel::Receiver<ThumbnailResult> {
        self.results.clone()
    }

    /// Drops a queued request, e.g. when its row scrolled out of view. A job
    /// that is already being decoded finishes and lands in the cache.
    pub fn cancel(&self, key: &ThumbnailKey) {
        self.pending.borrow_mut().remove(key);
        self.queue.remove(key);
    }
}

/// Whether an extension is one of the formats the thumbnailer handles.
pub fn is_image_path(path: &Path) -> bool {
    let Some(extension) = path.extension() else {
        return false;
    };
    matches!(
        extension.to_string_lossy().to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg"
    )
}

/// Pixel size to decode for a cell of `logical` px on a `scale`-factor
/// display, capped by `max_px`.
pub fn thumbnail_px(logical: i32, scale: i32, max_px: u32) -> u32 {
    ((logical.max(1) * scale.max(1)) as u32).min(max_px).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    #[test]
    fn recognises_image_extensions() {
        assert!(is_image_path(Path::new("photo.JPG")));
        assert!(is_image_path(Path::new("icon.svg")));
        assert!(!is_image_path(Path::new("notes.txt")));
        assert!(!is_image_path(Path::new("no-extension")));
    }

    #[test]
    fn thumbnail_px_scales_and_caps() {
        assert_eq!(thumbnail_px(24, 1, 256), 24);
        assert_eq!(thumbnail_px(24, 2, 256), 48);
        assert_eq!(thumbnail_px(64, 2, 256), 128);
        assert_eq!(thumbnail_px(64, 2, 32), 32);
        assert_eq!(thumbnail_px(0, 0, 256), 1);
    }

    #[test]
    fn service_decodes_and_caches_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::with_cache_dir(dir.path().join("cache"), 1 << 20, 1 << 20);
        let key = ThumbnailKey::new(fixture("red.png"), 0, 8);

        service.request(key.clone(), Priority::High);
        let result = service.results().recv_blocking().unwrap();
        let thumbnail = service.accept(result).expect("decode should succeed");

        assert_eq!(thumbnail.width, 8);
        assert_eq!(thumbnail.height, 4);
        assert!(service.cached(&key).is_some());
    }

    #[test]
    fn service_reuses_the_disk_cache_across_instances() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("cache");
        let source = dir.path().join("image.png");
        std::fs::copy(fixture("red.png"), &source).unwrap();
        let key = ThumbnailKey::new(source.clone(), 1234, 8);

        let first = Service::with_cache_dir(cache_dir.clone(), 1 << 20, 1 << 20);
        first.request(key.clone(), Priority::High);
        let result = first.results().recv_blocking().unwrap();
        first.accept(result).expect("first decode should succeed");
        drop(first);

        // Corrupt the source: only the disk cache can satisfy the next request.
        std::fs::write(&source, b"garbage").unwrap();

        let second = Service::with_cache_dir(cache_dir, 1 << 20, 1 << 20);
        second.request(key, Priority::High);
        let result = second.results().recv_blocking().unwrap();
        let thumbnail = second.accept(result).expect("disk cache should be used");

        assert_eq!(thumbnail.width, 8);
    }
}

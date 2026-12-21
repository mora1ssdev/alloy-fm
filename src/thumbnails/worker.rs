//! Priority queue and worker threads for thumbnail decoding.
//!
//! Two workers at most: enough to keep the UI fed without competing with the
//! rest of the desktop for CPU. Results are raw RGBA buffers; creating GDK
//! textures stays on the main thread.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use gtk::gdk_pixbuf;

use crate::thumbnails::cache::DiskCache;
use crate::thumbnails::{PixelFormat, Priority, Thumbnail, ThumbnailKey, ThumbnailResult};

/// Absolute cap, so a malicious header cannot allocate absurd amounts of memory.
const MAX_DECODE_PIXELS: u64 = 120_000_000;
/// Formats that gdk-pixbuf can scale while decoding (JPEG) may be larger;
/// the others are decoded fully before scaling.
const NON_SCALING_DECODE_PIXELS: u64 = 32_000_000;

pub struct Job {
    pub key: ThumbnailKey,
}

#[derive(Default)]
struct Queues {
    high: VecDeque<Job>,
    normal: VecDeque<Job>,
    low: VecDeque<Job>,
}

/// Shared bounded work queue consumed by the worker threads.
pub struct JobQueue {
    queues: Mutex<Queues>,
    available: Condvar,
}

impl JobQueue {
    pub fn new() -> Self {
        Self {
            queues: Mutex::new(Queues::default()),
            available: Condvar::new(),
        }
    }

    pub fn push(&self, job: Job, priority: Priority) {
        let mut queues = self.queues.lock().unwrap();
        match priority {
            Priority::High => queues.high.push_back(job),
            Priority::Normal => queues.normal.push_back(job),
            Priority::Low => queues.low.push_back(job),
        }
        drop(queues);
        self.available.notify_one();
    }

    fn pop(&self) -> Job {
        let mut queues = self.queues.lock().unwrap();
        loop {
            if let Some(job) = queues
                .high
                .pop_front()
                .or_else(|| queues.normal.pop_front())
                .or_else(|| queues.low.pop_front())
            {
                return job;
            }
            queues = self.available.wait(queues).unwrap();
        }
    }

    /// Forgets queued jobs for `key`.
    pub fn remove(&self, key: &ThumbnailKey) {
        let mut queues = self.queues.lock().unwrap();
        queues.high.retain(|job| &job.key != key);
        queues.normal.retain(|job| &job.key != key);
        queues.low.retain(|job| &job.key != key);
    }
}

/// Spawns `count` detached workers. They exit when the result channel closes.
pub fn start_workers(
    count: usize,
    queue: Arc<JobQueue>,
    results: async_channel::Sender<ThumbnailResult>,
    disk: Arc<DiskCache>,
) {
    for _ in 0..count {
        let queue = Arc::clone(&queue);
        let results = results.clone();
        let disk = Arc::clone(&disk);
        thread::spawn(move || {
            loop {
                let job = queue.pop();
                let thumbnail = load(&job.key, &disk);
                if results
                    .send_blocking(ThumbnailResult {
                        key: job.key,
                        thumbnail,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
    }
}

fn load(key: &ThumbnailKey, disk: &DiskCache) -> Result<Thumbnail, String> {
    if let Some(thumbnail) = disk.get(key) {
        return Ok(thumbnail);
    }
    let started = std::time::Instant::now();
    let thumbnail = decode(key)?;
    if crate::tracing() {
        crate::mark(&format!(
            "decoded {} px in {:?}",
            key.size_px,
            started.elapsed()
        ));
    }
    disk.put(&thumbnail);
    Ok(thumbnail)
}

/// Decodes `key.path` to at most `key.size_px` on the longest side.
fn decode(key: &ThumbnailKey) -> Result<Thumbnail, String> {
    let max = key.size_px.max(1);
    if is_svg(&key.path) {
        decode_svg(key, max)
    } else {
        decode_pixbuf(key, max)
    }
}

fn is_svg(path: &Path) -> bool {
    path.extension()
        .map(|extension| extension.eq_ignore_ascii_case("svg"))
        .unwrap_or(false)
}

fn decode_pixbuf(key: &ThumbnailKey, max: u32) -> Result<Thumbnail, String> {
    let Some((format, width, height)) = gdk_pixbuf::Pixbuf::file_info(&key.path) else {
        return Err("unsupported image format".to_string());
    };

    let scalable = format
        .name()
        .is_some_and(|name| matches!(name.as_str(), "jpeg" | "jpg"));
    let limit = if scalable {
        MAX_DECODE_PIXELS
    } else {
        NON_SCALING_DECODE_PIXELS
    };
    if (width.max(0) as u64) * (height.max(0) as u64) > limit {
        return Err("image dimensions exceed the decode limit".to_string());
    }

    let pixbuf = gdk_pixbuf::Pixbuf::from_file_at_scale(&key.path, max as i32, max as i32, true)
        .map_err(|error| error.to_string())?;

    Ok(pixbuf_to_thumbnail(key, &pixbuf))
}

fn pixbuf_to_thumbnail(key: &ThumbnailKey, pixbuf: &gdk_pixbuf::Pixbuf) -> Thumbnail {
    let width = pixbuf.width().max(1) as u32;
    let height = pixbuf.height().max(1) as u32;
    let channels = pixbuf.n_channels() as usize;
    let has_alpha = pixbuf.has_alpha();
    let stride = pixbuf.rowstride() as usize;
    let mut pixels = vec![0_u8; width as usize * height as usize * 4];

    if let Some(bytes) = pixbuf.pixel_bytes() {
        let data: &[u8] = bytes.as_ref();
        for y in 0..height as usize {
            let Some(row) = data.get(y * stride..y * stride + width as usize * channels) else {
                continue;
            };
            for x in 0..width as usize {
                let Some(source) = row.get(x * channels..(x + 1) * channels) else {
                    continue;
                };
                let target = &mut pixels[(y * width as usize + x) * 4..][..4];
                target[0] = source[0];
                target[1] = source[1];
                target[2] = source[2];
                target[3] = if has_alpha { source[3] } else { 255 };
            }
        }
    }

    Thumbnail {
        key: key.clone(),
        width,
        height,
        format: PixelFormat::Straight,
        pixels,
    }
}

fn decode_svg(key: &ThumbnailKey, max: u32) -> Result<Thumbnail, String> {
    let data = std::fs::read(&key.path).map_err(|error| error.to_string())?;
    let tree = resvg::usvg::Tree::from_data(
        &data,
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
    .map_err(|error| error.to_string())?;

    let size = tree.size();
    let source_width = size.width().max(1.0);
    let source_height = size.height().max(1.0);
    let scale = max as f32 / source_width.max(source_height);

    let width = ((source_width * scale).round() as u32).max(1);
    let height = ((source_height * scale).round() as u32).max(1);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| "cannot allocate the SVG pixmap".to_string())?;

    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    Ok(Thumbnail {
        key: key.clone(),
        width,
        height,
        format: PixelFormat::Premultiplied,
        pixels: pixmap.data().to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    fn decode_fixture(name: &str, size_px: u32) -> Thumbnail {
        decode(&ThumbnailKey::new(fixture(name), 0, size_px)).unwrap()
    }

    fn assert_red(thumbnail: &Thumbnail) {
        let pixel = &thumbnail.pixels[..4];
        assert!(
            pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60,
            "expected red, got {pixel:?}"
        );
        assert_eq!(pixel[3], 255);
    }

    #[test]
    fn decodes_all_supported_raster_formats() {
        for name in ["red.png", "red.jpg", "red.webp", "red.gif", "red.bmp"] {
            let thumbnail = decode_fixture(name, 8);
            assert_eq!(thumbnail.width, 8, "{name}");
            assert_eq!(thumbnail.height, 4, "{name}");
            assert_eq!(
                thumbnail.pixels.len(),
                (thumbnail.width * thumbnail.height * 4) as usize,
                "{name}"
            );
            assert_red(&thumbnail);
        }
    }

    #[test]
    fn decodes_svg() {
        let thumbnail = decode_fixture("red.svg", 8);
        assert_eq!(thumbnail.width, 8);
        assert_eq!(thumbnail.height, 4);
        assert_red(&thumbnail);

        // Vectors scale up sharply.
        let larger = decode_fixture("red.svg", 32);
        assert_eq!(larger.width, 32);
        assert_eq!(larger.height, 16);
    }

    #[test]
    fn keeps_alpha() {
        let thumbnail = decode_fixture("alpha.png", 8);
        assert!(
            thumbnail
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] < 255)
        );
    }

    #[test]
    fn rejects_broken_files() {
        let key = ThumbnailKey::new(fixture("broken.png"), 0, 32);
        assert!(decode(&key).is_err());
    }

    #[test]
    fn rejects_images_over_the_decode_limit() {
        // A BMP header claiming 100000x100000 pixels: rejected before decoding.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.bmp");
        let mut header = vec![0_u8; 54];
        header[0..2].copy_from_slice(b"BM");
        header[2..6].copy_from_slice(&u32::MAX.to_le_bytes());
        header[10..14].copy_from_slice(&54_u32.to_le_bytes());
        header[14..18].copy_from_slice(&40_u32.to_le_bytes());
        header[18..22].copy_from_slice(&100_000_i32.to_le_bytes());
        header[22..26].copy_from_slice(&100_000_i32.to_le_bytes());
        header[26..28].copy_from_slice(&1_u16.to_le_bytes());
        header[28..30].copy_from_slice(&24_u16.to_le_bytes());
        std::fs::write(&path, header).unwrap();

        let key = ThumbnailKey::new(path, 0, 32);
        assert!(decode(&key).is_err());
    }
}

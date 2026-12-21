# Performance

Measured with the release build (`cargo build --release`, LTO, stripped).

## Environment

- CachyOS Linux in a QEMU VM, Hyprland on Wayland, 1920x1080 @ 1x
- No GPU acceleration: Vulkan fails, Mesa falls back to software GL (llvmpipe)
- GTK 4.24.2, Rust 1.100.1
- Window tiled by Hyprland at roughly 954x1016

Numbers from a GPU-less VM are dominated by the renderer, so both renderer
configurations are reported.

## How to measure

```sh
# RSS, thread count and idle CPU (5 s sample)
GSK_RENDERER=cairo SAMPLE=5 scripts/measure.sh /path/to/dir

# Startup and thumbnail timing marks
ALLOY_TRACE=1 GSK_RENDERER=cairo ./target/release/alloy-fm /path/to/dir
```

`ALLOY_TRACE` prints timestamped marks for window presentation, directory
loading and thumbnail decoding, and never allocates when unset.

## Startup

| Mark | Time |
|---|---|
| Window presented | 325–420 ms |
| Directory loaded (49 entries) | 350–465 ms |
| Directory loaded (10 000 entries) | 540 ms |

The range is run-to-run variance on the VM. The budget target is 300 ms and
the accepted limit 500 ms.

## Memory and idle CPU

| Configuration | RSS | Threads | Idle CPU |
|---|---|---|---|
| `GSK_RENDERER=cairo`, 49 entries with images | **71 MiB** | 11 | **0.00 %** |
| `GSK_RENDERER=cairo`, 10 000 entries | **85 MiB** | 10 | **0.00 %** |
| Default software GL, 49 entries | 228 MiB | 42 | 0.20 % |

The file manager's own data structures are small; llvmpipe's buffers and
worker threads explain the difference between the two renderer rows. On real
GPU hardware the GL path does not need those software buffers.

The 75 MiB limit is met for a normal directory and exceeded by the 10k-entry
directory (85 MiB). The GTK + Mesa floor in this environment is already around
70 MiB, so there is little headroom at 55 MiB; this stays an open item.

## Thumbnails

- A 200-image directory now decodes **27** thumbnails at startup instead of
  200. The 27 correspond to the rows actually inside the viewport.
- In list mode the hidden grid view no longer decodes 64 px thumbnails (the
  grid is only attached when first shown).
- Decode times for the tiny 16x8 test fixtures: 35–50 ms for the first decodes
  (cold gdk-pixbuf loaders), then 1–8 ms at 24 px. These fixtures are not
  representative of real photos; the numbers are recorded as a baseline.
- Disk cache and memory LRU are bounded (256 MB / 32 MB by default) and are
  covered by unit tests.

## HiDPI and Wayland

- `GDK_BACKEND=wayland` starts and runs correctly (no X11 dependency).
- `GDK_SCALE=2` is ignored under Wayland; the compositor owns the scale. The
  scale-aware pixel math is unit-tested (`thumbnail_px`), but a real 2x test
  needs a scaled output, which this VM does not have.

## File monitoring

GIO's directory monitor (inotify, used by `GtkDirectoryList`) was verified
end-to-end: creating a new image in the directory being displayed caused a
reload and a thumbnail for it without any manual refresh.

## Findings fixed during M6

1. The hidden grid view was still binding rows and decoding 64 px thumbnails
   in list mode. The grid is now attached lazily.
2. GTK binds rows that are outside the viewport during initial layout. Thumbnail
   requests are now deferred until the cell has an allocation and lies inside
   the window, and are retried for a few frames (200 → 27 decodes).
3. A slow async navigation could override a newer one. Navigation now carries
   a generation token and stale results are discarded.
4. The thumbnail target map kept stale weak references across directories. It
   is cleared when the directory changes.

## Budget status

| Budget | Result |
|---|---|
| Binary ≤ 12 MB | **2.1 MB** |
| Idle CPU ~0 % | **0.00 %** (cairo) |
| RSS ≤ 55/75 MiB | 71 MiB normal dir; 85 MiB at 10k |
| Startup ≤ 300/500 ms | 325–420 ms presented |
| Main thread never blocked | I/O off-thread; small syscalls only |

## Known limits

- Single runs on a VM without GPU; numbers are indicative, not a benchmark suite.
- Thumbnail decode times use tiny fixtures.
- The 10k-entry memory usage deserves another look (GIO `FileInfo` objects).

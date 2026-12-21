//! File operations: copy, move, trash and delete.
//!
//! Multi-item and recursive work runs on a worker thread and reports events
//! through an async channel consumed by the main loop, so the UI never
//! blocks. Single metadata operations (rename, mkdir, create) are cheap
//! syscalls handled directly by the UI layer.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use gtk::gio;
use gtk::prelude::*;

/// Linux `EXDEV`: rename across filesystems is not possible.
const EXDEV: i32 = 18;
const COPY_BUFFER: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Move,
    Trash,
    Delete,
}

/// What to do when a destination already exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Replace,
    Skip,
    KeepBoth,
    Cancel,
}

#[derive(Debug)]
pub enum OpEvent {
    /// The listed destinations already exist; the worker waits for a policy.
    Conflicts(Vec<PathBuf>),
    Progress {
        done: u64,
        total: u64,
        current: PathBuf,
    },
    Finished(Summary),
}

#[derive(Debug, Default)]
pub struct Summary {
    pub succeeded: usize,
    pub errors: Vec<(PathBuf, String)>,
    pub cancelled: bool,
}

/// Handle for a running operation.
pub struct Operation {
    pub cancel: Arc<AtomicBool>,
    /// Where the conflict policy is sent once the user decides.
    pub policy: mpsc::Sender<ConflictChoice>,
}

#[derive(Debug)]
enum OpError {
    Cancelled,
    Failed(String),
}

/// Starts `kind` on a worker thread, streaming [`OpEvent`]s into `events`.
pub fn spawn(
    kind: OpKind,
    sources: Vec<PathBuf>,
    destination: Option<PathBuf>,
    events: async_channel::Sender<OpEvent>,
) -> Operation {
    let cancel = Arc::new(AtomicBool::new(false));
    let thread_cancel = Arc::clone(&cancel);
    let (policy_tx, policy_rx) = mpsc::channel();

    thread::spawn(move || {
        let summary = match kind {
            OpKind::Copy | OpKind::Move => run_transfer(
                kind,
                &sources,
                destination.as_deref(),
                &events,
                &policy_rx,
                &thread_cancel,
            ),
            OpKind::Trash | OpKind::Delete => run_removal(kind, &sources, &events, &thread_cancel),
        };
        let _ = events.send_blocking(OpEvent::Finished(summary));
    });

    Operation {
        cancel,
        policy: policy_tx,
    }
}

fn run_transfer(
    kind: OpKind,
    sources: &[PathBuf],
    destination: Option<&Path>,
    events: &async_channel::Sender<OpEvent>,
    policy_rx: &mpsc::Receiver<ConflictChoice>,
    cancel: &AtomicBool,
) -> Summary {
    let mut summary = Summary::default();
    let Some(destination) = destination else {
        return summary;
    };

    let sizes: Vec<u64> = sources.iter().map(|source| path_size(source)).collect();
    let total: u64 = sizes.iter().sum();
    let mut progress = Progress::new(events.clone(), total);

    let conflicts: Vec<PathBuf> = sources
        .iter()
        .filter_map(|source| {
            let name = source.file_name()?;
            let target = destination.join(name);
            fs::symlink_metadata(&target).ok().map(|_| target)
        })
        .collect();

    let policy = if conflicts.is_empty() {
        ConflictChoice::Replace
    } else {
        if events.send_blocking(OpEvent::Conflicts(conflicts)).is_err() {
            summary.cancelled = true;
            return summary;
        }
        match policy_rx.recv() {
            Ok(choice) => choice,
            Err(_) => ConflictChoice::Cancel,
        }
    };

    if policy == ConflictChoice::Cancel {
        summary.cancelled = true;
        return summary;
    }

    for (source, size) in sources.iter().zip(sizes) {
        if cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }

        let Some(name) = source.file_name() else {
            continue;
        };
        let target = destination.join(name);
        progress.set_current(source);

        let source_is_dir = fs::symlink_metadata(source)
            .map(|meta| meta.is_dir())
            .unwrap_or(false);
        if source_is_dir && target.starts_with(source) {
            summary.errors.push((
                source.clone(),
                "cannot copy a folder into itself".to_string(),
            ));
            continue;
        }

        let result = match kind {
            OpKind::Move => move_entry(source, &target, policy, cancel, size, &mut |bytes| {
                progress.add(bytes);
            }),
            _ => copy_entry(source, &target, policy, cancel, &mut |bytes| {
                progress.add(bytes);
            }),
        };

        match result {
            Ok(()) => summary.succeeded += 1,
            Err(OpError::Cancelled) => {
                summary.cancelled = true;
                break;
            }
            Err(OpError::Failed(message)) => summary.errors.push((source.clone(), message)),
        }
        progress.emit();
    }

    summary
}

fn run_removal(
    kind: OpKind,
    sources: &[PathBuf],
    events: &async_channel::Sender<OpEvent>,
    cancel: &AtomicBool,
) -> Summary {
    let mut summary = Summary::default();
    let mut progress = Progress::new(events.clone(), sources.len() as u64);

    for source in sources {
        if cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }
        progress.set_current(source);

        let result = match kind {
            OpKind::Trash => gio::File::for_path(source)
                .trash(None::<&gio::Cancellable>)
                .map_err(|error| error.to_string()),
            _ => remove_path(source).map_err(|error| error.to_string()),
        };

        match result {
            Ok(()) => summary.succeeded += 1,
            Err(message) => summary.errors.push((source.clone(), message)),
        }
        progress.add(1);
        progress.emit();
    }

    summary
}

/// Copies `src` to `dst`, honouring `policy` when the destination exists.
fn copy_entry<F: FnMut(u64)>(
    src: &Path,
    dst: &Path,
    policy: ConflictChoice,
    cancel: &AtomicBool,
    on_bytes: &mut F,
) -> Result<(), OpError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(OpError::Cancelled);
    }

    let metadata = fs::symlink_metadata(src).map_err(|error| failed(src, error))?;
    let mut target = dst.to_path_buf();

    if fs::symlink_metadata(&target).is_ok() {
        if target.as_path() == src {
            match policy {
                ConflictChoice::KeepBoth => target = unique_destination(&target),
                // Replacing an item with itself would destroy the source.
                ConflictChoice::Replace | ConflictChoice::Skip => return Ok(()),
                ConflictChoice::Cancel => return Err(OpError::Cancelled),
            }
        } else {
            match policy {
                ConflictChoice::Skip => return Ok(()),
                ConflictChoice::KeepBoth => target = unique_destination(&target),
                ConflictChoice::Replace => {
                    let target_is_dir = fs::symlink_metadata(&target)
                        .map(|meta| meta.is_dir())
                        .unwrap_or(false);
                    if metadata.is_dir() && target_is_dir {
                        // Merge into the existing directory.
                    } else if !metadata.is_dir() && target_is_dir {
                        return Err(OpError::Failed(format!(
                            "{}: destination is a directory",
                            target.display()
                        )));
                    } else {
                        remove_path(&target).map_err(|error| failed(&target, error))?;
                    }
                }
                ConflictChoice::Cancel => return Err(OpError::Cancelled),
            }
        }
    }

    if metadata.is_dir() {
        fs::create_dir_all(&target).map_err(|error| failed(&target, error))?;
        let entries = fs::read_dir(src).map_err(|error| failed(src, error))?;
        for entry in entries {
            let entry = entry.map_err(|error| failed(src, error))?;
            let child_src = entry.path();
            let child_dst = target.join(entry.file_name());
            copy_entry(&child_src, &child_dst, policy, cancel, on_bytes)?;
        }
        fs::set_permissions(&target, metadata.permissions())
            .map_err(|error| failed(&target, error))?;
    } else if metadata.file_type().is_symlink() {
        let link = fs::read_link(src).map_err(|error| failed(src, error))?;
        symlink(link, &target).map_err(|error| failed(&target, error))?;
    } else {
        copy_file(src, &target, cancel, on_bytes)?;
        fs::set_permissions(&target, metadata.permissions())
            .map_err(|error| failed(&target, error))?;
    }

    Ok(())
}

fn copy_file<F: FnMut(u64)>(
    src: &Path,
    dst: &Path,
    cancel: &AtomicBool,
    on_bytes: &mut F,
) -> Result<(), OpError> {
    let mut input = fs::File::open(src).map_err(|error| failed(src, error))?;
    let mut output = fs::File::create(dst).map_err(|error| failed(dst, error))?;
    let mut buffer = vec![0_u8; COPY_BUFFER];

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(output);
            let _ = fs::remove_file(dst);
            return Err(OpError::Cancelled);
        }
        let read = input
            .read(&mut buffer)
            .map_err(|error| failed(src, error))?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(|error| failed(dst, error))?;
        on_bytes(read as u64);
    }

    Ok(())
}

/// Moves `src` to `dst`, using `rename` when possible and falling back to a
/// copy plus delete across filesystems.
fn move_entry<F: FnMut(u64)>(
    src: &Path,
    dst: &Path,
    policy: ConflictChoice,
    cancel: &AtomicBool,
    size: u64,
    on_bytes: &mut F,
) -> Result<(), OpError> {
    let destination_exists = fs::symlink_metadata(dst).is_ok();

    if src == dst {
        // Cut and paste inside the same directory: nothing to move.
        on_bytes(size);
        return Ok(());
    }

    if destination_exists && policy == ConflictChoice::Skip {
        return Ok(());
    }

    if !destination_exists {
        match fs::rename(src, dst) {
            Ok(()) => {
                on_bytes(size);
                return Ok(());
            }
            Err(error) if error.raw_os_error() == Some(EXDEV) => {}
            Err(error) => return Err(failed(src, error)),
        }
    }

    copy_entry(src, dst, policy, cancel, on_bytes)?;
    remove_path(src).map_err(|error| failed(src, error))?;
    Ok(())
}

fn remove_path(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Finds a free `name (N).ext` variant next to `path`.
fn unique_destination(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".to_string());
    let (stem, extension) = match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index..]),
        _ => (name.as_str(), ""),
    };

    for counter in 1.. {
        let candidate = parent.join(format!("{stem} ({counter}){extension}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!("the counter is unbounded")
}

/// Total size in bytes of a file or tree; symlinks count as zero.
fn path_size(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if metadata.file_type().is_symlink() {
        return 0;
    }
    if metadata.is_dir() {
        let Ok(entries) = fs::read_dir(path) else {
            return 0;
        };
        entries
            .flatten()
            .map(|entry| path_size(&entry.path()))
            .sum()
    } else {
        metadata.len()
    }
}

fn failed(path: &Path, error: io::Error) -> OpError {
    OpError::Failed(format!("{}: {error}", path.display()))
}

/// Throttled progress reporter for the worker thread.
struct Progress {
    events: async_channel::Sender<OpEvent>,
    done: u64,
    total: u64,
    last: Instant,
    current: PathBuf,
}

impl Progress {
    fn new(events: async_channel::Sender<OpEvent>, total: u64) -> Self {
        Self {
            events,
            done: 0,
            total,
            // Emit the first event immediately.
            last: Instant::now() - PROGRESS_INTERVAL,
            current: PathBuf::new(),
        }
    }

    fn set_current(&mut self, path: &Path) {
        self.current = path.to_path_buf();
    }

    fn add(&mut self, bytes: u64) {
        self.done += bytes;
        if self.last.elapsed() >= PROGRESS_INTERVAL {
            self.emit();
        }
    }

    fn emit(&mut self) {
        self.last = Instant::now();
        let _ = self.events.send_blocking(OpEvent::Progress {
            done: self.done,
            total: self.total,
            current: self.current.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn copy(src: &Path, dst: &Path, policy: ConflictChoice) -> Result<(), OpError> {
        copy_entry(src, dst, policy, &AtomicBool::new(false), &mut |_| {})
    }

    #[test]
    fn copies_files_and_directories() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src");
        write(&src.join("a.txt"), "hello");
        write(&src.join("nested/b.txt"), "world");

        let dst = dir.path().join("dst");
        copy(&src, &dst, ConflictChoice::Replace).unwrap();

        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "hello");
        assert_eq!(
            fs::read_to_string(dst.join("nested/b.txt")).unwrap(),
            "world"
        );
    }

    #[test]
    fn replace_overwrites_destination() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        write(&src, "new");
        write(&dst, "old");

        copy(&src, &dst, ConflictChoice::Replace).unwrap();
        assert_eq!(fs::read_to_string(&dst).unwrap(), "new");
    }

    #[test]
    fn skip_keeps_destination() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        write(&src, "new");
        write(&dst, "old");

        copy(&src, &dst, ConflictChoice::Skip).unwrap();
        assert_eq!(fs::read_to_string(&dst).unwrap(), "old");
    }

    #[test]
    fn keep_both_creates_a_unique_name() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        write(&src, "new");
        write(&dst, "old");

        copy(&src, &dst, ConflictChoice::KeepBoth).unwrap();
        assert_eq!(fs::read_to_string(&dst).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(dir.path().join("dst (1).txt")).unwrap(),
            "new"
        );
    }

    #[test]
    fn move_entry_relocates_and_removes_the_source() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("source.txt");
        let dst = dir.path().join("target.txt");
        write(&src, "content");

        move_entry(
            &src,
            &dst,
            ConflictChoice::Replace,
            &AtomicBool::new(false),
            7,
            &mut |_| {},
        )
        .unwrap();

        assert!(!src.exists());
        assert_eq!(fs::read_to_string(&dst).unwrap(), "content");
    }

    #[test]
    fn remove_path_handles_files_and_trees() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("file.txt");
        let tree = dir.path().join("tree/deep");
        write(&file, "x");
        write(&tree.join("nested.txt"), "y");

        remove_path(&file).unwrap();
        remove_path(&dir.path().join("tree")).unwrap();

        assert!(!file.exists());
        assert!(!dir.path().join("tree").exists());
    }

    #[test]
    fn cancelled_copy_leaves_no_partial_file() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        write(&src, "content");

        let cancel = AtomicBool::new(true);
        let result = copy_entry(&src, &dst, ConflictChoice::Replace, &cancel, &mut |_| {});

        assert!(matches!(result, Err(OpError::Cancelled)));
        assert!(!dst.exists());
    }

    #[test]
    fn unique_destination_skips_existing_names() {
        let dir = tempdir().unwrap();
        write(&dir.path().join("name (1).txt"), "x");
        write(&dir.path().join("name (2).txt"), "x");

        let unique = unique_destination(&dir.path().join("name.txt"));
        assert_eq!(unique, dir.path().join("name (3).txt"));
    }

    #[test]
    fn path_size_sums_the_tree() {
        let dir = tempdir().unwrap();
        write(&dir.path().join("a"), "12345");
        write(&dir.path().join("sub/b"), "123");

        assert_eq!(path_size(dir.path()), 8);
    }

    #[test]
    fn replace_refuses_to_delete_a_directory_for_a_file() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("item");
        let dst = dir.path().join("target");
        write(&src, "file");
        write(&dst.join("keep.txt"), "keep");

        let result = copy(&src, &dst, ConflictChoice::Replace);

        assert!(result.is_err());
        assert_eq!(fs::read_to_string(dst.join("keep.txt")).unwrap(), "keep");
    }

    #[test]
    fn worker_copies_and_reports_completion() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src.txt");
        write(&src, "hello");
        let dest = dir.path().join("dest");
        fs::create_dir(&dest).unwrap();

        let (tx, rx) = async_channel::unbounded();
        let _operation = spawn(OpKind::Copy, vec![src], Some(dest.clone()), tx);

        let mut finished = None;
        while let Ok(event) = rx.recv_blocking() {
            match event {
                OpEvent::Finished(summary) => {
                    finished = Some(summary);
                    break;
                }
                OpEvent::Conflicts(_) => panic!("unexpected conflict"),
                OpEvent::Progress { .. } => {}
            }
        }

        let summary = finished.expect("operation must finish");
        assert_eq!(summary.succeeded, 1);
        assert!(summary.errors.is_empty());
        assert_eq!(fs::read_to_string(dest.join("src.txt")).unwrap(), "hello");
    }

    #[test]
    fn worker_waits_for_the_conflict_policy() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src.txt");
        write(&src, "new");
        let dest = dir.path().join("dest");
        write(&dest.join("src.txt"), "old");

        let (tx, rx) = async_channel::unbounded();
        let operation = spawn(OpKind::Copy, vec![src], Some(dest.clone()), tx);

        let first = rx.recv_blocking().unwrap();
        match first {
            OpEvent::Conflicts(paths) => {
                assert_eq!(paths.len(), 1);
                operation.policy.send(ConflictChoice::KeepBoth).unwrap();
            }
            other => panic!("expected conflicts, got {other:?}"),
        }

        while let Ok(event) = rx.recv_blocking() {
            if let OpEvent::Finished(summary) = event {
                assert_eq!(summary.succeeded, 1);
                break;
            }
        }

        assert_eq!(fs::read_to_string(dest.join("src.txt")).unwrap(), "old");
        assert_eq!(fs::read_to_string(dest.join("src (1).txt")).unwrap(), "new");
    }

    #[test]
    fn replacing_a_file_with_itself_is_a_noop() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("same.txt");
        write(&path, "content");

        copy(&path, &path, ConflictChoice::Replace).unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "content");
    }

    #[test]
    fn moving_a_file_onto_itself_keeps_it() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("same.txt");
        write(&path, "content");

        move_entry(
            &path,
            &path,
            ConflictChoice::Replace,
            &AtomicBool::new(false),
            7,
            &mut |_| {},
        )
        .unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "content");
    }

    #[test]
    fn copies_file_contents() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("a.bin");
        let dst = dir.path().join("b.bin");
        let mut file = fs::File::create(&src).unwrap();
        file.write_all(&[7_u8; 1024]).unwrap();
        drop(file);

        copy(&src, &dst, ConflictChoice::Replace).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), vec![7_u8; 1024]);
    }
}

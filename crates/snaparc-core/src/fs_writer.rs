use crate::error::{SnapError, SnapResult};
use crate::planner::{ConflictPolicy, resolve_unique_file_path};
use crate::progress::{CancelToken, ConflictAction, TaskCallbacks};
use parking_lot::Mutex;
use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Threshold below which a file is decoded into a reusable thread-local buffer and flushed
/// in a single `WriteFile` call to minimize Win10 NTFS syscall and allocation overhead.
pub const SMALL_FILE_THRESHOLD: u64 = 256 * 1024;

/// Streaming buffer size for large files (> 256 KB). Keeps RAM flat even on 50 GB entries.
pub const STREAM_BUFFER_SIZE: usize = 512 * 1024;

thread_local! {
    static TL_BUFFER: RefCell<Vec<u8>> = RefCell::new(Vec::with_capacity(STREAM_BUFFER_SIZE));
}

/// Convert a path to an extended-length Windows NT path (`\\?\...`) on Windows so paths
/// longer than 260 characters work reliably without Win32 normalization overhead.
#[cfg(windows)]
pub fn to_long_path(path: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    // Already extended `\\?\` or device `\\.\`
    if wide.len() >= 4
        && wide[0] == b'\\' as u16
        && wide[1] == b'\\' as u16
        && (wide[2] == b'?' as u16 || wide[2] == b'.' as u16)
        && wide[3] == b'\\' as u16
    {
        return path.to_path_buf();
    }

    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        return path.to_path_buf();
    };

    // Normalize `/` to `\` and collapse `.`
    let mut normalized = Vec::new();
    for ch in abs.as_os_str().encode_wide() {
        normalized.push(if ch == b'/' as u16 { b'\\' as u16 } else { ch });
    }

    // UNC path `\\server\share` -> `\\?\UNC\server\share`
    let mut out: Vec<u16> = Vec::with_capacity(normalized.len() + 8);
    if normalized.len() >= 2 && normalized[0] == b'\\' as u16 && normalized[1] == b'\\' as u16 {
        out.extend_from_slice(&[
            b'\\' as u16,
            b'\\' as u16,
            b'?' as u16,
            b'\\' as u16,
            b'U' as u16,
            b'N' as u16,
            b'C' as u16,
            b'\\' as u16,
        ]);
        out.extend_from_slice(&normalized[2..]);
    } else {
        out.extend_from_slice(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]);
        out.extend_from_slice(&normalized);
    }

    PathBuf::from(OsString::from_wide(&out))
}

#[cfg(not(windows))]
pub fn to_long_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

/// Apply optional top-level directory remap (Smart Extract anti-collision) and optional
/// leading prefix strip (when extracting a selected subfolder in UI).
pub fn transform_segments(
    segments: &[String],
    remap_top_dir: Option<&(String, String)>,
    strip_prefix: Option<&str>,
) -> Vec<String> {
    let mut out: Vec<String> = segments.to_vec();

    if let Some(prefix) = strip_prefix {
        let prefix_parts: Vec<&str> = prefix
            .split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .collect();
        if !prefix_parts.is_empty()
            && out.len() >= prefix_parts.len()
            && out.iter().zip(prefix_parts.iter()).all(|(a, b)| a == b)
        {
            out.drain(0..prefix_parts.len());
        }
    }

    if let Some((from, to)) = remap_top_dir
        && let Some(first) = out.first_mut()
        && first == from
    {
        *first = to.clone();
    }

    out
}

/// Pre-create a deduplicated set of directories in topological depth order so parallel file
/// writers do not hammer NTFS with redundant `create_dir_all` syscalls.
pub fn precreate_directories(dirs: &mut [PathBuf]) -> SnapResult<()> {
    dirs.sort_unstable_by(|a, b| {
        a.components()
            .count()
            .cmp(&b.components().count())
            .then_with(|| a.cmp(b))
    });

    let mut created: HashSet<PathBuf> = HashSet::with_capacity(dirs.len());
    for dir in dirs.iter() {
        if created.insert(dir.clone()) {
            let long = to_long_path(dir);
            if !long.exists() {
                fs::create_dir_all(&long)?;
            }
        }
    }
    Ok(())
}

/// Shared sticky conflict resolution state across a multi-file / multi-threaded extraction job.
#[derive(Debug, Default)]
pub struct ConflictState {
    sticky: Mutex<Option<ConflictPolicy>>,
    /// Serializes path reservation when AutoRename checks & creates paths concurrently.
    rename_lock: Mutex<()>,
}

impl ConflictState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolve the final target path and open a writable `File` handle cleanly.
    /// Returns `Ok(None)` when the entry should be skipped.
    pub fn open_target_file(
        &self,
        dest_path: &Path,
        policy: ConflictPolicy,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<Option<(PathBuf, File)>> {
        let effective_policy = self.sticky.lock().unwrap_or(policy);

        if effective_policy == ConflictPolicy::Overwrite {
            let long = to_long_path(dest_path);
            let file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&long)?;
            return Ok(Some((dest_path.to_path_buf(), file)));
        }

        // Fast-path: attempt atomic CREATE_NEW first — succeeds with zero stat/lock on non-colliding files!
        let long = to_long_path(dest_path);
        match OpenOptions::new().write(true).create_new(true).open(&long) {
            Ok(file) => return Ok(Some((dest_path.to_path_buf(), file))),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(SnapError::Io(e)),
        }

        // Path exists: resolve according to policy under lock to prevent multi-thread rename races.
        let _guard = self.rename_lock.lock();
        let active = self.sticky.lock().unwrap_or(policy);

        match active {
            ConflictPolicy::Skip => Ok(None),
            ConflictPolicy::Overwrite => {
                let file = OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&long)?;
                Ok(Some((dest_path.to_path_buf(), file)))
            }
            ConflictPolicy::AutoRename => {
                let unique = resolve_unique_file_path(dest_path);
                let unique_long = to_long_path(&unique);
                let file = OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&unique_long)?;
                Ok(Some((unique, file)))
            }
            ConflictPolicy::Ask => {
                let action = callbacks.resolve_conflict(dest_path);
                match action {
                    ConflictAction::Cancel => Err(SnapError::Cancelled),
                    ConflictAction::Skip => Ok(None),
                    ConflictAction::SkipAll => {
                        *self.sticky.lock() = Some(ConflictPolicy::Skip);
                        Ok(None)
                    }
                    ConflictAction::Overwrite => {
                        let file = OpenOptions::new()
                            .write(true)
                            .create(true)
                            .truncate(true)
                            .open(&long)?;
                        Ok(Some((dest_path.to_path_buf(), file)))
                    }
                    ConflictAction::OverwriteAll => {
                        *self.sticky.lock() = Some(ConflictPolicy::Overwrite);
                        let file = OpenOptions::new()
                            .write(true)
                            .create(true)
                            .truncate(true)
                            .open(&long)?;
                        Ok(Some((dest_path.to_path_buf(), file)))
                    }
                    ConflictAction::AutoRename => {
                        let unique = resolve_unique_file_path(dest_path);
                        let unique_long = to_long_path(&unique);
                        let file = OpenOptions::new()
                            .write(true)
                            .create(true)
                            .truncate(true)
                            .open(&unique_long)?;
                        Ok(Some((unique, file)))
                    }
                    ConflictAction::AutoRenameAll => {
                        *self.sticky.lock() = Some(ConflictPolicy::AutoRename);
                        let unique = resolve_unique_file_path(dest_path);
                        let unique_long = to_long_path(&unique);
                        let file = OpenOptions::new()
                            .write(true)
                            .create(true)
                            .truncate(true)
                            .open(&unique_long)?;
                        Ok(Some((unique, file)))
                    }
                }
            }
        }
    }
}

/// Write a decoded entry stream into `file` with Win10 NTFS optimizations:
/// - Small files (`<= 256 KB`): decode into thread-local buffer, single `write_all` syscall
/// - Large files (`> 256 KB`): pre-allocate contiguous NTFS clusters via `set_len`, then stream
/// - Restores `modified_unix` on the same open handle before closing
#[allow(clippy::too_many_arguments)]
pub fn write_stream_optimized<R: Read, F: FnMut(u64)>(
    reader: &mut R,
    file: &mut File,
    expected_size: Option<u64>,
    modified_unix: Option<i64>,
    cancel: &CancelToken,
    mut on_chunk: F,
) -> SnapResult<u64> {
    if let Some(size) = expected_size {
        if size <= SMALL_FILE_THRESHOLD {
            let bytes = TL_BUFFER.with(|cell| -> SnapResult<u64> {
                let mut buf = cell.borrow_mut();
                buf.clear();
                let cap = size as usize;
                let cur_len = buf.len();
                if buf.capacity() < cap {
                    buf.reserve(cap.saturating_sub(cur_len));
                }
                let n = reader.read_to_end(&mut buf)? as u64;
                if cancel.is_cancelled() {
                    return Err(SnapError::Cancelled);
                }
                if !buf.is_empty() {
                    file.write_all(&buf)?;
                }
                Ok(n)
            })?;
            on_chunk(bytes);
            apply_mtime_on_handle(file, modified_unix);
            return Ok(bytes);
        } else {
            // Best-effort NTFS contiguous cluster pre-allocation
            let _ = file.set_len(size);
        }
    }

    // Large or unknown-size file: stream with reusable 512 KB thread-local buffer
    let written_total = TL_BUFFER.with(|cell| -> SnapResult<u64> {
        let mut buf = cell.borrow_mut();
        if buf.len() < STREAM_BUFFER_SIZE {
            buf.resize(STREAM_BUFFER_SIZE, 0);
        }
        let mut total = 0u64;
        loop {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            let n = reader.read(&mut buf[..STREAM_BUFFER_SIZE])?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            total += n as u64;
            on_chunk(n as u64);
        }
        Ok(total)
    })?;

    if let Some(expected) = expected_size
        && written_total < expected
    {
        let _ = file.set_len(written_total);
    }

    apply_mtime_on_handle(file, modified_unix);
    Ok(written_total)
}

/// Apply modified timestamp directly on the open file handle before closing it.
#[inline]
pub fn apply_mtime_on_handle(file: &File, modified_unix: Option<i64>) {
    if let Some(secs) = modified_unix
        && secs > 0
    {
        let st = UNIX_EPOCH + Duration::from_secs(secs as u64);
        let _ = file.set_modified(st);
    }
}

/// Helper for collecting input files and folders recursively when creating an archive.
#[derive(Debug, Clone)]
pub struct ArchiveInputItem {
    pub disk_path: PathBuf,
    pub archive_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

pub fn collect_compress_inputs(inputs: &[PathBuf]) -> SnapResult<Vec<ArchiveInputItem>> {
    let mut items = Vec::new();
    for input in inputs {
        let meta = fs::metadata(input)?;
        let root_name = input
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("item")
            .to_string();

        if meta.is_file() {
            items.push(ArchiveInputItem {
                disk_path: input.clone(),
                archive_path: root_name,
                is_dir: false,
                size: meta.len(),
                modified: meta.modified().ok(),
            });
        } else if meta.is_dir() {
            collect_dir_recursive(input, &root_name, &mut items)?;
        }
    }
    Ok(items)
}

fn collect_dir_recursive(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<ArchiveInputItem>,
) -> SnapResult<()> {
    let meta = fs::metadata(dir)?;
    out.push(ArchiveInputItem {
        disk_path: dir.to_path_buf(),
        archive_path: format!("{prefix}/"),
        is_dir: true,
        size: 0,
        modified: meta.modified().ok(),
    });

    let mut entries: Vec<_> = fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{prefix}/{name}");
        let ft = entry.file_type()?;
        if ft.is_dir() {
            collect_dir_recursive(&path, &rel, out)?;
        } else if ft.is_file() {
            let m = entry.metadata()?;
            out.push(ArchiveInputItem {
                disk_path: path,
                archive_path: rel,
                is_dir: false,
                size: m.len(),
                modified: m.modified().ok(),
            });
        }
    }
    Ok(())
}

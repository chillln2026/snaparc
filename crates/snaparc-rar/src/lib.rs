//! Decoupled read-only RAR archive backend for SnapArc (RAR4, RAR5, encrypted, multi-volume).
//!
//! UnRAR source code may be used in any software to handle
//! RAR archives without limitations free of charge, but cannot be
//! used to develop RAR (WinRAR) compatible archiver and to
//! re-create RAR compression algorithm, which is proprietary.
//! Distribution of modified UnRAR source code in separate form
//! or as a part of other software is permitted, provided that
//! full text of this paragraph, starting from "UnRAR source code"
//! words, is included in license, or in documentation if license
//! is not available, and in source code comments of resulting package.
//!
//! This crate strictly exposes read-only browsing and extraction and never implements
//! RAR archive creation or compression.

use snaparc_core::{
    ArchiveBackend, ArchiveFormat, CancelToken, CompressRequest, ConflictState, ExtractRequest,
    OpenOptions, OpenedArchive, ProgressEvent, SnapError, SnapResult, TaskCallbacks, TaskPhase,
    VirtualTreeBuilder, apply_mtime_on_handle, precreate_directories, safe_join,
    sanitize_archive_path, to_long_path, transform_segments,
};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};
use unrar_rs::{RarArchive, RarError};

#[derive(Debug, Default, Clone, Copy)]
pub struct RarBackend;

impl RarBackend {
    pub fn new() -> Self {
        Self
    }
}

fn map_rar_error(err: RarError) -> SnapError {
    match err {
        RarError::Io(e) => SnapError::Io(e),
        RarError::EncryptedArchive | RarError::EncryptedMember { .. } => {
            SnapError::PasswordRequired
        }
        RarError::InvalidPassword | RarError::WrongPassword { .. } => SnapError::WrongPassword,
        RarError::InvalidSignature
        | RarError::CorruptArchive { .. }
        | RarError::HeaderCrcMismatch { .. }
        | RarError::DataCrcMismatch { .. }
        | RarError::Blake2Mismatch { .. }
        | RarError::TruncatedHeader { .. }
        | RarError::TruncatedData { .. } => SnapError::InvalidArchive(err.to_string()),
        RarError::MissingVolume { volume, member } => {
            SnapError::InvalidArchive(format!("missing volume #{volume} while reading '{member}'"))
        }
        other => SnapError::Backend(other.to_string()),
    }
}

/// Discover all ordered volumes belonging to a RAR archive set.
///
/// Supports:
/// - Modern naming: `name.part01.rar`, `name.part02.rar`, ... (even if user opened `part02.rar`)
/// - Legacy naming: `name.rar`, `name.r00`, `name.r01`, ...
/// - Single-volume `.rar`
pub fn discover_rar_volumes(path: &Path) -> Vec<PathBuf> {
    let Some(parent) = path.parent() else {
        return vec![path.to_path_buf()];
    };
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return vec![path.to_path_buf()];
    };
    let lower = file_name.to_ascii_lowercase();

    // Case 1: Modern `.part<digits>.rar`
    if lower.ends_with(".rar") {
        let without_ext = &file_name[..file_name.len() - 4];
        let lower_wo = &lower[..lower.len() - 4];
        if let Some(part_idx) = lower_wo.rfind(".part") {
            let digits = &lower_wo[part_idx + 5..];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let prefix = &without_ext[..part_idx + 5];
                let width = digits.len();
                let mut volumes = Vec::new();
                for n in 1u32..10_000 {
                    let cand = parent.join(format!("{prefix}{n:0width$}.rar"));
                    if cand.exists() {
                        volumes.push(cand);
                    } else if n > 1 {
                        break;
                    } else {
                        // Also try non-padded `part1.rar` when user passed `part01.rar`
                        let alt = parent.join(format!("{prefix}{n}.rar"));
                        if alt.exists() {
                            volumes.push(alt);
                        } else {
                            break;
                        }
                    }
                }
                if !volumes.is_empty() {
                    return volumes;
                }
            }
        }
    }

    // Case 2: Legacy `.rar` + `.r00`, `.r01`, ... (or opened directly on `.r00`)
    let legacy_base = if let Some((stem, ext)) = file_name.rsplit_once('.')
        && ext.len() == 3
        && ext.to_ascii_lowercase().starts_with('r')
        && ext[1..].bytes().all(|b| b.is_ascii_digit())
    {
        Some(stem.to_string())
    } else if lower.ends_with(".rar") {
        Some(file_name[..file_name.len() - 4].to_string())
    } else {
        None
    };

    if let Some(stem) = legacy_base {
        let first = parent.join(format!("{stem}.rar"));
        if first.exists() {
            let mut volumes = vec![first];
            for n in 0u32..100 {
                let next = parent.join(format!("{stem}.r{n:02}"));
                if next.exists() {
                    volumes.push(next);
                } else {
                    break;
                }
            }
            return volumes;
        }
    }

    vec![path.to_path_buf()]
}

fn open_rar_set(volumes: &[PathBuf], password: Option<&str>) -> SnapResult<RarArchive> {
    let first = volumes
        .first()
        .ok_or_else(|| SnapError::InvalidArchive("empty RAR volume list".to_string()))?;
    let file = File::open(to_long_path(first))?;

    let mut archive = match password {
        Some(pw) if !pw.is_empty() => {
            RarArchive::open_with_password(file, pw).map_err(map_rar_error)?
        }
        _ => RarArchive::open(file).map_err(map_rar_error)?,
    };

    if let Some(pw) = password
        && !pw.is_empty()
    {
        archive.set_password(pw);
    }

    // Attach remaining volumes in order (volume index starts at 1 for the 2nd part)
    for (idx, vol_path) in volumes.iter().enumerate().skip(1) {
        let vol_file = File::open(to_long_path(vol_path))?;
        archive
            .add_volume(idx, Box::new(vol_file))
            .map_err(map_rar_error)?;
    }

    Ok(archive)
}

impl ArchiveBackend for RarBackend {
    fn format(&self) -> ArchiveFormat {
        ArchiveFormat::Rar
    }

    fn inspect(&self, path: &Path, options: &OpenOptions) -> SnapResult<OpenedArchive> {
        let volumes = discover_rar_volumes(path);
        let total_file_size: u64 = volumes
            .iter()
            .filter_map(|p| fs::metadata(to_long_path(p)).ok())
            .map(|m| m.len())
            .sum();

        let archive = open_rar_set(&volumes, options.password.as_deref())?;
        let mut builder = VirtualTreeBuilder::with_capacity(archive.len());

        for (idx, member) in archive.entries().enumerate() {
            let segments = sanitize_archive_path(&member.name)?;
            if segments.is_empty() {
                continue;
            }
            let mtime = member
                .mtime
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            builder.insert_entry(
                &segments,
                member.is_directory,
                member.is_encrypted,
                false,
                idx as u32,
                member.unpacked_size.unwrap_or(0),
                member.compressed_size,
                mtime,
            );
        }

        Ok(OpenedArchive {
            path: volumes
                .first()
                .cloned()
                .unwrap_or_else(|| path.to_path_buf()),
            format: ArchiveFormat::Rar,
            file_size: total_file_size,
            detected_encoding: "UTF-8".to_string(),
            source_volumes: volumes,
            tree: builder.finish(),
        })
    }

    fn extract(
        &self,
        path: &Path,
        output_dir: &Path,
        remap_top_dir: Option<&(String, String)>,
        request: &ExtractRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64)> {
        let volumes = discover_rar_volumes(path);
        let archive_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive.rar");

        let mut active_password = request.password.clone();
        let mut retry = false;

        // Open archive (handles encrypted headers `-hp`)
        let mut archive = loop {
            match open_rar_set(&volumes, active_password.as_deref()) {
                Ok(a) => break a,
                Err(SnapError::PasswordRequired | SnapError::WrongPassword) => {
                    match callbacks.request_password(archive_name, retry) {
                        Some(pw) => {
                            active_password = Some(pw);
                            retry = true;
                        }
                        None => {
                            return Err(if retry {
                                SnapError::WrongPassword
                            } else {
                                SnapError::PasswordRequired
                            });
                        }
                    }
                }
                Err(e) => return Err(e),
            }
        };

        let threads = if request.io_threads > 0 {
            request.io_threads
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(1, 8)
        };
        archive.set_max_decode_threads(std::num::NonZeroUsize::new(threads));
        archive.set_verify(true);

        let selected_set: Option<HashSet<usize>> = request
            .selected_indices
            .as_ref()
            .map(|ids| ids.iter().map(|&id| id as usize).collect());

        let entries: Vec<_> = archive.entries().collect();
        let mut dirs_to_create: Vec<PathBuf> = vec![output_dir.to_path_buf()];
        let mut dir_mtimes: Vec<(PathBuf, i64)> = Vec::new();
        let mut total_bytes = 0u64;
        let mut total_files = 0u64;
        let mut needs_member_password = false;

        for (idx, member) in entries.iter().enumerate() {
            if let Some(ref set) = selected_set
                && !set.contains(&idx)
            {
                continue;
            }
            let raw_segments = sanitize_archive_path(&member.name)?;
            let segments = transform_segments(
                &raw_segments,
                remap_top_dir,
                request.strip_prefix.as_deref(),
            );
            if segments.is_empty() {
                continue;
            }
            let dest = safe_join(output_dir, &segments)?;
            let mtime = member
                .mtime
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            if member.is_directory {
                dirs_to_create.push(dest.clone());
                if mtime > 0 {
                    dir_mtimes.push((dest, mtime));
                }
            } else {
                if let Some(parent) = dest.parent() {
                    dirs_to_create.push(parent.to_path_buf());
                }
                if member.is_encrypted {
                    needs_member_password = true;
                }
                total_bytes = total_bytes.saturating_add(member.unpacked_size.unwrap_or(0));
                total_files += 1;
            }
        }

        if needs_member_password && active_password.is_none() {
            match callbacks.request_password(archive_name, false) {
                Some(pw) => {
                    archive.set_password(pw.as_str());
                    active_password = Some(pw);
                }
                None => return Err(SnapError::PasswordRequired),
            }
        }

        precreate_directories(&mut dirs_to_create)?;

        let conflict_state = ConflictState::new();
        let mut files_done = 0u64;
        let mut bytes_done = 0u64;
        let mut last_emit = Instant::now();

        callbacks.on_progress(ProgressEvent {
            phase: TaskPhase::Extracting,
            bytes_done: 0,
            bytes_total: total_bytes,
            files_done: 0,
            files_total: total_files,
            current_item: String::new(),
        });

        // Must traverse in ascending index order for solid RAR archives!
        for (idx, member) in entries.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            if let Some(ref set) = selected_set
                && !set.contains(&idx)
            {
                if archive.is_solid() && !member.is_directory {
                    let _ = archive.by_index(idx).and_then(|e| e.skip());
                }
                continue;
            }

            let raw_segments = sanitize_archive_path(&member.name)?;
            let segments = transform_segments(
                &raw_segments,
                remap_top_dir,
                request.strip_prefix.as_deref(),
            );
            if segments.is_empty() || member.is_directory {
                continue;
            }

            let dest = safe_join(output_dir, &segments)?;
            let Some((_final_path, mut out_file)) =
                conflict_state.open_target_file(&dest, request.conflict_policy, callbacks)?
            else {
                if archive.is_solid() {
                    let _ = archive.by_index(idx).and_then(|e| e.skip());
                }
                files_done += 1;
                continue;
            };

            if let Some(expected) = member.unpacked_size
                && expected > snaparc_core::SMALL_FILE_THRESHOLD
            {
                let _ = out_file.set_len(expected);
            }

            let mut entry_retry = false;
            loop {
                let mut writer = ProgressWriter {
                    inner: &mut out_file,
                    cancel,
                    bytes_done: &mut bytes_done,
                    total_bytes,
                    files_done,
                    total_files,
                    item_name: &member.name,
                    last_emit: &mut last_emit,
                    callbacks,
                };
                let entry_handle = archive.by_index(idx).map_err(map_rar_error)?;
                match entry_handle.copy_to(&mut writer) {
                    Ok(_) => break,
                    Err(RarError::InvalidPassword | RarError::WrongPassword { .. }) => {
                        match callbacks.request_password(archive_name, true) {
                            Some(pw) => {
                                archive.set_password(pw.as_str());
                                let _ = active_password.insert(pw);
                                if archive.is_solid() {
                                    archive.reset_solid_state();
                                }
                                let _ = out_file.set_len(0);
                                entry_retry = true;
                            }
                            None => {
                                return Err(if entry_retry {
                                    SnapError::WrongPassword
                                } else {
                                    SnapError::PasswordRequired
                                });
                            }
                        }
                    }
                    Err(RarError::Io(e)) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err(SnapError::Cancelled);
                    }
                    Err(e) => return Err(map_rar_error(e)),
                }
            }

            let mtime = member
                .mtime
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64);
            apply_mtime_on_handle(&out_file, mtime);

            files_done += 1;
            if last_emit.elapsed().as_millis() >= 33 || files_done == total_files {
                last_emit = Instant::now();
                callbacks.on_progress(ProgressEvent {
                    phase: TaskPhase::Extracting,
                    bytes_done,
                    bytes_total: total_bytes,
                    files_done,
                    files_total: total_files,
                    current_item: member.name.clone(),
                });
            }
        }

        dir_mtimes.sort_unstable_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
        for (dir, mtime) in dir_mtimes {
            let st = UNIX_EPOCH + std::time::Duration::from_secs(mtime as u64);
            let _ = fs::set_times(to_long_path(&dir), fs::FileTimes::new().set_modified(st));
        }

        Ok((files_done, bytes_done))
    }

    fn compress(
        &self,
        _request: &CompressRequest,
        _cancel: &CancelToken,
        _callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64)> {
        Err(SnapError::RarReadOnly)
    }
}

struct ProgressWriter<'a, W> {
    inner: &'a mut W,
    cancel: &'a CancelToken,
    bytes_done: &'a mut u64,
    total_bytes: u64,
    files_done: u64,
    total_files: u64,
    item_name: &'a str,
    last_emit: &'a mut Instant,
    callbacks: &'a dyn TaskCallbacks,
}

impl<W: Write> Write for ProgressWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = self.inner.write(buf)?;
        *self.bytes_done += n as u64;
        if self.last_emit.elapsed().as_millis() >= 33 {
            *self.last_emit = Instant::now();
            self.callbacks.on_progress(ProgressEvent {
                phase: TaskPhase::Extracting,
                bytes_done: *self.bytes_done,
                bytes_total: self.total_bytes,
                files_done: self.files_done,
                files_total: self.total_files,
                current_item: self.item_name.to_string(),
            });
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaparc_core::NoopCallbacks;
    use tempfile::tempdir;

    #[test]
    fn discovers_modern_and_legacy_multivolume_sets() {
        let tmp = tempdir().unwrap();
        let p1 = tmp.path().join("release.part01.rar");
        let p2 = tmp.path().join("release.part02.rar");
        let p3 = tmp.path().join("release.part03.rar");
        fs::write(&p1, b"1").unwrap();
        fs::write(&p2, b"2").unwrap();
        fs::write(&p3, b"3").unwrap();

        // Opening part02 still discovers the full ordered set starting at part01
        assert_eq!(discover_rar_volumes(&p2), vec![p1, p2, p3]);

        let l0 = tmp.path().join("old.rar");
        let l1 = tmp.path().join("old.r00");
        let l2 = tmp.path().join("old.r01");
        fs::write(&l0, b"a").unwrap();
        fs::write(&l1, b"b").unwrap();
        fs::write(&l2, b"c").unwrap();
        assert_eq!(discover_rar_volumes(&l1), vec![l0, l1, l2]);
    }

    #[test]
    fn rar_backend_enforces_read_only_policy() {
        let backend = RarBackend::new();
        let req = CompressRequest {
            inputs: vec![],
            output_path: PathBuf::from("nope.rar"),
            format: ArchiveFormat::Rar,
            level: snaparc_core::CompressionLevel::Normal,
            password: None,
        };
        assert!(matches!(
            backend.compress(&req, &CancelToken::new(), &NoopCallbacks),
            Err(SnapError::RarReadOnly)
        ));
    }
}

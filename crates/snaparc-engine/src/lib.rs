use snaparc_7z::SevenZBackend;
use snaparc_core::{
    ArchiveBackend, ArchiveFormat, CancelToken, CompressRequest, CompressSummary, ConflictPolicy,
    ExtractRequest, ExtractSummary, OpenOptions, OpenedArchive, SmartExtractMode, SnapError,
    SnapResult, TaskCallbacks, plan_extract_destination, resolve_unique_dir_path,
    strip_archive_stem, to_long_path,
};
use snaparc_tar::TarBackend;
use snaparc_zip::ZipBackend;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(feature = "rar")]
use snaparc_rar::RarBackend;

/// Unified archive orchestrator dispatching across ZIP, 7z, TAR/GZ/ZSTD, and optional RAR.
#[derive(Debug, Default, Clone, Copy)]
pub struct ArchiveEngine;

impl ArchiveEngine {
    pub const fn new() -> Self {
        Self
    }

    pub const fn rar_enabled() -> bool {
        cfg!(feature = "rar")
    }

    /// Sniff archive format by reading magic bytes first, falling back to extension.
    pub fn detect_format(&self, path: &Path) -> SnapResult<ArchiveFormat> {
        let mut header = [0u8; 512];
        let mut read_len = 0usize;
        if let Ok(mut file) = File::open(to_long_path(path)) {
            read_len = file.read(&mut header).unwrap_or(0);
        }

        if let Some(fmt) = ArchiveFormat::detect_from_magic(&header[..read_len], Some(path)) {
            return Ok(fmt);
        }
        if let Some(fmt) = ArchiveFormat::detect_from_extension(path) {
            return Ok(fmt);
        }
        Err(SnapError::UnsupportedFormat(path.display().to_string()))
    }

    fn backend_for(&self, format: ArchiveFormat) -> SnapResult<Box<dyn ArchiveBackend>> {
        match format {
            ArchiveFormat::Zip => Ok(Box::new(ZipBackend::new())),
            ArchiveFormat::SevenZ => Ok(Box::new(SevenZBackend::new())),
            ArchiveFormat::Tar
            | ArchiveFormat::TarGz
            | ArchiveFormat::TarZst
            | ArchiveFormat::Gzip
            | ArchiveFormat::Zstd => Ok(Box::new(TarBackend::new(format))),
            ArchiveFormat::Rar => {
                #[cfg(feature = "rar")]
                {
                    Ok(Box::new(RarBackend::new()))
                }
                #[cfg(not(feature = "rar"))]
                {
                    Err(SnapError::RarDisabled)
                }
            }
        }
    }

    /// Open an archive and construct its compact low-memory `VirtualTree`.
    pub fn inspect(&self, path: &Path, options: &OpenOptions) -> SnapResult<OpenedArchive> {
        let format = self.detect_format(path)?;
        let backend = self.backend_for(format)?;
        backend.inspect(path, options)
    }

    /// Extract an archive with Smart Extract, single-pass TAR staging, password retry,
    /// and Win10 NTFS optimizations.
    pub fn extract(
        &self,
        path: &Path,
        request: &ExtractRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<ExtractSummary> {
        let started = Instant::now();
        let format = self.detect_format(path)?;
        let backend = self.backend_for(format)?;

        // Selective extraction (from UI selection or drag-out) writes directly into destination
        if request.selected_indices.is_some() {
            let (files, bytes) =
                backend.extract(path, &request.destination, None, request, cancel, callbacks)?;
            return Ok(ExtractSummary {
                format,
                output_dir: request.destination.clone(),
                highlight_path: request.destination.clone(),
                files_extracted: files,
                bytes_extracted: bytes,
                elapsed_ms: started.elapsed().as_millis() as u64,
                source_volumes: vec![path.to_path_buf()],
            });
        }

        // Single-pass staging optimization for streaming TAR containers in Smart mode:
        // avoids decompressing giant `.tar.zst` / `.tar.gz` streams twice just to check top-level structure.
        if matches!(
            format,
            ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarZst
        ) && request.smart_mode == SmartExtractMode::Smart
        {
            return self.extract_tar_smart_single_pass(
                path, format, &*backend, request, cancel, callbacks, started,
            );
        }

        // Single-file compressed streams (`.gz`, `.zst`) extract directly to parent directory
        if matches!(format, ArchiveFormat::Gzip | ArchiveFormat::Zstd) {
            let (files, bytes) =
                backend.extract(path, &request.destination, None, request, cancel, callbacks)?;
            let inner = strip_archive_stem(path);
            return Ok(ExtractSummary {
                format,
                output_dir: request.destination.clone(),
                highlight_path: request.destination.join(inner),
                files_extracted: files,
                bytes_extracted: bytes,
                elapsed_ms: started.elapsed().as_millis() as u64,
                source_volumes: vec![path.to_path_buf()],
            });
        }

        // Indexed archives (ZIP / 7z / RAR): fast header inspect -> Smart Extract plan -> extract
        let mut effective_request = request.clone();
        let archive_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive");

        let mut retry = false;
        let opened = loop {
            let open_opts = OpenOptions {
                password: effective_request.password.clone(),
                encoding: effective_request.encoding,
            };
            match backend.inspect(path, &open_opts) {
                Ok(opened) => break opened,
                Err(SnapError::PasswordRequired | SnapError::WrongPassword) => {
                    match callbacks.request_password(archive_name, retry) {
                        Some(pw) => {
                            effective_request.password = Some(pw);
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

        let summary = opened.tree.top_level_summary();
        let plan = plan_extract_destination(
            path,
            &effective_request.destination,
            &summary,
            effective_request.smart_mode,
            effective_request.conflict_policy,
        );

        let (files, bytes) = backend.extract(
            path,
            &plan.output_dir,
            plan.remap_top_dir.as_ref(),
            &effective_request,
            cancel,
            callbacks,
        )?;

        Ok(ExtractSummary {
            format,
            output_dir: plan.output_dir,
            highlight_path: plan.highlight_path,
            files_extracted: files,
            bytes_extracted: bytes,
            elapsed_ms: started.elapsed().as_millis() as u64,
            source_volumes: opened.source_volumes,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_tar_smart_single_pass(
        &self,
        path: &Path,
        format: ArchiveFormat,
        backend: &dyn ArchiveBackend,
        request: &ExtractRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
        started: Instant,
    ) -> SnapResult<ExtractSummary> {
        fs::create_dir_all(to_long_path(&request.destination))?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let stage_dir =
            request
                .destination
                .join(format!(".snaparc_stage_{}_{}", std::process::id(), nonce));
        fs::create_dir_all(to_long_path(&stage_dir))?;

        let extract_res = backend.extract(path, &stage_dir, None, request, cancel, callbacks);
        let (files, bytes) = match extract_res {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_dir_all(to_long_path(&stage_dir));
                return Err(e);
            }
        };

        // Inspect top-level items inside the same-volume staging directory
        let mut top_entries: Vec<fs::DirEntry> = Vec::new();
        for entry in fs::read_dir(to_long_path(&stage_dir))? {
            top_entries.push(entry?);
        }

        if top_entries.len() == 1 && top_entries[0].file_type()?.is_dir() {
            // Single top-level folder -> atomic same-volume move to destination
            let folder_name = top_entries[0].file_name();
            let raw_dest = request.destination.join(&folder_name);
            let final_dest = match request.conflict_policy {
                ConflictPolicy::AutoRename => resolve_unique_dir_path(&raw_dest),
                _ => raw_dest,
            };
            if final_dest.exists() && request.conflict_policy == ConflictPolicy::Overwrite {
                let _ = fs::remove_dir_all(to_long_path(&final_dest));
            }
            fs::rename(top_entries[0].path(), to_long_path(&final_dest))?;
            let _ = fs::remove_dir_all(to_long_path(&stage_dir));

            Ok(ExtractSummary {
                format,
                output_dir: request.destination.clone(),
                highlight_path: final_dest,
                files_extracted: files,
                bytes_extracted: bytes,
                elapsed_ms: started.elapsed().as_millis() as u64,
                source_volumes: vec![path.to_path_buf()],
            })
        } else {
            // Scattered items or single loose file -> rename staging folder to `<archive_stem>`
            let stem = strip_archive_stem(path);
            let raw_dest = request.destination.join(&stem);
            let final_dest = match request.conflict_policy {
                ConflictPolicy::AutoRename => resolve_unique_dir_path(&raw_dest),
                _ => raw_dest,
            };
            if final_dest.exists() && request.conflict_policy == ConflictPolicy::Overwrite {
                let _ = fs::remove_dir_all(to_long_path(&final_dest));
            }
            fs::rename(to_long_path(&stage_dir), to_long_path(&final_dest))?;

            Ok(ExtractSummary {
                format,
                output_dir: final_dest.clone(),
                highlight_path: final_dest,
                files_extracted: files,
                bytes_extracted: bytes,
                elapsed_ms: started.elapsed().as_millis() as u64,
                source_volumes: vec![path.to_path_buf()],
            })
        }
    }

    /// Create an archive from files/folders in ZIP, 7z, TAR, TAR.GZ, TAR.ZST, GZIP, or ZSTD format.
    pub fn compress(
        &self,
        request: &CompressRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<CompressSummary> {
        let started = Instant::now();
        if request.format == ArchiveFormat::Rar {
            return Err(SnapError::RarReadOnly);
        }
        let backend = self.backend_for(request.format)?;
        let (files_archived, input_bytes) = backend.compress(request, cancel, callbacks)?;
        let output_bytes = fs::metadata(to_long_path(&request.output_path))
            .map(|m| m.len())
            .unwrap_or(0);

        Ok(CompressSummary {
            format: request.format,
            output_path: request.output_path.clone(),
            files_archived,
            input_bytes,
            output_bytes,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Convenience helper for one-click extraction to the archive's parent directory.
pub fn quick_extract_default_dest(archive_path: &Path) -> PathBuf {
    archive_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaparc_core::{CompressionLevel, NoopCallbacks};
    use tempfile::tempdir;

    #[test]
    fn smart_extract_zip_scattered_vs_single_dir_and_auto_rename() {
        let tmp = tempdir().unwrap();
        let engine = ArchiveEngine::new();
        let cancel = CancelToken::new();

        // 1. Scattered files ZIP -> should create `<stem>/` folder and auto-rename on 2nd extract
        let f1 = tmp.path().join("a.txt");
        let f2 = tmp.path().join("b.txt");
        fs::write(&f1, "alpha").unwrap();
        fs::write(&f2, "beta").unwrap();

        let scattered_zip = tmp.path().join("loose_pack.zip");
        engine
            .compress(
                &CompressRequest {
                    inputs: vec![f1, f2],
                    output_path: scattered_zip.clone(),
                    format: ArchiveFormat::Zip,
                    level: CompressionLevel::Fast,
                    password: None,
                },
                &cancel,
                &NoopCallbacks,
            )
            .unwrap();

        let dest = tmp.path().join("out_area");
        fs::create_dir_all(&dest).unwrap();

        let s1 = engine
            .extract(
                &scattered_zip,
                &ExtractRequest::quick(dest.clone()),
                &cancel,
                &NoopCallbacks,
            )
            .unwrap();
        assert_eq!(s1.highlight_path, dest.join("loose_pack"));
        assert_eq!(
            fs::read_to_string(dest.join("loose_pack/a.txt")).unwrap(),
            "alpha"
        );

        // Second quick extract -> auto-renames to `loose_pack (1)` without overwriting!
        let s2 = engine
            .extract(
                &scattered_zip,
                &ExtractRequest::quick(dest.clone()),
                &cancel,
                &NoopCallbacks,
            )
            .unwrap();
        assert_eq!(s2.highlight_path, dest.join("loose_pack (1)"));
        assert_eq!(
            fs::read_to_string(dest.join("loose_pack (1)/b.txt")).unwrap(),
            "beta"
        );

        // 2. Disguised extension -> Magic Bytes sniffing still detects ZIP
        let disguised = tmp.path().join("mystery.bin");
        fs::copy(&scattered_zip, &disguised).unwrap();
        assert_eq!(
            engine.detect_format(&disguised).unwrap(),
            ArchiveFormat::Zip
        );
    }

    #[test]
    fn single_pass_smart_extract_for_tar_zst() {
        let tmp = tempdir().unwrap();
        let engine = ArchiveEngine::new();
        let cancel = CancelToken::new();

        // Single top-level dir TAR.ZST
        let root_dir = tmp.path().join("my_app");
        fs::create_dir_all(&root_dir).unwrap();
        fs::write(root_dir.join("run.txt"), "ok").unwrap();

        let tzst = tmp.path().join("release.tar.zst");
        engine
            .compress(
                &CompressRequest {
                    inputs: vec![root_dir],
                    output_path: tzst.clone(),
                    format: ArchiveFormat::TarZst,
                    level: CompressionLevel::Fast,
                    password: None,
                },
                &cancel,
                &NoopCallbacks,
            )
            .unwrap();

        let dest = tmp.path().join("dest_tzst");
        let summary = engine
            .extract(
                &tzst,
                &ExtractRequest::quick(dest.clone()),
                &cancel,
                &NoopCallbacks,
            )
            .unwrap();
        assert_eq!(summary.highlight_path, dest.join("my_app"));
        assert_eq!(
            fs::read_to_string(dest.join("my_app/run.txt")).unwrap(),
            "ok"
        );
    }
}

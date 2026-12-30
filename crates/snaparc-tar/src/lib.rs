use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use snaparc_core::{
    ArchiveBackend, ArchiveFormat, CancelToken, CompressRequest, CompressionLevel, ConflictState,
    ExtractRequest, OpenOptions, OpenedArchive, ProgressEvent, SnapError, SnapResult,
    TaskCallbacks, TaskPhase, VirtualTreeBuilder, collect_compress_inputs, safe_join,
    sanitize_archive_path, strip_archive_stem, to_long_path, transform_segments,
    write_stream_optimized,
};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

const IO_BUF_SIZE: usize = 256 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct TarBackend {
    format: ArchiveFormat,
}

impl TarBackend {
    pub const fn new(format: ArchiveFormat) -> Self {
        Self { format }
    }

    fn open_decompressed_reader(&self, path: &Path) -> SnapResult<Box<dyn Read>> {
        let file = File::open(to_long_path(path))?;
        let buffered = BufReader::with_capacity(IO_BUF_SIZE, file);
        match self.format {
            ArchiveFormat::Tar => Ok(Box::new(buffered)),
            ArchiveFormat::TarGz | ArchiveFormat::Gzip => Ok(Box::new(MultiGzDecoder::new(buffered))),
            ArchiveFormat::TarZst | ArchiveFormat::Zstd => {
                let dec = zstd::stream::read::Decoder::new(buffered)?;
                Ok(Box::new(dec))
            }
            other => Err(SnapError::UnsupportedFormat(
                other.display_name().to_string(),
            )),
        }
    }

    fn inspect_tar_stream(&self, path: &Path) -> SnapResult<OpenedArchive> {
        let file_size = fs::metadata(to_long_path(path))?.len();
        let reader = self.open_decompressed_reader(path)?;
        let mut archive = tar::Archive::new(reader);
        let mut builder = VirtualTreeBuilder::with_capacity(256);

        let entries = archive.entries()?;
        for (idx, entry_res) in entries.enumerate() {
            let entry = entry_res?;
            let raw_path = entry.path()?;
            let path_str = raw_path.to_string_lossy();
            let segments = sanitize_archive_path(&path_str)?;
            if segments.is_empty() {
                continue;
            }
            let header = entry.header();
            let entry_type = header.entry_type();
            let is_dir = entry_type.is_dir();
            let is_symlink = entry_type.is_symlink() || entry_type.is_hard_link();
            let size = header.size().unwrap_or(0);
            let mtime = header.mtime().unwrap_or(0) as i64;

            builder.insert_entry(
                &segments,
                is_dir,
                false,
                is_symlink,
                idx as u32,
                size,
                size,
                mtime,
            );
        }

        Ok(OpenedArchive {
            path: path.to_path_buf(),
            format: self.format,
            file_size,
            detected_encoding: "UTF-8".to_string(),
            source_volumes: vec![path.to_path_buf()],
            tree: builder.finish(),
        })
    }

    fn inspect_single_stream(&self, path: &Path) -> SnapResult<OpenedArchive> {
        let meta = fs::metadata(to_long_path(path))?;
        let file_size = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let inner_name = strip_archive_stem(path);
        let segments = sanitize_archive_path(&inner_name)?;
        let mut builder = VirtualTreeBuilder::with_capacity(2);
        builder.insert_entry(&segments, false, false, false, 0, file_size, file_size, mtime);

        Ok(OpenedArchive {
            path: path.to_path_buf(),
            format: self.format,
            file_size,
            detected_encoding: "UTF-8".to_string(),
            source_volumes: vec![path.to_path_buf()],
            tree: builder.finish(),
        })
    }

    fn extract_tar_stream(
        &self,
        path: &Path,
        output_dir: &Path,
        remap_top_dir: Option<&(String, String)>,
        request: &ExtractRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64)> {
        fs::create_dir_all(to_long_path(output_dir))?;
        let reader = self.open_decompressed_reader(path)?;
        let mut archive = tar::Archive::new(reader);

        let selected_set: Option<HashSet<usize>> = request
            .selected_indices
            .as_ref()
            .map(|ids| ids.iter().map(|&id| id as usize).collect());

        let conflict_state = ConflictState::new();
        let mut created_dirs: HashSet<PathBuf> = HashSet::new();
        created_dirs.insert(output_dir.to_path_buf());
        let mut dir_mtimes: Vec<(PathBuf, i64)> = Vec::new();

        let mut files_done = 0u64;
        let mut bytes_done = 0u64;
        let mut last_emit = Instant::now();

        for (idx, entry_res) in archive.entries()?.enumerate() {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            let mut entry = entry_res?;
            if let Some(ref set) = selected_set
                && !set.contains(&idx)
            {
                continue;
            }

            let raw_path = entry.path()?.to_string_lossy().into_owned();
            let raw_segments = sanitize_archive_path(&raw_path)?;
            let segments = transform_segments(
                &raw_segments,
                remap_top_dir,
                request.strip_prefix.as_deref(),
            );
            if segments.is_empty() {
                continue;
            }

            let dest = safe_join(output_dir, &segments)?;
            let header = entry.header();
            let entry_type = header.entry_type();
            let mtime = header.mtime().unwrap_or(0) as i64;
            let expected_size = header.size().ok();

            if entry_type.is_dir() {
                if created_dirs.insert(dest.clone()) {
                    fs::create_dir_all(to_long_path(&dest))?;
                }
                if mtime > 0 {
                    dir_mtimes.push((dest, mtime));
                }
                continue;
            }

            // Skip special device nodes / symlinks for Windows safety
            if !entry_type.is_file() {
                continue;
            }

            if let Some(parent) = dest.parent()
                && created_dirs.insert(parent.to_path_buf())
            {
                fs::create_dir_all(to_long_path(parent))?;
            }

            let Some((_final_path, mut out_file)) =
                conflict_state.open_target_file(&dest, request.conflict_policy, callbacks)?
            else {
                files_done += 1;
                continue;
            };

            write_stream_optimized(
                &mut entry,
                &mut out_file,
                expected_size,
                if mtime > 0 { Some(mtime) } else { None },
                cancel,
                |chunk| {
                    bytes_done += chunk;
                    if last_emit.elapsed().as_millis() >= 33 {
                        last_emit = Instant::now();
                        callbacks.on_progress(ProgressEvent {
                            phase: TaskPhase::Extracting,
                            bytes_done,
                            bytes_total: 0,
                            files_done,
                            files_total: 0,
                            current_item: raw_path.clone(),
                        });
                    }
                },
            )?;

            files_done += 1;
            if last_emit.elapsed().as_millis() >= 33 {
                last_emit = Instant::now();
                callbacks.on_progress(ProgressEvent {
                    phase: TaskPhase::Extracting,
                    bytes_done,
                    bytes_total: 0,
                    files_done,
                    files_total: 0,
                    current_item: raw_path,
                });
            }
        }

        dir_mtimes.sort_unstable_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
        for (dir, mtime) in dir_mtimes {
            let st = UNIX_EPOCH + std::time::Duration::from_secs(mtime as u64);
            let _ = fs::set_times(to_long_path(&dir), fs::FileTimes::new().set_modified(st));
        }

        callbacks.on_progress(ProgressEvent {
            phase: TaskPhase::Finalizing,
            bytes_done,
            bytes_total: bytes_done,
            files_done,
            files_total: files_done,
            current_item: String::new(),
        });

        Ok((files_done, bytes_done))
    }

    fn extract_single_stream(
        &self,
        path: &Path,
        output_dir: &Path,
        request: &ExtractRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64)> {
        fs::create_dir_all(to_long_path(output_dir))?;
        let inner_name = strip_archive_stem(path);
        let segments = sanitize_archive_path(&inner_name)?;
        let dest = safe_join(output_dir, &segments)?;

        let conflict_state = ConflictState::new();
        let Some((_final_path, mut out_file)) =
            conflict_state.open_target_file(&dest, request.conflict_policy, callbacks)?
        else {
            return Ok((0, 0));
        };

        let mut reader = self.open_decompressed_reader(path)?;
        let mut bytes_done = 0u64;
        let mut last_emit = Instant::now();

        write_stream_optimized(&mut reader, &mut out_file, None, None, cancel, |chunk| {
            bytes_done += chunk;
            if last_emit.elapsed().as_millis() >= 33 {
                last_emit = Instant::now();
                callbacks.on_progress(ProgressEvent {
                    phase: TaskPhase::Extracting,
                    bytes_done,
                    bytes_total: 0,
                    files_done: 0,
                    files_total: 1,
                    current_item: inner_name.clone(),
                });
            }
        })?;

        Ok((1, bytes_done))
    }

    fn write_tar_to<W: Write>(
        &self,
        writer: W,
        request: &CompressRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64, W)> {
        let items = collect_compress_inputs(&request.inputs)?;
        let total_bytes: u64 = items.iter().map(|i| i.size).sum();
        let total_files = items.iter().filter(|i| !i.is_dir).count() as u64;

        let mut builder = tar::Builder::new(writer);
        let mut bytes_done = 0u64;
        let mut files_done = 0u64;
        let mut last_emit = Instant::now();

        for item in items {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }

            if item.is_dir {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                header.set_mode(0o755);
                if let Some(m) = item.modified
                    && let Ok(d) = m.duration_since(UNIX_EPOCH)
                {
                    header.set_mtime(d.as_secs());
                }
                header.set_cksum();
                builder.append_data(&mut header, &item.archive_path, std::io::empty())?;
                continue;
            }

            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(item.size);
            header.set_mode(0o644);
            if let Some(m) = item.modified
                && let Ok(d) = m.duration_since(UNIX_EPOCH)
            {
                header.set_mtime(d.as_secs());
            }
            header.set_cksum();

            let file = File::open(to_long_path(&item.disk_path))?;
            let progress_reader = TarProgressReader {
                inner: file,
                cancel,
                bytes_done: &mut bytes_done,
                total_bytes,
                files_done,
                total_files,
                item_name: &item.archive_path,
                last_emit: &mut last_emit,
                callbacks,
            };
            builder.append_data(&mut header, &item.archive_path, progress_reader)?;
            files_done += 1;
        }

        let inner = builder.into_inner()?;
        Ok((files_done, bytes_done, inner))
    }

    fn compress_single_stream<W: Write>(
        &self,
        mut writer: W,
        request: &CompressRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64, W)> {
        let input = request
            .inputs
            .first()
            .ok_or_else(|| SnapError::InvalidArchive("no input file provided".to_string()))?;
        let meta = fs::metadata(to_long_path(input))?;
        if !meta.is_file() {
            return Err(SnapError::UnsupportedFormat(
                "GZIP/ZSTD single-file streams only support a single file; use TAR.GZ or TAR.ZST for folders"
                    .to_string(),
            ));
        }

        let total = meta.len();
        let name = input
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_string();
        let mut src = File::open(to_long_path(input))?;
        let mut buf = vec![0u8; IO_BUF_SIZE];
        let mut done = 0u64;
        let mut last_emit = Instant::now();

        loop {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            done += n as u64;
            if last_emit.elapsed().as_millis() >= 33 {
                last_emit = Instant::now();
                callbacks.on_progress(ProgressEvent {
                    phase: TaskPhase::Compressing,
                    bytes_done: done,
                    bytes_total: total,
                    files_done: 0,
                    files_total: 1,
                    current_item: name.clone(),
                });
            }
        }
        Ok((1, done, writer))
    }
}

impl ArchiveBackend for TarBackend {
    fn format(&self) -> ArchiveFormat {
        self.format
    }

    fn inspect(&self, path: &Path, _options: &OpenOptions) -> SnapResult<OpenedArchive> {
        match self.format {
            ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarZst => {
                self.inspect_tar_stream(path)
            }
            ArchiveFormat::Gzip | ArchiveFormat::Zstd => self.inspect_single_stream(path),
            other => Err(SnapError::UnsupportedFormat(
                other.display_name().to_string(),
            )),
        }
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
        match self.format {
            ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarZst => {
                self.extract_tar_stream(path, output_dir, remap_top_dir, request, cancel, callbacks)
            }
            ArchiveFormat::Gzip | ArchiveFormat::Zstd => {
                self.extract_single_stream(path, output_dir, request, cancel, callbacks)
            }
            other => Err(SnapError::UnsupportedFormat(
                other.display_name().to_string(),
            )),
        }
    }

    fn compress(
        &self,
        request: &CompressRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64)> {
        if let Some(parent) = request.output_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let out_file = File::create(to_long_path(&request.output_path))?;
        let buffered = BufWriter::with_capacity(IO_BUF_SIZE, out_file);

        let gz_level = match request.level {
            CompressionLevel::Store => Compression::none(),
            CompressionLevel::Fast => Compression::fast(),
            CompressionLevel::Normal => Compression::default(),
            CompressionLevel::Maximum => Compression::best(),
        };
        let zstd_level = match request.level {
            CompressionLevel::Store => 1,
            CompressionLevel::Fast => 1,
            CompressionLevel::Normal => 3,
            CompressionLevel::Maximum => 19,
        };
        let threads = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4)
            .clamp(1, 8);

        match self.format {
            ArchiveFormat::Tar => {
                let (files, bytes, mut w) =
                    self.write_tar_to(buffered, request, cancel, callbacks)?;
                w.flush()?;
                Ok((files, bytes))
            }
            ArchiveFormat::TarGz => {
                let enc = GzEncoder::new(buffered, gz_level);
                let (files, bytes, enc) = self.write_tar_to(enc, request, cancel, callbacks)?;
                let mut inner = enc.finish()?;
                inner.flush()?;
                Ok((files, bytes))
            }
            ArchiveFormat::TarZst => {
                let mut enc = zstd::stream::write::Encoder::new(buffered, zstd_level)?;
                let _ = enc.multithread(threads);
                let (files, bytes, enc) = self.write_tar_to(enc, request, cancel, callbacks)?;
                let mut inner = enc.finish()?;
                inner.flush()?;
                Ok((files, bytes))
            }
            ArchiveFormat::Gzip => {
                let enc = GzEncoder::new(buffered, gz_level);
                let (files, bytes, enc) =
                    self.compress_single_stream(enc, request, cancel, callbacks)?;
                let mut inner = enc.finish()?;
                inner.flush()?;
                Ok((files, bytes))
            }
            ArchiveFormat::Zstd => {
                let mut enc = zstd::stream::write::Encoder::new(buffered, zstd_level)?;
                let _ = enc.multithread(threads);
                let (files, bytes, enc) =
                    self.compress_single_stream(enc, request, cancel, callbacks)?;
                let mut inner = enc.finish()?;
                inner.flush()?;
                Ok((files, bytes))
            }
            other => Err(SnapError::UnsupportedFormat(
                other.display_name().to_string(),
            )),
        }
    }
}

struct TarProgressReader<'a, R> {
    inner: R,
    cancel: &'a CancelToken,
    bytes_done: &'a mut u64,
    total_bytes: u64,
    files_done: u64,
    total_files: u64,
    item_name: &'a str,
    last_emit: &'a mut Instant,
    callbacks: &'a dyn TaskCallbacks,
}

impl<R: Read> Read for TarProgressReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "cancelled",
            ));
        }
        let n = self.inner.read(buf)?;
        if n > 0 {
            *self.bytes_done += n as u64;
            if self.last_emit.elapsed().as_millis() >= 33 {
                *self.last_emit = Instant::now();
                self.callbacks.on_progress(ProgressEvent {
                    phase: TaskPhase::Compressing,
                    bytes_done: *self.bytes_done,
                    bytes_total: self.total_bytes,
                    files_done: self.files_done,
                    files_total: self.total_files,
                    current_item: self.item_name.to_string(),
                });
            }
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaparc_core::NoopCallbacks;
    use tempfile::tempdir;

    #[test]
    fn roundtrip_tar_gz_and_tar_zst() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("pkg");
        fs::create_dir_all(src.join("bin")).unwrap();
        fs::write(src.join("readme.txt"), "hello tar stream").unwrap();
        fs::write(src.join("bin/data.bin"), vec![42u8; 4096]).unwrap();

        for (fmt, name) in [
            (ArchiveFormat::Tar, "out.tar"),
            (ArchiveFormat::TarGz, "out.tar.gz"),
            (ArchiveFormat::TarZst, "out.tar.zst"),
        ] {
            let backend = TarBackend::new(fmt);
            let archive_path = tmp.path().join(name);
            let cancel = CancelToken::new();

            let creq = CompressRequest {
                inputs: vec![src.clone()],
                output_path: archive_path.clone(),
                format: fmt,
                level: CompressionLevel::Fast,
                password: None,
            };
            let (cf, _) = backend.compress(&creq, &cancel, &NoopCallbacks).unwrap();
            assert_eq!(cf, 2);

            let opened = backend
                .inspect(&archive_path, &OpenOptions::default())
                .unwrap();
            assert_eq!(opened.tree.total_files(), 2);

            let out = tmp.path().join(format!("ext_{name}"));
            let ereq = ExtractRequest::quick(out.clone());
            let (ef, _) = backend
                .extract(&archive_path, &out, None, &ereq, &cancel, &NoopCallbacks)
                .unwrap();
            assert_eq!(ef, 2);
            assert_eq!(
                fs::read_to_string(out.join("pkg/readme.txt")).unwrap(),
                "hello tar stream"
            );
        }
    }
}

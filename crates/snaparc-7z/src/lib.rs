use sevenz_rust2::encoder_options::{AesEncoderOptions, EncoderOptions, Lzma2Options};
use sevenz_rust2::{
    ArchiveEntry, ArchiveReader, ArchiveWriter, EncoderConfiguration, EncoderMethod, EntryDecision,
    Error as SzError, NtTime, Password, SourceReader,
};
use snaparc_core::{
    ArchiveBackend, ArchiveFormat, ArchiveInputItem, CancelToken, CompressRequest,
    CompressionLevel, ConflictState, ExtractRequest, OpenOptions, OpenedArchive, ProgressEvent,
    SnapError, SnapResult, TaskCallbacks, TaskPhase, VirtualTreeBuilder, collect_compress_inputs,
    precreate_directories, safe_join, sanitize_archive_path, to_long_path, transform_segments,
    write_stream_optimized,
};
use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Cap solid block size & file count so solid compression achieves high ratio and full multi-core
/// LZMA2 throughput while keeping peak memory and random-access extraction overhead strictly bounded.
const SOLID_BLOCK_MAX_BYTES: u64 = 64 * 1024 * 1024;
const SOLID_BLOCK_MAX_FILES: usize = 512;
const IO_BUF_SIZE: usize = 256 * 1024;
const FILE_READ_BUF_SIZE: usize = 64 * 1024;

#[derive(Debug, Default, Clone, Copy)]
pub struct SevenZBackend;

impl SevenZBackend {
    pub fn new() -> Self {
        Self
    }
}

fn nt_time_to_unix(has_date: bool, nt: NtTime) -> i64 {
    if !has_date {
        return 0;
    }
    let st: SystemTime = nt.into();
    st.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn map_sz_error(err: SzError) -> SnapError {
    match err {
        SzError::PasswordRequired => SnapError::PasswordRequired,
        SzError::MaybeBadPassword(_) => SnapError::WrongPassword,
        SzError::Io(e, _) | SzError::FileOpen(e, _) => SnapError::Io(e),
        SzError::BadSignature(_)
        | SzError::ChecksumVerificationFailed
        | SzError::NextHeaderCrcMismatch => SnapError::InvalidArchive(err.to_string()),
        other => SnapError::Backend(other.to_string()),
    }
}

fn make_password(pw: Option<&str>) -> Password {
    match pw {
        Some(s) if !s.is_empty() => Password::from(s),
        _ => Password::empty(),
    }
}

fn archive_has_encrypted_blocks(archive: &sevenz_rust2::Archive) -> bool {
    archive.blocks.iter().any(|block| {
        block
            .coders
            .iter()
            .any(|c| c.encoder_method_id() == EncoderMethod::AES256_SHA256.id())
    })
}

impl ArchiveBackend for SevenZBackend {
    fn format(&self) -> ArchiveFormat {
        ArchiveFormat::SevenZ
    }

    fn inspect(&self, path: &Path, options: &OpenOptions) -> SnapResult<OpenedArchive> {
        let long = to_long_path(path);
        let file = File::open(&long)?;
        let file_size = file.metadata()?.len();
        let pw = make_password(options.password.as_deref());
        let reader = ArchiveReader::new(BufReader::with_capacity(128 * 1024, file), pw)
            .map_err(map_sz_error)?;

        let archive = reader.archive();
        let encrypted_archive = archive_has_encrypted_blocks(archive);
        let mut builder = VirtualTreeBuilder::with_capacity(archive.files.len());

        for (idx, entry) in archive.files.iter().enumerate() {
            if entry.is_anti_item {
                continue;
            }
            let segments = sanitize_archive_path(&entry.name)?;
            if segments.is_empty() {
                continue;
            }
            let mtime = nt_time_to_unix(entry.has_last_modified_date, entry.last_modified_date);
            builder.insert_entry(
                &segments,
                entry.is_directory,
                encrypted_archive,
                false,
                idx as u32,
                entry.size,
                entry.compressed_size,
                mtime,
            );
        }

        Ok(OpenedArchive {
            path: path.to_path_buf(),
            format: ArchiveFormat::SevenZ,
            file_size,
            detected_encoding: "UTF-8".to_string(),
            source_volumes: vec![path.to_path_buf()],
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
        let long = to_long_path(path);
        let archive_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive.7z");

        let mut active_password = request.password.clone();
        let mut retry = false;

        // Open archive (handles encrypted headers `-mhe=on` via password callback)
        let mut reader = loop {
            let file = File::open(&long)?;
            let pw = make_password(active_password.as_deref());
            match ArchiveReader::new(BufReader::with_capacity(128 * 1024, file), pw) {
                Ok(r) => break r,
                Err(SzError::PasswordRequired | SzError::MaybeBadPassword(_)) => {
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
                Err(e) => return Err(map_sz_error(e)),
            }
        };

        // If content blocks are encrypted (headers unencrypted) and no password supplied yet, prompt now.
        if archive_has_encrypted_blocks(reader.archive()) && active_password.is_none() {
            match callbacks.request_password(archive_name, false) {
                Some(pw) => {
                    active_password = Some(pw);
                    let file = File::open(&long)?;
                    reader = ArchiveReader::new(
                        BufReader::with_capacity(128 * 1024, file),
                        make_password(active_password.as_deref()),
                    )
                    .map_err(map_sz_error)?;
                }
                None => return Err(SnapError::PasswordRequired),
            }
        }

        let selected_set: Option<HashSet<usize>> = request
            .selected_indices
            .as_ref()
            .map(|ids| ids.iter().map(|&id| id as usize).collect());

        // Pre-plan paths and directories so NTFS directory creation happens once upfront
        let mut dirs_to_create: Vec<PathBuf> = vec![output_dir.to_path_buf()];
        let mut dir_mtimes: Vec<(PathBuf, i64)> = Vec::new();
        let mut total_bytes = 0u64;
        let mut total_files = 0u64;

        for (idx, entry) in reader.archive().files.iter().enumerate() {
            if entry.is_anti_item {
                continue;
            }
            if let Some(ref set) = selected_set
                && !set.contains(&idx)
            {
                continue;
            }
            let raw_segments = sanitize_archive_path(&entry.name)?;
            let segments = transform_segments(
                &raw_segments,
                remap_top_dir,
                request.strip_prefix.as_deref(),
            );
            if segments.is_empty() {
                continue;
            }
            let dest = safe_join(output_dir, &segments)?;
            let mtime = nt_time_to_unix(entry.has_last_modified_date, entry.last_modified_date);
            if entry.is_directory {
                dirs_to_create.push(dest.clone());
                if mtime > 0 {
                    dir_mtimes.push((dest, mtime));
                }
            } else {
                if let Some(parent) = dest.parent() {
                    dirs_to_create.push(parent.to_path_buf());
                }
                total_bytes = total_bytes.saturating_add(entry.size);
                total_files += 1;
            }
        }

        // Adapt LZMA2 decoder thread count to archive size so small/medium 7z archives stream
        // with low peak RAM (avoiding Lzma2ReaderMt's per-worker chunk buffers) while large
        // multi-chunk archives still benefit from parallel decoding.
        let decode_threads = choose_decode_threads(total_bytes, request.io_threads);
        reader.set_thread_count(decode_threads);

        precreate_directories(&mut dirs_to_create)?;

        let conflict_state = ConflictState::new();
        let policy = request.conflict_policy;
        let mut files_done = 0u64;
        let mut bytes_done = 0u64;
        let mut entry_idx = 0usize;
        let mut last_emit = Instant::now();
        let mut inner_err: Option<SnapError> = None;

        callbacks.on_progress(ProgressEvent {
            phase: TaskPhase::Extracting,
            bytes_done: 0,
            bytes_total: total_bytes,
            files_done: 0,
            files_total: total_files,
            current_item: String::new(),
        });

        let iter_res = reader.for_each_entries_with_decision(|entry, entry_reader| {
            let current_idx = entry_idx;
            entry_idx += 1;

            if cancel.is_cancelled() {
                inner_err = Some(SnapError::Cancelled);
                return Ok(EntryDecision::Stop);
            }
            if entry.is_anti_item {
                return Ok(EntryDecision::Continue);
            }
            if let Some(ref set) = selected_set
                && !set.contains(&current_idx)
            {
                return Ok(EntryDecision::Continue);
            }

            let raw_segments = match sanitize_archive_path(&entry.name) {
                Ok(s) => s,
                Err(e) => {
                    inner_err = Some(e);
                    return Ok(EntryDecision::Stop);
                }
            };
            let segments = transform_segments(
                &raw_segments,
                remap_top_dir,
                request.strip_prefix.as_deref(),
            );
            if segments.is_empty() || entry.is_directory {
                return Ok(EntryDecision::Continue);
            }

            let dest = match safe_join(output_dir, &segments) {
                Ok(p) => p,
                Err(e) => {
                    inner_err = Some(e);
                    return Ok(EntryDecision::Stop);
                }
            };

            let target = match conflict_state.open_target_file(&dest, policy, callbacks) {
                Ok(t) => t,
                Err(e) => {
                    inner_err = Some(e);
                    return Ok(EntryDecision::Stop);
                }
            };

            let Some((_final_path, mut out_file)) = target else {
                files_done += 1;
                return Ok(EntryDecision::Continue);
            };

            let mtime = nt_time_to_unix(entry.has_last_modified_date, entry.last_modified_date);
            let mut boxed_reader = entry_reader;
            let write_res = write_stream_optimized(
                &mut boxed_reader,
                &mut out_file,
                Some(entry.size),
                if mtime > 0 { Some(mtime) } else { None },
                cancel,
                |chunk| {
                    bytes_done += chunk;
                    if last_emit.elapsed().as_millis() >= 33 {
                        last_emit = Instant::now();
                        callbacks.on_progress(ProgressEvent {
                            phase: TaskPhase::Extracting,
                            bytes_done,
                            bytes_total: total_bytes,
                            files_done,
                            files_total: total_files,
                            current_item: entry.name.clone(),
                        });
                    }
                },
            );

            match write_res {
                Ok(_) => {
                    files_done += 1;
                    if last_emit.elapsed().as_millis() >= 33 || files_done == total_files {
                        last_emit = Instant::now();
                        callbacks.on_progress(ProgressEvent {
                            phase: TaskPhase::Extracting,
                            bytes_done,
                            bytes_total: total_bytes,
                            files_done,
                            files_total: total_files,
                            current_item: entry.name.clone(),
                        });
                    }
                    Ok(EntryDecision::Continue)
                }
                Err(e) => {
                    inner_err = Some(e);
                    Ok(EntryDecision::Stop)
                }
            }
        });

        if let Some(e) = inner_err {
            return Err(e);
        }
        iter_res.map_err(map_sz_error)?;

        // Restore directory mtimes bottom-up
        dir_mtimes.sort_unstable_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
        for (dir, mtime) in dir_mtimes {
            let st = UNIX_EPOCH + std::time::Duration::from_secs(mtime as u64);
            let _ = fs::set_times(to_long_path(&dir), fs::FileTimes::new().set_modified(st));
        }

        Ok((files_done, bytes_done))
    }

    fn compress(
        &self,
        request: &CompressRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64)> {
        let items = collect_compress_inputs(&request.inputs)?;
        let total_bytes: u64 = items.iter().map(|i| i.size).sum();
        let total_files = items.iter().filter(|i| !i.is_dir).count() as u64;

        if let Some(parent) = request.output_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let out_file = File::create(to_long_path(&request.output_path))?;
        let buffered = BufWriter::with_capacity(IO_BUF_SIZE, out_file);
        let mut writer = ArchiveWriter::new(buffered).map_err(map_sz_error)?;

        let threads = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4)
            .clamp(1, 8);

        let has_password = request.password.as_deref().is_some_and(|s| !s.is_empty());
        if has_password {
            writer.set_encrypt_header(true);
        }

        // Set default methods upfront (also ensures encrypted headers work for empty-only archives).
        writer.set_content_methods(build_block_methods(
            request.level,
            total_bytes,
            threads,
            request.password.as_deref(),
        ));

        let mut dirs: Vec<ArchiveInputItem> = Vec::new();
        let mut empty_files: Vec<ArchiveInputItem> = Vec::new();
        let mut data_files: Vec<ArchiveInputItem> = Vec::new();

        for item in items {
            if item.is_dir {
                dirs.push(item);
            } else if item.size == 0 {
                empty_files.push(item);
            } else {
                data_files.push(item);
            }
        }

        // Write directory & zero-byte metadata entries without spawning LZMA2 blocks.
        for item in dirs {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            let mut entry = ArchiveEntry::new_directory(item.archive_path.trim_end_matches('/'));
            if let Some(mtime) = item.modified
                && let Ok(nt) = NtTime::try_from(mtime)
            {
                entry.has_last_modified_date = true;
                entry.last_modified_date = nt;
            }
            writer
                .push_archive_entry::<&[u8]>(entry, None)
                .map_err(map_sz_error)?;
        }

        let tracker = Rc::new(RefCell::new(CompressProgress {
            bytes_done: 0,
            total_bytes,
            files_done: 0,
            total_files,
            last_emit: Instant::now(),
            callbacks,
        }));

        for item in empty_files {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            let mut entry = ArchiveEntry::new_file(&item.archive_path);
            entry.size = 0;
            if let Some(mtime) = item.modified
                && let Ok(nt) = NtTime::try_from(mtime)
            {
                entry.has_last_modified_date = true;
                entry.last_modified_date = nt;
            }
            writer
                .push_archive_entry::<&[u8]>(entry, None)
                .map_err(map_sz_error)?;
            tracker.borrow_mut().on_file_done(&item.archive_path);
        }

        // Group files by extension inside solid blocks so similar binaries/text share LZMA2 dictionary.
        data_files.sort_by(|a, b| {
            let ea = ext_lower(&a.archive_path);
            let eb = ext_lower(&b.archive_path);
            ea.cmp(&eb)
                .then_with(|| a.archive_path.cmp(&b.archive_path))
        });

        // Partition sorted files into bounded solid blocks (<= 64 MB or <= 512 files each).
        let mut block_entries: Vec<ArchiveEntry> = Vec::new();
        let mut block_readers: Vec<SourceReader<LazyProgressReader<'_>>> = Vec::new();
        let mut block_bytes: u64 = 0;

        for item in data_files {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            let would_overflow = !block_entries.is_empty()
                && (block_entries.len() >= SOLID_BLOCK_MAX_FILES
                    || block_bytes.saturating_add(item.size) > SOLID_BLOCK_MAX_BYTES);
            if would_overflow {
                flush_solid_block(
                    &mut writer,
                    &mut block_entries,
                    &mut block_readers,
                    block_bytes,
                    request.level,
                    threads,
                    request.password.as_deref(),
                )?;
                block_bytes = 0;
            }

            let mut entry = ArchiveEntry::new_file(&item.archive_path);
            entry.size = item.size;
            if let Some(mtime) = item.modified
                && let Ok(nt) = NtTime::try_from(mtime)
            {
                entry.has_last_modified_date = true;
                entry.last_modified_date = nt;
            }
            let reader = LazyProgressReader {
                disk_path: to_long_path(&item.disk_path),
                archive_path: item.archive_path,
                file: None,
                finished: false,
                cancel,
                tracker: Rc::clone(&tracker),
            };
            block_bytes = block_bytes.saturating_add(item.size);
            block_entries.push(entry);
            block_readers.push(SourceReader::new(reader));
        }

        if !block_entries.is_empty() {
            flush_solid_block(
                &mut writer,
                &mut block_entries,
                &mut block_readers,
                block_bytes,
                request.level,
                threads,
                request.password.as_deref(),
            )?;
        }

        let mut buffered_out = writer.finish().map_err(SnapError::Io)?;
        buffered_out.flush()?;

        let (files_done, bytes_done) = {
            let t = tracker.borrow();
            (t.files_done, t.bytes_done)
        };
        callbacks.on_progress(ProgressEvent {
            phase: TaskPhase::Compressing,
            bytes_done,
            bytes_total: total_bytes,
            files_done,
            files_total: total_files,
            current_item: String::new(),
        });
        Ok((files_done, bytes_done))
    }
}

fn choose_decode_threads(total_unpacked_bytes: u64, requested_threads: usize) -> u32 {
    if requested_threads > 0 {
        return (requested_threads as u32).clamp(1, 8);
    }
    let cores = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    if total_unpacked_bytes <= 64 * 1024 * 1024 {
        1
    } else if total_unpacked_bytes <= 256 * 1024 * 1024 {
        cores.min(2)
    } else {
        cores.min(4)
    }
}

fn ext_lower(path: &str) -> String {
    let fname = path.rsplit('/').next().unwrap_or(path);
    fname
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Build LZMA2 (and optional AES-256) encoder methods tuned to the solid block size so multi-core
/// encoding saturates CPU cores without wasting dictionary memory on small blocks.
fn build_block_methods(
    level: CompressionLevel,
    block_bytes: u64,
    threads: u32,
    password: Option<&str>,
) -> Vec<EncoderConfiguration> {
    let mut methods = match level {
        CompressionLevel::Store => vec![EncoderConfiguration::new(EncoderMethod::COPY)],
        CompressionLevel::Fast => {
            let mt_threads = threads.min(6);
            let opt = if block_bytes >= 2 * 1024 * 1024 && mt_threads > 1 {
                let chunk =
                    (block_bytes / u64::from(mt_threads)).clamp(1024 * 1024, 4 * 1024 * 1024);
                Lzma2Options::from_level_mt(1, mt_threads, chunk)
            } else {
                let mut o = Lzma2Options::from_level(1);
                o.set_dictionary_size(block_bytes.clamp(64 * 1024, 1024 * 1024) as u32);
                o
            };
            vec![
                EncoderConfiguration::new(EncoderMethod::LZMA2)
                    .with_options(EncoderOptions::Lzma2(opt)),
            ]
        }
        CompressionLevel::Normal => {
            // Preset 4 (Normal Bt4) with 2 MB dictionary keeps per-worker encoder memory around
            // ~24 MB so up to 4 parallel workers stay around ~140 MB peak WS while matching
            // multi-core native C++ throughput.
            const NORMAL_DICT: u32 = 2 * 1024 * 1024;
            let mt_threads = threads.min(4);
            let opt = if block_bytes >= 4 * 1024 * 1024 && mt_threads > 1 {
                let chunk =
                    (block_bytes / u64::from(mt_threads)).clamp(2 * 1024 * 1024, 8 * 1024 * 1024);
                let mut o = Lzma2Options::from_level_mt(4, mt_threads, chunk);
                o.set_dictionary_size(NORMAL_DICT);
                o
            } else {
                let mut o = Lzma2Options::from_level(4);
                o.set_dictionary_size(block_bytes.clamp(64 * 1024, u64::from(NORMAL_DICT)) as u32);
                o
            };
            vec![
                EncoderConfiguration::new(EncoderMethod::LZMA2)
                    .with_options(EncoderOptions::Lzma2(opt)),
            ]
        }
        CompressionLevel::Maximum => {
            // Preset 7 uses 16 MB Bt4 dictionary; cap at 2 MT workers to avoid excessive RAM spikes.
            let mt_threads = threads.min(2);
            let opt = if block_bytes >= 24 * 1024 * 1024 && mt_threads > 1 {
                let chunk =
                    (block_bytes / u64::from(mt_threads)).clamp(16 * 1024 * 1024, 32 * 1024 * 1024);
                Lzma2Options::from_level_mt(7, mt_threads, chunk)
            } else {
                let mut o = Lzma2Options::from_level(7);
                o.set_dictionary_size(block_bytes.clamp(64 * 1024, 16 * 1024 * 1024) as u32);
                o
            };
            vec![
                EncoderConfiguration::new(EncoderMethod::LZMA2)
                    .with_options(EncoderOptions::Lzma2(opt)),
            ]
        }
    };

    if let Some(pw) = password
        && !pw.is_empty()
    {
        methods.push(
            EncoderConfiguration::new(EncoderMethod::AES256_SHA256).with_options(
                EncoderOptions::Aes(AesEncoderOptions::new(Password::from(pw))),
            ),
        );
    }
    methods
}

fn flush_solid_block<W: Write + std::io::Seek>(
    writer: &mut ArchiveWriter<W>,
    entries: &mut Vec<ArchiveEntry>,
    readers: &mut Vec<SourceReader<LazyProgressReader<'_>>>,
    block_bytes: u64,
    level: CompressionLevel,
    threads: u32,
    password: Option<&str>,
) -> SnapResult<()> {
    writer.set_content_methods(build_block_methods(level, block_bytes, threads, password));
    let batch_entries = std::mem::take(entries);
    let batch_readers = std::mem::take(readers);
    writer
        .push_archive_entries(batch_entries, batch_readers)
        .map_err(map_sz_error)?;
    Ok(())
}

struct CompressProgress<'a> {
    bytes_done: u64,
    total_bytes: u64,
    files_done: u64,
    total_files: u64,
    last_emit: Instant,
    callbacks: &'a dyn TaskCallbacks,
}

impl CompressProgress<'_> {
    fn on_bytes(&mut self, n: u64, item_name: &str) {
        self.bytes_done += n;
        if self.last_emit.elapsed().as_millis() >= 33 {
            self.last_emit = Instant::now();
            self.callbacks.on_progress(ProgressEvent {
                phase: TaskPhase::Compressing,
                bytes_done: self.bytes_done,
                bytes_total: self.total_bytes,
                files_done: self.files_done,
                files_total: self.total_files,
                current_item: item_name.to_string(),
            });
        }
    }

    fn on_file_done(&mut self, item_name: &str) {
        self.files_done += 1;
        if self.last_emit.elapsed().as_millis() >= 33 || self.files_done == self.total_files {
            self.last_emit = Instant::now();
            self.callbacks.on_progress(ProgressEvent {
                phase: TaskPhase::Compressing,
                bytes_done: self.bytes_done,
                bytes_total: self.total_bytes,
                files_done: self.files_done,
                files_total: self.total_files,
                current_item: item_name.to_string(),
            });
        }
    }
}

/// Lazily opens a source file with a 64 KB `BufReader` on first read and releases the OS handle
/// immediately upon EOF, keeping active file handles at 1 even across 512-file solid blocks.
struct LazyProgressReader<'a> {
    disk_path: PathBuf,
    archive_path: String,
    file: Option<BufReader<File>>,
    finished: bool,
    cancel: &'a CancelToken,
    tracker: Rc<RefCell<CompressProgress<'a>>>,
}

impl Read for LazyProgressReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.finished {
            return Ok(0);
        }
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "cancelled",
            ));
        }
        if self.file.is_none() {
            let f = File::open(&self.disk_path)?;
            self.file = Some(BufReader::with_capacity(FILE_READ_BUF_SIZE, f));
        }
        let n = self.file.as_mut().unwrap().read(buf)?;
        if n > 0 {
            self.tracker
                .borrow_mut()
                .on_bytes(n as u64, &self.archive_path);
        } else {
            self.file = None;
            self.finished = true;
            self.tracker.borrow_mut().on_file_done(&self.archive_path);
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
    fn sevenz_roundtrip_and_aes256_encryption() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("docs");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("hello.txt"), "SnapArc 7z pure Rust test!").unwrap();
        fs::write(src.join("nested/中文.md"), "多核 LZMA2 + AES-256 加密测试").unwrap();

        let archive_path = tmp.path().join("docs.7z");
        let backend = SevenZBackend::new();
        let cancel = CancelToken::new();

        let req = CompressRequest {
            inputs: vec![src.clone()],
            output_path: archive_path.clone(),
            format: ArchiveFormat::SevenZ,
            level: CompressionLevel::Fast,
            password: Some("pass7z".to_string()),
        };
        let (count, _) = backend.compress(&req, &cancel, &NoopCallbacks).unwrap();
        assert_eq!(count, 2);

        // Encrypted header requires password
        assert!(matches!(
            backend.inspect(&archive_path, &OpenOptions::default()),
            Err(SnapError::PasswordRequired | SnapError::WrongPassword)
        ));

        let opened = backend
            .inspect(
                &archive_path,
                &OpenOptions {
                    password: Some("pass7z".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(opened.tree.total_files(), 2);
        assert!(opened.tree.has_encrypted());

        let out = tmp.path().join("extracted");
        let mut ext_req = ExtractRequest::quick(out.clone());
        ext_req.password = Some("pass7z".to_string());
        let (ext_files, _) = backend
            .extract(&archive_path, &out, None, &ext_req, &cancel, &NoopCallbacks)
            .unwrap();
        assert_eq!(ext_files, 2);
        assert_eq!(
            fs::read_to_string(out.join("docs/nested/中文.md")).unwrap(),
            "多核 LZMA2 + AES-256 加密测试"
        );
    }
}

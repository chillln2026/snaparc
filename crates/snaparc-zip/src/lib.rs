mod positioned;

use crate::positioned::PositionedFile;
use crossbeam_channel::bounded;
use rayon::prelude::*;
use snaparc_core::{
    ArchiveBackend, ArchiveFormat, ArchiveInputItem, BatchNameDecoder, CancelToken,
    CompressRequest, CompressionLevel, ConflictState, EncodingOverride, ExtractRequest,
    OpenOptions, OpenedArchive, ProgressEvent, SnapError, SnapResult, TaskCallbacks, TaskPhase,
    VirtualTreeBuilder, collect_compress_inputs, precreate_directories, safe_join,
    sanitize_archive_path, to_long_path, transform_segments, write_stream_optimized,
};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Instant, UNIX_EPOCH};
use zip::result::ZipError;
use zip::write::{FileOptions, SimpleFileOptions};
use zip::{AesMode, CompressionMethod, DateTime, ZipArchive, ZipWriter};

const ZIP_FLAG_UTF8: u16 = 1 << 11;

#[derive(Debug, Default, Clone, Copy)]
pub struct ZipBackend;

impl ZipBackend {
    pub fn new() -> Self {
        Self
    }
}

fn zip_datetime_to_unix(dt: Option<DateTime>) -> i64 {
    let Some(dt) = dt else {
        return 0;
    };
    let Ok(pdt) = time::PrimitiveDateTime::try_from(dt) else {
        return 0;
    };
    pdt.assume_utc().unix_timestamp()
}

fn map_zip_error(err: ZipError) -> SnapError {
    match err {
        ZipError::Io(e) => SnapError::Io(e),
        ZipError::InvalidPassword => SnapError::WrongPassword,
        ZipError::InvalidArchive(msg) => SnapError::InvalidArchive(msg.into_owned()),
        ZipError::UnsupportedArchive(msg) => {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("password") || lower.contains("encrypted") {
                SnapError::PasswordRequired
            } else {
                SnapError::UnsupportedFormat(msg.to_string())
            }
        }
        other => SnapError::Backend(other.to_string()),
    }
}

/// Inspect all Central Directory entries without reading local file headers, and detect
/// legacy non-UTF-8 filename encoding across the whole archive.
fn build_decoder_for_archive(
    archive: &ZipArchive<PositionedFile>,
    override_mode: EncodingOverride,
) -> SnapResult<BatchNameDecoder> {
    let count = archive.len();
    let mut raw_samples: Vec<(Vec<u8>, bool)> = Vec::new();
    for i in 0..count {
        let entry = archive.by_index_data(i).map_err(map_zip_error)?;
        let is_utf8 = (entry.flags().as_u16() & ZIP_FLAG_UTF8) != 0;
        let raw = entry.name_raw();
        if !is_utf8 && !raw.is_ascii() {
            raw_samples.push((raw.to_vec(), is_utf8));
            if raw_samples.len() >= 1024 {
                break;
            }
        }
    }
    Ok(BatchNameDecoder::detect(
        raw_samples.iter().map(|(b, f)| (b.as_slice(), *f)),
        override_mode,
    ))
}

struct PlannedZipEntry {
    index: usize,
    dest_path: PathBuf,
    display_name: String,
    unpacked_size: u64,
    modified_unix: Option<i64>,
    encrypted: bool,
    parent_key: PathBuf,
}

impl ArchiveBackend for ZipBackend {
    fn format(&self) -> ArchiveFormat {
        ArchiveFormat::Zip
    }

    fn inspect(&self, path: &Path, options: &OpenOptions) -> SnapResult<OpenedArchive> {
        let long = to_long_path(path);
        let file = File::open(&long)?;
        let file_size = file.metadata()?.len();
        let positioned = PositionedFile::open(file)?;
        let archive = ZipArchive::new(positioned).map_err(map_zip_error)?;

        let decoder = build_decoder_for_archive(&archive, options.encoding)?;
        let detected_encoding = decoder.detected_encoding().name().to_string();

        let count = archive.len();
        let mut builder = VirtualTreeBuilder::with_capacity(count);

        for i in 0..count {
            let entry = archive.by_index_data(i).map_err(map_zip_error)?;
            let is_utf8 = (entry.flags().as_u16() & ZIP_FLAG_UTF8) != 0;
            let decoded = decoder.decode(entry.name_raw(), is_utf8);
            let segments = sanitize_archive_path(&decoded)?;
            if segments.is_empty() {
                continue;
            }

            let is_dir = entry.is_dir() || decoded.ends_with('/') || decoded.ends_with('\\');
            builder.insert_entry(
                &segments,
                is_dir,
                entry.encrypted(),
                entry.is_symlink(),
                i as u32,
                entry.size(),
                entry.compressed_size(),
                zip_datetime_to_unix(entry.last_modified()),
            );
        }

        Ok(OpenedArchive {
            path: path.to_path_buf(),
            format: ArchiveFormat::Zip,
            file_size,
            detected_encoding,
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
        let file = File::open(&long)?;
        let positioned = PositionedFile::open(file)?;
        let archive = ZipArchive::new(positioned).map_err(map_zip_error)?;
        let decoder = build_decoder_for_archive(&archive, request.encoding)?;

        let selected_set: Option<HashSet<usize>> = request
            .selected_indices
            .as_ref()
            .map(|ids| ids.iter().map(|&id| id as usize).collect());

        let mut dirs_to_create: Vec<PathBuf> = vec![output_dir.to_path_buf()];
        let mut dir_mtimes: Vec<(PathBuf, i64)> = Vec::new();
        let mut file_jobs: Vec<PlannedZipEntry> = Vec::with_capacity(archive.len());
        let mut total_bytes = 0u64;
        let mut first_encrypted_idx: Option<usize> = None;

        for i in 0..archive.len() {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            if let Some(ref set) = selected_set
                && !set.contains(&i)
            {
                continue;
            }

            let entry = archive.by_index_data(i).map_err(map_zip_error)?;
            let is_utf8 = (entry.flags().as_u16() & ZIP_FLAG_UTF8) != 0;
            let decoded = decoder.decode(entry.name_raw(), is_utf8);
            let raw_segments = sanitize_archive_path(&decoded)?;
            let segments = transform_segments(
                &raw_segments,
                remap_top_dir,
                request.strip_prefix.as_deref(),
            );
            if segments.is_empty() {
                continue;
            }

            let dest = safe_join(output_dir, &segments)?;
            let is_dir = entry.is_dir() || decoded.ends_with('/') || decoded.ends_with('\\');
            let mtime = zip_datetime_to_unix(entry.last_modified());

            if is_dir {
                dirs_to_create.push(dest.clone());
                if mtime > 0 {
                    dir_mtimes.push((dest, mtime));
                }
            } else {
                if let Some(parent) = dest.parent() {
                    dirs_to_create.push(parent.to_path_buf());
                }
                if entry.encrypted() && first_encrypted_idx.is_none() {
                    first_encrypted_idx = Some(i);
                }
                let size = entry.size();
                total_bytes = total_bytes.saturating_add(size);
                file_jobs.push(PlannedZipEntry {
                    index: i,
                    parent_key: dest.parent().unwrap_or(output_dir).to_path_buf(),
                    dest_path: dest,
                    display_name: decoded,
                    unpacked_size: size,
                    modified_unix: if mtime > 0 { Some(mtime) } else { None },
                    encrypted: entry.encrypted(),
                });
            }
        }

        // Resolve password once upfront before fanning out across Rayon threads.
        let mut active_password = request.password.clone();
        if let Some(enc_idx) = first_encrypted_idx {
            let archive_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("archive.zip");
            let mut probe_archive = archive.clone();
            let mut retry = false;
            loop {
                if let Some(ref pw) = active_password {
                    match probe_archive.by_index_decrypt(enc_idx, pw.as_bytes()) {
                        Ok(mut zf) => {
                            // Read a small probe chunk to validate AES/ZipCrypto key
                            let mut probe_buf = [0u8; 64];
                            match zf.read(&mut probe_buf) {
                                Ok(_) => break,
                                Err(e)
                                    if e.kind() == io::ErrorKind::InvalidData
                                        || e.to_string()
                                            .to_ascii_lowercase()
                                            .contains("password") =>
                                {
                                    retry = true;
                                }
                                Err(e) => return Err(SnapError::Io(e)),
                            }
                        }
                        Err(ZipError::InvalidPassword) => {
                            retry = true;
                        }
                        Err(e) => return Err(map_zip_error(e)),
                    }
                }
                match callbacks.request_password(archive_name, retry) {
                    Some(pw) => active_password = Some(pw),
                    None => {
                        return Err(if retry {
                            SnapError::WrongPassword
                        } else {
                            SnapError::PasswordRequired
                        });
                    }
                }
            }
        }

        // Step 1: Pre-create all directories topologically (zero create_dir_all during parallel file writes)
        precreate_directories(&mut dirs_to_create)?;

        let total_files = file_jobs.len() as u64;
        callbacks.on_progress(ProgressEvent {
            phase: TaskPhase::Extracting,
            bytes_done: 0,
            bytes_total: total_bytes,
            files_done: 0,
            files_total: total_files,
            current_item: String::new(),
        });

        // Step 2: Hybrid LPT parallel scheduling:
        // - Large files (> 256 KB) become independent tasks so single-folder archives (e.g. app
        //   bundles with many large DLLs in one folder) saturate all CPU cores.
        // - Small files (<= 256 KB) stay clustered by parent directory in compact micro-batches
        //   (<= 64 files / <= 4 MB) to preserve Win10 NTFS directory-index locality while still
        //   parallelizing folders containing thousands of tiny files.
        const LARGE_FILE_SPLIT_THRESHOLD: u64 = 256 * 1024;
        const SMALL_BATCH_MAX_FILES: usize = 64;
        const SMALL_BATCH_MAX_BYTES: u64 = 4 * 1024 * 1024;

        let mut work_batches: Vec<Vec<PlannedZipEntry>> = Vec::new();
        let mut small_by_dir: HashMap<PathBuf, Vec<PlannedZipEntry>> = HashMap::new();
        for job in file_jobs {
            if job.unpacked_size > LARGE_FILE_SPLIT_THRESHOLD {
                work_batches.push(vec![job]);
            } else {
                small_by_dir
                    .entry(job.parent_key.clone())
                    .or_default()
                    .push(job);
            }
        }
        for mut dir_jobs in small_by_dir.into_values() {
            let mut batch: Vec<PlannedZipEntry> = Vec::new();
            let mut batch_bytes = 0u64;
            for job in dir_jobs.drain(..) {
                let overflow = !batch.is_empty()
                    && (batch.len() >= SMALL_BATCH_MAX_FILES
                        || batch_bytes.saturating_add(job.unpacked_size) > SMALL_BATCH_MAX_BYTES);
                if overflow {
                    work_batches.push(std::mem::take(&mut batch));
                    batch_bytes = 0;
                }
                batch_bytes = batch_bytes.saturating_add(job.unpacked_size);
                batch.push(job);
            }
            if !batch.is_empty() {
                work_batches.push(batch);
            }
        }
        // Longest Processing Time (LPT) order: schedule largest entries first for balanced tail.
        work_batches.sort_unstable_by_key(|b| {
            std::cmp::Reverse(b.iter().map(|j| j.unpacked_size).sum::<u64>())
        });

        let conflict_state = ConflictState::new();
        let bytes_done = AtomicU64::new(0);
        let files_done = AtomicU64::new(0);
        let started = Instant::now();
        let last_emit_ms = AtomicU64::new(0);

        let threads = if request.io_threads > 0 {
            request.io_threads
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(1, 8)
        };

        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .map_err(|e| SnapError::Backend(e.to_string()))?;

        let pw_bytes = active_password.map(|s| s.into_bytes());
        let policy = request.conflict_policy;

        pool.install(|| -> SnapResult<()> {
            work_batches.into_par_iter().try_for_each_init(
                || archive.clone(),
                |worker_archive, bucket| -> SnapResult<()> {
                    for job in bucket {
                        if cancel.is_cancelled() {
                            return Err(SnapError::Cancelled);
                        }

                        let Some((_final_path, mut out_file)) =
                            conflict_state.open_target_file(&job.dest_path, policy, callbacks)?
                        else {
                            files_done.fetch_add(1, Ordering::Relaxed);
                            continue;
                        };

                        let mut entry_reader = if job.encrypted {
                            let pw = pw_bytes.as_deref().ok_or(SnapError::PasswordRequired)?;
                            worker_archive
                                .by_index_decrypt(job.index, pw)
                                .map_err(map_zip_error)?
                        } else {
                            worker_archive.by_index(job.index).map_err(map_zip_error)?
                        };

                        write_stream_optimized(
                            &mut entry_reader,
                            &mut out_file,
                            Some(job.unpacked_size),
                            job.modified_unix,
                            cancel,
                            |chunk| {
                                let done_b = bytes_done.fetch_add(chunk, Ordering::Relaxed) + chunk;
                                let elapsed = started.elapsed().as_millis() as u64;
                                let prev = last_emit_ms.load(Ordering::Relaxed);
                                if elapsed.saturating_sub(prev) >= 33
                                    && last_emit_ms
                                        .compare_exchange(
                                            prev,
                                            elapsed,
                                            Ordering::Relaxed,
                                            Ordering::Relaxed,
                                        )
                                        .is_ok()
                                {
                                    callbacks.on_progress(ProgressEvent {
                                        phase: TaskPhase::Extracting,
                                        bytes_done: done_b,
                                        bytes_total: total_bytes,
                                        files_done: files_done.load(Ordering::Relaxed),
                                        files_total: total_files,
                                        current_item: job.display_name.clone(),
                                    });
                                }
                            },
                        )?;

                        let done_f = files_done.fetch_add(1, Ordering::Relaxed) + 1;
                        let elapsed = started.elapsed().as_millis() as u64;
                        let prev = last_emit_ms.load(Ordering::Relaxed);
                        if done_f == total_files
                            || (elapsed.saturating_sub(prev) >= 33
                                && last_emit_ms
                                    .compare_exchange(
                                        prev,
                                        elapsed,
                                        Ordering::Relaxed,
                                        Ordering::Relaxed,
                                    )
                                    .is_ok())
                        {
                            callbacks.on_progress(ProgressEvent {
                                phase: TaskPhase::Extracting,
                                bytes_done: bytes_done.load(Ordering::Relaxed),
                                bytes_total: total_bytes,
                                files_done: done_f,
                                files_total: total_files,
                                current_item: job.display_name,
                            });
                        }
                    }
                    Ok(())
                },
            )
        })?;

        // Restore directory mtimes bottom-up so child writes don't clobber parent mtimes
        dir_mtimes.sort_unstable_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
        for (dir, mtime) in dir_mtimes {
            let st = UNIX_EPOCH + std::time::Duration::from_secs(mtime as u64);
            let _ = fs::set_times(to_long_path(&dir), fs::FileTimes::new().set_modified(st));
        }

        Ok((
            files_done.load(Ordering::Relaxed),
            bytes_done.load(Ordering::Relaxed),
        ))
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
        let mut writer = ZipWriter::new(BufWriter::with_capacity(512 * 1024, out_file));

        let mut dirs: Vec<ArchiveInputItem> = Vec::new();
        let mut files: Vec<ArchiveInputItem> = Vec::new();
        for item in items {
            if item.is_dir {
                dirs.push(item);
            } else {
                files.push(item);
            }
        }

        // Write directory entries first.
        for dir in dirs {
            if cancel.is_cancelled() {
                return Err(SnapError::Cancelled);
            }
            let opts = build_entry_options(&dir, CompressionLevel::Store, None);
            writer
                .add_directory(&dir.archive_path, opts)
                .map_err(map_zip_error)?;
        }

        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);

        let started = Instant::now();
        let bytes_done = AtomicU64::new(0);
        let files_done = AtomicU64::new(0);
        let last_emit_ms = AtomicU64::new(0);
        let password = request.password.as_deref();

        // Store mode or single-file/single-core archives stream directly with minimal memory (~10 MB).
        if request.level == CompressionLevel::Store || threads <= 1 || files.len() <= 1 {
            let mut buf = vec![0u8; 256 * 1024];
            for item in files {
                stream_file_into_zip(
                    &mut writer,
                    &item,
                    request.level,
                    password,
                    &mut buf,
                    cancel,
                    &bytes_done,
                    &files_done,
                    total_bytes,
                    total_files,
                    started,
                    &last_emit_ms,
                    callbacks,
                )?;
            }
        } else {
            // Bounded-memory multi-threaded compression pipeline:
            // - Very large files (> 48 MB) stream directly on the writer thread concurrently while
            //   background workers compress the remaining files into bounded in-memory ZIP fragments.
            // - Medium files (2..=48 MB) become individual LPT-ordered worker tasks.
            // - Small files (<= 2 MB) pack into compact micro-batches (<= 32 files / <= 2 MB) to
            //   amortize `merge_archive` overhead.
            const STREAM_DIRECT_THRESHOLD: u64 = 48 * 1024 * 1024;
            const BATCH_MAX_FILES: usize = 32;
            const BATCH_MAX_BYTES: u64 = 2 * 1024 * 1024;
            const WORKER_BUF_SIZE: usize = 128 * 1024;

            let mut huge_files: Vec<ArchiveInputItem> = Vec::new();
            let mut small_files: Vec<ArchiveInputItem> = Vec::new();
            let mut batches: Vec<Vec<ArchiveInputItem>> = Vec::new();

            for item in files {
                if item.size > STREAM_DIRECT_THRESHOLD {
                    huge_files.push(item);
                } else if item.size > BATCH_MAX_BYTES {
                    batches.push(vec![item]);
                } else {
                    small_files.push(item);
                }
            }

            let mut cur_batch: Vec<ArchiveInputItem> = Vec::new();
            let mut cur_bytes = 0u64;
            for item in small_files {
                let overflow = !cur_batch.is_empty()
                    && (cur_batch.len() >= BATCH_MAX_FILES
                        || cur_bytes.saturating_add(item.size) > BATCH_MAX_BYTES);
                if overflow {
                    batches.push(std::mem::take(&mut cur_batch));
                    cur_bytes = 0;
                }
                cur_bytes = cur_bytes.saturating_add(item.size);
                cur_batch.push(item);
            }
            if !cur_batch.is_empty() {
                batches.push(cur_batch);
            }

            // Schedule largest parallel batches first for balanced multi-core tail.
            batches
                .sort_unstable_by_key(|b| std::cmp::Reverse(b.iter().map(|i| i.size).sum::<u64>()));

            if batches.is_empty() {
                let mut buf = vec![0u8; 256 * 1024];
                for item in huge_files {
                    stream_file_into_zip(
                        &mut writer,
                        &item,
                        request.level,
                        password,
                        &mut buf,
                        cancel,
                        &bytes_done,
                        &files_done,
                        total_bytes,
                        total_files,
                        started,
                        &last_emit_ms,
                        callbacks,
                    )?;
                }
            } else {
                // Leave 1 core for the writer thread if it is concurrently deflating huge files.
                let worker_threads = if huge_files.is_empty() {
                    threads
                } else {
                    (threads - 1).max(1)
                };
                // Tight bounded(1) queue caps in-flight compressed buffers so peak RAM stays low
                // even while the main thread is streaming a huge >48 MB entry directly to disk.
                let (tx, rx) = bounded::<SnapResult<Vec<u8>>>(1);
                let abort = AtomicBool::new(false);

                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(worker_threads)
                    .build()
                    .map_err(|e| SnapError::Backend(e.to_string()))?;

                let writer_res: SnapResult<()> = std::thread::scope(|scope| {
                    let level = request.level;
                    let bytes_ref = &bytes_done;
                    let files_ref = &files_done;
                    let emit_ref = &last_emit_ms;
                    let abort_ref = &abort;

                    let producer = scope.spawn(move || {
                        pool.install(|| {
                            batches.into_par_iter().for_each_init(
                                || vec![0u8; WORKER_BUF_SIZE],
                                |buf, batch| {
                                    if abort_ref.load(Ordering::Relaxed) || cancel.is_cancelled() {
                                        return;
                                    }
                                    let res = compress_batch_to_memory(
                                        &batch,
                                        level,
                                        password,
                                        buf,
                                        cancel,
                                        bytes_ref,
                                        files_ref,
                                        total_bytes,
                                        total_files,
                                        started,
                                        emit_ref,
                                        callbacks,
                                    );
                                    match res {
                                        Ok(zip_bytes) => {
                                            if tx.send(Ok(zip_bytes)).is_err() {
                                                abort_ref.store(true, Ordering::Relaxed);
                                            }
                                        }
                                        Err(e) => {
                                            abort_ref.store(true, Ordering::Relaxed);
                                            let _ = tx.send(Err(e));
                                        }
                                    }
                                },
                            );
                        });
                        drop(tx);
                    });

                    // Concurrently stream huge files (> 48 MB) directly to disk while workers run.
                    let mut stream_res: SnapResult<()> = Ok(());
                    if !huge_files.is_empty() {
                        let mut buf = vec![0u8; 256 * 1024];
                        for item in huge_files {
                            if let Err(e) = stream_file_into_zip(
                                &mut writer,
                                &item,
                                request.level,
                                password,
                                &mut buf,
                                cancel,
                                &bytes_done,
                                &files_done,
                                total_bytes,
                                total_files,
                                started,
                                &last_emit_ms,
                                callbacks,
                            ) {
                                abort.store(true, Ordering::Relaxed);
                                stream_res = Err(e);
                                break;
                            }
                        }
                    }

                    if stream_res.is_ok() {
                        for msg in rx {
                            if cancel.is_cancelled() {
                                abort.store(true, Ordering::Relaxed);
                                stream_res = Err(SnapError::Cancelled);
                                break;
                            }
                            match msg {
                                Ok(segment_bytes) => {
                                    let seg = ZipArchive::new(Cursor::new(segment_bytes))
                                        .map_err(map_zip_error)?;
                                    if let Err(e) = writer.merge_archive(seg).map_err(map_zip_error)
                                    {
                                        abort.store(true, Ordering::Relaxed);
                                        stream_res = Err(e);
                                        break;
                                    }
                                }
                                Err(e) => {
                                    abort.store(true, Ordering::Relaxed);
                                    stream_res = Err(e);
                                    break;
                                }
                            }
                        }
                    } else {
                        drop(rx);
                    }

                    let _ = producer.join();
                    stream_res
                });

                writer_res?;
            }
        }

        let inner = writer.finish().map_err(map_zip_error)?;
        inner
            .into_inner()
            .map_err(|e| SnapError::Io(e.into_error()))?
            .flush()?;

        let final_files = files_done.load(Ordering::Relaxed);
        let final_bytes = bytes_done.load(Ordering::Relaxed);
        callbacks.on_progress(ProgressEvent {
            phase: TaskPhase::Compressing,
            bytes_done: final_bytes,
            bytes_total: total_bytes,
            files_done: final_files,
            files_total: total_files,
            current_item: String::new(),
        });
        Ok((final_files, final_bytes))
    }
}

fn should_auto_store(archive_path: &str, level: CompressionLevel) -> bool {
    match level {
        CompressionLevel::Store => true,
        CompressionLevel::Maximum => false,
        CompressionLevel::Fast | CompressionLevel::Normal => {
            let fname = archive_path.rsplit('/').next().unwrap_or(archive_path);
            let Some((_, ext)) = fname.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) else {
                return false;
            };
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "zip"
                    | "7z"
                    | "rar"
                    | "gz"
                    | "tgz"
                    | "zst"
                    | "zstd"
                    | "xz"
                    | "bz2"
                    | "lz4"
                    | "br"
                    | "jpg"
                    | "jpeg"
                    | "png"
                    | "webp"
                    | "gif"
                    | "avif"
                    | "heic"
                    | "mp4"
                    | "mkv"
                    | "mov"
                    | "webm"
                    | "mp3"
                    | "aac"
                    | "flac"
                    | "ogg"
                    | "opus"
                    | "m4a"
                    | "woff2"
            )
        }
    }
}

fn build_entry_options<'a>(
    item: &ArchiveInputItem,
    level: CompressionLevel,
    password: Option<&'a str>,
) -> FileOptions<'a, 'a, ()> {
    let (method, lvl) =
        if item.is_dir || item.size == 0 || should_auto_store(&item.archive_path, level) {
            (CompressionMethod::Stored, None)
        } else {
            match level {
                CompressionLevel::Store => (CompressionMethod::Stored, None),
                CompressionLevel::Fast => (CompressionMethod::Deflated, Some(1)),
                CompressionLevel::Normal => (CompressionMethod::Deflated, Some(6)),
                CompressionLevel::Maximum => (CompressionMethod::Deflated, Some(9)),
            }
        };

    let mut opts = SimpleFileOptions::default().compression_method(method);
    if let Some(l) = lvl {
        opts = opts.compression_level(Some(l));
    }
    if let Some(mtime) = item.modified
        && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
        && let Ok(odt) = time::OffsetDateTime::from_unix_timestamp(dur.as_secs() as i64)
        && let Ok(zdt) = DateTime::try_from(time::PrimitiveDateTime::new(odt.date(), odt.time()))
    {
        opts = opts.last_modified_time(zdt);
    }
    if !item.is_dir
        && let Some(pw) = password
        && !pw.is_empty()
    {
        opts = opts.with_aes_encryption(AesMode::Aes256, pw);
    }
    opts
}

#[allow(clippy::too_many_arguments)]
fn maybe_emit_compress_progress(
    started: Instant,
    last_emit_ms: &AtomicU64,
    bytes_done: u64,
    total_bytes: u64,
    files_done: u64,
    total_files: u64,
    item_name: &str,
    force: bool,
    callbacks: &dyn TaskCallbacks,
) {
    let elapsed = started.elapsed().as_millis() as u64;
    let prev = last_emit_ms.load(Ordering::Relaxed);
    if force
        || (elapsed.saturating_sub(prev) >= 33
            && last_emit_ms
                .compare_exchange(prev, elapsed, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok())
    {
        callbacks.on_progress(ProgressEvent {
            phase: TaskPhase::Compressing,
            bytes_done,
            bytes_total: total_bytes,
            files_done,
            files_total: total_files,
            current_item: item_name.to_string(),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn stream_file_into_zip<W: Write + io::Seek>(
    writer: &mut ZipWriter<W>,
    item: &ArchiveInputItem,
    level: CompressionLevel,
    password: Option<&str>,
    buf: &mut [u8],
    cancel: &CancelToken,
    bytes_done: &AtomicU64,
    files_done: &AtomicU64,
    total_bytes: u64,
    total_files: u64,
    started: Instant,
    last_emit_ms: &AtomicU64,
    callbacks: &dyn TaskCallbacks,
) -> SnapResult<()> {
    if cancel.is_cancelled() {
        return Err(SnapError::Cancelled);
    }
    let opts = build_entry_options(item, level, password);
    writer
        .start_file(&item.archive_path, opts)
        .map_err(map_zip_error)?;

    let mut src = File::open(to_long_path(&item.disk_path))?;
    loop {
        if cancel.is_cancelled() {
            return Err(SnapError::Cancelled);
        }
        let n = src.read(buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        let done_b = bytes_done.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
        maybe_emit_compress_progress(
            started,
            last_emit_ms,
            done_b,
            total_bytes,
            files_done.load(Ordering::Relaxed),
            total_files,
            &item.archive_path,
            false,
            callbacks,
        );
    }

    let done_f = files_done.fetch_add(1, Ordering::Relaxed) + 1;
    maybe_emit_compress_progress(
        started,
        last_emit_ms,
        bytes_done.load(Ordering::Relaxed),
        total_bytes,
        done_f,
        total_files,
        &item.archive_path,
        done_f == total_files,
        callbacks,
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn compress_batch_to_memory(
    batch: &[ArchiveInputItem],
    level: CompressionLevel,
    password: Option<&str>,
    buf: &mut [u8],
    cancel: &CancelToken,
    bytes_done: &AtomicU64,
    files_done: &AtomicU64,
    total_bytes: u64,
    total_files: u64,
    started: Instant,
    last_emit_ms: &AtomicU64,
    callbacks: &dyn TaskCallbacks,
) -> SnapResult<Vec<u8>> {
    let est_in: u64 = batch.iter().map(|i| i.size).sum();
    let init_cap = (est_in / 2).clamp(16 * 1024, 8 * 1024 * 1024) as usize;
    let cursor = Cursor::new(Vec::with_capacity(init_cap));
    let mut mem_writer = ZipWriter::new(cursor);

    for item in batch {
        stream_file_into_zip(
            &mut mem_writer,
            item,
            level,
            password,
            buf,
            cancel,
            bytes_done,
            files_done,
            total_bytes,
            total_files,
            started,
            last_emit_ms,
            callbacks,
        )?;
    }

    let finished = mem_writer.finish().map_err(map_zip_error)?;
    Ok(finished.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::GB18030;
    use snaparc_core::{ConflictPolicy, NoopCallbacks, SmartExtractMode};
    use tempfile::tempdir;

    #[test]
    fn roundtrip_multithreaded_zip_and_encryption() {
        let tmp = tempdir().unwrap();
        let src_dir = tmp.path().join("src_bundle");
        fs::create_dir_all(src_dir.join("sub_a")).unwrap();
        fs::create_dir_all(src_dir.join("sub_b")).unwrap();

        for i in 0..120 {
            let sub = if i % 2 == 0 { "sub_a" } else { "sub_b" };
            let payload = format!("SnapArc high-speed test payload #{i} — 中文内容\n").repeat(30);
            fs::write(src_dir.join(sub).join(format!("file_{i:03}.txt")), payload).unwrap();
        }

        let zip_path = tmp.path().join("bundle.zip");
        let backend = ZipBackend::new();
        let cancel = CancelToken::new();

        // Compress with AES-256 encryption
        let compress_req = CompressRequest {
            inputs: vec![src_dir.clone()],
            output_path: zip_path.clone(),
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Fast,
            password: Some("secret123".to_string()),
        };
        let (files_c, _) = backend
            .compress(&compress_req, &cancel, &NoopCallbacks)
            .unwrap();
        assert_eq!(files_c, 120);

        // Inspect
        let opened = backend.inspect(&zip_path, &OpenOptions::default()).unwrap();
        assert_eq!(opened.tree.total_files(), 120);
        assert!(opened.tree.has_encrypted());
        assert_eq!(
            opened.tree.top_level_summary().single_top_dir.as_deref(),
            Some("src_bundle")
        );

        // Extract in parallel
        let out_dir = tmp.path().join("out");
        let mut req = ExtractRequest::quick(out_dir.clone());
        req.password = Some("secret123".to_string());
        req.smart_mode = SmartExtractMode::Direct;
        req.conflict_policy = ConflictPolicy::AutoRename;
        let (files_e, _) = backend
            .extract(&zip_path, &out_dir, None, &req, &cancel, &NoopCallbacks)
            .unwrap();
        assert_eq!(files_e, 120);

        let check = fs::read_to_string(out_dir.join("src_bundle/sub_a/file_000.txt")).unwrap();
        assert!(check.contains("中文内容"));
    }

    #[test]
    fn repairs_gbk_legacy_zip_and_blocks_zip_slip() {
        let tmp = tempdir().unwrap();

        // Build a raw minimal ZIP containing a GBK-encoded filename with bit-11 (UTF-8) = 0
        let gbk_name = GB18030.encode("中文目录/测试报告.txt").0.into_owned();
        let gbk_zip = tmp.path().join("legacy_gbk.zip");
        write_raw_single_stored_zip(&gbk_zip, &gbk_name, b"hello gbk");

        let backend = ZipBackend::new();
        let opened = backend.inspect(&gbk_zip, &OpenOptions::default()).unwrap();
        assert_eq!(opened.detected_encoding, "gb18030");
        assert_eq!(opened.tree.total_files(), 1);

        let out = tmp.path().join("gbk_out");
        let req = ExtractRequest::quick(out.clone());
        backend
            .extract(
                &gbk_zip,
                &out,
                None,
                &req,
                &CancelToken::new(),
                &NoopCallbacks,
            )
            .unwrap();
        assert_eq!(
            fs::read_to_string(out.join("中文目录/测试报告.txt")).unwrap(),
            "hello gbk"
        );

        // Zip Slip malicious archive must be blocked
        let evil_zip = tmp.path().join("evil.zip");
        write_raw_single_stored_zip(&evil_zip, b"../../pwned.txt", b"boom");
        assert!(matches!(
            backend.inspect(&evil_zip, &OpenOptions::default()),
            Err(SnapError::PathTraversal(_))
        ));
    }

    /// Minimal raw ZIP builder so tests can craft exact legacy GBK (bit 11 = 0) and Zip Slip bytes.
    fn write_raw_single_stored_zip(path: &Path, raw_name: &[u8], data: &[u8]) {
        let crc = crc32_simple(data);
        let mut out = Vec::new();
        let local_off = 0u32;

        // Local file header
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags: bit 11 = 0 (legacy codepage)
        out.extend_from_slice(&0u16.to_le_bytes()); // method: store
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw_name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(raw_name);
        out.extend_from_slice(data);

        let cd_off = out.len() as u32;
        // Central directory header
        out.extend_from_slice(&0x02014b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // flags = 0
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw_name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&local_off.to_le_bytes());
        out.extend_from_slice(raw_name);

        let cd_size = out.len() as u32 - cd_off;
        // End of central directory
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());

        fs::write(path, out).unwrap();
    }

    fn crc32_simple(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }
}

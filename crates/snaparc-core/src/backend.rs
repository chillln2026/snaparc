use crate::encoding::EncodingOverride;
use crate::error::SnapResult;
use crate::format::ArchiveFormat;
use crate::planner::{ConflictPolicy, SmartExtractMode};
use crate::progress::{CancelToken, TaskCallbacks};
use crate::tree::VirtualTree;
use std::path::{Path, PathBuf};

/// Compression level preset shared by all writable formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompressionLevel {
    Store,
    Fast,
    #[default]
    Normal,
    Maximum,
}

#[derive(Debug, Clone)]
pub struct OpenOptions {
    pub password: Option<String>,
    pub encoding: EncodingOverride,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            password: None,
            encoding: EncodingOverride::Auto,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExtractRequest {
    pub destination: PathBuf,
    pub smart_mode: SmartExtractMode,
    pub conflict_policy: ConflictPolicy,
    pub password: Option<String>,
    pub encoding: EncodingOverride,
    /// Optional subset of archive indices to extract (`None` = extract all).
    pub selected_indices: Option<Vec<u32>>,
    /// Strip this leading path prefix when extracting a subdirectory or single selection.
    pub strip_prefix: Option<String>,
    /// Max NTFS write workers (`0` = auto).
    pub io_threads: usize,
}

impl ExtractRequest {
    pub fn quick(destination: PathBuf) -> Self {
        Self {
            destination,
            smart_mode: SmartExtractMode::Smart,
            conflict_policy: ConflictPolicy::AutoRename,
            password: None,
            encoding: EncodingOverride::Auto,
            selected_indices: None,
            strip_prefix: None,
            io_threads: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExtractSummary {
    pub format: ArchiveFormat,
    pub output_dir: PathBuf,
    pub highlight_path: PathBuf,
    pub files_extracted: u64,
    pub bytes_extracted: u64,
    pub elapsed_ms: u64,
    /// All source volume paths (length > 1 for multi-volume RAR / split archives),
    /// so "move to recycle bin" cleanly disposes of every volume.
    pub source_volumes: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct CompressRequest {
    pub inputs: Vec<PathBuf>,
    pub output_path: PathBuf,
    pub format: ArchiveFormat,
    pub level: CompressionLevel,
    pub password: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CompressSummary {
    pub format: ArchiveFormat,
    pub output_path: PathBuf,
    pub files_archived: u64,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub elapsed_ms: u64,
}

/// Metadata returned when opening an archive for browsing.
#[derive(Debug, Clone)]
pub struct OpenedArchive {
    pub path: PathBuf,
    pub format: ArchiveFormat,
    pub file_size: u64,
    pub detected_encoding: String,
    pub source_volumes: Vec<PathBuf>,
    pub tree: VirtualTree,
}

/// Format-specific backend trait implemented by each codec crate.
pub trait ArchiveBackend: Send + Sync {
    fn format(&self) -> ArchiveFormat;

    /// Inspect archive metadata and construct a low-memory `VirtualTree`.
    fn inspect(&self, path: &Path, options: &OpenOptions) -> SnapResult<OpenedArchive>;

    /// Extract entries (all or selected) into `output_dir`, applying optional top-level
    /// folder remapping and reporting streaming progress.
    #[allow(clippy::too_many_arguments)]
    fn extract(
        &self,
        path: &Path,
        output_dir: &Path,
        remap_top_dir: Option<&(String, String)>,
        request: &ExtractRequest,
        cancel: &CancelToken,
        callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64)>;

    /// Create an archive from input files/folders (unsupported formats return error).
    fn compress(
        &self,
        _request: &CompressRequest,
        _cancel: &CancelToken,
        _callbacks: &dyn TaskCallbacks,
    ) -> SnapResult<(u64, u64)> {
        Err(crate::SnapError::UnsupportedFormat(format!(
            "{} writing is not supported",
            self.format().display_name()
        )))
    }
}

/// Format byte sizes cleanly for UI/CLI display.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if val >= 100.0 {
        format!("{val:.0} {}", UNITS[idx])
    } else if val >= 10.0 {
        format!("{val:.1} {}", UNITS[idx])
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

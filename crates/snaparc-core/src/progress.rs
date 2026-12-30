use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Lightweight lock-free cancellation token shared between UI and engine threads.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskPhase {
    Scanning,
    Extracting,
    Compressing,
    Finalizing,
}

#[derive(Debug, Clone)]
pub struct ProgressEvent {
    pub phase: TaskPhase,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
    pub current_item: String,
}

impl ProgressEvent {
    pub fn fraction(&self) -> f32 {
        if self.bytes_total > 0 {
            (self.bytes_done as f64 / self.bytes_total as f64).clamp(0.0, 1.0) as f32
        } else if self.files_total > 0 {
            (self.files_done as f64 / self.files_total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictAction {
    Overwrite,
    OverwriteAll,
    AutoRename,
    AutoRenameAll,
    Skip,
    SkipAll,
    Cancel,
}

/// Callback interface for progress reporting, password prompting, and interactive conflicts.
pub trait TaskCallbacks: Send + Sync {
    fn on_progress(&self, _event: ProgressEvent) {}

    /// Request a password for an encrypted archive. `retry` is `true` if a previous attempt failed.
    fn request_password(&self, _archive_name: &str, _retry: bool) -> Option<String> {
        None
    }

    /// Ask the user how to handle an existing file when `ConflictPolicy::Ask` is configured.
    fn resolve_conflict(&self, _existing_path: &Path) -> ConflictAction {
        ConflictAction::AutoRename
    }
}

/// Silent no-op callbacks for headless CLI / tests.
#[derive(Debug, Default)]
pub struct NoopCallbacks;

impl TaskCallbacks for NoopCallbacks {}

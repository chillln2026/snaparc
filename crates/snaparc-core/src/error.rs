use std::path::PathBuf;
use thiserror::Error;

pub type SnapResult<T> = Result<T, SnapError>;

#[derive(Debug, Error)]
pub enum SnapError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid or corrupted archive: {0}")]
    InvalidArchive(String),

    #[error("Unsupported archive format: {0}")]
    UnsupportedFormat(String),

    #[error("Archive requires a password")]
    PasswordRequired,

    #[error("Incorrect archive password")]
    WrongPassword,

    #[error("Blocked unsafe archive entry path (Zip Slip protection): {0}")]
    PathTraversal(String),

    #[error("Operation cancelled by user")]
    Cancelled,

    #[error("Destination path already exists: {0}")]
    Conflict(PathBuf),

    #[error("RAR support is disabled in this build (compile with `--features rar`)")]
    RarDisabled,

    #[error("RAR format is read-only; creating RAR archives is not permitted")]
    RarReadOnly,

    #[error("Archive engine error: {0}")]
    Backend(String),
}

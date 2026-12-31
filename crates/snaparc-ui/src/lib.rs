#[cfg(windows)]
pub mod paint;
pub mod state;
pub mod theme;
#[cfg(windows)]
pub mod window;

use snaparc_core::AppConfig;
use std::path::PathBuf;

/// Launch SnapArc's native Win32 + Direct2D/DirectWrite main window.
pub fn run_main_window(initial_archive: Option<PathBuf>, config: AppConfig) {
    #[cfg(windows)]
    window::run_main_window(initial_archive, config);

    #[cfg(not(windows))]
    {
        let _ = (initial_archive, config);
    }
}

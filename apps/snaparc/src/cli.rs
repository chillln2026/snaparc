//! Zero-overhead `std::env::args_os()` CLI router.
//!
//! Deliberately avoids heavy argument parser crates to minimize binary size and keep
//! One-Click Extraction cold start in the single-digit millisecond range.

use snaparc_core::{AppConfig, ArchiveFormat, DoubleClickAction};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Launch main native Win32 + Direct2D browser window (optionally opening an archive).
    OpenGui(Option<PathBuf>),
    /// Millisecond fast-path: Smart Extract to parent folder with 120ms silent HUD threshold.
    QuickExtract(Vec<PathBuf>),
    /// Fast-path: Direct extract into parent folder (no smart wrapping).
    ExtractDirect(Vec<PathBuf>),
    /// Fast-path: Prompt target folder via native Win10 picker, then extract.
    ExtractTo(Vec<PathBuf>),
    /// Fast-path: Right-click quick compress into ZIP / 7z / TAR.ZST.
    QuickCompress {
        format: ArchiveFormat,
        inputs: Vec<PathBuf>,
    },
    /// Headless CLI extraction (zero GUI/HUD) for scripting and automated tests.
    HeadlessExtract {
        archive: PathBuf,
        destination: PathBuf,
        password: Option<String>,
    },
    /// Windows 10 HKCU registry integration commands (used by Settings UI & Installer).
    RegisterShell,
    UnregisterShell,
    RegisterContextMenu,
    UnregisterContextMenu,
    RegisterAssociations,
    UnregisterAssociations,
    PrintVersion,
}

pub fn parse_args(args: impl IntoIterator<Item = OsString>, config: &AppConfig) -> Command {
    let mut iter = args.into_iter();
    let _exe = iter.next();

    let Some(first) = iter.next() else {
        return Command::OpenGui(None);
    };

    let first_str = first.to_string_lossy();
    let rest_paths: Vec<PathBuf> = iter.map(PathBuf::from).collect();

    match first_str.as_ref() {
        "--open" | "-o" => Command::OpenGui(rest_paths.into_iter().next()),
        "--quick-extract" | "-q" => Command::QuickExtract(rest_paths),
        "--extract-direct" => Command::ExtractDirect(rest_paths),
        "--extract-to" => Command::ExtractTo(rest_paths),
        "--quick-compress-zip" => Command::QuickCompress {
            format: ArchiveFormat::Zip,
            inputs: rest_paths,
        },
        "--quick-compress-7z" => Command::QuickCompress {
            format: ArchiveFormat::SevenZ,
            inputs: rest_paths,
        },
        "--quick-compress-zst" => Command::QuickCompress {
            format: ArchiveFormat::TarZst,
            inputs: rest_paths,
        },
        "--headless-extract" => {
            let archive = rest_paths.first().cloned().unwrap_or_default();
            let destination = rest_paths
                .get(1)
                .cloned()
                .unwrap_or_else(|| PathBuf::from("."));
            let password = rest_paths.get(2).map(|p| p.to_string_lossy().into_owned());
            Command::HeadlessExtract {
                archive,
                destination,
                password,
            }
        }
        "--register-shell" => Command::RegisterShell,
        "--unregister-shell" => Command::UnregisterShell,
        "--register-context-menu" => Command::RegisterContextMenu,
        "--unregister-context-menu" => Command::UnregisterContextMenu,
        "--register-assoc" => Command::RegisterAssociations,
        "--unregister-assoc" => Command::UnregisterAssociations,
        "--version" | "-V" => Command::PrintVersion,
        _ => {
            // Bare path passed by Windows Explorer double-click: respect user's double-click setting!
            let mut paths = vec![PathBuf::from(first)];
            paths.extend(rest_paths);
            match config.double_click_action {
                DoubleClickAction::OpenPreview => Command::OpenGui(paths.into_iter().next()),
                DoubleClickAction::QuickExtract => Command::QuickExtract(paths),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_quick_extract_and_double_click_modes() {
        let cfg_preview = AppConfig::default();
        assert_eq!(
            parse_args(
                os(&["snaparc.exe", "--quick-extract", "a.zip"]),
                &cfg_preview
            ),
            Command::QuickExtract(vec![PathBuf::from("a.zip")])
        );
        assert_eq!(
            parse_args(os(&["snaparc.exe", "demo.7z"]), &cfg_preview),
            Command::OpenGui(Some(PathBuf::from("demo.7z")))
        );

        let cfg_quick = AppConfig {
            double_click_action: DoubleClickAction::QuickExtract,
            ..Default::default()
        };
        assert_eq!(
            parse_args(os(&["snaparc.exe", "demo.7z"]), &cfg_quick),
            Command::QuickExtract(vec![PathBuf::from("demo.7z")])
        );
    }
}

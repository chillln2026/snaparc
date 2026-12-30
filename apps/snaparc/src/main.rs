#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod fast_path;

use crate::cli::{Command, parse_args};
use snaparc_core::{AppConfig, ArchiveFormat, SmartExtractMode};
use snaparc_engine::ArchiveEngine;
use snaparc_win::{fs_shell, shell_menu};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let config = AppConfig::load_default();
    let cmd = parse_args(std::env::args_os(), &config);

    let exit_code = match cmd {
        Command::OpenGui(initial_archive) => {
            snaparc_ui::run_main_window(initial_archive, config);
            0
        }
        Command::QuickExtract(paths) => fast_path::run_quick_extract(paths, None, None, &config),
        Command::ExtractDirect(paths) => {
            fast_path::run_quick_extract(paths, None, Some(SmartExtractMode::Direct), &config)
        }
        Command::ExtractTo(paths) => {
            if let Some(dest) = fs_shell::pick_folder_dialog("选择解压目标文件夹") {
                fast_path::run_quick_extract(paths, Some(dest), None, &config)
            } else {
                0
            }
        }
        Command::QuickCompress { format, inputs } => {
            fast_path::run_quick_compress(format, inputs, &config)
        }
        Command::HeadlessExtract {
            archive,
            destination,
            password,
        } => fast_path::run_headless_extract(archive, destination, password),
        Command::RegisterShell => match std::env::current_exe() {
            Ok(exe) => match shell_menu::install_all_shell_integrations(
                &exe,
                config.double_click_action,
            ) {
                Ok(()) => 0,
                Err(_) => 1,
            },
            Err(_) => 1,
        },
        Command::UnregisterShell => match shell_menu::uninstall_all_shell_integrations() {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Command::RegisterContextMenu => match std::env::current_exe() {
            Ok(exe) => match shell_menu::register_context_menu(&exe) {
                Ok(()) => 0,
                Err(_) => 1,
            },
            Err(_) => 1,
        },
        Command::UnregisterContextMenu => match shell_menu::unregister_context_menu() {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Command::RegisterAssociations => match std::env::current_exe() {
            Ok(exe) => match shell_menu::register_file_associations(
                &exe,
                config.double_click_action,
                ArchiveFormat::shell_extensions(),
            ) {
                Ok(()) => 0,
                Err(_) => 1,
            },
            Err(_) => 1,
        },
        Command::UnregisterAssociations => match shell_menu::unregister_file_associations() {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Command::PrintVersion => {
            println!(
                "SnapArc {} (rar={})",
                env!("CARGO_PKG_VERSION"),
                ArchiveEngine::rar_enabled()
            );
            0
        }
    };

    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}

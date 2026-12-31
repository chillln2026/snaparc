//! Millisecond fast-path execution for One-Click Extraction & Quick Compression.
//!
//! Runs directly without initializing the main browser window; shows the native Win32+Direct2D HUD
//! only if extraction exceeds `config.quick_extract.hud_delay_ms` (default 120ms).

use snaparc_core::{
    AppConfig, ArchiveFormat, CancelToken, CompressRequest, CompressionLevel, EncodingOverride,
    ExtractRequest, NoopCallbacks, SmartExtractMode, SnapError,
};
use snaparc_engine::{ArchiveEngine, quick_extract_default_dest};
use snaparc_win::fs_shell;
use snaparc_win::ipc::{BatchRole, coordinate_quick_batch};
use snaparc_win::quick_hud::{QuickExtractHud, QuickHudConfig, show_native_error};
use std::collections::VecDeque;
use std::path::PathBuf;

pub fn run_quick_extract(
    paths: Vec<PathBuf>,
    override_dest: Option<PathBuf>,
    override_mode: Option<SmartExtractMode>,
    config: &AppConfig,
) -> i32 {
    if paths.is_empty() {
        return 0;
    }

    // Coalesce multi-selection Explorer right-clicks into a single orderly HUD instance
    let (initial, extra_rx) = if override_dest.is_none() {
        match coordinate_quick_batch(paths) {
            BatchRole::Forwarded => return 0,
            BatchRole::Leader { initial, extra_rx } => (initial, Some(extra_rx)),
        }
    } else {
        (paths, None)
    };

    let mut queue: VecDeque<PathBuf> = initial.into();
    let cancel = CancelToken::new();

    let first_label = queue
        .front()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("正在解压");

    let hud = QuickExtractHud::start(
        QuickHudConfig {
            title: format!("一键解压 · {first_label}"),
            delay_ms: config.quick_extract.hud_delay_ms,
            theme: config.appearance.theme,
            material: config.appearance.material,
            topmost: true,
            start_minimized: false,
        },
        cancel.clone(),
    );

    let engine = ArchiveEngine::new();
    let encoding = EncodingOverride::from_config_str(&config.quick_extract.default_encoding);
    let mut last_highlight: Option<PathBuf> = None;
    let mut exit_code = 0;

    while let Some(archive_path) = queue.pop_front() {
        if cancel.is_cancelled() {
            break;
        }
        let name = archive_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("归档文件");
        hud.set_title(format!("一键解压 · {name}"));

        let dest = override_dest
            .clone()
            .unwrap_or_else(|| quick_extract_default_dest(&archive_path));

        let req = ExtractRequest {
            destination: dest,
            smart_mode: override_mode.unwrap_or(config.quick_extract.smart_mode),
            conflict_policy: config.quick_extract.conflict_policy,
            password: None,
            encoding,
            selected_indices: None,
            strip_prefix: None,
            io_threads: config.io_threads,
        };

        match engine.extract(&archive_path, &req, &cancel, &hud) {
            Ok(summary) => {
                last_highlight = Some(summary.highlight_path);
                if config.quick_extract.move_archive_to_trash {
                    let _ = fs_shell::move_to_recycle_bin(&summary.source_volumes);
                }
            }
            Err(SnapError::Cancelled) => {
                break;
            }
            Err(e) => {
                exit_code = 1;
                show_native_error(
                    "SnapArc 一键解压失败",
                    &format!("解压 \"{name}\" 时遇到错误：\n{e}"),
                );
            }
        }

        // Pull any additional archives forwarded by sibling Explorer processes while we worked
        if let Some(ref rx) = extra_rx {
            while let Ok(more) = rx.try_recv() {
                if !queue.contains(&more) {
                    queue.push_back(more);
                }
            }
        }
    }

    hud.close();

    if exit_code == 0
        && !cancel.is_cancelled()
        && config.quick_extract.open_folder_after
        && let Some(ref target) = last_highlight
    {
        let _ = fs_shell::open_and_highlight_in_explorer(target);
    }

    exit_code
}

pub fn run_quick_compress(format: ArchiveFormat, inputs: Vec<PathBuf>, config: &AppConfig) -> i32 {
    if inputs.is_empty() {
        return 0;
    }

    let first = &inputs[0];
    let parent = quick_extract_default_dest(first);
    let stem = first
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("archive");
    let raw_out = parent.join(format!("{stem}.{}", format.default_extension()));
    let output_path = snaparc_core::resolve_unique_file_path(&raw_out);

    let out_name = output_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("archive")
        .to_string();

    let cancel = CancelToken::new();
    let hud = QuickExtractHud::start(
        QuickHudConfig {
            title: format!("快速压缩 · {out_name}"),
            delay_ms: config.quick_extract.hud_delay_ms,
            theme: config.appearance.theme,
            material: config.appearance.material,
            topmost: true,
            start_minimized: false,
        },
        cancel.clone(),
    );

    let engine = ArchiveEngine::new();
    let req = CompressRequest {
        inputs,
        output_path: output_path.clone(),
        format,
        level: CompressionLevel::Normal,
        password: None,
    };

    let res = engine.compress(&req, &cancel, &hud);
    hud.close();

    match res {
        Ok(summary) => {
            if config.quick_extract.open_folder_after {
                let _ = fs_shell::open_and_highlight_in_explorer(&summary.output_path);
            }
            0
        }
        Err(SnapError::Cancelled) => {
            let _ = std::fs::remove_file(&output_path);
            0
        }
        Err(e) => {
            let _ = std::fs::remove_file(&output_path);
            show_native_error(
                "SnapArc 压缩失败",
                &format!("创建 \"{out_name}\" 失败：\n{e}"),
            );
            1
        }
    }
}

pub fn run_headless_extract(
    archive: PathBuf,
    destination: PathBuf,
    password: Option<String>,
) -> i32 {
    let engine = ArchiveEngine::new();
    let mut req = ExtractRequest::quick(destination);
    req.password = password;
    match engine.extract(&archive, &req, &CancelToken::new(), &NoopCallbacks) {
        Ok(summary) => {
            println!(
                "Extracted {} files ({} bytes) to {} in {} ms",
                summary.files_extracted,
                summary.bytes_extracted,
                summary.highlight_path.display(),
                summary.elapsed_ms
            );
            0
        }
        Err(e) => {
            eprintln!("SnapArc extraction error: {e}");
            1
        }
    }
}

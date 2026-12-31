use crate::state::{
    ActiveModal, ActiveTask, BgMessage, BgSender, CompressModalState, FileDialogResult,
    SidebarDirRow, UiProgressBridge, bg_channel, build_sidebar_rows, encoding_label,
    format_unix_timestamp, next_encoding_override, next_sort_field_state,
};
use crossbeam_channel::Receiver;
use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    theme::{Theme, ThemeMode as GpuiThemeMode},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use snaparc_core::{
    AppConfig, ArchiveFormat, CancelToken, CompressRequest, DoubleClickAction, EncodingOverride,
    ExtractRequest, OpenOptions, OpenedArchive, SmartExtractMode, SnapError, SortField,
    SurfaceMaterial, ThemeMode, format_bytes,
};
use snaparc_engine::{ArchiveEngine, quick_extract_default_dest};
use snaparc_win::{drag_out, fs_shell, shell_menu, theme_dwm};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

pub struct SnapArcView {
    pub(crate) config: AppConfig,
    pub(crate) archive: Option<OpenedArchive>,
    pub(crate) archive_password: Option<String>,
    pub(crate) encoding_override: EncodingOverride,
    pub(crate) current_dir: u32,
    pub(crate) visible_nodes: Vec<u32>,
    pub(crate) selected_nodes: HashSet<u32>,
    pub(crate) sidebar_rows: Vec<SidebarDirRow>,
    pub(crate) expanded_dirs: HashSet<u32>,
    pub(crate) sort_field: SortField,
    pub(crate) sort_asc: bool,
    pub(crate) search_input: Entity<InputState>,
    pub(crate) password_input: Entity<InputState>,
    pub(crate) compress_pw_input: Entity<InputState>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) search_query: String,
    pub(crate) list_scroll: UniformListScrollHandle,
    pub(crate) sidebar_scroll: UniformListScrollHandle,
    pub(crate) active_modal: ActiveModal,
    pub(crate) compress_state: CompressModalState,
    pub(crate) active_task: Option<ActiveTask>,
    pub(crate) toast: Option<(String, bool)>,
    pub(crate) file_dialog_open: bool,
    pub(crate) context_menu_registered: bool,
    pub(crate) file_assoc_registered: bool,
    pub(crate) bg_tx: BgSender,
    pub(crate) bg_rx: Receiver<BgMessage>,
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl SnapArcView {
    pub fn new(
        initial_archive: Option<PathBuf>,
        config: AppConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let encoding_override =
            EncodingOverride::from_config_str(&config.quick_extract.default_encoding);
        let (bg_tx, bg_rx, bg_signal) = bg_channel();

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索压缩包内文件..."));
        let password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("请输入解压密码")
                .masked(true)
        });
        let compress_pw_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("可选：设置加密密码 (ZIP/7z)")
                .masked(true)
        });

        let search_sub = cx.subscribe_in(
            &search_input,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.search_query = state.read(cx).value().to_string();
                    this.rebuild_visible_nodes();
                    cx.notify();
                }
            },
        );

        let pw_sub = cx.subscribe_in(
            &password_input,
            window,
            |this, _state, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_password_modal(window, cx);
                }
            },
        );

        let mut expanded_dirs = HashSet::new();
        expanded_dirs.insert(0);
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let mut view = Self {
            config,
            archive: None,
            archive_password: None,
            encoding_override,
            current_dir: 0,
            visible_nodes: Vec::new(),
            selected_nodes: HashSet::new(),
            sidebar_rows: Vec::new(),
            expanded_dirs,
            sort_field: SortField::Name,
            sort_asc: true,
            search_input,
            password_input,
            compress_pw_input,
            focus_handle,
            search_query: String::new(),
            list_scroll: UniformListScrollHandle::new(),
            sidebar_scroll: UniformListScrollHandle::new(),
            active_modal: ActiveModal::None,
            compress_state: CompressModalState::default(),
            active_task: None,
            toast: None,
            file_dialog_open: false,
            context_menu_registered: shell_menu::is_context_menu_registered(),
            file_assoc_registered: shell_menu::is_associated(),
            bg_tx,
            bg_rx,
            _subscriptions: vec![search_sub, pw_sub],
        };

        // Event-driven background message receiver (0% idle CPU, wakes immediately on message)
        cx.spawn(async move |weak, cx| {
            loop {
                bg_signal.wait().await;
                let keep_going = weak
                    .update(cx, |this, cx| {
                        this.drain_bg_messages(cx);
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        })
        .detach();

        if let Some(path) = initial_archive {
            view.open_archive_path(path, None, cx);
        }

        view
    }

    pub(crate) fn effective_dark_mode(&self, cx: &App) -> bool {
        match self.config.appearance.theme {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => cx.theme().is_dark(),
        }
    }

    pub(crate) fn apply_theme(&self, window: &mut Window, cx: &mut App) {
        match self.config.appearance.theme {
            ThemeMode::System => Theme::sync_system_appearance(Some(window), cx),
            ThemeMode::Light => Theme::change(GpuiThemeMode::Light, Some(window), cx),
            ThemeMode::Dark => Theme::change(GpuiThemeMode::Dark, Some(window), cx),
        }
    }

    pub(crate) fn apply_material(&self, window: &mut Window) {
        window.set_background_appearance(crate::effective_window_background(
            self.config.appearance.material,
        ));
    }

    pub(crate) fn persist_config(&self) {
        let _ = self.config.save_default();
    }

    fn drain_bg_messages(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        while let Ok(msg) = self.bg_rx.try_recv() {
            changed = true;
            match msg {
                BgMessage::Opened(opened) => {
                    self.active_task = None;
                    self.current_dir = 0;
                    self.selected_nodes.clear();
                    self.expanded_dirs.clear();
                    self.expanded_dirs.insert(0);
                    let count = opened.tree.total_files();
                    let mem = format_bytes(opened.tree.memory_bytes() as u64);
                    self.archive = Some(*opened);
                    self.rebuild_sidebar();
                    self.rebuild_visible_nodes();
                    self.toast =
                        Some((format!("已加载 {count} 个文件（虚拟树内存 {mem}）"), false));
                }
                BgMessage::NeedPassword {
                    archive_path,
                    retry,
                } => {
                    self.active_task = None;
                    self.active_modal = ActiveModal::Password {
                        archive_path,
                        retry,
                        for_extract: false,
                    };
                }
                BgMessage::Progress(ev) => {
                    if let Some(ref mut task) = self.active_task {
                        task.fraction = ev.fraction();
                        task.bytes_done = ev.bytes_done;
                        task.bytes_total = ev.bytes_total;
                        task.files_done = ev.files_done;
                        task.files_total = ev.files_total;
                        if !ev.current_item.is_empty() {
                            task.current_item = ev.current_item;
                        }
                    }
                }
                BgMessage::TaskSuccess {
                    toast,
                    highlight_path,
                    open_folder,
                    trash_volumes,
                } => {
                    self.active_task = None;
                    self.toast = Some((toast, false));
                    if open_folder && let Some(ref target) = highlight_path {
                        let _ = fs_shell::open_and_highlight_in_explorer(target);
                    }
                    if !trash_volumes.is_empty() {
                        let _ = fs_shell::move_to_recycle_bin(&trash_volumes);
                    }
                }
                BgMessage::DragPrepared { temp_root, paths } => {
                    self.active_task = None;
                    let tx = self.bg_tx.clone();
                    std::thread::spawn(move || {
                        match drag_out::start_ole_file_drag(paths) {
                            Ok(true) => {
                                tx.send(BgMessage::TaskSuccess {
                                    toast: "已成功拖出解压到目标位置".to_string(),
                                    highlight_path: None,
                                    open_folder: false,
                                    trash_volumes: Vec::new(),
                                });
                            }
                            Ok(false) => {}
                            Err(e) => {
                                tx.send(BgMessage::Error(format!("拖出解压失败：{e}")));
                            }
                        }
                        // Give Explorer a short window to finish reading staged files before cleanup
                        std::thread::sleep(Duration::from_secs(2));
                        let _ = std::fs::remove_dir_all(temp_root);
                    });
                }
                BgMessage::DialogClosed(res) => {
                    self.file_dialog_open = false;
                    match res {
                        FileDialogResult::OpenArchive(Some(path)) => {
                            self.open_archive_path(path, None, cx);
                        }
                        FileDialogResult::ExtractTo {
                            dest: Some(dest),
                            selected_only,
                        } => {
                            self.start_extract_to_dest(dest, selected_only, cx);
                        }
                        FileDialogResult::SaveCompress(Some(output_path)) => {
                            self.start_compress_to_path(output_path, cx);
                        }
                        FileDialogResult::AddCompressFiles(picked) => {
                            for p in picked {
                                if !self.compress_state.inputs.contains(&p) {
                                    self.compress_state.inputs.push(p);
                                }
                            }
                        }
                        FileDialogResult::AddCompressFolder(Some(dir))
                            if !self.compress_state.inputs.contains(&dir) =>
                        {
                            self.compress_state.inputs.push(dir);
                        }
                        _ => {}
                    }
                }
                BgMessage::Error(err) => {
                    self.active_task = None;
                    self.toast = Some((err, true));
                }
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn rebuild_sidebar(&mut self) {
        if let Some(ref arc) = self.archive {
            self.sidebar_rows = build_sidebar_rows(&arc.tree, &self.expanded_dirs);
        } else {
            self.sidebar_rows.clear();
        }
    }

    pub(crate) fn rebuild_visible_nodes(&mut self) {
        let Some(ref arc) = self.archive else {
            self.visible_nodes.clear();
            return;
        };
        let q = self.search_query.trim();
        if q.is_empty() {
            self.visible_nodes =
                arc.tree
                    .sorted_children(self.current_dir, self.sort_field, self.sort_asc);
        } else {
            self.visible_nodes = arc.tree.search(q, 50_000);
        }
    }

    pub(crate) fn open_archive_path(
        &mut self,
        path: PathBuf,
        password: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let tx = self.bg_tx.clone();
        let encoding = self.encoding_override;
        let cancel = CancelToken::new();
        self.archive_password = password.clone();
        self.active_task = Some(ActiveTask {
            title: format!(
                "正在索引 {}",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("压缩包")
            ),
            cancel,
            fraction: 0.0,
            current_item: "读取归档元数据...".to_string(),
            bytes_done: 0,
            bytes_total: 0,
            files_done: 0,
            files_total: 0,
        });
        cx.notify();

        std::thread::spawn(move || {
            let engine = ArchiveEngine::new();
            let opts = OpenOptions {
                password: password.clone(),
                encoding,
            };
            match engine.inspect(&path, &opts) {
                Ok(opened) => {
                    tx.send(BgMessage::Opened(Box::new(opened)));
                }
                Err(SnapError::PasswordRequired) => {
                    tx.send(BgMessage::NeedPassword {
                        archive_path: path,
                        retry: false,
                    });
                }
                Err(SnapError::WrongPassword) => {
                    tx.send(BgMessage::NeedPassword {
                        archive_path: path,
                        retry: true,
                    });
                }
                Err(e) => {
                    tx.send(BgMessage::Error(format!("打开失败：{e}")));
                }
            }
        });
    }

    pub(crate) fn start_quick_extract_current(&mut self, cx: &mut Context<Self>) {
        let Some(ref arc) = self.archive else {
            return;
        };
        let path = arc.path.clone();
        let dest = quick_extract_default_dest(&path);
        self.start_extract_job(
            path,
            dest,
            self.config.quick_extract.smart_mode,
            None,
            None,
            self.config.quick_extract.open_folder_after,
            self.config.quick_extract.move_archive_to_trash,
            cx,
        );
    }

    /// Open native Windows archive picker on a dedicated STA thread so its modal
    /// message loop never re-enters GPUI while `AppCell` is mutably borrowed.
    pub(crate) fn prompt_open_archive(&mut self) {
        if self.file_dialog_open {
            return;
        }
        self.file_dialog_open = true;
        let owner = fs_shell::current_active_hwnd();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let picked = fs_shell::pick_archive_file_dialog_with_owner("打开压缩包", owner);
            tx.send(BgMessage::DialogClosed(FileDialogResult::OpenArchive(
                picked,
            )));
        });
    }

    pub(crate) fn prompt_add_compress_files(&mut self) {
        if self.file_dialog_open {
            return;
        }
        self.file_dialog_open = true;
        let owner = fs_shell::current_active_hwnd();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let picked = fs_shell::pick_files_for_compress_with_owner("选择要压缩的文件", owner);
            tx.send(BgMessage::DialogClosed(FileDialogResult::AddCompressFiles(
                picked,
            )));
        });
    }

    pub(crate) fn prompt_add_compress_folder(&mut self) {
        if self.file_dialog_open {
            return;
        }
        self.file_dialog_open = true;
        let owner = fs_shell::current_active_hwnd();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let picked = fs_shell::pick_folder_dialog_with_owner("选择要压缩的文件夹", owner);
            tx.send(BgMessage::DialogClosed(
                FileDialogResult::AddCompressFolder(picked),
            ));
        });
    }

    pub(crate) fn start_extract_to_picker(&mut self, selected_only: bool) {
        if self.archive.is_none() || self.file_dialog_open {
            return;
        }
        self.file_dialog_open = true;
        let owner = fs_shell::current_active_hwnd();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let dest = fs_shell::pick_folder_dialog_with_owner("选择解压目标文件夹", owner);
            tx.send(BgMessage::DialogClosed(FileDialogResult::ExtractTo {
                dest,
                selected_only,
            }));
        });
    }

    fn start_extract_to_dest(
        &mut self,
        dest: PathBuf,
        selected_only: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ref arc) = self.archive else {
            return;
        };
        let path = arc.path.clone();
        let selected_indices = if selected_only && !self.selected_nodes.is_empty() {
            let ids: Vec<u32> = self.selected_nodes.iter().copied().collect();
            Some(arc.tree.collect_archive_indices(&ids))
        } else {
            None
        };
        let strip_prefix = if selected_indices.is_some() && self.current_dir != 0 {
            Some(arc.tree.full_path(self.current_dir))
        } else {
            None
        };
        let mode = if selected_indices.is_some() {
            SmartExtractMode::Direct
        } else {
            self.config.quick_extract.smart_mode
        };

        self.start_extract_job(
            path,
            dest,
            mode,
            selected_indices,
            strip_prefix,
            self.config.quick_extract.open_folder_after,
            false,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_extract_job(
        &mut self,
        path: PathBuf,
        dest: PathBuf,
        smart_mode: SmartExtractMode,
        selected_indices: Option<Vec<u32>>,
        strip_prefix: Option<String>,
        open_folder: bool,
        move_to_trash: bool,
        cx: &mut Context<Self>,
    ) {
        let cancel = CancelToken::new();
        let cancel_bg = cancel.clone();
        let tx = self.bg_tx.clone();
        let req = ExtractRequest {
            destination: dest,
            smart_mode,
            conflict_policy: self.config.quick_extract.conflict_policy,
            password: self.archive_password.clone(),
            encoding: self.encoding_override,
            selected_indices,
            strip_prefix,
            io_threads: self.config.io_threads,
        };

        self.active_task = Some(ActiveTask {
            title: format!(
                "正在解压 {}",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("压缩包")
            ),
            cancel,
            fraction: 0.0,
            current_item: "准备高速解压...".to_string(),
            bytes_done: 0,
            bytes_total: 0,
            files_done: 0,
            files_total: 0,
        });
        cx.notify();

        std::thread::spawn(move || {
            let engine = ArchiveEngine::new();
            let bridge = UiProgressBridge { tx: tx.clone() };
            match engine.extract(&path, &req, &cancel_bg, &bridge) {
                Ok(summary) => {
                    let trash = if move_to_trash {
                        summary.source_volumes.clone()
                    } else {
                        Vec::new()
                    };
                    tx.send(BgMessage::TaskSuccess {
                        toast: format!(
                            "解压完成：{} 个文件（{}），耗时 {} ms",
                            summary.files_extracted,
                            format_bytes(summary.bytes_extracted),
                            summary.elapsed_ms
                        ),
                        highlight_path: Some(summary.highlight_path),
                        open_folder,
                        trash_volumes: trash,
                    });
                }
                Err(SnapError::PasswordRequired) => {
                    tx.send(BgMessage::NeedPassword {
                        archive_path: path,
                        retry: false,
                    });
                }
                Err(SnapError::WrongPassword) => {
                    tx.send(BgMessage::NeedPassword {
                        archive_path: path,
                        retry: true,
                    });
                }
                Err(SnapError::Cancelled) => {
                    tx.send(BgMessage::Error("已取消解压".to_string()));
                }
                Err(e) => {
                    tx.send(BgMessage::Error(format!("解压失败：{e}")));
                }
            }
        });
    }

    /// Stage selected items to a temporary folder and invoke native Windows OLE `DoDragDrop`.
    pub(crate) fn start_drag_out_selected(&mut self, cx: &mut Context<Self>) {
        let Some(ref arc) = self.archive else {
            return;
        };
        if self.selected_nodes.is_empty() {
            self.toast = Some(("请先选中要拖出的文件或文件夹".to_string(), true));
            cx.notify();
            return;
        }
        let ids: Vec<u32> = self.selected_nodes.iter().copied().collect();
        let indices = arc.tree.collect_archive_indices(&ids);
        let strip_prefix = if self.current_dir != 0 {
            Some(arc.tree.full_path(self.current_dir))
        } else {
            None
        };
        let path = arc.path.clone();
        let tx = self.bg_tx.clone();
        let cancel = CancelToken::new();
        let cancel_bg = cancel.clone();
        let password = self.archive_password.clone();
        let encoding = self.encoding_override;

        self.active_task = Some(ActiveTask {
            title: "正在准备拖出文件...".to_string(),
            cancel,
            fraction: 0.0,
            current_item: "提取选中项至缓存".to_string(),
            bytes_done: 0,
            bytes_total: 0,
            files_done: 0,
            files_total: 0,
        });
        cx.notify();

        std::thread::spawn(move || {
            let temp_root = std::env::temp_dir().join(format!(
                "snaparc_drag_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ));
            let _ = std::fs::create_dir_all(&temp_root);

            let req = ExtractRequest {
                destination: temp_root.clone(),
                smart_mode: SmartExtractMode::Direct,
                conflict_policy: snaparc_core::ConflictPolicy::Overwrite,
                password,
                encoding,
                selected_indices: Some(indices),
                strip_prefix,
                io_threads: 0,
            };

            let engine = ArchiveEngine::new();
            let bridge = UiProgressBridge { tx: tx.clone() };
            match engine.extract(&path, &req, &cancel_bg, &bridge) {
                Ok(_) => {
                    let top_paths: Vec<PathBuf> = std::fs::read_dir(&temp_root)
                        .into_iter()
                        .flatten()
                        .filter_map(|e| e.ok().map(|entry| entry.path()))
                        .collect();
                    tx.send(BgMessage::DragPrepared {
                        temp_root,
                        paths: top_paths,
                    });
                }
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&temp_root);
                    tx.send(BgMessage::Error(format!("拖出准备失败：{e}")));
                }
            }
        });
    }

    pub(crate) fn submit_password_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pw = self.password_input.read(cx).value().to_string();
        self.password_input
            .update(cx, |s, cx| s.set_value("", window, cx));

        if let ActiveModal::Password {
            archive_path,
            for_extract,
            ..
        } = std::mem::replace(&mut self.active_modal, ActiveModal::None)
        {
            self.archive_password = Some(pw.clone());
            if for_extract {
                self.start_quick_extract_current(cx);
            } else {
                self.open_archive_path(archive_path, Some(pw), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn start_compress_from_modal(&mut self, cx: &mut Context<Self>) {
        if self.compress_state.inputs.is_empty() {
            self.toast = Some(("请先添加要压缩的文件或文件夹".to_string(), true));
            cx.notify();
            return;
        }
        if self.file_dialog_open {
            return;
        }
        let stem = self.compress_state.inputs[0]
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("archive");
        let default_name = format!("{stem}.{}", self.compress_state.format.default_extension());
        self.file_dialog_open = true;
        let owner = fs_shell::current_active_hwnd();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let output_path =
                fs_shell::pick_save_archive_dialog_with_owner("保存压缩包", &default_name, owner);
            tx.send(BgMessage::DialogClosed(FileDialogResult::SaveCompress(
                output_path,
            )));
        });
    }

    fn start_compress_to_path(&mut self, output_path: PathBuf, cx: &mut Context<Self>) {
        if self.compress_state.inputs.is_empty() {
            return;
        }

        let password = if self.compress_state.use_password {
            let v = self.compress_pw_input.read(cx).value().to_string();
            if v.is_empty() { None } else { Some(v) }
        } else {
            None
        };

        let req = CompressRequest {
            inputs: self.compress_state.inputs.clone(),
            output_path: output_path.clone(),
            format: self.compress_state.format,
            level: self.compress_state.level,
            password,
        };
        self.active_modal = ActiveModal::None;

        let cancel = CancelToken::new();
        let cancel_bg = cancel.clone();
        let tx = self.bg_tx.clone();
        self.active_task = Some(ActiveTask {
            title: format!(
                "正在创建 {}",
                output_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("压缩包")
            ),
            cancel,
            fraction: 0.0,
            current_item: "扫描源文件...".to_string(),
            bytes_done: 0,
            bytes_total: 0,
            files_done: 0,
            files_total: 0,
        });
        cx.notify();

        std::thread::spawn(move || {
            let engine = ArchiveEngine::new();
            let bridge = UiProgressBridge { tx: tx.clone() };
            match engine.compress(&req, &cancel_bg, &bridge) {
                Ok(summary) => {
                    let ratio = if summary.input_bytes > 0 {
                        (summary.output_bytes as f64 / summary.input_bytes as f64) * 100.0
                    } else {
                        100.0
                    };
                    tx.send(BgMessage::TaskSuccess {
                        toast: format!(
                            "压缩完成：{} 个文件 → {}（压缩比 {:.1}%，{} ms）",
                            summary.files_archived,
                            format_bytes(summary.output_bytes),
                            ratio,
                            summary.elapsed_ms
                        ),
                        highlight_path: Some(summary.output_path),
                        open_folder: true,
                        trash_volumes: Vec::new(),
                    });
                }
                Err(SnapError::Cancelled) => {
                    tx.send(BgMessage::Error("已取消压缩".to_string()));
                }
                Err(e) => {
                    tx.send(BgMessage::Error(format!("压缩失败：{e}")));
                }
            }
        });
    }

    pub(crate) fn handle_external_drop(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let items: Vec<PathBuf> = paths.paths().to_vec();
        if items.is_empty() {
            return;
        }
        // Single archive file dropped -> open immediately!
        if items.len() == 1 && items[0].is_file() {
            let engine = ArchiveEngine::new();
            if engine.detect_format(&items[0]).is_ok() {
                self.open_archive_path(items[0].clone(), None, cx);
                return;
            }
        }
        // Otherwise open Compress modal pre-filled with dropped files/folders
        self.compress_state.inputs = items;
        self.active_modal = ActiveModal::Compress;
        cx.notify();
    }

    pub(crate) fn toggle_context_menu(&mut self, cx: &mut Context<Self>) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let res = if self.context_menu_registered {
            shell_menu::unregister_context_menu()
        } else {
            shell_menu::register_context_menu(&exe)
        };
        match res {
            Ok(()) => {
                self.context_menu_registered = shell_menu::is_context_menu_registered();
                self.toast = Some((
                    if self.context_menu_registered {
                        "已注册 Win10 一级置顶「一键解压」右键菜单".to_string()
                    } else {
                        "已彻底清理 Win10 右键菜单项".to_string()
                    },
                    false,
                ));
            }
            Err(e) => {
                self.toast = Some((format!("右键菜单更新失败：{e}"), true));
            }
        }
        cx.notify();
    }

    pub(crate) fn toggle_file_associations(&mut self, cx: &mut Context<Self>) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let res = if self.file_assoc_registered {
            shell_menu::unregister_file_associations()
        } else {
            shell_menu::register_file_associations(
                &exe,
                self.config.double_click_action,
                ArchiveFormat::shell_extensions(),
            )
        };
        match res {
            Ok(()) => {
                self.file_assoc_registered = shell_menu::is_associated();
                self.toast = Some((
                    if self.file_assoc_registered {
                        "已关联常见压缩包格式".to_string()
                    } else {
                        "已取消文件关联".to_string()
                    },
                    false,
                ));
            }
            Err(e) => {
                self.toast = Some((format!("文件关联更新失败：{e}"), true));
            }
        }
        cx.notify();
    }

    pub(crate) fn set_double_click_action(
        &mut self,
        action: DoubleClickAction,
        cx: &mut Context<Self>,
    ) {
        self.config.double_click_action = action;
        self.persist_config();
        if let Ok(exe) = std::env::current_exe() {
            let _ = shell_menu::update_double_click_action(&exe, action);
        }
        self.toast = Some((
            match action {
                DoubleClickAction::OpenPreview => "双击压缩包将打开极速预览窗口".to_string(),
                DoubleClickAction::QuickExtract => "双击压缩包将直接触发一键解压".to_string(),
            },
            false,
        ));
        cx.notify();
    }

    fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let dark = self.effective_dark_mode(cx);
        let acrylic = self.config.appearance.material == SurfaceMaterial::Acrylic;
        let is_maximized = window.is_maximized();
        let caption_hover = theme.secondary_hover;
        let close_hover_bg = rgb(0xE81123);

        let (archive_title, format_badge, enc_badge) = match &self.archive {
            Some(arc) => (
                arc.path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("压缩包")
                    .to_string(),
                Some(arc.format.display_name().to_string()),
                Some(arc.detected_encoding.clone()),
            ),
            None => ("SnapArc".to_string(), None, None),
        };

        // Keep `WindowControlArea::Drag` strictly on non-interactive title/spacer regions
        // so Windows `WM_NCHITTEST` returns `HTCLIENT` for interactive buttons instead of
        // `HTCAPTION` (which swallows mouse-up inside the OS move loop).
        h_flex()
            .id("custom-titlebar")
            .h(px(34.))
            .w_full()
            .flex_shrink_0()
            .items_center()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .child(
                h_flex()
                    .id("titlebar-drag-left")
                    .h_full()
                    .pl_3()
                    .pr_2()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .px_2()
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(theme.primary)
                            .text_color(gpui::white())
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .flex_shrink_0()
                            .child("SA"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .truncate()
                            .child(archive_title),
                    )
                    .when_some(format_badge, |el, fmt| {
                        el.child(
                            div()
                                .px_2()
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(theme.secondary)
                                .text_color(theme.muted_foreground)
                                .text_xs()
                                .flex_shrink_0()
                                .child(fmt),
                        )
                    }),
            )
            .when_some(enc_badge, |el, enc| {
                let cur_enc = self.encoding_override;
                el.child(
                    div()
                        .flex_shrink_0()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new("cycle-encoding")
                                .ghost()
                                .xsmall()
                                .label(format!("编码: {enc} ({})", encoding_label(cur_enc)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.encoding_override =
                                        next_encoding_override(this.encoding_override);
                                    if let Some(ref arc) = this.archive {
                                        let path = arc.path.clone();
                                        let pw = this.archive_password.clone();
                                        this.open_archive_path(path, pw, cx);
                                    }
                                })),
                        ),
                )
            })
            .child(
                div()
                    .id("titlebar-drag-spacer")
                    .flex_1()
                    .h_full()
                    .min_w(px(24.))
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .pr_2()
                    .flex_shrink_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new("toggle-material")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Palette)
                            .label(if acrylic { "亚克力" } else { "纯色" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.config.appearance.material =
                                    match this.config.appearance.material {
                                        SurfaceMaterial::Acrylic => SurfaceMaterial::Solid,
                                        SurfaceMaterial::Solid => SurfaceMaterial::Acrylic,
                                    };
                                this.apply_material(window);
                                this.persist_config();
                                if this.config.appearance.material == SurfaceMaterial::Acrylic
                                    && !theme_dwm::supports_hardware_backdrop()
                                {
                                    this.toast = Some((
                                        "Windows 10 上为避免拖动卡顿已自动保持原生纯色渲染"
                                            .to_string(),
                                        false,
                                    ));
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("toggle-theme")
                            .ghost()
                            .xsmall()
                            .icon(if dark { IconName::Sun } else { IconName::Moon })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.config.appearance.theme = match this.config.appearance.theme {
                                    ThemeMode::System => ThemeMode::Dark,
                                    ThemeMode::Dark => ThemeMode::Light,
                                    ThemeMode::Light => ThemeMode::System,
                                };
                                this.apply_theme(window, cx);
                                this.persist_config();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("open-settings")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Settings)
                            .label("设置")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.context_menu_registered =
                                    shell_menu::is_context_menu_registered();
                                this.file_assoc_registered = shell_menu::is_associated();
                                this.active_modal = if this.active_modal == ActiveModal::Settings {
                                    ActiveModal::None
                                } else {
                                    ActiveModal::Settings
                                };
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .h_full()
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        div()
                            .id("win-btn-min")
                            .w(px(38.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme.foreground)
                            .hover(move |s| s.bg(caption_hover))
                            .window_control_area(WindowControlArea::Min)
                            .child(Icon::new(IconName::WindowMinimize).small()),
                    )
                    .child(
                        div()
                            .id("win-btn-max")
                            .w(px(38.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme.foreground)
                            .hover(move |s| s.bg(caption_hover))
                            .window_control_area(WindowControlArea::Max)
                            .child(
                                Icon::new(if is_maximized {
                                    IconName::WindowRestore
                                } else {
                                    IconName::WindowMaximize
                                })
                                .small(),
                            ),
                    )
                    .child(
                        div()
                            .id("win-btn-close")
                            .w(px(40.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme.foreground)
                            .hover(move |s| s.bg(close_hover_bg).text_color(gpui::white()))
                            .window_control_area(WindowControlArea::Close)
                            .child(Icon::new(IconName::WindowClose).small()),
                    ),
            )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let has_archive = self.archive.is_some();
        let has_selection = !self.selected_nodes.is_empty();

        h_flex()
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("btn-open")
                            .outline()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label("打开")
                            .on_click(cx.listener(|this, _, _, _| {
                                this.prompt_open_archive();
                            })),
                    )
                    .when(has_archive, |el| {
                        el.child(
                            Button::new("btn-quick-extract")
                                .primary()
                                .small()
                                .icon(IconName::ExternalLink)
                                .label("一键解压")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_quick_extract_current(cx);
                                })),
                        )
                        .child(
                            Button::new("btn-extract-to")
                                .outline()
                                .small()
                                .icon(IconName::Inbox)
                                .label(if has_selection {
                                    "解压选中项..."
                                } else {
                                    "解压到..."
                                })
                                .on_click(cx.listener(move |this, _, _, _| {
                                    this.start_extract_to_picker(has_selection);
                                })),
                        )
                        .child(
                            Button::new("btn-drag-out")
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .label("拖出解压")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_drag_out_selected(cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("btn-new-archive")
                            .outline()
                            .small()
                            .icon(IconName::Plus)
                            .label("新建压缩")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_modal = ActiveModal::Compress;
                                cx.notify();
                            })),
                    ),
            )
            .child(h_flex().items_center().gap_2().when(has_archive, |el| {
                el.child(
                    Button::new("btn-toggle-sidebar")
                        .ghost()
                        .small()
                        .icon(if self.config.appearance.show_sidebar_tree {
                            IconName::PanelLeftClose
                        } else {
                            IconName::PanelLeft
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.config.appearance.show_sidebar_tree =
                                !this.config.appearance.show_sidebar_tree;
                            this.persist_config();
                            cx.notify();
                        })),
                )
                .child(
                    div().w(px(230.)).child(
                        Input::new(&self.search_input)
                            .small()
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).xsmall()),
                    ),
                )
            }))
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .p_8()
            .child(
                v_flex()
                    .w(px(520.))
                    .p_8()
                    .gap_5()
                    .items_center()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary.opacity(0.45))
                    .child(
                        div()
                            .size(px(56.))
                            .rounded(px(14.))
                            .bg(theme.primary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(gpui::white())
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .child("SA"),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child("SnapArc — 极速轻量解压缩"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child("拖入压缩包即时浏览 · 拖入文件或文件夹立即打包"),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("welcome-open")
                                    .primary()
                                    .icon(IconName::FolderOpen)
                                    .label("打开压缩包")
                                    .on_click(cx.listener(|this, _, _, _| {
                                        this.prompt_open_archive();
                                    })),
                            )
                            .child(
                                Button::new("welcome-compress")
                                    .outline()
                                    .icon(IconName::Plus)
                                    .label("新建压缩包")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_modal = ActiveModal::Compress;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("welcome-settings")
                                    .ghost()
                                    .icon(IconName::Settings)
                                    .label("右键菜单与设置")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.context_menu_registered =
                                            shell_menu::is_context_menu_registered();
                                        this.file_assoc_registered = shell_menu::is_associated();
                                        this.active_modal = ActiveModal::Settings;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex().gap_2().flex_wrap().justify_center().children(
                            [
                                "ZIP 多核",
                                "7z LZMA2",
                                "TAR / GZ / ZST",
                                "RAR5 只读",
                                "GBK 乱码修复",
                            ]
                            .into_iter()
                            .map(|tag| {
                                div()
                                    .px_2()
                                    .py(px(3.))
                                    .rounded(px(6.))
                                    .bg(theme.background.opacity(0.65))
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(tag)
                            }),
                        ),
                    ),
            )
    }

    fn render_browser(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let Some(ref arc) = self.archive else {
            return div().flex_1().into_any_element();
        };

        let breadcrumbs: Vec<(u32, String)> = arc
            .tree
            .breadcrumbs(self.current_dir)
            .into_iter()
            .map(|(id, name)| (id, name.to_string()))
            .collect();
        let cur_dir = self.current_dir;
        let show_sidebar = self.config.appearance.show_sidebar_tree;
        let sidebar_len = self.sidebar_rows.len();
        let row_len = self.visible_nodes.len();

        let sort_icon = |field: SortField| {
            if self.sort_field == field {
                Some(if self.sort_asc {
                    IconName::SortAscending
                } else {
                    IconName::SortDescending
                })
            } else {
                None
            }
        };

        let entity = cx.entity().clone();
        let entity_sidebar = cx.entity().clone();

        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .when(show_sidebar, |el| {
                el.child(
                    v_flex()
                        .w(px(228.))
                        .h_full()
                        .flex_shrink_0()
                        .border_r_1()
                        .border_color(theme.border)
                        .bg(theme.sidebar.opacity(0.65))
                        .p_2()
                        .child(
                            div()
                                .px_2()
                                .pb_2()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_foreground)
                                .child("目录结构"),
                        )
                        .child(
                            uniform_list(
                                "sidebar-dir-tree",
                                sidebar_len,
                                move |range, _window, cx| {
                                    let view = entity_sidebar.read(cx);
                                    let t = cx.theme();
                                    range
                                        .filter_map(|ix| view.sidebar_rows.get(ix))
                                        .map(|row| {
                                            let nid = row.node_id;
                                            let is_active = view.current_dir == nid;
                                            let pad_left = px((row.depth as f32) * 14.0 + 6.0);
                                            let has_kids = row.has_child_dirs;
                                            let expanded = row.expanded;
                                            let ent_click = entity_sidebar.clone();
                                            let ent_toggle = entity_sidebar.clone();

                                            h_flex()
                                                .id(("sdir", nid as usize))
                                                .h(px(28.))
                                                .w_full()
                                                .pl(pad_left)
                                                .pr_2()
                                                .gap_1()
                                                .items_center()
                                                .rounded(px(6.))
                                                .cursor_pointer()
                                                .when(is_active, |d| d.bg(t.list_active))
                                                .hover(|s| s.bg(t.list_hover))
                                                .on_click(move |_, _, cx| {
                                                    ent_click.update(cx, |this, cx| {
                                                        this.current_dir = nid;
                                                        this.selected_nodes.clear();
                                                        this.rebuild_visible_nodes();
                                                        cx.notify();
                                                    });
                                                })
                                                .child(
                                                    div()
                                                        .id(("stog", nid as usize))
                                                        .w(px(16.))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .when(has_kids, |d| {
                                                            d.on_click(move |_, _, cx| {
                                                                cx.stop_propagation();
                                                                ent_toggle.update(
                                                                    cx,
                                                                    |this, cx| {
                                                                        if !this
                                                                            .expanded_dirs
                                                                            .remove(&nid)
                                                                        {
                                                                            this.expanded_dirs
                                                                                .insert(nid);
                                                                        }
                                                                        this.rebuild_sidebar();
                                                                        cx.notify();
                                                                    },
                                                                );
                                                            })
                                                            .child(
                                                                Icon::new(if expanded {
                                                                    IconName::ChevronDown
                                                                } else {
                                                                    IconName::ChevronRight
                                                                })
                                                                .xsmall()
                                                                .text_color(t.muted_foreground),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    Icon::new(if is_active {
                                                        IconName::FolderOpen
                                                    } else {
                                                        IconName::Folder
                                                    })
                                                    .xsmall()
                                                    .text_color(t.primary),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .truncate()
                                                        .text_xs()
                                                        .text_color(t.foreground)
                                                        .child(row.name.clone()),
                                                )
                                        })
                                        .collect()
                                },
                            )
                            .flex_1()
                            .track_scroll(&self.sidebar_scroll),
                        ),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    // Breadcrumbs bar
                    .child(
                        h_flex()
                            .h(px(36.))
                            .px_3()
                            .gap_1()
                            .items_center()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                Button::new("nav-up")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowUp)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(ref arc) = this.archive
                                            && this.current_dir != 0
                                        {
                                            let p = arc.tree.node(this.current_dir).parent;
                                            this.current_dir =
                                                if p == snaparc_core::NO_NODE { 0 } else { p };
                                            this.selected_nodes.clear();
                                            this.rebuild_visible_nodes();
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("crumb-root")
                                    .ghost()
                                    .xsmall()
                                    .label("根目录")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.current_dir = 0;
                                        this.selected_nodes.clear();
                                        this.rebuild_visible_nodes();
                                        cx.notify();
                                    })),
                            )
                            .children(breadcrumbs.into_iter().map(|(cid, cname)| {
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Icon::new(IconName::ChevronRight)
                                            .xsmall()
                                            .text_color(theme.muted_foreground),
                                    )
                                    .child(
                                        Button::new(("crumb", cid as usize))
                                            .ghost()
                                            .xsmall()
                                            .label(cname)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.current_dir = cid;
                                                this.selected_nodes.clear();
                                                this.rebuild_visible_nodes();
                                                cx.notify();
                                            })),
                                    )
                            }))
                            .when(!self.search_query.trim().is_empty(), |el| {
                                el.child(
                                    div()
                                        .ml_2()
                                        .px_2()
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(theme.primary.opacity(0.15))
                                        .text_xs()
                                        .text_color(theme.primary)
                                        .child(format!("搜索结果: {row_len} 项")),
                                )
                            }),
                    )
                    // Column header bar
                    .child(
                        h_flex()
                            .h(px(32.))
                            .px_3()
                            .items_center()
                            .border_b_1()
                            .border_color(theme.border)
                            .bg(theme.secondary.opacity(0.35))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .cursor_pointer()
                                    .id("sort-name")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let (f, a) = next_sort_field_state(
                                            this.sort_field,
                                            this.sort_asc,
                                            SortField::Name,
                                        );
                                        this.sort_field = f;
                                        this.sort_asc = a;
                                        this.rebuild_visible_nodes();
                                        cx.notify();
                                    }))
                                    .child("名称")
                                    .when_some(sort_icon(SortField::Name), |d, ic| {
                                        d.child(Icon::new(ic).xsmall())
                                    }),
                            )
                            .child(
                                h_flex()
                                    .w(px(108.))
                                    .justify_end()
                                    .gap_1()
                                    .cursor_pointer()
                                    .id("sort-size")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let (f, a) = next_sort_field_state(
                                            this.sort_field,
                                            this.sort_asc,
                                            SortField::Size,
                                        );
                                        this.sort_field = f;
                                        this.sort_asc = a;
                                        this.rebuild_visible_nodes();
                                        cx.notify();
                                    }))
                                    .child("原始大小")
                                    .when_some(sort_icon(SortField::Size), |d, ic| {
                                        d.child(Icon::new(ic).xsmall())
                                    }),
                            )
                            .child(
                                h_flex()
                                    .w(px(108.))
                                    .justify_end()
                                    .gap_1()
                                    .cursor_pointer()
                                    .id("sort-packed")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let (f, a) = next_sort_field_state(
                                            this.sort_field,
                                            this.sort_asc,
                                            SortField::PackedSize,
                                        );
                                        this.sort_field = f;
                                        this.sort_asc = a;
                                        this.rebuild_visible_nodes();
                                        cx.notify();
                                    }))
                                    .child("压缩后")
                                    .when_some(sort_icon(SortField::PackedSize), |d, ic| {
                                        d.child(Icon::new(ic).xsmall())
                                    }),
                            )
                            .child(
                                h_flex()
                                    .w(px(142.))
                                    .justify_end()
                                    .gap_1()
                                    .cursor_pointer()
                                    .id("sort-mtime")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let (f, a) = next_sort_field_state(
                                            this.sort_field,
                                            this.sort_asc,
                                            SortField::Modified,
                                        );
                                        this.sort_field = f;
                                        this.sort_asc = a;
                                        this.rebuild_visible_nodes();
                                        cx.notify();
                                    }))
                                    .child("修改时间")
                                    .when_some(sort_icon(SortField::Modified), |d, ic| {
                                        d.child(Icon::new(ic).xsmall())
                                    }),
                            ),
                    )
                    // Virtualized 120fps file list
                    .child(
                        uniform_list("archive-file-list", row_len, move |range, _window, cx| {
                            let view = entity.read(cx);
                            let Some(ref arc) = view.archive else {
                                return Vec::new();
                            };
                            let t = cx.theme();
                            let searching = !view.search_query.trim().is_empty();

                            range
                                .filter_map(|ix| view.visible_nodes.get(ix).copied())
                                .map(|nid| {
                                    let node = *arc.tree.node(nid);
                                    let is_dir = node.is_dir();
                                    let is_enc = node.is_encrypted();
                                    let selected = view.selected_nodes.contains(&nid);
                                    let display_name = if searching {
                                        arc.tree.full_path(nid)
                                    } else {
                                        arc.tree.name(nid).to_string()
                                    };
                                    let size_text = if is_dir && node.unpacked_size == 0 {
                                        "—".to_string()
                                    } else {
                                        format_bytes(node.unpacked_size)
                                    };
                                    let packed_text = if is_dir && node.packed_size == 0 {
                                        "—".to_string()
                                    } else {
                                        format_bytes(node.packed_size)
                                    };
                                    let time_text = format_unix_timestamp(node.modified_unix);
                                    let ent = entity.clone();

                                    h_flex()
                                        .id(("frow", nid as usize))
                                        .h(px(32.))
                                        .w_full()
                                        .px_3()
                                        .items_center()
                                        .border_b_1()
                                        .border_color(t.border.opacity(0.35))
                                        .when(selected, |d| d.bg(t.list_active))
                                        .hover(|s| s.bg(t.list_hover))
                                        .on_click(move |ev, _, cx| {
                                            ent.update(cx, |this, cx| {
                                                if ev.click_count() >= 2 && is_dir {
                                                    this.current_dir = nid;
                                                    this.expanded_dirs.insert(nid);
                                                    this.selected_nodes.clear();
                                                    this.rebuild_sidebar();
                                                    this.rebuild_visible_nodes();
                                                } else if ev.modifiers().control {
                                                    if !this.selected_nodes.remove(&nid) {
                                                        this.selected_nodes.insert(nid);
                                                    }
                                                } else {
                                                    this.selected_nodes.clear();
                                                    this.selected_nodes.insert(nid);
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .child(
                                            h_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .gap_2()
                                                .items_center()
                                                .child(
                                                    Icon::new(if is_dir {
                                                        IconName::Folder
                                                    } else {
                                                        IconName::File
                                                    })
                                                    .small()
                                                    .text_color(if is_dir {
                                                        t.primary
                                                    } else {
                                                        t.muted_foreground
                                                    }),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .truncate()
                                                        .text_sm()
                                                        .text_color(t.foreground)
                                                        .child(display_name),
                                                )
                                                .when(is_enc, |d| {
                                                    d.child(
                                                        Icon::new(IconName::EyeOff)
                                                            .xsmall()
                                                            .text_color(t.muted_foreground),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .w(px(108.))
                                                .text_right()
                                                .text_xs()
                                                .text_color(t.muted_foreground)
                                                .child(size_text),
                                        )
                                        .child(
                                            div()
                                                .w(px(108.))
                                                .text_right()
                                                .text_xs()
                                                .text_color(t.muted_foreground)
                                                .child(packed_text),
                                        )
                                        .child(
                                            div()
                                                .w(px(142.))
                                                .text_right()
                                                .text_xs()
                                                .text_color(t.muted_foreground)
                                                .child(time_text),
                                        )
                                })
                                .collect()
                        })
                        .flex_1()
                        .track_scroll(&self.list_scroll),
                    )
                    .when(row_len == 0 && cur_dir == 0, |el| el),
            )
            .into_any_element()
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let left_info = match &self.archive {
            Some(arc) => {
                let ratio = if arc.tree.total_unpacked_bytes() > 0 {
                    (arc.file_size as f64 / arc.tree.total_unpacked_bytes() as f64) * 100.0
                } else {
                    100.0
                };
                format!(
                    "共 {} 个文件 · {} 个文件夹 · 原始 {} · 压缩包 {} ({:.0}%) · 已选 {} 项",
                    arc.tree.total_files(),
                    arc.tree.total_dirs(),
                    format_bytes(arc.tree.total_unpacked_bytes()),
                    format_bytes(arc.file_size),
                    ratio,
                    self.selected_nodes.len(),
                )
            }
            None => "就绪 · 支持 ZIP / 7z / TAR / GZ / ZST / RAR5".to_string(),
        };

        let right_info = match &self.archive {
            Some(arc) => format!(
                "索引内存 {} · {}",
                format_bytes(arc.tree.memory_bytes() as u64),
                if ArchiveEngine::rar_enabled() {
                    "RAR5 只读就绪"
                } else {
                    "纯开源无 RAR 版"
                }
            ),
            None => {
                if ArchiveEngine::rar_enabled() {
                    "单文件引擎 · RAR5 只读就绪".to_string()
                } else {
                    "单文件引擎 · 纯开源无 RAR 版".to_string()
                }
            }
        };

        h_flex()
            .h(px(28.))
            .w_full()
            .px_3()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.secondary.opacity(0.4))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(left_info)
            .child(right_info)
    }
}

impl Render for SnapArcView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let use_translucent = self.config.appearance.material == SurfaceMaterial::Acrylic
            && theme_dwm::supports_hardware_backdrop();
        let (bg, fg, border, primary, danger) = {
            let theme = cx.theme();
            let bg = if use_translucent {
                theme.background.opacity(0.86)
            } else {
                theme.background
            };
            (
                bg,
                theme.foreground,
                theme.border,
                theme.primary,
                theme.danger,
            )
        };

        v_flex()
            .id("snaparc-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, cx| {
                if ev.keystroke.key == "escape" && this.active_modal != ActiveModal::None {
                    this.active_modal = ActiveModal::None;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.handle_external_drop(paths, cx);
            }))
            .child(self.render_titlebar(window, cx))
            .child(self.render_toolbar(cx))
            .when_some(self.toast.clone(), |el, (msg, is_err)| {
                el.child(
                    h_flex()
                        .w_full()
                        .px_3()
                        .py_1()
                        .items_center()
                        .justify_between()
                        .bg(if is_err {
                            danger.opacity(0.14)
                        } else {
                            primary.opacity(0.12)
                        })
                        .border_b_1()
                        .border_color(border)
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Icon::new(if is_err {
                                        IconName::TriangleAlert
                                    } else {
                                        IconName::CircleCheck
                                    })
                                    .xsmall()
                                    .text_color(if is_err { danger } else { primary }),
                                )
                                .child(div().text_xs().child(msg)),
                        )
                        .child(
                            Button::new("dismiss-toast")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toast = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(if self.archive.is_some() {
                self.render_browser(cx).into_any_element()
            } else {
                self.render_welcome(cx).into_any_element()
            })
            .when(self.config.appearance.show_status_bar, |el| {
                el.child(self.render_status_bar(cx))
            })
            .when_some(self.active_task.clone(), |el, task| {
                el.child(self.render_progress_overlay(task, cx))
            })
            .when(self.active_modal != ActiveModal::None, |el| {
                el.child(self.render_active_modal(cx))
            })
    }
}

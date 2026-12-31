use crate::state::{
    ALL_ENCODINGS, ActiveModal, ActiveTask, BgMessage, BgSender, CompressModalState,
    FileDialogResult, OpenMenu, SidebarDirRow, UiProgressBridge, bg_channel, build_sidebar_rows,
    encoding_label, encoding_short_label, format_unix_timestamp, next_sort_field_state,
};
use crate::views::icons::{
    SkinPalette, archive_mini_icon, file_type_icon, file_type_label, tool_add_icon,
    tool_encoding_icon, tool_extract_to_icon, tool_open_icon, tool_quick_extract_icon,
    tool_settings_icon, yellow_folder_icon,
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
    ExtractRequest, OpenOptions, OpenedArchive, SmartExtractMode, SnapError, SortField, ThemeMode,
    format_bytes,
};
use snaparc_engine::{ArchiveEngine, quick_extract_default_dest};
use snaparc_win::{fs_shell, shell_menu, theme_dwm};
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
    pub(crate) selection_anchor: Option<u32>,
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
    pub(crate) open_menu: OpenMenu,
    pub(crate) context_menu: Option<(Point<Pixels>, u32)>,
    pub(crate) preview_temp_dirs: Vec<PathBuf>,
    pub(crate) last_window_title: String,
    pub(crate) rounded_corners_applied: bool,
    pub(crate) compress_state: CompressModalState,
    pub(crate) active_task: Option<ActiveTask>,
    pub(crate) toast: Option<(String, bool)>,
    pub(crate) toast_seq: u64,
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

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索包内文件"));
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
            selection_anchor: None,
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
            open_menu: OpenMenu::None,
            context_menu: None,
            preview_temp_dirs: Vec::new(),
            last_window_title: "SnapArc".to_string(),
            rounded_corners_applied: false,
            compress_state: CompressModalState::default(),
            active_task: None,
            toast: None,
            toast_seq: 0,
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

    pub(crate) fn show_toast(&mut self, msg: String, is_err: bool, cx: &mut Context<Self>) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        self.toast = Some((msg, is_err));
        cx.notify();

        let timeout = if is_err {
            Duration::from_secs(5)
        } else {
            Duration::from_millis(3200)
        };
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(timeout).await;
            let _ = weak.update(cx, |this, cx| {
                if this.toast_seq == seq {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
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

    pub(crate) fn close_current_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.archive = None;
        self.archive_password = None;
        self.current_dir = 0;
        self.visible_nodes.clear();
        self.selected_nodes.clear();
        self.selection_anchor = None;
        self.context_menu = None;
        self.sidebar_rows.clear();
        self.expanded_dirs.clear();
        self.expanded_dirs.insert(0);
        self.search_query.clear();
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.open_menu = OpenMenu::None;
        cx.notify();
    }

    pub(crate) fn go_parent_dir(&mut self, cx: &mut Context<Self>) {
        let Some(ref arc) = self.archive else {
            return;
        };
        if self.current_dir != 0 {
            let p = arc.tree.node(self.current_dir).parent;
            self.current_dir = if p == snaparc_core::NO_NODE { 0 } else { p };
            self.selected_nodes.clear();
            self.selection_anchor = None;
            self.context_menu = None;
            self.rebuild_visible_nodes();
            cx.notify();
        }
    }

    pub(crate) fn enter_dir(&mut self, dir_id: u32, cx: &mut Context<Self>) {
        let Some(ref arc) = self.archive else {
            return;
        };
        self.current_dir = dir_id;
        // Expand ancestor chain so optional sidebar stays synchronized
        let mut anc = dir_id;
        while anc != snaparc_core::NO_NODE {
            self.expanded_dirs.insert(anc);
            if anc == 0 {
                break;
            }
            anc = arc.tree.node(anc).parent;
        }
        self.selected_nodes.clear();
        self.selection_anchor = None;
        self.context_menu = None;
        self.rebuild_sidebar();
        self.rebuild_visible_nodes();
        cx.notify();
    }

    /// Select a single node, range (Shift), or toggle (Ctrl).
    pub(crate) fn select_node_with_modifiers(
        &mut self,
        nid: u32,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if modifiers.shift
            && let Some(anchor) = self.selection_anchor
            && let (Some(a_ix), Some(b_ix)) = (
                self.visible_nodes.iter().position(|&id| id == anchor),
                self.visible_nodes.iter().position(|&id| id == nid),
            )
        {
            let (lo, hi) = if a_ix <= b_ix {
                (a_ix, b_ix)
            } else {
                (b_ix, a_ix)
            };
            if !modifiers.control {
                self.selected_nodes.clear();
            }
            for &id in &self.visible_nodes[lo..=hi] {
                self.selected_nodes.insert(id);
            }
        } else if modifiers.control {
            if !self.selected_nodes.remove(&nid) {
                self.selected_nodes.insert(nid);
            }
            self.selection_anchor = Some(nid);
        } else {
            self.selected_nodes.clear();
            self.selected_nodes.insert(nid);
            self.selection_anchor = Some(nid);
        }
        cx.notify();
    }

    /// Move selection up/down via keyboard arrows and scroll row into view.
    pub(crate) fn move_selection_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.visible_nodes.is_empty() {
            return;
        }
        let cur_idx = self
            .selection_anchor
            .and_then(|id| self.visible_nodes.iter().position(|&x| x == id));
        let next_idx = match cur_idx {
            Some(ix) => {
                if delta < 0 {
                    ix.saturating_sub(delta.unsigned_abs())
                } else {
                    (ix + delta as usize).min(self.visible_nodes.len() - 1)
                }
            }
            None => 0,
        };
        let nid = self.visible_nodes[next_idx];
        self.selected_nodes.clear();
        self.selected_nodes.insert(nid);
        self.selection_anchor = Some(nid);
        let row_offset = usize::from(self.search_query.trim().is_empty());
        self.list_scroll
            .scroll_to_item(next_idx + row_offset, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Extract a single file from the archive to a temporary cache directory and open it
    /// with Windows' default associated application (360-Zip double-click preview workflow).
    pub(crate) fn preview_single_node(&mut self, nid: u32, cx: &mut Context<Self>) {
        let Some(ref arc) = self.archive else {
            return;
        };
        let node = *arc.tree.node(nid);
        if node.is_dir() {
            self.enter_dir(nid, cx);
            return;
        }
        let indices = arc.tree.collect_archive_indices(&[nid]);
        if indices.is_empty() {
            self.show_toast("该条目无可提取的数据".to_string(), true, cx);
            return;
        }
        let parent_id = node.parent;
        let strip_prefix = if parent_id != 0 && parent_id != snaparc_core::NO_NODE {
            Some(arc.tree.full_path(parent_id))
        } else {
            None
        };
        let file_name = arc.tree.name(nid).to_string();
        let archive_path = arc.path.clone();
        let password = self.archive_password.clone();
        let encoding = self.encoding_override;
        let tx = self.bg_tx.clone();
        let cancel = CancelToken::new();
        let cancel_bg = cancel.clone();

        self.active_task = Some(ActiveTask {
            title: format!("正在准备预览 {file_name}"),
            cancel,
            fraction: 0.0,
            current_item: file_name.clone(),
            bytes_done: 0,
            bytes_total: node.unpacked_size,
            files_done: 0,
            files_total: 1,
        });
        cx.notify();

        std::thread::spawn(move || {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let temp_dir = std::env::temp_dir().join(format!(
                "snaparc_preview_{}_{}",
                std::process::id(),
                nonce
            ));
            if let Err(e) = std::fs::create_dir_all(&temp_dir) {
                tx.send(BgMessage::Error(format!("创建预览临时目录失败：{e}")));
                return;
            }

            let req = ExtractRequest {
                destination: temp_dir.clone(),
                smart_mode: SmartExtractMode::Direct,
                conflict_policy: snaparc_core::ConflictPolicy::Overwrite,
                password,
                encoding,
                selected_indices: Some(indices),
                strip_prefix,
                io_threads: 1,
            };

            let engine = ArchiveEngine::new();
            let bridge = UiProgressBridge { tx: tx.clone() };
            match engine.extract(&archive_path, &req, &cancel_bg, &bridge) {
                Ok(_) => {
                    let direct = temp_dir.join(&file_name);
                    let target = if direct.is_file() {
                        Some(direct)
                    } else {
                        find_first_file_recursive(&temp_dir)
                    };
                    if let Some(target_file) = target {
                        tx.send(BgMessage::PreviewReady {
                            temp_dir,
                            target_file,
                        });
                    } else {
                        let _ = std::fs::remove_dir_all(&temp_dir);
                        tx.send(BgMessage::Error("预览提取完成但未找到目标文件".to_string()));
                    }
                }
                Err(SnapError::PasswordRequired) => {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    tx.send(BgMessage::NeedPassword {
                        archive_path,
                        retry: false,
                    });
                }
                Err(SnapError::WrongPassword) => {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    tx.send(BgMessage::NeedPassword {
                        archive_path,
                        retry: true,
                    });
                }
                Err(SnapError::Cancelled) => {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    tx.send(BgMessage::Error("已取消预览".to_string()));
                }
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    tx.send(BgMessage::Error(format!("预览失败：{e}")));
                }
            }
        });
    }

    fn is_text_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self
                .password_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .compress_pw_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let ctrl = ev.keystroke.modifiers.control;

        if key == "escape" {
            if self.context_menu.is_some() {
                self.context_menu = None;
                cx.notify();
            } else if self.open_menu != OpenMenu::None {
                self.open_menu = OpenMenu::None;
                cx.notify();
            } else if self.active_modal != ActiveModal::None {
                self.active_modal = ActiveModal::None;
                cx.notify();
            } else if !self.selected_nodes.is_empty() {
                self.selected_nodes.clear();
                self.selection_anchor = None;
                cx.notify();
            }
            return;
        }

        // Global shortcuts allowed even when search input is focused
        if ctrl && key.eq_ignore_ascii_case("o") {
            self.prompt_open_archive();
            return;
        }
        if ctrl && key.eq_ignore_ascii_case("f") && self.archive.is_some() {
            let fh = self.search_input.read(cx).focus_handle(cx);
            fh.focus(window, cx);
            return;
        }

        // Do not intercept typing/navigation keys while a modal is open or text input has focus
        if self.active_modal != ActiveModal::None || self.is_text_input_focused(window, cx) {
            return;
        }

        if ctrl && key.eq_ignore_ascii_case("a") && self.archive.is_some() {
            self.selected_nodes = self.visible_nodes.iter().copied().collect();
            cx.notify();
            return;
        }

        match key {
            "backspace" => self.go_parent_dir(cx),
            "up" => self.move_selection_by(-1, cx),
            "down" => self.move_selection_by(1, cx),
            "enter" => {
                if self.selected_nodes.len() == 1
                    && let Some(&nid) = self.selected_nodes.iter().next()
                {
                    self.preview_single_node(nid, cx);
                }
            }
            "f5" => {
                if let Some(ref arc) = self.archive {
                    let path = arc.path.clone();
                    let pw = self.archive_password.clone();
                    self.open_archive_path(path, pw, cx);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn select_encoding(&mut self, mode: EncodingOverride, cx: &mut Context<Self>) {
        self.open_menu = OpenMenu::None;
        if self.encoding_override == mode {
            cx.notify();
            return;
        }
        self.encoding_override = mode;
        if let Some(ref arc) = self.archive {
            let path = arc.path.clone();
            let pw = self.archive_password.clone();
            self.open_archive_path(path, pw, cx);
        } else {
            cx.notify();
        }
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
                    self.archive = Some(*opened);
                    self.rebuild_sidebar();
                    self.rebuild_visible_nodes();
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
                    self.show_toast(toast, false, cx);
                    if open_folder && let Some(ref target) = highlight_path {
                        let _ = fs_shell::open_and_highlight_in_explorer(target);
                    }
                    if !trash_volumes.is_empty() {
                        let _ = fs_shell::move_to_recycle_bin(&trash_volumes);
                    }
                }
                BgMessage::PreviewReady {
                    temp_dir,
                    target_file,
                } => {
                    self.active_task = None;
                    self.preview_temp_dirs.push(temp_dir);
                    if let Err(e) = fs_shell::open_file_with_default_app(&target_file) {
                        self.show_toast(format!("无法打开预览：{e}"), true, cx);
                    }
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
                    self.show_toast(err, true, cx);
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
            let mut results = arc.tree.search(q, 50_000);
            let field = self.sort_field;
            let asc = self.sort_asc;
            results.sort_unstable_by(|&a, &b| {
                let na = arc.tree.node(a);
                let nb = arc.tree.node(b);
                match (na.is_dir(), nb.is_dir()) {
                    (true, false) => return std::cmp::Ordering::Less,
                    (false, true) => return std::cmp::Ordering::Greater,
                    _ => {}
                }
                let ord = match field {
                    SortField::Name => arc
                        .tree
                        .name(a)
                        .to_ascii_lowercase()
                        .cmp(&arc.tree.name(b).to_ascii_lowercase()),
                    SortField::Size => na.unpacked_size.cmp(&nb.unpacked_size),
                    SortField::PackedSize => na.packed_size.cmp(&nb.packed_size),
                    SortField::Modified => na.modified_unix.cmp(&nb.modified_unix),
                    SortField::Extension => {
                        let ea = arc
                            .tree
                            .name(a)
                            .rsplit_once('.')
                            .map_or("", |(_, e)| e)
                            .to_ascii_lowercase();
                        let eb = arc
                            .tree
                            .name(b)
                            .rsplit_once('.')
                            .map_or("", |(_, e)| e)
                            .to_ascii_lowercase();
                        ea.cmp(&eb).then_with(|| {
                            arc.tree
                                .name(a)
                                .to_ascii_lowercase()
                                .cmp(&arc.tree.name(b).to_ascii_lowercase())
                        })
                    }
                };
                if asc { ord } else { ord.reverse() }
            });
            self.visible_nodes = results;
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
        self.open_menu = OpenMenu::None;
        self.archive_password = password.clone();
        self.active_task = Some(ActiveTask {
            title: format!(
                "正在打开 {}",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("压缩包")
            ),
            cancel,
            fraction: 0.0,
            current_item: "读取归档目录...".to_string(),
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
        self.open_menu = OpenMenu::None;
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
        self.open_menu = OpenMenu::None;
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
        self.open_menu = OpenMenu::None;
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
            self.show_toast("请先添加要压缩的文件或文件夹".to_string(), true, cx);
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
                            "压缩完成：{} 个文件 → {}（压缩率 {:.1}%，{} ms）",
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

    pub(crate) fn open_settings_modal(&mut self, cx: &mut Context<Self>) {
        self.open_menu = OpenMenu::None;
        self.context_menu_registered = shell_menu::is_context_menu_registered();
        self.file_assoc_registered = shell_menu::is_associated();
        self.active_modal = if self.active_modal == ActiveModal::Settings {
            ActiveModal::None
        } else {
            ActiveModal::Settings
        };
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
                self.show_toast(
                    if self.context_menu_registered {
                        "已注册 Win10 一级置顶「一键解压」右键菜单".to_string()
                    } else {
                        "已彻底清理 Win10 右键菜单项".to_string()
                    },
                    false,
                    cx,
                );
            }
            Err(e) => {
                self.show_toast(format!("右键菜单更新失败：{e}"), true, cx);
            }
        }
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
                self.show_toast(
                    if self.file_assoc_registered {
                        "已关联常见压缩包格式".to_string()
                    } else {
                        "已取消文件关联".to_string()
                    },
                    false,
                    cx,
                );
            }
            Err(e) => {
                self.show_toast(format!("文件关联更新失败：{e}"), true, cx);
            }
        }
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
        self.show_toast(
            match action {
                DoubleClickAction::OpenPreview => "双击压缩包将打开极速预览窗口".to_string(),
                DoubleClickAction::QuickExtract => "双击压缩包将直接触发一键解压".to_string(),
            },
            false,
            cx,
        );
    }

    /// Unified 360-Zip style 3-tier sky-blue header:
    /// 1) Compact title & menu bar
    /// 2) Classic large sky-blue icon toolbar
    /// 3) White address bar + in-archive search box
    fn render_header(
        &self,
        pal: &SkinPalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let header_bg = linear_gradient(
            180.,
            linear_color_stop(pal.header_top, 0.),
            linear_color_stop(pal.header_bottom, 1.),
        );

        v_flex()
            .w_full()
            .flex_shrink_0()
            .bg(header_bg)
            .border_b_1()
            .border_color(pal.table_header_border)
            .child(self.render_title_row(pal, window, cx))
            .child(self.render_big_toolbar(pal, cx))
            .child(self.render_address_row(pal, cx))
    }

    fn render_title_row(
        &self,
        pal: &SkinPalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dark = self.effective_dark_mode(cx);
        let is_maximized = window.is_maximized();
        let hover_bg = pal.header_hover;
        let active_bg = pal.header_active;
        let text_color = pal.header_text;
        let close_hover = rgb(0xE81123);

        let window_title = match &self.archive {
            Some(arc) => {
                let name = arc
                    .path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("压缩包");
                format!("{name} - SnapArc")
            }
            None => "SnapArc".to_string(),
        };

        let menu_file_open = self.open_menu == OpenMenu::File;
        let menu_action_open = self.open_menu == OpenMenu::Action;

        h_flex()
            .id("title-row")
            .h(px(30.))
            .w_full()
            .items_center()
            // Draggable left title + flexible blank drag region (strictly outside interactive buttons)
            .child(
                h_flex()
                    .id("title-drag-zone")
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .pl_2p5()
                    .pr_3()
                    .gap_2()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .child(archive_mini_icon())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(text_color)
                            .child(window_title),
                    ),
            )
            // Classic 360 top-right lightweight text menus + theme toggle
            .child(
                h_flex()
                    .h_full()
                    .flex_shrink_0()
                    .items_center()
                    .gap_0p5()
                    .pr_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("menu-file")
                            .px_2p5()
                            .h(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(text_color)
                            .when(menu_file_open, |d| d.bg(active_bg))
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_menu = if this.open_menu == OpenMenu::File {
                                    OpenMenu::None
                                } else {
                                    OpenMenu::File
                                };
                                cx.notify();
                            }))
                            .child("文件"),
                    )
                    .child(
                        div()
                            .id("menu-action")
                            .px_2p5()
                            .h(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(text_color)
                            .when(menu_action_open, |d| d.bg(active_bg))
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_menu = if this.open_menu == OpenMenu::Action {
                                    OpenMenu::None
                                } else {
                                    OpenMenu::Action
                                };
                                cx.notify();
                            }))
                            .child("操作"),
                    )
                    .child(
                        div()
                            .id("menu-settings")
                            .px_2p5()
                            .h(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_settings_modal(cx);
                            }))
                            .child("设置"),
                    )
                    .child(
                        div()
                            .id("menu-help")
                            .px_2p5()
                            .h(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_menu = OpenMenu::None;
                                this.active_modal = if this.active_modal == ActiveModal::About {
                                    ActiveModal::None
                                } else {
                                    ActiveModal::About
                                };
                                cx.notify();
                            }))
                            .child("帮助"),
                    )
                    .child(
                        div()
                            .id("btn-theme-skin")
                            .ml_1()
                            .w(px(26.))
                            .h(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_menu = OpenMenu::None;
                                this.config.appearance.theme = if this.effective_dark_mode(cx) {
                                    ThemeMode::Light
                                } else {
                                    ThemeMode::Dark
                                };
                                this.apply_theme(window, cx);
                                this.persist_config();
                                cx.notify();
                            }))
                            .child(Icon::new(if dark { IconName::Sun } else { IconName::Moon }).xsmall()),
                    ),
            )
            // Native Windows caption buttons (Min / Max / Close)
            .child(
                h_flex()
                    .h_full()
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        div()
                            .id("win-btn-min")
                            .w(px(36.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .window_control_area(WindowControlArea::Min)
                            .child(Icon::new(IconName::WindowMinimize).small()),
                    )
                    .child(
                        div()
                            .id("win-btn-max")
                            .w(px(36.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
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
                            .w(px(38.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(text_color)
                            .hover(move |s| s.bg(close_hover).text_color(gpui::white()))
                            .window_control_area(WindowControlArea::Close)
                            .child(Icon::new(IconName::WindowClose).small()),
                    ),
            )
    }

    /// Classic 360-Zip large blue-icon toolbar (icon on top, centered Chinese label below).
    fn render_big_toolbar(&self, pal: &SkinPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let has_archive = self.archive.is_some();
        let has_selection = !self.selected_nodes.is_empty();
        let hover_bg = pal.header_hover;
        let active_bg = pal.header_active;
        let text_color = pal.header_text;
        let muted_color = pal.header_muted;
        let icon_color = pal.toolbar_icon;
        let icon_disabled = pal.toolbar_icon_disabled;
        let enc_open = self.open_menu == OpenMenu::Encoding;

        let make_tool_btn =
            |id: &'static str, label: &'static str, enabled: bool, active: bool, icon: Icon| {
                v_flex()
                    .id(id)
                    .w(px(68.))
                    .h(px(62.))
                    .rounded(px(6.))
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .when(active, |d| d.bg(active_bg))
                    .when(enabled, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(active_bg))
                    })
                    .child(icon)
                    .child(
                        div()
                            .text_xs()
                            .text_color(if enabled { text_color } else { muted_color })
                            .child(label),
                    )
            };

        let format_info = self.archive.as_ref().map(|arc| {
            (
                arc.format.display_name().to_string(),
                arc.tree.has_encrypted(),
                arc.detected_encoding.clone(),
            )
        });

        h_flex()
            .w_full()
            .h(px(72.))
            .px_3()
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        make_tool_btn("tb-add", "添加", true, false, tool_add_icon(icon_color))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_menu = OpenMenu::None;
                                this.active_modal = ActiveModal::Compress;
                                cx.notify();
                            })),
                    )
                    .child(
                        make_tool_btn(
                            "tb-extract-to",
                            if has_selection {
                                "解压选中"
                            } else {
                                "解压到"
                            },
                            has_archive,
                            false,
                            tool_extract_to_icon(if has_archive {
                                icon_color
                            } else {
                                icon_disabled
                            }),
                        )
                        .when(has_archive, |d| {
                            d.on_click(cx.listener(move |this, _, _, _| {
                                this.start_extract_to_picker(has_selection);
                            }))
                        }),
                    )
                    .child(
                        make_tool_btn(
                            "tb-quick-extract",
                            "一键解压",
                            has_archive,
                            false,
                            tool_quick_extract_icon(if has_archive {
                                icon_color
                            } else {
                                icon_disabled
                            }),
                        )
                        .when(has_archive, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                this.start_quick_extract_current(cx);
                            }))
                        }),
                    )
                    .child(
                        make_tool_btn("tb-open", "打开", true, false, tool_open_icon(icon_color))
                            .on_click(cx.listener(|this, _, _, _| {
                                this.prompt_open_archive();
                            })),
                    )
                    .child(
                        make_tool_btn(
                            "tb-encoding",
                            "编码",
                            true,
                            enc_open,
                            tool_encoding_icon(icon_color),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_menu = if this.open_menu == OpenMenu::Encoding {
                                OpenMenu::None
                            } else {
                                OpenMenu::Encoding
                            };
                            cx.notify();
                        })),
                    )
                    .child(
                        make_tool_btn(
                            "tb-settings",
                            "工具设置",
                            true,
                            false,
                            tool_settings_icon(icon_color),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_settings_modal(cx);
                        })),
                    ),
            )
            // Subtle archive format badge on right (clean replacement for 360's shield area)
            .when_some(format_info, |el, (fmt, has_enc, enc)| {
                el.child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .px_2p5()
                        .py_1()
                        .rounded(px(6.))
                        .bg(pal.header_hover)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(pal.accent)
                                .child(fmt),
                        )
                        .child(div().text_xs().text_color(muted_color).child("·"))
                        .child(div().text_xs().text_color(muted_color).child(enc))
                        .when(has_enc, |d| {
                            d.child(Icon::new(IconName::EyeOff).xsmall().text_color(muted_color))
                        }),
                )
            })
    }

    /// Classic 360-Zip navigation row: up/tree/root buttons + white address bar + white search input.
    fn render_address_row(&self, pal: &SkinPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let has_archive = self.archive.is_some();
        let can_up = has_archive && self.current_dir != 0;
        let show_sidebar = self.config.appearance.show_sidebar_tree;
        let hover_bg = pal.header_hover;
        let active_bg = pal.header_active;
        let nav_icon_color = pal.accent;
        let nav_disabled = pal.toolbar_icon_disabled;
        let searching = !self.search_query.trim().is_empty();
        let search_count = self.visible_nodes.len();

        let (archive_name, unpacked_text, breadcrumbs): (String, String, Vec<(u32, String)>) =
            match &self.archive {
                Some(arc) => (
                    arc.path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("压缩包")
                        .to_string(),
                    format_bytes(arc.tree.total_unpacked_bytes()),
                    arc.tree
                        .breadcrumbs(self.current_dir)
                        .into_iter()
                        .map(|(id, name)| (id, name.to_string()))
                        .collect(),
                ),
                None => (String::new(), String::new(), Vec::new()),
            };

        let row_text = pal.row_text;
        let row_muted = pal.row_muted;
        let addr_hover = pal.row_hover;

        h_flex()
            .w_full()
            .h(px(38.))
            .px_2p5()
            .pb_2()
            .gap_1p5()
            .items_center()
            // Left quick nav icons: Up, Sidebar Tree toggle, Root
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("nav-up")
                            .size(px(26.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(can_up, |d| {
                                d.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.go_parent_dir(cx);
                                    }))
                            })
                            .child(Icon::new(IconName::ArrowUp).small().text_color(if can_up {
                                nav_icon_color
                            } else {
                                nav_disabled
                            })),
                    )
                    .child(
                        div()
                            .id("nav-toggle-tree")
                            .size(px(26.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(show_sidebar, |d| d.bg(active_bg))
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.config.appearance.show_sidebar_tree =
                                    !this.config.appearance.show_sidebar_tree;
                                this.persist_config();
                                cx.notify();
                            }))
                            .child(
                                Icon::new(if show_sidebar {
                                    IconName::PanelLeftClose
                                } else {
                                    IconName::PanelLeft
                                })
                                .small()
                                .text_color(nav_icon_color),
                            ),
                    )
                    .child(
                        div()
                            .id("nav-root")
                            .size(px(26.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(can_up, |d| {
                                d.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.enter_dir(0, cx);
                                    }))
                            })
                            .child(
                                Icon::new(IconName::FolderOpen)
                                    .small()
                                    .text_color(if can_up {
                                        nav_icon_color
                                    } else {
                                        nav_disabled
                                    }),
                            ),
                    ),
            )
            // Classic crisp white 360 address bar
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(28.))
                    .px_2()
                    .gap_1p5()
                    .items_center()
                    .rounded(px(3.))
                    .bg(pal.addr_bg)
                    .border_1()
                    .border_color(pal.addr_border)
                    .child(archive_mini_icon())
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_0p5()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(row_text)
                            .map(|el| {
                                if !has_archive {
                                    el.child(
                                        div()
                                            .truncate()
                                            .text_color(row_muted)
                                            .child("点击「打开」或拖入压缩包即可高速浏览"),
                                    )
                                } else if searching {
                                    el.child(
                                        div().truncate().text_color(pal.accent).child(format!(
                                            "搜索「{}」— 找到 {search_count} 项",
                                            self.search_query.trim()
                                        )),
                                    )
                                } else if breadcrumbs.is_empty() {
                                    el.child(div().truncate().child(format!(
                                        "{archive_name} - 解包大小为 {unpacked_text}"
                                    )))
                                } else {
                                    el.child(
                                        div()
                                            .id("addr-root")
                                            .px_1()
                                            .rounded(px(3.))
                                            .cursor_pointer()
                                            .flex_shrink_0()
                                            .hover(move |s| s.bg(addr_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.enter_dir(0, cx);
                                            }))
                                            .child(archive_name),
                                    )
                                    .children(breadcrumbs.into_iter().map(|(cid, cname)| {
                                        h_flex()
                                            .items_center()
                                            .flex_shrink_0()
                                            .child(
                                                div()
                                                    .px_0p5()
                                                    .text_color(row_muted)
                                                    .child("\\"),
                                            )
                                            .child(
                                                div()
                                                    .id(("addr-seg", cid as usize))
                                                    .px_1()
                                                    .rounded(px(3.))
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(addr_hover))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.enter_dir(cid, cx);
                                                    }))
                                                    .child(cname),
                                            )
                                    }))
                                }
                            }),
                    )
                    // Right quick encoding selector trigger inside address bar
                    .when(has_archive, |el| {
                        let cur_short = encoding_short_label(self.encoding_override);
                        el.child(
                            h_flex()
                                .id("addr-enc-trigger")
                                .px_1p5()
                                .h(px(20.))
                                .rounded(px(3.))
                                .items_center()
                                .gap_0p5()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(row_muted)
                                .hover(move |s| s.bg(addr_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_menu = if this.open_menu == OpenMenu::Encoding {
                                        OpenMenu::None
                                    } else {
                                        OpenMenu::Encoding
                                    };
                                    cx.notify();
                                }))
                                .child(cur_short)
                                .child(Icon::new(IconName::ChevronDown).xsmall()),
                        )
                    }),
            )
            // Classic white search box ("搜索包内文件")
            .child(
                div()
                    .w(px(210.))
                    .flex_shrink_0()
                    .rounded(px(3.))
                    .bg(pal.addr_bg)
                    .child(
                        Input::new(&self.search_input)
                            .small()
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).xsmall()),
                    ),
            )
    }

    fn render_welcome(&self, pal: &SkinPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let row_text = pal.row_text;
        let row_muted = pal.row_muted;

        v_flex()
            .flex_1()
            .w_full()
            .bg(pal.list_bg)
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w(px(480.))
                    .p_7()
                    .gap_4()
                    .items_center()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(pal.table_header_border)
                    .bg(pal.sidebar_bg)
                    .child(
                        div()
                            .size(px(52.))
                            .rounded(px(12.))
                            .bg(pal.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(gpui::white())
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child("SA"),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(row_text)
                                    .child("SnapArc — 极速轻量解压缩"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(row_muted)
                                    .child("拖入压缩包立即浏览 · 拖入文件或文件夹立即打包"),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("welcome-open")
                                    .primary()
                                    .small()
                                    .icon(IconName::FolderOpen)
                                    .label("打开压缩包")
                                    .on_click(cx.listener(|this, _, _, _| {
                                        this.prompt_open_archive();
                                    })),
                            )
                            .child(
                                Button::new("welcome-compress")
                                    .outline()
                                    .small()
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
                                    .small()
                                    .icon(IconName::Settings)
                                    .label("右键菜单与设置")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_settings_modal(cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex().gap_1p5().flex_wrap().justify_center().children(
                            [
                                "ZIP 多核",
                                "7z LZMA2",
                                "TAR / GZ / ZST",
                                "RAR5",
                                "GBK 乱码修复",
                            ]
                            .into_iter()
                            .map(|tag| {
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(pal.list_bg)
                                    .border_1()
                                    .border_color(pal.table_header_border)
                                    .text_xs()
                                    .text_color(row_muted)
                                    .child(tag)
                            }),
                        ),
                    ),
            )
    }

    fn render_browser(&self, pal: &SkinPalette, cx: &mut Context<Self>) -> impl IntoElement {
        if self.archive.is_none() {
            return div().flex_1().into_any_element();
        }

        let dark = self.effective_dark_mode(cx);
        let pal_copy = *pal;
        let show_sidebar = self.config.appearance.show_sidebar_tree;
        let sidebar_len = self.sidebar_rows.len();
        let searching = !self.search_query.trim().is_empty();
        // Classic 360-Zip behavior: pin `.. (上级目录)` as row 0 when browsing directories.
        let show_parent_row = !searching;
        let list_len = self.visible_nodes.len() + usize::from(show_parent_row);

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

        let table_header_bg = linear_gradient(
            180.,
            linear_color_stop(pal.table_header_top, 0.),
            linear_color_stop(pal.table_header_bottom, 1.),
        );
        let sep_color = pal.table_header_sep;
        let header_hover = pal.row_hover;

        let entity = cx.entity().clone();
        let entity_sidebar = cx.entity().clone();

        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(pal.list_bg)
            // Optional collapsible directory tree sidebar (hidden by default like 360压缩)
            .when(show_sidebar, |el| {
                el.child(
                    v_flex()
                        .w(px(210.))
                        .h_full()
                        .flex_shrink_0()
                        .border_r_1()
                        .border_color(pal.sidebar_border)
                        .bg(pal.sidebar_bg)
                        .p_1p5()
                        .child(
                            div()
                                .px_2()
                                .pb_1p5()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(pal.row_muted)
                                .child("目录树"),
                        )
                        .child(
                            uniform_list(
                                "sidebar-dir-tree",
                                sidebar_len,
                                move |range, _window, cx| {
                                    let view = entity_sidebar.read(cx);
                                    let p = pal_copy;
                                    range
                                        .filter_map(|ix| view.sidebar_rows.get(ix))
                                        .map(|row| {
                                            let nid = row.node_id;
                                            let is_active = view.current_dir == nid;
                                            let pad_left = px((row.depth as f32) * 14.0 + 4.0);
                                            let has_kids = row.has_child_dirs;
                                            let expanded = row.expanded;
                                            let ent_click = entity_sidebar.clone();
                                            let ent_toggle = entity_sidebar.clone();

                                            h_flex()
                                                .id(("sdir", nid as usize))
                                                .h(px(25.))
                                                .w_full()
                                                .pl(pad_left)
                                                .pr_2()
                                                .gap_1()
                                                .items_center()
                                                .rounded(px(4.))
                                                .cursor_pointer()
                                                .when(is_active, |d| d.bg(p.row_selected))
                                                .hover(move |s| s.bg(p.row_hover))
                                                .on_click(move |_, _, cx| {
                                                    ent_click.update(cx, |this, cx| {
                                                        this.enter_dir(nid, cx);
                                                    });
                                                })
                                                .child(
                                                    div()
                                                        .id(("stog", nid as usize))
                                                        .w(px(14.))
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
                                                                .text_color(p.row_muted),
                                                            )
                                                        }),
                                                )
                                                .child(yellow_folder_icon(&p, 14.))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .truncate()
                                                        .text_xs()
                                                        .text_color(p.row_text)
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
            // Main classic 5-column 360 file table
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    // 5-column table header: 名称 | 压缩前 | 压缩后 | 类型 | 修改日期
                    .child(
                        h_flex()
                            .h(px(27.))
                            .w_full()
                            .items_center()
                            .bg(table_header_bg)
                            .border_b_1()
                            .border_color(pal.table_header_border)
                            .text_xs()
                            .text_color(pal.table_header_text)
                            .child(
                                h_flex()
                                    .id("sort-name")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .px_3()
                                    .gap_1()
                                    .items_center()
                                    .cursor_pointer()
                                    .border_r_1()
                                    .border_color(sep_color)
                                    .hover(move |s| s.bg(header_hover))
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
                                    .id("sort-size")
                                    .w(px(96.))
                                    .h_full()
                                    .px_2p5()
                                    .gap_1()
                                    .items_center()
                                    .justify_end()
                                    .cursor_pointer()
                                    .border_r_1()
                                    .border_color(sep_color)
                                    .hover(move |s| s.bg(header_hover))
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
                                    .child("压缩前")
                                    .when_some(sort_icon(SortField::Size), |d, ic| {
                                        d.child(Icon::new(ic).xsmall())
                                    }),
                            )
                            .child(
                                h_flex()
                                    .id("sort-packed")
                                    .w(px(96.))
                                    .h_full()
                                    .px_2p5()
                                    .gap_1()
                                    .items_center()
                                    .justify_end()
                                    .cursor_pointer()
                                    .border_r_1()
                                    .border_color(sep_color)
                                    .hover(move |s| s.bg(header_hover))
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
                                    .id("sort-type")
                                    .w(px(116.))
                                    .h_full()
                                    .px_2p5()
                                    .gap_1()
                                    .items_center()
                                    .cursor_pointer()
                                    .border_r_1()
                                    .border_color(sep_color)
                                    .hover(move |s| s.bg(header_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let (f, a) = next_sort_field_state(
                                            this.sort_field,
                                            this.sort_asc,
                                            SortField::Extension,
                                        );
                                        this.sort_field = f;
                                        this.sort_asc = a;
                                        this.rebuild_visible_nodes();
                                        cx.notify();
                                    }))
                                    .child("类型")
                                    .when_some(sort_icon(SortField::Extension), |d, ic| {
                                        d.child(Icon::new(ic).xsmall())
                                    }),
                            )
                            .child(
                                h_flex()
                                    .id("sort-mtime")
                                    .w(px(138.))
                                    .h_full()
                                    .px_3()
                                    .gap_1()
                                    .items_center()
                                    .justify_end()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(header_hover))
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
                                    .child("修改日期")
                                    .when_some(sort_icon(SortField::Modified), |d, ic| {
                                        d.child(Icon::new(ic).xsmall())
                                    }),
                            ),
                    )
                    // Virtualized file list or clean empty-state message
                    .map(|el| {
                        if list_len == 0 {
                            el.child(
                                v_flex()
                                    .flex_1()
                                    .items_center()
                                    .justify_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(pal.row_muted)
                                            .child(if searching {
                                                "未找到匹配的文件"
                                            } else {
                                                "此文件夹为空"
                                            }),
                                    ),
                            )
                        } else {
                            el.child(
                                uniform_list(
                                    "archive-file-list",
                                    list_len,
                                    move |range, _window, cx| {
                                        let view = entity.read(cx);
                                        let Some(ref arc) = view.archive else {
                                            return Vec::new();
                                        };
                                        let p = pal_copy;
                                        let is_searching = !view.search_query.trim().is_empty();
                                        let has_parent_row = !is_searching;

                                        range
                                            .filter_map(|ix| {
                                                if has_parent_row && ix == 0 {
                                                    let ent = entity.clone();
                                                    return Some(
                                                        h_flex()
                                                            .id("frow-parent")
                                                            .h(px(26.))
                                                            .w_full()
                                                            .items_center()
                                                            .hover(move |s| s.bg(p.row_hover))
                                                            .on_click(move |ev, _, cx| {
                                                                ent.update(cx, |this, cx| {
                                                                    this.open_menu = OpenMenu::None;
                                                                    if ev.click_count() >= 2 {
                                                                        this.go_parent_dir(cx);
                                                                    } else {
                                                                        this.selected_nodes.clear();
                                                                        cx.notify();
                                                                    }
                                                                });
                                                            })
                                                            .child(
                                                                h_flex()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .px_3()
                                                                    .gap_2()
                                                                    .items_center()
                                                                    .child(yellow_folder_icon(&p, 16.))
                                                                    .child(
                                                                        div()
                                                                            .flex_1()
                                                                            .truncate()
                                                                            .text_xs()
                                                                            .text_color(p.row_text)
                                                                            .child(".. (上级目录)"),
                                                                    ),
                                                            )
                                                            .child(div().w(px(96.)).px_2p5())
                                                            .child(div().w(px(96.)).px_2p5())
                                                            .child(
                                                                div()
                                                                    .w(px(116.))
                                                                    .px_2p5()
                                                                    .text_xs()
                                                                    .text_color(p.row_muted)
                                                                    .child("文件夹"),
                                                            )
                                                            .child(div().w(px(138.)).px_3())
                                                            .into_any_element(),
                                                    );
                                                }

                                                let node_ix =
                                                    ix - usize::from(has_parent_row);
                                                let nid = *view.visible_nodes.get(node_ix)?;
                                                let node = *arc.tree.node(nid);
                                                let is_dir = node.is_dir();
                                                let is_enc = node.is_encrypted();
                                                let selected = view.selected_nodes.contains(&nid);
                                                let raw_name = arc.tree.name(nid);
                                                let display_name = if is_searching {
                                                    arc.tree.full_path(nid)
                                                } else {
                                                    raw_name.to_string()
                                                };
                                                let type_text = file_type_label(raw_name, is_dir);
                                                let size_text = if is_dir && node.unpacked_size == 0
                                                {
                                                    String::new()
                                                } else {
                                                    format_bytes(node.unpacked_size)
                                                };
                                                let packed_text = if is_dir && node.packed_size == 0
                                                {
                                                    String::new()
                                                } else {
                                                    format_bytes(node.packed_size)
                                                };
                                                let time_text = if node.modified_unix <= 0 {
                                                    String::new()
                                                } else {
                                                    format_unix_timestamp(node.modified_unix)
                                                };
                                                let ent = entity.clone();
                                                let ent_ctx = entity.clone();

                                                Some(
                                                    h_flex()
                                                        .id(("frow", nid as usize))
                                                        .h(px(26.))
                                                        .w_full()
                                                        .items_center()
                                                        .when(selected, |d| {
                                                            d.bg(p.row_selected)
                                                                .border_1()
                                                                .border_color(p.row_selected_border)
                                                        })
                                                        .when(!selected, |d| {
                                                            d.hover(move |s| s.bg(p.row_hover))
                                                        })
                                                        .on_mouse_down(
                                                            MouseButton::Right,
                                                            move |ev, _window, cx| {
                                                                cx.stop_propagation();
                                                                ent_ctx.update(cx, |this, cx| {
                                                                    this.open_menu = OpenMenu::None;
                                                                    if !this
                                                                        .selected_nodes
                                                                        .contains(&nid)
                                                                    {
                                                                        this.selected_nodes.clear();
                                                                        this.selected_nodes
                                                                            .insert(nid);
                                                                        this.selection_anchor =
                                                                            Some(nid);
                                                                    }
                                                                    this.context_menu =
                                                                        Some((ev.position, nid));
                                                                    cx.notify();
                                                                });
                                                            },
                                                        )
                                                        .on_click(move |ev, window, cx| {
                                                            ent.update(cx, |this, cx| {
                                                                this.open_menu = OpenMenu::None;
                                                                this.context_menu = None;
                                                                this.focus_handle.focus(window, cx);
                                                                if ev.click_count() >= 2 {
                                                                    this.preview_single_node(
                                                                        nid, cx,
                                                                    );
                                                                } else {
                                                                    this.select_node_with_modifiers(
                                                                        nid,
                                                                        ev.modifiers(),
                                                                        cx,
                                                                    );
                                                                }
                                                            });
                                                        })
                                                        .child(
                                                            h_flex()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .px_3()
                                                                .gap_2()
                                                                .items_center()
                                                                .child(if is_dir {
                                                                    yellow_folder_icon(&p, 16.)
                                                                        .into_any_element()
                                                                } else {
                                                                    file_type_icon(raw_name, dark)
                                                                        .into_any_element()
                                                                })
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .truncate()
                                                                        .text_xs()
                                                                        .text_color(p.row_text)
                                                                        .child(display_name),
                                                                )
                                                                .when(is_enc, |d| {
                                                                    d.child(
                                                                        Icon::new(IconName::EyeOff)
                                                                            .xsmall()
                                                                            .text_color(
                                                                                p.row_muted,
                                                                            ),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .w(px(96.))
                                                                .px_2p5()
                                                                .text_right()
                                                                .text_xs()
                                                                .text_color(p.row_muted)
                                                                .child(size_text),
                                                        )
                                                        .child(
                                                            div()
                                                                .w(px(96.))
                                                                .px_2p5()
                                                                .text_right()
                                                                .text_xs()
                                                                .text_color(p.row_muted)
                                                                .child(packed_text),
                                                        )
                                                        .child(
                                                            div()
                                                                .w(px(116.))
                                                                .px_2p5()
                                                                .truncate()
                                                                .text_xs()
                                                                .text_color(p.row_muted)
                                                                .child(type_text),
                                                        )
                                                        .child(
                                                            div()
                                                                .w(px(138.))
                                                                .px_3()
                                                                .text_right()
                                                                .text_xs()
                                                                .text_color(p.row_muted)
                                                                .child(time_text),
                                                        )
                                                        .into_any_element(),
                                                )
                                            })
                                            .collect()
                                    },
                                )
                                .flex_1()
                                .track_scroll(&self.list_scroll),
                            )
                        }
                    }),
            )
            .into_any_element()
    }

    /// Clean 360-Zip bottom status bar: `大小: 94.1 MB  共 240 个文件 和 39 个文件夹  压缩率 41.4%`.
    fn render_status_bar(&self, pal: &SkinPalette) -> impl IntoElement {
        let status_text = match &self.archive {
            Some(arc) => {
                let ratio = if arc.tree.total_unpacked_bytes() > 0 {
                    (arc.file_size as f64 / arc.tree.total_unpacked_bytes() as f64) * 100.0
                } else {
                    100.0
                };
                let mut text = format!(
                    "大小: {}   共 {} 个文件 和 {} 个文件夹   压缩率 {:.1}%",
                    format_bytes(arc.file_size),
                    arc.tree.total_files(),
                    arc.tree.total_dirs(),
                    ratio,
                );
                if !self.selected_nodes.is_empty() {
                    text.push_str(&format!("   已选 {} 项", self.selected_nodes.len()));
                }
                text
            }
            None => "就绪 · 支持 ZIP / 7z / TAR / GZ / ZST / RAR5".to_string(),
        };

        h_flex()
            .h(px(26.))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(pal.status_border)
            .bg(pal.status_bg)
            .text_xs()
            .text_color(pal.status_text)
            .child(status_text)
    }

    /// Dropdown menus triggered from top header (`文件`, `操作`, `编码`).
    fn render_open_menu(&self, pal: &SkinPalette, cx: &mut Context<Self>) -> AnyElement {
        if self.open_menu == OpenMenu::None {
            return div().into_any_element();
        }
        let has_archive = self.archive.is_some();
        let has_selection = !self.selected_nodes.is_empty();
        let menu_hover = pal.menu_hover;
        let text_color = pal.row_text;
        let muted = pal.row_muted;

        let menu_item = |id: &'static str, label: &'static str, enabled: bool| {
            h_flex()
                .id(id)
                .w_full()
                .h(px(28.))
                .px_3()
                .items_center()
                .justify_between()
                .rounded(px(4.))
                .text_xs()
                .text_color(if enabled { text_color } else { muted })
                .when(enabled, |d| {
                    d.cursor_pointer().hover(move |s| s.bg(menu_hover))
                })
                .child(label)
        };

        let panel = match self.open_menu {
            OpenMenu::None => return div().into_any_element(),
            OpenMenu::File => v_flex()
                .id("popup-file")
                .absolute()
                .top(px(30.))
                .right(px(220.))
                .w(px(164.))
                .p_1()
                .rounded(px(6.))
                .bg(pal.menu_bg)
                .border_1()
                .border_color(pal.menu_border)
                .shadow_md()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    menu_item("mi-open", "打开压缩包...", true).on_click(cx.listener(
                        |this, _, _, _| {
                            this.prompt_open_archive();
                        },
                    )),
                )
                .child(
                    menu_item("mi-new", "新建压缩包...", true).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.open_menu = OpenMenu::None;
                            this.active_modal = ActiveModal::Compress;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    menu_item("mi-close-arc", "关闭当前压缩包", has_archive).when(
                        has_archive,
                        |d| {
                            d.on_click(cx.listener(|this, _, window, cx| {
                                this.close_current_archive(window, cx);
                            }))
                        },
                    ),
                )
                .child(div().my_1().h(px(1.)).bg(pal.menu_border))
                .child(menu_item("mi-quit", "退出", true).on_click(cx.listener(
                    |_, _, window, _| {
                        window.remove_window();
                    },
                ))),
            OpenMenu::Action => v_flex()
                .id("popup-action")
                .absolute()
                .top(px(30.))
                .right(px(172.))
                .w(px(176.))
                .p_1()
                .rounded(px(6.))
                .bg(pal.menu_bg)
                .border_1()
                .border_color(pal.menu_border)
                .shadow_md()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    menu_item("ma-quick", "一键解压到当前目录", has_archive).when(
                        has_archive,
                        |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                this.start_quick_extract_current(cx);
                            }))
                        },
                    ),
                )
                .child(
                    menu_item("ma-extract-to", "解压到指定文件夹...", has_archive).when(
                        has_archive,
                        |d| {
                            d.on_click(cx.listener(|this, _, _, _| {
                                this.start_extract_to_picker(false);
                            }))
                        },
                    ),
                )
                .child(
                    menu_item("ma-extract-sel", "解压选中项到...", has_selection).when(
                        has_selection,
                        |d| {
                            d.on_click(cx.listener(|this, _, _, _| {
                                this.start_extract_to_picker(true);
                            }))
                        },
                    ),
                )
                .child(div().my_1().h(px(1.)).bg(pal.menu_border))
                .child(
                    menu_item("ma-select-all", "全选当前目录", has_archive).when(
                        has_archive,
                        |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                this.open_menu = OpenMenu::None;
                                this.selected_nodes = this.visible_nodes.iter().copied().collect();
                                cx.notify();
                            }))
                        },
                    ),
                )
                .child(
                    menu_item("ma-tree", "显示/隐藏左侧目录树", true).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.open_menu = OpenMenu::None;
                            this.config.appearance.show_sidebar_tree =
                                !this.config.appearance.show_sidebar_tree;
                            this.persist_config();
                            cx.notify();
                        },
                    )),
                ),
            OpenMenu::Encoding => v_flex()
                .id("popup-encoding")
                .absolute()
                .top(px(102.))
                .left(px(286.))
                .w(px(196.))
                .p_1()
                .rounded(px(6.))
                .bg(pal.menu_bg)
                .border_1()
                .border_color(pal.menu_border)
                .shadow_md()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(ALL_ENCODINGS.into_iter().map(|enc| {
                    let active = self.encoding_override == enc;
                    h_flex()
                        .id(("menc", enc as usize))
                        .w_full()
                        .h(px(28.))
                        .px_2p5()
                        .items_center()
                        .justify_between()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(if active { pal.accent } else { text_color })
                        .hover(move |s| s.bg(menu_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_encoding(enc, cx);
                        }))
                        .child(encoding_label(enc))
                        .when(active, |d| {
                            d.child(Icon::new(IconName::Check).xsmall().text_color(pal.accent))
                        })
                })),
        };

        // Transparent backdrop to dismiss menu on outside click
        div()
            .id("menu-dismiss-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.open_menu = OpenMenu::None;
                    cx.notify();
                }),
            )
            .child(panel)
            .into_any_element()
    }

    /// Right-click context menu for archive file/folder rows.
    fn render_context_menu(
        &self,
        pal: &SkinPalette,
        pos: Point<Pixels>,
        target_nid: u32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(ref arc) = self.archive else {
            return div().into_any_element();
        };
        let is_dir = arc.tree.node(target_nid).is_dir();
        let rel_path = arc.tree.full_path(target_nid);
        let sel_count = self.selected_nodes.len();
        let menu_hover = pal.menu_hover;
        let text_color = pal.row_text;

        let vp = window.viewport_size();
        let menu_w = px(184.);
        let menu_h = px(190.);
        let x = pos.x.min((vp.width - menu_w - px(8.)).max(px(4.)));
        let y = pos.y.min((vp.height - menu_h - px(8.)).max(px(4.)));

        let item = |id: &'static str, label: String| {
            h_flex()
                .id(id)
                .w_full()
                .h(px(28.))
                .px_3()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_xs()
                .text_color(text_color)
                .hover(move |s| s.bg(menu_hover))
                .child(label)
        };

        div()
            .id("ctx-menu-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .id("ctx-menu-panel")
                    .absolute()
                    .left(x)
                    .top(y)
                    .w(menu_w)
                    .p_1()
                    .rounded(px(6.))
                    .bg(pal.menu_bg)
                    .border_1()
                    .border_color(pal.menu_border)
                    .shadow_md()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(sel_count <= 1, |el| {
                        el.child(
                            item(
                                "ctx-open",
                                if is_dir {
                                    "打开文件夹".to_string()
                                } else {
                                    "预览 / 默认程序打开".to_string()
                                },
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.preview_single_node(target_nid, cx);
                                },
                            )),
                        )
                    })
                    .child(
                        item(
                            "ctx-extract-sel",
                            if sel_count > 1 {
                                format!("解压选中的 {sel_count} 项到...")
                            } else {
                                "解压选中项到...".to_string()
                            },
                        )
                        .on_click(cx.listener(|this, _, _, _| {
                            this.context_menu = None;
                            this.start_extract_to_picker(true);
                        })),
                    )
                    .child(
                        item("ctx-quick-all", "一键解压整个压缩包".to_string()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.context_menu = None;
                                this.start_quick_extract_current(cx);
                            }),
                        ),
                    )
                    .child(div().my_1().h(px(1.)).bg(pal.menu_border))
                    .child(
                        item("ctx-copy-path", "复制包内路径".to_string()).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.context_menu = None;
                                cx.write_to_clipboard(ClipboardItem::new_string(rel_path.clone()));
                                this.show_toast("已复制包内路径到剪贴板".to_string(), false, cx);
                            },
                        )),
                    )
                    .child(
                        item("ctx-select-all", "全选 (Ctrl+A)".to_string()).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.context_menu = None;
                                this.selected_nodes = this.visible_nodes.iter().copied().collect();
                                cx.notify();
                            },
                        )),
                    ),
            )
            .into_any_element()
    }

    /// Lightweight floating toast notification (bottom-right, auto-dismisses without layout shift).
    fn render_floating_toast(
        &self,
        pal: &SkinPalette,
        msg: String,
        is_err: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let accent = if is_err {
            rgb(0xDC2626).into()
        } else {
            pal.accent
        };

        h_flex()
            .id("floating-toast")
            .absolute()
            .bottom(px(36.))
            .right(px(14.))
            .max_w(px(420.))
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .rounded(px(6.))
            .bg(pal.menu_bg)
            .border_1()
            .border_color(if is_err { accent } else { pal.menu_border })
            .shadow_md()
            .child(
                Icon::new(if is_err {
                    IconName::TriangleAlert
                } else {
                    IconName::CircleCheck
                })
                .small()
                .text_color(accent),
            )
            .child(div().flex_1().text_xs().text_color(pal.row_text).child(msg))
            .child(
                Button::new("dismiss-toast")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toast = None;
                        cx.notify();
                    })),
            )
    }
}

impl Drop for SnapArcView {
    fn drop(&mut self) {
        for dir in &self.preview_temp_dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn find_first_file_recursive(dir: &std::path::Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            return Some(p);
        }
        if p.is_dir()
            && let Some(found) = find_first_file_recursive(&p)
        {
            return Some(found);
        }
    }
    None
}

impl Render for SnapArcView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let desired_title = match &self.archive {
            Some(arc) => {
                let name = arc
                    .path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("压缩包");
                format!("{name} - SnapArc")
            }
            None => "SnapArc".to_string(),
        };
        if self.last_window_title != desired_title {
            window.set_window_title(&desired_title);
            self.last_window_title = desired_title;
        }

        if !self.rounded_corners_applied {
            self.rounded_corners_applied = theme_dwm::apply_current_thread_rounded_corners(8);
        }

        let dark = self.effective_dark_mode(cx);
        let pal = SkinPalette::for_mode(dark);
        let is_maximized = window.is_maximized();

        v_flex()
            .id("snaparc-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(pal.list_bg)
            .text_color(pal.row_text)
            .when(!is_maximized, |d| {
                d.rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(pal.window_border)
            })
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_key_down(ev, window, cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.handle_external_drop(paths, cx);
            }))
            .child(self.render_header(&pal, window, cx))
            .child(if self.archive.is_some() {
                self.render_browser(&pal, cx).into_any_element()
            } else {
                self.render_welcome(&pal, cx).into_any_element()
            })
            .when(self.config.appearance.show_status_bar, |el| {
                el.child(self.render_status_bar(&pal))
            })
            .when_some(self.toast.clone(), |el, (msg, is_err)| {
                el.child(self.render_floating_toast(&pal, msg, is_err, cx))
            })
            .when(self.open_menu != OpenMenu::None, |el| {
                el.child(self.render_open_menu(&pal, cx))
            })
            .when_some(self.context_menu, |el, (pos, nid)| {
                el.child(self.render_context_menu(&pal, pos, nid, window, cx))
            })
            .when_some(self.active_task.clone(), |el, task| {
                el.child(self.render_progress_overlay(task, cx))
            })
            .when(self.active_modal != ActiveModal::None, |el| {
                el.child(self.render_active_modal(cx))
            })
    }
}

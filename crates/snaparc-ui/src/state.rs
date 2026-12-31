use crossbeam_channel::Sender;
use snaparc_core::{
    AppConfig, ArchiveFormat, CancelToken, CompressionLevel, EncodingOverride, OpenedArchive,
    ProgressEvent, SortField, TaskCallbacks, ThemeMode, VirtualTree,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// Flattened row for the left collapsible directory tree sidebar.
#[derive(Debug, Clone)]
pub struct SidebarDirRow {
    pub node_id: u32,
    pub depth: usize,
    pub name: String,
    pub has_child_dirs: bool,
    pub expanded: bool,
}

/// Active modal dialog overlay in the main window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveModal {
    None,
    Settings,
    Compress,
    ExtractTo,
    About,
    ConfirmLeaveArchive(PathBuf),
    Password {
        archive_path: PathBuf,
        retry: bool,
        for_extract: bool,
    },
}

/// Entry shown when browsing a local filesystem directory or Windows drive list.
#[derive(Debug, Clone)]
pub struct LocalEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_archive: bool,
    pub size: u64,
    pub modified_unix: i64,
}

/// Result returned from a dedicated STA Win32 file/folder picker thread.
pub enum FileDialogResult {
    OpenArchive(Option<PathBuf>),
    ExtractBrowseDest(Option<PathBuf>),
    SaveCompress(Option<PathBuf>),
    AddCompressFiles(Vec<PathBuf>),
    AddCompressFolder(Option<PathBuf>),
}

/// Background worker status updates streamed into the Win32 UI thread.
pub enum BgMessage {
    Opened(Box<OpenedArchive>),
    NeedPassword {
        archive_path: PathBuf,
        retry: bool,
    },
    Progress(ProgressEvent),
    TaskSuccess {
        toast: String,
        highlight_path: Option<PathBuf>,
        open_folder: bool,
        trash_volumes: Vec<PathBuf>,
    },
    PreviewReady {
        temp_dir: PathBuf,
        target_file: PathBuf,
    },
    DialogClosed(FileDialogResult),
    Toast {
        msg: String,
        is_err: bool,
    },
    Error(String),
}

/// Event-driven sender that pushes to the channel and posts a Win32 wakeup message (0% idle CPU).
#[derive(Clone)]
pub struct BgSender {
    tx: Sender<BgMessage>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl BgSender {
    pub fn new(tx: Sender<BgMessage>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            tx,
            wake: Arc::new(wake),
        }
    }

    pub fn send(&self, msg: BgMessage) {
        let _ = self.tx.send(msg);
        (self.wake)();
    }
}

/// In-window task progress overlay state.
#[derive(Debug, Clone)]
pub struct ActiveTask {
    pub title: String,
    pub cancel: CancelToken,
    pub fraction: f32,
    pub current_item: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
}

/// State for the Create New Archive modal.
#[derive(Debug, Clone)]
pub struct CompressModalState {
    pub inputs: Vec<PathBuf>,
    pub format: ArchiveFormat,
    pub level: CompressionLevel,
    pub use_password: bool,
}

impl Default for CompressModalState {
    fn default() -> Self {
        Self {
            inputs: Vec::new(),
            format: ArchiveFormat::Zip,
            level: CompressionLevel::Normal,
            use_password: false,
        }
    }
}

/// State for the Extract-To (`解压文件`) dialog.
#[derive(Debug, Clone, Default)]
pub struct ExtractModalState {
    pub archive_path: PathBuf,
    pub archive_stem: String,
    pub archive_unpacked_bytes: u64,
    pub selected_only: bool,
    pub dest_path: String,
    pub free_space_bytes: Option<u64>,
    pub open_folder_after: bool,
    pub smart_unwrap: bool,
    pub move_to_trash: bool,
    pub create_subfolder: bool,
    pub auto_rename: bool,
    pub run_in_background: bool,
}

/// Bridges `TaskCallbacks` from background engine threads into the Win32 UI thread.
pub struct UiProgressBridge {
    pub tx: BgSender,
}

impl TaskCallbacks for UiProgressBridge {
    fn on_progress(&self, event: ProgressEvent) {
        self.tx.send(BgMessage::Progress(event));
    }
}

/// Pure application state owned by the main window (decoupled from Win32/D2D handles).
pub struct AppState {
    pub config: AppConfig,
    pub archive: Option<OpenedArchive>,
    pub archive_password: Option<String>,
    pub encoding_override: EncodingOverride,
    pub current_dir: u32,
    pub visible_nodes: Vec<u32>,
    pub selected_nodes: HashSet<u32>,
    pub selection_anchor: Option<u32>,
    /// When `archive` is `None` and this is `Some`, we are browsing a local filesystem directory
    /// (or drive list when path is empty, e.g., after leaving an archive's root).
    pub local_dir: Option<PathBuf>,
    pub local_entries: Vec<LocalEntry>,
    pub selected_local: HashSet<usize>,
    pub local_anchor: Option<usize>,
    pub sidebar_rows: Vec<SidebarDirRow>,
    pub expanded_dirs: HashSet<u32>,
    pub sort_field: SortField,
    pub sort_asc: bool,
    pub search_query: String,
    pub list_scroll_y: f32,
    pub sidebar_scroll_y: f32,
    pub active_modal: ActiveModal,
    pub compress_state: CompressModalState,
    pub extract_state: ExtractModalState,
    pub active_task: Option<ActiveTask>,
    pub toast: Option<(String, bool)>,
    pub file_dialog_open: bool,
    pub context_menu_registered: bool,
    pub file_assoc_registered: bool,
    pub system_dark_mode: bool,
    pub preview_temp_dirs: Vec<PathBuf>,
}

impl AppState {
    pub fn new(
        config: AppConfig,
        system_dark_mode: bool,
        context_menu_registered: bool,
        file_assoc_registered: bool,
    ) -> Self {
        let encoding_override =
            EncodingOverride::from_config_str(&config.quick_extract.default_encoding);
        let mut expanded_dirs = HashSet::new();
        expanded_dirs.insert(0);
        Self {
            config,
            archive: None,
            archive_password: None,
            encoding_override,
            current_dir: 0,
            visible_nodes: Vec::new(),
            selected_nodes: HashSet::new(),
            selection_anchor: None,
            local_dir: None,
            local_entries: Vec::new(),
            selected_local: HashSet::new(),
            local_anchor: None,
            sidebar_rows: Vec::new(),
            expanded_dirs,
            sort_field: SortField::Name,
            sort_asc: true,
            search_query: String::new(),
            list_scroll_y: 0.0,
            sidebar_scroll_y: 0.0,
            active_modal: ActiveModal::None,
            compress_state: CompressModalState::default(),
            extract_state: ExtractModalState::default(),
            active_task: None,
            toast: None,
            file_dialog_open: false,
            context_menu_registered,
            file_assoc_registered,
            system_dark_mode,
            preview_temp_dirs: Vec::new(),
        }
    }

    pub fn effective_dark_mode(&self) -> bool {
        match self.config.appearance.theme {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => self.system_dark_mode,
        }
    }

    pub fn window_title(&self) -> String {
        if let Some(ref arc) = self.archive {
            let name = arc
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("压缩包");
            format!("{name} - SnapArc")
        } else if let Some(ref dir) = self.local_dir {
            if dir.as_os_str().is_empty() {
                "此电脑 - SnapArc".to_string()
            } else {
                let name = dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| dir.display().to_string());
                format!("{name} - SnapArc")
            }
        } else {
            "SnapArc".to_string()
        }
    }

    /// Enter local filesystem folder browsing mode (used when leaving archive root or navigating local dirs).
    pub fn open_local_dir(&mut self, dir: PathBuf) {
        self.archive = None;
        self.archive_password = None;
        self.current_dir = 0;
        self.visible_nodes.clear();
        self.selected_nodes.clear();
        self.selection_anchor = None;
        self.sidebar_rows.clear();
        self.expanded_dirs.clear();
        self.expanded_dirs.insert(0);
        self.local_dir = Some(dir);
        self.selected_local.clear();
        self.local_anchor = None;
        self.list_scroll_y = 0.0;
        self.active_modal = ActiveModal::None;
        self.rebuild_local_entries();
    }

    pub fn rebuild_local_entries(&mut self) {
        let Some(ref dir) = self.local_dir else {
            self.local_entries.clear();
            return;
        };
        let q = self.search_query.trim().to_lowercase();
        let mut items = Vec::new();

        if dir.as_os_str().is_empty() {
            // Virtual "此电脑" drive list (A:\ .. Z:\)
            for letter in b'A'..=b'Z' {
                let root = PathBuf::from(format!("{}:\\", letter as char));
                if root.exists() {
                    let name = format!("本地磁盘 ({}:)", letter as char);
                    if q.is_empty() || name.to_lowercase().contains(&q) {
                        items.push(LocalEntry {
                            path: root,
                            name,
                            is_dir: true,
                            is_archive: false,
                            size: 0,
                            modified_unix: 0,
                        });
                    }
                }
            }
        } else if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if !q.is_empty() && !name.to_lowercase().contains(&q) {
                    continue;
                }
                let meta = entry.metadata().ok();
                let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
                let size = if is_dir {
                    0
                } else {
                    meta.as_ref().map_or(0, |m| m.len())
                };
                let modified_unix = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64);
                let is_archive = !is_dir && ArchiveFormat::detect_from_extension(&path).is_some();
                items.push(LocalEntry {
                    path,
                    name,
                    is_dir,
                    is_archive,
                    size,
                    modified_unix,
                });
            }
        }

        let field = self.sort_field;
        let asc = self.sort_asc;
        items.sort_unstable_by(|a, b| {
            match (a.is_dir, b.is_dir) {
                (true, false) => return std::cmp::Ordering::Less,
                (false, true) => return std::cmp::Ordering::Greater,
                _ => {}
            }
            let ord = match field {
                SortField::Name => a
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase()),
                SortField::Size | SortField::PackedSize => a.size.cmp(&b.size),
                SortField::Modified => a.modified_unix.cmp(&b.modified_unix),
                SortField::Extension => {
                    let ea = file_extension_lower(&a.name);
                    let eb = file_extension_lower(&b.name);
                    ea.cmp(&eb).then_with(|| {
                        a.name
                            .to_ascii_lowercase()
                            .cmp(&b.name.to_ascii_lowercase())
                    })
                }
            };
            if asc { ord } else { ord.reverse() }
        });
        self.local_entries = items;
    }

    pub fn select_local(&mut self, ix: usize, ctrl: bool, shift: bool) {
        if ix >= self.local_entries.len() {
            return;
        }
        if shift && let Some(anchor) = self.local_anchor {
            let (lo, hi) = if anchor <= ix {
                (anchor, ix)
            } else {
                (ix, anchor)
            };
            if !ctrl {
                self.selected_local.clear();
            }
            for i in lo..=hi.min(self.local_entries.len().saturating_sub(1)) {
                self.selected_local.insert(i);
            }
        } else if ctrl {
            if !self.selected_local.remove(&ix) {
                self.selected_local.insert(ix);
            }
            self.local_anchor = Some(ix);
        } else {
            self.selected_local.clear();
            self.selected_local.insert(ix);
            self.local_anchor = Some(ix);
        }
    }

    /// Navigate up from current local directory to its parent (or drive list if at drive root).
    pub fn go_parent_local_dir(&mut self) -> bool {
        let Some(ref dir) = self.local_dir else {
            return false;
        };
        if dir.as_os_str().is_empty() {
            return false;
        }
        let next = match dir.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::new(),
        };
        self.open_local_dir(next);
        true
    }

    /// Return the first selected local archive path (when browsing a local folder).
    pub fn selected_local_archive(&self) -> Option<PathBuf> {
        let mut indices: Vec<usize> = self.selected_local.iter().copied().collect();
        indices.sort_unstable();
        indices
            .into_iter()
            .filter_map(|ix| self.local_entries.get(ix))
            .find(|e| e.is_archive)
            .map(|e| e.path.clone())
    }

    /// Return all selected local file/folder paths (for "添加" compression directly from local browser).
    pub fn selected_local_paths(&self) -> Vec<PathBuf> {
        let mut indices: Vec<usize> = self.selected_local.iter().copied().collect();
        indices.sort_unstable();
        indices
            .into_iter()
            .filter_map(|ix| self.local_entries.get(ix).map(|e| e.path.clone()))
            .collect()
    }

    pub fn persist_config(&self) {
        let _ = self.config.save_default();
    }

    pub fn rebuild_sidebar(&mut self) {
        if let Some(ref arc) = self.archive {
            self.sidebar_rows = build_sidebar_rows(&arc.tree, &self.expanded_dirs);
        } else {
            self.sidebar_rows.clear();
        }
    }

    pub fn rebuild_visible_nodes(&mut self) {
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
                        let ea = file_extension_lower(arc.tree.name(a));
                        let eb = file_extension_lower(arc.tree.name(b));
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

    pub fn enter_dir(&mut self, dir_id: u32) {
        let Some(ref arc) = self.archive else {
            return;
        };
        self.current_dir = dir_id;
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
        self.list_scroll_y = 0.0;
        self.rebuild_sidebar();
        self.rebuild_visible_nodes();
    }

    pub fn go_parent_dir(&mut self) -> bool {
        let Some(ref arc) = self.archive else {
            return false;
        };
        if self.current_dir == 0 {
            return false;
        }
        let p = arc.tree.node(self.current_dir).parent;
        self.current_dir = if p == snaparc_core::NO_NODE { 0 } else { p };
        self.selected_nodes.clear();
        self.selection_anchor = None;
        self.list_scroll_y = 0.0;
        self.rebuild_visible_nodes();
        true
    }

    pub fn select_node(&mut self, nid: u32, ctrl: bool, shift: bool) {
        if shift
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
            if !ctrl {
                self.selected_nodes.clear();
            }
            for &id in &self.visible_nodes[lo..=hi] {
                self.selected_nodes.insert(id);
            }
        } else if ctrl {
            if !self.selected_nodes.remove(&nid) {
                self.selected_nodes.insert(nid);
            }
            self.selection_anchor = Some(nid);
        } else {
            self.selected_nodes.clear();
            self.selected_nodes.insert(nid);
            self.selection_anchor = Some(nid);
        }
    }
}

/// Build the flattened directory list for the left sidebar from expanded folder IDs.
pub fn build_sidebar_rows(tree: &VirtualTree, expanded_dirs: &HashSet<u32>) -> Vec<SidebarDirRow> {
    let mut rows = Vec::new();
    let root_has_dirs = tree.children(0).any(|c| tree.node(c).is_dir());
    rows.push(SidebarDirRow {
        node_id: 0,
        depth: 0,
        name: "全部文件".to_string(),
        has_child_dirs: root_has_dirs,
        expanded: true,
    });
    collect_dir_rows(tree, 0, 1, expanded_dirs, &mut rows, 4000);
    rows
}

fn collect_dir_rows(
    tree: &VirtualTree,
    parent: u32,
    depth: usize,
    expanded_dirs: &HashSet<u32>,
    out: &mut Vec<SidebarDirRow>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    let mut dirs: Vec<u32> = tree
        .children(parent)
        .filter(|&c| tree.node(c).is_dir())
        .collect();
    dirs.sort_unstable_by(|&a, &b| {
        tree.name(a)
            .to_ascii_lowercase()
            .cmp(&tree.name(b).to_ascii_lowercase())
    });

    for dir_id in dirs {
        if out.len() >= limit {
            break;
        }
        let has_child_dirs = tree.children(dir_id).any(|c| tree.node(c).is_dir());
        let expanded = expanded_dirs.contains(&dir_id);
        out.push(SidebarDirRow {
            node_id: dir_id,
            depth,
            name: tree.name(dir_id).to_string(),
            has_child_dirs,
            expanded,
        });
        if expanded && has_child_dirs {
            collect_dir_rows(tree, dir_id, depth + 1, expanded_dirs, out, limit);
        }
    }
}

pub fn format_unix_timestamp(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(ts) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute()
    )
}

pub fn encoding_label(mode: EncodingOverride) -> &'static str {
    match mode {
        EncodingOverride::Auto => "自动检测",
        EncodingOverride::Gb18030 => "GB18030 (简体中文)",
        EncodingOverride::Utf8 => "UTF-8",
        EncodingOverride::ShiftJis => "Shift-JIS (日文)",
        EncodingOverride::Big5 => "Big5 (繁体中文)",
        EncodingOverride::EucKr => "EUC-KR (韩文)",
        EncodingOverride::Windows1252 => "CP1252 (西欧)",
    }
}

pub fn encoding_short_label(mode: EncodingOverride) -> &'static str {
    match mode {
        EncodingOverride::Auto => "自动",
        EncodingOverride::Gb18030 => "GB18030",
        EncodingOverride::Utf8 => "UTF-8",
        EncodingOverride::ShiftJis => "Shift-JIS",
        EncodingOverride::Big5 => "Big5",
        EncodingOverride::EucKr => "EUC-KR",
        EncodingOverride::Windows1252 => "CP1252",
    }
}

pub const ALL_ENCODINGS: [EncodingOverride; 7] = [
    EncodingOverride::Auto,
    EncodingOverride::Utf8,
    EncodingOverride::Gb18030,
    EncodingOverride::ShiftJis,
    EncodingOverride::Big5,
    EncodingOverride::EucKr,
    EncodingOverride::Windows1252,
];

pub fn next_sort_field_state(
    current: SortField,
    current_asc: bool,
    clicked: SortField,
) -> (SortField, bool) {
    if current == clicked {
        (clicked, !current_asc)
    } else {
        (clicked, true)
    }
}

/// Visual icon category for coloring file-row document icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileIconKind {
    Archive,
    Executable,
    Library,
    Image,
    Media,
    Pdf,
    Word,
    Excel,
    PowerPoint,
    Code,
    Generic,
}

pub fn file_icon_kind(name: &str) -> FileIconKind {
    match file_extension_lower(name).as_str() {
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "zst" | "xz" => FileIconKind::Archive,
        "exe" | "msi" | "bat" | "cmd" | "ps1" => FileIconKind::Executable,
        "dll" | "sys" | "so" | "dylib" => FileIconKind::Library,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" => FileIconKind::Image,
        "mp4" | "mkv" | "avi" | "mov" | "mp3" | "wav" | "flac" => FileIconKind::Media,
        "pdf" => FileIconKind::Pdf,
        "doc" | "docx" => FileIconKind::Word,
        "xls" | "xlsx" | "csv" => FileIconKind::Excel,
        "ppt" | "pptx" => FileIconKind::PowerPoint,
        "rs" | "js" | "ts" | "tsx" | "py" | "go" | "c" | "cpp" | "h" | "qml" | "json" | "toml"
        | "yaml" | "yml" | "xml" | "html" | "css" => FileIconKind::Code,
        _ => FileIconKind::Generic,
    }
}

/// Localized Windows Explorer-style file type column label.
pub fn file_type_label(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "文件夹".to_string();
    }
    let ext = file_extension_lower(name);
    if ext.is_empty() {
        return "文件".to_string();
    }
    match ext.as_str() {
        "txt" | "log" => "文本文档".to_string(),
        "md" => "Markdown 文档".to_string(),
        "pdf" => "PDF 文档".to_string(),
        "doc" | "docx" => "Word 文档".to_string(),
        "xls" | "xlsx" => "Excel 表格".to_string(),
        "ppt" | "pptx" => "PPT 演示文稿".to_string(),
        "exe" => "应用程序".to_string(),
        "dll" => "应用程序扩展".to_string(),
        "msi" => "安装程序包".to_string(),
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "zst" => {
            format!("{} 压缩包", ext.to_ascii_uppercase())
        }
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" => {
            format!("{} 图像", ext.to_ascii_uppercase())
        }
        "mp3" | "wav" | "flac" | "ogg" => format!("{} 音频", ext.to_ascii_uppercase()),
        "mp4" | "mkv" | "avi" | "mov" | "webm" => format!("{} 视频", ext.to_ascii_uppercase()),
        "ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" => "配置文件".to_string(),
        "json" => "JSON 文件".to_string(),
        "xml" | "html" | "htm" => format!("{} 文档", ext.to_ascii_uppercase()),
        _ => format!("{} 文件", ext.to_ascii_uppercase()),
    }
}

pub fn file_extension_lower(name: &str) -> String {
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_type_and_icon_classification() {
        assert_eq!(file_type_label("docs", true), "文件夹");
        assert_eq!(file_type_label("setup.exe", false), "应用程序");
        assert_eq!(file_type_label("sample.ZIP", false), "ZIP 压缩包");
        assert_eq!(file_type_label("notes.txt", false), "文本文档");
        assert_eq!(file_type_label(".gitignore", false), "文件");

        assert_eq!(file_icon_kind("a.7z"), FileIconKind::Archive);
        assert_eq!(file_icon_kind("main.rs"), FileIconKind::Code);
        assert_eq!(file_icon_kind("photo.PNG"), FileIconKind::Image);
    }

    #[test]
    fn sort_toggle_and_local_folder_navigation() {
        assert_eq!(
            next_sort_field_state(SortField::Name, true, SortField::Name),
            (SortField::Name, false)
        );
        assert_eq!(
            next_sort_field_state(SortField::Name, false, SortField::Size),
            (SortField::Size, true)
        );

        let dir =
            std::env::temp_dir().join(format!("snaparc_ui_local_test_{}", std::process::id()));
        let sub = dir.join("nested");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&sub).expect("create temp sub dir");
        std::fs::write(dir.join("demo.zip"), b"PK\x05\x06").expect("write temp file");

        let mut st = AppState::new(AppConfig::default(), false, false, false);
        st.open_local_dir(dir.clone());
        assert_eq!(st.local_dir.as_deref(), Some(dir.as_path()));
        assert_eq!(st.local_entries.len(), 2);
        // Folder sorts before file
        assert!(st.local_entries[0].is_dir);
        assert_eq!(st.local_entries[0].name, "nested");
        assert_eq!(st.local_entries[1].name, "demo.zip");
        assert!(st.local_entries[1].is_archive);

        st.open_local_dir(sub.clone());
        assert!(st.go_parent_local_dir());
        assert_eq!(st.local_dir.as_deref(), Some(dir.as_path()));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

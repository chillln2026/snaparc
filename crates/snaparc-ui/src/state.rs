use crossbeam_channel::{Receiver, Sender, unbounded};
use parking_lot::Mutex;
use snaparc_core::{
    ArchiveFormat, CancelToken, CompressionLevel, EncodingOverride, OpenedArchive, ProgressEvent,
    SortField, TaskCallbacks, VirtualTree,
};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Poll, Waker};

/// Event-driven wakeup primitive bridging background threads into GPUI with 0% idle polling.
#[derive(Clone, Default)]
pub struct BgSignal {
    notified: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl BgSignal {
    pub fn notify(&self) {
        self.notified.store(true, Ordering::Release);
        if let Some(waker) = self.waker.lock().take() {
            waker.wake();
        }
    }

    pub async fn wait(&self) {
        struct WaitFuture<'a>(&'a BgSignal);

        impl Future for WaitFuture<'_> {
            type Output = ();

            fn poll(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<()> {
                if self.0.notified.swap(false, Ordering::AcqRel) {
                    return Poll::Ready(());
                }
                *self.0.waker.lock() = Some(cx.waker().clone());
                if self.0.notified.swap(false, Ordering::AcqRel) {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            }
        }

        WaitFuture(self).await
    }
}

/// Sender paired with an async wakeup signal so UI never polls on a timer when idle.
#[derive(Clone)]
pub struct BgSender {
    tx: Sender<BgMessage>,
    signal: BgSignal,
}

impl BgSender {
    pub fn send(&self, msg: BgMessage) {
        let _ = self.tx.send(msg);
        self.signal.notify();
    }
}

pub fn bg_channel() -> (BgSender, Receiver<BgMessage>, BgSignal) {
    let (tx, rx) = unbounded();
    let signal = BgSignal::default();
    let sender = BgSender {
        tx,
        signal: signal.clone(),
    };
    (sender, rx, signal)
}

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
    About,
    Password {
        archive_path: PathBuf,
        retry: bool,
        for_extract: bool,
    },
}

/// Active dropdown menu opened from the 360-style header bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMenu {
    None,
    File,
    Action,
    Encoding,
}

/// Result returned from a dedicated STA Win32 file/folder picker thread.
pub enum FileDialogResult {
    OpenArchive(Option<PathBuf>),
    ExtractTo {
        dest: Option<PathBuf>,
        selected_only: bool,
    },
    SaveCompress(Option<PathBuf>),
    AddCompressFiles(Vec<PathBuf>),
    AddCompressFolder(Option<PathBuf>),
}

/// Background worker status updates streamed into GPUI.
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
    Error(String),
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

/// Bridges `TaskCallbacks` from background engine threads into the GPUI UI message channel.
pub struct UiProgressBridge {
    pub tx: BgSender,
}

impl TaskCallbacks for UiProgressBridge {
    fn on_progress(&self, event: ProgressEvent) {
        self.tx.send(BgMessage::Progress(event));
    }
}

/// Build the flattened directory list for the left sidebar from expanded folder IDs.
pub fn build_sidebar_rows(
    tree: &VirtualTree,
    expanded_dirs: &std::collections::HashSet<u32>,
) -> Vec<SidebarDirRow> {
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
    expanded_dirs: &std::collections::HashSet<u32>,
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
        return "—".to_string();
    }
    let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(ts) else {
        return "—".to_string();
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

pub fn next_encoding_override(current: EncodingOverride) -> EncodingOverride {
    match current {
        EncodingOverride::Auto => EncodingOverride::Gb18030,
        EncodingOverride::Gb18030 => EncodingOverride::Utf8,
        EncodingOverride::Utf8 => EncodingOverride::ShiftJis,
        EncodingOverride::ShiftJis => EncodingOverride::Big5,
        EncodingOverride::Big5 => EncodingOverride::EucKr,
        EncodingOverride::EucKr => EncodingOverride::Windows1252,
        EncodingOverride::Windows1252 => EncodingOverride::Auto,
    }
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

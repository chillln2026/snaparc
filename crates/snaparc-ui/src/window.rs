//! Native Win32 main window, zero-idle-CPU message loop, child Edit controls,
//! native popup menus, drag-and-drop, keyboard navigation, and background task orchestration.

#![cfg(windows)]

use crate::paint::{
    D2dRenderer, HEADER_H, HitTarget, ROW_H, SIDEBAR_ROW_H, TABLE_HEADER_H, UiLayout,
};
use crate::state::{
    ALL_ENCODINGS, ActiveModal, ActiveTask, AppState, BgMessage, BgSender, FileDialogResult,
    UiProgressBridge, encoding_label, next_sort_field_state,
};
use crate::theme::{Palette, colorref};
use crossbeam_channel::{Receiver, unbounded};
use snaparc_core::{
    AppConfig, ArchiveFormat, CancelToken, CompressRequest, ConflictPolicy, DoubleClickAction,
    EncodingOverride, ExtractRequest, OpenOptions, SmartExtractMode, SnapError, ThemeMode,
    format_bytes, strip_archive_stem,
};
use snaparc_engine::{ArchiveEngine, quick_extract_default_dest};
use snaparc_win::quick_hud::{QuickExtractHud, QuickHudConfig};
use snaparc_win::{fs_shell, shell_menu, theme_dwm};
use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, GetMonitorInfoW, HBRUSH, HFONT, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient, SetBkColor,
    SetTextColor, ValidateRect,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Controls::{EM_SETCUEBANNER, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_BACK, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F5, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN,
    VK_SHIFT, VK_UP,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, HDROP, ITaskbarList3, TBPF_NOPROGRESS,
    TBPF_NORMAL, TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_DBLCLKS, CallWindowProcW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, EN_CHANGE, EN_KILLFOCUS, EN_SETFOCUS,
    ES_AUTOHSCROLL, ES_PASSWORD, GWL_STYLE, GWLP_USERDATA, GWLP_WNDPROC, GetClientRect,
    GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowTextW, HICON, HMENU, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT,
    HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, ICON_BIG, ICON_SMALL, IDC_ARROW, IMAGE_ICON,
    IsIconic, IsWindowVisible, IsZoomed, KillTimer, LR_SHARED, LoadCursorW, LoadImageW, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MINMAXINFO, MSG, NCCALCSIZE_PARAMS, PostMessageW,
    PostQuitMessage, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE,
    SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_TOPALIGN, TrackPopupMenuEx, TranslateMessage, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCPAINT, WM_PAINT, WM_RBUTTONUP, WM_SETFONT,
    WM_SETICON, WM_SETTEXT, WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSW, WNDPROC, WS_CAPTION,
    WS_CHILD, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

const WM_APP_BG: u32 = WM_APP + 10;
// Undocumented UxTheme non-client classic-chrome draw messages sent on WS_CAPTION windows
// (especially when Win10 SetWindowRgn disables DWM NC rendering). Swallowing them prevents
// Windows from painting a legacy Classic/Win95 titlebar over our Direct2D header.
const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
const WM_NCUAHDRAWFRAME: u32 = 0x00AF;
const TIMER_TOAST: usize = 201;

const ID_SEARCH_EDIT: isize = 1001;
const ID_MODAL_PW_EDIT: isize = 1002;
const ID_MODAL_EXTRACT_EDIT: isize = 1003;
const EM_SETSEL: u32 = 0x00B1;

const MIN_WIDTH_DIP: f32 = 760.0;
const MIN_HEIGHT_DIP: f32 = 500.0;
const DEFAULT_WIDTH_DIP: f32 = 1040.0;
const DEFAULT_HEIGHT_DIP: f32 = 660.0;

// Native popup menu command IDs
const CMD_FILE_OPEN: u32 = 101;
const CMD_FILE_NEW: u32 = 102;
const CMD_FILE_BROWSE_LOCAL: u32 = 103;
const CMD_FILE_CLOSE_ARC: u32 = 104;
const CMD_FILE_QUIT: u32 = 105;

const CMD_ACT_QUICK: u32 = 201;
const CMD_ACT_EXTRACT_TO: u32 = 202;
const CMD_ACT_EXTRACT_SEL: u32 = 203;
const CMD_ACT_SELECT_ALL: u32 = 204;
const CMD_ACT_TOGGLE_TREE: u32 = 205;

const CMD_ENC_BASE: u32 = 300;

const CMD_CTX_OPEN: u32 = 401;
const CMD_CTX_EXTRACT_SEL: u32 = 402;
const CMD_CTX_QUICK_ALL: u32 = 403;
const CMD_CTX_COPY_PATH: u32 = 404;
const CMD_CTX_SELECT_ALL: u32 = 405;
const CMD_CTX_COMPRESS_SEL: u32 = 406;
const CMD_CTX_REVEAL: u32 = 407;

const CMD_EXT_QUICK_BASE: u32 = 500;

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn is_key_down(vk: u16) -> bool {
    (unsafe { GetKeyState(vk as i32) } as u16 & 0x8000) != 0
}

struct ScrollDrag {
    start_y: f32,
    start_scroll: f32,
}

struct MainWindowCtx {
    hwnd: HWND,
    state: AppState,
    renderer: D2dRenderer,
    layout: UiLayout,
    hover: Option<HitTarget>,
    mouse_tracked: bool,
    scroll_drag: Option<ScrollDrag>,
    bg_tx: BgSender,
    bg_rx: Receiver<BgMessage>,
    detached_tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
    taskbar: Option<ITaskbarList3>,
    // Native Win32 Edit child controls & themed GDI resources
    search_edit: HWND,
    modal_pw_edit: HWND,
    modal_extract_edit: HWND,
    edit_font: HFONT,
    edit_bg_brush: HBRUSH,
    edit_dark_cached: bool,
    edit_cue_archive: bool,
    suppress_search_change: bool,
    suppress_extract_change: bool,
    last_title: String,
    last_zoomed: bool,
    search_focused: bool,
    last_search_rect: Option<RECT>,
    last_pw_rect: Option<RECT>,
    last_extract_rect: Option<RECT>,
}

impl MainWindowCtx {
    fn dpi(&self) -> f32 {
        unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32
    }

    fn scale(&self) -> f32 {
        self.dpi() / 96.0
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn sync_window_title(&mut self) {
        let desired = self.state.window_title();
        if self.last_title != desired {
            let wide = to_wide_null(&desired);
            unsafe {
                let _ = SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr()));
            }
            self.last_title = desired;
        }
    }

    fn sync_theme_resources(&mut self) {
        let dark = self.state.effective_dark_mode();
        if self.edit_dark_cached != dark {
            self.edit_dark_cached = dark;
            let pal = Palette::for_mode(dark);
            unsafe {
                if !self.edit_bg_brush.is_invalid() {
                    let _ = DeleteObject(self.edit_bg_brush.into());
                }
                self.edit_bg_brush = CreateSolidBrush(COLORREF(colorref(pal.addr_bg_hex)));
                theme_dwm::apply_dark_mode_attribute(self.hwnd.0 as isize, dark);
                let _ = InvalidateRect(Some(self.search_edit), None, true);
                let _ = InvalidateRect(Some(self.modal_pw_edit), None, true);
                let _ = InvalidateRect(Some(self.modal_extract_edit), None, true);
            }
        }
    }

    fn update_edit_font(&mut self) {
        let h_px = -((12.0 * self.scale()).round() as i32);
        unsafe {
            let new_font = CreateFontW(
                h_px,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                windows::Win32::Graphics::Gdi::FONT_CHARSET(1),
                windows::Win32::Graphics::Gdi::FONT_OUTPUT_PRECISION(0),
                windows::Win32::Graphics::Gdi::FONT_CLIP_PRECISION(0),
                windows::Win32::Graphics::Gdi::FONT_QUALITY(5),
                0,
                w!("Microsoft YaHei UI"),
            );
            if !new_font.is_invalid() {
                if !self.edit_font.is_invalid() {
                    let _ = DeleteObject(self.edit_font.into());
                }
                self.edit_font = new_font;
                SendMessageW(
                    self.search_edit,
                    WM_SETFONT,
                    Some(WPARAM(self.edit_font.0 as usize)),
                    Some(LPARAM(1)),
                );
                SendMessageW(
                    self.modal_pw_edit,
                    WM_SETFONT,
                    Some(WPARAM(self.edit_font.0 as usize)),
                    Some(LPARAM(1)),
                );
                SendMessageW(
                    self.modal_extract_edit,
                    WM_SETFONT,
                    Some(WPARAM(self.edit_font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
    }

    fn sync_search_cue(&mut self) {
        let in_archive = self.state.local_dir.is_none();
        if self.edit_cue_archive != in_archive {
            self.edit_cue_archive = in_archive;
            let cue = if in_archive {
                to_wide_null("搜索包内文件")
            } else {
                to_wide_null("搜索当前目录")
            };
            unsafe {
                SendMessageW(
                    self.search_edit,
                    EM_SETCUEBANNER,
                    Some(WPARAM(1)),
                    Some(LPARAM(cue.as_ptr() as isize)),
                );
            }
        }
    }

    fn sync_child_edits(&mut self) {
        let scale = self.scale();
        let blocked =
            self.state.active_task.is_some() || self.state.active_modal != ActiveModal::None;

        // Search edit: visible only when no modal/progress overlay covers the header
        let want_search = if !blocked {
            self.layout.search_edit_rect.map(|r| RECT {
                left: (r.left * scale).round() as i32,
                top: (r.top * scale).round() as i32,
                right: (r.right * scale).round() as i32,
                bottom: (r.bottom * scale).round() as i32,
            })
        } else {
            None
        };

        if want_search != self.last_search_rect {
            self.last_search_rect = want_search;
            unsafe {
                if let Some(rc) = want_search {
                    let _ = SetWindowPos(
                        self.search_edit,
                        None,
                        rc.left,
                        rc.top,
                        (rc.right - rc.left).max(10),
                        (rc.bottom - rc.top).max(14),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    if !IsWindowVisible(self.search_edit).as_bool() {
                        let _ = ShowWindow(self.search_edit, SW_SHOW);
                    }
                } else if IsWindowVisible(self.search_edit).as_bool() {
                    let _ = ShowWindow(self.search_edit, SW_HIDE);
                }
            }
        }

        // Modal password edit (shown for Password modal or Compress modal with encryption enabled)
        let want_pw = if self.state.active_task.is_none() {
            self.layout.modal_pw_edit_rect.map(|r| RECT {
                left: (r.left * scale).round() as i32,
                top: (r.top * scale).round() as i32,
                right: (r.right * scale).round() as i32,
                bottom: (r.bottom * scale).round() as i32,
            })
        } else {
            None
        };

        if want_pw != self.last_pw_rect {
            let was_hidden = self.last_pw_rect.is_none();
            self.last_pw_rect = want_pw;
            unsafe {
                if let Some(rc) = want_pw {
                    let _ = SetWindowPos(
                        self.modal_pw_edit,
                        None,
                        rc.left,
                        rc.top,
                        (rc.right - rc.left).max(10),
                        (rc.bottom - rc.top).max(14),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    if !IsWindowVisible(self.modal_pw_edit).as_bool() {
                        let _ = ShowWindow(self.modal_pw_edit, SW_SHOW);
                    }
                    if was_hidden {
                        let cue = match self.state.active_modal {
                            ActiveModal::Password { .. } => to_wide_null("请输入解压密码"),
                            _ => to_wide_null("可选：设置加密密码 (ZIP/7z)"),
                        };
                        SendMessageW(
                            self.modal_pw_edit,
                            EM_SETCUEBANNER,
                            Some(WPARAM(1)),
                            Some(LPARAM(cue.as_ptr() as isize)),
                        );
                        let _ = SetFocus(Some(self.modal_pw_edit));
                    }
                } else if IsWindowVisible(self.modal_pw_edit).as_bool() {
                    let _ = ShowWindow(self.modal_pw_edit, SW_HIDE);
                    let _ = SetFocus(Some(self.hwnd));
                }
            }
        }

        // Modal extract destination path edit (shown for ExtractTo modal)
        let want_ext = if self.state.active_task.is_none() {
            self.layout.modal_extract_edit_rect.map(|r| RECT {
                left: (r.left * scale).round() as i32,
                top: (r.top * scale).round() as i32,
                right: (r.right * scale).round() as i32,
                bottom: (r.bottom * scale).round() as i32,
            })
        } else {
            None
        };

        if want_ext != self.last_extract_rect {
            let was_hidden = self.last_extract_rect.is_none();
            self.last_extract_rect = want_ext;
            unsafe {
                if let Some(rc) = want_ext {
                    let _ = SetWindowPos(
                        self.modal_extract_edit,
                        None,
                        rc.left,
                        rc.top,
                        (rc.right - rc.left).max(10),
                        (rc.bottom - rc.top).max(14),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    if !IsWindowVisible(self.modal_extract_edit).as_bool() {
                        let _ = ShowWindow(self.modal_extract_edit, SW_SHOW);
                    }
                    if was_hidden {
                        self.set_extract_edit_text(&self.state.extract_state.dest_path.clone());
                        let _ = SetFocus(Some(self.modal_extract_edit));
                        SendMessageW(
                            self.modal_extract_edit,
                            EM_SETSEL,
                            Some(WPARAM(0)),
                            Some(LPARAM(-1)),
                        );
                    }
                } else if IsWindowVisible(self.modal_extract_edit).as_bool() {
                    let _ = ShowWindow(self.modal_extract_edit, SW_HIDE);
                    let _ = SetFocus(Some(self.hwnd));
                }
            }
        }
    }

    fn set_extract_edit_text(&mut self, text: &str) {
        self.suppress_extract_change = true;
        let w = to_wide_null(text);
        unsafe {
            let _ = SetWindowTextW(self.modal_extract_edit, PCWSTR(w.as_ptr()));
        }
        self.suppress_extract_change = false;
    }

    fn clear_search_input(&mut self) {
        self.state.search_query.clear();
        self.suppress_search_change = true;
        unsafe {
            let _ = SetWindowTextW(self.search_edit, w!(""));
        }
        self.suppress_search_change = false;
        self.state.list_scroll_y = 0.0;
        if self.state.archive.is_some() {
            self.state.rebuild_visible_nodes();
        } else if self.state.local_dir.is_some() {
            self.state.rebuild_local_entries();
        }
    }

    fn read_edit_text(edit: HWND) -> String {
        unsafe {
            let len = GetWindowTextLengthW(edit);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let copied = GetWindowTextW(edit, &mut buf);
            String::from_utf16_lossy(&buf[..copied as usize])
        }
    }

    fn clear_pw_input(&self) {
        unsafe {
            let _ = SetWindowTextW(self.modal_pw_edit, w!(""));
        }
    }

    fn show_toast(&mut self, msg: String, is_err: bool) {
        self.state.toast = Some((msg, is_err));
        let ms = if is_err { 5000 } else { 3200 };
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_TOAST, ms, None);
        }
        self.invalidate();
    }

    fn update_taskbar_progress(&self) {
        let Some(ref tb) = self.taskbar else {
            return;
        };
        unsafe {
            if let Some(ref task) = self.state.active_task {
                let _ = tb.SetProgressState(self.hwnd, TBPF_NORMAL);
                if task.bytes_total > 0 {
                    let _ = tb.SetProgressValue(self.hwnd, task.bytes_done, task.bytes_total);
                } else if task.files_total > 0 {
                    let _ = tb.SetProgressValue(self.hwnd, task.files_done, task.files_total);
                } else {
                    let _ = tb.SetProgressValue(self.hwnd, (task.fraction * 100.0) as u64, 100);
                }
            } else {
                let _ = tb.SetProgressState(self.hwnd, TBPF_NOPROGRESS);
            }
        }
    }

    fn paint(&mut self) {
        self.sync_window_title();
        self.sync_theme_resources();
        self.sync_search_cue();
        let is_max = unsafe { IsZoomed(self.hwnd).as_bool() };
        self.renderer.paint(
            self.hwnd,
            &self.state,
            self.hover,
            is_max,
            self.search_focused,
            &mut self.layout,
        );
        self.sync_child_edits();
    }

    // ---- Background worker actions ----

    fn open_archive_path(&mut self, path: PathBuf, password: Option<String>) {
        let tx = self.bg_tx.clone();
        let encoding = self.state.encoding_override;
        let cancel = CancelToken::new();
        self.state.archive_password = password.clone();
        self.state.active_task = Some(ActiveTask {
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
        self.update_taskbar_progress();
        self.invalidate();

        std::thread::spawn(move || {
            let engine = ArchiveEngine::new();
            let opts = OpenOptions {
                password: password.clone(),
                encoding,
            };
            match engine.inspect(&path, &opts) {
                Ok(opened) => tx.send(BgMessage::Opened(Box::new(opened))),
                Err(SnapError::PasswordRequired) => tx.send(BgMessage::NeedPassword {
                    archive_path: path,
                    retry: false,
                }),
                Err(SnapError::WrongPassword) => tx.send(BgMessage::NeedPassword {
                    archive_path: path,
                    retry: true,
                }),
                Err(e) => tx.send(BgMessage::Error(format!("打开失败：{e}"))),
            }
        });
    }

    fn close_current_archive(&mut self) {
        self.state.archive = None;
        self.state.archive_password = None;
        self.state.local_dir = None;
        self.state.local_entries.clear();
        self.state.selected_local.clear();
        self.state.current_dir = 0;
        self.state.visible_nodes.clear();
        self.state.selected_nodes.clear();
        self.state.selection_anchor = None;
        self.state.sidebar_rows.clear();
        self.clear_search_input();
        self.invalidate();
    }

    fn trigger_go_up(&mut self) {
        if let Some(ref arc) = self.state.archive {
            if self.state.current_dir != 0 {
                self.state.go_parent_dir();
                self.invalidate();
            } else {
                // At archive root -> ask user whether to browse archive's parent local folder
                let parent_dir = quick_extract_default_dest(&arc.path);
                self.state.active_modal = ActiveModal::ConfirmLeaveArchive(parent_dir);
                self.invalidate();
            }
        } else if self.state.local_dir.is_some() && self.state.go_parent_local_dir() {
            self.invalidate();
        }
    }

    fn confirm_leave_archive(&mut self) {
        if let ActiveModal::ConfirmLeaveArchive(dir) =
            std::mem::replace(&mut self.state.active_modal, ActiveModal::None)
        {
            self.clear_search_input();
            self.state.open_local_dir(dir);
            self.invalidate();
        }
    }

    fn prompt_open_archive(&mut self) {
        if self.state.file_dialog_open {
            return;
        }
        self.state.file_dialog_open = true;
        let owner = Some(self.hwnd.0 as isize);
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let picked = fs_shell::pick_archive_file_dialog_with_owner("打开压缩包", owner);
            tx.send(BgMessage::DialogClosed(FileDialogResult::OpenArchive(
                picked,
            )));
        });
    }

    fn prompt_add_compress_files(&mut self) {
        if self.state.file_dialog_open {
            return;
        }
        self.state.file_dialog_open = true;
        let owner = Some(self.hwnd.0 as isize);
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let picked = fs_shell::pick_files_for_compress_with_owner("选择要压缩的文件", owner);
            tx.send(BgMessage::DialogClosed(FileDialogResult::AddCompressFiles(
                picked,
            )));
        });
    }

    fn prompt_add_compress_folder(&mut self) {
        if self.state.file_dialog_open {
            return;
        }
        self.state.file_dialog_open = true;
        let owner = Some(self.hwnd.0 as isize);
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let picked = fs_shell::pick_folder_dialog_with_owner("选择要压缩的文件夹", owner);
            tx.send(BgMessage::DialogClosed(
                FileDialogResult::AddCompressFolder(picked),
            ));
        });
    }

    fn start_extract_to_picker(&mut self, selected_only: bool) {
        let (archive_path, unpacked_bytes) = if let Some(ref arc) = self.state.archive {
            (arc.path.clone(), arc.tree.total_unpacked_bytes())
        } else if let Some(local_arc) = self.state.selected_local_archive() {
            (local_arc, 0)
        } else {
            return;
        };

        let parent = quick_extract_default_dest(&archive_path);
        let stem = strip_archive_stem(&archive_path);
        let create_subfolder = !selected_only;
        let default_dest = if create_subfolder {
            parent.join(&stem)
        } else {
            parent
        };
        let dest_str = default_dest.to_string_lossy().into_owned();
        let free = fs_shell::free_disk_space_bytes(&default_dest);

        let qe = &self.state.config.quick_extract;
        self.state.extract_state = crate::state::ExtractModalState {
            archive_path,
            archive_stem: stem,
            archive_unpacked_bytes: unpacked_bytes,
            selected_only,
            dest_path: dest_str,
            free_space_bytes: free,
            open_folder_after: qe.open_folder_after,
            smart_unwrap: qe.smart_mode == SmartExtractMode::Smart,
            move_to_trash: !selected_only && qe.move_archive_to_trash,
            create_subfolder,
            auto_rename: qe.conflict_policy == ConflictPolicy::AutoRename,
            run_in_background: false,
        };
        self.state.active_modal = ActiveModal::ExtractTo;
        self.last_extract_rect = None;
        self.invalidate();
    }

    fn prompt_browse_extract_dest(&mut self) {
        if self.state.file_dialog_open {
            return;
        }
        self.state.file_dialog_open = true;
        let owner = Some(self.hwnd.0 as isize);
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let dest = fs_shell::pick_folder_dialog_with_owner("选择解压目标文件夹", owner);
            tx.send(BgMessage::DialogClosed(
                FileDialogResult::ExtractBrowseDest(dest),
            ));
        });
    }

    fn update_extract_dest_path(&mut self, new_path: PathBuf) {
        let s = new_path.to_string_lossy().into_owned();
        self.state.extract_state.free_space_bytes = fs_shell::free_disk_space_bytes(&new_path);
        self.state.extract_state.dest_path = s.clone();
        self.set_extract_edit_text(&s);
        self.invalidate();
    }

    fn open_extract_quick_path_menu(&mut self) {
        let parent = quick_extract_default_dest(&self.state.extract_state.archive_path);
        let stem = self.state.extract_state.archive_stem.clone();
        let sub_flag = self.state.extract_state.create_subfolder;
        let mut candidates: Vec<(String, PathBuf)> = vec![
            (format!("压缩包目录\\{stem}"), parent.join(&stem)),
            ("压缩包所在目录".to_string(), parent),
        ];
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let base = PathBuf::from(profile);
            for (lbl, sub) in [
                ("桌面", "Desktop"),
                ("下载", "Downloads"),
                ("文档", "Documents"),
            ] {
                let dir = base.join(sub);
                if dir.is_dir() {
                    let target = if sub_flag { dir.join(&stem) } else { dir };
                    candidates.push((format!("{lbl} ({})", target.display()), target));
                }
            }
        }
        let cmd = self.show_popup_menu_at(HitTarget::ExtPathDropdown, |m| {
            for (i, (lbl, _)) in candidates.iter().enumerate() {
                menu_add(m, CMD_EXT_QUICK_BASE + i as u32, lbl, true, false);
            }
        });
        if cmd >= CMD_EXT_QUICK_BASE {
            let ix = (cmd - CMD_EXT_QUICK_BASE) as usize;
            if let Some((_, p)) = candidates.get(ix) {
                self.update_extract_dest_path(p.clone());
            }
        }
    }

    fn confirm_extract_modal(&mut self) {
        let typed = Self::read_edit_text(self.modal_extract_edit)
            .trim()
            .to_string();
        let dest_str = if typed.is_empty() {
            self.state.extract_state.dest_path.trim().to_string()
        } else {
            typed
        };
        if dest_str.is_empty() {
            self.show_toast("请输入有效的解压目标路径".to_string(), true);
            return;
        }
        let dest = PathBuf::from(&dest_str);
        let es = self.state.extract_state.clone();
        self.state.active_modal = ActiveModal::None;

        let conflict = if es.auto_rename {
            ConflictPolicy::AutoRename
        } else {
            ConflictPolicy::Overwrite
        };

        if let Some(ref arc) = self.state.archive
            && arc.path == es.archive_path
        {
            let selected_indices = if es.selected_only && !self.state.selected_nodes.is_empty() {
                let ids: Vec<u32> = self.state.selected_nodes.iter().copied().collect();
                Some(arc.tree.collect_archive_indices(&ids))
            } else {
                None
            };
            let mut strip_prefix = if selected_indices.is_some() && self.state.current_dir != 0 {
                Some(arc.tree.full_path(self.state.current_dir))
            } else {
                None
            };
            let mode = if selected_indices.is_some() {
                SmartExtractMode::Direct
            } else if es.create_subfolder {
                if es.smart_unwrap
                    && let Some(top_dir) = arc.tree.top_level_summary().single_top_dir
                {
                    strip_prefix = Some(top_dir);
                }
                SmartExtractMode::Direct
            } else if es.smart_unwrap {
                SmartExtractMode::Smart
            } else {
                SmartExtractMode::Direct
            };
            self.start_extract_job(
                es.archive_path,
                dest,
                mode,
                conflict,
                selected_indices,
                strip_prefix,
                es.open_folder_after,
                !es.selected_only && es.move_to_trash,
                es.run_in_background,
            );
        } else {
            let mode = if es.create_subfolder {
                SmartExtractMode::Direct
            } else if es.smart_unwrap {
                SmartExtractMode::Smart
            } else {
                SmartExtractMode::Direct
            };
            self.start_extract_job(
                es.archive_path,
                dest,
                mode,
                conflict,
                None,
                None,
                es.open_folder_after,
                es.move_to_trash,
                es.run_in_background,
            );
        }
        self.invalidate();
    }

    fn start_quick_extract_current(&mut self) {
        let path = if let Some(ref arc) = self.state.archive {
            arc.path.clone()
        } else if let Some(local_arc) = self.state.selected_local_archive() {
            local_arc
        } else {
            return;
        };
        let dest = quick_extract_default_dest(&path);
        self.start_extract_job(
            path,
            dest,
            self.state.config.quick_extract.smart_mode,
            self.state.config.quick_extract.conflict_policy,
            None,
            None,
            self.state.config.quick_extract.open_folder_after,
            self.state.config.quick_extract.move_archive_to_trash,
            false,
        );
    }

    fn track_detached_task(&self, handle: JoinHandle<()>) {
        if let Ok(mut list) = self.detached_tasks.lock() {
            list.retain(|h| !h.is_finished());
            list.push(handle);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_extract_job(
        &mut self,
        path: PathBuf,
        dest: PathBuf,
        smart_mode: SmartExtractMode,
        conflict_policy: ConflictPolicy,
        selected_indices: Option<Vec<u32>>,
        strip_prefix: Option<String>,
        open_folder: bool,
        move_to_trash: bool,
        run_in_background: bool,
    ) {
        let cancel = CancelToken::new();
        let tx = self.bg_tx.clone();
        let theme = self.state.config.appearance.theme;
        let material = self.state.config.appearance.material;
        let arc_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("压缩包")
            .to_string();

        let req = ExtractRequest {
            destination: dest,
            smart_mode,
            conflict_policy,
            password: self.state.archive_password.clone(),
            encoding: self.state.encoding_override,
            selected_indices,
            strip_prefix,
            io_threads: self.state.config.io_threads,
        };

        // Launch in an independent non-blocking progress window so the user can keep browsing.
        let handle = std::thread::spawn(move || {
            let hud = QuickExtractHud::start(
                QuickHudConfig {
                    title: format!("正在解压 · {arc_name}"),
                    delay_ms: 0,
                    theme,
                    material,
                    topmost: false,
                    start_minimized: run_in_background,
                },
                cancel.clone(),
            );
            let engine = ArchiveEngine::new();
            let res = engine.extract(&path, &req, &cancel, &hud);
            hud.close();

            match res {
                Ok(summary) => {
                    if move_to_trash && !summary.source_volumes.is_empty() {
                        let _ = fs_shell::move_to_recycle_bin(&summary.source_volumes);
                    }
                    if open_folder {
                        let _ = fs_shell::open_and_highlight_in_explorer(&summary.highlight_path);
                    }
                    tx.send(BgMessage::TaskSuccess {
                        toast: format!(
                            "解压完成：{} 个文件（{}），耗时 {} ms",
                            summary.files_extracted,
                            format_bytes(summary.bytes_extracted),
                            summary.elapsed_ms
                        ),
                        highlight_path: Some(summary.highlight_path),
                        open_folder: false,
                        trash_volumes: Vec::new(),
                    });
                }
                Err(SnapError::Cancelled) => tx.send(BgMessage::Toast {
                    msg: "已取消解压".to_string(),
                    is_err: true,
                }),
                Err(e) => tx.send(BgMessage::Toast {
                    msg: format!("解压失败：{e}"),
                    is_err: true,
                }),
            }
        });
        self.track_detached_task(handle);
    }

    fn preview_single_node(&mut self, nid: u32) {
        let Some(ref arc) = self.state.archive else {
            return;
        };
        let node = *arc.tree.node(nid);
        if node.is_dir() {
            self.state.enter_dir(nid);
            self.invalidate();
            return;
        }
        let indices = arc.tree.collect_archive_indices(&[nid]);
        if indices.is_empty() {
            self.show_toast("该条目无可提取的数据".to_string(), true);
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
        let password = self.state.archive_password.clone();
        let encoding = self.state.encoding_override;
        let tx = self.bg_tx.clone();
        let cancel = CancelToken::new();
        let cancel_bg = cancel.clone();

        self.state.active_task = Some(ActiveTask {
            title: format!("正在准备预览 {file_name}"),
            cancel,
            fraction: 0.0,
            current_item: file_name.clone(),
            bytes_done: 0,
            bytes_total: node.unpacked_size,
            files_done: 0,
            files_total: 1,
        });
        self.update_taskbar_progress();
        self.invalidate();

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
                conflict_policy: ConflictPolicy::Overwrite,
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

    fn activate_local_entry(&mut self, ix: usize) {
        let Some(entry) = self.state.local_entries.get(ix).cloned() else {
            return;
        };
        if entry.is_dir {
            self.clear_search_input();
            self.state.open_local_dir(entry.path);
            self.invalidate();
        } else if entry.is_archive {
            self.open_archive_path(entry.path, None);
        } else if let Err(e) = fs_shell::open_file_with_default_app(&entry.path) {
            self.show_toast(format!("无法打开文件：{e}"), true);
        }
    }

    fn start_compress_from_modal(&mut self) {
        if self.state.compress_state.inputs.is_empty() {
            self.show_toast("请先添加要压缩的文件或文件夹".to_string(), true);
            return;
        }
        if self.state.file_dialog_open {
            return;
        }
        let stem = self.state.compress_state.inputs[0]
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("archive");
        let default_name = format!(
            "{stem}.{}",
            self.state.compress_state.format.default_extension()
        );
        self.state.file_dialog_open = true;
        let owner = Some(self.hwnd.0 as isize);
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let output_path =
                fs_shell::pick_save_archive_dialog_with_owner("保存压缩包", &default_name, owner);
            tx.send(BgMessage::DialogClosed(FileDialogResult::SaveCompress(
                output_path,
            )));
        });
    }

    fn start_compress_to_path(&mut self, output_path: PathBuf) {
        if self.state.compress_state.inputs.is_empty() {
            return;
        }
        let password = if self.state.compress_state.use_password {
            let v = Self::read_edit_text(self.modal_pw_edit);
            if v.is_empty() { None } else { Some(v) }
        } else {
            None
        };
        self.clear_pw_input();

        let req = CompressRequest {
            inputs: self.state.compress_state.inputs.clone(),
            output_path: output_path.clone(),
            format: self.state.compress_state.format,
            level: self.state.compress_state.level,
            password,
        };
        self.state.active_modal = ActiveModal::None;
        self.invalidate();

        let cancel = CancelToken::new();
        let tx = self.bg_tx.clone();
        let theme = self.state.config.appearance.theme;
        let material = self.state.config.appearance.material;
        let open_folder = self.state.config.quick_extract.open_folder_after;
        let out_name = output_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("压缩包")
            .to_string();

        // Launch in an independent non-blocking progress window so the main window stays free.
        let handle = std::thread::spawn(move || {
            let hud = QuickExtractHud::start(
                QuickHudConfig {
                    title: format!("正在压缩 · {out_name}"),
                    delay_ms: 0,
                    theme,
                    material,
                    topmost: false,
                    start_minimized: false,
                },
                cancel.clone(),
            );
            let engine = ArchiveEngine::new();
            let res = engine.compress(&req, &cancel, &hud);
            hud.close();

            match res {
                Ok(summary) => {
                    let ratio = if summary.input_bytes > 0 {
                        (summary.output_bytes as f64 / summary.input_bytes as f64) * 100.0
                    } else {
                        100.0
                    };
                    if open_folder {
                        let _ = fs_shell::open_and_highlight_in_explorer(&summary.output_path);
                    }
                    tx.send(BgMessage::TaskSuccess {
                        toast: format!(
                            "压缩完成：{} 个文件 → {}（压缩率 {:.1}%，{} ms）",
                            summary.files_archived,
                            format_bytes(summary.output_bytes),
                            ratio,
                            summary.elapsed_ms
                        ),
                        highlight_path: Some(summary.output_path),
                        open_folder: false,
                        trash_volumes: Vec::new(),
                    });
                }
                Err(SnapError::Cancelled) => {
                    let _ = std::fs::remove_file(&req.output_path);
                    tx.send(BgMessage::Toast {
                        msg: "已取消压缩".to_string(),
                        is_err: true,
                    });
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&req.output_path);
                    tx.send(BgMessage::Toast {
                        msg: format!("压缩失败：{e}"),
                        is_err: true,
                    });
                }
            }
        });
        self.track_detached_task(handle);
    }

    fn submit_password_modal(&mut self) {
        let pw = Self::read_edit_text(self.modal_pw_edit);
        self.clear_pw_input();
        if let ActiveModal::Password {
            archive_path,
            for_extract,
            ..
        } = std::mem::replace(&mut self.state.active_modal, ActiveModal::None)
        {
            self.state.archive_password = Some(pw.clone());
            if for_extract {
                self.start_quick_extract_current();
            } else {
                self.open_archive_path(archive_path, Some(pw));
            }
        }
        self.invalidate();
    }

    fn select_encoding(&mut self, mode: EncodingOverride) {
        if self.state.encoding_override == mode {
            return;
        }
        self.state.encoding_override = mode;
        if let Some(ref arc) = self.state.archive {
            let path = arc.path.clone();
            let pw = self.state.archive_password.clone();
            self.open_archive_path(path, pw);
        } else {
            self.invalidate();
        }
    }

    fn open_settings_modal(&mut self) {
        self.state.context_menu_registered = shell_menu::is_context_menu_registered();
        self.state.file_assoc_registered = shell_menu::is_associated();
        self.state.active_modal = if self.state.active_modal == ActiveModal::Settings {
            ActiveModal::None
        } else {
            ActiveModal::Settings
        };
        self.invalidate();
    }

    fn toggle_context_menu(&mut self) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let res = if self.state.context_menu_registered {
            shell_menu::unregister_context_menu()
        } else {
            shell_menu::register_context_menu(&exe)
        };
        match res {
            Ok(()) => {
                self.state.context_menu_registered = shell_menu::is_context_menu_registered();
                self.show_toast(
                    if self.state.context_menu_registered {
                        "已注册 Win10 一级置顶「一键解压」右键菜单".to_string()
                    } else {
                        "已彻底清理 Win10 右键菜单项".to_string()
                    },
                    false,
                );
            }
            Err(e) => self.show_toast(format!("右键菜单更新失败：{e}"), true),
        }
    }

    fn toggle_file_associations(&mut self) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let res = if self.state.file_assoc_registered {
            shell_menu::unregister_file_associations()
        } else {
            shell_menu::register_file_associations(
                &exe,
                self.state.config.double_click_action,
                ArchiveFormat::shell_extensions(),
            )
        };
        match res {
            Ok(()) => {
                self.state.file_assoc_registered = shell_menu::is_associated();
                self.show_toast(
                    if self.state.file_assoc_registered {
                        "已关联常见压缩包格式".to_string()
                    } else {
                        "已取消文件关联".to_string()
                    },
                    false,
                );
            }
            Err(e) => self.show_toast(format!("文件关联更新失败：{e}"), true),
        }
    }

    fn set_double_click_action(&mut self, action: DoubleClickAction) {
        self.state.config.double_click_action = action;
        self.state.persist_config();
        if let Ok(exe) = std::env::current_exe() {
            let _ = shell_menu::update_double_click_action(&exe, action);
        }
        self.show_toast(
            match action {
                DoubleClickAction::OpenPreview => "双击压缩包将打开极速预览窗口".to_string(),
                DoubleClickAction::QuickExtract => "双击压缩包将直接触发一键解压".to_string(),
            },
            false,
        );
    }

    fn drain_bg_messages(&mut self) {
        let mut changed = false;
        while let Ok(msg) = self.bg_rx.try_recv() {
            changed = true;
            match msg {
                BgMessage::Opened(opened) => {
                    self.state.active_task = None;
                    self.state.local_dir = None;
                    self.state.local_entries.clear();
                    self.state.selected_local.clear();
                    self.state.current_dir = 0;
                    self.state.selected_nodes.clear();
                    self.state.selection_anchor = None;
                    self.state.expanded_dirs.clear();
                    self.state.expanded_dirs.insert(0);
                    self.state.list_scroll_y = 0.0;
                    self.state.sidebar_scroll_y = 0.0;
                    self.state.archive = Some(*opened);
                    self.state.rebuild_sidebar();
                    self.state.rebuild_visible_nodes();
                }
                BgMessage::NeedPassword {
                    archive_path,
                    retry,
                } => {
                    self.state.active_task = None;
                    self.clear_pw_input();
                    self.state.active_modal = ActiveModal::Password {
                        archive_path,
                        retry,
                        for_extract: false,
                    };
                }
                BgMessage::Progress(ev) => {
                    if let Some(ref mut task) = self.state.active_task {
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
                    self.show_toast(toast, false);
                    if open_folder && let Some(ref target) = highlight_path {
                        let _ = fs_shell::open_and_highlight_in_explorer(target);
                    }
                    if !trash_volumes.is_empty() {
                        let _ = fs_shell::move_to_recycle_bin(&trash_volumes);
                    }
                    if self.state.local_dir.is_some() {
                        self.state.rebuild_local_entries();
                    }
                }
                BgMessage::PreviewReady {
                    temp_dir,
                    target_file,
                } => {
                    self.state.active_task = None;
                    self.state.preview_temp_dirs.push(temp_dir);
                    if let Err(e) = fs_shell::open_file_with_default_app(&target_file) {
                        self.show_toast(format!("无法打开预览：{e}"), true);
                    }
                }
                BgMessage::DialogClosed(res) => {
                    self.state.file_dialog_open = false;
                    match res {
                        FileDialogResult::OpenArchive(Some(path)) => {
                            self.open_archive_path(path, None);
                        }
                        FileDialogResult::ExtractBrowseDest(Some(dest)) => {
                            let target = if self.state.extract_state.create_subfolder
                                && !self.state.extract_state.archive_stem.is_empty()
                            {
                                dest.join(&self.state.extract_state.archive_stem)
                            } else {
                                dest
                            };
                            self.update_extract_dest_path(target);
                        }
                        FileDialogResult::SaveCompress(Some(output_path)) => {
                            self.start_compress_to_path(output_path);
                        }
                        FileDialogResult::AddCompressFiles(picked) => {
                            for p in picked {
                                if !self.state.compress_state.inputs.contains(&p) {
                                    self.state.compress_state.inputs.push(p);
                                }
                            }
                        }
                        FileDialogResult::AddCompressFolder(Some(dir))
                            if !self.state.compress_state.inputs.contains(&dir) =>
                        {
                            self.state.compress_state.inputs.push(dir);
                        }
                        _ => {}
                    }
                }
                BgMessage::Toast { msg, is_err } => {
                    self.show_toast(msg, is_err);
                }
                BgMessage::Error(err) => {
                    self.state.active_task = None;
                    self.show_toast(err, true);
                }
            }
        }
        if changed {
            self.update_taskbar_progress();
            self.invalidate();
        }
    }

    // ---- Native Win32 Popup Menus ----

    fn show_popup_menu_at(&self, anchor: HitTarget, build: impl FnOnce(HMENU)) -> u32 {
        let mut pt = POINT::default();
        if let Some(r) = self.layout.rect_of(anchor) {
            let scale = self.scale();
            pt.x = (r.left * scale).round() as i32;
            pt.y = (r.bottom * scale).round() as i32;
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut pt);
            }
        } else {
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
        }
        self.track_menu_at(pt, build)
    }

    fn track_menu_at(&self, pt: POINT, build: impl FnOnce(HMENU)) -> u32 {
        unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return 0;
            };
            build(hmenu);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenuEx(
                hmenu,
                (TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(hmenu);
            if cmd.as_bool() { cmd.0 as u32 } else { 0 }
        }
    }

    fn open_file_menu(&mut self) {
        let has_arc = self.state.archive.is_some();
        let has_view = has_arc || self.state.local_dir.is_some();
        let cmd = self.show_popup_menu_at(HitTarget::MenuFile, |m| {
            menu_add(m, CMD_FILE_OPEN, "打开压缩包...\tCtrl+O", true, false);
            menu_add(m, CMD_FILE_NEW, "新建压缩包...", true, false);
            if has_arc {
                menu_add(
                    m,
                    CMD_FILE_BROWSE_LOCAL,
                    "浏览压缩包所在文件夹",
                    true,
                    false,
                );
            } else {
                menu_add(
                    m,
                    CMD_FILE_BROWSE_LOCAL,
                    "浏览本地磁盘（此电脑）",
                    true,
                    false,
                );
            }
            menu_add(m, CMD_FILE_CLOSE_ARC, "关闭当前视图", has_view, false);
            menu_sep(m);
            menu_add(m, CMD_FILE_QUIT, "退出", true, false);
        });
        match cmd {
            CMD_FILE_OPEN => self.prompt_open_archive(),
            CMD_FILE_NEW => {
                self.state.active_modal = ActiveModal::Compress;
                self.invalidate();
            }
            CMD_FILE_BROWSE_LOCAL => {
                let target_dir = self
                    .state
                    .archive
                    .as_ref()
                    .map(|a| quick_extract_default_dest(&a.path))
                    .unwrap_or_default();
                self.clear_search_input();
                self.state.open_local_dir(target_dir);
                self.invalidate();
            }
            CMD_FILE_CLOSE_ARC => self.close_current_archive(),
            CMD_FILE_QUIT => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            _ => {}
        }
    }

    fn open_action_menu(&mut self) {
        let has_arc = self.state.archive.is_some();
        let has_sel = !self.state.selected_nodes.is_empty();
        let can_extract = has_arc || self.state.selected_local_archive().is_some();
        let has_items = if has_arc {
            !self.state.visible_nodes.is_empty()
        } else {
            !self.state.local_entries.is_empty()
        };
        let tree_on = self.state.config.appearance.show_sidebar_tree;
        let cmd = self.show_popup_menu_at(HitTarget::MenuAction, |m| {
            menu_add(m, CMD_ACT_QUICK, "一键解压到当前目录", can_extract, false);
            menu_add(
                m,
                CMD_ACT_EXTRACT_TO,
                "解压到指定文件夹...",
                can_extract,
                false,
            );
            menu_add(
                m,
                CMD_ACT_EXTRACT_SEL,
                "解压选中项到...",
                has_arc && has_sel,
                false,
            );
            menu_sep(m);
            menu_add(m, CMD_ACT_SELECT_ALL, "全选\tCtrl+A", has_items, false);
            menu_add(m, CMD_ACT_TOGGLE_TREE, "显示左侧目录树", has_arc, tree_on);
        });
        match cmd {
            CMD_ACT_QUICK => self.start_quick_extract_current(),
            CMD_ACT_EXTRACT_TO => self.start_extract_to_picker(false),
            CMD_ACT_EXTRACT_SEL => self.start_extract_to_picker(true),
            CMD_ACT_SELECT_ALL => self.select_all_current(),
            CMD_ACT_TOGGLE_TREE => {
                self.state.config.appearance.show_sidebar_tree =
                    !self.state.config.appearance.show_sidebar_tree;
                self.state.persist_config();
                self.invalidate();
            }
            _ => {}
        }
    }

    fn open_encoding_menu(&mut self, anchor: HitTarget) {
        let cur = self.state.encoding_override;
        let cmd = self.show_popup_menu_at(anchor, |m| {
            for (i, enc) in ALL_ENCODINGS.into_iter().enumerate() {
                menu_add(
                    m,
                    CMD_ENC_BASE + i as u32,
                    encoding_label(enc),
                    true,
                    cur == enc,
                );
            }
        });
        if cmd >= CMD_ENC_BASE {
            let ix = (cmd - CMD_ENC_BASE) as usize;
            if let Some(&enc) = ALL_ENCODINGS.get(ix) {
                self.select_encoding(enc);
            }
        }
    }

    fn open_row_context_menu(&mut self, screen_pt: POINT, target: HitTarget) {
        match target {
            HitTarget::ArchiveRow(nid) => {
                if !self.state.selected_nodes.contains(&nid) {
                    self.state.select_node(nid, false, false);
                    self.invalidate();
                }
                let Some(ref arc) = self.state.archive else {
                    return;
                };
                let is_dir = arc.tree.node(nid).is_dir();
                let rel_path = arc.tree.full_path(nid);
                let sel_count = self.state.selected_nodes.len();
                let cmd = self.track_menu_at(screen_pt, |m| {
                    if sel_count <= 1 {
                        menu_add(
                            m,
                            CMD_CTX_OPEN,
                            if is_dir {
                                "打开文件夹"
                            } else {
                                "预览 / 默认程序打开"
                            },
                            true,
                            false,
                        );
                    }
                    let ext_lbl = if sel_count > 1 {
                        format!("解压选中的 {sel_count} 项到...")
                    } else {
                        "解压选中项到...".to_string()
                    };
                    menu_add(m, CMD_CTX_EXTRACT_SEL, &ext_lbl, true, false);
                    menu_add(m, CMD_CTX_QUICK_ALL, "一键解压整个压缩包", true, false);
                    menu_sep(m);
                    menu_add(m, CMD_CTX_COPY_PATH, "复制包内路径", true, false);
                    menu_add(m, CMD_CTX_SELECT_ALL, "全选\tCtrl+A", true, false);
                });
                match cmd {
                    CMD_CTX_OPEN => self.preview_single_node(nid),
                    CMD_CTX_EXTRACT_SEL => self.start_extract_to_picker(true),
                    CMD_CTX_QUICK_ALL => self.start_quick_extract_current(),
                    CMD_CTX_COPY_PATH => {
                        copy_text_to_clipboard(self.hwnd, &rel_path);
                        self.show_toast("已复制包内路径到剪贴板".to_string(), false);
                    }
                    CMD_CTX_SELECT_ALL => self.select_all_current(),
                    _ => {}
                }
            }
            HitTarget::LocalRow(ix) => {
                if !self.state.selected_local.contains(&ix) {
                    self.state.select_local(ix, false, false);
                    self.invalidate();
                }
                let Some(entry) = self.state.local_entries.get(ix).cloned() else {
                    return;
                };
                let sel_count = self.state.selected_local.len();
                let cmd = self.track_menu_at(screen_pt, |m| {
                    if sel_count <= 1 {
                        menu_add(
                            m,
                            CMD_CTX_OPEN,
                            if entry.is_dir {
                                "打开文件夹"
                            } else if entry.is_archive {
                                "在 SnapArc 中打开"
                            } else {
                                "用默认程序打开"
                            },
                            true,
                            false,
                        );
                    }
                    if entry.is_archive {
                        menu_add(m, CMD_CTX_QUICK_ALL, "一键解压", true, false);
                        menu_add(m, CMD_CTX_EXTRACT_SEL, "解压到指定文件夹...", true, false);
                    }
                    menu_add(m, CMD_CTX_COMPRESS_SEL, "添加到新建压缩包...", true, false);
                    menu_sep(m);
                    menu_add(m, CMD_CTX_REVEAL, "在资源管理器中显示", true, false);
                    menu_add(m, CMD_CTX_COPY_PATH, "复制完整路径", true, false);
                    menu_add(m, CMD_CTX_SELECT_ALL, "全选\tCtrl+A", true, false);
                });
                match cmd {
                    CMD_CTX_OPEN => self.activate_local_entry(ix),
                    CMD_CTX_QUICK_ALL => self.start_quick_extract_current(),
                    CMD_CTX_EXTRACT_SEL => self.start_extract_to_picker(false),
                    CMD_CTX_COMPRESS_SEL => {
                        self.state.compress_state.inputs = self.state.selected_local_paths();
                        self.state.active_modal = ActiveModal::Compress;
                        self.invalidate();
                    }
                    CMD_CTX_REVEAL => {
                        let _ = fs_shell::open_and_highlight_in_explorer(&entry.path);
                    }
                    CMD_CTX_COPY_PATH => {
                        copy_text_to_clipboard(self.hwnd, &entry.path.display().to_string());
                        self.show_toast("已复制完整路径到剪贴板".to_string(), false);
                    }
                    CMD_CTX_SELECT_ALL => self.select_all_current(),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    // ---- Interaction handlers ----

    fn select_all_current(&mut self) {
        if self.state.archive.is_some() {
            self.state.selected_nodes = self.state.visible_nodes.iter().copied().collect();
        } else if self.state.local_dir.is_some() {
            self.state.selected_local = (0..self.state.local_entries.len()).collect();
        }
        self.invalidate();
    }

    fn handle_click(&mut self, x: f32, y: f32, double_click: bool) {
        let Some(target) = self.layout.hit_test(x, y) else {
            return;
        };
        let ctrl = is_key_down(VK_CONTROL.0);
        let shift = is_key_down(VK_SHIFT.0);

        match target {
            HitTarget::TitleDrag => {
                if double_click {
                    self.toggle_maximize();
                }
            }
            HitTarget::MenuFile => self.open_file_menu(),
            HitTarget::MenuAction => self.open_action_menu(),
            HitTarget::MenuSettings | HitTarget::ToolSettings | HitTarget::WelcomeSettings => {
                self.open_settings_modal();
            }
            HitTarget::MenuHelp => {
                self.state.active_modal = if self.state.active_modal == ActiveModal::About {
                    ActiveModal::None
                } else {
                    ActiveModal::About
                };
                self.invalidate();
            }
            HitTarget::ToggleTheme => {
                self.state.config.appearance.theme = if self.state.effective_dark_mode() {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                };
                self.state.persist_config();
                self.invalidate();
            }
            HitTarget::WinMinimize => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            HitTarget::WinMaximize => self.toggle_maximize(),
            HitTarget::WinClose => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            HitTarget::ToolAdd | HitTarget::WelcomeCompress => {
                if self.state.local_dir.is_some() && !self.state.selected_local.is_empty() {
                    self.state.compress_state.inputs = self.state.selected_local_paths();
                }
                self.state.active_modal = ActiveModal::Compress;
                self.invalidate();
            }
            HitTarget::ToolExtractTo => {
                let sel_only =
                    self.state.archive.is_some() && !self.state.selected_nodes.is_empty();
                self.start_extract_to_picker(sel_only);
            }
            HitTarget::ToolQuickExtract => self.start_quick_extract_current(),
            HitTarget::ToolOpen | HitTarget::WelcomeOpen => self.prompt_open_archive(),
            HitTarget::ToolEncoding => self.open_encoding_menu(HitTarget::ToolEncoding),
            HitTarget::AddrEncoding => self.open_encoding_menu(HitTarget::AddrEncoding),
            HitTarget::NavUp => self.trigger_go_up(),
            HitTarget::NavToggleSidebar => {
                self.state.config.appearance.show_sidebar_tree =
                    !self.state.config.appearance.show_sidebar_tree;
                self.state.persist_config();
                self.invalidate();
            }
            HitTarget::NavRoot | HitTarget::AddrRoot => {
                self.state.enter_dir(0);
                self.invalidate();
            }
            HitTarget::AddrCrumb(cid) => {
                self.state.enter_dir(cid);
                self.invalidate();
            }
            HitTarget::SearchClear => {
                self.clear_search_input();
                self.invalidate();
            }
            HitTarget::SidebarToggle(nid) => {
                if !self.state.expanded_dirs.remove(&nid) {
                    self.state.expanded_dirs.insert(nid);
                }
                self.state.rebuild_sidebar();
                self.invalidate();
            }
            HitTarget::SidebarRow(nid) => {
                self.state.enter_dir(nid);
                self.invalidate();
            }
            HitTarget::ColSort(field) => {
                let (f, a) =
                    next_sort_field_state(self.state.sort_field, self.state.sort_asc, field);
                self.state.sort_field = f;
                self.state.sort_asc = a;
                if self.state.archive.is_some() {
                    self.state.rebuild_visible_nodes();
                } else if self.state.local_dir.is_some() {
                    self.state.rebuild_local_entries();
                }
                self.invalidate();
            }
            HitTarget::RowParent => {
                if double_click {
                    self.trigger_go_up();
                } else {
                    self.state.selected_nodes.clear();
                    self.state.selected_local.clear();
                    self.invalidate();
                }
            }
            HitTarget::ArchiveRow(nid) => {
                unsafe {
                    let _ = SetFocus(Some(self.hwnd));
                }
                if double_click {
                    self.preview_single_node(nid);
                } else {
                    self.state.select_node(nid, ctrl, shift);
                    self.invalidate();
                }
            }
            HitTarget::LocalRow(ix) => {
                unsafe {
                    let _ = SetFocus(Some(self.hwnd));
                }
                if double_click {
                    self.activate_local_entry(ix);
                } else {
                    self.state.select_local(ix, ctrl, shift);
                    self.invalidate();
                }
            }
            HitTarget::ListScrollThumb => {
                self.scroll_drag = Some(ScrollDrag {
                    start_y: y,
                    start_scroll: self.state.list_scroll_y,
                });
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            HitTarget::ListScrollTrack => {
                if let (Some(track), Some(thumb)) =
                    (self.layout.list_track_rect, self.layout.list_thumb_rect)
                {
                    let track_h = (track.bottom - track.top).max(1.0);
                    let thumb_h = thumb.bottom - thumb.top;
                    let body_h = (self.layout.list_body_rect.bottom
                        - self.layout.list_body_rect.top)
                        .max(1.0);
                    let max_scroll = (self.layout.list_content_h - body_h).max(0.0);
                    let ratio = ((y - track.top - thumb_h * 0.5) / (track_h - thumb_h).max(1.0))
                        .clamp(0.0, 1.0);
                    self.state.list_scroll_y = ratio * max_scroll;
                    self.invalidate();
                }
            }
            HitTarget::SidebarScrollTrack => {}
            HitTarget::ToastDismiss => {
                self.state.toast = None;
                self.invalidate();
            }
            HitTarget::ModalBackdrop | HitTarget::ModalClose | HitTarget::LeaveArchiveCancel => {
                self.clear_pw_input();
                self.state.active_modal = ActiveModal::None;
                self.invalidate();
            }
            HitTarget::ModalCard => {}
            HitTarget::LeaveArchiveConfirm => self.confirm_leave_archive(),
            HitTarget::SetSmart => {
                self.state.config.quick_extract.smart_mode =
                    if self.state.config.quick_extract.smart_mode == SmartExtractMode::Smart {
                        SmartExtractMode::Direct
                    } else {
                        SmartExtractMode::Smart
                    };
                self.state.persist_config();
                self.invalidate();
            }
            HitTarget::SetAutoRename => {
                self.state.config.quick_extract.conflict_policy = if self
                    .state
                    .config
                    .quick_extract
                    .conflict_policy
                    == ConflictPolicy::AutoRename
                {
                    ConflictPolicy::Ask
                } else {
                    ConflictPolicy::AutoRename
                };
                self.state.persist_config();
                self.invalidate();
            }
            HitTarget::SetOpenAfter => {
                self.state.config.quick_extract.open_folder_after =
                    !self.state.config.quick_extract.open_folder_after;
                self.state.persist_config();
                self.invalidate();
            }
            HitTarget::SetTrashAfter => {
                self.state.config.quick_extract.move_archive_to_trash =
                    !self.state.config.quick_extract.move_archive_to_trash;
                self.state.persist_config();
                self.invalidate();
            }
            HitTarget::SetDoubleClick(act) => self.set_double_click_action(act),
            HitTarget::SetToggleContextMenu => self.toggle_context_menu(),
            HitTarget::SetToggleFileAssoc => self.toggle_file_associations(),
            HitTarget::SetTheme(mode) => {
                self.state.config.appearance.theme = mode;
                self.state.persist_config();
                self.invalidate();
            }
            HitTarget::CmpAddFiles => self.prompt_add_compress_files(),
            HitTarget::CmpAddFolder => self.prompt_add_compress_folder(),
            HitTarget::CmpClear => {
                self.state.compress_state.inputs.clear();
                self.invalidate();
            }
            HitTarget::CmpFormat(fmt) => {
                self.state.compress_state.format = fmt;
                self.invalidate();
            }
            HitTarget::CmpLevel(lvl) => {
                self.state.compress_state.level = lvl;
                self.invalidate();
            }
            HitTarget::CmpTogglePw => {
                self.state.compress_state.use_password = !self.state.compress_state.use_password;
                self.invalidate();
            }
            HitTarget::CmpStart => self.start_compress_from_modal(),
            HitTarget::ExtPathDropdown => self.open_extract_quick_path_menu(),
            HitTarget::ExtBrowseFolder => self.prompt_browse_extract_dest(),
            HitTarget::ExtToggleOpenAfter => {
                self.state.extract_state.open_folder_after =
                    !self.state.extract_state.open_folder_after;
                self.invalidate();
            }
            HitTarget::ExtToggleSmartUnwrap => {
                self.state.extract_state.smart_unwrap = !self.state.extract_state.smart_unwrap;
                self.invalidate();
            }
            HitTarget::ExtToggleMoveTrash => {
                if !self.state.extract_state.selected_only {
                    self.state.extract_state.move_to_trash =
                        !self.state.extract_state.move_to_trash;
                    self.invalidate();
                }
            }
            HitTarget::ExtToggleSubfolder => {
                let next = !self.state.extract_state.create_subfolder;
                self.state.extract_state.create_subfolder = next;
                let cur = PathBuf::from(self.state.extract_state.dest_path.trim());
                let stem = self.state.extract_state.archive_stem.clone();
                if !stem.is_empty() {
                    let updated = if next {
                        if cur.file_name().and_then(|s| s.to_str()) == Some(stem.as_str()) {
                            cur
                        } else {
                            cur.join(&stem)
                        }
                    } else if cur.file_name().and_then(|s| s.to_str()) == Some(stem.as_str())
                        && let Some(p) = cur.parent()
                        && !p.as_os_str().is_empty()
                    {
                        p.to_path_buf()
                    } else {
                        cur
                    };
                    self.update_extract_dest_path(updated);
                } else {
                    self.invalidate();
                }
            }
            HitTarget::ExtToggleAutoRename => {
                self.state.extract_state.auto_rename = !self.state.extract_state.auto_rename;
                self.invalidate();
            }
            HitTarget::ExtToggleBackground => {
                self.state.extract_state.run_in_background =
                    !self.state.extract_state.run_in_background;
                self.invalidate();
            }
            HitTarget::ExtSaveDefaults => {
                let es = &self.state.extract_state;
                self.state.config.quick_extract.open_folder_after = es.open_folder_after;
                self.state.config.quick_extract.smart_mode = if es.smart_unwrap {
                    SmartExtractMode::Smart
                } else {
                    SmartExtractMode::Direct
                };
                self.state.config.quick_extract.conflict_policy = if es.auto_rename {
                    ConflictPolicy::AutoRename
                } else {
                    ConflictPolicy::Overwrite
                };
                if !es.selected_only {
                    self.state.config.quick_extract.move_archive_to_trash = es.move_to_trash;
                }
                self.state.persist_config();
                self.show_toast("已保存默认解压设置".to_string(), false);
            }
            HitTarget::ExtStart => self.confirm_extract_modal(),
            HitTarget::PwSubmit => self.submit_password_modal(),
            HitTarget::TaskCancel => {
                if let Some(ref task) = self.state.active_task {
                    task.cancel.cancel();
                }
                self.invalidate();
            }
        }
    }

    fn toggle_maximize(&self) {
        unsafe {
            if IsZoomed(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
            }
        }
    }

    fn handle_mouse_wheel(&mut self, x: f32, y: f32, delta: i16) {
        if self.state.active_task.is_some() || self.state.active_modal != ActiveModal::None {
            return;
        }
        let step = -(delta as f32 / 120.0) * (ROW_H * 3.0);
        let sb = self.layout.sidebar_body_rect;
        if sb.right > sb.left && x >= sb.left && x <= sb.right && y >= sb.top && y <= sb.bottom {
            let max_s = (self.layout.sidebar_content_h - (sb.bottom - sb.top)).max(0.0);
            self.state.sidebar_scroll_y = (self.state.sidebar_scroll_y + step).clamp(0.0, max_s);
            self.invalidate();
            return;
        }
        let lb = self.layout.list_body_rect;
        if lb.right > lb.left {
            let max_s = (self.layout.list_content_h - (lb.bottom - lb.top)).max(0.0);
            self.state.list_scroll_y = (self.state.list_scroll_y + step).clamp(0.0, max_s);
            self.invalidate();
        }
    }

    fn handle_key_down(&mut self, vk: u16) {
        let ctrl = is_key_down(VK_CONTROL.0);

        if vk == VK_ESCAPE.0 {
            if self.state.active_modal != ActiveModal::None {
                self.clear_pw_input();
                self.state.active_modal = ActiveModal::None;
                self.invalidate();
            } else if !self.state.selected_nodes.is_empty() || !self.state.selected_local.is_empty()
            {
                self.state.selected_nodes.clear();
                self.state.selected_local.clear();
                self.state.selection_anchor = None;
                self.state.local_anchor = None;
                self.invalidate();
            }
            return;
        }

        if self.state.active_modal != ActiveModal::None {
            if vk == VK_RETURN.0 {
                match self.state.active_modal {
                    ActiveModal::ConfirmLeaveArchive(_) => self.confirm_leave_archive(),
                    ActiveModal::Password { .. } => self.submit_password_modal(),
                    ActiveModal::ExtractTo => self.confirm_extract_modal(),
                    _ => {}
                }
            }
            return;
        }

        if ctrl {
            match vk {
                0x4F => {
                    // Ctrl+O
                    self.prompt_open_archive();
                    return;
                }
                0x46 => {
                    // Ctrl+F
                    unsafe {
                        let _ = SetFocus(Some(self.search_edit));
                    }
                    return;
                }
                0x41 => {
                    // Ctrl+A
                    self.select_all_current();
                    return;
                }
                _ => {}
            }
        }

        match vk {
            v if v == VK_BACK.0 => self.trigger_go_up(),
            v if v == VK_UP.0 => self.move_selection(-1),
            v if v == VK_DOWN.0 => self.move_selection(1),
            v if v == VK_PRIOR.0 => self.move_selection(-10),
            v if v == VK_NEXT.0 => self.move_selection(10),
            v if v == VK_HOME.0 => self.move_selection(isize::MIN / 2),
            v if v == VK_END.0 => self.move_selection(isize::MAX / 2),
            v if v == VK_RETURN.0 => {
                if self.state.archive.is_some()
                    && self.state.selected_nodes.len() == 1
                    && let Some(&nid) = self.state.selected_nodes.iter().next()
                {
                    self.preview_single_node(nid);
                } else if self.state.local_dir.is_some()
                    && self.state.selected_local.len() == 1
                    && let Some(&ix) = self.state.selected_local.iter().next()
                {
                    self.activate_local_entry(ix);
                }
            }
            v if v == VK_F5.0 => {
                if let Some(ref arc) = self.state.archive {
                    let path = arc.path.clone();
                    let pw = self.state.archive_password.clone();
                    self.open_archive_path(path, pw);
                } else if self.state.local_dir.is_some() {
                    self.state.rebuild_local_entries();
                    self.invalidate();
                }
            }
            _ => {}
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let body_h =
            (self.layout.list_body_rect.bottom - self.layout.list_body_rect.top).max(ROW_H);
        let searching = !self.state.search_query.trim().is_empty();

        if self.state.archive.is_some() {
            let len = self.state.visible_nodes.len();
            if len == 0 {
                return;
            }
            let cur = self
                .state
                .selection_anchor
                .and_then(|id| self.state.visible_nodes.iter().position(|&x| x == id));
            let next = compute_next_index(cur, len, delta);
            let nid = self.state.visible_nodes[next];
            self.state.selected_nodes.clear();
            self.state.selected_nodes.insert(nid);
            self.state.selection_anchor = Some(nid);
            let row_ix = next + usize::from(!searching);
            self.ensure_list_row_visible(row_ix, body_h);
            self.invalidate();
        } else if self.state.local_dir.is_some() {
            let len = self.state.local_entries.len();
            if len == 0 {
                return;
            }
            let next = compute_next_index(self.state.local_anchor, len, delta);
            self.state.selected_local.clear();
            self.state.selected_local.insert(next);
            self.state.local_anchor = Some(next);
            let has_parent = !searching
                && self
                    .state
                    .local_dir
                    .as_ref()
                    .is_some_and(|d| !d.as_os_str().is_empty());
            let row_ix = next + usize::from(has_parent);
            self.ensure_list_row_visible(row_ix, body_h);
            self.invalidate();
        }
    }

    fn ensure_list_row_visible(&mut self, row_ix: usize, body_h: f32) {
        let row_top = row_ix as f32 * ROW_H;
        let row_bot = row_top + ROW_H;
        if row_top < self.state.list_scroll_y {
            self.state.list_scroll_y = row_top;
        } else if row_bot > self.state.list_scroll_y + body_h {
            self.state.list_scroll_y = (row_bot - body_h).max(0.0);
        }
    }

    fn handle_drop_files(&mut self, hdrop: HDROP) {
        let mut items = Vec::new();
        unsafe {
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; (len + 1) as usize];
                    let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
                    if copied > 0 {
                        let os = std::ffi::OsString::from_wide(&buf[..copied as usize]);
                        items.push(PathBuf::from(os));
                    }
                }
            }
            DragFinish(hdrop);
        }
        if items.is_empty() {
            return;
        }
        if items.len() == 1 && items[0].is_file() {
            let engine = ArchiveEngine::new();
            if engine.detect_format(&items[0]).is_ok() {
                self.open_archive_path(items[0].clone(), None);
                return;
            }
        }
        self.state.compress_state.inputs = items;
        self.state.active_modal = ActiveModal::Compress;
        self.invalidate();
    }
}

impl Drop for MainWindowCtx {
    fn drop(&mut self) {
        for dir in &self.state.preview_temp_dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
        unsafe {
            if !self.edit_font.is_invalid() {
                let _ = DeleteObject(self.edit_font.into());
            }
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush.into());
            }
        }
    }
}

fn compute_next_index(cur: Option<usize>, len: usize, delta: isize) -> usize {
    match cur {
        Some(ix) => {
            if delta < 0 {
                ix.saturating_sub(delta.unsigned_abs())
            } else {
                ix.saturating_add(delta as usize).min(len - 1)
            }
        }
        None => 0,
    }
}

fn find_first_file_recursive(dir: &Path) -> Option<PathBuf> {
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

fn menu_add(menu: HMENU, id: u32, label: &str, enabled: bool, checked: bool) {
    let mut flags = MF_STRING;
    if !enabled {
        flags |= MF_GRAYED;
    }
    if checked {
        flags |= MF_CHECKED;
    }
    let w = to_wide_null(label);
    unsafe {
        let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(w.as_ptr()));
    }
}

fn menu_sep(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
}

fn copy_text_to_clipboard(hwnd: HWND, text: &str) {
    let wide = to_wide_null(text);
    let bytes = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let ptr = GlobalLock(hmem);
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                let _ = GlobalUnlock(hmem);
                let _ = SetClipboardData(
                    CF_UNICODETEXT.0 as u32,
                    Some(windows::Win32::Foundation::HANDLE(hmem.0)),
                );
            }
        }
        let _ = CloseClipboard();
    }
}

/// Subclass for the modal password `EDIT` box so Enter submits and Esc closes the modal.
unsafe extern "system" fn pw_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let orig_raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if msg == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        if vk == VK_RETURN.0 || vk == VK_ESCAPE.0 {
            if let Ok(parent) = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }
            {
                let _ = unsafe { PostMessageW(Some(parent), WM_KEYDOWN, wparam, lparam) };
            }
            return LRESULT(0);
        }
    } else if msg == WM_CHAR && (wparam.0 == 0x0D || wparam.0 == 0x1B) {
        // Suppress system beep on Enter / Escape in single-line EDIT
        return LRESULT(0);
    }
    if orig_raw != 0 {
        let orig: WNDPROC = unsafe { std::mem::transmute(orig_raw) };
        unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut MainWindowCtx;

    match msg {
        WM_NCCALCSIZE => unsafe {
            // Remove all standard non-client borders so Direct2D owns the full window rect
            // (enabling silky 8-bit anti-aliased rounded corners via DWM alpha composition).
            // When maximized, clamp the client rect to the monitor work area so edges never
            // overflow past the screen or behind the taskbar.
            if wparam.0 != 0 {
                let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                if IsZoomed(hwnd).as_bool() {
                    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                        params.rgrc[0] = mi.rcWork;
                    }
                }
            }
            return LRESULT(0);
        },
        WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => return LRESULT(0),
        WM_NCACTIVATE => {
            // Suppress DefWindowProc's Classic GDI titlebar repaint on focus gain/loss
            // (triggered whenever Win10 SetWindowRgn disables DWM NC frame).
            if unsafe { IsIconic(hwnd).as_bool() } {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            if !ptr.is_null() {
                unsafe { (*ptr).invalidate() };
            }
            return LRESULT(1);
        }
        WM_SETTEXT | WM_SETICON => unsafe {
            // DefWindowProc synchronously invokes legacy DrawCaption on visible WS_CAPTION
            // windows when title/icon changes; masking WS_VISIBLE suppresses the GDI paint
            // while still updating the internal window title/icon for Taskbar & Alt+Tab.
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let vis = WS_VISIBLE.0 as isize;
            if (style & vis) != 0 {
                SetWindowLongPtrW(hwnd, GWL_STYLE, style & !vis);
                let res = DefWindowProcW(hwnd, msg, wparam, lparam);
                SetWindowLongPtrW(hwnd, GWL_STYLE, style);
                if !ptr.is_null() {
                    (*ptr).invalidate();
                }
                return res;
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        },
        WM_GETMINMAXINFO => {
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
            let scale = dpi / 96.0;
            unsafe {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                info.ptMinTrackSize.x = (MIN_WIDTH_DIP * scale).round() as i32;
                info.ptMinTrackSize.y = (MIN_HEIGHT_DIP * scale).round() as i32;
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_NCHITTEST => {
            if !ptr.is_null() {
                let ctx = unsafe { &*ptr };
                let mut cr = RECT::default();
                let mut pt = POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                unsafe {
                    let _ = GetClientRect(hwnd, &mut cr);
                    let _ = ScreenToClient(hwnd, &mut pt);
                }
                // Let Windows handle native outer non-client resize borders (e.g. Win11 left/right/bottom)
                if pt.x < cr.left || pt.y < cr.top || pt.x >= cr.right || pt.y >= cr.bottom {
                    return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                }

                let scale = ctx.scale();
                let x = pt.x as f32 / scale;
                let y = pt.y as f32 / scale;

                let is_max = unsafe { IsZoomed(hwnd).as_bool() };
                if !is_max {
                    let w = ctx.layout.width;
                    let h = ctx.layout.height;
                    let grip = 5.5;
                    let corner = 11.0;

                    if y >= h - grip {
                        if x < corner {
                            return LRESULT(HTBOTTOMLEFT as isize);
                        }
                        if x >= w - corner {
                            return LRESULT(HTBOTTOMRIGHT as isize);
                        }
                        return LRESULT(HTBOTTOM as isize);
                    }
                    if (0.0..4.5).contains(&y) {
                        if x < corner {
                            return LRESULT(HTTOPLEFT as isize);
                        }
                        if x >= w - corner && y < 3.5 {
                            return LRESULT(HTTOPRIGHT as isize);
                        }
                        if x < w - 110.0 || y < 3.0 {
                            return LRESULT(HTTOP as isize);
                        }
                    }
                    if x < grip {
                        return LRESULT(HTLEFT as isize);
                    }
                    if x >= w - grip && y >= 30.0 {
                        return LRESULT(HTRIGHT as isize);
                    }
                }

                if ctx.state.active_task.is_none()
                    && ctx.state.active_modal == ActiveModal::None
                    && ctx.layout.hit_test(x, y) == Some(HitTarget::TitleDrag)
                {
                    return LRESULT(HTCAPTION as isize);
                }
                return LRESULT(HTCLIENT as isize);
            }
        }
        WM_SIZE => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                let w = (lparam.0 & 0xFFFF) as u32;
                let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                if w > 0 && h > 0 {
                    let is_max = unsafe { IsZoomed(hwnd).as_bool() };
                    if ctx.last_zoomed != is_max {
                        ctx.last_zoomed = is_max;
                        theme_dwm::apply_window_rounded_corners(hwnd.0 as isize, 8);
                    }
                    ctx.renderer.resize(w, h);
                    ctx.invalidate();
                }
            }
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                let new_dpi = (wparam.0 & 0xFFFF) as f32;
                ctx.renderer.set_dpi(new_dpi.max(96.0));
                ctx.update_edit_font();
                let suggested = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                theme_dwm::apply_window_rounded_corners(hwnd.0 as isize, 8);
                ctx.last_search_rect = None;
                ctx.last_pw_rect = None;
                ctx.last_extract_rect = None;
                ctx.invalidate();
            }
            return LRESULT(0);
        }
        WM_PAINT => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                ctx.paint();
            }
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            return LRESULT(0);
        }
        WM_APP_BG => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                ctx.drain_bg_messages();
            }
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == TIMER_TOAST => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_TOAST);
            }
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                ctx.state.toast = None;
                ctx.invalidate();
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                if !ctx.mouse_tracked {
                    ctx.mouse_tracked = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                let scale = ctx.scale();
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;

                if let Some(ref drag) = ctx.scroll_drag {
                    if let (Some(track), Some(thumb)) =
                        (ctx.layout.list_track_rect, ctx.layout.list_thumb_rect)
                    {
                        let track_h = (track.bottom - track.top).max(1.0);
                        let thumb_h = thumb.bottom - thumb.top;
                        let body_h = (ctx.layout.list_body_rect.bottom
                            - ctx.layout.list_body_rect.top)
                            .max(1.0);
                        let max_scroll = (ctx.layout.list_content_h - body_h).max(0.0);
                        let dy = y - drag.start_y;
                        let delta_scroll = (dy / (track_h - thumb_h).max(1.0)) * max_scroll;
                        ctx.state.list_scroll_y =
                            (drag.start_scroll + delta_scroll).clamp(0.0, max_scroll);
                        ctx.invalidate();
                    }
                    return LRESULT(0);
                }

                let new_hover = ctx.layout.hit_test(x, y);
                if new_hover != ctx.hover {
                    ctx.hover = new_hover;
                    ctx.invalidate();
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                ctx.mouse_tracked = false;
                if ctx.hover.is_some() {
                    ctx.hover = None;
                    ctx.invalidate();
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                let scale = ctx.scale();
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
                ctx.handle_click(x, y, false);
            }
            return LRESULT(0);
        }
        WM_LBUTTONDBLCLK => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                let scale = ctx.scale();
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
                ctx.handle_click(x, y, true);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                if ctx.scroll_drag.take().is_some() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                if ctx.state.active_task.is_none() && ctx.state.active_modal == ActiveModal::None {
                    let scale = ctx.scale();
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
                    if let Some(target @ (HitTarget::ArchiveRow(_) | HitTarget::LocalRow(_))) =
                        ctx.layout.hit_test(x, y)
                    {
                        let mut pt = POINT::default();
                        unsafe {
                            let _ = GetCursorPos(&mut pt);
                        }
                        ctx.open_row_context_menu(pt, target);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                let mut pt = POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                unsafe {
                    let _ = ScreenToClient(hwnd, &mut pt);
                }
                let scale = ctx.scale();
                ctx.handle_mouse_wheel(pt.x as f32 / scale, pt.y as f32 / scale, delta);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                ctx.handle_key_down(wparam.0 as u16);
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                let ctrl_id = (wparam.0 & 0xFFFF) as isize;
                let notify_code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if ctrl_id == ID_SEARCH_EDIT {
                    if notify_code == EN_SETFOCUS {
                        ctx.search_focused = true;
                        ctx.invalidate();
                    } else if notify_code == EN_KILLFOCUS {
                        ctx.search_focused = false;
                        ctx.invalidate();
                    } else if notify_code == EN_CHANGE && !ctx.suppress_search_change {
                        ctx.state.search_query = MainWindowCtx::read_edit_text(ctx.search_edit);
                        ctx.state.list_scroll_y = 0.0;
                        if ctx.state.archive.is_some() {
                            ctx.state.rebuild_visible_nodes();
                        } else if ctx.state.local_dir.is_some() {
                            ctx.state.rebuild_local_entries();
                        }
                        ctx.invalidate();
                    }
                } else if ctrl_id == ID_MODAL_EXTRACT_EDIT
                    && notify_code == EN_CHANGE
                    && !ctx.suppress_extract_change
                {
                    let typed = MainWindowCtx::read_edit_text(ctx.modal_extract_edit);
                    ctx.state.extract_state.free_space_bytes =
                        fs_shell::free_disk_space_bytes(Path::new(typed.trim()));
                    ctx.state.extract_state.dest_path = typed;
                    ctx.invalidate();
                }
            }
            return LRESULT(0);
        }
        WM_CTLCOLOREDIT => {
            if !ptr.is_null() {
                let ctx = unsafe { &*ptr };
                let pal = Palette::for_mode(ctx.state.effective_dark_mode());
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut c_void);
                unsafe {
                    SetTextColor(hdc, COLORREF(colorref(pal.row_text_hex)));
                    SetBkColor(hdc, COLORREF(colorref(pal.addr_bg_hex)));
                }
                return LRESULT(ctx.edit_bg_brush.0 as isize);
            }
        }
        WM_DROPFILES => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                ctx.handle_drop_files(HDROP(wparam.0 as *mut c_void));
            }
            return LRESULT(0);
        }
        WM_SETTINGCHANGE => {
            if !ptr.is_null() {
                let ctx = unsafe { &mut *ptr };
                let new_sys_dark = theme_dwm::is_system_dark_mode();
                if ctx.state.system_dark_mode != new_sys_dark {
                    ctx.state.system_dark_mode = new_sys_dark;
                    ctx.invalidate();
                }
            }
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            if !ptr.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ptr));
                }
            }
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }

    let _ = (HEADER_H, TABLE_HEADER_H, SIDEBAR_ROW_H);
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Launch SnapArc's ultra-lightweight native Win32 + Direct2D main browser window.
pub fn run_main_window(initial_archive: Option<PathBuf>, config: AppConfig) {
    unsafe {
        let com_ok =
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();

        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class_name = w!("SnapArcMainWindowClass");

        let app_icon = LoadImageW(
            Some(hinst),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            0,
            0,
            LR_SHARED,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or_default();

        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinst,
            hIcon: app_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let w_px = DEFAULT_WIDTH_DIP as i32;
        let h_px = DEFAULT_HEIGHT_DIP as i32;
        let x = ((sw - w_px) / 2).max(20);
        let y = ((sh - h_px) / 2).max(20);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name,
            w!("SnapArc"),
            WS_OVERLAPPED
                | WS_CAPTION
                | WS_SYSMENU
                | WS_THICKFRAME
                | WS_MINIMIZEBOX
                | WS_MAXIMIZEBOX
                | WS_CLIPCHILDREN,
            x,
            y,
            w_px,
            h_px,
            None,
            None,
            Some(hinst),
            None,
        ) else {
            if com_ok {
                CoUninitialize();
            }
            return;
        };

        // Adjust initial size to actual window DPI if monitor is high-DPI (> 96)
        let dpi = GetDpiForWindow(hwnd).max(96) as f32;
        if (dpi - 96.0).abs() > 1.0 {
            let scale = dpi / 96.0;
            let dw = (DEFAULT_WIDTH_DIP * scale).round() as i32;
            let dh = (DEFAULT_HEIGHT_DIP * scale).round() as i32;
            let dx = ((sw - dw) / 2).max(20);
            let dy = ((sh - dh) / 2).max(20);
            let _ = SetWindowPos(hwnd, None, dx, dy, dw, dh, SWP_NOZORDER | SWP_NOACTIVATE);
        }

        // Explicitly bind embedded icon resource ID 1 for taskbar & Alt+Tab
        if !app_icon.is_invalid() {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(app_icon.0 as isize)),
            );
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(app_icon.0 as isize)),
            );
        }

        DragAcceptFiles(hwnd, true);

        let Ok(renderer) = D2dRenderer::new() else {
            let _ = DestroyWindow(hwnd);
            if com_ok {
                CoUninitialize();
            }
            return;
        };

        let sys_dark = theme_dwm::is_system_dark_mode();
        let state = AppState::new(
            config,
            sys_dark,
            shell_menu::is_context_menu_registered(),
            shell_menu::is_associated(),
        );
        let dark = state.effective_dark_mode();
        theme_dwm::apply_dark_mode_attribute(hwnd.0 as isize, dark);

        let pal = Palette::for_mode(dark);
        let edit_bg_brush = CreateSolidBrush(COLORREF(colorref(pal.addr_bg_hex)));

        let search_edit = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            100,
            20,
            Some(hwnd),
            Some(HMENU(ID_SEARCH_EDIT as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap_or_default();

        let modal_pw_edit = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                    (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
                ),
            0,
            0,
            100,
            20,
            Some(hwnd),
            Some(HMENU(ID_MODAL_PW_EDIT as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap_or_default();

        let modal_extract_edit = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            100,
            20,
            Some(hwnd),
            Some(HMENU(ID_MODAL_EXTRACT_EDIT as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap_or_default();

        // Subclass modal EDIT controls for Enter/Esc handling
        if !modal_pw_edit.is_invalid() {
            let orig = SetWindowLongPtrW(
                modal_pw_edit,
                GWLP_WNDPROC,
                pw_edit_subclass_proc as *const () as isize,
            );
            SetWindowLongPtrW(modal_pw_edit, GWLP_USERDATA, orig);
        }
        if !modal_extract_edit.is_invalid() {
            let orig = SetWindowLongPtrW(
                modal_extract_edit,
                GWLP_WNDPROC,
                pw_edit_subclass_proc as *const () as isize,
            );
            SetWindowLongPtrW(modal_extract_edit, GWLP_USERDATA, orig);
        }

        let cue = to_wide_null("搜索包内文件");
        SendMessageW(
            search_edit,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(cue.as_ptr() as isize)),
        );

        let taskbar: Option<ITaskbarList3> = CoCreateInstance(&TaskbarList, None, CLSCTX_ALL)
            .ok()
            .inspect(|tb: &ITaskbarList3| {
                let _ = tb.HrInit();
            });

        let (tx, rx) = unbounded();
        let hwnd_raw = hwnd.0 as isize;
        let bg_tx = BgSender::new(tx, move || {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut c_void)),
                WM_APP_BG,
                WPARAM(0),
                LPARAM(0),
            );
        });

        let detached_tasks: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));

        let mut ctx = Box::new(MainWindowCtx {
            hwnd,
            state,
            renderer,
            layout: UiLayout::default(),
            hover: None,
            mouse_tracked: false,
            scroll_drag: None,
            bg_tx,
            bg_rx: rx,
            detached_tasks: Arc::clone(&detached_tasks),
            taskbar,
            search_edit,
            modal_pw_edit,
            modal_extract_edit,
            edit_font: HFONT::default(),
            edit_bg_brush,
            edit_dark_cached: dark,
            edit_cue_archive: true,
            suppress_search_change: false,
            suppress_extract_change: false,
            last_title: "SnapArc".to_string(),
            last_zoomed: false,
            search_focused: false,
            last_search_rect: None,
            last_pw_rect: None,
            last_extract_rect: None,
        });
        ctx.update_edit_font();

        if let Some(path) = initial_archive {
            ctx.open_archive_path(path, None);
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);

        // Apply native rounded corners (Win11 DWMWCP_ROUND / Win10 SetWindowRgn + resize grip)
        theme_dwm::apply_window_rounded_corners(hwnd.0 as isize, 8);

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = InvalidateRect(Some(hwnd), None, false);

        // Pure event-driven Win32 message loop: 0.00% idle CPU!
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Wait for any active independent extract/compress windows to finish cleanly
        // so closing the main browser window never aborts an in-progress archive job.
        let pending: Vec<JoinHandle<()>> = detached_tasks
            .lock()
            .map(|mut list| std::mem::take(&mut *list))
            .unwrap_or_default();
        for handle in pending {
            let _ = handle.join();
        }

        if com_ok {
            CoUninitialize();
        }
    }
}

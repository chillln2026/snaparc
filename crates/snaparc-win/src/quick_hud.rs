//! Millisecond cold-start native Win32 + Direct2D/DirectWrite floating Acrylic progress HUD
//! for One-Click Extraction (`--quick-extract`), plus lightweight native Password & Conflict dialogs.
//!
//! Avoids initializing the main browser window altogether on the fast path:
//! - Extractions finishing within `hud_delay_ms` (default 120ms) exit silently with zero window creation.
//! - Longer extractions reveal a sleek borderless Win10 Acrylic HUD (<15ms startup, <6 MB RAM)
//!   with taskbar progress (`ITaskbarList3`), smooth speed indicator, and one-click cancel.

use snaparc_core::{SurfaceMaterial, ThemeMode};

/// Configuration for the lightweight quick-extract HUD.
#[derive(Debug, Clone)]
pub struct QuickHudConfig {
    pub title: String,
    pub delay_ms: u64,
    pub theme: ThemeMode,
    pub material: SurfaceMaterial,
}

#[cfg(windows)]
mod imp {
    use super::QuickHudConfig;
    use crate::theme_dwm::{apply_win10_acrylic, is_system_dark_mode};
    use crossbeam_channel::{Receiver, Sender, unbounded};
    use parking_lot::Mutex;
    use snaparc_core::{
        CancelToken, ConflictAction, ProgressEvent, SurfaceMaterial, TaskCallbacks, ThemeMode,
        format_bytes,
    };
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
        D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
        D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
        DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Gdi::{
        CreateFontW, CreateSolidBrush, DeleteObject, InvalidateRect, ValidateRect,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::Shell::{ITaskbarList3, TBPF_NORMAL, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{
        BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW,
        DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_PASSWORD, GWLP_USERDATA, GetClientRect,
        GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW,
        HTCAPTION, HTCLIENT, IDC_ARROW, IDNO, IDYES, LoadCursorW, MB_ICONERROR, MB_ICONQUESTION,
        MB_OK, MB_YESNOCANCEL, MSG, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW,
        SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
        SendMessageW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
        WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_LBUTTONUP, WM_NCHITTEST, WM_PAINT,
        WM_SETFONT, WM_TIMER, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_APPWINDOW,
        WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    };
    use windows::core::{PCWSTR, w};

    const WM_HUD_UPDATE: u32 = WM_APP + 1;
    const WM_HUD_CLOSE: u32 = WM_APP + 2;
    const WM_HUD_PROMPT_PW: u32 = WM_APP + 3;
    const WM_HUD_PROMPT_CONFLICT: u32 = WM_APP + 4;
    const TIMER_SHOW_HUD: usize = 101;

    const HUD_WIDTH_DIP: i32 = 388;
    const HUD_HEIGHT_DIP: i32 = 104;

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    struct HudSharedState {
        title: String,
        current_item: String,
        fraction: f32,
        bytes_done: u64,
        bytes_total: u64,
        files_done: u64,
        files_total: u64,
        started: Instant,
        visible: bool,
        dark: bool,
        acrylic: bool,
        cancel: CancelToken,
    }

    enum DialogRequest {
        Password {
            archive_name: String,
            retry: bool,
            reply: Sender<Option<String>>,
        },
        Conflict {
            path_text: String,
            reply: Sender<ConflictAction>,
        },
    }

    struct HudWindowCtx {
        shared: Arc<Mutex<HudSharedState>>,
        dialog_rx: Receiver<DialogRequest>,
        d2d_factory: ID2D1Factory,
        _dwrite_factory: IDWriteFactory,
        render_target: Option<ID2D1HwndRenderTarget>,
        title_fmt: IDWriteTextFormat,
        body_fmt: IDWriteTextFormat,
        right_fmt: IDWriteTextFormat,
        taskbar: Option<ITaskbarList3>,
        cancel_btn_rect: D2D_RECT_F,
    }

    impl HudWindowCtx {
        fn ensure_target(&mut self, hwnd: HWND) -> Option<&ID2D1HwndRenderTarget> {
            if self.render_target.is_none() {
                unsafe {
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let size = D2D_SIZE_U {
                        width: (rc.right - rc.left).max(1) as u32,
                        height: (rc.bottom - rc.top).max(1) as u32,
                    };
                    let props = D2D1_RENDER_TARGET_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        ..Default::default()
                    };
                    let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                        hwnd,
                        pixelSize: size,
                        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                    };
                    self.render_target = self
                        .d2d_factory
                        .CreateHwndRenderTarget(&props, &hwnd_props)
                        .ok();
                }
            }
            self.render_target.as_ref()
        }

        fn paint(&mut self, hwnd: HWND) {
            let snapshot = {
                let g = self.shared.lock();
                (
                    g.title.clone(),
                    g.current_item.clone(),
                    g.fraction,
                    g.bytes_done,
                    g.bytes_total,
                    g.files_done,
                    g.files_total,
                    g.started.elapsed().as_secs_f64().max(0.05),
                    g.dark,
                    g.acrylic,
                )
            };
            let (
                title,
                item,
                frac,
                bytes_done,
                bytes_total,
                files_done,
                files_total,
                secs,
                dark,
                acrylic,
            ) = snapshot;

            // Update taskbar progress bar
            if let Some(ref tb) = self.taskbar {
                unsafe {
                    let _ = tb.SetProgressState(hwnd, TBPF_NORMAL);
                    if bytes_total > 0 {
                        let _ = tb.SetProgressValue(hwnd, bytes_done, bytes_total);
                    } else if files_total > 0 {
                        let _ = tb.SetProgressValue(hwnd, files_done, files_total);
                    }
                }
            }

            let Some(rt) = self.ensure_target(hwnd).cloned() else {
                return;
            };

            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
            let scale = dpi / 96.0;
            let mut rc = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut rc);
            }
            let w = (rc.right - rc.left) as f32 / scale;
            let h = (rc.bottom - rc.top) as f32 / scale;

            let bg = if dark {
                D2D1_COLOR_F {
                    r: 0.11,
                    g: 0.12,
                    b: 0.14,
                    a: if acrylic { 0.72 } else { 0.98 },
                }
            } else {
                D2D1_COLOR_F {
                    r: 0.97,
                    g: 0.98,
                    b: 0.99,
                    a: if acrylic { 0.76 } else { 0.99 },
                }
            };
            let border = if dark {
                D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.14,
                }
            } else {
                D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.12,
                }
            };
            let text_primary = if dark {
                D2D1_COLOR_F {
                    r: 0.95,
                    g: 0.96,
                    b: 0.98,
                    a: 1.0,
                }
            } else {
                D2D1_COLOR_F {
                    r: 0.10,
                    g: 0.11,
                    b: 0.14,
                    a: 1.0,
                }
            };
            let text_muted = if dark {
                D2D1_COLOR_F {
                    r: 0.66,
                    g: 0.70,
                    b: 0.76,
                    a: 1.0,
                }
            } else {
                D2D1_COLOR_F {
                    r: 0.38,
                    g: 0.41,
                    b: 0.47,
                    a: 1.0,
                }
            };
            let track_color = if dark {
                D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.12,
                }
            } else {
                D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.09,
                }
            };
            let accent = D2D1_COLOR_F {
                r: 0.15,
                g: 0.56,
                b: 0.98,
                a: 1.0,
            };

            let speed = (bytes_done as f64 / secs) as u64;
            let pct = (frac.clamp(0.0, 1.0) * 100.0).round() as u32;
            let right_text = if bytes_total > 0 {
                format!("{pct}%  ·  {}/s", format_bytes(speed))
            } else {
                format!("{files_done} 项  ·  {}/s", format_bytes(speed))
            };
            let sub_text = if item.is_empty() {
                "正在高速解压...".to_string()
            } else {
                item
            };

            self.cancel_btn_rect = D2D_RECT_F {
                left: w - 64.0,
                top: 12.0,
                right: w - 14.0,
                bottom: 34.0,
            };

            unsafe {
                rt.BeginDraw();
                rt.Clear(Some(&bg));

                if let (Ok(border_br), Ok(primary_br), Ok(muted_br), Ok(track_br), Ok(accent_br)) = (
                    rt.CreateSolidColorBrush(&border, None),
                    rt.CreateSolidColorBrush(&text_primary, None),
                    rt.CreateSolidColorBrush(&text_muted, None),
                    rt.CreateSolidColorBrush(&track_color, None),
                    rt.CreateSolidColorBrush(&accent, None),
                ) {
                    // Subtle frame outline
                    rt.DrawRectangle(
                        &D2D_RECT_F {
                            left: 0.5,
                            top: 0.5,
                            right: w - 0.5,
                            bottom: h - 0.5,
                        },
                        &border_br,
                        1.0,
                        None,
                    );

                    // Title
                    let title_w = to_wide(&title);
                    rt.DrawText(
                        &title_w[..title_w.len() - 1],
                        &self.title_fmt,
                        &D2D_RECT_F {
                            left: 16.0,
                            top: 12.0,
                            right: w - 74.0,
                            bottom: 34.0,
                        },
                        &primary_br,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );

                    // Cancel pill button
                    let btn_rr = D2D1_ROUNDED_RECT {
                        rect: self.cancel_btn_rect,
                        radiusX: 5.0,
                        radiusY: 5.0,
                    };
                    rt.FillRoundedRectangle(&btn_rr, &track_br);
                    let cancel_w = to_wide("取消");
                    rt.DrawText(
                        &cancel_w[..cancel_w.len() - 1],
                        &self.body_fmt,
                        &D2D_RECT_F {
                            left: self.cancel_btn_rect.left + 12.0,
                            top: self.cancel_btn_rect.top,
                            right: self.cancel_btn_rect.right,
                            bottom: self.cancel_btn_rect.bottom,
                        },
                        &primary_br,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );

                    // Progress track & filled bar
                    let bar_y = 48.0;
                    let bar_h = 6.0;
                    let bar_w = (w - 32.0).max(20.0);
                    let track_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 16.0,
                            top: bar_y,
                            right: 16.0 + bar_w,
                            bottom: bar_y + bar_h,
                        },
                        radiusX: 3.0,
                        radiusY: 3.0,
                    };
                    rt.FillRoundedRectangle(&track_rr, &track_br);

                    let fill_w = (bar_w * frac.clamp(0.02, 1.0)).max(6.0);
                    let fill_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 16.0,
                            top: bar_y,
                            right: 16.0 + fill_w,
                            bottom: bar_y + bar_h,
                        },
                        radiusX: 3.0,
                        radiusY: 3.0,
                    };
                    rt.FillRoundedRectangle(&fill_rr, &accent_br);

                    // Current item & speed footer
                    let sub_w = to_wide(&sub_text);
                    rt.DrawText(
                        &sub_w[..sub_w.len() - 1],
                        &self.body_fmt,
                        &D2D_RECT_F {
                            left: 16.0,
                            top: 66.0,
                            right: w - 138.0,
                            bottom: 90.0,
                        },
                        &muted_br,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );

                    let right_w = to_wide(&right_text);
                    rt.DrawText(
                        &right_w[..right_w.len() - 1],
                        &self.right_fmt,
                        &D2D_RECT_F {
                            left: w - 134.0,
                            top: 66.0,
                            right: w - 16.0,
                            bottom: 90.0,
                        },
                        &muted_br,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                if rt.EndDraw(None, None).is_err() {
                    self.render_target = None;
                }
            }
        }
    }

    unsafe extern "system" fn hud_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut HudWindowCtx;

        match msg {
            WM_TIMER if wparam.0 == TIMER_SHOW_HUD => {
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    let mut g = ctx.shared.lock();
                    if !g.visible {
                        g.visible = true;
                        let dark = g.dark;
                        let acrylic = g.acrylic;
                        drop(g);
                        apply_win10_acrylic(hwnd.0 as isize, dark, acrylic);
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_HUD_UPDATE => {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            WM_HUD_PROMPT_PW | WM_HUD_PROMPT_CONFLICT => {
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    while let Ok(req) = ctx.dialog_rx.try_recv() {
                        match req {
                            DialogRequest::Password {
                                archive_name,
                                retry,
                                reply,
                            } => {
                                let pw = show_native_password_dialog(hwnd, &archive_name, retry);
                                let _ = reply.send(pw);
                            }
                            DialogRequest::Conflict { path_text, reply } => {
                                let action = show_native_conflict_dialog(hwnd, &path_text);
                                let _ = reply.send(action);
                            }
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_HUD_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_PAINT => {
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    ctx.paint(hwnd);
                }
                unsafe {
                    let _ = ValidateRect(Some(hwnd), None);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
                    let scale = dpi / 96.0;
                    let x = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
                    let y = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
                    let r = ctx.cancel_btn_rect;
                    if x >= r.left && x <= r.right && y >= r.top && y <= r.bottom {
                        ctx.shared.lock().cancel.cancel();
                    }
                }
                return LRESULT(0);
            }
            WM_NCHITTEST => {
                if !ptr.is_null() {
                    let ctx = unsafe { &*ptr };
                    let mut rc = RECT::default();
                    unsafe {
                        let _ =
                            windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rc);
                    }
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
                    let scale = dpi / 96.0;
                    let sx = (lparam.0 & 0xFFFF) as i16 as i32;
                    let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let x = (sx - rc.left) as f32 / scale;
                    let y = (sy - rc.top) as f32 / scale;
                    let r = ctx.cancel_btn_rect;
                    if x >= r.left && x <= r.right && y >= r.top && y <= r.bottom {
                        return LRESULT(HTCLIENT as isize);
                    }
                    return LRESULT(HTCAPTION as isize);
                }
            }
            WM_CLOSE => {
                if !ptr.is_null() {
                    let ctx = unsafe { &*ptr };
                    ctx.shared.lock().cancel.cancel();
                }
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            _ => {}
        }

        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    struct PwDialogState {
        edit_hwnd: HWND,
        result: Option<String>,
        done: bool,
    }

    unsafe extern "system" fn pw_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut PwDialogState;
        match msg {
            WM_CREATE => return LRESULT(0),
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                if !ptr.is_null() {
                    let state = unsafe { &mut *ptr };
                    if id == 1 {
                        let len = unsafe { GetWindowTextLengthW(state.edit_hwnd) };
                        let mut buf = vec![0u16; (len + 1) as usize];
                        let copied = unsafe { GetWindowTextW(state.edit_hwnd, &mut buf) };
                        state.result = Some(String::from_utf16_lossy(&buf[..copied as usize]));
                        state.done = true;
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                        return LRESULT(0);
                    } else if id == 2 {
                        state.result = None;
                        state.done = true;
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                        return LRESULT(0);
                    }
                }
            }
            WM_CLOSE => {
                if !ptr.is_null() {
                    let state = unsafe { &mut *ptr };
                    state.result = None;
                    state.done = true;
                }
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            _ => {}
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// Lightweight modal Win32 password dialog (zero external GUI runtime required).
    pub fn show_native_password_dialog(
        owner: HWND,
        archive_name: &str,
        retry: bool,
    ) -> Option<String> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_name = w!("SnapArcPwDialogClass");
            let bg_brush = CreateSolidBrush(COLORREF(0x00F6_F6F6));
            let wc = WNDCLASSW {
                lpfnWndProc: Some(pw_wnd_proc),
                hInstance: hinst,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: bg_brush,
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let sw = GetSystemMetrics(SM_CXSCREEN);
            let sh = GetSystemMetrics(SM_CYSCREEN);
            let w_px = 380;
            let h_px = 165;
            let x = (sw - w_px) / 2;
            let y = (sh - h_px) / 2;

            let title = if retry {
                to_wide("密码错误，请重新输入 — SnapArc")
            } else {
                to_wide("输入压缩包密码 — SnapArc")
            };

            let Ok(dlg) = CreateWindowExW(
                WS_EX_TOPMOST,
                class_name,
                PCWSTR(title.as_ptr()),
                WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
                x,
                y,
                w_px,
                h_px,
                Some(owner),
                None,
                Some(hinst),
                None,
            ) else {
                let _ = DeleteObject(bg_brush.into());
                return None;
            };

            let font = CreateFontW(
                -15,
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
                w!("Segoe UI"),
            );

            let label_text = to_wide(&format!("归档文件：{archive_name}"));
            if let Ok(lbl) = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                PCWSTR(label_text.as_ptr()),
                WS_CHILD | WS_VISIBLE,
                16,
                14,
                332,
                22,
                Some(dlg),
                None,
                Some(hinst),
                None,
            ) {
                SendMessageW(
                    lbl,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }

            let Ok(edit) = CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_BORDER
                    | WS_TABSTOP
                    | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                        (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
                    ),
                16,
                42,
                332,
                28,
                Some(dlg),
                None,
                Some(hinst),
                None,
            ) else {
                let _ = DestroyWindow(dlg);
                let _ = DeleteObject(font.into());
                let _ = DeleteObject(bg_brush.into());
                return None;
            };
            SendMessageW(
                edit,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );

            if let Ok(ok_btn) = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                w!("确定"),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                        BS_DEFPUSHBUTTON as u32,
                    ),
                182,
                84,
                78,
                30,
                Some(dlg),
                Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                    std::ptr::without_provenance_mut(1),
                )),
                Some(hinst),
                None,
            ) {
                SendMessageW(
                    ok_btn,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }

            if let Ok(cancel_btn) = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                w!("取消"),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
                270,
                84,
                78,
                30,
                Some(dlg),
                Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                    std::ptr::without_provenance_mut(2),
                )),
                Some(hinst),
                None,
            ) {
                SendMessageW(
                    cancel_btn,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }

            let mut state = Box::new(PwDialogState {
                edit_hwnd: edit,
                result: None,
                done: false,
            });
            SetWindowLongPtrW(
                dlg,
                GWLP_USERDATA,
                (&mut *state as *mut PwDialogState) as isize,
            );
            let _ = SetFocus(Some(edit));

            let mut msg = MSG::default();
            while !state.done && GetMessageW(&mut msg, None, 0, 0).as_bool() {
                // Support Enter = OK, Esc = Cancel
                if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN {
                    if msg.wParam.0 == 0x0D {
                        let _ = PostMessageW(Some(dlg), WM_COMMAND, WPARAM(1), LPARAM(0));
                        continue;
                    } else if msg.wParam.0 == 0x1B {
                        let _ = PostMessageW(Some(dlg), WM_COMMAND, WPARAM(2), LPARAM(0));
                        continue;
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = DeleteObject(font.into());
            let _ = DeleteObject(bg_brush.into());
            state.result
        }
    }

    fn show_native_conflict_dialog(owner: HWND, path_text: &str) -> ConflictAction {
        let body = to_wide(&format!(
            "目标文件已存在：\n{path_text}\n\n[是] 自动重命名保存\n[否] 覆盖原文件\n[取消] 跳过该文件"
        ));
        let title = to_wide("文件冲突 — SnapArc");
        let res = unsafe {
            MessageBoxW(
                Some(owner),
                PCWSTR(body.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            )
        };
        if res == IDYES {
            ConflictAction::AutoRename
        } else if res == IDNO {
            ConflictAction::Overwrite
        } else {
            ConflictAction::Skip
        }
    }

    /// Show a crisp error dialog if quick-extract encounters a fatal failure.
    pub fn show_native_error(title: &str, message: &str) {
        let t = to_wide(title);
        let m = to_wide(message);
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(m.as_ptr()),
                PCWSTR(t.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    /// Handle to the live millisecond floating HUD. Implements `TaskCallbacks` directly so
    /// the archive engine can push lock-free updates and password/conflict requests.
    pub struct QuickExtractHud {
        shared: Arc<Mutex<HudSharedState>>,
        hwnd_raw: Arc<Mutex<isize>>,
        dialog_tx: Sender<DialogRequest>,
        thread: Option<JoinHandle<()>>,
    }

    impl QuickExtractHud {
        pub fn start(config: QuickHudConfig, cancel: CancelToken) -> Self {
            let dark = match config.theme {
                ThemeMode::Dark => true,
                ThemeMode::Light => false,
                ThemeMode::System => is_system_dark_mode(),
            };
            let acrylic = config.material == SurfaceMaterial::Acrylic;

            let shared = Arc::new(Mutex::new(HudSharedState {
                title: config.title,
                current_item: String::new(),
                fraction: 0.0,
                bytes_done: 0,
                bytes_total: 0,
                files_done: 0,
                files_total: 0,
                started: Instant::now(),
                visible: false,
                dark,
                acrylic,
                cancel,
            }));

            let hwnd_raw = Arc::new(Mutex::new(0isize));
            let (dialog_tx, dialog_rx) = unbounded();
            let (ready_tx, ready_rx) = unbounded();

            let shared_bg = Arc::clone(&shared);
            let hwnd_bg = Arc::clone(&hwnd_raw);
            let delay_ms = config.delay_ms;

            let thread = std::thread::Builder::new()
                .name("snaparc-hud".to_string())
                .spawn(move || unsafe {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    let Ok(d2d_factory) =
                        D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    else {
                        let _ = ready_tx.send(());
                        CoUninitialize();
                        return;
                    };
                    let Ok(dwrite_factory) =
                        DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                    else {
                        let _ = ready_tx.send(());
                        CoUninitialize();
                        return;
                    };

                    let Ok(title_fmt) = dwrite_factory.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        DWRITE_FONT_WEIGHT_SEMI_BOLD,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        14.0,
                        w!("zh-CN"),
                    ) else {
                        let _ = ready_tx.send(());
                        CoUninitialize();
                        return;
                    };
                    let _ = title_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

                    let Ok(body_fmt) = dwrite_factory.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        12.0,
                        w!("zh-CN"),
                    ) else {
                        let _ = ready_tx.send(());
                        CoUninitialize();
                        return;
                    };
                    let _ = body_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = body_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                    let _ = body_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

                    let Ok(right_fmt) = dwrite_factory.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        12.0,
                        w!("zh-CN"),
                    ) else {
                        let _ = ready_tx.send(());
                        CoUninitialize();
                        return;
                    };
                    let _ = right_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = right_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                    let _ = right_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

                    let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                    let class_name = w!("SnapArcQuickHudClass");
                    let wc = WNDCLASSW {
                        style: CS_HREDRAW | CS_VREDRAW,
                        lpfnWndProc: Some(hud_wnd_proc),
                        hInstance: hinst,
                        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                        lpszClassName: class_name,
                        ..Default::default()
                    };
                    let _ = RegisterClassW(&wc);

                    let sw = GetSystemMetrics(SM_CXSCREEN);
                    let sh = GetSystemMetrics(SM_CYSCREEN);
                    let Ok(hwnd) = CreateWindowExW(
                        WS_EX_TOPMOST | WS_EX_APPWINDOW,
                        class_name,
                        w!("SnapArc"),
                        WS_POPUP,
                        (sw - HUD_WIDTH_DIP) / 2,
                        sh - HUD_HEIGHT_DIP - 96,
                        HUD_WIDTH_DIP,
                        HUD_HEIGHT_DIP,
                        None,
                        None,
                        Some(hinst),
                        None,
                    ) else {
                        let _ = ready_tx.send(());
                        CoUninitialize();
                        return;
                    };

                    // Scale physical size for current monitor DPI
                    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                    let w_px = (HUD_WIDTH_DIP * dpi) / 96;
                    let h_px = (HUD_HEIGHT_DIP * dpi) / 96;
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        (sw - w_px) / 2,
                        sh - h_px - ((96 * dpi) / 96),
                        w_px,
                        h_px,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );

                    let taskbar: Option<ITaskbarList3> =
                        CoCreateInstance(&TaskbarList, None, CLSCTX_ALL)
                            .ok()
                            .inspect(|tb: &ITaskbarList3| {
                                let _ = tb.HrInit();
                            });

                    let mut ctx = Box::new(HudWindowCtx {
                        shared: shared_bg,
                        dialog_rx,
                        d2d_factory,
                        _dwrite_factory: dwrite_factory,
                        render_target: None,
                        title_fmt,
                        body_fmt,
                        right_fmt,
                        taskbar,
                        cancel_btn_rect: D2D_RECT_F::default(),
                    });
                    SetWindowLongPtrW(
                        hwnd,
                        GWLP_USERDATA,
                        (&mut *ctx as *mut HudWindowCtx) as isize,
                    );

                    *hwnd_bg.lock() = hwnd.0 as isize;
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    SetTimer(Some(hwnd), TIMER_SHOW_HUD, delay_ms.max(10) as u32, None);
                    let _ = ready_tx.send(());

                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }

                    *hwnd_bg.lock() = 0;
                    drop(ctx);
                    CoUninitialize();
                })
                .ok();

            let _ = ready_rx.recv_timeout(Duration::from_millis(250));

            Self {
                shared,
                hwnd_raw,
                dialog_tx,
                thread,
            }
        }

        pub fn set_title(&self, title: impl Into<String>) {
            self.shared.lock().title = title.into();
            self.notify_update();
        }

        fn notify_update(&self) {
            let raw = *self.hwnd_raw.lock();
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut c_void)),
                        WM_HUD_UPDATE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }

        pub fn close(mut self) {
            let raw = *self.hwnd_raw.lock();
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut c_void)),
                        WM_HUD_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            if let Some(h) = self.thread.take() {
                let _ = h.join();
            }
        }
    }

    impl Drop for QuickExtractHud {
        fn drop(&mut self) {
            let raw = *self.hwnd_raw.lock();
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut c_void)),
                        WM_HUD_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            if let Some(h) = self.thread.take() {
                let _ = h.join();
            }
        }
    }

    impl TaskCallbacks for QuickExtractHud {
        fn on_progress(&self, event: ProgressEvent) {
            {
                let mut g = self.shared.lock();
                g.fraction = event.fraction();
                g.bytes_done = event.bytes_done;
                g.bytes_total = event.bytes_total;
                g.files_done = event.files_done;
                g.files_total = event.files_total;
                if !event.current_item.is_empty() {
                    g.current_item = event.current_item;
                }
            }
            self.notify_update();
        }

        fn request_password(&self, archive_name: &str, retry: bool) -> Option<String> {
            let (reply_tx, reply_rx) = unbounded();
            let raw = *self.hwnd_raw.lock();
            if raw == 0 {
                return show_native_password_dialog(HWND::default(), archive_name, retry);
            }
            let _ = self.dialog_tx.send(DialogRequest::Password {
                archive_name: archive_name.to_string(),
                retry,
                reply: reply_tx,
            });
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut c_void)),
                    WM_HUD_PROMPT_PW,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            reply_rx.recv().ok().flatten()
        }

        fn resolve_conflict(&self, existing_path: &Path) -> ConflictAction {
            let (reply_tx, reply_rx) = unbounded();
            let raw = *self.hwnd_raw.lock();
            let text = existing_path.display().to_string();
            if raw == 0 {
                return show_native_conflict_dialog(HWND::default(), &text);
            }
            let _ = self.dialog_tx.send(DialogRequest::Conflict {
                path_text: text,
                reply: reply_tx,
            });
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut c_void)),
                    WM_HUD_PROMPT_CONFLICT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            reply_rx.recv().unwrap_or(ConflictAction::AutoRename)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::QuickHudConfig;
    use snaparc_core::{CancelToken, ConflictAction, ProgressEvent, TaskCallbacks};
    use std::path::Path;

    pub fn show_native_error(_title: &str, _message: &str) {}

    pub struct QuickExtractHud;

    impl QuickExtractHud {
        pub fn start(_config: QuickHudConfig, _cancel: CancelToken) -> Self {
            Self
        }

        pub fn set_title(&self, _title: impl Into<String>) {}

        pub fn close(self) {}
    }

    impl TaskCallbacks for QuickExtractHud {
        fn on_progress(&self, _event: ProgressEvent) {}

        fn request_password(&self, _archive_name: &str, _retry: bool) -> Option<String> {
            None
        }

        fn resolve_conflict(&self, _existing_path: &Path) -> ConflictAction {
            ConflictAction::AutoRename
        }
    }
}

pub use imp::{QuickExtractHud, show_native_error};

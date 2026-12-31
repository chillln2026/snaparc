//! Native Win32 + Direct2D + DirectWrite + WIC independent progress window for both
//! Explorer fast-path operations and non-blocking main-window extract/compress tasks.
//!
//! Features:
//! - Unified sky-blue gradient header + dark-mode palette matching SnapArc's main window
//! - Real embedded SnapArc PNG logo (WIC) + taskbar ICO icon (`WM_SETICON`)
//! - 8-bit anti-aliased rounded corners on Windows 10 (`DwmExtendFrameIntoClientArea` + Direct2D
//!   geometric layer) and native `DWMWCP_ROUND` on Windows 11
//! - Live smoothed throughput (EWMA), remaining time (ETA), file counter, data counter,
//!   elapsed time, Windows taskbar green progress (`ITaskbarList3`),「后台运行」minimize-to-taskbar,
//!   and one-click cancel
//! - Fast-path silent threshold (`delay_ms`): tasks finishing within `delay_ms` exit with zero popup

use snaparc_core::{SurfaceMaterial, ThemeMode};

/// Configuration for the independent native progress window.
#[derive(Debug, Clone)]
pub struct QuickHudConfig {
    pub title: String,
    pub delay_ms: u64,
    pub theme: ThemeMode,
    pub material: SurfaceMaterial,
    /// Keep window initially topmost (true for Explorer fast-path; false for main-window tasks).
    pub topmost: bool,
    /// Start already minimized to the Windows taskbar (「后台解压」mode).
    pub start_minimized: bool,
}

#[cfg(windows)]
mod imp {
    use super::QuickHudConfig;
    use crate::theme_dwm::{
        apply_dark_mode_attribute, apply_window_rounded_corners, is_system_dark_mode,
        windows_build_number,
    };
    use crossbeam_channel::{Receiver, Sender, unbounded};
    use parking_lot::Mutex;
    use snaparc_core::{
        CancelToken, ConflictAction, ProgressEvent, TaskCallbacks, TaskPhase, ThemeMode,
        format_bytes,
    };
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
        D2D1_PIXEL_FORMAT,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP,
        D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
        D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS,
        D2D1_LINE_JOIN_ROUND, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
        D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
        D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1Geometry, ID2D1HwndRenderTarget,
        ID2D1StrokeStyle,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
        DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
        DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Gdi::{
        CreateFontW, CreateSolidBrush, DeleteObject, InvalidateRect, ScreenToClient, ValidateRect,
    };
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
        CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Controls::WM_MOUSELEAVE;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    };
    use windows::Win32::UI::Shell::{ITaskbarList3, TBPF_INDETERMINATE, TBPF_NORMAL, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{
        BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW,
        DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_PASSWORD, GWLP_USERDATA, GetClientRect,
        GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW,
        HICON, HTCAPTION, HTCLIENT, HWND_NOTOPMOST, ICON_BIG, ICON_SMALL, IDC_ARROW, IDNO, IDYES,
        IMAGE_ICON, IsIconic, KillTimer, LR_SHARED, LoadCursorW, LoadImageW, MB_ICONERROR,
        MB_ICONQUESTION, MB_OK, MB_YESNOCANCEL, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
        RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_MINIMIZE, SW_SHOW, SW_SHOWNOACTIVATE,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetTimer,
        SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, WM_APP,
        WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE,
        WM_NCACTIVATE, WM_NCHITTEST, WM_NCPAINT, WM_PAINT, WM_SETFONT, WM_SETICON, WM_SIZE,
        WM_TIMER, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_APPWINDOW, WS_EX_TOPMOST,
        WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    };
    use windows::core::{Interface, PCWSTR, w};
    use windows_numerics::{Matrix3x2, Vector2};

    const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../assets/icon/snaparc.png");

    const WM_HUD_UPDATE: u32 = WM_APP + 1;
    const WM_HUD_CLOSE: u32 = WM_APP + 2;
    const WM_HUD_PROMPT_PW: u32 = WM_APP + 3;
    const WM_HUD_PROMPT_CONFLICT: u32 = WM_APP + 4;
    const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
    const WM_NCUAHDRAWFRAME: u32 = 0x00AF;

    const TIMER_SHOW_HUD: usize = 101;
    const TIMER_TICK_UI: usize = 102;

    const HUD_WIDTH_DIP: f32 = 496.0;
    const HUD_HEIGHT_DIP: f32 = 204.0;
    const HUD_TITLE_H: f32 = 34.0;
    const HUD_FOOTER_H: f32 = 48.0;
    const HUD_RADIUS: f32 = 8.0;

    static HUD_STAGGER: AtomicU32 = AtomicU32::new(0);

    #[inline]
    const fn rgba(hex: u32, a: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: ((hex >> 16) & 0xFF) as f32 / 255.0,
            g: ((hex >> 8) & 0xFF) as f32 / 255.0,
            b: (hex & 0xFF) as f32 / 255.0,
            a,
        }
    }

    #[inline]
    const fn rgb(hex: u32) -> D2D1_COLOR_F {
        rgba(hex, 1.0)
    }

    #[inline]
    const fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
        D2D_RECT_F {
            left,
            top,
            right,
            bottom,
        }
    }

    #[inline]
    fn hit_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
        x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn format_duration_eta(secs: f64) -> String {
        if !secs.is_finite() || secs < 0.0 {
            return "计算中...".to_string();
        }
        let s = secs.ceil() as u64;
        if s <= 1 {
            "不到 1 秒".to_string()
        } else if s < 60 {
            format!("约 {s} 秒")
        } else if s < 3600 {
            format!("{:02}:{:02}", s / 60, s % 60)
        } else {
            format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
        }
    }

    fn format_elapsed(secs: u64) -> String {
        if secs < 3600 {
            format!("{:02}:{:02}", secs / 60, secs % 60)
        } else {
            format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum HudHover {
        None,
        MinBtn,
        CloseBtn,
        BgBtn,
        CancelBtn,
    }

    struct HudSharedState {
        title: String,
        phase: TaskPhase,
        current_item: String,
        fraction: f32,
        bytes_done: u64,
        bytes_total: u64,
        files_done: u64,
        files_total: u64,
        started: Instant,
        last_sample_at: Instant,
        last_sample_bytes: u64,
        ewma_bps: f64,
        visible: bool,
        dark: bool,
        start_minimized: bool,
        topmost: bool,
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
        logo_bitmap: Option<ID2D1Bitmap>,
        round_stroke: Option<ID2D1StrokeStyle>,
        fmt_title: IDWriteTextFormat,
        fmt_sm: IDWriteTextFormat,
        fmt_pct: IDWriteTextFormat,
        fmt_xs: IDWriteTextFormat,
        fmt_xs_center: IDWriteTextFormat,
        fmt_xs_bold: IDWriteTextFormat,
        taskbar: Option<ITaskbarList3>,
        hover: HudHover,
        mouse_tracked: bool,
        anim_tick: u32,
        last_win_title: String,
        min_btn_rect: D2D_RECT_F,
        close_btn_rect: D2D_RECT_F,
        bg_btn_rect: D2D_RECT_F,
        cancel_btn_rect: D2D_RECT_F,
    }

    impl HudWindowCtx {
        fn ensure_target(&mut self, hwnd: HWND) -> Option<ID2D1HwndRenderTarget> {
            if self.render_target.is_none() {
                unsafe {
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let size = D2D_SIZE_U {
                        width: (rc.right - rc.left).max(1) as u32,
                        height: (rc.bottom - rc.top).max(1) as u32,
                    };
                    let dpi = GetDpiForWindow(hwnd).max(96) as f32;
                    let props = D2D1_RENDER_TARGET_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: dpi,
                        dpiY: dpi,
                        ..Default::default()
                    };
                    let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                        hwnd,
                        pixelSize: size,
                        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                    };
                    if let Ok(rt) = self.d2d_factory.CreateHwndRenderTarget(&props, &hwnd_props) {
                        self.logo_bitmap = decode_png_to_d2d_bitmap(&rt, LOGO_PNG_BYTES);
                        self.render_target = Some(rt);
                    }
                }
            }
            self.render_target.clone()
        }

        fn hit_test_control(&self, x: f32, y: f32) -> HudHover {
            if hit_rect(self.close_btn_rect, x, y) {
                HudHover::CloseBtn
            } else if hit_rect(self.min_btn_rect, x, y) {
                HudHover::MinBtn
            } else if hit_rect(self.cancel_btn_rect, x, y) {
                HudHover::CancelBtn
            } else if hit_rect(self.bg_btn_rect, x, y) {
                HudHover::BgBtn
            } else {
                HudHover::None
            }
        }

        fn send_to_background(&self, hwnd: HWND) {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }

        fn paint(&mut self, hwnd: HWND) {
            let (
                title,
                phase,
                item,
                frac,
                bytes_done,
                bytes_total,
                files_done,
                files_total,
                elapsed_secs,
                ewma_bps,
                dark,
                cancelled,
            ) = {
                let g = self.shared.lock();
                (
                    g.title.clone(),
                    g.phase,
                    g.current_item.clone(),
                    g.fraction,
                    g.bytes_done,
                    g.bytes_total,
                    g.files_done,
                    g.files_total,
                    g.started.elapsed().as_secs_f64(),
                    g.ewma_bps,
                    g.dark,
                    g.cancel.is_cancelled(),
                )
            };

            let determinate = bytes_total > 0 || files_total > 0;
            let pct = (frac.clamp(0.0, 1.0) * 100.0).round() as u32;

            // Sync Windows taskbar progress & live window title (for taskbar hover/background mode)
            if let Some(ref tb) = self.taskbar {
                unsafe {
                    if bytes_total > 0 {
                        let _ = tb.SetProgressState(hwnd, TBPF_NORMAL);
                        let _ = tb.SetProgressValue(hwnd, bytes_done, bytes_total);
                    } else if files_total > 0 {
                        let _ = tb.SetProgressState(hwnd, TBPF_NORMAL);
                        let _ = tb.SetProgressValue(hwnd, files_done, files_total);
                    } else {
                        let _ = tb.SetProgressState(hwnd, TBPF_INDETERMINATE);
                    }
                }
            }
            let win_title = if determinate {
                format!("{pct}% - {title} - SnapArc")
            } else {
                format!("{title} - SnapArc")
            };
            if self.last_win_title != win_title {
                let w = to_wide(&win_title);
                unsafe {
                    let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
                }
                self.last_win_title = win_title;
            }

            // Skip GPU paint while minimized to taskbar (still updated taskbar progress & title above!)
            if unsafe { IsIconic(hwnd).as_bool() } {
                return;
            }

            let Some(rt) = self.ensure_target(hwnd) else {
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

            // Unified palette matching SnapArc main window
            let (
                header_top,
                header_bot,
                body_bg,
                panel_bg,
                panel_border,
                footer_bg,
                sep_col,
                text_primary,
                text_muted,
                header_hover,
                track_col,
                bar_left,
                bar_right,
                accent,
                btn_bg,
                btn_hover,
                btn_border,
                danger,
                danger_bg,
                win_border,
            ) = if dark {
                (
                    rgb(0x1D2C3F),
                    rgb(0x152333),
                    rgb(0x141A22),
                    rgb(0x1B2430),
                    rgb(0x2A384A),
                    rgb(0x18202B),
                    rgb(0x263344),
                    rgb(0xE8EEF5),
                    rgb(0x94A6BA),
                    rgba(0xFFFFFF, 0.12),
                    rgb(0x233041),
                    rgb(0x38B6FF),
                    rgb(0x148BE8),
                    rgb(0x38B6FF),
                    rgb(0x222D3B),
                    rgb(0x2B394A),
                    rgb(0x384A60),
                    rgb(0xF87171),
                    rgba(0xEF4444, 0.20),
                    rgb(0x344C66),
                )
            } else {
                (
                    rgb(0xDDF0FF),
                    rgb(0xC7E1FA),
                    rgb(0xFFFFFF),
                    rgb(0xF5F9FE),
                    rgb(0xE1ECF7),
                    rgb(0xF7F9FC),
                    rgb(0xE3EBF3),
                    rgb(0x1E293B),
                    rgb(0x64748B),
                    rgba(0xFFFFFF, 0.56),
                    rgb(0xE6EFF8),
                    rgb(0x34C3FF),
                    rgb(0x008AE8),
                    rgb(0x0096F2),
                    rgb(0xFFFFFF),
                    rgb(0xF0F6FC),
                    rgb(0xCBD8E6),
                    rgb(0xDC2626),
                    rgb(0xFEE2E2),
                    rgb(0x9CBFE3),
                )
            };

            // Compute smoothed speed & ETA
            let avg_bps = if elapsed_secs > 0.05 {
                bytes_done as f64 / elapsed_secs
            } else {
                0.0
            };
            let display_bps = if ewma_bps > 1.0 { ewma_bps } else { avg_bps };
            let speed_text = if display_bps >= 1.0 {
                format!("{}/s", format_bytes(display_bps as u64))
            } else {
                "—".to_string()
            };
            let eta_text = if cancelled {
                "正在取消...".to_string()
            } else if bytes_total > 0 && bytes_done >= bytes_total {
                "即将完成".to_string()
            } else if bytes_total > bytes_done && display_bps > 1024.0 {
                format_duration_eta((bytes_total - bytes_done) as f64 / display_bps)
            } else {
                "计算中...".to_string()
            };
            let files_text = if files_total > 0 {
                format!("{files_done} / {files_total} 个")
            } else if files_done > 0 {
                format!("{files_done} 个")
            } else {
                "准备中".to_string()
            };
            let data_text = if bytes_total > 0 {
                format!(
                    "{} / {}",
                    format_bytes(bytes_done),
                    format_bytes(bytes_total)
                )
            } else if bytes_done > 0 {
                format_bytes(bytes_done)
            } else {
                "—".to_string()
            };
            let sub_text = if cancelled {
                "正在中止任务并清理临时状态...".to_string()
            } else if !item.is_empty() {
                format!("当前文件：{item}")
            } else {
                match phase {
                    TaskPhase::Scanning => "正在扫描归档目录...".to_string(),
                    TaskPhase::Compressing => "正在高速多核压缩...".to_string(),
                    TaskPhase::Finalizing => "正在写入索引并收尾...".to_string(),
                    TaskPhase::Extracting => "正在高速解压...".to_string(),
                }
            };

            // Update hit-test rects
            self.close_btn_rect = rect(w - 36.0, 0.0, w, HUD_TITLE_H);
            self.min_btn_rect = rect(w - 72.0, 0.0, w - 36.0, HUD_TITLE_H);
            let footer_top = h - HUD_FOOTER_H;
            self.cancel_btn_rect = rect(w - 92.0, footer_top + 10.0, w - 16.0, footer_top + 38.0);
            self.bg_btn_rect = rect(w - 190.0, footer_top + 10.0, w - 102.0, footer_top + 38.0);

            let clip_rr = D2D1_ROUNDED_RECT {
                rect: rect(0.5, 0.5, w - 0.5, h - 0.5),
                radiusX: HUD_RADIUS,
                radiusY: HUD_RADIUS,
            };

            unsafe {
                rt.BeginDraw();

                let use_d2d_round_mask = windows_build_number() < 22000;
                let mut pushed_layer = false;
                if use_d2d_round_mask {
                    let transparent = D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    };
                    rt.Clear(Some(&transparent));
                    if let Ok(rgeo) = self.d2d_factory.CreateRoundedRectangleGeometry(&clip_rr)
                        && let Ok(mask_geo) = rgeo.cast::<ID2D1Geometry>()
                    {
                        let params = D2D1_LAYER_PARAMETERS {
                            contentBounds: rect(0.0, 0.0, w, h),
                            geometricMask: std::mem::ManuallyDrop::new(Some(mask_geo)),
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: Matrix3x2::identity(),
                            opacity: 1.0,
                            opacityBrush: std::mem::ManuallyDrop::new(None),
                            layerOptions: D2D1_LAYER_OPTIONS_NONE,
                        };
                        rt.PushLayer(&params, None);
                        let _ = std::mem::ManuallyDrop::into_inner(params.geometricMask);
                        pushed_layer = true;
                    }
                    fill_rect(&rt, rect(0.0, 0.0, w, h), body_bg);
                } else {
                    rt.Clear(Some(&body_bg));
                }

                // 1. Unified Sky-Blue Titlebar
                fill_vgradient(&rt, rect(0.0, 0.0, w, HUD_TITLE_H), header_top, header_bot);
                draw_hline(&rt, 0.0, w, HUD_TITLE_H - 0.5, sep_col);

                // Real SnapArc Logo
                let logo_r = rect(12.0, 8.0, 30.0, 26.0);
                if let Some(ref bmp) = self.logo_bitmap {
                    rt.DrawBitmap(
                        bmp,
                        Some(&logo_r),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else {
                    fill_rrect(&rt, logo_r, 4.0, accent);
                }

                draw_text(
                    &rt,
                    &self.fmt_title,
                    &title,
                    rect(36.0, 0.0, w - 78.0, HUD_TITLE_H),
                    text_primary,
                );

                // Titlebar Minimize button
                if self.hover == HudHover::MinBtn {
                    fill_rect(&rt, self.min_btn_rect, header_hover);
                }
                let mcx = (self.min_btn_rect.left + self.min_btn_rect.right) * 0.5;
                let mcy = (self.min_btn_rect.top + self.min_btn_rect.bottom) * 0.5;
                draw_line(
                    &rt,
                    mcx - 5.0,
                    mcy,
                    mcx + 5.0,
                    mcy,
                    text_primary,
                    1.15,
                    self.round_stroke.as_ref(),
                );

                // Titlebar Close (Cancel) button
                let close_fg = if self.hover == HudHover::CloseBtn {
                    fill_rect(&rt, self.close_btn_rect, rgb(0xE81123));
                    rgb(0xFFFFFF)
                } else {
                    text_primary
                };
                let ccx = (self.close_btn_rect.left + self.close_btn_rect.right) * 0.5;
                let ccy = (self.close_btn_rect.top + self.close_btn_rect.bottom) * 0.5;
                draw_line(
                    &rt,
                    ccx - 4.5,
                    ccy - 4.5,
                    ccx + 4.5,
                    ccy + 4.5,
                    close_fg,
                    1.2,
                    self.round_stroke.as_ref(),
                );
                draw_line(
                    &rt,
                    ccx + 4.5,
                    ccy - 4.5,
                    ccx - 4.5,
                    ccy + 4.5,
                    close_fg,
                    1.2,
                    self.round_stroke.as_ref(),
                );

                // 2. Body: Current item + big percentage + gradient progress bar
                draw_text(
                    &rt,
                    &self.fmt_sm,
                    &sub_text,
                    rect(18.0, 44.0, w - 76.0, 66.0),
                    text_primary,
                );
                let pct_str = if determinate {
                    format!("{pct}%")
                } else {
                    "...".to_string()
                };
                draw_text(
                    &rt,
                    &self.fmt_pct,
                    &pct_str,
                    rect(w - 74.0, 42.0, w - 18.0, 68.0),
                    accent,
                );

                // Progress Track
                let bar_l = 18.0;
                let bar_r = w - 18.0;
                let bar_w = (bar_r - bar_l).max(20.0);
                let bar_y = 74.0;
                let bar_h = 9.0;
                fill_rrect(
                    &rt,
                    rect(bar_l, bar_y, bar_r, bar_y + bar_h),
                    4.5,
                    track_col,
                );

                if determinate {
                    let fill_w = (bar_w * frac.clamp(0.02, 1.0)).max(9.0);
                    fill_hgradient_rrect(
                        &rt,
                        rect(bar_l, bar_y, bar_l + fill_w, bar_y + bar_h),
                        4.5,
                        bar_left,
                        bar_right,
                    );
                } else {
                    // Smooth gliding indeterminate capsule
                    let seg_w = bar_w * 0.28;
                    let t = (self.anim_tick % 40) as f32 / 40.0;
                    let pos = bar_l + t * (bar_w - seg_w);
                    fill_hgradient_rrect(
                        &rt,
                        rect(pos, bar_y, pos + seg_w, bar_y + bar_h),
                        4.5,
                        bar_left,
                        bar_right,
                    );
                }

                // 3. Detailed 4-Metric Info Strip (剩余时间 / 实时速度 / 文件数 / 已处理)
                let panel = rect(18.0, 94.0, w - 18.0, footer_top - 12.0);
                fill_rrect(&rt, panel, 6.0, panel_bg);
                stroke_rrect(&rt, panel, 6.0, panel_border, 1.0);

                let pw = panel.right - panel.left;
                let weights = [0.21f32, 0.22, 0.24, 0.33];
                let metrics = [
                    ("剩余时间", eta_text.as_str()),
                    ("实时速度", speed_text.as_str()),
                    ("文件进度", files_text.as_str()),
                    ("数据进度", data_text.as_str()),
                ];
                let mut cx0 = panel.left;
                for (i, (label, val)) in metrics.iter().enumerate() {
                    let cx1 = if i + 1 == metrics.len() {
                        panel.right
                    } else {
                        cx0 + pw * weights[i]
                    };
                    if i > 0 {
                        draw_vline(&rt, cx0, panel.top + 8.0, panel.bottom - 8.0, panel_border);
                    }
                    draw_text(
                        &rt,
                        &self.fmt_xs,
                        label,
                        rect(cx0 + 10.0, panel.top + 5.0, cx1 - 6.0, panel.top + 22.0),
                        text_muted,
                    );
                    draw_text(
                        &rt,
                        &self.fmt_xs_bold,
                        val,
                        rect(cx0 + 10.0, panel.top + 22.0, cx1 - 6.0, panel.bottom - 5.0),
                        text_primary,
                    );
                    cx0 = cx1;
                }

                // 4. Footer Bar: Elapsed time + 「后台运行」 + 「取消」
                fill_rect(&rt, rect(0.0, footer_top, w, h), footer_bg);
                draw_hline(&rt, 0.0, w, footer_top + 0.5, sep_col);

                let elapsed_lbl = format!("已用时间：{}", format_elapsed(elapsed_secs as u64));
                draw_text(
                    &rt,
                    &self.fmt_xs,
                    &elapsed_lbl,
                    rect(18.0, footer_top, self.bg_btn_rect.left - 8.0, h),
                    text_muted,
                );

                // 「后台运行」button
                let bg_fill = if self.hover == HudHover::BgBtn {
                    btn_hover
                } else {
                    btn_bg
                };
                fill_rrect(&rt, self.bg_btn_rect, 6.0, bg_fill);
                stroke_rrect(&rt, self.bg_btn_rect, 6.0, btn_border, 1.0);
                draw_text(
                    &rt,
                    &self.fmt_xs_center,
                    "后台运行",
                    self.bg_btn_rect,
                    text_primary,
                );

                // 「取消」button
                let (c_fill, c_border, c_fg) = if cancelled {
                    (btn_bg, btn_border, text_muted)
                } else if self.hover == HudHover::CancelBtn {
                    (danger_bg, danger, danger)
                } else {
                    (btn_bg, btn_border, text_primary)
                };
                fill_rrect(&rt, self.cancel_btn_rect, 6.0, c_fill);
                stroke_rrect(&rt, self.cancel_btn_rect, 6.0, c_border, 1.0);
                draw_text(
                    &rt,
                    &self.fmt_xs_center,
                    if cancelled { "取消中" } else { "取消" },
                    self.cancel_btn_rect,
                    c_fg,
                );

                if pushed_layer {
                    rt.PopLayer();
                }

                // Crisp 8-bit anti-aliased rounded window outline
                if let Ok(br) = rt.CreateSolidColorBrush(&win_border, None) {
                    rt.DrawRoundedRectangle(&clip_rr, &br, 1.0, None);
                }

                if rt.EndDraw(None, None).is_err() {
                    self.render_target = None;
                    self.logo_bitmap = None;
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
            WM_ERASEBKGND => return LRESULT(1),
            WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => return LRESULT(0),
            WM_NCACTIVATE => {
                if unsafe { IsIconic(hwnd).as_bool() } {
                    return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(1);
            }
            WM_TIMER if wparam.0 == TIMER_SHOW_HUD => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_SHOW_HUD);
                }
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    let (should_show, start_min) = {
                        let mut g = ctx.shared.lock();
                        if g.visible {
                            (false, false)
                        } else {
                            g.visible = true;
                            (true, g.start_minimized)
                        }
                    };
                    if should_show {
                        unsafe {
                            let cmd = if start_min {
                                SW_MINIMIZE
                            } else if ctx.shared.lock().topmost {
                                SW_SHOWNOACTIVATE
                            } else {
                                SW_SHOW
                            };
                            let _ = ShowWindow(hwnd, cmd);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER_TICK_UI => {
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    ctx.anim_tick = ctx.anim_tick.wrapping_add(1);
                    if ctx.shared.lock().visible && unsafe { !IsIconic(hwnd).as_bool() } {
                        unsafe {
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
                    let _ = KillTimer(Some(hwnd), TIMER_SHOW_HUD);
                    let _ = KillTimer(Some(hwnd), TIMER_TICK_UI);
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_SIZE => {
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    let w = (lparam.0 & 0xFFFF) as u32;
                    let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                    if w > 0
                        && h > 0
                        && let Some(ref rt) = ctx.render_target
                    {
                        let sz = D2D_SIZE_U {
                            width: w,
                            height: h,
                        };
                        unsafe {
                            if rt.Resize(&sz).is_err() {
                                ctx.render_target = None;
                                ctx.logo_bitmap = None;
                            }
                        }
                    }
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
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
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
                    let scale = dpi / 96.0;
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
                    let next = ctx.hit_test_control(x, y);
                    if next != ctx.hover {
                        ctx.hover = next;
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    ctx.mouse_tracked = false;
                    if ctx.hover != HudHover::None {
                        ctx.hover = HudHover::None;
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                if !ptr.is_null() {
                    let ctx = unsafe { &mut *ptr };
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
                    let scale = dpi / 96.0;
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
                    match ctx.hit_test_control(x, y) {
                        HudHover::MinBtn | HudHover::BgBtn => {
                            ctx.send_to_background(hwnd);
                        }
                        HudHover::CloseBtn | HudHover::CancelBtn => {
                            ctx.shared.lock().cancel.cancel();
                            unsafe {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                        }
                        HudHover::None => {}
                    }
                }
                return LRESULT(0);
            }
            WM_NCHITTEST => {
                if !ptr.is_null() {
                    let ctx = unsafe { &*ptr };
                    let mut pt = windows::Win32::Foundation::POINT {
                        x: (lparam.0 & 0xFFFF) as i16 as i32,
                        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                    };
                    unsafe {
                        let _ = ScreenToClient(hwnd, &mut pt);
                    }
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
                    let scale = dpi / 96.0;
                    let x = pt.x as f32 / scale;
                    let y = pt.y as f32 / scale;
                    if ctx.hit_test_control(x, y) != HudHover::None {
                        return LRESULT(HTCLIENT as isize);
                    }
                    // Allow dragging by titlebar or non-button empty regions
                    if y <= HUD_TITLE_H || y < HUD_HEIGHT_DIP - HUD_FOOTER_H {
                        return LRESULT(HTCAPTION as isize);
                    }
                    return LRESULT(HTCLIENT as isize);
                }
            }
            WM_CLOSE => {
                if !ptr.is_null() {
                    let ctx = unsafe { &*ptr };
                    ctx.shared.lock().cancel.cancel();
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

    // ---- Lightweight D2D drawing helpers ----

    fn draw_text(
        rt: &ID2D1HwndRenderTarget,
        fmt: &IDWriteTextFormat,
        text: &str,
        bounds: D2D_RECT_F,
        color: D2D1_COLOR_F,
    ) {
        if text.is_empty() || bounds.right <= bounds.left {
            return;
        }
        let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
                rt.DrawText(
                    &wide,
                    fmt,
                    &bounds,
                    &br,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    fn fill_rect(rt: &ID2D1HwndRenderTarget, r: D2D_RECT_F, color: D2D1_COLOR_F) {
        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
                rt.FillRectangle(&r, &br);
            }
        }
    }

    fn fill_rrect(rt: &ID2D1HwndRenderTarget, r: D2D_RECT_F, radius: f32, color: D2D1_COLOR_F) {
        let rr = D2D1_ROUNDED_RECT {
            rect: r,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
                rt.FillRoundedRectangle(&rr, &br);
            }
        }
    }

    fn stroke_rrect(
        rt: &ID2D1HwndRenderTarget,
        r: D2D_RECT_F,
        radius: f32,
        color: D2D1_COLOR_F,
        stroke_w: f32,
    ) {
        let rr = D2D1_ROUNDED_RECT {
            rect: r,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
                rt.DrawRoundedRectangle(&rr, &br, stroke_w, None);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_line(
        rt: &ID2D1HwndRenderTarget,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: D2D1_COLOR_F,
        stroke_w: f32,
        style: Option<&ID2D1StrokeStyle>,
    ) {
        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
                rt.DrawLine(
                    Vector2 { X: x1, Y: y1 },
                    Vector2 { X: x2, Y: y2 },
                    &br,
                    stroke_w,
                    style,
                );
            }
        }
    }

    fn draw_hline(rt: &ID2D1HwndRenderTarget, x1: f32, x2: f32, y: f32, color: D2D1_COLOR_F) {
        draw_line(rt, x1, y, x2, y, color, 1.0, None);
    }

    fn draw_vline(rt: &ID2D1HwndRenderTarget, x: f32, y1: f32, y2: f32, color: D2D1_COLOR_F) {
        draw_line(rt, x, y1, x, y2, color, 1.0, None);
    }

    fn fill_vgradient(
        rt: &ID2D1HwndRenderTarget,
        r: D2D_RECT_F,
        top_col: D2D1_COLOR_F,
        bot_col: D2D1_COLOR_F,
    ) {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: top_col,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: bot_col,
            },
        ];
        unsafe {
            if let Ok(coll) =
                rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            {
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 { X: 0.0, Y: r.top },
                    endPoint: Vector2 {
                        X: 0.0,
                        Y: r.bottom,
                    },
                };
                if let Ok(br) = rt.CreateLinearGradientBrush(&props, None, &coll) {
                    rt.FillRectangle(&r, &br);
                }
            }
        }
    }

    fn fill_hgradient_rrect(
        rt: &ID2D1HwndRenderTarget,
        r: D2D_RECT_F,
        radius: f32,
        left_col: D2D1_COLOR_F,
        right_col: D2D1_COLOR_F,
    ) {
        let rr = D2D1_ROUNDED_RECT {
            rect: r,
            radiusX: radius,
            radiusY: radius,
        };
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: left_col,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: right_col,
            },
        ];
        unsafe {
            if let Ok(coll) =
                rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            {
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 { X: r.left, Y: 0.0 },
                    endPoint: Vector2 { X: r.right, Y: 0.0 },
                };
                if let Ok(br) = rt.CreateLinearGradientBrush(&props, None, &coll) {
                    rt.FillRoundedRectangle(&rr, &br);
                }
            }
        }
    }

    fn decode_png_to_d2d_bitmap(
        rt: &ID2D1HwndRenderTarget,
        png_bytes: &[u8],
    ) -> Option<ID2D1Bitmap> {
        unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let stream = wic.CreateStream().ok()?;
            stream.InitializeFromMemory(png_bytes).ok()?;
            let decoder = wic
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let converter = wic.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;

            let mut w = 0u32;
            let mut h = 0u32;
            converter.GetSize(&mut w, &mut h).ok()?;
            if w == 0 || h == 0 {
                return None;
            }
            let stride = w * 4;
            let mut pixels = vec![0u8; (stride * h) as usize];
            converter
                .CopyPixels(std::ptr::null(), stride, &mut pixels)
                .ok()?;

            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            rt.CreateBitmap(
                D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                Some(pixels.as_ptr().cast()),
                stride,
                &props,
            )
            .ok()
        }
    }

    // ---- Native Password & Conflict Dialogs ----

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
                w!("Microsoft YaHei UI"),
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

    /// Show a crisp error dialog if a fast-path task encounters a fatal failure.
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

    /// Handle to an independent Win32 + Direct2D progress window.
    /// Implements `TaskCallbacks` directly so `ArchiveEngine` can stream progress and
    /// password/conflict requests without blocking the main browser window.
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

            let now = Instant::now();
            let shared = Arc::new(Mutex::new(HudSharedState {
                title: config.title,
                phase: TaskPhase::Scanning,
                current_item: String::new(),
                fraction: 0.0,
                bytes_done: 0,
                bytes_total: 0,
                files_done: 0,
                files_total: 0,
                started: now,
                last_sample_at: now,
                last_sample_bytes: 0,
                ewma_bps: 0.0,
                visible: false,
                dark,
                start_minimized: config.start_minimized,
                topmost: config.topmost,
                cancel,
            }));

            let hwnd_raw = Arc::new(Mutex::new(0isize));
            let (dialog_tx, dialog_rx) = unbounded();
            let (ready_tx, ready_rx) = unbounded();

            let shared_bg = Arc::clone(&shared);
            let hwnd_bg = Arc::clone(&hwnd_raw);
            let delay_ms = config.delay_ms;
            let topmost = config.topmost;
            let start_minimized = config.start_minimized;

            let thread = std::thread::Builder::new()
                .name("snaparc-progress-hud".to_string())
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

                    let make_fmt =
                        |size: f32,
                         weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
                         align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT|
                         -> Option<IDWriteTextFormat> {
                            let fmt = dwrite_factory
                                .CreateTextFormat(
                                    w!("Microsoft YaHei UI"),
                                    None,
                                    weight,
                                    DWRITE_FONT_STYLE_NORMAL,
                                    DWRITE_FONT_STRETCH_NORMAL,
                                    size,
                                    w!("zh-CN"),
                                )
                                .ok()?;
                            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            let _ = fmt.SetTextAlignment(align);
                            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                            if let Ok(sign) = dwrite_factory.CreateEllipsisTrimmingSign(&fmt) {
                                let trim = DWRITE_TRIMMING {
                                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                                    delimiter: 0,
                                    delimiterCount: 0,
                                };
                                let _ = fmt.SetTrimming(&trim, Some(&sign));
                            }
                            Some(fmt)
                        };

                    let (
                        Some(fmt_title),
                        Some(fmt_sm),
                        Some(fmt_pct),
                        Some(fmt_xs),
                        Some(fmt_xs_center),
                        Some(fmt_xs_bold),
                    ) = (
                        make_fmt(
                            12.5,
                            DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        ),
                        make_fmt(
                            12.5,
                            DWRITE_FONT_WEIGHT_NORMAL,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        ),
                        make_fmt(
                            16.0,
                            DWRITE_FONT_WEIGHT_BOLD,
                            DWRITE_TEXT_ALIGNMENT_TRAILING,
                        ),
                        make_fmt(
                            11.5,
                            DWRITE_FONT_WEIGHT_NORMAL,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        ),
                        make_fmt(
                            12.0,
                            DWRITE_FONT_WEIGHT_NORMAL,
                            DWRITE_TEXT_ALIGNMENT_CENTER,
                        ),
                        make_fmt(
                            12.0,
                            DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        ),
                    )
                    else {
                        let _ = ready_tx.send(());
                        CoUninitialize();
                        return;
                    };

                    let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        ..Default::default()
                    };
                    let round_stroke = d2d_factory.CreateStrokeStyle(&stroke_props, None).ok();

                    let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                    let class_name = w!("SnapArcProgressHudClass");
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
                        style: CS_HREDRAW | CS_VREDRAW,
                        lpfnWndProc: Some(hud_wnd_proc),
                        hInstance: hinst,
                        hIcon: app_icon,
                        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                        lpszClassName: class_name,
                        ..Default::default()
                    };
                    let _ = RegisterClassW(&wc);

                    let sw = GetSystemMetrics(SM_CXSCREEN);
                    let sh = GetSystemMetrics(SM_CYSCREEN);
                    let stagger = (HUD_STAGGER.fetch_add(1, Ordering::Relaxed) % 5) as i32 * 26;
                    let ex_style = if topmost && !start_minimized {
                        WS_EX_TOPMOST | WS_EX_APPWINDOW
                    } else {
                        WS_EX_APPWINDOW
                    };

                    let Ok(hwnd) = CreateWindowExW(
                        ex_style,
                        class_name,
                        w!("SnapArc"),
                        WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
                        (sw - HUD_WIDTH_DIP as i32) / 2 + stagger,
                        (sh - HUD_HEIGHT_DIP as i32) / 2 + stagger,
                        HUD_WIDTH_DIP as i32,
                        HUD_HEIGHT_DIP as i32,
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
                    let dpi = GetDpiForWindow(hwnd).max(96) as f32;
                    let scale = dpi / 96.0;
                    let w_px = (HUD_WIDTH_DIP * scale).round() as i32;
                    let h_px = (HUD_HEIGHT_DIP * scale).round() as i32;
                    let x = ((sw - w_px) / 2 + stagger).clamp(16, (sw - w_px - 16).max(16));
                    let y = ((sh - h_px) / 2 + stagger).clamp(16, (sh - h_px - 48).max(16));
                    let _ =
                        SetWindowPos(hwnd, None, x, y, w_px, h_px, SWP_NOZORDER | SWP_NOACTIVATE);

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

                    apply_dark_mode_attribute(hwnd.0 as isize, dark);
                    apply_window_rounded_corners(hwnd.0 as isize, HUD_RADIUS as i32);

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
                        logo_bitmap: None,
                        round_stroke,
                        fmt_title,
                        fmt_sm,
                        fmt_pct,
                        fmt_xs,
                        fmt_xs_center,
                        fmt_xs_bold,
                        taskbar,
                        hover: HudHover::None,
                        mouse_tracked: false,
                        anim_tick: 0,
                        last_win_title: String::new(),
                        min_btn_rect: D2D_RECT_F::default(),
                        close_btn_rect: D2D_RECT_F::default(),
                        bg_btn_rect: D2D_RECT_F::default(),
                        cancel_btn_rect: D2D_RECT_F::default(),
                    });
                    SetWindowLongPtrW(
                        hwnd,
                        GWLP_USERDATA,
                        (&mut *ctx as *mut HudWindowCtx) as isize,
                    );

                    *hwnd_bg.lock() = hwnd.0 as isize;

                    // Light UI refresh timer for elapsed clock & indeterminate sweep
                    SetTimer(Some(hwnd), TIMER_TICK_UI, 80, None);

                    if delay_ms == 0 {
                        ctx.shared.lock().visible = true;
                        let cmd = if start_minimized {
                            SW_MINIMIZE
                        } else if topmost {
                            SW_SHOWNOACTIVATE
                        } else {
                            SW_SHOW
                        };
                        let _ = ShowWindow(hwnd, cmd);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    } else {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        SetTimer(Some(hwnd), TIMER_SHOW_HUD, delay_ms as u32, None);
                    }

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

            let _ = ready_rx.recv_timeout(Duration::from_millis(300));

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
                let now = Instant::now();
                let dt = now.duration_since(g.last_sample_at).as_secs_f64();
                if dt >= 0.15 {
                    let delta = event.bytes_done.saturating_sub(g.last_sample_bytes);
                    let inst_bps = delta as f64 / dt;
                    g.ewma_bps = if g.ewma_bps <= 1.0 {
                        inst_bps
                    } else {
                        0.35 * inst_bps + 0.65 * g.ewma_bps
                    };
                    g.last_sample_at = now;
                    g.last_sample_bytes = event.bytes_done;
                }
                g.phase = event.phase;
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

//! Pure Direct2D + DirectWrite + WIC renderer for SnapArc's native Windows desktop UI.
//!
//! Draws the entire interface (real PNG logo, 3-tier sky-blue gradient header, vector toolbar
//! icons, virtualized 5-column/4-column file list, yellow folders, optional tree sidebar,
//! status bar, polished sky-blue modals, progress overlay, and auto-dismissing toast) with
//! zero GPU 3D driver bloat and records exact hit-test rects in a single pass.

#![cfg(windows)]

use crate::state::{
    ActiveModal, ActiveTask, AppState, encoding_short_label, file_icon_kind, file_type_label,
    format_unix_timestamp,
};
use crate::theme::{Palette, rgba};
use snaparc_core::{
    ArchiveFormat, CompressionLevel, ConflictPolicy, DoubleClickAction, SmartExtractMode,
    SortField, ThemeMode, format_bytes,
};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS,
    D2D1_LINE_JOIN_ROUND, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1Geometry, ID2D1HwndRenderTarget,
    ID2D1PathGeometry, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::Interface;
use windows::core::w;
use windows_numerics::{Matrix3x2, Vector2};

/// Real SnapArc icon bundled directly into the binary (`assets/icon/snaparc.png`).
const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../assets/icon/snaparc.png");

pub const TITLE_H: f32 = 30.0;
pub const TOOLBAR_H: f32 = 72.0;
pub const ADDR_H: f32 = 38.0;
pub const HEADER_H: f32 = TITLE_H + TOOLBAR_H + ADDR_H; // 140.0
pub const TABLE_HEADER_H: f32 = 27.0;
pub const ROW_H: f32 = 26.0;
pub const SIDEBAR_W: f32 = 210.0;
pub const SIDEBAR_ROW_H: f32 = 25.0;
pub const STATUS_H: f32 = 26.0;
pub const WINDOW_RADIUS: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    // Titlebar controls
    TitleDrag,
    MenuFile,
    MenuAction,
    MenuSettings,
    MenuHelp,
    ToggleTheme,
    WinMinimize,
    WinMaximize,
    WinClose,
    // Toolbar buttons
    ToolAdd,
    ToolExtractTo,
    ToolQuickExtract,
    ToolOpen,
    ToolEncoding,
    ToolSettings,
    // Navigation & address bar
    NavUp,
    NavToggleSidebar,
    NavRoot,
    AddrRoot,
    AddrCrumb(u32),
    AddrEncoding,
    SearchClear,
    // Welcome actions
    WelcomeOpen,
    WelcomeCompress,
    WelcomeSettings,
    // Sidebar
    SidebarRow(u32),
    SidebarToggle(u32),
    SidebarScrollTrack,
    // File table
    ColSort(SortField),
    RowParent,
    ArchiveRow(u32),
    LocalRow(usize),
    ListScrollTrack,
    ListScrollThumb,
    // Floating toast
    ToastDismiss,
    // Modal overlays
    ModalBackdrop,
    ModalCard,
    ModalClose,
    // Confirm leave archive
    LeaveArchiveConfirm,
    LeaveArchiveCancel,
    // Settings controls
    SetSmart,
    SetAutoRename,
    SetOpenAfter,
    SetTrashAfter,
    SetDoubleClick(DoubleClickAction),
    SetToggleContextMenu,
    SetToggleFileAssoc,
    SetTheme(ThemeMode),
    // Compress modal controls
    CmpAddFiles,
    CmpAddFolder,
    CmpClear,
    CmpFormat(ArchiveFormat),
    CmpLevel(CompressionLevel),
    CmpTogglePw,
    CmpStart,
    // Extract-To modal controls
    ExtPathDropdown,
    ExtBrowseFolder,
    ExtToggleOpenAfter,
    ExtToggleSmartUnwrap,
    ExtToggleMoveTrash,
    ExtToggleSubfolder,
    ExtToggleAutoRename,
    ExtToggleBackground,
    ExtSaveDefaults,
    ExtStart,
    // Password modal
    PwSubmit,
    // Progress overlay
    TaskCancel,
}

#[derive(Default)]
pub struct UiLayout {
    pub hits: Vec<(D2D_RECT_F, HitTarget)>,
    pub width: f32,
    pub height: f32,
    pub search_edit_rect: Option<D2D_RECT_F>,
    pub modal_pw_edit_rect: Option<D2D_RECT_F>,
    pub modal_extract_edit_rect: Option<D2D_RECT_F>,
    pub list_body_rect: D2D_RECT_F,
    pub sidebar_body_rect: D2D_RECT_F,
    pub list_content_h: f32,
    pub sidebar_content_h: f32,
    pub list_thumb_rect: Option<D2D_RECT_F>,
    pub list_track_rect: Option<D2D_RECT_F>,
}

impl UiLayout {
    pub fn clear(&mut self, w: f32, h: f32) {
        self.hits.clear();
        self.width = w;
        self.height = h;
        self.search_edit_rect = None;
        self.modal_pw_edit_rect = None;
        self.modal_extract_edit_rect = None;
        self.list_body_rect = D2D_RECT_F::default();
        self.sidebar_body_rect = D2D_RECT_F::default();
        self.list_content_h = 0.0;
        self.sidebar_content_h = 0.0;
        self.list_thumb_rect = None;
        self.list_track_rect = None;
    }

    #[inline]
    pub fn push(&mut self, rect: D2D_RECT_F, target: HitTarget) {
        self.hits.push((rect, target));
    }

    /// Top-most hit test (iterates in reverse paint order so overlays always win).
    pub fn hit_test(&self, x: f32, y: f32) -> Option<HitTarget> {
        for &(r, target) in self.hits.iter().rev() {
            if x >= r.left && x <= r.right && y >= r.top && y <= r.bottom {
                return Some(target);
            }
        }
        None
    }

    pub fn rect_of(&self, target: HitTarget) -> Option<D2D_RECT_F> {
        self.hits
            .iter()
            .rev()
            .find(|&&(_, t)| t == target)
            .map(|&(r, _)| r)
    }
}

pub struct D2dRenderer {
    d2d: ID2D1Factory,
    _dwrite: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    logo_bitmap: Option<ID2D1Bitmap>,
    round_stroke: Option<ID2D1StrokeStyle>,
    // Cached DirectWrite text formats
    fmt_xs: IDWriteTextFormat,
    fmt_xs_center: IDWriteTextFormat,
    fmt_xs_right: IDWriteTextFormat,
    fmt_xs_bold: IDWriteTextFormat,
    fmt_sm: IDWriteTextFormat,
    fmt_sm_bold: IDWriteTextFormat,
    fmt_sm_wrap: IDWriteTextFormat,
    fmt_md_bold: IDWriteTextFormat,
    fmt_lg_bold: IDWriteTextFormat,
}

impl D2dRenderer {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| e.to_string())?;
            let dwrite: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(|e| e.to_string())?;

            let make_fmt = |size: f32,
                            weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
                            align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
                            wrap: bool|
             -> Result<IDWriteTextFormat, String> {
                let fmt = dwrite
                    .CreateTextFormat(
                        w!("Microsoft YaHei UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("zh-CN"),
                    )
                    .map_err(|e| e.to_string())?;
                let _ = fmt.SetTextAlignment(align);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(if wrap {
                    DWRITE_WORD_WRAPPING_WRAP
                } else {
                    DWRITE_WORD_WRAPPING_NO_WRAP
                });
                if !wrap && let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(&fmt) {
                    let trim = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    let _ = fmt.SetTrimming(&trim, Some(&sign));
                }
                Ok(fmt)
            };

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let round_stroke = d2d.CreateStrokeStyle(&stroke_props, None).ok();

            Ok(Self {
                fmt_xs: make_fmt(
                    12.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    false,
                )?,
                fmt_xs_center: make_fmt(
                    12.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    false,
                )?,
                fmt_xs_right: make_fmt(
                    12.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    false,
                )?,
                fmt_xs_bold: make_fmt(
                    12.0,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    false,
                )?,
                fmt_sm: make_fmt(
                    13.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    false,
                )?,
                fmt_sm_bold: make_fmt(
                    13.0,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    false,
                )?,
                fmt_sm_wrap: make_fmt(
                    13.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    true,
                )?,
                fmt_md_bold: make_fmt(
                    15.0,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    false,
                )?,
                fmt_lg_bold: make_fmt(
                    17.0,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    false,
                )?,
                d2d,
                _dwrite: dwrite,
                rt: None,
                logo_bitmap: None,
                round_stroke,
            })
        }
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32) {
        if let Some(ref rt) = self.rt {
            let sz = D2D_SIZE_U {
                width: width_px.max(1),
                height: height_px.max(1),
            };
            unsafe {
                if rt.Resize(&sz).is_err() {
                    self.rt = None;
                    self.logo_bitmap = None;
                }
            }
        }
    }

    pub fn set_dpi(&self, dpi: f32) {
        if let Some(ref rt) = self.rt {
            unsafe {
                rt.SetDpi(dpi, dpi);
            }
        }
    }

    fn ensure_target(&mut self, hwnd: HWND) -> Option<ID2D1HwndRenderTarget> {
        if self.rt.is_none() {
            unsafe {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let sz = D2D_SIZE_U {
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
                    pixelSize: sz,
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                if let Ok(rt) = self.d2d.CreateHwndRenderTarget(&props, &hwnd_props) {
                    self.logo_bitmap = decode_png_to_d2d_bitmap(&rt, LOGO_PNG_BYTES);
                    self.rt = Some(rt);
                }
            }
        }
        self.rt.clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        hwnd: HWND,
        state: &AppState,
        hover: Option<HitTarget>,
        is_maximized: bool,
        search_focused: bool,
        layout: &mut UiLayout,
    ) {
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
        layout.clear(w, h);

        let pal = Palette::for_mode(state.effective_dark_mode());

        unsafe {
            rt.BeginDraw();

            let clip_rr = D2D1_ROUNDED_RECT {
                rect: rect(0.5, 0.5, w - 0.5, h - 0.5),
                radiusX: WINDOW_RADIUS,
                radiusY: WINDOW_RADIUS,
            };

            let use_d2d_round_mask =
                !is_maximized && snaparc_win::theme_dwm::windows_build_number() < 22000;
            let mut pushed_round_layer = false;
            if use_d2d_round_mask {
                let clear_transparent = D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                };
                rt.Clear(Some(&clear_transparent));
                if let Ok(rgeo) = self.d2d.CreateRoundedRectangleGeometry(&clip_rr)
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
                    // Drop the COM reference now that PushLayer has AddRef'd it internally.
                    let _ = std::mem::ManuallyDrop::into_inner(params.geometricMask);
                    pushed_round_layer = true;
                }
                fill_rect(&rt, rect(0.0, 0.0, w, h), pal.list_bg);
            } else {
                rt.Clear(Some(&pal.list_bg));
            }

            self.draw_header(
                &rt,
                &pal,
                state,
                hover,
                is_maximized,
                search_focused,
                w,
                layout,
            );

            let status_h = if state.config.appearance.show_status_bar {
                STATUS_H
            } else {
                0.0
            };
            let body_top = HEADER_H;
            let body_bottom = (h - status_h).max(body_top);

            if state.archive.is_some() || state.local_dir.is_some() {
                self.draw_browser(&rt, &pal, state, hover, w, body_top, body_bottom, layout);
            } else {
                self.draw_welcome(&rt, &pal, hover, w, body_top, body_bottom, layout);
            }

            if state.config.appearance.show_status_bar {
                self.draw_status_bar(&rt, &pal, state, w, h);
            }

            if let Some((ref msg, is_err)) = state.toast {
                self.draw_toast(&rt, &pal, msg, is_err, hover, w, h, layout);
            }

            if let Some(ref task) = state.active_task {
                self.draw_progress_overlay(&rt, &pal, task, hover, w, h, layout);
            } else if state.active_modal != ActiveModal::None {
                self.draw_active_modal(&rt, &pal, state, hover, w, h, layout);
            }

            if pushed_round_layer {
                rt.PopLayer();
            }

            // Crisp 8-bit anti-aliased outer rounded border when windowed
            if !is_maximized && let Ok(br) = rt.CreateSolidColorBrush(&pal.window_border, None) {
                rt.DrawRoundedRectangle(&clip_rr, &br, 1.0, None);
            }

            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
                self.logo_bitmap = None;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_header(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        is_maximized: bool,
        search_focused: bool,
        w: f32,
        layout: &mut UiLayout,
    ) {
        // 3-tier unified sky-blue gradient background
        fill_vgradient(
            rt,
            rect(0.0, 0.0, w, HEADER_H),
            pal.header_top,
            pal.header_bottom,
        );
        draw_hline(rt, 0.0, w, HEADER_H - 0.5, pal.table_header_border);

        self.draw_title_row(rt, pal, state, hover, is_maximized, w, layout);
        self.draw_big_toolbar(rt, pal, state, hover, w, layout);
        self.draw_address_row(rt, pal, state, hover, search_focused, w, layout);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_title_row(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        is_maximized: bool,
        w: f32,
        layout: &mut UiLayout,
    ) {
        // Rightmost native caption buttons: Min (36), Max (36), Close (38)
        let close_r = rect(w - 38.0, 0.0, w, TITLE_H);
        let max_r = rect(w - 74.0, 0.0, w - 38.0, TITLE_H);
        let min_r = rect(w - 110.0, 0.0, w - 74.0, TITLE_H);

        // Theme toggle + top-right text menus right next to caption buttons
        let theme_r = rect(min_r.left - 30.0, 3.0, min_r.left - 4.0, TITLE_H - 3.0);
        let help_r = rect(theme_r.left - 40.0, 3.0, theme_r.left - 2.0, TITLE_H - 3.0);
        let set_r = rect(help_r.left - 40.0, 3.0, help_r.left - 2.0, TITLE_H - 3.0);
        let act_r = rect(set_r.left - 40.0, 3.0, set_r.left - 2.0, TITLE_H - 3.0);
        let file_r = rect(act_r.left - 40.0, 3.0, act_r.left - 2.0, TITLE_H - 3.0);

        // Left title drag zone (everything left of `文件`)
        let drag_r = rect(0.0, 0.0, (file_r.left - 4.0).max(40.0), TITLE_H);
        layout.push(drag_r, HitTarget::TitleDrag);

        // Real SnapArc logo (`assets/icon/snaparc.png`) at top-left!
        self.draw_logo(rt, rect(10.0, 6.0, 28.0, 24.0), pal);

        let title_str = state.window_title();
        draw_text(
            rt,
            &self.fmt_xs,
            &title_str,
            rect(34.0, 0.0, (drag_r.right - 6.0).max(36.0), TITLE_H),
            pal.header_text,
        );

        // Text menu items: 文件 / 操作 / 设置 / 帮助
        for (r, target, lbl) in [
            (file_r, HitTarget::MenuFile, "文件"),
            (act_r, HitTarget::MenuAction, "操作"),
            (set_r, HitTarget::MenuSettings, "设置"),
            (help_r, HitTarget::MenuHelp, "帮助"),
        ] {
            layout.push(r, target);
            if hover == Some(target) {
                fill_rrect(rt, r, 4.0, pal.header_hover);
            }
            draw_text(rt, &self.fmt_xs_center, lbl, r, pal.header_text);
        }

        // Theme switch button (Sleek Moon / Sun)
        layout.push(theme_r, HitTarget::ToggleTheme);
        let theme_hovered = hover == Some(HitTarget::ToggleTheme);
        if theme_hovered {
            fill_rrect(rt, theme_r, 4.0, pal.header_hover);
        }
        let theme_fg = if theme_hovered {
            pal.header_text
        } else {
            pal.header_muted
        };
        self.draw_theme_icon(rt, theme_r, pal.dark, theme_fg);

        // Caption Minimize
        layout.push(min_r, HitTarget::WinMinimize);
        if hover == Some(HitTarget::WinMinimize) {
            fill_rect(rt, min_r, pal.header_hover);
        }
        let cx = (min_r.left + min_r.right) * 0.5;
        let cy = (min_r.top + min_r.bottom) * 0.5;
        draw_line(rt, cx - 5.0, cy, cx + 5.0, cy, pal.header_text, 1.15);

        // Caption Maximize / Restore
        layout.push(max_r, HitTarget::WinMaximize);
        if hover == Some(HitTarget::WinMaximize) {
            fill_rect(rt, max_r, pal.header_hover);
        }
        let cx = (max_r.left + max_r.right) * 0.5;
        let cy = (max_r.top + max_r.bottom) * 0.5;
        if is_maximized {
            stroke_rect(
                rt,
                rect(cx - 2.5, cy - 5.0, cx + 5.0, cy + 2.5),
                pal.header_text,
                1.1,
            );
            fill_rect(
                rt,
                rect(cx - 4.5, cy - 2.5, cx + 3.0, cy + 5.0),
                pal.header_top,
            );
            stroke_rect(
                rt,
                rect(cx - 4.5, cy - 2.5, cx + 3.0, cy + 5.0),
                pal.header_text,
                1.1,
            );
        } else {
            stroke_rect(
                rt,
                rect(cx - 4.5, cy - 4.5, cx + 4.5, cy + 4.5),
                pal.header_text,
                1.1,
            );
        }

        // Caption Close
        layout.push(close_r, HitTarget::WinClose);
        let close_fg = if hover == Some(HitTarget::WinClose) {
            fill_rect(rt, close_r, pal.close_hover);
            pal.white
        } else {
            pal.header_text
        };
        let cx = (close_r.left + close_r.right) * 0.5;
        let cy = (close_r.top + close_r.bottom) * 0.5;
        self.draw_styled_line(rt, cx - 4.5, cy - 4.5, cx + 4.5, cy + 4.5, close_fg, 1.2);
        self.draw_styled_line(rt, cx + 4.5, cy - 4.5, cx - 4.5, cy + 4.5, close_fg, 1.2);
    }

    fn draw_big_toolbar(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        w: f32,
        layout: &mut UiLayout,
    ) {
        let has_archive = state.archive.is_some();
        let has_local_archive = state.selected_local_archive().is_some();
        let can_extract = has_archive || has_local_archive;
        let has_selection = !state.selected_nodes.is_empty();

        let extract_label = if has_archive && has_selection {
            "解压选中"
        } else {
            "解压到"
        };

        let items: [(HitTarget, &str, bool, u8); 6] = [
            (HitTarget::ToolAdd, "添加", true, 0),
            (HitTarget::ToolExtractTo, extract_label, can_extract, 1),
            (HitTarget::ToolQuickExtract, "一键解压", can_extract, 2),
            (HitTarget::ToolOpen, "打开", true, 3),
            (HitTarget::ToolEncoding, "编码", true, 4),
            (HitTarget::ToolSettings, "工具设置", true, 5),
        ];

        let mut x = 12.0;
        let y_top = TITLE_H + 5.0;
        let btn_w = 68.0;
        let btn_h = 62.0;

        for (target, label, enabled, icon_idx) in items {
            let r = rect(x, y_top, x + btn_w, y_top + btn_h);
            if enabled {
                layout.push(r, target);
                if hover == Some(target) {
                    fill_rrect(rt, r, 7.0, pal.header_hover);
                    stroke_rrect(
                        rt,
                        rect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5),
                        7.0,
                        if pal.dark {
                            rgba(0xFFFFFF, 0.14)
                        } else {
                            rgba(0xFFFFFF, 0.85)
                        },
                        1.0,
                    );
                }
            }
            let (icon_top, icon_bot) = if enabled {
                (pal.toolbar_icon_top, pal.toolbar_icon_bottom)
            } else {
                (pal.toolbar_icon_disabled, pal.toolbar_icon_disabled)
            };
            let label_color = if enabled {
                pal.header_text
            } else {
                pal.header_muted
            };
            let icon_cx = x + btn_w * 0.5;
            let icon_cy = y_top + 22.0;
            self.draw_toolbar_icon(rt, icon_idx, icon_cx, icon_cy, icon_top, icon_bot);
            draw_text(
                rt,
                &self.fmt_xs_center,
                label,
                rect(x, y_top + 41.0, x + btn_w, y_top + 59.0),
                label_color,
            );
            x += btn_w + 6.0;
        }

        // Right refined capsule badge (`ZIP · UTF-8`) when an archive is open
        if let Some(ref arc) = state.archive {
            let badge_w = if arc.tree.has_encrypted() {
                114.0
            } else {
                96.0
            };
            let badge_r = rect(w - badge_w - 14.0, TITLE_H + 23.0, w - 14.0, TITLE_H + 47.0);
            fill_rrect(rt, badge_r, 12.0, pal.badge_bg);
            stroke_rrect(rt, badge_r, 12.0, pal.badge_border, 1.0);
            let txt = if arc.tree.has_encrypted() {
                format!(
                    "{} · {} 🔒",
                    arc.format.display_name(),
                    arc.detected_encoding
                )
            } else {
                format!("{} · {}", arc.format.display_name(), arc.detected_encoding)
            };
            draw_text(rt, &self.fmt_xs_center, &txt, badge_r, pal.accent);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_address_row(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        search_focused: bool,
        w: f32,
        layout: &mut UiLayout,
    ) {
        let y = TITLE_H + TOOLBAR_H + 2.0;
        let row_h = 28.0;

        let in_archive = state.archive.is_some();
        let in_local = state.local_dir.is_some();
        let can_up = in_archive
            || state
                .local_dir
                .as_ref()
                .is_some_and(|d| !d.as_os_str().is_empty());
        let can_root = in_archive && state.current_dir != 0;

        // Left 3 compact nav icon buttons: Up, Tree Toggle, Root
        let up_r = rect(10.0, y + 1.0, 36.0, y + row_h - 1.0);
        let tree_r = rect(40.0, y + 1.0, 66.0, y + row_h - 1.0);
        let root_r = rect(70.0, y + 1.0, 96.0, y + row_h - 1.0);

        if can_up {
            layout.push(up_r, HitTarget::NavUp);
            if hover == Some(HitTarget::NavUp) {
                fill_rrect(rt, up_r, 4.0, pal.header_hover);
            }
        }
        self.draw_up_arrow_icon(
            rt,
            up_r,
            if can_up {
                pal.accent
            } else {
                pal.toolbar_icon_disabled
            },
        );

        layout.push(tree_r, HitTarget::NavToggleSidebar);
        if state.config.appearance.show_sidebar_tree && in_archive {
            fill_rrect(rt, tree_r, 4.0, pal.header_active);
        } else if hover == Some(HitTarget::NavToggleSidebar) {
            fill_rrect(rt, tree_r, 4.0, pal.header_hover);
        }
        self.draw_sidebar_toggle_icon(rt, tree_r, pal.accent);

        if can_root {
            layout.push(root_r, HitTarget::NavRoot);
            if hover == Some(HitTarget::NavRoot) {
                fill_rrect(rt, root_r, 4.0, pal.header_hover);
            }
        }
        self.draw_mini_folder_outline(
            rt,
            root_r,
            if can_root {
                pal.accent
            } else {
                pal.toolbar_icon_disabled
            },
        );

        // Right white Search Box (210 DIP wide)
        let search_w = 210.0;
        let search_r = rect(w - search_w - 10.0, y, w - 10.0, y + row_h);
        fill_rrect(rt, search_r, 5.0, pal.addr_bg);
        stroke_rrect(
            rt,
            search_r,
            5.0,
            if search_focused {
                pal.accent
            } else {
                pal.addr_border
            },
            if search_focused { 1.3 } else { 1.0 },
        );
        self.draw_search_icon(
            rt,
            search_r.left + 13.0,
            y + row_h * 0.5,
            if search_focused {
                pal.accent
            } else {
                pal.row_muted
            },
        );

        let has_query = !state.search_query.is_empty();
        let edit_right = if has_query {
            let clr_r = rect(
                search_r.right - 22.0,
                y + 3.0,
                search_r.right - 3.0,
                y + row_h - 3.0,
            );
            layout.push(clr_r, HitTarget::SearchClear);
            if hover == Some(HitTarget::SearchClear) {
                fill_rrect(rt, clr_r, 3.0, pal.row_hover);
            }
            let cx = (clr_r.left + clr_r.right) * 0.5;
            let cy = (clr_r.top + clr_r.bottom) * 0.5;
            self.draw_styled_line(
                rt,
                cx - 3.5,
                cy - 3.5,
                cx + 3.5,
                cy + 3.5,
                pal.row_muted,
                1.2,
            );
            self.draw_styled_line(
                rt,
                cx + 3.5,
                cy - 3.5,
                cx - 3.5,
                cy + 3.5,
                pal.row_muted,
                1.2,
            );
            search_r.right - 24.0
        } else {
            search_r.right - 6.0
        };
        layout.search_edit_rect = Some(rect(
            search_r.left + 24.0,
            y + 4.5,
            edit_right,
            y + row_h - 4.0,
        ));

        // Center crisp white address box
        let addr_r = rect(104.0, y, (search_r.left - 8.0).max(180.0), y + row_h);
        fill_rrect(rt, addr_r, 5.0, pal.addr_bg);
        stroke_rrect(rt, addr_r, 5.0, pal.addr_border, 1.0);

        // Leading icon inside address box: real SnapArc logo for archives, yellow folder for local dir
        if in_local {
            self.draw_yellow_folder(rt, pal, addr_r.left + 8.0, y + 6.0, 16.0);
        } else {
            self.draw_logo(
                rt,
                rect(addr_r.left + 8.0, y + 6.0, addr_r.left + 24.0, y + 22.0),
                pal,
            );
        }

        // Right encoding quick selector inside address bar (archive mode only)
        let text_right = if in_archive {
            let enc_lbl = encoding_short_label(state.encoding_override);
            let enc_w = if enc_lbl.len() > 6 { 76.0 } else { 58.0 };
            let enc_r = rect(
                addr_r.right - enc_w - 4.0,
                y + 3.0,
                addr_r.right - 4.0,
                y + row_h - 3.0,
            );
            // Subtle vertical hairline before encoding selector
            draw_vline(
                rt,
                enc_r.left - 3.5,
                y + 6.0,
                y + row_h - 6.0,
                pal.table_header_sep,
            );
            layout.push(enc_r, HitTarget::AddrEncoding);
            if hover == Some(HitTarget::AddrEncoding) {
                fill_rrect(rt, enc_r, 3.5, pal.row_hover);
            }
            draw_text(
                rt,
                &self.fmt_xs_center,
                enc_lbl,
                rect(
                    enc_r.left + 2.0,
                    enc_r.top,
                    enc_r.right - 12.0,
                    enc_r.bottom,
                ),
                pal.row_muted,
            );
            // Crisp vector down-chevron
            self.draw_chevron(
                rt,
                enc_r.right - 8.5,
                (enc_r.top + enc_r.bottom) * 0.5 + 0.5,
                false,
                pal.row_muted,
            );
            enc_r.left - 8.0
        } else {
            addr_r.right - 8.0
        };

        let text_left = addr_r.left + 30.0;
        let searching = !state.search_query.trim().is_empty();

        if let Some(ref arc) = state.archive {
            let arc_name = arc
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("压缩包");
            if searching {
                let s = format!(
                    "搜索「{}」— 找到 {} 项",
                    state.search_query.trim(),
                    state.visible_nodes.len()
                );
                draw_text(
                    rt,
                    &self.fmt_xs,
                    &s,
                    rect(text_left, y, text_right, y + row_h),
                    pal.accent,
                );
            } else if state.current_dir == 0 {
                let s = format!(
                    "{arc_name} - 解包大小为 {}",
                    format_bytes(arc.tree.total_unpacked_bytes())
                );
                draw_text(
                    rt,
                    &self.fmt_xs,
                    &s,
                    rect(text_left, y, text_right, y + row_h),
                    pal.row_text,
                );
            } else {
                // Clickable breadcrumb segments: `<archive_name> \ dir1 \ dir2`
                let crumbs = arc.tree.breadcrumbs(state.current_dir);
                let mut cx_pos = text_left;
                let root_w = estimate_text_w(arc_name).min(180.0);
                let rr = rect(
                    cx_pos,
                    y + 3.0,
                    (cx_pos + root_w + 8.0).min(text_right),
                    y + row_h - 3.0,
                );
                layout.push(rr, HitTarget::AddrRoot);
                if hover == Some(HitTarget::AddrRoot) {
                    fill_rrect(rt, rr, 3.0, pal.row_hover);
                }
                draw_text(
                    rt,
                    &self.fmt_xs,
                    arc_name,
                    rect(rr.left + 4.0, y, rr.right - 2.0, y + row_h),
                    pal.row_text,
                );
                cx_pos = rr.right + 2.0;

                for (cid, cname) in crumbs {
                    if cx_pos + 14.0 >= text_right {
                        break;
                    }
                    draw_text(
                        rt,
                        &self.fmt_xs_center,
                        "\\",
                        rect(cx_pos, y, cx_pos + 10.0, y + row_h),
                        pal.row_muted,
                    );
                    cx_pos += 10.0;
                    let sw = estimate_text_w(cname).min(150.0);
                    let sr = rect(
                        cx_pos,
                        y + 3.0,
                        (cx_pos + sw + 8.0).min(text_right),
                        y + row_h - 3.0,
                    );
                    let target = HitTarget::AddrCrumb(cid);
                    layout.push(sr, target);
                    if hover == Some(target) {
                        fill_rrect(rt, sr, 3.0, pal.row_hover);
                    }
                    draw_text(
                        rt,
                        &self.fmt_xs,
                        cname,
                        rect(sr.left + 4.0, y, sr.right - 2.0, y + row_h),
                        pal.row_text,
                    );
                    cx_pos = sr.right + 2.0;
                }
            }
        } else if let Some(ref dir) = state.local_dir {
            let label = if searching {
                format!(
                    "搜索当前目录「{}」— 找到 {} 项",
                    state.search_query.trim(),
                    state.local_entries.len()
                )
            } else if dir.as_os_str().is_empty() {
                "此电脑".to_string()
            } else {
                dir.display().to_string()
            };
            draw_text(
                rt,
                &self.fmt_xs,
                &label,
                rect(text_left, y, text_right, y + row_h),
                if searching { pal.accent } else { pal.row_text },
            );
        } else {
            draw_text(
                rt,
                &self.fmt_xs,
                "点击「打开」或直接拖入压缩包浏览",
                rect(text_left, y, text_right, y + row_h),
                pal.row_muted,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_welcome(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        hover: Option<HitTarget>,
        w: f32,
        top: f32,
        bottom: f32,
        layout: &mut UiLayout,
    ) {
        let card_w = 470.0;
        let card_h = 264.0;
        let cx = w * 0.5;
        let cy = (top + bottom) * 0.5;
        let card = rect(
            cx - card_w * 0.5,
            cy - card_h * 0.5,
            cx + card_w * 0.5,
            cy + card_h * 0.5,
        );

        fill_rrect(rt, card, 12.0, pal.sidebar_bg);
        stroke_rrect(rt, card, 12.0, pal.card_border, 1.0);

        // Real 54x54 SnapArc PNG logo
        self.draw_logo(
            rt,
            rect(cx - 27.0, card.top + 26.0, cx + 27.0, card.top + 80.0),
            pal,
        );

        draw_text(
            rt,
            &self.fmt_lg_bold,
            "SnapArc — 极速轻量解压缩",
            rect(
                card.left + 16.0,
                card.top + 92.0,
                card.right - 16.0,
                card.top + 118.0,
            ),
            pal.row_text,
        );
        draw_text(
            rt,
            &self.fmt_xs_center,
            "拖入压缩包立即浏览 · 拖入文件或文件夹立即打包",
            rect(
                card.left + 16.0,
                card.top + 120.0,
                card.right - 16.0,
                card.top + 140.0,
            ),
            pal.row_muted,
        );

        // Action buttons
        let by = card.top + 158.0;
        let bh = 32.0;
        let b1 = rect(cx - 178.0, by, cx - 64.0, by + bh);
        let b2 = rect(cx - 54.0, by, cx + 56.0, by + bh);
        let b3 = rect(cx + 66.0, by, cx + 178.0, by + bh);

        layout.push(b1, HitTarget::WelcomeOpen);
        fill_rrect(
            rt,
            b1,
            6.0,
            if hover == Some(HitTarget::WelcomeOpen) {
                pal.accent_hover
            } else {
                pal.accent
            },
        );
        draw_text(rt, &self.fmt_xs_center, "打开压缩包", b1, pal.white);

        layout.push(b2, HitTarget::WelcomeCompress);
        fill_rrect(
            rt,
            b2,
            6.0,
            if hover == Some(HitTarget::WelcomeCompress) {
                pal.btn_outline_hover
            } else {
                pal.btn_outline_bg
            },
        );
        stroke_rrect(rt, b2, 6.0, pal.btn_outline_border, 1.0);
        draw_text(rt, &self.fmt_xs_center, "新建压缩包", b2, pal.row_text);

        layout.push(b3, HitTarget::WelcomeSettings);
        fill_rrect(
            rt,
            b3,
            6.0,
            if hover == Some(HitTarget::WelcomeSettings) {
                pal.btn_outline_hover
            } else {
                pal.btn_outline_bg
            },
        );
        stroke_rrect(rt, b3, 6.0, pal.btn_outline_border, 1.0);
        draw_text(rt, &self.fmt_xs_center, "右键菜单与设置", b3, pal.row_text);

        // Format capability tags
        let tags = [
            "ZIP 多核",
            "7z LZMA2",
            "TAR / GZ / ZST",
            "RAR5",
            "GBK 乱码修复",
        ];
        let mut tx = card.left + 32.0;
        let ty = card.top + 214.0;
        for tag in tags {
            let tw = estimate_text_w(tag) + 16.0;
            let tr = rect(tx, ty, tx + tw, ty + 22.0);
            fill_rrect(rt, tr, 4.0, pal.list_bg);
            stroke_rrect(rt, tr, 4.0, pal.table_header_border, 1.0);
            draw_text(rt, &self.fmt_xs_center, tag, tr, pal.row_muted);
            tx += tw + 8.0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_browser(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        w: f32,
        top: f32,
        bottom: f32,
        layout: &mut UiLayout,
    ) {
        let show_sidebar = state.archive.is_some() && state.config.appearance.show_sidebar_tree;
        let table_left = if show_sidebar {
            self.draw_sidebar(rt, pal, state, hover, top, bottom, layout);
            SIDEBAR_W
        } else {
            0.0
        };

        let in_archive = state.archive.is_some();
        let table_w = (w - table_left).max(200.0);

        // Table Header Bar (27 DIP)
        let th_rect = rect(table_left, top, w, top + TABLE_HEADER_H);
        fill_vgradient(rt, th_rect, pal.table_header_top, pal.table_header_bottom);
        draw_hline(
            rt,
            table_left,
            w,
            top + TABLE_HEADER_H - 0.5,
            pal.table_header_border,
        );

        // Column widths:
        // Archive mode (5 cols): 名称 | 压缩前 (96) | 压缩后 (96) | 类型 (116) | 修改日期 (138)
        // Local mode (4 cols):   名称 | 大小 (104) | 类型 (126) | 修改日期 (144)
        let sb_pad = 10.0; // reserve space on right for scrollbar
        let (col_size_w, col_packed_w, col_type_w, col_mtime_w) = if in_archive {
            (96.0, 96.0, 116.0, 138.0)
        } else {
            (104.0, 0.0, 126.0, 144.0)
        };
        let col_mtime_x = w - sb_pad - col_mtime_w;
        let col_type_x = col_mtime_x - col_type_w;
        let col_packed_x = col_type_x - col_packed_w;
        let col_size_x = col_packed_x - col_size_w;
        let col_name_right = col_size_x.max(table_left + 120.0);

        let draw_col_hdr = |layout: &mut UiLayout,
                            r: D2D_RECT_F,
                            title: &str,
                            field: SortField,
                            right_align: bool,
                            draw_sep: bool| {
            let target = HitTarget::ColSort(field);
            layout.push(r, target);
            if hover == Some(target) {
                fill_rect(rt, r, pal.row_hover);
            }
            let is_sorted = state.sort_field == field;
            let fmt = if right_align {
                &self.fmt_xs_right
            } else {
                &self.fmt_xs
            };
            let text_right = if is_sorted && right_align {
                r.right - 22.0
            } else {
                r.right - 10.0
            };
            draw_text(
                rt,
                fmt,
                title,
                rect(r.left + 10.0, r.top, text_right, r.bottom),
                if is_sorted {
                    pal.row_text
                } else {
                    pal.table_header_text
                },
            );
            if is_sorted {
                let chev_x = if right_align {
                    r.right - 13.0
                } else {
                    r.left + 14.0 + estimate_text_w(title) + 4.0
                };
                self.draw_chevron(
                    rt,
                    chev_x,
                    (r.top + r.bottom) * 0.5,
                    state.sort_asc,
                    pal.accent,
                );
            }
            if draw_sep {
                draw_vline(
                    rt,
                    r.right - 0.5,
                    r.top + 5.0,
                    r.bottom - 5.0,
                    pal.table_header_sep,
                );
            }
        };

        draw_col_hdr(
            layout,
            rect(table_left, top, col_name_right, top + TABLE_HEADER_H),
            "名称",
            SortField::Name,
            false,
            true,
        );
        if in_archive {
            draw_col_hdr(
                layout,
                rect(col_size_x, top, col_packed_x, top + TABLE_HEADER_H),
                "压缩前",
                SortField::Size,
                true,
                true,
            );
            draw_col_hdr(
                layout,
                rect(col_packed_x, top, col_type_x, top + TABLE_HEADER_H),
                "压缩后",
                SortField::PackedSize,
                true,
                true,
            );
        } else {
            draw_col_hdr(
                layout,
                rect(col_size_x, top, col_type_x, top + TABLE_HEADER_H),
                "大小",
                SortField::Size,
                true,
                true,
            );
        }
        draw_col_hdr(
            layout,
            rect(col_type_x, top, col_mtime_x, top + TABLE_HEADER_H),
            "类型",
            SortField::Extension,
            false,
            true,
        );
        draw_col_hdr(
            layout,
            rect(col_mtime_x, top, w - sb_pad, top + TABLE_HEADER_H),
            "修改日期",
            SortField::Modified,
            true,
            false,
        );

        // File List Body
        let body_top = top + TABLE_HEADER_H;
        let body_rect = rect(table_left, body_top, w, bottom);
        layout.list_body_rect = body_rect;
        let body_h = (bottom - body_top).max(1.0);

        let searching = !state.search_query.trim().is_empty();
        let show_parent_row = if in_archive {
            !searching
        } else {
            !searching
                && state
                    .local_dir
                    .as_ref()
                    .is_some_and(|d| !d.as_os_str().is_empty())
        };
        let data_len = if in_archive {
            state.visible_nodes.len()
        } else {
            state.local_entries.len()
        };
        let total_rows = data_len + usize::from(show_parent_row);
        layout.list_content_h = total_rows as f32 * ROW_H;

        if total_rows == 0 {
            draw_text(
                rt,
                &self.fmt_sm,
                if searching {
                    "未找到匹配的文件"
                } else {
                    "此文件夹为空"
                },
                rect(
                    table_left + table_w * 0.5 - 80.0,
                    body_top + body_h * 0.5 - 12.0,
                    table_left + table_w * 0.5 + 80.0,
                    body_top + body_h * 0.5 + 12.0,
                ),
                pal.row_muted,
            );
            return;
        }

        let max_scroll = (layout.list_content_h - body_h).max(0.0);
        let scroll_y = state.list_scroll_y.clamp(0.0, max_scroll);
        let first_row = (scroll_y / ROW_H).floor().max(0.0) as usize;
        let visible_count = (body_h / ROW_H).ceil() as usize + 2;
        let last_row = (first_row + visible_count).min(total_rows);

        unsafe {
            rt.PushAxisAlignedClip(
                &body_rect,
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED,
            );
        }

        let row_right = if max_scroll > 0.0 {
            w - sb_pad
        } else {
            w - 2.0
        };

        for row_ix in first_row..last_row {
            let ry = body_top + row_ix as f32 * ROW_H - scroll_y;
            let row_rect = rect(table_left + 1.0, ry, row_right, ry + ROW_H);
            let row_pill = rect(
                table_left + 4.0,
                ry + 1.0,
                row_right - 4.0,
                ry + ROW_H - 1.0,
            );

            if show_parent_row && row_ix == 0 {
                layout.push(row_rect, HitTarget::RowParent);
                if hover == Some(HitTarget::RowParent) {
                    fill_rrect(rt, row_pill, 4.0, pal.row_hover);
                }
                self.draw_yellow_folder(rt, pal, table_left + 12.0, ry + 5.0, 16.0);
                draw_text(
                    rt,
                    &self.fmt_xs,
                    ".. (上级目录)",
                    rect(table_left + 34.0, ry, col_name_right - 6.0, ry + ROW_H),
                    pal.row_text,
                );
                draw_text(
                    rt,
                    &self.fmt_xs,
                    "文件夹",
                    rect(col_type_x + 10.0, ry, col_mtime_x - 6.0, ry + ROW_H),
                    pal.row_muted,
                );
                continue;
            }

            let data_ix = row_ix - usize::from(show_parent_row);

            if let Some(ref arc) = state.archive {
                let Some(&nid) = state.visible_nodes.get(data_ix) else {
                    continue;
                };
                let target = HitTarget::ArchiveRow(nid);
                layout.push(row_rect, target);

                let selected = state.selected_nodes.contains(&nid);
                if selected {
                    fill_rrect(rt, row_pill, 4.0, pal.row_selected);
                    stroke_rrect(
                        rt,
                        rect(
                            row_pill.left + 0.5,
                            row_pill.top + 0.5,
                            row_pill.right - 0.5,
                            row_pill.bottom - 0.5,
                        ),
                        4.0,
                        pal.row_selected_border,
                        1.0,
                    );
                } else if hover == Some(target) {
                    fill_rrect(rt, row_pill, 4.0, pal.row_hover);
                }

                let node = *arc.tree.node(nid);
                let is_dir = node.is_dir();
                let raw_name = arc.tree.name(nid);
                let display_name = if searching {
                    arc.tree.full_path(nid)
                } else {
                    raw_name.to_string()
                };

                if is_dir {
                    self.draw_yellow_folder(rt, pal, table_left + 12.0, ry + 5.0, 16.0);
                } else {
                    let kind = file_icon_kind(raw_name);
                    self.draw_file_doc_icon(
                        rt,
                        table_left + 13.0,
                        ry + 5.0,
                        pal.file_icon_color(kind),
                    );
                }

                let name_display = if node.is_encrypted() {
                    format!("{display_name} 🔒")
                } else {
                    display_name
                };
                draw_text(
                    rt,
                    &self.fmt_xs,
                    &name_display,
                    rect(table_left + 34.0, ry, col_name_right - 6.0, ry + ROW_H),
                    pal.row_text,
                );

                if !(is_dir && node.unpacked_size == 0) {
                    draw_text(
                        rt,
                        &self.fmt_xs_right,
                        &format_bytes(node.unpacked_size),
                        rect(col_size_x + 6.0, ry, col_packed_x - 10.0, ry + ROW_H),
                        pal.row_muted,
                    );
                }
                if !(is_dir && node.packed_size == 0) {
                    draw_text(
                        rt,
                        &self.fmt_xs_right,
                        &format_bytes(node.packed_size),
                        rect(col_packed_x + 6.0, ry, col_type_x - 10.0, ry + ROW_H),
                        pal.row_muted,
                    );
                }
                draw_text(
                    rt,
                    &self.fmt_xs,
                    &file_type_label(raw_name, is_dir),
                    rect(col_type_x + 10.0, ry, col_mtime_x - 6.0, ry + ROW_H),
                    pal.row_muted,
                );
                if node.modified_unix > 0 {
                    draw_text(
                        rt,
                        &self.fmt_xs_right,
                        &format_unix_timestamp(node.modified_unix),
                        rect(col_mtime_x + 6.0, ry, row_right - 10.0, ry + ROW_H),
                        pal.row_muted,
                    );
                }
            } else if let Some(entry) = state.local_entries.get(data_ix) {
                let target = HitTarget::LocalRow(data_ix);
                layout.push(row_rect, target);

                let selected = state.selected_local.contains(&data_ix);
                if selected {
                    fill_rrect(rt, row_pill, 4.0, pal.row_selected);
                    stroke_rrect(
                        rt,
                        rect(
                            row_pill.left + 0.5,
                            row_pill.top + 0.5,
                            row_pill.right - 0.5,
                            row_pill.bottom - 0.5,
                        ),
                        4.0,
                        pal.row_selected_border,
                        1.0,
                    );
                } else if hover == Some(target) {
                    fill_rrect(rt, row_pill, 4.0, pal.row_hover);
                }

                if entry.is_dir {
                    self.draw_yellow_folder(rt, pal, table_left + 12.0, ry + 5.0, 16.0);
                } else if entry.is_archive {
                    self.draw_logo(
                        rt,
                        rect(table_left + 12.0, ry + 5.0, table_left + 28.0, ry + 21.0),
                        pal,
                    );
                } else {
                    let kind = file_icon_kind(&entry.name);
                    self.draw_file_doc_icon(
                        rt,
                        table_left + 13.0,
                        ry + 5.0,
                        pal.file_icon_color(kind),
                    );
                }

                draw_text(
                    rt,
                    &self.fmt_xs,
                    &entry.name,
                    rect(table_left + 34.0, ry, col_name_right - 6.0, ry + ROW_H),
                    pal.row_text,
                );
                if !entry.is_dir {
                    draw_text(
                        rt,
                        &self.fmt_xs_right,
                        &format_bytes(entry.size),
                        rect(col_size_x + 6.0, ry, col_type_x - 10.0, ry + ROW_H),
                        pal.row_muted,
                    );
                }
                draw_text(
                    rt,
                    &self.fmt_xs,
                    &file_type_label(&entry.name, entry.is_dir),
                    rect(col_type_x + 10.0, ry, col_mtime_x - 6.0, ry + ROW_H),
                    pal.row_muted,
                );
                if entry.modified_unix > 0 {
                    draw_text(
                        rt,
                        &self.fmt_xs_right,
                        &format_unix_timestamp(entry.modified_unix),
                        rect(col_mtime_x + 6.0, ry, row_right - 10.0, ry + ROW_H),
                        pal.row_muted,
                    );
                }
            }
        }

        unsafe {
            rt.PopAxisAlignedClip();
        }

        // Sleek rounded D2D vertical scrollbar when content overflows
        if max_scroll > 0.0 {
            let track = rect(w - 9.0, body_top + 2.0, w - 2.0, bottom - 2.0);
            let track_h = (track.bottom - track.top).max(20.0);
            let thumb_h = ((body_h / layout.list_content_h) * track_h).clamp(28.0, track_h);
            let thumb_y = track.top + (scroll_y / max_scroll) * (track_h - thumb_h);
            let thumb = rect(
                track.left + 1.0,
                thumb_y,
                track.right - 1.0,
                thumb_y + thumb_h,
            );
            layout.list_track_rect = Some(track);
            layout.list_thumb_rect = Some(thumb);
            layout.push(track, HitTarget::ListScrollTrack);
            layout.push(thumb, HitTarget::ListScrollThumb);
            let thumb_col = if matches!(
                hover,
                Some(HitTarget::ListScrollThumb | HitTarget::ListScrollTrack)
            ) {
                pal.scrollbar_thumb_hover
            } else {
                pal.scrollbar_thumb
            };
            fill_rrect(rt, thumb, 3.0, thumb_col);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_sidebar(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        top: f32,
        bottom: f32,
        layout: &mut UiLayout,
    ) {
        fill_rect(rt, rect(0.0, top, SIDEBAR_W, bottom), pal.sidebar_bg);
        draw_vline(rt, SIDEBAR_W - 0.5, top, bottom, pal.sidebar_border);

        draw_text(
            rt,
            &self.fmt_xs_bold,
            "目录树",
            rect(12.0, top, SIDEBAR_W - 10.0, top + TABLE_HEADER_H),
            pal.row_muted,
        );
        draw_hline(
            rt,
            0.0,
            SIDEBAR_W,
            top + TABLE_HEADER_H - 0.5,
            pal.sidebar_border,
        );

        let body_top = top + TABLE_HEADER_H + 2.0;
        let body_rect = rect(0.0, body_top, SIDEBAR_W - 1.0, bottom);
        layout.sidebar_body_rect = body_rect;
        let body_h = (bottom - body_top).max(1.0);
        layout.sidebar_content_h = state.sidebar_rows.len() as f32 * SIDEBAR_ROW_H;

        let max_scroll = (layout.sidebar_content_h - body_h).max(0.0);
        let scroll_y = state.sidebar_scroll_y.clamp(0.0, max_scroll);
        let first = (scroll_y / SIDEBAR_ROW_H).floor().max(0.0) as usize;
        let count = (body_h / SIDEBAR_ROW_H).ceil() as usize + 2;
        let last = (first + count).min(state.sidebar_rows.len());

        unsafe {
            rt.PushAxisAlignedClip(
                &body_rect,
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED,
            );
        }

        for ix in first..last {
            let row = &state.sidebar_rows[ix];
            let ry = body_top + ix as f32 * SIDEBAR_ROW_H - scroll_y;
            let r = rect(4.0, ry, SIDEBAR_W - 8.0, ry + SIDEBAR_ROW_H);
            let target = HitTarget::SidebarRow(row.node_id);
            layout.push(r, target);

            let is_active = state.current_dir == row.node_id;
            if is_active {
                fill_rrect(rt, r, 4.0, pal.row_selected);
            } else if hover == Some(target) {
                fill_rrect(rt, r, 4.0, pal.row_hover);
            }

            let indent = 8.0 + row.depth as f32 * 14.0;
            if row.has_child_dirs {
                let tog_r = rect(indent, ry, indent + 16.0, ry + SIDEBAR_ROW_H);
                layout.push(tog_r, HitTarget::SidebarToggle(row.node_id));
                let arrow = if row.expanded { "▾" } else { "▸" };
                draw_text(rt, &self.fmt_xs_center, arrow, tog_r, pal.row_muted);
            }
            self.draw_yellow_folder(rt, pal, indent + 16.0, ry + 5.0, 14.0);
            draw_text(
                rt,
                &self.fmt_xs,
                &row.name,
                rect(indent + 34.0, ry, SIDEBAR_W - 10.0, ry + SIDEBAR_ROW_H),
                pal.row_text,
            );
        }

        unsafe {
            rt.PopAxisAlignedClip();
        }

        if max_scroll > 0.0 {
            let track = rect(
                SIDEBAR_W - 7.0,
                body_top + 2.0,
                SIDEBAR_W - 2.0,
                bottom - 2.0,
            );
            let track_h = (track.bottom - track.top).max(20.0);
            let thumb_h = ((body_h / layout.sidebar_content_h) * track_h).clamp(24.0, track_h);
            let thumb_y = track.top + (scroll_y / max_scroll) * (track_h - thumb_h);
            let thumb = rect(track.left, thumb_y, track.right, thumb_y + thumb_h);
            layout.push(track, HitTarget::SidebarScrollTrack);
            fill_rrect(rt, thumb, 2.5, pal.scrollbar_thumb);
        }
    }

    fn draw_status_bar(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        w: f32,
        h: f32,
    ) {
        let top = h - STATUS_H;
        fill_rect(rt, rect(0.0, top, w, h), pal.status_bg);
        draw_hline(rt, 0.0, w, top + 0.5, pal.status_border);

        let (left_text, right_text) = if let Some(ref arc) = state.archive {
            let ratio = if arc.tree.total_unpacked_bytes() > 0 {
                (arc.file_size as f64 / arc.tree.total_unpacked_bytes() as f64) * 100.0
            } else {
                100.0
            };
            let left = format!(
                "大小: {}   ·   共 {} 个文件，{} 个文件夹   ·   压缩率 {:.1}%",
                format_bytes(arc.file_size),
                arc.tree.total_files(),
                arc.tree.total_dirs(),
                ratio,
            );
            let right = if !state.selected_nodes.is_empty() {
                format!("已选 {} 项", state.selected_nodes.len())
            } else {
                "双击预览 · 右键更多操作".to_string()
            };
            (left, right)
        } else if state.local_dir.is_some() {
            let left = format!("浏览本地目录   ·   共 {} 项", state.local_entries.len());
            let right = if !state.selected_local.is_empty() {
                format!("已选 {} 项", state.selected_local.len())
            } else {
                "双击打开 · 选中可添加压缩".to_string()
            };
            (left, right)
        } else {
            (
                "就绪 · 支持 ZIP / 7z / TAR / GZ / ZST / RAR5".to_string(),
                "拖入压缩包浏览或拖入文件打包".to_string(),
            )
        };

        draw_text(
            rt,
            &self.fmt_xs,
            &left_text,
            rect(14.0, top, (w - 190.0).max(160.0), h),
            pal.status_text,
        );
        draw_text(
            rt,
            &self.fmt_xs_right,
            &right_text,
            rect((w - 190.0).max(160.0), top, w - 14.0, h),
            pal.row_muted,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_toast(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        msg: &str,
        is_err: bool,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let tw = (estimate_text_w(msg) + 64.0).clamp(200.0, 440.0);
        let th = 34.0;
        let r = rect(
            w - tw - 14.0,
            h - STATUS_H - th - 10.0,
            w - 14.0,
            h - STATUS_H - 10.0,
        );
        let accent = if is_err { pal.danger } else { pal.accent };

        // Smooth soft elevation shadow + card
        draw_soft_shadow(rt, r, 7.0, 10.0, if pal.dark { 0.34 } else { 0.16 });
        fill_rrect(rt, r, 7.0, pal.card_bg);
        stroke_rrect(
            rt,
            r,
            7.0,
            if is_err { accent } else { pal.card_border },
            1.0,
        );

        // Colored accent dot
        fill_circle(rt, r.left + 14.0, (r.top + r.bottom) * 0.5, 4.0, accent);
        draw_text(
            rt,
            &self.fmt_xs,
            msg,
            rect(r.left + 26.0, r.top, r.right - 28.0, r.bottom),
            pal.row_text,
        );

        let close_r = rect(r.right - 24.0, r.top + 5.0, r.right - 4.0, r.bottom - 5.0);
        layout.push(close_r, HitTarget::ToastDismiss);
        if hover == Some(HitTarget::ToastDismiss) {
            fill_rrect(rt, close_r, 4.0, pal.row_hover);
        }
        draw_text(rt, &self.fmt_xs_center, "×", close_r, pal.row_muted);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_progress_overlay(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        task: &ActiveTask,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let scrim = if pal.dark {
            rgba(0x020617, 0.48)
        } else {
            rgba(0x0F172A, 0.24)
        };
        fill_rect(rt, rect(0.0, 0.0, w, h), scrim);
        layout.push(rect(0.0, 0.0, w, h), HitTarget::ModalCard);

        let cw = 430.0;
        let ch = 150.0;
        let card = center_rect(w, h, cw, ch);
        draw_modal_card(rt, card, pal);

        let pct = (task.fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        draw_text(
            rt,
            &self.fmt_sm_bold,
            &task.title,
            rect(
                card.left + 20.0,
                card.top + 16.0,
                card.right - 70.0,
                card.top + 38.0,
            ),
            pal.row_text,
        );
        draw_text(
            rt,
            &self.fmt_xs_right,
            &format!("{pct}%"),
            rect(
                card.right - 68.0,
                card.top + 16.0,
                card.right - 20.0,
                card.top + 38.0,
            ),
            pal.accent,
        );

        let bar = rect(
            card.left + 20.0,
            card.top + 52.0,
            card.right - 20.0,
            card.top + 60.0,
        );
        fill_rrect(rt, bar, 4.0, pal.card_section_bg);
        let fill_w = ((bar.right - bar.left) * task.fraction.clamp(0.03, 1.0)).max(8.0);
        fill_rrect(
            rt,
            rect(bar.left, bar.top, bar.left + fill_w, bar.bottom),
            4.0,
            pal.accent,
        );

        let right_stat = if task.bytes_total > 0 {
            format!(
                "{} / {}",
                format_bytes(task.bytes_done),
                format_bytes(task.bytes_total)
            )
        } else {
            format!("{} 个文件", task.files_done)
        };
        draw_text(
            rt,
            &self.fmt_xs,
            &task.current_item,
            rect(
                card.left + 20.0,
                card.top + 70.0,
                card.right - 150.0,
                card.top + 92.0,
            ),
            pal.row_muted,
        );
        draw_text(
            rt,
            &self.fmt_xs_right,
            &right_stat,
            rect(
                card.right - 148.0,
                card.top + 70.0,
                card.right - 20.0,
                card.top + 92.0,
            ),
            pal.row_muted,
        );

        let cancel_r = rect(
            card.right - 100.0,
            card.bottom - 42.0,
            card.right - 20.0,
            card.bottom - 14.0,
        );
        layout.push(cancel_r, HitTarget::TaskCancel);
        fill_rrect(
            rt,
            cancel_r,
            6.0,
            if hover == Some(HitTarget::TaskCancel) {
                pal.danger_soft_hover
            } else {
                pal.danger_soft
            },
        );
        draw_text(rt, &self.fmt_xs_center, "取消任务", cancel_r, pal.danger);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_active_modal(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let scrim = if pal.dark {
            rgba(0x020617, 0.48)
        } else {
            rgba(0x0F172A, 0.24)
        };
        fill_rect(rt, rect(0.0, 0.0, w, h), scrim);
        layout.push(rect(0.0, 0.0, w, h), HitTarget::ModalBackdrop);

        match &state.active_modal {
            ActiveModal::None => {}
            ActiveModal::Settings => self.draw_settings_modal(rt, pal, state, hover, w, h, layout),
            ActiveModal::Compress => self.draw_compress_modal(rt, pal, state, hover, w, h, layout),
            ActiveModal::ExtractTo => self.draw_extract_modal(rt, pal, state, hover, w, h, layout),
            ActiveModal::About => self.draw_about_modal(rt, pal, hover, w, h, layout),
            ActiveModal::ConfirmLeaveArchive(_) => {
                self.draw_leave_archive_modal(rt, pal, hover, w, h, layout);
            }
            ActiveModal::Password {
                archive_path,
                retry,
                ..
            } => {
                let name = archive_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("加密压缩包");
                self.draw_password_modal(rt, pal, name, *retry, hover, w, h, layout);
            }
        }
    }

    /// Extract-To modal (`解压文件 - SnapArc`): editable destination path, live disk free space,
    /// quick path dropdown, folder picker, 2-column option checkboxes, save defaults, and extract.
    #[allow(clippy::too_many_arguments)]
    fn draw_extract_modal(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let es = &state.extract_state;
        let card = center_rect(w, h, 496.0, 316.0);
        layout.push(card, HitTarget::ModalCard);
        draw_modal_card(rt, card, pal);

        // Sky-blue rounded top header bar cleanly clipped inside the modal card's 12px top radius
        let hdr_h = 38.0;
        let hdr_r = rect(
            card.left + 0.5,
            card.top + 0.5,
            card.right - 0.5,
            card.top + hdr_h,
        );
        unsafe {
            rt.PushAxisAlignedClip(
                &hdr_r,
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }
        fill_vgradient_rrect(
            rt,
            rect(
                card.left + 0.5,
                card.top + 0.5,
                card.right - 0.5,
                card.top + hdr_h + 14.0,
            ),
            11.5,
            pal.header_top,
            pal.header_bottom,
        );
        unsafe {
            rt.PopAxisAlignedClip();
        }
        draw_hline(
            rt,
            card.left + 0.5,
            card.right - 0.5,
            card.top + hdr_h,
            pal.card_border,
        );
        stroke_rrect(rt, card, 12.0, pal.card_border, 1.0);

        self.draw_logo(
            rt,
            rect(
                card.left + 14.0,
                card.top + 10.0,
                card.left + 32.0,
                card.top + 28.0,
            ),
            pal,
        );
        let modal_title = if es.selected_only {
            "解压选中项 - SnapArc"
        } else {
            "解压文件 - SnapArc"
        };
        draw_text(
            rt,
            &self.fmt_sm_bold,
            modal_title,
            rect(
                card.left + 38.0,
                card.top,
                card.right - 44.0,
                card.top + hdr_h,
            ),
            pal.header_text,
        );

        let close_r = rect(
            card.right - 34.0,
            card.top + 6.0,
            card.right - 8.0,
            card.top + 32.0,
        );
        layout.push(close_r, HitTarget::ModalClose);
        if hover == Some(HitTarget::ModalClose) {
            fill_rrect(rt, close_r, 5.0, pal.header_hover);
        }
        let ccx = (close_r.left + close_r.right) * 0.5;
        let ccy = (close_r.top + close_r.bottom) * 0.5;
        self.draw_styled_line(
            rt,
            ccx - 4.5,
            ccy - 4.5,
            ccx + 4.5,
            ccy + 4.5,
            pal.header_text,
            1.25,
        );
        self.draw_styled_line(
            rt,
            ccx + 4.5,
            ccy - 4.5,
            ccx - 4.5,
            ccy + 4.5,
            pal.header_text,
            1.25,
        );

        // Label: destination path
        let pad_x = card.left + 20.0;
        let right_x = card.right - 20.0;
        draw_text(
            rt,
            &self.fmt_xs,
            "目标路径（如果不存在将被创建）：",
            rect(pad_x, card.top + 48.0, right_x, card.top + 68.0),
            pal.row_text,
        );

        // Combined path input box: [ Editable Path EDIT | 剩余: 22.6 GB | ⌄ | 📁 ]
        let box_r = rect(pad_x, card.top + 72.0, right_x, card.top + 106.0);
        fill_rrect(rt, box_r, 5.0, pal.addr_bg);
        stroke_rrect(rt, box_r, 5.0, pal.accent, 1.2);

        let browse_r = rect(
            box_r.right - 32.0,
            box_r.top + 3.0,
            box_r.right - 4.0,
            box_r.bottom - 3.0,
        );
        layout.push(browse_r, HitTarget::ExtBrowseFolder);
        if hover == Some(HitTarget::ExtBrowseFolder) {
            fill_rrect(rt, browse_r, 4.0, pal.row_hover);
        }
        self.draw_mini_folder_outline(rt, browse_r, pal.accent);

        let drop_r = rect(
            browse_r.left - 24.0,
            box_r.top + 3.0,
            browse_r.left - 2.0,
            box_r.bottom - 3.0,
        );
        layout.push(drop_r, HitTarget::ExtPathDropdown);
        if hover == Some(HitTarget::ExtPathDropdown) {
            fill_rrect(rt, drop_r, 4.0, pal.row_hover);
        }
        self.draw_chevron(
            rt,
            (drop_r.left + drop_r.right) * 0.5,
            (drop_r.top + drop_r.bottom) * 0.5,
            false,
            pal.accent,
        );

        // Live disk free space indicator
        let space_right = drop_r.left - 2.0;
        let space_left = if let Some(avail) = es.free_space_bytes {
            let txt = format!("剩余: {}", format_bytes(avail));
            let sw = (estimate_text_w(&txt) + 12.0).clamp(74.0, 118.0);
            let sl = (space_right - sw).max(box_r.left + 120.0);
            let low_space = es.archive_unpacked_bytes > 0 && avail < es.archive_unpacked_bytes;
            let col = if low_space {
                pal.danger
            } else if pal.dark {
                rgba(0xF59E0B, 1.0)
            } else {
                rgba(0xD97706, 1.0)
            };
            draw_text(
                rt,
                &self.fmt_xs_right,
                &txt,
                rect(sl, box_r.top, space_right - 4.0, box_r.bottom),
                col,
            );
            sl - 6.0
        } else {
            space_right - 6.0
        };

        layout.modal_extract_edit_rect = Some(rect(
            box_r.left + 8.0,
            box_r.top + 8.0,
            space_left.max(box_r.left + 80.0),
            box_r.bottom - 6.0,
        ));

        // 2-column × 3-row crisp checkbox grid
        let col1_x = pad_x;
        let col2_x = card.left + 258.0;
        let col_w = 216.0;
        let row_y0 = card.top + 124.0;
        let row_step = 34.0;

        self.draw_checkbox(
            rt,
            pal,
            rect(col1_x, row_y0, col1_x + col_w, row_y0 + 26.0),
            "解压完成打开目标文件夹",
            es.open_folder_after,
            true,
            HitTarget::ExtToggleOpenAfter,
            hover,
            layout,
        );
        self.draw_checkbox(
            rt,
            pal,
            rect(
                col1_x,
                row_y0 + row_step,
                col1_x + col_w,
                row_y0 + row_step + 26.0,
            ),
            "智能消除多余的文件夹",
            es.smart_unwrap,
            true,
            HitTarget::ExtToggleSmartUnwrap,
            hover,
            layout,
        );
        self.draw_checkbox(
            rt,
            pal,
            rect(
                col1_x,
                row_y0 + row_step * 2.0,
                col1_x + col_w,
                row_y0 + row_step * 2.0 + 26.0,
            ),
            "解压后原包移入回收站",
            es.move_to_trash && !es.selected_only,
            !es.selected_only,
            HitTarget::ExtToggleMoveTrash,
            hover,
            layout,
        );

        self.draw_checkbox(
            rt,
            pal,
            rect(col2_x, row_y0, col2_x + col_w, row_y0 + 26.0),
            "创建同名独立文件夹",
            es.create_subfolder,
            true,
            HitTarget::ExtToggleSubfolder,
            hover,
            layout,
        );
        self.draw_checkbox(
            rt,
            pal,
            rect(
                col2_x,
                row_y0 + row_step,
                col2_x + col_w,
                row_y0 + row_step + 26.0,
            ),
            "同名文件自动重命名",
            es.auto_rename,
            true,
            HitTarget::ExtToggleAutoRename,
            hover,
            layout,
        );
        self.draw_checkbox(
            rt,
            pal,
            rect(
                col2_x,
                row_y0 + row_step * 2.0,
                col2_x + col_w,
                row_y0 + row_step * 2.0 + 26.0,
            ),
            "后台解压（最小化到任务栏）",
            es.run_in_background,
            true,
            HitTarget::ExtToggleBackground,
            hover,
            layout,
        );

        // Subtle footer divider + 「保存设置」 & 「立即解压」 buttons
        let foot_y = card.bottom - 56.0;
        draw_hline(
            rt,
            card.left + 20.0,
            card.right - 20.0,
            foot_y,
            pal.card_border,
        );

        self.draw_btn_outline(
            rt,
            pal,
            rect(pad_x, card.bottom - 44.0, pad_x + 92.0, card.bottom - 14.0),
            "保存设置",
            HitTarget::ExtSaveDefaults,
            hover,
            layout,
        );
        self.draw_btn_primary(
            rt,
            pal,
            rect(
                right_x - 106.0,
                card.bottom - 44.0,
                right_x,
                card.bottom - 14.0,
            ),
            "立即解压",
            HitTarget::ExtStart,
            hover,
            layout,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_checkbox(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        r: D2D_RECT_F,
        label: &str,
        checked: bool,
        enabled: bool,
        target: HitTarget,
        hover: Option<HitTarget>,
        layout: &mut UiLayout,
    ) {
        if enabled {
            layout.push(r, target);
        }
        let is_hov = enabled && hover == Some(target);
        let cy = (r.top + r.bottom) * 0.5;
        let bx = rect(r.left, cy - 8.0, r.left + 16.0, cy + 8.0);

        if checked {
            let fill = if !enabled {
                pal.toolbar_icon_disabled
            } else if is_hov {
                pal.accent_hover
            } else {
                pal.accent
            };
            fill_rrect(rt, bx, 3.5, fill);
            // Crisp white checkmark
            self.draw_styled_line(
                rt,
                bx.left + 3.6,
                cy + 0.2,
                bx.left + 6.6,
                cy + 3.4,
                pal.white,
                1.7,
            );
            self.draw_styled_line(
                rt,
                bx.left + 6.6,
                cy + 3.4,
                bx.right - 3.3,
                cy - 3.4,
                pal.white,
                1.7,
            );
        } else {
            let bg = if is_hov {
                pal.btn_outline_hover
            } else {
                pal.btn_outline_bg
            };
            let bd = if is_hov {
                pal.accent
            } else {
                pal.btn_outline_border
            };
            fill_rrect(rt, bx, 3.5, bg);
            stroke_rrect(rt, bx, 3.5, bd, 1.1);
        }

        let fg = if !enabled {
            pal.row_muted
        } else {
            pal.row_text
        };
        draw_text(
            rt,
            &self.fmt_xs,
            label,
            rect(bx.right + 8.0, r.top, r.right, r.bottom),
            fg,
        );
    }

    /// Confirmation dialog when going up from archive root:
    /// `"已经到了压缩包的第一层，是否要浏览压缩包所在目录的全部文件？"`
    fn draw_leave_archive_modal(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let card = center_rect(w, h, 420.0, 178.0);
        layout.push(card, HitTarget::ModalCard);
        draw_modal_card(rt, card, pal);

        // Header with real SnapArc logo + title + close X
        self.draw_logo(
            rt,
            rect(
                card.left + 16.0,
                card.top + 12.0,
                card.left + 34.0,
                card.top + 30.0,
            ),
            pal,
        );
        draw_text(
            rt,
            &self.fmt_sm_bold,
            "SnapArc",
            rect(
                card.left + 42.0,
                card.top + 10.0,
                card.right - 40.0,
                card.top + 34.0,
            ),
            pal.row_text,
        );
        self.draw_modal_close_btn(rt, pal, card, hover, layout);

        // Blue question circle icon + prompt text
        let qcx = card.left + 48.0;
        let qcy = card.top + 78.0;
        fill_circle(rt, qcx, qcy, 18.0, pal.accent);
        draw_text(
            rt,
            &self.fmt_lg_bold,
            "?",
            rect(qcx - 14.0, qcy - 14.0, qcx + 14.0, qcy + 14.0),
            pal.white,
        );
        draw_text(
            rt,
            &self.fmt_sm_wrap,
            "已经到了压缩包的第一层，是否要浏览压缩包所在目录的全部文件？",
            rect(
                card.left + 80.0,
                card.top + 54.0,
                card.right - 24.0,
                card.top + 104.0,
            ),
            pal.row_text,
        );

        let ok_r = rect(
            card.left + 128.0,
            card.bottom - 44.0,
            card.left + 206.0,
            card.bottom - 16.0,
        );
        let cancel_r = rect(
            card.left + 218.0,
            card.bottom - 44.0,
            card.left + 296.0,
            card.bottom - 16.0,
        );
        self.draw_btn_primary(
            rt,
            pal,
            ok_r,
            "确定",
            HitTarget::LeaveArchiveConfirm,
            hover,
            layout,
        );
        self.draw_btn_outline(
            rt,
            pal,
            cancel_r,
            "取消",
            HitTarget::LeaveArchiveCancel,
            hover,
            layout,
        );
    }

    /// Polished sky-blue Settings Center (clean cards, sky-blue switches & segmented buttons).
    #[allow(clippy::too_many_arguments)]
    fn draw_settings_modal(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let card = center_rect(w, h, 540.0, 444.0);
        layout.push(card, HitTarget::ModalCard);
        draw_modal_card(rt, card, pal);

        draw_text(
            rt,
            &self.fmt_md_bold,
            "SnapArc 设置中心",
            rect(
                card.left + 22.0,
                card.top + 16.0,
                card.right - 44.0,
                card.top + 42.0,
            ),
            pal.row_text,
        );
        self.draw_modal_close_btn(rt, pal, card, hover, layout);

        let pad = 22.0;
        let sec_l = card.left + pad;
        let sec_r = card.right - pad;

        // Section 1: Quick Extract & Post Actions
        let s1 = rect(sec_l, card.top + 52.0, sec_r, card.top + 214.0);
        fill_rrect(rt, s1, 10.0, pal.card_section_bg);
        draw_text(
            rt,
            &self.fmt_xs_bold,
            "一键解压与后置动作",
            rect(
                s1.left + 14.0,
                s1.top + 10.0,
                s1.right - 14.0,
                s1.top + 28.0,
            ),
            pal.row_muted,
        );

        let qe = &state.config.quick_extract;
        let switches = [
            (
                HitTarget::SetSmart,
                qe.smart_mode == SmartExtractMode::Smart,
                "智能解压（单顶层目录直出，散落文件自动创建同名文件夹）",
            ),
            (
                HitTarget::SetAutoRename,
                qe.conflict_policy == ConflictPolicy::AutoRename,
                "遇到同名文件或目录自动重命名防覆盖（推荐）",
            ),
            (
                HitTarget::SetOpenAfter,
                qe.open_folder_after,
                "解压完成后自动打开目标文件夹",
            ),
            (
                HitTarget::SetTrashAfter,
                qe.move_archive_to_trash,
                "解压成功后将原压缩包（含分卷）移入回收站",
            ),
        ];
        for (idx, (target, checked, label)) in switches.into_iter().enumerate() {
            let ry = s1.top + 36.0 + idx as f32 * 30.0;
            let row_hit = rect(s1.left + 12.0, ry, s1.right - 12.0, ry + 24.0);
            layout.push(row_hit, target);
            self.draw_sky_switch(
                rt,
                pal,
                s1.left + 14.0,
                ry + 2.0,
                checked,
                hover == Some(target),
            );
            draw_text(
                rt,
                &self.fmt_xs,
                label,
                rect(s1.left + 58.0, ry, s1.right - 12.0, ry + 24.0),
                pal.row_text,
            );
        }

        // Section 2: Win10 Shell Integration
        let s2 = rect(sec_l, s1.bottom + 12.0, sec_r, s1.bottom + 128.0);
        fill_rrect(rt, s2, 10.0, pal.card_section_bg);
        draw_text(
            rt,
            &self.fmt_xs_bold,
            "Windows 10 原生系统集成（HKCU 免管理员权限）",
            rect(
                s2.left + 14.0,
                s2.top + 10.0,
                s2.right - 14.0,
                s2.top + 28.0,
            ),
            pal.row_muted,
        );

        let dc_y = s2.top + 36.0;
        draw_text(
            rt,
            &self.fmt_sm,
            "双击压缩包默认行为",
            rect(s2.left + 14.0, dc_y, s2.left + 210.0, dc_y + 28.0),
            pal.row_text,
        );
        let dc_prev_r = rect(s2.right - 208.0, dc_y, s2.right - 118.0, dc_y + 28.0);
        let dc_quick_r = rect(s2.right - 110.0, dc_y, s2.right - 14.0, dc_y + 28.0);
        let is_prev = state.config.double_click_action == DoubleClickAction::OpenPreview;
        self.draw_segmented_btn(
            rt,
            pal,
            dc_prev_r,
            "打开预览",
            is_prev,
            HitTarget::SetDoubleClick(DoubleClickAction::OpenPreview),
            hover,
            layout,
        );
        self.draw_segmented_btn(
            rt,
            pal,
            dc_quick_r,
            "直接一键解压",
            !is_prev,
            HitTarget::SetDoubleClick(DoubleClickAction::QuickExtract),
            hover,
            layout,
        );

        let sh_y = s2.top + 74.0;
        let reg_menu_r = rect(s2.left + 14.0, sh_y, s2.left + 206.0, sh_y + 28.0);
        let reg_assoc_r = rect(s2.left + 216.0, sh_y, s2.left + 356.0, sh_y + 28.0);
        if state.context_menu_registered {
            self.draw_btn_danger_soft(
                rt,
                pal,
                reg_menu_r,
                "卸载 Win10 一级右键菜单",
                HitTarget::SetToggleContextMenu,
                hover,
                layout,
            );
        } else {
            self.draw_btn_primary(
                rt,
                pal,
                reg_menu_r,
                "注册 Win10 一级置顶「一键解压」",
                HitTarget::SetToggleContextMenu,
                hover,
                layout,
            );
        }
        if state.file_assoc_registered {
            self.draw_btn_outline(
                rt,
                pal,
                reg_assoc_r,
                "取消压缩格式关联",
                HitTarget::SetToggleFileAssoc,
                hover,
                layout,
            );
        } else {
            self.draw_btn_primary(
                rt,
                pal,
                reg_assoc_r,
                "关联常见压缩格式",
                HitTarget::SetToggleFileAssoc,
                hover,
                layout,
            );
        }

        // Section 3: Appearance Theme (clean roomy row!)
        let s3 = rect(sec_l, s2.bottom + 12.0, sec_r, s2.bottom + 66.0);
        fill_rrect(rt, s3, 10.0, pal.card_section_bg);
        draw_text(
            rt,
            &self.fmt_sm,
            "外观主题",
            rect(
                s3.left + 14.0,
                s3.top + 13.0,
                s3.left + 110.0,
                s3.top + 41.0,
            ),
            pal.row_text,
        );

        let cur_th = state.config.appearance.theme;
        let th_btns = [
            (ThemeMode::System, "跟随系统", 82.0),
            (ThemeMode::Light, "浅色（经典蓝）", 108.0),
            (ThemeMode::Dark, "深色（暗蓝）", 96.0),
        ];
        let mut bx = s3.right - 14.0 - (82.0 + 108.0 + 96.0 + 16.0);
        for (mode, lbl, bw) in th_btns {
            let r = rect(bx, s3.top + 13.0, bx + bw, s3.top + 41.0);
            self.draw_segmented_btn(
                rt,
                pal,
                r,
                lbl,
                cur_th == mode,
                HitTarget::SetTheme(mode),
                hover,
                layout,
            );
            bx += bw + 8.0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_compress_modal(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        state: &AppState,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let cs = &state.compress_state;
        let supports_pw = cs.format.capabilities().supports_password;
        let ch = if supports_pw && cs.use_password {
            420.0
        } else if supports_pw {
            378.0
        } else {
            344.0
        };
        let card = center_rect(w, h, 500.0, ch);
        layout.push(card, HitTarget::ModalCard);
        draw_modal_card(rt, card, pal);

        draw_text(
            rt,
            &self.fmt_md_bold,
            "新建压缩包",
            rect(
                card.left + 22.0,
                card.top + 16.0,
                card.right - 44.0,
                card.top + 42.0,
            ),
            pal.row_text,
        );
        self.draw_modal_close_btn(rt, pal, card, hover, layout);

        let pad = 22.0;
        let left = card.left + pad;
        let right = card.right - pad;
        let mut y = card.top + 52.0;

        // Add files / Add folder / Clear
        self.draw_btn_outline(
            rt,
            pal,
            rect(left, y, left + 92.0, y + 28.0),
            "添加文件",
            HitTarget::CmpAddFiles,
            hover,
            layout,
        );
        self.draw_btn_outline(
            rt,
            pal,
            rect(left + 100.0, y, left + 204.0, y + 28.0),
            "添加文件夹",
            HitTarget::CmpAddFolder,
            hover,
            layout,
        );
        if !cs.inputs.is_empty() {
            self.draw_btn_outline(
                rt,
                pal,
                rect(left + 212.0, y, left + 272.0, y + 28.0),
                "清空",
                HitTarget::CmpClear,
                hover,
                layout,
            );
        }
        y += 36.0;

        // Preview selected inputs box
        let box_r = rect(left, y, right, y + 34.0);
        fill_rrect(rt, box_r, 6.0, pal.card_section_bg);
        let preview_txt = if cs.inputs.is_empty() {
            "尚未添加文件（也可直接将文件或文件夹拖入主窗口）".to_string()
        } else {
            let names: Vec<String> = cs
                .inputs
                .iter()
                .take(4)
                .map(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("item")
                        .to_string()
                })
                .collect();
            let suffix = if cs.inputs.len() > 4 { " ..." } else { "" };
            format!("已选 {} 项：{}{suffix}", cs.inputs.len(), names.join("、"))
        };
        draw_text(
            rt,
            &self.fmt_xs,
            &preview_txt,
            rect(
                box_r.left + 10.0,
                box_r.top,
                box_r.right - 10.0,
                box_r.bottom,
            ),
            pal.row_muted,
        );
        y += 46.0;

        // Format pills
        draw_text(
            rt,
            &self.fmt_xs_bold,
            "压缩格式",
            rect(left, y, right, y + 18.0),
            pal.row_muted,
        );
        y += 22.0;
        let fmts = [
            ArchiveFormat::Zip,
            ArchiveFormat::SevenZ,
            ArchiveFormat::TarZst,
            ArchiveFormat::TarGz,
            ArchiveFormat::Tar,
        ];
        let mut fx = left;
        for fmt in fmts {
            let lbl = fmt.display_name();
            let fw = (estimate_text_w(lbl) + 26.0).max(58.0);
            self.draw_segmented_btn(
                rt,
                pal,
                rect(fx, y, fx + fw, y + 28.0),
                lbl,
                cs.format == fmt,
                HitTarget::CmpFormat(fmt),
                hover,
                layout,
            );
            fx += fw + 8.0;
        }
        y += 40.0;

        // Compression level pills
        draw_text(
            rt,
            &self.fmt_xs_bold,
            "压缩级别",
            rect(left, y, right, y + 18.0),
            pal.row_muted,
        );
        y += 22.0;
        let lvls = [
            (CompressionLevel::Store, "仅存储"),
            (CompressionLevel::Fast, "极速"),
            (CompressionLevel::Normal, "标准"),
            (CompressionLevel::Maximum, "极限"),
        ];
        let mut lx = left;
        for (lvl, lbl) in lvls {
            let lw = 76.0;
            self.draw_segmented_btn(
                rt,
                pal,
                rect(lx, y, lx + lw, y + 28.0),
                lbl,
                cs.level == lvl,
                HitTarget::CmpLevel(lvl),
                hover,
                layout,
            );
            lx += lw + 8.0;
        }
        y += 40.0;

        // Optional AES-256 encryption switch + native Edit password box
        if supports_pw {
            let sw_row = rect(left, y, right, y + 24.0);
            layout.push(sw_row, HitTarget::CmpTogglePw);
            self.draw_sky_switch(
                rt,
                pal,
                left,
                y + 2.0,
                cs.use_password,
                hover == Some(HitTarget::CmpTogglePw),
            );
            draw_text(
                rt,
                &self.fmt_xs,
                "启用 AES-256 加密保护",
                rect(left + 46.0, y, right, y + 24.0),
                pal.row_text,
            );
            y += 32.0;
            if cs.use_password {
                let pw_box = rect(left, y, right, y + 30.0);
                fill_rrect(rt, pw_box, 6.0, pal.addr_bg);
                stroke_rrect(rt, pw_box, 6.0, pal.addr_border, 1.0);
                layout.modal_pw_edit_rect = Some(rect(
                    pw_box.left + 8.0,
                    pw_box.top + 5.0,
                    pw_box.right - 8.0,
                    pw_box.bottom - 5.0,
                ));
            }
        }

        // Bottom actions
        let cancel_r = rect(
            right - 226.0,
            card.bottom - 44.0,
            right - 154.0,
            card.bottom - 14.0,
        );
        let start_r = rect(right - 146.0, card.bottom - 44.0, right, card.bottom - 14.0);
        self.draw_btn_outline(
            rt,
            pal,
            cancel_r,
            "取消",
            HitTarget::ModalClose,
            hover,
            layout,
        );
        self.draw_btn_primary(
            rt,
            pal,
            start_r,
            "选择保存路径并开始",
            HitTarget::CmpStart,
            hover,
            layout,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_password_modal(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        archive_name: &str,
        retry: bool,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let card = center_rect(w, h, 400.0, 186.0);
        layout.push(card, HitTarget::ModalCard);
        draw_modal_card(rt, card, pal);

        let title = if retry {
            "密码错误，请重新输入"
        } else {
            "输入压缩包密码"
        };
        draw_text(
            rt,
            &self.fmt_md_bold,
            title,
            rect(
                card.left + 20.0,
                card.top + 16.0,
                card.right - 40.0,
                card.top + 40.0,
            ),
            if retry { pal.danger } else { pal.row_text },
        );
        self.draw_modal_close_btn(rt, pal, card, hover, layout);

        draw_text(
            rt,
            &self.fmt_xs,
            archive_name,
            rect(
                card.left + 20.0,
                card.top + 44.0,
                card.right - 20.0,
                card.top + 64.0,
            ),
            pal.row_muted,
        );

        let pw_box = rect(
            card.left + 20.0,
            card.top + 74.0,
            card.right - 20.0,
            card.top + 106.0,
        );
        fill_rrect(rt, pw_box, 6.0, pal.addr_bg);
        stroke_rrect(rt, pw_box, 6.0, pal.addr_border, 1.0);
        layout.modal_pw_edit_rect = Some(rect(
            pw_box.left + 8.0,
            pw_box.top + 6.0,
            pw_box.right - 8.0,
            pw_box.bottom - 5.0,
        ));

        let cancel_r = rect(
            card.right - 178.0,
            card.bottom - 44.0,
            card.right - 108.0,
            card.bottom - 14.0,
        );
        let ok_r = rect(
            card.right - 100.0,
            card.bottom - 44.0,
            card.right - 20.0,
            card.bottom - 14.0,
        );
        self.draw_btn_outline(
            rt,
            pal,
            cancel_r,
            "取消",
            HitTarget::ModalClose,
            hover,
            layout,
        );
        self.draw_btn_primary(
            rt,
            pal,
            ok_r,
            "解锁打开",
            HitTarget::PwSubmit,
            hover,
            layout,
        );
    }

    fn draw_about_modal(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        hover: Option<HitTarget>,
        w: f32,
        h: f32,
        layout: &mut UiLayout,
    ) {
        let card = center_rect(w, h, 444.0, 294.0);
        layout.push(card, HitTarget::ModalCard);
        draw_modal_card(rt, card, pal);

        self.draw_logo(
            rt,
            rect(
                card.left + 22.0,
                card.top + 18.0,
                card.left + 54.0,
                card.top + 50.0,
            ),
            pal,
        );
        draw_text(
            rt,
            &self.fmt_md_bold,
            &format!("SnapArc v{}", env!("CARGO_PKG_VERSION")),
            rect(
                card.left + 64.0,
                card.top + 16.0,
                card.right - 44.0,
                card.top + 38.0,
            ),
            pal.row_text,
        );
        draw_text(
            rt,
            &self.fmt_xs,
            "纯原生 Win32 + Direct2D 极速轻量解压缩软件",
            rect(
                card.left + 64.0,
                card.top + 38.0,
                card.right - 22.0,
                card.top + 56.0,
            ),
            pal.row_muted,
        );
        self.draw_modal_close_btn(rt, pal, card, hover, layout);

        let sec = rect(
            card.left + 22.0,
            card.top + 68.0,
            card.right - 22.0,
            card.bottom - 58.0,
        );
        fill_rrect(rt, sec, 10.0, pal.card_section_bg);
        draw_text(
            rt,
            &self.fmt_xs_bold,
            "快捷键与常用操作",
            rect(
                sec.left + 14.0,
                sec.top + 10.0,
                sec.right - 14.0,
                sec.top + 28.0,
            ),
            pal.row_text,
        );

        let tips = [
            "• 双击文件临时解压并以默认程序预览，双击文件夹进入",
            "• 在压缩包根目录双击「.. (上级目录)」可切换浏览所在本地文件夹",
            "• Backspace 返回上级 · ↑/↓ 移动选择 · Enter 打开 · 右键呼出菜单",
            "• Ctrl / Shift 多选 · Ctrl+A 全选 · Ctrl+O 打开 · Ctrl+F 搜索 · F5 刷新",
            "• 支持直接拖入压缩包浏览，或拖入文件/文件夹新建压缩包",
        ];
        for (i, line) in tips.into_iter().enumerate() {
            let ty = sec.top + 34.0 + i as f32 * 24.0;
            draw_text(
                rt,
                &self.fmt_xs,
                line,
                rect(sec.left + 14.0, ty, sec.right - 12.0, ty + 22.0),
                pal.row_muted,
            );
        }

        let ok_r = rect(
            card.right - 102.0,
            card.bottom - 44.0,
            card.right - 22.0,
            card.bottom - 14.0,
        );
        self.draw_btn_primary(
            rt,
            pal,
            ok_r,
            "知道了",
            HitTarget::ModalClose,
            hover,
            layout,
        );
    }

    // ---- Reusable polished controls ----

    fn draw_modal_close_btn(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        card: D2D_RECT_F,
        hover: Option<HitTarget>,
        layout: &mut UiLayout,
    ) {
        let r = rect(
            card.right - 36.0,
            card.top + 12.0,
            card.right - 12.0,
            card.top + 36.0,
        );
        layout.push(r, HitTarget::ModalClose);
        if hover == Some(HitTarget::ModalClose) {
            fill_rrect(rt, r, 6.0, pal.row_hover);
        }
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5;
        draw_line(
            rt,
            cx - 4.5,
            cy - 4.5,
            cx + 4.5,
            cy + 4.5,
            pal.row_muted,
            1.3,
        );
        draw_line(
            rt,
            cx + 4.5,
            cy - 4.5,
            cx - 4.5,
            cy + 4.5,
            pal.row_muted,
            1.3,
        );
    }

    fn draw_sky_switch(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        x: f32,
        y: f32,
        checked: bool,
        hovered: bool,
    ) {
        let track = rect(x, y, x + 36.0, y + 20.0);
        let bg = if checked {
            if hovered {
                pal.accent_hover
            } else {
                pal.accent
            }
        } else {
            pal.switch_off
        };
        fill_rrect(rt, track, 10.0, bg);
        let knob_cx = if checked { x + 26.0 } else { x + 10.0 };
        fill_circle(rt, knob_cx, y + 10.0, 7.5, pal.white);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_btn_primary(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        r: D2D_RECT_F,
        label: &str,
        target: HitTarget,
        hover: Option<HitTarget>,
        layout: &mut UiLayout,
    ) {
        layout.push(r, target);
        let bg = if hover == Some(target) {
            pal.accent_hover
        } else {
            pal.accent
        };
        fill_rrect(rt, r, 6.0, bg);
        draw_text(rt, &self.fmt_xs_center, label, r, pal.white);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_btn_outline(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        r: D2D_RECT_F,
        label: &str,
        target: HitTarget,
        hover: Option<HitTarget>,
        layout: &mut UiLayout,
    ) {
        layout.push(r, target);
        let bg = if hover == Some(target) {
            pal.btn_outline_hover
        } else {
            pal.btn_outline_bg
        };
        fill_rrect(rt, r, 6.0, bg);
        stroke_rrect(rt, r, 6.0, pal.btn_outline_border, 1.0);
        draw_text(rt, &self.fmt_xs_center, label, r, pal.row_text);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_btn_danger_soft(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        r: D2D_RECT_F,
        label: &str,
        target: HitTarget,
        hover: Option<HitTarget>,
        layout: &mut UiLayout,
    ) {
        layout.push(r, target);
        let bg = if hover == Some(target) {
            pal.danger_soft_hover
        } else {
            pal.danger_soft
        };
        fill_rrect(rt, r, 6.0, bg);
        draw_text(rt, &self.fmt_xs_center, label, r, pal.danger);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_segmented_btn(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        r: D2D_RECT_F,
        label: &str,
        active: bool,
        target: HitTarget,
        hover: Option<HitTarget>,
        layout: &mut UiLayout,
    ) {
        if active {
            self.draw_btn_primary(rt, pal, r, label, target, hover, layout);
        } else {
            self.draw_btn_outline(rt, pal, r, label, target, hover, layout);
        }
    }

    // ---- Real PNG Logo & Crisp Vector Icons ----

    fn draw_logo(&self, rt: &ID2D1HwndRenderTarget, dst: D2D_RECT_F, pal: &Palette) {
        if let Some(ref bmp) = self.logo_bitmap {
            unsafe {
                rt.DrawBitmap(
                    bmp,
                    Some(&dst),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        } else {
            // Fallback blue squircle with 'S'
            fill_rrect(rt, dst, (dst.right - dst.left) * 0.22, pal.accent);
            draw_text(rt, &self.fmt_xs_center, "S", dst, pal.white);
        }
    }

    fn draw_yellow_folder(
        &self,
        rt: &ID2D1HwndRenderTarget,
        pal: &Palette,
        x: f32,
        y: f32,
        s: f32,
    ) {
        let back_tab = rect(x + s * 0.05, y + s * 0.11, x + s * 0.46, y + s * 0.36);
        let back_plate = rect(x + s * 0.05, y + s * 0.21, x + s * 0.94, y + s * 0.45);
        let body = rect(x + s * 0.05, y + s * 0.28, x + s * 0.95, y + s * 0.89);
        fill_rrect(rt, back_tab, 1.8, pal.folder_border);
        fill_rrect(rt, back_plate, 1.8, pal.folder_border);
        fill_vgradient_rrect(rt, body, 2.2, pal.folder_top, pal.folder_bottom);
        // Subtle crisp top sheen inside front flap
        draw_hline(
            rt,
            body.left + 1.5,
            body.right - 1.5,
            body.top + 1.0,
            rgba(0xFFFFFF, 0.55),
        );
        stroke_rrect(rt, body, 2.2, pal.folder_border, 0.9);
    }

    fn draw_file_doc_icon(&self, rt: &ID2D1HwndRenderTarget, x: f32, y: f32, color: D2D1_COLOR_F) {
        let l = x + 1.0;
        let t = y + 0.5;
        let r = x + 13.0;
        let b = y + 15.5;
        let fold = 3.6;

        // Dog-eared document silhouette
        unsafe {
            if let Ok(geo) = self.d2d.CreatePathGeometry()
                && let Ok(sink) = geo.Open()
            {
                sink.BeginFigure(Vector2 { X: l + 1.5, Y: t }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(Vector2 { X: r - fold, Y: t });
                sink.AddLine(Vector2 { X: r, Y: t + fold });
                sink.AddLine(Vector2 { X: r, Y: b - 1.5 });
                sink.AddLine(Vector2 { X: r - 1.5, Y: b });
                sink.AddLine(Vector2 { X: l + 1.5, Y: b });
                sink.AddLine(Vector2 { X: l, Y: b - 1.5 });
                sink.AddLine(Vector2 { X: l, Y: t + 1.5 });
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                let _ = sink.Close();
                if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
                    rt.FillGeometry(&geo, &br, None);
                }
            }
            // Folded corner triangle highlight
            if let Ok(fgeo) = self.d2d.CreatePathGeometry()
                && let Ok(fsink) = fgeo.Open()
            {
                fsink.BeginFigure(Vector2 { X: r - fold, Y: t }, D2D1_FIGURE_BEGIN_FILLED);
                fsink.AddLine(Vector2 { X: r, Y: t + fold });
                fsink.AddLine(Vector2 {
                    X: r - fold,
                    Y: t + fold,
                });
                fsink.EndFigure(D2D1_FIGURE_END_CLOSED);
                let _ = fsink.Close();
                if let Ok(br) = rt.CreateSolidColorBrush(&rgba(0xFFFFFF, 0.40), None) {
                    rt.FillGeometry(&fgeo, &br, None);
                }
            }
        }

        // Subtle white paper lines inside
        let line_col = rgba(0xFFFFFF, 0.85);
        self.draw_styled_line(rt, l + 2.8, t + 6.8, r - 2.8, t + 6.8, line_col, 1.1);
        self.draw_styled_line(rt, l + 2.8, t + 9.6, r - 2.8, t + 9.6, line_col, 1.1);
        self.draw_styled_line(rt, l + 2.8, t + 12.4, r - 4.8, t + 12.4, line_col, 1.1);
    }

    /// Large sky-blue gradient vector toolbar icons with crisp white rounded-cap cutouts.
    fn draw_toolbar_icon(
        &self,
        rt: &ID2D1HwndRenderTarget,
        idx: u8,
        cx: f32,
        cy: f32,
        top_col: D2D1_COLOR_F,
        bot_col: D2D1_COLOR_F,
    ) {
        let white = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.96,
        };
        match idx {
            // 0: 添加 (gradient blue folder + crisp white '+')
            0 => {
                fill_rrect(
                    rt,
                    rect(cx - 13.0, cy - 11.0, cx - 2.0, cy - 4.0),
                    2.5,
                    top_col,
                );
                fill_vgradient_rrect(
                    rt,
                    rect(cx - 13.0, cy - 7.5, cx + 13.0, cy + 11.0),
                    3.2,
                    top_col,
                    bot_col,
                );
                self.draw_styled_line(rt, cx, cy - 2.5, cx, cy + 6.5, white, 2.4);
                self.draw_styled_line(rt, cx - 4.5, cy + 2.0, cx + 4.5, cy + 2.0, white, 2.4);
            }
            // 1: 解压到 (gradient blue folder + crisp white '↑')
            1 => {
                fill_rrect(
                    rt,
                    rect(cx - 13.0, cy - 11.0, cx - 2.0, cy - 4.0),
                    2.5,
                    top_col,
                );
                fill_vgradient_rrect(
                    rt,
                    rect(cx - 13.0, cy - 7.5, cx + 13.0, cy + 11.0),
                    3.2,
                    top_col,
                    bot_col,
                );
                self.draw_styled_line(rt, cx, cy - 2.8, cx, cy + 6.5, white, 2.3);
                self.draw_styled_line(rt, cx - 4.4, cy + 1.5, cx, cy - 3.0, white, 2.3);
                self.draw_styled_line(rt, cx + 4.4, cy + 1.5, cx, cy - 3.0, white, 2.3);
            }
            // 2: 一键解压 (gradient rounded archive box + crisp white top slot & handle)
            2 => {
                fill_vgradient_rrect(
                    rt,
                    rect(cx - 12.0, cy - 10.5, cx + 12.0, cy + 10.5),
                    3.8,
                    top_col,
                    bot_col,
                );
                fill_rrect(rt, rect(cx - 9.0, cy - 4.5, cx + 9.0, cy - 2.0), 1.2, white);
                fill_rrect(rt, rect(cx - 4.5, cy + 2.5, cx + 4.5, cy + 5.0), 1.2, white);
            }
            // 3: 打开 (open layered gradient blue folder)
            3 => {
                fill_rrect(
                    rt,
                    rect(cx - 12.5, cy - 10.5, cx - 2.0, cy - 4.0),
                    2.5,
                    bot_col,
                );
                fill_rrect(
                    rt,
                    rect(cx - 12.5, cy - 7.0, cx + 11.5, cy + 4.0),
                    2.5,
                    bot_col,
                );
                fill_vgradient_rrect(
                    rt,
                    rect(cx - 10.0, cy - 2.0, cx + 13.0, cy + 10.5),
                    3.2,
                    top_col,
                    bot_col,
                );
                self.draw_styled_line(rt, cx - 8.2, cy - 2.0, cx + 10.2, cy - 2.0, white, 1.5);
            }
            // 4: 编码 (gradient blue globe with white meridians)
            4 => {
                fill_vgradient_circle(rt, cx, cy, 11.5, top_col, bot_col);
                stroke_ellipse(rt, cx, cy, 5.2, 10.2, white, 1.35);
                self.draw_styled_line(rt, cx - 10.0, cy - 3.2, cx + 10.0, cy - 3.2, white, 1.35);
                self.draw_styled_line(rt, cx - 10.0, cy + 3.2, cx + 10.0, cy + 3.2, white, 1.35);
            }
            // 5: 工具设置 (8-tooth precision rounded gear + crisp white center ring)
            _ => {
                self.fill_gear_gradient(rt, cx, cy, 11.8, 9.0, 8, top_col, bot_col);
                fill_circle(rt, cx, cy, 4.1, white);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_gear_gradient(
        &self,
        rt: &ID2D1HwndRenderTarget,
        cx: f32,
        cy: f32,
        r_outer: f32,
        r_inner: f32,
        teeth: usize,
        top_col: D2D1_COLOR_F,
        bot_col: D2D1_COLOR_F,
    ) {
        unsafe {
            let Ok(geo): Result<ID2D1PathGeometry, _> = self.d2d.CreatePathGeometry() else {
                fill_vgradient_circle(rt, cx, cy, r_outer, top_col, bot_col);
                return;
            };
            let Ok(sink) = geo.Open() else {
                return;
            };
            let step = std::f32::consts::TAU / teeth as f32;
            let mut pts = Vec::with_capacity(teeth * 4);
            for i in 0..teeth {
                let base = step * i as f32 - std::f32::consts::FRAC_PI_2;
                let offsets = [
                    (base + step * 0.08, r_inner),
                    (base + step * 0.22, r_outer),
                    (base + step * 0.48, r_outer),
                    (base + step * 0.62, r_inner),
                ];
                for (a, r) in offsets {
                    pts.push(Vector2 {
                        X: cx + r * a.cos(),
                        Y: cy + r * a.sin(),
                    });
                }
            }
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_FILLED);
            for &pt in &pts[1..] {
                sink.AddLine(pt);
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            let _ = sink.Close();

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
            if let Ok(coll) =
                rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            {
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 {
                        X: cx,
                        Y: cy - r_outer,
                    },
                    endPoint: Vector2 {
                        X: cx,
                        Y: cy + r_outer,
                    },
                };
                if let Ok(br) = rt.CreateLinearGradientBrush(&props, None, &coll) {
                    rt.FillGeometry(&geo, &br, None);
                }
            }
        }
    }

    fn draw_theme_icon(
        &self,
        rt: &ID2D1HwndRenderTarget,
        r: D2D_RECT_F,
        dark: bool,
        color: D2D1_COLOR_F,
    ) {
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5;
        if dark {
            // Delicate sun with rounded rays
            stroke_ellipse(rt, cx, cy, 3.1, 3.1, color, 1.3);
            for i in 0..8 {
                let a = std::f32::consts::FRAC_PI_4 * i as f32;
                self.draw_styled_line(
                    rt,
                    cx + 4.9 * a.cos(),
                    cy + 4.9 * a.sin(),
                    cx + 6.6 * a.cos(),
                    cy + 6.6 * a.sin(),
                    color,
                    1.2,
                );
            }
        } else {
            // Sleek crescent moon computed from exact circle-circle intersection
            let r1 = 5.4f32;
            let r2 = 4.6f32;
            let dx = 2.6f32;
            let dy = -2.1f32;
            let c2x = cx + dx;
            let c2y = cy + dy;
            let d = (dx * dx + dy * dy).sqrt();
            let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
            let h = (r1 * r1 - a * a).max(0.0).sqrt();
            let px = cx + a * dx / d;
            let py = cy + a * dy / d;
            let ix1 = px + h * (-dy) / d;
            let iy1 = py + h * dx / d;
            let ix2 = px - h * (-dy) / d;
            let iy2 = py - h * dx / d;

            let a1_start = (iy1 - cy).atan2(ix1 - cx);
            let mut a1_end = (iy2 - cy).atan2(ix2 - cx);
            if a1_end <= a1_start {
                a1_end += std::f32::consts::TAU;
            }
            // Take the larger outer arc (> PI)
            let (out_start, out_end) = if a1_end - a1_start > std::f32::consts::PI {
                (a1_start, a1_end)
            } else {
                (a1_end, a1_start + std::f32::consts::TAU)
            };

            let b_start = (iy2 - c2y).atan2(ix2 - c2x);
            let b_end = (iy1 - c2y).atan2(ix1 - c2x);
            let (in_start, in_end) = if out_start == a1_start {
                let mut diff = b_end - b_start;
                while diff > std::f32::consts::PI {
                    diff -= std::f32::consts::TAU;
                }
                while diff < -std::f32::consts::PI {
                    diff += std::f32::consts::TAU;
                }
                (b_start, b_start + diff)
            } else {
                let mut diff = b_start - b_end;
                while diff > std::f32::consts::PI {
                    diff -= std::f32::consts::TAU;
                }
                while diff < -std::f32::consts::PI {
                    diff += std::f32::consts::TAU;
                }
                (b_end, b_end + diff)
            };

            unsafe {
                if let Ok(geo) = self.d2d.CreatePathGeometry()
                    && let Ok(sink) = geo.Open()
                {
                    let steps = 20;
                    let p0 = Vector2 {
                        X: cx + r1 * out_start.cos(),
                        Y: cy + r1 * out_start.sin(),
                    };
                    sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_FILLED);
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        let ang = out_start + (out_end - out_start) * t;
                        sink.AddLine(Vector2 {
                            X: cx + r1 * ang.cos(),
                            Y: cy + r1 * ang.sin(),
                        });
                    }
                    for i in 1..steps {
                        let t = i as f32 / steps as f32;
                        let ang = in_start + (in_end - in_start) * t;
                        sink.AddLine(Vector2 {
                            X: c2x + r2 * ang.cos(),
                            Y: c2y + r2 * ang.sin(),
                        });
                    }
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
                        rt.FillGeometry(&geo, &br, None);
                    }
                }
            }
        }
    }

    fn draw_chevron(
        &self,
        rt: &ID2D1HwndRenderTarget,
        cx: f32,
        cy: f32,
        up: bool,
        color: D2D1_COLOR_F,
    ) {
        if up {
            self.draw_styled_line(rt, cx - 3.2, cy + 1.5, cx, cy - 1.7, color, 1.35);
            self.draw_styled_line(rt, cx, cy - 1.7, cx + 3.2, cy + 1.5, color, 1.35);
        } else {
            self.draw_styled_line(rt, cx - 3.2, cy - 1.5, cx, cy + 1.7, color, 1.35);
            self.draw_styled_line(rt, cx, cy + 1.7, cx + 3.2, cy - 1.5, color, 1.35);
        }
    }

    fn draw_up_arrow_icon(&self, rt: &ID2D1HwndRenderTarget, r: D2D_RECT_F, color: D2D1_COLOR_F) {
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5;
        self.draw_styled_line(rt, cx, cy - 5.0, cx, cy + 5.5, color, 1.7);
        self.draw_styled_line(rt, cx - 4.5, cy - 0.5, cx, cy - 5.2, color, 1.7);
        self.draw_styled_line(rt, cx + 4.5, cy - 0.5, cx, cy - 5.2, color, 1.7);
    }

    fn draw_sidebar_toggle_icon(
        &self,
        rt: &ID2D1HwndRenderTarget,
        r: D2D_RECT_F,
        color: D2D1_COLOR_F,
    ) {
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5;
        stroke_rrect(
            rt,
            rect(cx - 6.5, cy - 5.5, cx + 6.5, cy + 5.5),
            1.8,
            color,
            1.4,
        );
        draw_vline(rt, cx - 2.0, cy - 5.5, cy + 5.5, color);
    }

    fn draw_mini_folder_outline(
        &self,
        rt: &ID2D1HwndRenderTarget,
        r: D2D_RECT_F,
        color: D2D1_COLOR_F,
    ) {
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5;
        stroke_rrect(
            rt,
            rect(cx - 6.5, cy - 3.5, cx + 6.5, cy + 5.5),
            1.6,
            color,
            1.4,
        );
        draw_line(rt, cx - 6.0, cy - 5.2, cx - 1.0, cy - 5.2, color, 1.5);
    }

    fn draw_search_icon(&self, rt: &ID2D1HwndRenderTarget, cx: f32, cy: f32, color: D2D1_COLOR_F) {
        stroke_ellipse(rt, cx - 1.2, cy - 1.2, 4.4, 4.4, color, 1.35);
        self.draw_styled_line(rt, cx + 2.0, cy + 2.0, cx + 5.5, cy + 5.5, color, 1.45);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_styled_line(
        &self,
        rt: &ID2D1HwndRenderTarget,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: D2D1_COLOR_F,
        stroke_w: f32,
    ) {
        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
                rt.DrawLine(
                    Vector2 { X: x1, Y: y1 },
                    Vector2 { X: x2, Y: y2 },
                    &br,
                    stroke_w,
                    self.round_stroke.as_ref(),
                );
            }
        }
    }
}

// ---- Low-level D2D drawing helpers ----

#[inline]
pub const fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

#[inline]
fn center_rect(w: f32, h: f32, cw: f32, ch: f32) -> D2D_RECT_F {
    let l = ((w - cw) * 0.5).max(12.0);
    let t = ((h - ch) * 0.5).max(12.0);
    rect(l, t, l + cw, t + ch)
}

/// Smooth Gaussian-falloff concentric elevation shadow around a rounded rectangle.
/// Exact Porter-Duff alpha inversion ensures zero visible staircase banding and zero side notches.
fn draw_soft_shadow(
    rt: &ID2D1HwndRenderTarget,
    card: D2D_RECT_F,
    radius: f32,
    spread: f32,
    peak_alpha: f32,
) {
    let steps = (spread.round() as i32).clamp(8, 24);
    let mut prev_cum = 0.0f32;
    for i in (1..steps).rev() {
        let u = i as f32 / steps as f32;
        let target_cum = peak_alpha * (1.0 - u) * (1.0 - u) * (-2.2 * u * u).exp();
        if target_cum <= prev_cum + 1e-4 {
            continue;
        }
        let layer_alpha = ((target_cum - prev_cum) / (1.0 - prev_cum)).clamp(0.0, 1.0);
        prev_cum = target_cum;

        let d = spread * u;
        let r = rect(
            card.left - d,
            card.top - d * 0.48,
            card.right + d,
            card.bottom + d * 1.32,
        );
        fill_rrect(rt, r, radius + d * 0.72, rgba(0x0F172A, layer_alpha));
    }
}

fn draw_modal_card(rt: &ID2D1HwndRenderTarget, card: D2D_RECT_F, pal: &Palette) {
    draw_soft_shadow(rt, card, 12.0, 22.0, if pal.dark { 0.44 } else { 0.22 });
    fill_rrect(rt, card, 12.0, pal.card_bg);
    stroke_rrect(rt, card, 12.0, pal.card_border, 1.0);
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().collect()
}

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
    let wide = to_wide(text);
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

fn stroke_rect(rt: &ID2D1HwndRenderTarget, r: D2D_RECT_F, color: D2D1_COLOR_F, stroke_w: f32) {
    unsafe {
        if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
            rt.DrawRectangle(&r, &br, stroke_w, None);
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

fn fill_circle(rt: &ID2D1HwndRenderTarget, cx: f32, cy: f32, radius: f32, color: D2D1_COLOR_F) {
    let el = D2D1_ELLIPSE {
        point: Vector2 { X: cx, Y: cy },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
            rt.FillEllipse(&el, &br);
        }
    }
}

fn stroke_ellipse(
    rt: &ID2D1HwndRenderTarget,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    color: D2D1_COLOR_F,
    stroke_w: f32,
) {
    let el = D2D1_ELLIPSE {
        point: Vector2 { X: cx, Y: cy },
        radiusX: rx,
        radiusY: ry,
    };
    unsafe {
        if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
            rt.DrawEllipse(&el, &br, stroke_w, None);
        }
    }
}

fn draw_line(
    rt: &ID2D1HwndRenderTarget,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    color: D2D1_COLOR_F,
    stroke_w: f32,
) {
    unsafe {
        if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
            rt.DrawLine(
                Vector2 { X: x1, Y: y1 },
                Vector2 { X: x2, Y: y2 },
                &br,
                stroke_w,
                None,
            );
        }
    }
}

fn draw_hline(rt: &ID2D1HwndRenderTarget, x1: f32, x2: f32, y: f32, color: D2D1_COLOR_F) {
    draw_line(rt, x1, y, x2, y, color, 1.0);
}

fn draw_vline(rt: &ID2D1HwndRenderTarget, x: f32, y1: f32, y2: f32, color: D2D1_COLOR_F) {
    draw_line(rt, x, y1, x, y2, color, 1.0);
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

fn fill_vgradient_rrect(
    rt: &ID2D1HwndRenderTarget,
    r: D2D_RECT_F,
    radius: f32,
    top_col: D2D1_COLOR_F,
    bot_col: D2D1_COLOR_F,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect: r,
        radiusX: radius,
        radiusY: radius,
    };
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
                rt.FillRoundedRectangle(&rr, &br);
            }
        }
    }
}

fn fill_vgradient_circle(
    rt: &ID2D1HwndRenderTarget,
    cx: f32,
    cy: f32,
    radius: f32,
    top_col: D2D1_COLOR_F,
    bot_col: D2D1_COLOR_F,
) {
    let el = D2D1_ELLIPSE {
        point: Vector2 { X: cx, Y: cy },
        radiusX: radius,
        radiusY: radius,
    };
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
                startPoint: Vector2 {
                    X: cx,
                    Y: cy - radius,
                },
                endPoint: Vector2 {
                    X: cx,
                    Y: cy + radius,
                },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&props, None, &coll) {
                rt.FillEllipse(&el, &br);
            }
        }
    }
}

/// Fast approximate width estimation in DIPs for 12px UI labels & breadcrumbs.
fn estimate_text_w(s: &str) -> f32 {
    s.chars()
        .map(|c| if c.is_ascii() { 6.6 } else { 12.2 })
        .sum()
}

/// Decode an embedded PNG (`assets/icon/snaparc.png`) into an `ID2D1Bitmap` using built-in Windows WIC.
fn decode_png_to_d2d_bitmap(rt: &ID2D1HwndRenderTarget, png_bytes: &[u8]) -> Option<ID2D1Bitmap> {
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
        let sz = D2D_SIZE_U {
            width: w,
            height: h,
        };
        rt.CreateBitmap(sz, Some(pixels.as_ptr().cast()), stride, &props)
            .ok()
    }
}

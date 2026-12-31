//! Light & Dark sky-blue Direct2D color palette with crisp accent tokens.

#[cfg(windows)]
use crate::state::FileIconKind;
#[cfg(windows)]
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

#[cfg(windows)]
#[inline]
pub const fn rgba(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a,
    }
}

#[cfg(windows)]
#[inline]
pub const fn rgb(hex: u32) -> D2D1_COLOR_F {
    rgba(hex, 1.0)
}

#[cfg(windows)]
#[inline]
pub const fn colorref(hex: u32) -> u32 {
    let r = (hex >> 16) & 0xFF;
    let g = (hex >> 8) & 0xFF;
    let b = hex & 0xFF;
    (b << 16) | (g << 8) | r
}

#[cfg(windows)]
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub header_top: D2D1_COLOR_F,
    pub header_bottom: D2D1_COLOR_F,
    pub header_text: D2D1_COLOR_F,
    pub header_muted: D2D1_COLOR_F,
    pub header_hover: D2D1_COLOR_F,
    pub header_active: D2D1_COLOR_F,
    pub toolbar_icon_top: D2D1_COLOR_F,
    pub toolbar_icon_bottom: D2D1_COLOR_F,
    pub toolbar_icon_disabled: D2D1_COLOR_F,
    pub badge_bg: D2D1_COLOR_F,
    pub badge_border: D2D1_COLOR_F,
    pub addr_bg: D2D1_COLOR_F,
    pub addr_bg_hex: u32,
    pub addr_border: D2D1_COLOR_F,
    pub list_bg: D2D1_COLOR_F,
    pub table_header_top: D2D1_COLOR_F,
    pub table_header_bottom: D2D1_COLOR_F,
    pub table_header_border: D2D1_COLOR_F,
    pub table_header_sep: D2D1_COLOR_F,
    pub table_header_text: D2D1_COLOR_F,
    pub row_text: D2D1_COLOR_F,
    pub row_text_hex: u32,
    pub row_muted: D2D1_COLOR_F,
    pub row_hover: D2D1_COLOR_F,
    pub row_selected: D2D1_COLOR_F,
    pub row_selected_border: D2D1_COLOR_F,
    pub sidebar_bg: D2D1_COLOR_F,
    pub sidebar_border: D2D1_COLOR_F,
    pub status_bg: D2D1_COLOR_F,
    pub status_border: D2D1_COLOR_F,
    pub status_text: D2D1_COLOR_F,
    pub folder_top: D2D1_COLOR_F,
    pub folder_bottom: D2D1_COLOR_F,
    pub folder_border: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub accent_hover: D2D1_COLOR_F,
    pub accent_soft: D2D1_COLOR_F,
    pub danger: D2D1_COLOR_F,
    pub danger_soft: D2D1_COLOR_F,
    pub danger_soft_hover: D2D1_COLOR_F,
    pub card_bg: D2D1_COLOR_F,
    pub card_section_bg: D2D1_COLOR_F,
    pub card_border: D2D1_COLOR_F,
    pub btn_outline_bg: D2D1_COLOR_F,
    pub btn_outline_hover: D2D1_COLOR_F,
    pub btn_outline_border: D2D1_COLOR_F,
    pub switch_off: D2D1_COLOR_F,
    pub scrollbar_thumb: D2D1_COLOR_F,
    pub scrollbar_thumb_hover: D2D1_COLOR_F,
    pub window_border: D2D1_COLOR_F,
    pub close_hover: D2D1_COLOR_F,
    pub white: D2D1_COLOR_F,
}

#[cfg(windows)]
impl Palette {
    pub const fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                header_top: rgb(0x1D2C3F),
                header_bottom: rgb(0x152333),
                header_text: rgb(0xE6EEF8),
                header_muted: rgb(0x98ACC4),
                header_hover: rgba(0xFFFFFF, 0.11),
                header_active: rgba(0xFFFFFF, 0.18),
                toolbar_icon_top: rgb(0x5CCBFF),
                toolbar_icon_bottom: rgb(0x1996F5),
                toolbar_icon_disabled: rgb(0x4D647D),
                badge_bg: rgba(0x38B6FF, 0.14),
                badge_border: rgba(0x38B6FF, 0.34),
                addr_bg: rgb(0x101823),
                addr_bg_hex: 0x101823,
                addr_border: rgb(0x2D4560),
                list_bg: rgb(0x141A22),
                table_header_top: rgb(0x1B232E),
                table_header_bottom: rgb(0x171F2A),
                table_header_border: rgb(0x283546),
                table_header_sep: rgb(0x2A384A),
                table_header_text: rgb(0xA4B5C8),
                row_text: rgb(0xE8EEF5),
                row_text_hex: 0xE8EEF5,
                row_muted: rgb(0x8FA1B6),
                row_hover: rgb(0x1F2D3D),
                row_selected: rgb(0x1D4268),
                row_selected_border: rgb(0x3376B8),
                sidebar_bg: rgb(0x171E27),
                sidebar_border: rgb(0x263242),
                status_bg: rgb(0x181F29),
                status_border: rgb(0x263344),
                status_text: rgb(0x98A9BC),
                folder_top: rgb(0xFCE083),
                folder_bottom: rgb(0xEAB938),
                folder_border: rgb(0xC99626),
                accent: rgb(0x18A0FB),
                accent_hover: rgb(0x0E8CE0),
                accent_soft: rgba(0x18A0FB, 0.16),
                danger: rgb(0xF87171),
                danger_soft: rgba(0xEF4444, 0.18),
                danger_soft_hover: rgba(0xEF4444, 0.28),
                card_bg: rgb(0x1A222D),
                card_section_bg: rgb(0x212B38),
                card_border: rgb(0x2F3F52),
                btn_outline_bg: rgb(0x222D3B),
                btn_outline_hover: rgb(0x2B394A),
                btn_outline_border: rgb(0x384A60),
                switch_off: rgb(0x475569),
                scrollbar_thumb: rgba(0x94A3B8, 0.35),
                scrollbar_thumb_hover: rgba(0x94A3B8, 0.60),
                window_border: rgb(0x344C66),
                close_hover: rgb(0xE81123),
                white: rgb(0xFFFFFF),
            }
        } else {
            Self {
                dark: false,
                header_top: rgb(0xDDF0FF),
                header_bottom: rgb(0xC7E1FA),
                header_text: rgb(0x1F2937),
                header_muted: rgb(0x52677D),
                header_hover: rgba(0xFFFFFF, 0.56),
                header_active: rgba(0xFFFFFF, 0.80),
                toolbar_icon_top: rgb(0x2EC0FF),
                toolbar_icon_bottom: rgb(0x008AE8),
                toolbar_icon_disabled: rgb(0x95BBD9),
                badge_bg: rgba(0xFFFFFF, 0.68),
                badge_border: rgba(0x0096F2, 0.26),
                addr_bg: rgb(0xFFFFFF),
                addr_bg_hex: 0xFFFFFF,
                addr_border: rgb(0xA2C8EC),
                list_bg: rgb(0xFFFFFF),
                table_header_top: rgb(0xF9FCFF),
                table_header_bottom: rgb(0xEFF5FC),
                table_header_border: rgb(0xDCE6F2),
                table_header_sep: rgb(0xDCE4EE),
                table_header_text: rgb(0x475569),
                row_text: rgb(0x1E293B),
                row_text_hex: 0x1E293B,
                row_muted: rgb(0x64748B),
                row_hover: rgb(0xEDF6FF),
                row_selected: rgb(0xD2EBFF),
                row_selected_border: rgb(0x8AC7FA),
                sidebar_bg: rgb(0xF7FAFD),
                sidebar_border: rgb(0xDDE7F2),
                status_bg: rgb(0xF6F8FB),
                status_border: rgb(0xE1E8F0),
                status_text: rgb(0x64748B),
                folder_top: rgb(0xFFE385),
                folder_bottom: rgb(0xF5BE38),
                folder_border: rgb(0xD99E1F),
                accent: rgb(0x0096F2),
                accent_hover: rgb(0x0080D4),
                accent_soft: rgba(0x0096F2, 0.12),
                danger: rgb(0xDC2626),
                danger_soft: rgb(0xFEE2E2),
                danger_soft_hover: rgb(0xFECACA),
                card_bg: rgb(0xFFFFFF),
                card_section_bg: rgb(0xF4F7FB),
                card_border: rgb(0xDCE6F2),
                btn_outline_bg: rgb(0xFFFFFF),
                btn_outline_hover: rgb(0xF0F6FC),
                btn_outline_border: rgb(0xCBD8E6),
                switch_off: rgb(0xCBD5E1),
                scrollbar_thumb: rgba(0x64748B, 0.30),
                scrollbar_thumb_hover: rgba(0x64748B, 0.56),
                window_border: rgb(0x9CBFE3),
                close_hover: rgb(0xE81123),
                white: rgb(0xFFFFFF),
            }
        }
    }

    pub const fn file_icon_color(&self, kind: FileIconKind) -> D2D1_COLOR_F {
        match kind {
            FileIconKind::Archive => rgb(0xF59E0B),
            FileIconKind::Executable => rgb(0x2563EB),
            FileIconKind::Library => rgb(0x6366F1),
            FileIconKind::Image => rgb(0x10B981),
            FileIconKind::Media => rgb(0xEC4899),
            FileIconKind::Pdf => rgb(0xEF4444),
            FileIconKind::Word => rgb(0x2563EB),
            FileIconKind::Excel => rgb(0x16A34A),
            FileIconKind::PowerPoint => rgb(0xEA580C),
            FileIconKind::Code => rgb(0x0EA5E9),
            FileIconKind::Generic => {
                if self.dark {
                    rgb(0x94A3B8)
                } else {
                    rgb(0x7C8DA1)
                }
            }
        }
    }
}

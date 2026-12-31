//! Classic 360-Zip-inspired crisp inline SVG icons, file-type metadata, and Light/Dark palette.

use gpui_kit::component::Icon;
use gpui_kit::*;

/// 360-style sky-blue palette (Light & Dark variants).
#[derive(Clone, Copy)]
pub struct SkinPalette {
    pub header_top: Hsla,
    pub header_bottom: Hsla,
    pub header_text: Hsla,
    pub header_muted: Hsla,
    pub header_hover: Hsla,
    pub header_active: Hsla,
    pub toolbar_icon: Hsla,
    pub toolbar_icon_disabled: Hsla,
    pub addr_bg: Hsla,
    pub addr_border: Hsla,
    pub list_bg: Hsla,
    pub table_header_top: Hsla,
    pub table_header_bottom: Hsla,
    pub table_header_border: Hsla,
    pub table_header_sep: Hsla,
    pub table_header_text: Hsla,
    pub row_text: Hsla,
    pub row_muted: Hsla,
    pub row_hover: Hsla,
    pub row_selected: Hsla,
    pub row_selected_border: Hsla,
    pub sidebar_bg: Hsla,
    pub sidebar_border: Hsla,
    pub status_bg: Hsla,
    pub status_border: Hsla,
    pub status_text: Hsla,
    pub folder_yellow: Hsla,
    pub folder_border: Hsla,
    pub menu_bg: Hsla,
    pub menu_border: Hsla,
    pub menu_hover: Hsla,
    pub accent: Hsla,
    pub window_border: Hsla,
}

impl SkinPalette {
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                header_top: rgb(0x1C2B3D).into(),
                header_bottom: rgb(0x152231).into(),
                header_text: rgb(0xE6EEF8).into(),
                header_muted: rgb(0x98ACC4).into(),
                header_hover: Hsla::from(rgb(0xFFFFFF)).opacity(0.10),
                header_active: Hsla::from(rgb(0xFFFFFF)).opacity(0.16),
                toolbar_icon: rgb(0x38B6FF).into(),
                toolbar_icon_disabled: rgb(0x4D647D).into(),
                addr_bg: rgb(0x101823).into(),
                addr_border: rgb(0x2D4560).into(),
                list_bg: rgb(0x141A22).into(),
                table_header_top: rgb(0x1B232E).into(),
                table_header_bottom: rgb(0x18202A).into(),
                table_header_border: rgb(0x283546).into(),
                table_header_sep: rgb(0x2A384A).into(),
                table_header_text: rgb(0xA4B5C8).into(),
                row_text: rgb(0xE8EEF5).into(),
                row_muted: rgb(0x8FA1B6).into(),
                row_hover: rgb(0x1F2D3D).into(),
                row_selected: rgb(0x1D4268).into(),
                row_selected_border: rgb(0x3376B8).into(),
                sidebar_bg: rgb(0x171E27).into(),
                sidebar_border: rgb(0x263242).into(),
                status_bg: rgb(0x181F29).into(),
                status_border: rgb(0x263344).into(),
                status_text: rgb(0x98A9BC).into(),
                folder_yellow: rgb(0xF3CA52).into(),
                folder_border: rgb(0xC99A2E).into(),
                menu_bg: rgb(0x1C2531).into(),
                menu_border: rgb(0x304156).into(),
                menu_hover: rgb(0x26374B).into(),
                accent: rgb(0x2BA7FF).into(),
                window_border: rgb(0x2E435A).into(),
            }
        } else {
            Self {
                header_top: rgb(0xD9EDFF).into(),
                header_bottom: rgb(0xC4DFF9).into(),
                header_text: rgb(0x222A35).into(),
                header_muted: rgb(0x4F6378).into(),
                header_hover: Hsla::from(rgb(0xFFFFFF)).opacity(0.45),
                header_active: Hsla::from(rgb(0xFFFFFF)).opacity(0.68),
                toolbar_icon: rgb(0x00A6FE).into(),
                toolbar_icon_disabled: rgb(0x95BBD9).into(),
                addr_bg: rgb(0xFFFFFF).into(),
                addr_border: rgb(0xA4CAF0).into(),
                list_bg: rgb(0xFFFFFF).into(),
                table_header_top: rgb(0xF6FAFF).into(),
                table_header_bottom: rgb(0xFFFFFF).into(),
                table_header_border: rgb(0xE1EAF3).into(),
                table_header_sep: rgb(0xE2E8F0).into(),
                table_header_text: rgb(0x4A5568).into(),
                row_text: rgb(0x1F2937).into(),
                row_muted: rgb(0x64748B).into(),
                row_hover: rgb(0xEBF5FF).into(),
                row_selected: rgb(0xCCE8FF).into(),
                row_selected_border: rgb(0x99D1FF).into(),
                sidebar_bg: rgb(0xF7FAFD).into(),
                sidebar_border: rgb(0xDDE7F2).into(),
                status_bg: rgb(0xF5F6FA).into(),
                status_border: rgb(0xE2E7EE).into(),
                status_text: rgb(0x64748B).into(),
                folder_yellow: rgb(0xFAD66B).into(),
                folder_border: rgb(0xE0B234).into(),
                menu_bg: rgb(0xFFFFFF).into(),
                menu_border: rgb(0xCBD8E6).into(),
                menu_hover: rgb(0xE8F3FF).into(),
                accent: rgb(0x0096F2).into(),
                window_border: rgb(0xA8C8E8).into(),
            }
        }
    }
}

/// Solid folder with crisp '+' cutout (360 "添加" style).
const SVG_TOOL_ADD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" fill-rule="evenodd" d="M2 5.5A2.5 2.5 0 0 1 4.5 3h4.17c.66 0 1.3.26 1.77.73L11.7 5H19.5A2.5 2.5 0 0 1 22 7.5v11a2.5 2.5 0 0 1-2.5 2.5h-15A2.5 2.5 0 0 1 2 18.5v-13ZM11 9.5v3H8v2h3v3h2v-3h3v-2h-3v-3h-2Z"/></svg>"#;

/// Solid folder with crisp upward arrow cutout (360 "解压到" style).
const SVG_TOOL_EXTRACT_TO: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" fill-rule="evenodd" d="M2 5.5A2.5 2.5 0 0 1 4.5 3h4.17c.66 0 1.3.26 1.77.73L11.7 5H19.5A2.5 2.5 0 0 1 22 7.5v11a2.5 2.5 0 0 1-2.5 2.5h-15A2.5 2.5 0 0 1 2 18.5v-13ZM12 8.2 7.8 12.6h2.8V17h2.8v-4.4h2.8L12 8.2Z"/></svg>"#;

/// Solid archive box with crisp slot & lightning/tray bar (360 "一键解压" style).
const SVG_TOOL_QUICK_EXTRACT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" fill-rule="evenodd" d="M3 5.5A2.5 2.5 0 0 1 5.5 3h13A2.5 2.5 0 0 1 21 5.5v13a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 18.5v-13ZM5.5 8.5h13v2h-13v-2ZM9 14h6v2H9v-2Z"/></svg>"#;

/// Solid open-archive folder icon ("打开").
const SVG_TOOL_OPEN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M3 6.5A2.5 2.5 0 0 1 5.5 4h3.9c.66 0 1.3.26 1.77.73L12.44 6H18.5A2.5 2.5 0 0 1 21 8.5v1H5.5a2 2 0 0 0-1.92 1.45L2.5 14.8V6.5H3Zm1.5 5H21.2a1.3 1.3 0 0 1 1.25 1.66l-1.56 5.4A2.5 2.5 0 0 1 18.5 20.4H4.8a2 2 0 0 1-1.92-2.55l1.36-4.9A2 2 0 0 1 4.5 11.5Z"/></svg>"#;

/// Solid globe/encoding badge ("编码").
const SVG_TOOL_ENCODING: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" fill-rule="evenodd" d="M12 2.5a9.5 9.5 0 1 0 0 19 9.5 9.5 0 0 0 0-19ZM6.4 10.5h11.2c-.12-1.26-.52-2.4-1.1-3.3A7.5 7.5 0 0 1 19.3 11H16c-.12-1.65-.65-3.15-1.45-4.3A7.6 7.6 0 0 0 12 4.6c-.95 0-1.84.82-2.55 2.1C8.65 7.85 8.12 9.35 8 11H4.7a7.5 7.5 0 0 1 2.8-3.8c-.58.9-.98 2.04-1.1 3.3ZM8 13c.12 1.65.65 3.15 1.45 4.3.71 1.28 1.6 2.1 2.55 2.1.95 0 1.84-.82 2.55-2.1.8-1.15 1.33-2.65 1.45-4.3H8Zm-3.3 0H6.4c.12 1.26.52 2.4 1.1 3.3A7.5 7.5 0 0 1 4.7 13Zm12.9 0h1.7a7.5 7.5 0 0 1-2.8 3.3c.58-.9.98-2.04 1.1-3.3Z"/></svg>"#;

/// Solid hexagon/tools icon (360 "工具 / 设置" style).
const SVG_TOOL_SETTINGS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" fill-rule="evenodd" d="M10.75 2.72a2.5 2.5 0 0 1 2.5 0l6.25 3.6a2.5 2.5 0 0 1 1.25 2.17v7.02a2.5 2.5 0 0 1-1.25 2.17l-6.25 3.6a2.5 2.5 0 0 1-2.5 0l-6.25-3.6a2.5 2.5 0 0 1-1.25-2.17V8.49a2.5 2.5 0 0 1 1.25-2.17l6.25-3.6ZM12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7Z"/></svg>"#;

/// Filled classic Windows/360 yellow folder icon.
const SVG_FOLDER_FILLED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path fill="currentColor" d="M2 4.5A1.5 1.5 0 0 1 3.5 3h4.1c.4 0 .78.16 1.06.44L10 4.8h6.5A1.5 1.5 0 0 1 18 6.3v9.2a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 2 15.5v-11Z"/></svg>"#;

/// Crisp outline overlay for classic yellow folder edge contrast.
const SVG_FOLDER_OUTLINE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path fill="none" stroke="currentColor" stroke-width="1.15" d="M2.6 4.7a1 1 0 0 1 1-1h3.9c.28 0 .55.11.75.31L9.7 5.4h6.7a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1H3.6a1 1 0 0 1-1-1V4.7Z"/></svg>"#;

/// Crisp document page icon for regular files.
const SVG_FILE_DOC: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path fill="currentColor" fill-rule="evenodd" d="M4.5 2A1.5 1.5 0 0 0 3 3.5v13A1.5 1.5 0 0 0 4.5 18h11a1.5 1.5 0 0 0 1.5-1.5V6.62a1.5 1.5 0 0 0-.44-1.06l-3.12-3.12A1.5 1.5 0 0 0 12.38 2H4.5ZM12 3.5V7h3.5L12 3.5Z"/></svg>"#;

pub fn tool_add_icon(color: Hsla) -> Icon {
    Icon::default()
        .data(SVG_TOOL_ADD)
        .size(px(30.))
        .text_color(color)
}

pub fn tool_extract_to_icon(color: Hsla) -> Icon {
    Icon::default()
        .data(SVG_TOOL_EXTRACT_TO)
        .size(px(30.))
        .text_color(color)
}

pub fn tool_quick_extract_icon(color: Hsla) -> Icon {
    Icon::default()
        .data(SVG_TOOL_QUICK_EXTRACT)
        .size(px(30.))
        .text_color(color)
}

pub fn tool_open_icon(color: Hsla) -> Icon {
    Icon::default()
        .data(SVG_TOOL_OPEN)
        .size(px(30.))
        .text_color(color)
}

pub fn tool_encoding_icon(color: Hsla) -> Icon {
    Icon::default()
        .data(SVG_TOOL_ENCODING)
        .size(px(30.))
        .text_color(color)
}

pub fn tool_settings_icon(color: Hsla) -> Icon {
    Icon::default()
        .data(SVG_TOOL_SETTINGS)
        .size(px(30.))
        .text_color(color)
}

/// Classic two-layer yellow folder icon matching 360压缩 / Windows Explorer.
pub fn yellow_folder_icon(pal: &SkinPalette, sz: f32) -> impl IntoElement {
    div()
        .relative()
        .size(px(sz))
        .flex_shrink_0()
        .child(
            Icon::default()
                .data(SVG_FOLDER_FILLED)
                .size(px(sz))
                .text_color(pal.folder_yellow),
        )
        .child(
            div().absolute().inset_0().child(
                Icon::default()
                    .data(SVG_FOLDER_OUTLINE)
                    .size(px(sz))
                    .text_color(pal.folder_border),
            ),
        )
}

/// Compact colorful archive icon for titlebar and address bar (inspired by 360's colored zip box).
pub fn archive_mini_icon() -> impl IntoElement {
    div()
        .size(px(16.))
        .rounded(px(3.))
        .flex_shrink_0()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(0x2B7CD3))
        .bg(rgb(0x1692F5))
        .flex()
        .flex_col()
        .child(div().h(px(5.)).w_full().bg(rgb(0xF59E0B)))
        .child(div().h(px(5.)).w_full().bg(rgb(0x22C55E)))
        .child(div().flex_1().w_full().bg(rgb(0x2563EB)))
}

/// File icon tinted by file extension category.
pub fn file_type_icon(name: &str, dark: bool) -> impl IntoElement {
    let ext = file_extension_lower(name);
    let color: Hsla = match ext.as_str() {
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "zst" | "xz" => rgb(0xF59E0B).into(),
        "exe" | "msi" | "bat" | "cmd" | "ps1" => rgb(0x2563EB).into(),
        "dll" | "sys" | "so" | "dylib" => rgb(0x6366F1).into(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" => rgb(0x10B981).into(),
        "mp4" | "mkv" | "avi" | "mov" | "mp3" | "wav" | "flac" => rgb(0xEC4899).into(),
        "pdf" => rgb(0xEF4444).into(),
        "doc" | "docx" => rgb(0x2563EB).into(),
        "xls" | "xlsx" | "csv" => rgb(0x16A34A).into(),
        "ppt" | "pptx" => rgb(0xEA580C).into(),
        "rs" | "js" | "ts" | "tsx" | "py" | "go" | "c" | "cpp" | "h" | "qml" | "json" | "toml"
        | "yaml" | "yml" | "xml" | "html" | "css" => rgb(0x0EA5E9).into(),
        _ if dark => rgb(0x94A3B8).into(),
        _ => rgb(0x7C8DA1).into(),
    };
    Icon::default()
        .data(SVG_FILE_DOC)
        .size(px(16.))
        .text_color(color)
}

/// Localized Windows/360-style file type column label.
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

fn file_extension_lower(name: &str) -> String {
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

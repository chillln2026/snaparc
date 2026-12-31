pub mod state;
pub mod views;

use crate::views::app_view::SnapArcView;
use gpui_kit::component::{
    TitleBar,
    theme::{Theme, ThemeMode as GpuiThemeMode},
};
use gpui_kit::*;
use snaparc_core::{AppConfig, SurfaceMaterial, ThemeMode};
use snaparc_win::theme_dwm;
use std::path::PathBuf;

/// Map the user's surface material preference to a platform-safe GPUI backdrop.
///
/// On Windows 10 (Build < 22621), `WindowBackgroundAppearance::Blurred` falls back to
/// `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)`, which suffers from
/// severe DWM drag stuttering and paints a 7px gray strip over the invisible resize border.
/// Therefore we use `Opaque` on Windows 10 and hardware `MicaBackdrop` on Windows 11 22H2+.
pub(crate) fn effective_window_background(material: SurfaceMaterial) -> WindowBackgroundAppearance {
    match material {
        SurfaceMaterial::Acrylic if theme_dwm::supports_hardware_backdrop() => {
            WindowBackgroundAppearance::MicaBackdrop
        }
        SurfaceMaterial::Acrylic | SurfaceMaterial::Solid => WindowBackgroundAppearance::Opaque,
    }
}

/// Launch the GPUI + GPUI Kit main browser window.
pub fn run_main_window(initial_archive: Option<PathBuf>, config: AppConfig) {
    let material = config.appearance.material;
    let theme_mode = config.appearance.theme;

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::component::set_locale("zh-CN");

            match theme_mode {
                ThemeMode::System => Theme::sync_system_appearance(None, cx),
                ThemeMode::Light => Theme::change(GpuiThemeMode::Light, None, cx),
                ThemeMode::Dark => Theme::change(GpuiThemeMode::Dark, None, cx),
            }

            let mut win_opts = TitleBar::window_options();
            if let Some(ref mut tb) = win_opts.titlebar {
                tb.title = Some("SnapArc".into());
            }
            win_opts.app_id = Some("SnapArc".into());
            win_opts.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1060.), px(680.)),
                cx,
            )));
            win_opts.window_min_size = Some(size(px(760.), px(500.)));
            win_opts.window_background = effective_window_background(material);

            let archive_arg = initial_archive.clone();
            let cfg_clone = config.clone();

            // `gpui_kit::open_window` wraps the returned view in `Root::new` automatically.
            gpui_kit::open_window(win_opts, cx, move |window, cx| {
                cx.new(|cx| SnapArcView::new(archive_arg, cfg_clone, window, cx))
            })
            .detach_and_log_err(cx);

            cx.activate(true);
        });
}

pub mod state;
pub mod views;

use crate::views::app_view::SnapArcView;
use gpui_kit::component::{
    Root, TitleBar,
    theme::{Theme, ThemeMode as GpuiThemeMode},
};
use gpui_kit::*;
use snaparc_core::{AppConfig, SurfaceMaterial, ThemeMode};
use std::path::PathBuf;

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
            win_opts.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1060.), px(680.)),
                cx,
            )));
            win_opts.window_min_size = Some(size(px(760.), px(500.)));
            win_opts.window_background = match material {
                SurfaceMaterial::Acrylic => WindowBackgroundAppearance::Blurred,
                SurfaceMaterial::Solid => WindowBackgroundAppearance::Opaque,
            };

            let archive_arg = initial_archive.clone();
            let cfg_clone = config.clone();

            gpui_kit::open_window(win_opts, cx, move |window, cx| {
                let view = cx.new(|cx| SnapArcView::new(archive_arg, cfg_clone, window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            })
            .detach_and_log_err(cx);

            cx.activate(true);
        });
}

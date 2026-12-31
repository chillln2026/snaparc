use crate::state::{ActiveModal, ActiveTask};
use crate::views::app_view::SnapArcView;
use gpui_kit::component::{
    ActiveTheme, IconName, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use snaparc_core::{
    ArchiveFormat, CompressionLevel, ConflictPolicy, DoubleClickAction, SmartExtractMode,
    SurfaceMaterial, ThemeMode, format_bytes,
};
use snaparc_win::theme_dwm;

impl SnapArcView {
    pub(crate) fn render_progress_overlay(
        &self,
        task: ActiveTask,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let pct = (task.fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        let fill_ratio = task.fraction.clamp(0.03, 1.0);

        div()
            .id("progress-overlay")
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.35))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .w(px(420.))
                    .p_5()
                    .gap_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(task.title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{pct}%")),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded(px(3.))
                            .bg(theme.secondary)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(fill_ratio))
                                    .rounded(px(3.))
                                    .bg(theme.primary),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(div().flex_1().truncate().child(task.current_item))
                            .child(if task.bytes_total > 0 {
                                format!(
                                    "{} / {}",
                                    format_bytes(task.bytes_done),
                                    format_bytes(task.bytes_total)
                                )
                            } else {
                                format!("{} 个文件", task.files_done)
                            }),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("cancel-task")
                                .danger()
                                .small()
                                .label("取消任务")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(ref t) = this.active_task {
                                        t.cancel.cancel();
                                    }
                                    cx.notify();
                                })),
                        ),
                    ),
            )
    }

    pub(crate) fn render_active_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.active_modal {
            ActiveModal::None => div().into_any_element(),
            ActiveModal::Settings => self.render_settings_modal(cx).into_any_element(),
            ActiveModal::Compress => self.render_compress_modal(cx).into_any_element(),
            ActiveModal::About => self.render_about_modal(cx).into_any_element(),
            ActiveModal::Password {
                archive_path,
                retry,
                ..
            } => self
                .render_password_modal(
                    archive_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("加密压缩包")
                        .to_string(),
                    *retry,
                    cx,
                )
                .into_any_element(),
        }
    }

    fn render_about_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("about-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.active_modal = ActiveModal::None;
                    cx.notify();
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .id("about-modal-card")
                    .w(px(430.))
                    .p_5()
                    .gap_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("关于 SnapArc v{}", env!("CARGO_PKG_VERSION"))),
                            )
                            .child(
                                Button::new("about-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_modal = ActiveModal::None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("极速、低内存、单文件原生 Windows 解压缩工具，支持 ZIP / 7z / TAR / GZ / ZST / RAR5。"),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .p_3()
                            .rounded(px(8.))
                            .bg(theme.secondary.opacity(0.35))
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child("快捷键与常用操作"),
                            )
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child("• 双击文件临时解压并以默认程序预览，双击文件夹进入"),
                            )
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child("• Backspace 返回上级 · ↑/↓ 选择 · Enter 打开 · 右键呼出菜单"),
                            )
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child("• Ctrl / Shift 多选 · Ctrl+A 全选 · Ctrl+O 打开 · Ctrl+F 搜索 · F5 刷新"),
                            )
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child("• 拖入压缩包直接浏览，拖入文件/文件夹新建压缩包"),
                            ),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("about-ok")
                                .primary()
                                .small()
                                .label("知道了")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_modal = ActiveModal::None;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
    }

    fn render_password_modal(
        &self,
        archive_name: String,
        retry: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("pw-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.active_modal = ActiveModal::None;
                    cx.notify();
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .id("pw-modal-card")
                    .w(px(400.))
                    .p_5()
                    .gap_4()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(
                                if retry {
                                    "密码错误，请重试"
                                } else {
                                    "输入压缩包密码"
                                },
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(archive_name),
                            ),
                    )
                    .child(Input::new(&self.password_input).mask_toggle())
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("pw-cancel")
                                    .ghost()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_modal = ActiveModal::None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("pw-ok")
                                    .primary()
                                    .small()
                                    .label("解锁打开")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_password_modal(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_compress_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let cur_fmt = self.compress_state.format;
        let cur_lvl = self.compress_state.level;
        let supports_pw = cur_fmt.capabilities().supports_password;
        let input_count = self.compress_state.inputs.len();
        let preview_names: Vec<String> = self
            .compress_state
            .inputs
            .iter()
            .take(5)
            .map(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("item")
                    .to_string()
            })
            .collect();

        div()
            .id("cmp-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.active_modal = ActiveModal::None;
                    cx.notify();
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .id("cmp-modal-card")
                    .w(px(500.))
                    .p_5()
                    .gap_4()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("新建压缩包"),
                            )
                            .child(
                                Button::new("cmp-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_modal = ActiveModal::None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    // Input files selector
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("cmp-add-files")
                                            .outline()
                                            .small()
                                            .icon(IconName::File)
                                            .label("添加文件")
                                            .on_click(cx.listener(|this, _, _, _| {
                                                this.prompt_add_compress_files();
                                            })),
                                    )
                                    .child(
                                        Button::new("cmp-add-folder")
                                            .outline()
                                            .small()
                                            .icon(IconName::Folder)
                                            .label("添加文件夹")
                                            .on_click(cx.listener(|this, _, _, _| {
                                                this.prompt_add_compress_folder();
                                            })),
                                    )
                                    .when(input_count > 0, |el| {
                                        el.child(
                                            Button::new("cmp-clear")
                                                .ghost()
                                                .small()
                                                .label("清空")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.compress_state.inputs.clear();
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .p_2()
                                    .rounded(px(8.))
                                    .bg(theme.secondary.opacity(0.45))
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(if input_count == 0 {
                                        "尚未添加文件（也可直接拖入主窗口）".to_string()
                                    } else {
                                        format!(
                                            "已选 {input_count} 项: {}",
                                            preview_names.join("、")
                                        )
                                    }),
                            ),
                    )
                    // Format selector
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("压缩格式"),
                            )
                            .child(
                                h_flex().gap_2().flex_wrap().children(
                                    [
                                        ArchiveFormat::Zip,
                                        ArchiveFormat::SevenZ,
                                        ArchiveFormat::TarZst,
                                        ArchiveFormat::TarGz,
                                        ArchiveFormat::Tar,
                                    ]
                                    .into_iter()
                                    .map(|fmt| {
                                        let active = cur_fmt == fmt;
                                        let btn = Button::new(("fmt", fmt as usize))
                                            .small()
                                            .label(fmt.display_name());
                                        let btn =
                                            if active { btn.primary() } else { btn.outline() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.compress_state.format = fmt;
                                            cx.notify();
                                        }))
                                    }),
                                ),
                            ),
                    )
                    // Compression level
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("压缩级别"),
                            )
                            .child(
                                h_flex().gap_2().children(
                                    [
                                        (CompressionLevel::Store, "仅存储"),
                                        (CompressionLevel::Fast, "极速"),
                                        (CompressionLevel::Normal, "标准"),
                                        (CompressionLevel::Maximum, "极限"),
                                    ]
                                    .into_iter()
                                    .map(|(lvl, lbl)| {
                                        let active = cur_lvl == lvl;
                                        let btn =
                                            Button::new(("lvl", lvl as usize)).small().label(lbl);
                                        let btn =
                                            if active { btn.primary() } else { btn.outline() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.compress_state.level = lvl;
                                            cx.notify();
                                        }))
                                    }),
                                ),
                            ),
                    )
                    // Optional encryption for ZIP / 7z
                    .when(supports_pw, |el| {
                        el.child(
                            v_flex()
                                .gap_2()
                                .child(
                                    Switch::new("cmp-use-pw")
                                        .checked(self.compress_state.use_password)
                                        .label("启用 AES-256 加密保护")
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.compress_state.use_password = *checked;
                                            cx.notify();
                                        })),
                                )
                                .when(self.compress_state.use_password, |d| {
                                    d.child(Input::new(&self.compress_pw_input).mask_toggle())
                                }),
                        )
                    })
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("cmp-cancel")
                                    .ghost()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_modal = ActiveModal::None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("cmp-start")
                                    .primary()
                                    .small()
                                    .label("选择保存路径并开始")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_compress_from_modal(cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_settings_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let qe = &self.config.quick_extract;
        let smart_on = qe.smart_mode == SmartExtractMode::Smart;
        let rename_on = qe.conflict_policy == ConflictPolicy::AutoRename;
        let dc = self.config.double_click_action;
        let cur_theme = self.config.appearance.theme;
        let cur_mat = self.config.appearance.material;

        div()
            .id("set-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.active_modal = ActiveModal::None;
                    cx.notify();
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .id("set-modal-card")
                    .w(px(560.))
                    .p_6()
                    .gap_5()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("SnapArc 设置中心"),
                            )
                            .child(
                                Button::new("set-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_modal = ActiveModal::None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    // Section 1: Quick Extract & Post Actions
                    .child(
                        v_flex()
                            .gap_2()
                            .p_3()
                            .rounded(px(10.))
                            .bg(theme.secondary.opacity(0.35))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.muted_foreground)
                                    .child("一键解压与后置动作"),
                            )
                            .child(
                                Switch::new("set-smart")
                                    .checked(smart_on)
                                    .label("智能解压（单顶层目录直出，散落文件自动创建同名文件夹）")
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.config.quick_extract.smart_mode = if *checked {
                                            SmartExtractMode::Smart
                                        } else {
                                            SmartExtractMode::Direct
                                        };
                                        this.persist_config();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Switch::new("set-autorename")
                                    .checked(rename_on)
                                    .label("遇到同名文件或目录自动重命名防覆盖（推荐）")
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.config.quick_extract.conflict_policy = if *checked {
                                            ConflictPolicy::AutoRename
                                        } else {
                                            ConflictPolicy::Ask
                                        };
                                        this.persist_config();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Switch::new("set-open-after")
                                    .checked(qe.open_folder_after)
                                    .label("解压完成后自动打开目标文件夹")
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.config.quick_extract.open_folder_after = *checked;
                                        this.persist_config();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Switch::new("set-trash-after")
                                    .checked(qe.move_archive_to_trash)
                                    .label("解压成功后将原压缩包（含分卷）移入回收站")
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.config.quick_extract.move_archive_to_trash = *checked;
                                        this.persist_config();
                                        cx.notify();
                                    })),
                            ),
                    )
                    // Section 2: Win10 Shell Integration
                    .child(
                        v_flex()
                            .gap_3()
                            .p_3()
                            .rounded(px(10.))
                            .bg(theme.secondary.opacity(0.35))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.muted_foreground)
                                    .child("Windows 10 原生系统集成（HKCU 免管理员权限）"),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(div().text_sm().child("双击压缩包默认行为"))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .child({
                                                let b = Button::new("dc-preview")
                                                    .small()
                                                    .label("打开预览");
                                                let b = if dc == DoubleClickAction::OpenPreview {
                                                    b.primary()
                                                } else {
                                                    b.outline()
                                                };
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    this.set_double_click_action(
                                                        DoubleClickAction::OpenPreview,
                                                        cx,
                                                    );
                                                }))
                                            })
                                            .child({
                                                let b = Button::new("dc-quick")
                                                    .small()
                                                    .label("直接一键解压");
                                                let b = if dc == DoubleClickAction::QuickExtract {
                                                    b.primary()
                                                } else {
                                                    b.outline()
                                                };
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    this.set_double_click_action(
                                                        DoubleClickAction::QuickExtract,
                                                        cx,
                                                    );
                                                }))
                                            }),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child({
                                        let b = Button::new("btn-reg-menu").small().label(
                                            if self.context_menu_registered {
                                                "卸载 Win10 一级右键菜单"
                                            } else {
                                                "注册 Win10 一级置顶「一键解压」"
                                            },
                                        );
                                        let b = if self.context_menu_registered {
                                            b.danger()
                                        } else {
                                            b.primary()
                                        };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_context_menu(cx);
                                        }))
                                    })
                                    .child({
                                        let b = Button::new("btn-reg-assoc").small().label(
                                            if self.file_assoc_registered {
                                                "取消压缩格式关联"
                                            } else {
                                                "关联常见压缩格式"
                                            },
                                        );
                                        let b = if self.file_assoc_registered {
                                            b.outline()
                                        } else {
                                            b.primary()
                                        };
                                        b.on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_file_associations(cx);
                                        }))
                                    }),
                            ),
                    )
                    // Section 3: Appearance
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .p_3()
                            .rounded(px(10.))
                            .bg(theme.secondary.opacity(0.35))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().text_xs().child("深浅色："))
                                    .children(
                                        [
                                            (ThemeMode::System, "跟随系统"),
                                            (ThemeMode::Light, "浅色"),
                                            (ThemeMode::Dark, "深色"),
                                        ]
                                        .into_iter()
                                        .map(|(m, lbl)| {
                                            let b =
                                                Button::new(("th", m as usize)).xsmall().label(lbl);
                                            let b = if cur_theme == m {
                                                b.primary()
                                            } else {
                                                b.outline()
                                            };
                                            b.on_click(cx.listener(move |this, _, window, cx| {
                                                this.config.appearance.theme = m;
                                                this.apply_theme(window, cx);
                                                this.persist_config();
                                                cx.notify();
                                            }))
                                        }),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().text_xs().child(
                                        if theme_dwm::supports_hardware_backdrop() {
                                            "窗口材质："
                                        } else {
                                            "材质（Win10 强制纯色防卡顿）："
                                        },
                                    ))
                                    .children(
                                        [
                                            (SurfaceMaterial::Solid, "纯色"),
                                            (SurfaceMaterial::Acrylic, "云母/半透明"),
                                        ]
                                        .into_iter()
                                        .map(|(mat, lbl)| {
                                            let b = Button::new(("mat", mat as usize))
                                                .xsmall()
                                                .label(lbl);
                                            let b = if cur_mat == mat {
                                                b.primary()
                                            } else {
                                                b.outline()
                                            };
                                            b.on_click(cx.listener(move |this, _, window, cx| {
                                                this.config.appearance.material = mat;
                                                this.apply_material(window);
                                                this.persist_config();
                                                cx.notify();
                                            }))
                                        }),
                                    ),
                            ),
                    ),
            )
    }
}

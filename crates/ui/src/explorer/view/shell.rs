//! 从 `explorer::mod` 机械切出的视图/处理代码，行为不变。
use super::super::*;

impl ExplorerView {
    pub(in crate::explorer) fn is_this_pc(&self) -> bool {
        matches!(self.core.folder_kind(), FolderKind::ThisPc)
    }
    /// 当前是不是「图库」聚合页。
    pub(in crate::explorer) fn is_gallery(&self) -> bool {
        matches!(self.core.folder_kind(), FolderKind::Gallery)
    }
    /// 当前目录有没有可打开的父目录（盘根没有；UNC 服务器根按语义回「此电脑」）。
    pub(in crate::explorer) fn can_go_up(&self) -> bool {
        self.current_path().is_some_and(|path| {
            path.parent().is_some()
                // WSL 发行版对 `Path` 来说是 UNC 根（`parent()` 为 None），上一级是 Linux 根。
                || (cabin_core::breadcrumb::is_wsl_path(&path)
                    && !cabin_core::breadcrumb::is_wsl_root(&path))
                || cabin_shell_win::unc_server_root(&path.to_string_lossy()).is_some()
        })
    }
    /// 读取失败的列表区：错误文案 +「重试 / 打开父目录」。
    ///
    /// 只给能真的执行的动作：盘根没有父目录时「打开父目录」置灰，避免点了没反应。
    pub(in crate::explorer) fn error_state(&self, context: &mut ViewContext<Self>, message: &str) -> View {
        let tokens = self.theme.tokens;
        let retry = context.callback(|_: ()| Msg::Refresh);
        let up = context.callback(|_: ()| Msg::GoUp);
        error_state(message, self.can_go_up(), retry, up, &tokens)
    }

    /// 文件区各布局共享占位内容，切视图时沿用同一个加载或搜索状态。
    pub(super) fn listing_placeholder(&self, context: &mut ViewContext<Self>) -> Option<View> {
        let content = self.placeholder_content(context)?;
        if !self.core.is_network() {
            return Some(content);
        }
        // 占位时没有列表或平铺容器接收右键。覆盖整个表体，列头和错误页按钮保留各自的操作。
        let sender = context.sender();
        Some(Border::new()
            .background(color(self.theme.tokens.palette.list))
            .on_pointer_pressed(Callback::new(move |info: PointerEventInfo| {
                if info.is_right_button_pressed {
                    let _ = sender.send(Msg::ListBackgroundPressed {
                        window_x: info.window_x, window_y: info.window_y, x: info.x, y: info.y,
                        right: true, left: false, modifiers: info.modifiers,
                    });
                }
            }))
            .content(content)
            .into())
    }

    fn placeholder_content(&self, context: &mut ViewContext<Self>) -> Option<View> {
        let tokens = self.theme.tokens;
        let empty = self.core.is_empty();
        if self.loading && empty {
            return Some(empty_state("正在读取…", &tokens));
        }
        if let Some(error) = &self.error {
            return Some(self.error_state(context, error));
        }
        empty.then(|| {
            if self.core.is_searching() {
                if self.search.as_ref().is_some_and(|state| state.running) {
                    return empty_state("正在搜索…", &tokens);
                }
                // SRCH-4：搜索条件只在本次会话里有效（`restore_searches` 默认关），
                // 空态不把这件事说出来，用户回到旧标签时只会以为"上次的结果丢了"。
                let notes = ["搜索条件只在本次会话内保留：重新打开窗口后需要再搜一次，不是结果丢了。"];
                return empty_state_notes("没有匹配的项目", &notes, &tokens);
            }
            let message = if self.is_gallery() {
                if self.gallery_selected.is_some() {
                    "这个集锦里还没有照片或视频"
                } else {
                    "图库里还没有照片或视频"
                }
            } else if self.core.is_network() {
                "未发现网络设备"
            } else {
                "此文件夹为空"
            };
            empty_state(message, &tokens)
        })
    }

    // —— 渲染 ——
    pub(in crate::explorer) fn body(&self, context: &mut ViewContext<Self>, row: i32) -> View {
        let widths = self.body_pane_widths();
        let nav_visible = self.pane_divider_visible(PaneDivider::Navigation);
        let side_visible = self.pane_divider_visible(PaneDivider::Side);
        let columns = [
            GridLength::Pixel(widths.navigation),
            GridLength::Pixel(widths.nav_divider),
            GridLength::STAR,
            GridLength::Pixel(widths.side_divider),
            GridLength::Pixel(widths.side),
        ];
        let files = Border::new()
            .grid_column(2)
            .max_width(widths.files)
            .content(self.files_area(context));
        // 等待拖放的数据包时目录可能正好加载完成。监听留在外层，切换占位和列表
        // 不会撤下已接收的 Drop。目录行仍用自己的落点优先处理。
        // 图库没有可写入的落点：不接受外部拖入（原生图库也不把拖入当成导入）。
        let drop_location = self.core.active_location().filter(|location| {
            self.error.is_none()
                && !self.is_gallery()
                && (location.as_path().is_some()
                    || (!self.is_this_pc() && !self.is_home() && !self.core.is_empty()))
        });
        let files = if let Some(location) = drop_location.as_deref() {
            files.drop_policy(drop_policy(location.as_path()))
        } else {
            files
        };
        let sender = context.sender();
        let files = files.on_drop(Callback::new(move |data| {
            // 数据包读完前即使切到了其他标签，操作仍指向松手时的目录。
            if let Some(location) = drop_location.as_deref() {
                let _ = sender.send(Msg::FilesDropped { target: Some(location.clone()), data });
            }
        }));
        let files = self.focus_area.track(files, FocusRegion::Files);
        // 隐藏窗格时卸载对应控件，键盘焦点不会落进零宽列。文件区和分隔线的键保持稳定，
        // 另一边开关变化时也能保留滚动状态和指针捕获。
        let mut children = Vec::new();
        if nav_visible {
            children.push(keyed("navigation", self.navigation_pane(context, 0, widths.navigation)));
            children.push(keyed("navigation-divider", self.pane_divider(context, PaneDivider::Navigation, 1)));
        } else if self.nav_collapsed_by_drag {
            children.push(keyed("restore-navigation", self.restore_pane_button(
                context, PaneDivider::Navigation, 1, "展开导航窗格", IconRef::Forward,
            )));
        }
        children.push(keyed("files", files));
        if side_visible {
            children.push(keyed("side-divider", self.pane_divider(context, PaneDivider::Side, 3)));
        } else if let Some(pane) = self.side_collapsed_by_drag {
            let label = match pane {
                RightPane::Preview => "展开预览窗格",
                RightPane::Details => "展开详细信息窗格",
            };
            children.push(keyed("restore-side", self.restore_pane_button(
                context, PaneDivider::Side, 3, label, IconRef::Back,
            )));
        }
        if self.preview.visible {
            children.push(keyed("preview", self.preview_pane(context, 4)));
        } else if self.core.settings.details_pane {
            children.push(keyed("details", self.details_pane(context, 4)));
        }
        Grid::new()
            .grid_row(row)
            .columns(columns)
            .keyed_children(children)
            .into()
    }

    /// 文件区：列表本体。
    fn files_area(&self, context: &mut ViewContext<Self>) -> View {
        self.list_content(context, 0)
    }

    fn pane_divider(&self, context: &ViewContext<Self>, divider: PaneDivider, column: i32) -> Border {
        let tokens = self.theme.tokens;
        let active = self.pane_drag.is_some_and(|drag| drag.divider == divider);
        let start = context.sender();
        let moved = context.sender();
        Border::new()
            .grid_column(column)
            .background(color(tokens.palette.list))
            .capture_pointer_on_press(true)
            .horizontal_resize_cursor(true)
            .on_pointer_pressed(Callback::new(move |info: PointerEventInfo| {
                if info.capture_succeeded == Some(true) && info.is_left_button_pressed {
                    let _ = start.send(Msg::PaneResizeStart {
                        divider,
                        pointer_id: info.pointer_id,
                        window_x: info.window_x,
                    });
                }
            }))
            .on_pointer_moved(Callback::new(move |info: PointerEventInfo| {
                // 按下时确认捕获，更新端再核对分隔线和指针 ID。不需要在每个移动事件上重复确认。
                if info.is_left_button_pressed {
                    let _ = moved.send(Msg::PaneResizeMove {
                        divider,
                        pointer_id: info.pointer_id,
                        window_x: info.window_x,
                    });
                }
            }))
            .on_pointer_released(context.callback(move |info: PointerEventInfo| Msg::PaneResizeEnd {
                divider,
                pointer_id: Some(info.pointer_id),
                canceled: false,
            }))
            .on_pointer_capture_lost(context.callback(move |()| Msg::PaneResizeEnd {
                divider,
                pointer_id: None,
                canceled: false,
            }))
            .on_pointer_canceled(context.callback(move |()| Msg::PaneResizeEnd {
                divider,
                pointer_id: None,
                canceled: true,
            }))
            .content(
                Border::new()
                    .width(tokens.hairline_width)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .background(color(if active { tokens.palette.accent } else { tokens.palette.divider })),
            )
    }

    fn restore_pane_button(
        &self,
        context: &ViewContext<Self>,
        divider: PaneDivider,
        column: i32,
        label: &str,
        icon: IconRef,
    ) -> View {
        let tokens = self.theme.tokens;
        Button::new()
            .grid_column(column)
            .min_width(0.0)
            .min_height(0.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .horizontal_content_alignment(HorizontalAlignment::Center)
            .vertical_content_alignment(VerticalAlignment::Center)
            .resource_overrides(quiet_button_overrides(&tokens))
            .automation_name(label)
            .on_click(context.callback(move |()| Msg::RestoreCollapsedPane(divider)))
            .content(
                FontIcon::new()
                    .glyph(self.theme.glyph(icon).to_string())
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary)),
            )
            .tooltip(label)
    }
}

pub(in crate::explorer) fn state_panel(content: View, tokens: &cabin_ui_kit::Tokens) -> View {
    Border::new()
        .background(color(tokens.palette.list))
        // 顶部对齐而不是垂直居中：原生空态文字在列表顶部（build-plan §1.9）。
        // 不自带 `vertical_alignment`：`Border` 要铺满列表区，文字靠内层贴顶。
        .padding(Thickness::new(
            tokens.list_inset,
            tokens.empty_state_top,
            tokens.list_inset,
            0.0,
        ))
        .content(content)
        .into()
}

pub(in crate::explorer) fn state_message(message: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    // 空态文案是调用点传进来的中文原文，翻译放在这里，调用点不必逐条包。
    let message = tr(message);
    TextBlock::new()
        .text(message)
        .font_size(tokens.font_size_ui)
        .foreground(color(tokens.palette.placeholder))
        .text_alignment(TextAlignment::Center)
        .horizontal_alignment(HorizontalAlignment::Center)
        .into()
}

pub(in crate::explorer) fn empty_state(message: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    state_panel(state_message(message, tokens), tokens)
}

/// 空态 + 若干行说明。说明比主文案更轻（次要色、小一号），用来讲"为什么空"。
pub(in crate::explorer) fn empty_state_notes(
    message: &str,
    notes: &[&str],
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let mut blocks: Vec<View> = vec![state_message(message, tokens)];
    for note in notes {
        blocks.push(
            TextBlock::new()
                .text(tr(note))
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .text_alignment(TextAlignment::Center)
                .horizontal_alignment(HorizontalAlignment::Center)
                .text_wrapping(TextWrapping::Wrap)
                .into(),
        );
    }
    state_panel(
        StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .children(blocks)
            .into(),
        tokens,
    )
}

/// 读取失败：文案 +「重试 / 打开父目录」。
///
/// 这两个动作都是用户当下能做的恢复手段；只显示错误字符串会让列表区变成死胡同。
pub(in crate::explorer) fn error_state(
    message: &str,
    can_go_up: bool,
    retry: Callback<()>,
    up: Callback<()>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    state_panel(
        StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .children((
                state_message(message, tokens),
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(tokens.icon_gap)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .children((
                        state_button("重试", true, retry, tokens),
                        state_button("打开父目录", can_go_up, up, tokens),
                    )),
            ))
            .into(),
        tokens,
    )
}

/// 空态和详情窗格共用的紧凑文字按钮。
pub(in crate::explorer) fn state_button(
    label: &str,
    enabled: bool,
    on_click: Callback<()>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    // 紧凑按钮的模板会裁掉中文字形。文字独立参与布局，上层原生按钮只管点击和键盘焦点。
    let transparent = Color::transparent();
    let button = Button::new()
        .is_enabled(enabled)
        .on_click(on_click)
        .automation_name(tr(label))
        .resource_overrides(
            quiet_button_overrides(tokens)
                .set("ButtonBackgroundPointerOver", transparent)
                .set("ButtonBackgroundPressed", transparent),
        )
        .min_width(0.0)
        .min_height(0.0)
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .vertical_alignment(VerticalAlignment::Stretch);
    Grid::new()
        .min_height(tokens.state_button_height)
        .children((
            TextBlock::new()
                .text(tr(label))
                .font_family(tokens.font_ui)
                .font_size(tokens.font_size_secondary)
                .foreground(color(if enabled {
                    tokens.palette.text_primary
                } else {
                    tokens.palette.text_disabled
                }))
                .padding(Thickness::xy(tokens.icon_gap * 2.0, tokens.icon_gap / 2.0))
                .text_wrapping(TextWrapping::Wrap)
                .text_alignment(TextAlignment::Center)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center),
            button,
        ))
        .into()
}

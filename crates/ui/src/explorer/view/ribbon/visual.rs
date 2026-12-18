use super::*;

/// Ribbon 按钮档位。原生 Win10 在同一个分组里混用这三档。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum RibbonButtonKind {
    /// 图标 32 + 两行标签，用于每个分组的第一个命令。
    Large,
    /// 图标 32 + 单行标签，用于「移动到 / 删除 / 属性」这类。
    Medium,
    /// 16px 图标在左、文字在右，一行 22px，最多三行。
    Small,
}

/// Ribbon 小按钮的悬停 / 按下状态。
///
/// `Button` 自带 Fluent 的悬停视觉，但自绘小按钮没有；状态由视图主结构持有，
/// 渲染时按按钮标签查一次。
pub(in crate::explorer) struct RibbonVisual<'a> {
    pub(super) hovered: bool,
    pub(super) pressed: bool,
    /// 开关类命令当前处于打开状态（查看页的显示 / 隐藏项）。
    pub(super) active: bool,
    pub(super) command: Option<QatCommand>,
    pub(super) sender: &'a LocalSender<Msg>,
}

impl ExplorerView {
    /// 常驻和上下文按钮按同一个悬停键计算外观。
    pub(in crate::explorer::view) fn ribbon_visual<'a>(
        &self,
        label: &str,
        active: bool,
        sender: &'a LocalSender<Msg>,
    ) -> RibbonVisual<'a> {
        RibbonVisual {
            hovered: self.ribbon_hover.as_deref() == Some(label),
            pressed: self.ribbon_pressed.as_deref() == Some(label),
            active,
            command: None,
            sender,
        }
    }
}

/// 功能区按钮按内容测量，保留固定高度与一致的最小宽度。
///
/// 参数与原生按钮模板的字段一一对应；再拆结构体只会让 31 个调用点更难读。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn ribbon_button(
    label: &str,
    icon: RibbonIcon,
    enabled: bool,
    dropdown: bool,
    kind: RibbonButtonKind,
    visual: RibbonVisual<'_>,
    on_click: Callback<()>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    // 展示、无障碍名称与宽度测量都用译文；悬停 / 按下状态仍按**原文**做键，
    // 否则切语言时 `ribbon_hover` 里存的上一个标签会和新标签对不上。
    let shown = tr(label);
    let content = ribbon_button_content(shown, icon, enabled, dropdown, kind, tokens);

    match kind {
        RibbonButtonKind::Small => {
            // 小按钮不用 `Button`：0.108 的 Button 模板会把 22px 高按钮里的
            // 16px 图标裁成一条横切片。自绘 `Border` 交给 0.108 的正常布局。
            // 代价是没有 Fluent 的悬停/按下视觉，得自己按状态换底色。
            let background = if enabled && visual.pressed {
                tokens.palette.row_selected
            } else if enabled && visual.hovered {
                tokens.palette.row_hover
            } else if enabled && visual.active {
                tokens.palette.row_selected
            } else {
                cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
            };
            let hover_key = label.to_string();
            let on_enter = visual.sender.callback({
                let key = hover_key.clone();
                move |_info: PointerEventInfo| Msg::RibbonHover {
                    key: key.clone(),
                    inside: true,
                }
            });
            let click = PointerClick::default();
            let on_exit = {
                let key = hover_key.clone();
                let sender = visual.sender.clone();
                let click = click.clone();
                move |_: PointerEventInfo| {
                    click.cancel();
                    let _ = sender.send(Msg::RibbonHover {
                        key: key.clone(),
                        inside: false,
                    });
                }
            };
            let command = visual.command;
            let release_sender = visual.sender.clone();
            let release_click = click.clone();
            let released = move |info: PointerEventInfo| {
                let _ = release_sender.send(Msg::RibbonPressed(None));
                if let (Some(PointerButton::Right), Some(command)) =
                    (release_click.release(info), command)
                {
                    let _ = release_sender.send(Msg::RibbonContext(Some(command)));
                }
            };
            let press_sender = visual.sender.clone();
            let press_click = click.clone();
            let press = move |info: PointerEventInfo| {
                if press_click.press(info) == Some(PointerButton::Left) && enabled {
                    let _ = press_sender.send(Msg::RibbonPressed(Some(hover_key.clone())));
                    on_click.call(());
                }
            };
            let border = Border::new()
                .min_width(ribbon_small_width(shown, dropdown, tokens))
                .height(tokens.ribbon_small_height)
                // 自绘按钮没有可读文本，名称与按钮标签一致。
                .automation_name(shown)
                // 默认 Stretch 会把自动宽度拉满整列（开关态的浅底会横贯全列）；
                // 左对齐既保住内容宽度，也让同列各行的图标落在同一条竖线上。
                .horizontal_alignment(HorizontalAlignment::Left)
                .background(color(background))
                // 「当前视图」这类开关：打开时加 1px 方框，与原生布局组一致。
                .border_brush(color(if enabled && visual.active {
                    tokens.palette.row_selected_border
                } else {
                    cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
                }))
                .border_thickness(Thickness::uniform(tokens.hairline_width))
                .on_pointer_pressed(press)
                .on_pointer_entered(on_enter)
                .on_pointer_exited(on_exit)
                .on_pointer_released(released)
                .content(content);
            cancel_pointer_click(border, click).into()
        }
        RibbonButtonKind::Large | RibbonButtonKind::Medium => {
            let min_width = if kind == RibbonButtonKind::Large {
                tokens.ribbon_button_width
            } else {
                tokens.ribbon_medium_width
            };
            // 不设固定 Width：Button 模板仍有自己的左右内边距，固定宽会把内边距
            // 之外的文字直接裁掉（英文 Copy 只剩 Co）。让模板按换行后的文字实测撑开，
            // 最小宽仍由档位 token 保底。
            let button = Button::new()
                .is_enabled(enabled)
                .automation_name(shown)
                .on_click(on_click)
                .resource_overrides(quiet_button_overrides(tokens))
                .min_width(min_width)
                .min_height(0.0)
                .content(content);
            let view: View = button
                .height(tokens.ribbon_button_height)
                .horizontal_content_alignment(HorizontalAlignment::Center)
                .vertical_content_alignment(VerticalAlignment::Top)
                .into();
            // 开关类按钮（导航窗格 / 预览窗格）：打开时垫浅底 + 1px 框，
            // 与原生"按下"的观感一致；`Button` 自己的悬停态由 Fluent 模板负责。
            if visual.command.is_none() && !visual.active {
                return view;
            }
            // 灰色命令的 Button 不响应命中测试，外层仍需允许右键添加到工具栏。
            let mut border = Border::new()
                .background(Color::transparent())
                .content(view);
            if visual.active {
                border = border
                    .background(color(tokens.palette.row_selected))
                    .border_brush(color(tokens.palette.row_selected_border))
                    .border_thickness(Thickness::uniform(tokens.hairline_width));
            }
            if let Some(command) = visual.command {
                let sender = visual.sender.clone();
                border = with_pointer_click(border, move |button| {
                    if button == PointerButton::Right {
                        let _ = sender.send(Msg::RibbonContext(Some(command)));
                    }
                });
            }
            border.into()
        }
    }
}

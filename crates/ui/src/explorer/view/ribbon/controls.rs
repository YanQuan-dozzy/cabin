use super::*;

/// 哪些命令的下拉按钮必须用拆分按钮布局（主体 / 箭头分区命中，且不套 `Button` 模板内边距）。
///
/// 「组织」组的移动到 / 复制到即便主体与箭头打开同一张位置菜单，也要与删除 / 重命名 / 更多
/// 走同一个 `Border` 容器，图标、标签和箭头才能落在同一条水平线上。
pub(super) fn ribbon_splits_dropdown(command: QatCommand) -> bool {
    matches!(
        command,
        QatCommand::NavPane
            | QatCommand::MoveTo
            | QatCommand::CopyTo
            | QatCommand::Delete
            | QatCommand::Rename
    )
}

/// 拆分按钮（大 / 中按钮带下拉箭头）箭头区上沿。
///
/// 布局是「图标 + 单行标签 + 箭头」三行；图标与标签之下整条都算箭头命中区，
/// 和原生一样点在文字下方也能展开下拉。`tokens` 已按 DPI / 字号缩放。
pub(super) fn ribbon_split_arrow_top(tokens: &cabin_ui_kit::Tokens) -> f64 {
    tokens.ribbon_icon_size + tokens.ribbon_label_size * 1.4
}

pub(super) fn ribbon_split_hits_arrow(y: f64, arrow_top: f64) -> bool {
    y >= arrow_top
}

/// 带下拉箭头的拆分按钮：主体执行主命令，标签下方（箭头区）展开菜单。
///
/// 不用 `Button`：0.108 的点击回调拿不到按下位置，分不清主体和箭头；
/// 这里直接按指针坐标分区，悬停 / 激活底色沿用 `RibbonVisual` 的状态。
#[allow(clippy::too_many_arguments)]
pub(super) fn ribbon_split_button(
    label: &str,
    icon: RibbonIcon,
    enabled: bool,
    kind: RibbonButtonKind,
    visual: RibbonVisual<'_>,
    on_click: Callback<()>,
    on_arrow: Callback<()>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let shown = tr(label);
    let content = ribbon_button_content(shown, icon, enabled, true, kind, tokens);
    let min_width = if kind == RibbonButtonKind::Large {
        tokens.ribbon_button_width
    } else {
        tokens.ribbon_medium_width
    };
    let background = if visual.active || (enabled && visual.pressed) {
        color(tokens.palette.row_selected)
    } else if enabled && visual.hovered {
        color(tokens.palette.row_hover)
    } else {
        Color::transparent()
    };
    let border_brush = if visual.active {
        color(tokens.palette.row_selected_border)
    } else {
        Color::transparent()
    };
    let arrow_top = ribbon_split_arrow_top(tokens);
    let hover_key = label.to_string();
    let sender = visual.sender.clone();
    let command = visual.command;
    // 按下时不发消息：每条消息都会整树重建并换掉本闭包，按下态就丢了；
    // 只记指针与区域，松开时再分派，箭头 / 主体各走各的回调。
    let pressed: Rc<Cell<Option<(u32, PointerButton, bool)>>> = Rc::new(Cell::new(None));

    let enter_key = hover_key.clone();
    let on_enter = sender.callback(move |_: PointerEventInfo| Msg::RibbonHover {
        key: enter_key.clone(),
        inside: true,
    });
    let press_state = pressed.clone();
    let on_press = move |info: PointerEventInfo| {
        let button = if info.is_right_button_pressed {
            Some(PointerButton::Right)
        } else if info.is_left_button_pressed {
            Some(PointerButton::Left)
        } else {
            None
        };
        if let Some(button) = button {
            press_state.set(Some((
                info.pointer_id,
                button,
                ribbon_split_hits_arrow(info.y, arrow_top),
            )));
        }
    };
    let release_state = pressed.clone();
    let release_sender = sender.clone();
    let on_release = move |info: PointerEventInfo| {
        let Some((pointer, button, arrow)) = release_state.get() else {
            return;
        };
        if pointer != info.pointer_id {
            return;
        }
        let still_down = match button {
            PointerButton::Left => info.is_left_button_pressed,
            PointerButton::Right => info.is_right_button_pressed,
        };
        if still_down {
            return;
        }
        release_state.set(None);
        if button == PointerButton::Right {
            if let Some(command) = command {
                let _ = release_sender.send(Msg::RibbonContext(Some(command)));
            }
            return;
        }
        if !enabled {
            return;
        }
        if arrow {
            on_arrow.call(());
        } else {
            on_click.call(());
        }
    };
    let exit_state = pressed.clone();
    let exit_sender = sender.clone();
    let exit_key = hover_key.clone();
    let on_exit = move |_: PointerEventInfo| {
        exit_state.set(None);
        let _ = exit_sender.send(Msg::RibbonHover {
            key: exit_key.clone(),
            inside: false,
        });
    };
    let lost_state = pressed.clone();
    let lost_sender = sender.clone();
    let lost_key = hover_key.clone();
    let on_capture_lost = move || {
        lost_state.set(None);
        let _ = lost_sender.send(Msg::RibbonHover {
            key: lost_key.clone(),
            inside: false,
        });
    };
    let cancel_state = pressed;
    let cancel_sender = sender;
    let cancel_key = hover_key;
    let on_canceled = move || {
        cancel_state.set(None);
        let _ = cancel_sender.send(Msg::RibbonHover {
            key: cancel_key.clone(),
            inside: false,
        });
    };

    Border::new()
        .min_width(min_width)
        .height(tokens.ribbon_button_height)
        .horizontal_alignment(HorizontalAlignment::Left)
        .automation_name(shown)
        .background(background)
        .border_brush(border_brush)
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .on_pointer_entered(on_enter)
        .on_pointer_exited(on_exit)
        .on_pointer_pressed(on_press)
        .on_pointer_released(on_release)
        .on_pointer_capture_lost(on_capture_lost)
        .on_pointer_canceled(on_canceled)
        .content(content)
        .into()
}

pub(super) fn ribbon_button_content(
    label: &str,
    icon: RibbonIcon,
    enabled: bool,
    dropdown: bool,
    kind: RibbonButtonKind,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let text_color = color(if enabled {
        tokens.palette.text_primary
    } else {
        tokens.palette.text_disabled
    });
    let icon_color = color(if enabled {
        tokens.palette.text_secondary
    } else {
        tokens.palette.text_disabled
    });

    let caret_size = tokens.font_size_secondary * 0.67;
    let small_gap = tokens.icon_gap / 1.5;

    let caret = || -> View {
        FontIcon::new()
            .glyph(cabin_ui_kit::glyph(IconRef::ChevronDown).mdl2.to_string())
            .font_size(caret_size)
            .foreground(icon_color)
            .horizontal_alignment(HorizontalAlignment::Center)
            .vertical_alignment(VerticalAlignment::Center)
            .into()
    };

    match kind {
        RibbonButtonKind::Large | RibbonButtonKind::Medium => {
            let display_label = ribbon_label_display(label, kind, tokens);
            let mut children: Vec<View> = vec![
                ribbon_icon(icon, enabled, tokens.ribbon_icon_size, tokens),
                TextBlock::new()
                    .text(display_label)
                    .font_size(tokens.ribbon_label_size)
                    .foreground(text_color)
                    .text_alignment(TextAlignment::Center)
                    .into(),
            ];
            if dropdown {
                // 原生的下拉大 / 中按钮在标签下方都有一个可点的下拉箭头区
                // （导航窗格、删除、重命名、属性）。
                children.push(caret());
            }
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap / 3.0)
                .margin(Thickness::xy(tokens.icon_gap / 2.0, 0.0))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Top)
                .children(children)
                .into()
        }
        RibbonButtonKind::Small => {
            // 字体图标与画布图标用同宽的格子，长标签按实际字形测量。
            let mut columns = vec![GridLength::Pixel(tokens.font_size_icon), GridLength::Auto];
            let mut row = vec![
                Border::new()
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(ribbon_icon(icon, enabled, tokens.font_size_icon, tokens))
                    .into(),
                TextBlock::new()
                    .grid_column(1)
                    .text(label)
                    .font_size(tokens.ribbon_label_size)
                    .text_wrapping(TextWrapping::NoWrap)
                    .foreground(text_color)
                    .vertical_alignment(VerticalAlignment::Center)
                    .into(),
            ];
            if dropdown {
                columns.push(GridLength::Pixel(caret_size + tokens.hairline_width));
                row.push(Border::new().grid_column(2).content(caret()).into());
            }
            Grid::new()
                .columns(columns)
                .column_spacing(small_gap)
                .margin(Thickness::xy(tokens.icon_gap, 0.0))
                .vertical_alignment(VerticalAlignment::Center)
                .children(row)
                .into()
        }
    }
}

pub(super) fn is_english_ui() -> bool {
    cabin_core::i18n::lang().is_english()
}

/// 英文长标签按空格拆两行：在不拆单词的前提下取两行较均衡的断点。
///
/// 只有一行超出该档按钮的常规宽度时才拆；单词本身过长或没有空格时保持原样，
/// 交给按钮按实际宽度撑开，避免拆出半个词。
pub(super) fn wrap_english_ribbon_label(
    label: &str,
    kind: RibbonButtonKind,
    tokens: &cabin_ui_kit::Tokens,
) -> String {
    let limit = match kind {
        RibbonButtonKind::Large => tokens.ribbon_button_width,
        RibbonButtonKind::Medium => tokens.ribbon_medium_width,
        RibbonButtonKind::Small => return label.to_owned(),
    };
    let words: Vec<&str> = label.split_whitespace().collect();
    if words.len() < 2
        || measure_text_width(label, tokens.ribbon_label_size, tokens) <= limit
    {
        return label.to_owned();
    }
    let mut best: Option<(usize, f64)> = None;
    for split in 1..words.len() {
        let left = words[..split].join(" ");
        let right = words[split..].join(" ");
        let widest = measure_text_width(&left, tokens.ribbon_label_size, tokens)
            .max(measure_text_width(&right, tokens.ribbon_label_size, tokens));
        if best.is_none_or(|(_, width)| widest < width - 0.01) {
            best = Some((split, widest));
        }
    }
    let Some((split, _)) = best else {
        return label.to_owned();
    };
    format!("{}\n{}", words[..split].join(" "), words[split..].join(" "))
}

/// 小按钮内容本身占的宽度（含边框与横向两侧留白），供英文/排版模型共用。
pub(super) fn ribbon_small_content_width(label: &str, dropdown: bool, tokens: &cabin_ui_kit::Tokens) -> f64 {
    let small_gap = tokens.icon_gap / 1.5;
    let caret_column = if dropdown {
        tokens.font_size_secondary * 0.67 + tokens.hairline_width + small_gap
    } else {
        0.0
    };
    let columns_gap = if dropdown { small_gap * 2.0 } else { small_gap };
    tokens.font_size_icon
        + measure_text_width(label, tokens.ribbon_label_size, tokens)
        + caret_column
        + columns_gap
        + tokens.icon_gap * 2.0
        + tokens.hairline_width * 2.0
}

/// Button 模板在内容外仍占的横向内边距（左右各约 12 DIP，含边框约 25）。
///
/// `quiet_button_overrides` 的 `ButtonPadding=0` 没有消掉模板自己的这圈留白，
/// 实测旧版单行英文按钮宽度 = 文字内容宽 + 约 25；这里用于溢出估算，
/// 不用于给 Button 设固定宽（固定宽会把内容裁掉）。取略大的一侧，
/// 宁可窄窗提前几像素给滚动条留槽，也不能少算导致滑块压回组名。
const RIBBON_TEMPLATE_SIDE_PADDING: f64 = 25.0;

/// 按钮内容里图标 / 文字占的宽（含 StackPanel 两侧 margin）。
pub(super) fn ribbon_wide_content_width(display: &str, tokens: &cabin_ui_kit::Tokens) -> f64 {
    let widest = display
        .split('\n')
        .map(|line| measure_text_width(line, tokens.ribbon_label_size, tokens))
        .fold(0.0_f64, f64::max);
    tokens.icon_gap + widest.max(tokens.ribbon_icon_size)
}

/// 功能区按钮的显示文本与实际撑开后的宽度。
///
/// 中文按钮沿用自动撑开；英文大/中按钮按换行后的显示文本估算，宽度估算与
/// `ribbon_groups_width` 共用，滚动条留白的阈值才不会和实际布局分叉。
pub(super) fn ribbon_button_metrics(
    label: &str,
    kind: RibbonButtonKind,
    dropdown: bool,
    english: bool,
    tokens: &cabin_ui_kit::Tokens,
) -> (String, f64) {
    match kind {
        RibbonButtonKind::Small => {
            let min = ribbon_small_width_for(label, dropdown, english, tokens);
            let content = ribbon_small_content_width(label, dropdown, tokens);
            (label.to_owned(), min.max(content))
        }
        RibbonButtonKind::Large | RibbonButtonKind::Medium => {
            let display = if english {
                wrap_english_ribbon_label(label, kind, tokens)
            } else {
                ribbon_label_display(label, kind, tokens)
            };
            let base = if kind == RibbonButtonKind::Large {
                tokens.ribbon_button_width
            } else {
                tokens.ribbon_medium_width
            };
            let content = ribbon_wide_content_width(&display, tokens);
            (
                display,
                base.max((content + RIBBON_TEMPLATE_SIDE_PADDING).ceil()),
            )
        }
    }
}

/// 下拉菜单按钮（栅格 + 透明 Button，不套 Button 模板内边距）的显示文本与占宽。
pub(super) fn ribbon_menu_metrics(
    label: &str,
    kind: RibbonButtonKind,
    english: bool,
    tokens: &cabin_ui_kit::Tokens,
) -> (String, f64) {
    match kind {
        RibbonButtonKind::Small => {
            let min = ribbon_small_width_for(label, true, english, tokens);
            let content = ribbon_small_content_width(label, true, tokens);
            (label.to_owned(), min.max(content))
        }
        RibbonButtonKind::Large | RibbonButtonKind::Medium => {
            let display = if english {
                wrap_english_ribbon_label(label, kind, tokens)
            } else {
                ribbon_label_display(label, kind, tokens)
            };
            let base = if kind == RibbonButtonKind::Large {
                tokens.ribbon_button_width
            } else {
                tokens.ribbon_medium_width
            };
            let content = ribbon_wide_content_width(&display, tokens);
            (display, base.max(content.ceil()))
        }
    }
}

/// 中文沿用原文里的显式断点，英文只用显式断点覆盖不到时的原样标签。
pub(super) fn ribbon_label_display(label: &str, kind: RibbonButtonKind, tokens: &cabin_ui_kit::Tokens) -> String {
    if is_english_ui() {
        return wrap_english_ribbon_label(label, kind, tokens);
    }
    match (kind, label) {
        (RibbonButtonKind::Large, "固定到快速访问") => "固定到\n快速访问".to_owned(),
        (RibbonButtonKind::Large, "新建文件夹") => "新建\n文件夹".to_owned(),
        (RibbonButtonKind::Large, "打开文件位置") => "打开\n文件位置".to_owned(),
        (RibbonButtonKind::Large, "显示文件夹") => "显示\n文件夹".to_owned(),
        (RibbonButtonKind::Large, "远程桌面连接") => "使用“远程桌面\n连接”进行连接".to_owned(),
        (RibbonButtonKind::Large, "添加设备和打印机") => "添加设备\n和打印机".to_owned(),
        (RibbonButtonKind::Large, "网络和共享中心") => "网络和\n共享中心".to_owned(),
        (RibbonButtonKind::Large, "关闭搜索") => "关闭\n搜索".to_owned(),
        (RibbonButtonKind::Medium, "修改日期") => "修改\n日期".to_owned(),
        _ => label.to_owned(),
    }
}

pub(super) fn ribbon_small_width_for(
    label: &str,
    dropdown: bool,
    english: bool,
    tokens: &cabin_ui_kit::Tokens,
) -> f64 {
    let small_gap = tokens.icon_gap / 1.5;
    let caret_width = if dropdown {
        tokens.font_size_secondary * 0.67 + small_gap + tokens.hairline_width
    } else {
        0.0
    };
    let text_width = if english {
        // 英文按真实字形量，避免固定最小宽把最后一个字母挤出裁切边。
        measure_text_width(label, tokens.ribbon_label_size, tokens)
    } else {
        estimate_text_width(label, tokens.ribbon_label_size)
    };
    // 图标画布与两侧边框占固定位置，额外留一点空间给字体度量误差。
    tokens.font_size_icon
        + small_gap
        + text_width
        + caret_width
        + tokens.icon_gap * 2.5
        + tokens.hairline_width * 2.0
}

pub(super) fn ribbon_small_width(label: &str, dropdown: bool, tokens: &cabin_ui_kit::Tokens) -> f64 {
    ribbon_small_width_for(label, dropdown, is_english_ui(), tokens)
}

/// Ribbon 下拉按钮沿用命令外观，由原生菜单负责键盘和鼠标交互。
pub(in crate::explorer::view) fn ribbon_menu_button(
    label: &str,
    icon: RibbonIcon,
    enabled: bool,
    kind: RibbonButtonKind,
    active: bool,
    menu: Menu,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    // 与 ribbon_button 一致：显示与无障碍名称走译文，悬停 / 按下状态不用这里的标签。
    let label = tr(label);
    let (width, height, outline) = match kind {
        RibbonButtonKind::Small => (
            ribbon_small_width(label, true, tokens),
            tokens.ribbon_small_height,
            tokens.hairline_width,
        ),
        RibbonButtonKind::Medium => (tokens.ribbon_medium_width, tokens.ribbon_button_height, 0.0),
        RibbonButtonKind::Large => (tokens.ribbon_button_width, tokens.ribbon_button_height, 0.0),
    };
    let transparent = Color::transparent();
    let mut resources = quiet_button_overrides(tokens)
        .set("ButtonBackgroundPointerOver", transparent)
        .set("ButtonBackgroundPressed", transparent);
    if active {
        resources = resources.set("ButtonBorderBrush", color(tokens.palette.row_selected_border));
    }
    let button = Button::new()
        .is_enabled(enabled)
        .automation_name(label)
        .min_width(0.0)
        .min_height(0.0)
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .vertical_alignment(VerticalAlignment::Stretch)
        .resource_overrides(resources)
        .menu(menu);
    // 透明按钮压在显示内容上方，保留点击、焦点和菜单。图标和标题独立测量，
    // 避免紧凑行被原生模板的内容边距裁切。
    Grid::new()
        .min_width(width)
        .height(height)
        .horizontal_alignment(HorizontalAlignment::Left)
        .vertical_alignment(VerticalAlignment::Top)
        .children((
            Border::new()
                .background(if active { color(tokens.palette.row_selected) } else { transparent })
                .border_thickness(Thickness::uniform(outline))
                .content(ribbon_button_content(label, icon, enabled, true, kind, tokens)),
            button,
        ))
        .into()
}

/// 小按钮竖排（原生一个分组里最多三行），与左侧大按钮的图标行顶部对齐。
///
/// 小按钮只能放进这里，不要直接和 Large/Medium 并排：横向 StackPanel 会把
/// 单个小按钮贴在内容区顶边或居中悬空，看起来和旁边的大按钮文字错行。
pub(in crate::explorer) fn ribbon_column(buttons: Vec<View>) -> View {
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(0.0)
        .vertical_alignment(VerticalAlignment::Top)
        .children(buttons)
        .into()
}

/// Ribbon 分组：命令区 + 底部组名，右侧 1px 分隔线。
pub(in crate::explorer) fn ribbon_group(label: &str, content: View, tokens: &cabin_ui_kit::Tokens) -> View {
    let mut children = vec![Border::new()
        .padding(Thickness::new(0.0, tokens.icon_gap / 3.0, 0.0, 0.0))
        .vertical_alignment(VerticalAlignment::Top)
        .content(content)
        .into()];
    if !label.is_empty() {
        children.push(
            Border::new()
                .grid_row(1)
                .vertical_alignment(VerticalAlignment::Top)
                .content(
                    TextBlock::new()
                        .text(tr(label))
                        .font_size(tokens.font_size_secondary)
                        .foreground(color(tokens.palette.text_secondary))
                        .text_alignment(TextAlignment::Center)
                        .horizontal_alignment(HorizontalAlignment::Center),
                )
                .into(),
        );
    }
    Border::new()
        .border_brush(color(tokens.palette.ribbon_border))
        .border_thickness(Thickness::new(0.0, 0.0, tokens.hairline_width, 0.0))
        .padding(Thickness::xy(tokens.icon_gap / 2.0, 0.0))
        .content(
            Grid::new()
                .rows([
                    // 横向滚动条占用高度时，组名仍在可见区域内。
                    GridLength::STAR,
                    GridLength::Pixel(tokens.ribbon_group_label_height),
                ])
                .children(children),
        )
        .into()
}

/// 把 `Button` 从 Fluent 的胶囊样式压成 Win10 的平面样式。
///
/// 这些键在 WinUI 的 Button 模板里都存在；即便某个版本不认，也只是退回默认值，
/// 不会改变布局（布局由外层的宽高和 `ButtonPadding` 决定）。
pub(in crate::explorer) fn quiet_button_overrides(tokens: &cabin_ui_kit::Tokens) -> ResourceOverrides {
    let transparent = color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0));
    ResourceOverrides::new()
        .set("ButtonBackground", transparent)
        .set("ButtonBackgroundPointerOver", color(tokens.palette.row_hover))
        .set("ButtonBackgroundPressed", color(tokens.palette.row_selected))
        .set("ButtonBackgroundDisabled", transparent)
        .set("ButtonBorderBrush", transparent)
        .set("ButtonBorderBrushPointerOver", color(tokens.palette.control_border))
        .set("ButtonBorderBrushPressed", color(tokens.palette.row_selected_border))
        .set("ButtonBorderBrushDisabled", transparent)
        .set("ButtonForeground", color(tokens.palette.text_primary))
        .set("ButtonForegroundPointerOver", color(tokens.palette.text_primary))
        .set("ButtonForegroundPressed", color(tokens.palette.text_primary))
        .set("ButtonForegroundDisabled", color(tokens.palette.text_disabled))
        .set("ButtonPadding", Thickness::uniform(0.0))
        .set("ControlCornerRadius", CornerRadius::uniform(0.0))
        .set("ButtonCornerRadius", CornerRadius::uniform(0.0))
}

/// 纯图标按钮（导航箭头 / Ribbon 右侧帮助）。
///
/// 字形颜色由 `foreground` 给，禁用时用 `text_disabled`；按钮自身保持透明。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn icon_button_quiet(
    name: &str,
    glyph: &str,
    font_size: f64,
    foreground: cabin_ui_kit::Rgba,
    enabled: bool,
    edge: f64,
    on_click: Callback<()>,
    // 右键按下时的回调（后退 / 前进的历史下拉）；`None` 表示不响应右键。
    on_context: Option<Callback<PointerEventInfo>>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    // 这里刻意**不用 `Button`**：0.108 的按钮模板自带几十像素的内容内边距，
    // 26px 的标题栏按钮会把 16px 图标裁成一条细线（实测只剩顶部两三个像素）。
    // `Border` + `on_pointer_pressed` 能把尺寸完全交给我们。
    let foreground = if enabled {
        foreground
    } else {
        tokens.palette.text_disabled
    };
    Border::new()
        .width(edge)
        .height(edge)
        .automation_name(tr(name))
        .content(
            FontIcon::new()
                .glyph(glyph)
                .font_size(font_size)
                .foreground(color(foreground))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center),
        )
        // 右键要的是按下就弹（与文件区右键一致）；左键仍在**松开**时触发：
        // 菜单是在按下时弹的，如果按钮也在按下时动作，紧随其后的松开会被菜单
        // 当成"点了菜单外面"从而立刻关掉。
        .on_pointer_pressed(move |info: PointerEventInfo| {
            if info.is_right_button_pressed {
                if let Some(on_context) = on_context.as_ref() {
                    on_context.call(info);
                }
            }
        })
        .on_pointer_released(move |info: PointerEventInfo| {
            if enabled && !info.is_right_button_pressed {
                on_click.call(());
            }
        })
        .into()
}

use super::*;

/// 列头复选框的三态外观：未选空白框、全选强调色勾、部分选中强调色横线。
pub(in crate::explorer) fn header_checkbox_view(checkbox: &HeaderCheckbox, tokens: &cabin_ui_kit::Tokens) -> View {
    match checkbox.state {
        HeaderCheck::None => checkbox_element(false, checkbox.glyph, tokens),
        HeaderCheck::All => checkbox_element(true, checkbox.glyph, tokens),
        HeaderCheck::Partial => Border::new()
            .width(tokens.checkbox_size)
            .height(tokens.checkbox_size)
            .background(color(tokens.palette.accent))
            .border_brush(color(tokens.palette.control_border))
            .border_thickness(Thickness::uniform(1.0))
            .content(
                FontIcon::new()
                    .glyph(checkbox.glyph.to_string())
                    .font_size(tokens.checkbox_size * 0.8)
                    .foreground(color(tokens.palette.text_on_accent))
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center),
            )
            .into(),
    }
}

/// 图标网格一行能放几格。
///
/// 滚动条留白由调用方按视图决定，这里只按格子边长切分可用宽度。
/// 至少保留一列——窗口被拖到比一格还窄时仍然要能显示内容。
pub(in crate::explorer) fn icon_columns(available: f64, cell_w: f64) -> usize {
    // 窗口未测量时可用宽度可能是 0 / NaN / 无穷大：都要退回一格，不能把 `as usize`
    // 的饱和结果当成列数（那会排出一屏空白）。
    if !(available.is_finite() && available > 0.0 && cell_w.is_finite() && cell_w > 0.0) {
        return 1;
    }
    ((available / cell_w).floor() as usize).max(1)
}

/// 列头文字 + 顶部的排序箭头（原生把箭头画在列的水平中央，不挤占文字）。
/// 列头文字的颜色：窗口失焦时向列表底色压一档。
///
/// 纯函数，方便钉住"非活动一定比活动淡、但不能淡到看不清"这两条。
pub(in crate::explorer) fn header_text_color(
    inactive: bool,
    tokens: &cabin_ui_kit::Tokens,
) -> cabin_ui_kit::Rgba {
    /// 往底色方向压的比例：约四成，19045 上失焦列头比正常列头明显更浅一档。
    const INACTIVE_MIX: u8 = 100;
    let color = tokens.palette.text_secondary;
    if inactive {
        color.mix_toward(tokens.palette.list, INACTIVE_MIX)
    } else {
        color
    }
}

pub(in crate::explorer) fn header_label(
    text: &str,
    direction: Option<SortDirection>,
    ink: cabin_ui_kit::Rgba,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let caret: View = match direction {
        Some(direction) => {
            let glyph = match direction {
                SortDirection::Ascending => IconRef::ChevronUp,
                SortDirection::Descending => IconRef::ChevronDown,
            };
            FontIcon::new()
                .glyph(cabin_ui_kit::glyph(glyph).mdl2.to_string())
                .font_size(tokens.font_size_secondary * 0.67)
                .foreground(color(ink))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Top)
                .into()
        }
        None => Border::new().into(),
    };
    Grid::new()
        .children((
            caret,
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .content(
                    TextBlock::new()
                        .text(text)
                        .font_family(tokens.font_ui)
                        .font_size(tokens.details_header_font_size)
                        .foreground(color(ink))
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .max_lines(1)
                        .vertical_alignment(VerticalAlignment::Center),
                ),
        ))
        .into()
}

/// 列头拖拽 / 排序 / 悬停的回调集合（避免渲染函数参数过长）。
pub(in crate::explorer) struct HeaderEvents {
    /// 左键按下：右键开菜单、复选框区切全选、其余进入列头拖动（松手未移动才排序）。
    pub(in crate::explorer) press: Callback<PointerEventInfo>,
    pub(in crate::explorer) drag_moved: Callback<PointerEventInfo>,
    pub(in crate::explorer) drag_end: Callback<PointerEventInfo>,
    pub(in crate::explorer) drag_cancel: Callback<()>,
    pub(in crate::explorer) start: Callback<PointerEventInfo>,
    pub(in crate::explorer) moved: Callback<PointerEventInfo>,
    pub(in crate::explorer) end: Callback<PointerEventInfo>,
    pub(in crate::explorer) capture_lost: Callback<()>,
    pub(in crate::explorer) enter: Callback<PointerEventInfo>,
    pub(in crate::explorer) exit: Callback<PointerEventInfo>,
}

/// 列头右侧的筛选箭头。
pub(in crate::explorer) struct HeaderFilter {
    /// 悬停到该列（或有生效筛选）时显示。
    pub(in crate::explorer) shown: bool,
    /// 该列的筛选正在生效：箭头用强调色，提示"列表被筛过"。
    pub(in crate::explorer) active: bool,
    pub(in crate::explorer) on_press: Callback<PointerEventInfo>,
}

/// 列头的互动状态：悬停 / 拖动时铺浅蓝底，拖动中的分隔线改用强调色。
pub(in crate::explorer) struct HeaderVisual {
    /// `row_hover` / `row_selected` / 透明。
    pub(in crate::explorer) background: cabin_ui_kit::Rgba,
    pub(in crate::explorer) dragging: bool,
    /// 列头拖动排序的落点：在左缘画强调色竖线。
    pub(in crate::explorer) drop_target: bool,
    /// 窗口失焦：原生把列头文字和排序箭头一起压淡（列头不在文件区选区里，
    /// 所以不跟 `row_selected_inactive` 走）。
    pub(in crate::explorer) inactive: bool,
}

/// 详细信息列头：文字 + 悬停时出现的筛选箭头 + 右边缘的拖拽手柄。
///
/// 手柄给 `column_resize_handle` 宽度的命中区，视觉上只画 1px 分隔线；
/// `capture_pointer_on_press` 保证拖出表头后还能继续收到移动事件。
/// 列头标题：文字 + 可选的全选复选框。
pub(in crate::explorer) struct HeaderTitle<'a> {
    pub(in crate::explorer) text: &'a str,
    pub(in crate::explorer) checkbox: Option<HeaderCheckbox>,
}

pub(in crate::explorer) fn resizable_header(
    title: HeaderTitle<'_>,
    column: i32,
    direction: Option<SortDirection>,
    filter: HeaderFilter,
    visual: HeaderVisual,
    events: HeaderEvents,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let label_color = header_text_color(visual.inactive, tokens);
    let label = header_label(title.text, direction, label_color, tokens);
    let left = if column == 0 {
        tokens.name_header_padding(title.checkbox.is_some())
    } else {
        tokens.details_column_padding
    };
    let content: View = match title.checkbox {
        Some(checkbox) => StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(tokens.icon_gap / 2.0)
            .vertical_alignment(VerticalAlignment::Center)
            .children((
                Border::new()
                    .padding(Thickness::new(tokens.icon_gap / 1.5, 0.0, 0.0, 0.0))
                    .content(header_checkbox_view(&checkbox, tokens)),
                label,
            ))
            .into(),
        None => label,
    };
    let text_cell = Border::new()
        // 透明底让整格（文字右侧的空白也算）都能点排序。
        .background(color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0)))
        .padding(Thickness::new(left, 0.0, tokens.details_column_padding, 0.0))
        .content(content)
        // 列头拖动排序要捕获指针：移出表头后仍要继续收到移动与松手。
        .capture_pointer_on_press(true)
        .on_pointer_pressed(events.press)
        .on_pointer_moved(events.drag_moved)
        .on_pointer_released(events.drag_end)
        .on_pointer_capture_lost(events.drag_cancel);
    // Win10 的窄列常态优先显示标题，悬停或筛选时才给箭头留位。
    let filter_width = if filter.shown || tokens.family.is_win11() {
        tokens.column_filter_arrow
    } else {
        0.0
    };
    let arrow: View = if filter.shown {
        Border::new()
            .width(filter_width)
            // 透明底才会参与命中测试：只靠字形的话箭头周围的空白点不到。
            .background(color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0)))
            .capture_pointer_on_press(true)
            .on_pointer_pressed(filter.on_press)
            .content(
                FontIcon::new()
                    .glyph(cabin_ui_kit::glyph(IconRef::ChevronDown).mdl2.to_string())
                    .font_size(tokens.font_size_secondary * 0.67)
                    .foreground(color(if filter.active {
                        tokens.palette.accent
                    } else {
                        tokens.palette.text_secondary
                    }))
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center),
            )
            .into()
    } else {
        Border::new().into()
    };
    let cell = Border::new()
        .grid_column(column)
        // 透明底：表头单元格在文字右侧有大片空白，没有底就不参与悬停命中。
        // 悬停 / 拖动换成浅蓝，给出原生那样的互动反馈。
        .background(color(visual.background))
        .on_pointer_entered(events.enter)
        .on_pointer_exited(events.exit);
    let cell = if visual.drop_target {
        // 拖动排序的插入标记：画在目标列的左缘。
        cell.border_brush(color(tokens.palette.accent))
            .border_thickness(Thickness::new(2.0, 0.0, 0.0, 0.0))
    } else {
        cell
    };
    cell.content(
            Grid::new()
                .columns([
                    GridLength::STAR,
                    GridLength::Pixel(filter_width),
                    GridLength::Pixel(tokens.column_resize_handle),
                ])
                .children((
                    text_cell,
                    Border::new().grid_column(1).content(arrow),
                    Border::new()
                        .grid_column(2)
                        .width(tokens.column_resize_handle)
                        // 透明底：没有底的 `Border` 只有画的 1px 线能命中，
                        // 拖动会变成"必须精确点在那条线上"。
                        .background(color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0)))
                        .border_brush(color(if visual.dragging {
                            tokens.palette.accent
                        } else {
                            tokens.palette.divider
                        }))
                        // 线画在手柄右边缘：分隔线必须落在列边界上，不能提前 4px。
                        .border_thickness(Thickness::new(0.0, 0.0, 1.0, 0.0))
                        .capture_pointer_on_press(true)
                        .on_pointer_pressed(events.start)
                        .on_pointer_moved(events.moved)
                        .on_pointer_released(events.end)
                        .on_pointer_capture_lost(events.capture_lost),
                )),
        )
        .into()
}

pub(super) fn details_column_label(column: ColumnId, tokens: &cabin_ui_kit::Tokens) -> &'static str {
    if column == ColumnId::Type && tokens.recycle_bin_columns {
        "项目类型"
    } else {
        column_label(column)
    }
}

#[test]
fn recycle_bin_uses_native_column_boundaries_and_type_header_only_on_win11() {
    let normal = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win11);
    let tokens = normal.recycle_bin_details();
    let mut edge = tokens.list_inset;
    let edges = [
        tokens.automatic_details_name_width(0.0), tokens.col_origin_width,
        tokens.col_deleted_width, tokens.col_size_width, tokens.col_type_width, tokens.col_date_width,
    ].map(|width| {
        edge += width;
        edge
    });
    assert_eq!(edges, [302.0, 602.0, 802.0, 902.0, 1052.0, 1232.0]);
    assert_eq!(tokens.name_header_padding(false) + tokens.list_inset, 40.0);
    let (before, gap) = tokens.details_name_spacing();
    assert_eq!(tokens.list_inset + before + tokens.details_row_icon_size + gap, 51.0);
    assert_eq!(details_column_label(ColumnId::Type, &tokens), "项目类型");
    assert_eq!(details_column_label(ColumnId::Type, &normal), "类型");
    let classic = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win10);
    assert_eq!(details_column_label(ColumnId::Type, &classic.recycle_bin_details()), "类型");
}

pub(in crate::explorer) fn column_label(column: ColumnId) -> &'static str {
    // 列头的规范标题只维护一份（`cabin_core::columns`），让「列头 / 筛选菜单 /
    // 自适应宽度」共用同一个入口与同一批单测。
    cabin_core::columns::column_label(column)
}

/// 空态 / 错误态的公共外观：文字贴在列表顶部（原生约 10px）、水平居中。
/// 驱动器容量条。普通状态使用固定蓝色，低容量颜色独立于 Windows 强调色。
pub(in crate::explorer) fn drive_capacity_bar_for_width(
    free: u64,
    total: u64,
    width: f64,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    drive_capacity_bar(free, total, width, tokens.drive_bar_height, tokens)
}

pub(in crate::explorer) fn drive_capacity_bar(
    free: u64,
    total: u64,
    width: f64,
    height: f64,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let used_ratio = if total == 0 {
        0.0
    } else {
        let used = total.saturating_sub(free);
        #[allow(clippy::cast_precision_loss)]
        {
            used as f64 / total as f64
        }
    };
    let content = (width - tokens.hairline_width * 2.0).max(0.0);
    let fill = content * used_ratio.clamp(0.0, 1.0);
    let ink = if free < total.div_ceil(10) {
        tokens.palette.drive_low_space
    } else {
        tokens.palette.focus
    };
    Border::new()
        .width(width)
        .height(height)
        .horizontal_alignment(HorizontalAlignment::Left)
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .border_brush(color(tokens.palette.control_border))
        .background(color(if tokens.high_contrast { tokens.palette.list } else { tokens.palette.divider }))
        .content(
            Border::new()
                .width(fill)
                .horizontal_alignment(HorizontalAlignment::Left)
                .background(color(ink)),
        )
        .into()
}

use super::*;

/// 行上的指针回调集合（避免渲染函数参数过长）。
/// 行在无障碍树里的可读名称。
///
/// Narrator 在列表里逐项念的是这一串：文件名、类型、大小、修改日期，与原生
/// Explorer 的顺序一致。0.108 没有 `ListItem` 角色，自绘 `Border` 只能给出
/// `AutomationProperties.Name`；选中态没有 UIA SelectionItemPattern，所以拼进名称里。
pub(in crate::explorer) fn row_automation_name(row: &Row) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    parts.push(row.name.as_ref());
    if !row.kind.is_empty() {
        parts.push(row.kind.as_ref());
    }
    if !row.size.is_empty() {
        parts.push(row.size.as_ref());
    }
    if !row.date.is_empty() {
        parts.push(row.date.as_ref());
    }
    parts.extend(row.sharing.status);
    parts.extend(row.sharing.shared_with.as_deref());
    parts.extend(row.cloud.map(|state| tr(state.label())));
    let mut text = parts.join("，");
    if row.selected {
        text.push_str(tr("，已选择"));
    }
    text
}

/// 列表项在无障碍树里的帮助文本：条目角色 + 位置。
///
/// `position` 是 `(0 起的条目序号, 可见条目总数)`，组标题不占号——图标网格与详情 /
/// 列表必须给出同一份 N / M（换算见 [`entry_position`]）。
/// 0.108 没有 `ListItem` 角色 / `SelectionItemPattern`，
/// 「这是第几项」只能塞进 `AutomationProperties.HelpText` 做试验：Narrator 是否念、
/// 念的顺序与时机都要实机确认，不通过就整体回退（README「已知限制」）。
pub(in crate::explorer) fn row_help_text(position: (usize, usize)) -> String {
    row_help_text_in(cabin_core::i18n::lang(), position)
}

/// [`row_help_text`] 的指定语言版本。
///
/// 单测要断言英文模板（`Item 3 of 5`）——只测中文就发现不了"英文模板把位置塞错顺序"
/// 或"占位符拼错"这类问题，而这行文本是整条无障碍播报里唯一自己拼的句子。
pub(in crate::explorer) fn row_help_text_in(
    lang: cabin_core::i18n::Lang,
    position: (usize, usize),
) -> String {
    cabin_core::i18n::tr_args_in(
        lang,
        "列表项，第 {index} 项，共 {count} 项",
        &[
            ("index", &(position.0 + 1).to_string()),
            ("count", &position.1.to_string()),
        ],
    )
}

/// 条目的位置播报 `(序号, 总数)`：只数可见条目，组标题不占号。
///
/// 两个视图的索引口径不同——图标网格直接拿到条目下标，详情 / 列表拿到的是视觉行号
/// （中间夹着组标题）。换算都收在这一处，同一份数据才不会在一个视图里念「第 3 项，
/// 共 5 项」、在另一个里念「第 4 项，共 6 项」。
pub(in crate::explorer) fn entry_position(
    listed: &GroupVisible,
    entries: usize,
    entry: usize,
) -> (usize, usize) {
    match listed.position_of_entry(entry) {
        Some(position) => position,
        // 未分组：视觉行号就是条目下标，总数就是条目数。
        None => (entry, entries),
    }
}

pub(in crate::explorer) struct RowEvents {
    pub(in crate::explorer) press: Callback<PointerEventInfo>,
    pub(in crate::explorer) moved: Callback<PointerEventInfo>,
    pub(in crate::explorer) released: Callback<PointerEventInfo>,
    pub(in crate::explorer) enter: Callback<PointerEventInfo>,
    pub(in crate::explorer) exit: Callback<PointerEventInfo>,
    /// 该行正在就地重命名时带着编辑参数。
    pub(in crate::explorer) edit: Option<RowEdit>,
    /// 原生起拖时取走属于这一行的手势。
    pub(in crate::explorer) drag_items: Option<DragItems>,
    /// 这一行是目录时挂的拖入目标；文件行为 `None`（拖到文件上落回当前目录）。
    pub(in crate::explorer) drop: Option<RowDrop>,
}

/// 一行作为拖放目标的三条回调。
///
/// 为什么不做"插入指示线"：那需要在拖动中知道指针在行的上半还是下半，而 0.108 的
/// `DragOver` 只给 `DragKind`、不给坐标。
pub(in crate::explorer) struct RowDrop {
    pub(in crate::explorer) policy: DragDropPolicy,
    pub(in crate::explorer) on_drop: Callback<DroppedData>,
    pub(in crate::explorer) on_enter: Callback<DragKind>,
    pub(in crate::explorer) on_leave: Callback<()>,
}

/// 行内编辑框需要的回调与元素引用。
pub(in crate::explorer) struct RowEdit {
    pub(in crate::explorer) draft: String,
    pub(in crate::explorer) reference: ElementRef<TextBox>,
    pub(in crate::explorer) on_draft: Callback<Rc<str>>,
    pub(in crate::explorer) on_submit: Callback<()>,
    pub(in crate::explorer) on_cancel: Callback<()>,
    pub(in crate::explorer) on_blur: Callback<FocusEventInfo>,
    /// 框自己按下时先打标记：行上的按下会冒泡到行，用来区分"点输入框"和"点别处"。
    pub(in crate::explorer) on_press: Callback<PointerEventInfo>,
}

/// 一行：自绘的 `Border` + 四列 `Grid`。
///
/// 不用 `ListViewItem`：行高、悬停色、选中色带、圆角必须由 token 控制，
/// 一旦经过 Fluent 模板就改不动了。
///
/// 参数就是行模板的字段；再多一层结构体只会让两处调用点更难读。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn row_view(
    row: &Row,
    // 该行在列表里的位置（0 起条目序号，条目总数），只用于无障碍帮助文本。
    // 组标题没有序号，传 `None`：既不是「第 N 项」，也就不该念出一个假的位置。
    position: Option<(usize, usize)>,
    tokens: &cabin_ui_kit::Tokens,
    window_active: bool,
    icon_side: f64,
    layout: RowLayout,
    // 详细信息当前显示的列，顺序与 `layout_widths` 一一对应。
    columns: &[ColumnId],
    layout_widths: &[GridLength],
    // 名称列的实际宽度（改名框与名称单元格的右边界）。
    name_width: f64,
    row_width: Option<f64>,
    search_query: Option<&Query>,
    show_checkbox: bool,
    check_glyph: char,
    // 分组标题的箭头字形：`[展开, 折叠]`。
    group_chevrons: [char; 2],
    events: RowEvents,
) -> View {
    // 标题使用与普通行相同的高度，保持列内切片和框选坐标一致。
    if let Some(label) = &row.group {
        let (height, gap) = layout.height_and_gap(tokens);
        let arrow = FontIcon::new()
            .glyph(
                if row.collapsed {
                    group_chevrons[1]
                } else {
                    group_chevrons[0]
                }
                .to_string(),
            )
            .font_size(tokens.font_size_secondary)
            .foreground(color(tokens.palette.text_secondary))
            .vertical_alignment(VerticalAlignment::Center);
        let content = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(tokens.icon_gap / 2.0)
            .vertical_alignment(VerticalAlignment::Center)
            .children((
                arrow,
                TextBlock::new()
                    .text(label)
                    .font_family(tokens.font_ui)
                    .font_size(tokens.file_font_size)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .foreground(color(tokens.palette.text_primary))
                    .vertical_alignment(VerticalAlignment::Center)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(1),
            ));
        let view = Border::new()
            .height(height)
            .margin(Thickness::new(0.0, gap / 2.0, 0.0, gap / 2.0))
            .background(color(tokens.palette.ribbon))
            .border_brush(color(tokens.palette.divider))
            .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
            .padding(Thickness::new(tokens.row_inset + tokens.icon_gap, 0.0, 0.0, 0.0))
            // 标题行也要收按下事件：点一下就是折叠 / 展开（`Msg::RowPressed` 里分流）。
            .on_pointer_pressed(events.press)
            // 框选扫过标题行时同样要更新行号采样，否则会跳过这一行的高度。
            .on_pointer_moved(events.moved)
            .content(content);
        return match row_width {
            Some(width) => view
                .width(width)
                .horizontal_alignment(HorizontalAlignment::Left)
                .into(),
            None => view.into(),
        };
    }

    let focused = window_active && row.focused;
    let selected = row.selected || focused;
    let background = file_selection_background(
        selected, window_active, row.hovered || row.drop_hovered, tokens,
    );
    // 改名时选中色带**不隐藏**：原生就是这么画的——蓝底上浮一个白框。
    // 拖放目标用强调色边框：底色本身就是悬停色，不能再靠底色区分"能放"。
    let selection_border = if row.drop_hovered && !focused {
        tokens.palette.accent
    } else {
        row_selection_border(focused, tokens)
    };
    let align_to_header = matches!(layout, RowLayout::Details | RowLayout::Search);
    let selection_ink = tokens.family.is_win11() && tokens.high_contrast && selected;
    let primary = color(if selection_ink {
        tokens.palette.text_on_accent
    } else if row.cut {
        tokens.palette.text_disabled
    } else {
        tokens.palette.text_primary
    });
    let secondary = color(if selection_ink {
        tokens.palette.text_on_accent
    } else if row.cut {
        tokens.palette.text_disabled
    } else if tokens.family.is_win11() && selected {
        tokens.palette.text_primary
    } else {
        tokens.palette.text_secondary
    });
    // 行高是"胶囊高度"，行距靠上下外边距补：直接按行距定高会把胶囊一起撑厚。
    let (row_height, row_gap) = layout.height_and_gap(tokens);
    let (left_pad, icon_gap) = match layout {
        RowLayout::Details if tokens.family.is_win11() => (
            tokens.row_inset + tokens.hairline_width + tokens.icon_gap / 1.5,
            tokens.icon_gap,
        ),
        RowLayout::Details => (tokens.details_column_padding / 2.0, tokens.icon_gap * 2.0 / 3.0),
        RowLayout::List => (tokens.icon_gap, tokens.icon_gap / 2.0),
        RowLayout::Content => (tokens.icon_gap / 2.0, tokens.icon_gap / 2.0),
        RowLayout::Search => (tokens.search_result_inset, tokens.icon_gap),
    };
    // 改名框最宽只到名称列右边缘（原生也是贴着名字、撑到列宽为止）。
    let name_available = match layout {
        RowLayout::Details | RowLayout::Search => name_width,
        RowLayout::List | RowLayout::Content => row_width.unwrap_or(tokens.col_name_width),
    };
    let edit_checkbox = (tokens.family.is_win11() && show_checkbox).then_some(check_glyph);

    let content: View = match layout {
        RowLayout::Details => {
            let mut cells = Vec::with_capacity(columns.len());
            for (index, column) in columns.iter().enumerate() {
                let index = index as i32;
                cells.push(match column {
                    ColumnId::Name => match &events.edit {
                        Some(edit) => edit_name_cell(
                            tokens,
                            icon_side,
                            left_pad,
                            icon_gap,
                            name_available,
                            row,
                            edit,
                            edit_checkbox,
                        ),
                        None => name_cell(
                            row,
                            primary,
                            tokens,
                            icon_side,
                            left_pad,
                            icon_gap,
                            show_checkbox,
                            check_glyph,
                        ),
                    },
                    ColumnId::DateModified => cell(&row.date, index, secondary, false, tokens),
                    ColumnId::DateCreated => cell(&row.created, index, secondary, false, tokens),
                    ColumnId::DateAccessed => cell(&row.accessed, index, secondary, false, tokens),
                    ColumnId::Attributes => cell(&row.attributes, index, secondary, false, tokens),
                    ColumnId::Type => cell(&row.kind, index, secondary, false, tokens),
                    ColumnId::Size => cell(&row.size, index, secondary, true, tokens),
                    ColumnId::Path => cell(&row.path, index, secondary, false, tokens),
                    ColumnId::Tags => cell(&row.tags, index, secondary, false, tokens),
                    ColumnId::Authors => cell(&row.authors, index, secondary, false, tokens),
                    ColumnId::Title => cell(&row.title, index, secondary, false, tokens),
                    ColumnId::DateTaken => cell(&row.taken, index, secondary, false, tokens),
                    ColumnId::Rating => cell(&row.rating, index, secondary, false, tokens),
                    ColumnId::Copyright => cell(&row.copyright, index, secondary, false, tokens),
                    ColumnId::Artist => cell(&row.artist, index, secondary, false, tokens),
                    ColumnId::Album => cell(&row.album, index, secondary, false, tokens),
                    ColumnId::Duration => cell(&row.duration, index, secondary, false, tokens),
                    ColumnId::Comments => cell(&row.comments, index, secondary, false, tokens),
                    ColumnId::Subject => cell(&row.subject, index, secondary, false, tokens),
                    ColumnId::OriginalLocation => cell(&row.origin, index, secondary, false, tokens),
                    ColumnId::Shared => cell(row.sharing.status.unwrap_or(""), index, secondary, false, tokens),
                    ColumnId::SharedWith => cell(row.sharing.shared_with.as_deref().unwrap_or(""), index, secondary, false, tokens),
                    ColumnId::Status => cell(row.cloud.map_or("", |state| tr(state.label())), index, secondary, false, tokens),
                    ColumnId::DateDeleted => cell(&row.deleted, index, secondary, false, tokens),
                    // 追加属性列（VIEW-2）：值已由 core 格式化成文本，按列 id 取即可。
                    other => cell(row.extra(*other), index, secondary, false, tokens),
                });
            }
            // 单元格用 `grid_column(index)` 显式定位，列定义必须与它严格同序；
            // 隐藏列时两者由同一个 `visible_columns` 生成，不会错位。
            Grid::new()
                .columns(layout_widths.to_vec())
                .children(cells)
                .into()
        }
        RowLayout::List => match &events.edit {
            Some(edit) => {
                edit_name_cell(
                    tokens, icon_side, left_pad, icon_gap, name_available, row, edit,
                    edit_checkbox,
                )
            }
            None => name_cell(
                row,
                primary,
                tokens,
                icon_side,
                left_pad,
                icon_gap,
                show_checkbox,
                check_glyph,
            ),
        },
        RowLayout::Content => match &events.edit {
            Some(edit) => {
                edit_name_cell(
                    tokens, icon_side, left_pad, icon_gap, name_available, row, edit, None,
                )
            }
            None => content_row_content(
                row,
                primary,
                secondary,
                tokens,
                icon_side,
                left_pad,
                icon_gap,
                show_checkbox,
                check_glyph,
            ),
        },
        RowLayout::Search => search_row_content(
            row,
            primary,
            secondary,
            tokens,
            icon_side,
            name_available,
            show_checkbox.then_some(check_glyph),
            events.edit.as_ref(),
            search_query,
        ),
    };

    let row_chrome = |border: Border| {
        border
            .background(color(background))
            .border_brush(color(selection_border))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .corner_radius(CornerRadius::uniform(tokens.corner_radius))
    };
    let view = if align_to_header {
        // 背板单独铺一层，边框和圆角就不会缩小列网格、把内容推离表头。
        Border::new().content(Grid::new().children((row_chrome(Border::new()), content)))
    } else {
        row_chrome(Border::new())
            .padding(Thickness::xy(tokens.row_inset, 0.0))
            .content(content)
    };
    let view = view
        .height(row_height)
        // Height 不含 Margin：胶囊保持 row_height，行距变成 row_height + row_gap。
        // 行距相关算式一律用 `Tokens::row_pitch()`，别再单独读 row_height。
        .margin(Thickness::new(0.0, row_gap / 2.0, 0.0, row_gap / 2.0))
        .on_pointer_pressed(events.press)
        .on_pointer_moved(events.moved)
        .on_pointer_released(events.released)
        .on_pointer_entered(events.enter)
        .on_pointer_exited(events.exit)
        .automation_name(row_automation_name(row));
    // 自绘行没有 ListItem 角色：把「这是列表项、第几项」写进帮助文本，Narrator 会念出来。
    let view = match position {
        Some(position) => view.automation_help_text(row_help_text(position)),
        None => view,
    };
    // 原生拖放源：框架按位移阈值自己起拖，`DragStarting` 再交给宿主填数据。
    let view = view
        .can_drag(NATIVE_DRAG && events.drag_items.is_some() && events.edit.is_none())
        .drag_items(events.drag_items);
    // 只有目录行接受拖入；其余行没有 target，指针事件会冒泡到列表背景（落当前目录）。
    let view = match events.drop {
        Some(drop) => view
            .drop_policy(drop.policy)
            .on_drop(drop.on_drop)
            .on_drag_enter(drop.on_enter)
            .on_drag_leave(drop.on_leave),
        None => view,
    };

    match row_width {
        Some(width) => view
            .width(width)
            .horizontal_alignment(HorizontalAlignment::Left)
            .into(),
        None => view.into(),
    }
}

/// 把"某一行 / 某一格是目录"折算成三条拖放回调。
///
/// 三处调用点（VirtualSource 行、列表分块行、图标格子）共用这一处，避免
/// 「行能高亮但落点还是当前目录」这类两套行为。
pub(in crate::explorer) fn row_drop(sender: &LocalSender<Msg>, dest: EntryId) -> RowDrop {
    let enter_dest = dest.clone();
    let leave_dest = dest.clone();
    RowDrop {
        policy: drop_policy(dest.as_path()),
        on_drop: sender.clone().callback(move |data: DroppedData| Msg::FilesDropped {
            target: Some(dest.clone()),
            data,
        }),
        on_enter: sender.clone().callback(move |kind: DragKind| Msg::RowDragOver {
            dest: enter_dest.clone(),
            inside: kind == DragKind::StorageItems,
        }),
        on_leave: sender.clone().callback(move |_: ()| Msg::RowDragOver {
            dest: leave_dest.clone(),
            inside: false,
        }),
    }
}

/// 只接收文件和文件夹。同目录允许拖出快捷方式，其他动作沿用普通文件操作。
pub(in crate::explorer) fn drop_policy(destination: Option<&Path>) -> DragDropPolicy {
    let policy = DragDropPolicy::new()
        .storage_items(DragDropAction::new(DragDropOperation::Copy))
        .file_shortcuts(destination.is_some());
    if let Some(destination) = destination {
        policy.reject_data_property(
            cabin_shell_win::drag::EXCLUDED_DROP_FOLDERS_PROPERTY,
            cabin_core::folder_view::normalize(&destination.to_string_lossy()),
        )
    } else {
        policy
    }
}

/// 就地重命名只在这些自绘名称列的视图里可用；图标视图的格子交给 `GridView`，仍走对话框。
/// 四种视图都支持就地重命名：图标视图是自绘格子，名称区可以放编辑框。
pub(in crate::explorer) fn inline_rename_supported(_mode: ViewMode) -> bool {
    true
}

/// 只有焦点行显示选中边框；透明边框的宽度由行视图统一保留，不能在这里切换。
pub(in crate::explorer) fn row_selection_border(focused: bool, tokens: &cabin_ui_kit::Tokens) -> cabin_ui_kit::Rgba {
    if focused {
        if tokens.family.is_win11() {
            tokens.palette.focus
        } else {
            tokens.palette.row_selected_border
        }
    } else {
        cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
    }
}

/// 淡化未激活窗口的选中色带，保留高对比度主题中的系统选中色。
pub(in crate::explorer) fn file_selection_background(
    selected: bool,
    window_active: bool,
    hovered: bool,
    tokens: &cabin_ui_kit::Tokens,
) -> cabin_ui_kit::Rgba {
    if selected {
        if window_active {
            tokens.palette.row_selected
        } else {
            tokens.palette.row_selected_inactive
        }
    } else if hovered {
        tokens.palette.row_hover
    } else {
        cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
    }
}

/// 名称列：图标 + 文件名。
///
/// 用 `Grid` 而不是横向 `StackPanel`：`StackPanel` 给子元素无限宽度，
/// `TextTrimming` 就没有可裁的边界，长名字会直接溢出到"修改日期"列下面。
/// 打开项目复选框时在最左边多一列（勾选状态与选中集合同步）。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn name_cell(
    row: &Row,
    text_color: windows_reactor::Color,
    tokens: &cabin_ui_kit::Tokens,
    icon_side: f64,
    left_pad: f64,
    icon_gap: f64,
    show_checkbox: bool,
    check_glyph: char,
) -> View {
    let icon = icon_element(row, icon_side, tokens);
    let text = TextBlock::new()
        .text(&row.name)
        .font_family(tokens.font_ui)
        .font_size(tokens.file_font_size)
        .foreground(text_color)
        .text_trimming(TextTrimming::CharacterEllipsis)
        .max_lines(1)
        .vertical_alignment(VerticalAlignment::Center);

    let grid: View = if show_checkbox {
        Grid::new()
            .columns([
                GridLength::Pixel(tokens.checkbox_size + icon_gap),
                GridLength::Pixel(icon_side + icon_gap),
                GridLength::STAR,
            ])
            .children(vec![
                Border::new()
                    .grid_column(0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(checkbox_element(row.selected, check_glyph, tokens))
                    .into(),
                Border::new().grid_column(1).content(icon).into(),
                Border::new().grid_column(2).content(text).into(),
            ])
            .into()
    } else {
        Grid::new()
            .columns([
                GridLength::Pixel(icon_side + icon_gap),
                GridLength::STAR,
            ])
            .children(vec![
                icon,
                Border::new().grid_column(1).content(text).into(),
            ])
            .into()
    };

    Border::new()
        .grid_column(0)
        .padding(Thickness::new(left_pad, 0.0, 0.0, 0.0))
        .content(grid)
        .into()
}

/// 行首项目复选框：选中画强调色底 + 勾，未选中只留 1px 边框。
pub(in crate::explorer) fn checkbox_element(checked: bool, glyph: char, tokens: &cabin_ui_kit::Tokens) -> View {
    let content: View = if checked {
        FontIcon::new()
            .glyph(glyph.to_string())
            .font_size(tokens.checkbox_size * 0.8)
            .foreground(color(tokens.palette.text_on_accent))
            .horizontal_alignment(HorizontalAlignment::Center)
            .vertical_alignment(VerticalAlignment::Center)
            .into()
    } else {
        Border::new().into()
    };
    Border::new()
        .width(tokens.checkbox_size)
        .height(tokens.checkbox_size)
        .background(color(if checked {
            tokens.palette.accent
        } else {
            cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
        }))
        .border_brush(color(tokens.palette.control_border))
        .border_thickness(Thickness::uniform(1.0))
        .content(content)
        .into()
}

/// 「内容」视图的一行：32px 图标 + 名称 + 日期 / 类型 / 大小（没有列头）。
///
/// 元数据列按详细信息列宽的 3/4 收缩：内容视图一列只有 430 DIP，
/// 直接套详细信息宽度会把名称列挤没。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn content_row_content(
    row: &Row,
    primary: windows_reactor::Color,
    secondary: windows_reactor::Color,
    tokens: &cabin_ui_kit::Tokens,
    icon_side: f64,
    left_pad: f64,
    icon_gap: f64,
    show_checkbox: bool,
    check_glyph: char,
) -> View {
    let icon = icon_element(row, icon_side, tokens);
    let name = Border::new().content(
        TextBlock::new()
            .text(&row.name)
            .font_family(tokens.font_ui)
            .font_size(tokens.file_font_size)
            .foreground(primary)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
            .vertical_alignment(VerticalAlignment::Center),
    );

    const METADATA_SCALE: f64 = 0.75;
    let mut columns: Vec<GridLength> = Vec::new();
    let mut children: Vec<View> = Vec::new();
    let mut column = 0i32;
    if show_checkbox {
        columns.push(GridLength::Pixel(tokens.checkbox_size + icon_gap));
        children.push(
            Border::new()
                .grid_column(0)
                .vertical_alignment(VerticalAlignment::Center)
                .content(checkbox_element(row.selected, check_glyph, tokens))
                .into(),
        );
        column = 1;
    }
    columns.push(GridLength::Pixel(icon_side + icon_gap));
    children.push(Border::new().grid_column(column).content(icon).into());
    column += 1;
    columns.push(GridLength::STAR);
    children.push(name.grid_column(column).into());
    column += 1;
    for (text, width, color) in [
        (
            &row.date,
            tokens.col_date_width * METADATA_SCALE,
            secondary,
        ),
        (
            &row.kind,
            tokens.col_type_width * METADATA_SCALE,
            secondary,
        ),
        (
            &row.size,
            tokens.col_size_width * METADATA_SCALE,
            secondary,
        ),
    ] {
        columns.push(GridLength::Pixel(width));
        children.push(cell(text, column, color, false, tokens));
        column += 1;
    }

    Border::new()
        .grid_column(0)
        .padding(Thickness::new(left_pad, 0.0, 0.0, 0.0))
        .content(Grid::new().columns(columns).children(children))
        .into()
}

use super::*;
use cabin_ui_kit::tokens::IconCellLayout;

/// 图标元素：已取到就画 PNG，没取到就留同尺寸占位。
///
/// 位图是按超采样取的，缩到 DIP 尺寸时才不会糊；占位保证切目录时文字不左右跳。
pub(in crate::explorer) fn icon_element(row: &Row, side: f64, tokens: &cabin_ui_kit::Tokens) -> View {
    let art = match &row.icon {
        Some(png) => Image::new()
            .source_data(EncodedImage::new(Arc::clone(png)))
            .width(side)
            .height(side)
            .stretch(Stretch::Uniform)
            .horizontal_alignment(HorizontalAlignment::Center)
            .vertical_alignment(VerticalAlignment::Center)
            .into(),
        None => Border::new()
            .width(side)
            .height(side)
            .horizontal_alignment(HorizontalAlignment::Center)
            .vertical_alignment(VerticalAlignment::Center)
            .into(),
    };
    cloud_badge(row, side, tokens, art)
}

/// 在视图层叠加，不能把某一个文件的状态写进按扩展名共享的图标缓存。
pub(in crate::explorer) fn cloud_badge(row: &Row, side: f64, tokens: &cabin_ui_kit::Tokens, art: View) -> View {
    use cabin_core::entry::CloudState;
    let Some(state) = row.cloud else { return art };
    let icon = match state {
        CloudState::OnlineOnly => IconRef::Cloud,
        CloudState::NotReady | CloudState::Partial | CloudState::PinPending => IconRef::Refresh,
        CloudState::Local | CloudState::Pinned => IconRef::Check,
    };
    let edge = (side / 2.0 + tokens.hairline_width).min(tokens.checkbox_size);
    let pinned = state == CloudState::Pinned;
    let badge = Border::new()
        .width(edge)
        .height(edge)
        .horizontal_alignment(HorizontalAlignment::Right)
        .vertical_alignment(VerticalAlignment::Bottom)
        .background(color(if pinned { tokens.palette.accent } else { tokens.palette.list }))
        .content(FontIcon::new()
            .glyph(cabin_ui_kit::glyph(icon).mdl2.to_string())
            .font_size(edge - tokens.hairline_width)
            .foreground(color(if pinned { tokens.palette.text_on_accent } else { tokens.palette.accent })))
        .tooltip(tr(state.label()));
    Grid::new().width(side).height(side)
        .horizontal_alignment(HorizontalAlignment::Center)
        .vertical_alignment(VerticalAlignment::Center)
        .children((art, badge)).into()
}

/// 图标格子当前的视觉状态。全部由 `core.selection` / 悬停决定，格子自己不做判断。
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::explorer) struct IconCellState {
    pub(in crate::explorer) selected: bool,
    pub(in crate::explorer) focused: bool,
    pub(in crate::explorer) window_active: bool,
    pub(in crate::explorer) hovered: bool,
    pub(in crate::explorer) drop_hovered: bool,
    pub(in crate::explorer) cut: bool,
    /// 项目复选框是否勾选（与 `selected` 同步，单独留字段是为了让视图不自己推断）。
    pub(in crate::explorer) checked: bool,
    /// 「查看 → 项目复选框」是否打开。
    pub(in crate::explorer) show_checkbox: bool,
    pub(in crate::explorer) check_glyph: char,
    /// 该格子在列表里的位置（0 起序号，总数），只用于无障碍帮助文本。
    pub(in crate::explorer) position: (usize, usize),
}

/// 图标格子的事件回调。格子不需要列表的框选采样。
pub(in crate::explorer) struct IconCellEvents {
    pub(in crate::explorer) press: Callback<PointerEventInfo>,
    pub(in crate::explorer) released: Callback<PointerEventInfo>,
    pub(in crate::explorer) enter: Callback<PointerEventInfo>,
    pub(in crate::explorer) exit: Callback<PointerEventInfo>,
    pub(in crate::explorer) drag_items: Option<DragItems>,
    /// 目录格子作为拖入目标的回调；文件格子为 `None`。
    pub(in crate::explorer) drop: Option<RowDrop>,
    /// 这一格正在就地重命名时的编辑参数；其余格子为 `None`。
    pub(in crate::explorer) edit: Option<RowEdit>,
}

/// 图标格子里的就地改名框。
///
/// 与行内编辑共用 `Tokens::rename_*`：白底、1px 深色边框、高度矮一行、只选主干。
/// 宽度固定为格子内宽——格子里没有名称列可以"贴着名字长"，原生在大图标视图里
/// 也是固定宽度（约等于格子宽）。
pub(in crate::explorer) fn icon_rename_box(
    edit: &RowEdit,
    width: f64,
    alignment: TextAlignment,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let submit = edit.on_submit.clone();
    let cancel = edit.on_cancel.clone();
    let on_key = RoutedCallback::new(move |info: KeyEventInfo| match info.key {
        VirtualKey::ENTER => {
            submit.call(());
            true
        }
        VirtualKey::ESCAPE => {
            cancel.call(());
            true
        }
        _ => false,
    });
    let inset_pull = (tokens.rename_edit_inset - tokens.rename_box_inset).max(0.0);
    Border::new()
        .width(width)
        .height(tokens.rename_box_height)
        .background(color(tokens.palette.list))
        .border_brush(color(if tokens.family.is_win11() {
            tokens.palette.focus
        } else {
            tokens.palette.text_primary
        }))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
        .horizontal_alignment(HorizontalAlignment::Center)
        .on_pointer_pressed(edit.on_press.clone())
        .on_preview_key_down(on_key)
        .on_lost_focus(edit.on_blur.clone())
        .content(
            TextBox::new()
                .text(&edit.draft)
                .accepts_return(false)
                .min_height(0.0)
                .height(tokens.rename_edit_height)
                .text_alignment(alignment)
                .vertical_alignment(VerticalAlignment::Center)
                .margin(Thickness::new(-inset_pull, 0.0, -inset_pull, 0.0))
                .border_thickness(Thickness::uniform(0.0))
                .background(color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0)))
                .resource_overrides(cabin_ui_kit::text_box_overrides(tokens))
                .element_ref(&edit.reference)
                .on_text_changed(edit.on_draft.clone()),
        )
        .into()
}

/// 图标 / 平铺视图的一格：固定格子尺寸（网格按它换行），图标 + 名称。
///
/// 选中画浅蓝圆角块 + 焦点边框，与自绘行同一套 token；**不画勾选角标**——原生
/// 大图标视图只画底色，复选框是「查看 → 项目复选框」单独打开的。
pub(in crate::explorer) fn icon_cell_view(
    row: &Row,
    tokens: &cabin_ui_kit::Tokens,
    layout: IconCellLayout,
    state: IconCellState,
    events: IconCellEvents,
) -> Border {
    let IconCellLayout {
        mode,
        network,
        width: cell_w,
        height: cell_h,
        icon_side,
        gutter,
        padding,
    } = layout;
    let win11 = tokens.family.is_win11();
    let device_tile = network && mode == ViewMode::Tiles;
    let width = cell_w - gutter * 2.0;
    let height = cell_h - gutter * 2.0;
    // 同一排图标和宽高各异的缩略图共用底线，名称的位置不随图片比例跳动。
    let icon = if network && row.icon.is_none() {
        // 设备提供程序取图失败时也保留图标位，不能回退成普通黄色文件夹。
        cabin_ui_kit::ribbon_icon(cabin_ui_kit::RibbonIcon::Computer, true, icon_side, tokens)
    } else if win11 && mode != ViewMode::Tiles {
        let art = row.icon.as_ref().map(|png| {
            Image::new()
                .source_data(EncodedImage::new(Arc::clone(png)))
                .max_width(icon_side)
                .max_height(icon_side)
                .stretch(Stretch::Uniform)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Bottom)
        });
        let slot = Border::new().width(icon_side).height(icon_side)
            .horizontal_alignment(HorizontalAlignment::Center);
        let art = match art {
            Some(art) => slot.content(art).into(),
            None => slot.into(),
        };
        cloud_badge(row, icon_side, tokens, art)
    } else {
        icon_element(row, icon_side, tokens)
    };
    let focused = state.window_active && state.focused;
    let selected = state.selected || focused;
    let selection_ink = win11 && tokens.high_contrast && selected;
    let text_color = color(if selection_ink {
        tokens.palette.text_on_accent
    } else if state.cut {
        tokens.palette.text_disabled
    } else {
        tokens.palette.text_primary
    });
    let secondary = color(if selection_ink {
        tokens.palette.text_on_accent
    } else if state.cut {
        tokens.palette.text_disabled
    } else {
        tokens.palette.text_secondary
    });
    let text_alignment = if mode == ViewMode::Tiles {
        TextAlignment::Left
    } else {
        TextAlignment::Center
    };
    let inner_width = width - (padding + tokens.hairline_width) * 2.0;
    let name_width = if mode == ViewMode::Tiles {
        inner_width - icon_side - tokens.icon_gap
    } else {
        inner_width
    };
    // 就地改名：把名字换成原生那样的白底 1px 边框输入框（与行内编辑同一套参数）。
    let name: View = match events.edit.as_ref() {
        Some(edit) => icon_rename_box(
            edit,
            name_width,
            text_alignment,
            tokens,
        ),
        None => {
            let label = TextBlock::new()
                .text(&row.name)
                .font_family(tokens.font_ui)
                .font_size(tokens.file_font_size)
                .foreground(text_color)
                .text_alignment(text_alignment)
                .text_trimming(TextTrimming::CharacterEllipsis);
            if mode == ViewMode::Tiles {
                label.text_wrapping(if win11 { TextWrapping::Wrap } else { TextWrapping::NoWrap })
                    .max_lines(2)
                    .into()
            } else {
                label.max_width(name_width)
                    .line_height(tokens.icon_name_line_height())
                    .text_wrapping(TextWrapping::Wrap)
                    .max_lines(cabin_ui_kit::Tokens::ICON_NAME_LINES)
                    .into()
            }
        }
    };

    let content: View = if device_tile {
        // 设备不显示文件大小。限制名称列宽，长设备名不能伸进下一列。
        Grid::new()
            .columns([GridLength::Pixel(icon_side), GridLength::STAR])
            .column_spacing(tokens.icon_gap)
            .vertical_alignment(VerticalAlignment::Center)
            .children((
                icon,
                Border::new()
                    .grid_column(1)
                    .vertical_alignment(VerticalAlignment::Top)
                    .padding(Thickness::new(0.0, tokens.icon_gap, 0.0, 0.0))
                    .content(name),
            ))
            .into()
    } else if mode == ViewMode::Tiles {
        // 平铺：图标在左，名称 + 大小在右。
        let labels = StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .children((
                name,
                TextBlock::new()
                    .text(&row.size)
                    .font_family(tokens.font_ui)
                    .font_size(tokens.font_size_secondary)
                    .foreground(secondary),
            ));
        if win11 {
            Grid::new()
                .columns([GridLength::Pixel(icon_side), GridLength::STAR])
                .column_spacing(tokens.icon_gap)
                .vertical_alignment(VerticalAlignment::Center)
                .children((icon, labels.grid_column(1)))
                .into()
        } else {
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(tokens.icon_gap)
                .vertical_alignment(VerticalAlignment::Center)
                .children((icon, labels))
                .into()
        }
    } else {
        StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .vertical_alignment(VerticalAlignment::Top)
            .children((icon, name))
            .into()
    };

    let background = file_selection_background(
        selected, state.window_active, state.hovered || state.drop_hovered, tokens,
    );
    let border = if state.drop_hovered && !focused {
        tokens.palette.accent
    } else {
        row_selection_border(focused, tokens)
    };
    // 复选框浮在格子左上角：原生大图标视图把勾选框压在图标区域上，不占额外一行。
    let content: View = if state.show_checkbox {
        Grid::new()
            .children((
                content,
                Border::new()
                    .horizontal_alignment(HorizontalAlignment::Left)
                    .vertical_alignment(VerticalAlignment::Top)
                    .content(checkbox_element(
                        state.checked,
                        state.check_glyph,
                        tokens,
                    )),
            ))
            .into()
    } else {
        content
    };
    let cell = Border::new()
        .width(width)
        .height(height)
        .margin(Thickness::uniform(gutter))
        .background(color(background))
        .border_brush(color(border))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
        .padding(Thickness::uniform(padding))
        .on_pointer_pressed(events.press)
        .on_pointer_released(events.released)
        .on_pointer_entered(events.enter)
        .on_pointer_exited(events.exit)
        .automation_name(row_automation_name(row))
        // 自绘行没有 ListItem 角色：把「这是列表项、第几项」写进帮助文本，Narrator 会念出来。
        .automation_help_text(row_help_text(state.position))
        // 改名时不拖：拖动会与输入框的选区手势打架。
        .can_drag(NATIVE_DRAG && events.drag_items.is_some() && events.edit.is_none())
        .drag_items(events.drag_items)
        .content(content);
    // 目录格子接受拖入；文件格子不挂 target，拖上去会冒泡到列表背景（落当前目录）。
    match events.drop {
        Some(drop) => cell
            .drop_policy(drop.policy)
            .on_drop(drop.on_drop)
            .on_drag_enter(drop.on_enter)
            .on_drag_leave(drop.on_leave),
        None => cell,
    }
}

pub(in crate::explorer) fn cell(
    text: &str,
    column: i32,
    text_color: windows_reactor::Color,
    right_align: bool,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    Border::new()
        .grid_column(column)
        .padding(Thickness::xy(tokens.details_column_padding, 0.0))
        .content(
            TextBlock::new()
                .text(text)
                .font_family(tokens.font_ui)
                .font_size(tokens.file_font_size)
                .text_alignment(if right_align {
                    TextAlignment::Right
                } else {
                    TextAlignment::Left
                })
                .foreground(text_color)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(1)
                .vertical_alignment(VerticalAlignment::Center),
        )
        .into()
}

/// 生成与选中、悬停无关的行数据。普通目录缓存整份快照，搜索只格式化实现的行。
pub(in crate::explorer) fn listing_row(
    entry: &Entry,
    format: RowCacheKey,
    icons: &LoadedIcons,
) -> Row {
    let size = |bytes: u64, is_dir: bool| {
        if format.compact_sizes {
            format::size_column(bytes, is_dir, format.auto_size_units)
        } else {
            format::size(bytes, is_dir)
        }
    };
    Row {
        name: display_name(entry, format.show_extensions).into(),
        group: None,
        date: format::timestamp(entry.mtime).into(),
        created: if format.show_created { format::timestamp(entry.ctime).into() } else { "".into() },
        accessed: if format.show_accessed { format::timestamp(entry.atime).into() } else { "".into() },
        attributes: if format.show_attributes {
            display_attributes(&cabin_core::entry::attributes_text(entry.attrs)).into()
        } else {
            "".into()
        },
        kind: format::entry_kind(entry).into(),
        // 回收站的目录项有自己的删除时大小，零字节也要显示为 0 KB。
        size: size(entry.size, (entry.is_dir && *entry.parent != EntryId::RecycleBin)
            || entry.network.is_some()).into(),
        path: if format.show_path {
            entry.parent.as_path().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default().into()
        } else {
            "".into()
        },
        tags: entry.tags.as_deref().unwrap_or_default().into(),
        authors: entry.authors.as_deref().unwrap_or_default().into(),
        title: entry.title.as_deref().unwrap_or_default().into(),
        taken: format::timestamp(entry.date_taken).into(),
        rating: format::rating(entry.rating).into(),
        copyright: entry.copyright.as_deref().unwrap_or_default().into(),
        artist: entry.artist.as_deref().unwrap_or_default().into(),
        album: entry.album.as_deref().unwrap_or_default().into(),
        duration: format::duration(entry.duration).into(),
        comments: entry.comments.as_deref().unwrap_or_default().into(),
        subject: entry.subject.as_deref().unwrap_or_default().into(),
        extras: entry.extras.clone(),
        origin: entry.original_location.as_deref().unwrap_or_default().into(),
        deleted: format::timestamp(entry.date_deleted).into(),
        sharing: entry.sharing.clone(),
        cloud: entry.cloud,
        id: Some(entry.id.clone()),
        selected: false,
        focused: false,
        hovered: false,
        editing: false,
        collapsed: false,
        cut: false,
        drop_hovered: false,
        dest: entry.is_dir.then(|| entry.id.clone()),
        icon: icons.get(entry).map(|cached| Arc::clone(&cached.png)),
    }
}


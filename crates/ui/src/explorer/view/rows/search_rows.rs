use super::*;

pub(in crate::explorer) const SEARCH_NAME_SHARE: f64 = 3.8;
pub(in crate::explorer) const SEARCH_TYPE_SHARE: f64 = 2.0;
pub(in crate::explorer) const SEARCH_DATE_SHARE: f64 = 3.5;

pub(in crate::explorer) fn search_name_width(width: f64, tokens: &cabin_ui_kit::Tokens, icon: f64, checkbox: bool) -> f64 {
    let checkbox_room = if checkbox { tokens.checkbox_size + tokens.icon_gap } else { 0.0 };
    let text_width = (width
        - tokens.scroll_overlay_gutter()
        - tokens.search_result_inset
        - icon
        - checkbox_room
        - tokens.icon_gap * 3.0)
        .max(0.0);
    text_width * (SEARCH_NAME_SHARE + SEARCH_TYPE_SHARE)
        / (SEARCH_NAME_SHARE + SEARCH_TYPE_SHARE + SEARCH_DATE_SHARE)
}

/// 搜索结果的第二行保留所在目录，右侧类型、日期和大小对齐。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn search_row_content(
    row: &Row,
    primary: windows_reactor::Color,
    secondary: windows_reactor::Color,
    tokens: &cabin_ui_kit::Tokens,
    icon_side: f64,
    name_width: f64,
    checkbox: Option<char>,
    edit: Option<&RowEdit>,
    query: Option<&Query>,
) -> View {
    let name = match edit {
        Some(edit) => icon_rename_box(
            edit,
            rename_box_width(&edit.draft, name_width, tokens),
            TextAlignment::Left,
            tokens,
        ),
        None => search_result_name(&row.name, query, name_width, primary, tokens),
    };
    let checkbox_width = checkbox.map_or(0.0, |_| tokens.checkbox_size + tokens.icon_gap);
    let checkbox: View = checkbox.map_or_else(
        || Border::new().into(),
        |glyph| checkbox_element(row.selected, glyph, tokens),
    );
    let metadata = |text: &str| {
        TextBlock::new()
            .text(text)
            .font_family(tokens.font_ui)
            .font_size(tokens.font_size_secondary)
            .foreground(secondary)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
            .vertical_alignment(VerticalAlignment::Center)
    };
    let kind = tr_fill("类型: {}", &[&row.kind]);
    let date = if !row.date.is_empty() {
        tr_fill("修改日期: {}", &[&row.date])
    } else {
        Default::default()
    };
    let size = if !row.size.is_empty() {
        tr_fill("大小: {}", &[&row.size])
    } else {
        Default::default()
    };

    Border::new()
        .border_brush(color(tokens.palette.divider))
        .border_thickness(Thickness::new(0.0, 0.0, 0.0, tokens.hairline_width))
        .padding(Thickness::new(tokens.search_result_inset, 0.0, 0.0, 0.0))
        .content(
            Grid::new()
                .columns([
                    GridLength::Pixel(checkbox_width),
                    GridLength::Pixel(icon_side + tokens.icon_gap),
                    GridLength::STAR,
                ])
                .children((
                    Border::new().vertical_alignment(VerticalAlignment::Center).content(checkbox),
                    Border::new().grid_column(1).content(icon_element(row, icon_side, tokens)),
                    Grid::new()
                        .grid_column(2)
                        .columns([
                            GridLength::Star(SEARCH_NAME_SHARE),
                            GridLength::Star(SEARCH_TYPE_SHARE),
                            GridLength::Star(SEARCH_DATE_SHARE),
                        ])
                        .rows([GridLength::Auto, GridLength::Auto])
                        .column_spacing(tokens.icon_gap)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            Border::new()
                                .grid_column_span(2)
                                .horizontal_alignment(if edit.is_some() { HorizontalAlignment::Left } else { HorizontalAlignment::Stretch })
                                .content(name),
                            metadata(&date).grid_column(2),
                            metadata(&row.path).foreground(primary).grid_row(1),
                            metadata(&kind).grid_row(1).grid_column(1),
                            metadata(&size).grid_row(1).grid_column(2),
                        )),
                )),
        )
        .into()
}

pub(in crate::explorer) fn search_result_name(
    name: &str,
    query: Option<&Query>,
    width: f64,
    ink: windows_reactor::Color,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let text = |label: &str| {
        TextBlock::new()
            .text(label)
            .font_family(tokens.font_ui)
            .font_size(tokens.search_result_name_size)
            .foreground(ink)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
            .vertical_alignment(VerticalAlignment::Center)
    };
    let Some((query, (fill, outline))) = query.zip(tokens.search_match_colors()) else {
        return text(name).into();
    };
    let folded = name.to_lowercase();
    let Some((prefix, matched, suffix)) = query.terms()
        .filter_map(|term| search_name_parts(name, &folded, term))
        .min_by_key(|(prefix, matched, _)| (prefix.len(), std::cmp::Reverse(matched.len())))
    else {
        return text(name).into();
    };
    // 拆开的文本在极窄视口无法一起省略，此时保留单块标签的自然截断行为。
    if estimate_text_width(prefix, tokens.search_result_name_size)
        + estimate_text_width(matched, tokens.search_result_name_size)
        > width
    {
        return text(name).into();
    }
    Grid::new()
        .columns([GridLength::Auto, GridLength::Auto, GridLength::STAR])
        .children((
            text(prefix),
            Border::new()
                .grid_column(1)
                .background(color(fill))
                .border_brush(color(outline))
                .border_thickness(Thickness::uniform(tokens.hairline_width))
                .corner_radius(CornerRadius::uniform(tokens.corner_radius))
                .content(text(matched)),
            text(suffix).grid_column(2),
        ))
        .into()
}

pub(in crate::explorer) fn search_name_parts<'a>(name: &'a str, folded: &str, folded_literal: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let (start, _) = folded.match_indices(folded_literal).next()?;
    let end = start + folded_literal.len();
    // Unicode 小写转换可能改变字节数。确认映回去的原始片段后再取字节边界。
    let matched = name.get(start..end)?;
    (matched.to_lowercase() == folded_literal).then(|| (&name[..start], matched, &name[end..]))
}

/// 名称列的编辑态：图标仍在，文字换成原生那样的窄输入框。
///
/// 原生的样子很具体：白底、1px 深色边框、宽**贴着文件名**（打字时跟着变宽）、
/// 高度比行高矮一档、文字垂直居中；名字是全选状态，直接打字即替换。
///
/// 0.108 的 `TextBox` 撑不到这么矮：它自带「上 5 下 6 内边距 + 14px 字号」，高度
/// 低于 30 就开始裁字（之前的 bug 就是 19px 的框里只露出半行字）。Reactor 改不了
/// `TextBox.Padding`，所以分两层做：
/// - 视觉框由 `Border` 画（`rename_box_height`），宽度按文字估计值走；
/// - 输入框比框高一圈（`rename_edit_height`）并垂直居中，多出来的部分透明；
///   左右用负 margin 抵掉模板的 10px 内边距，文字才落在离边框 3px 的位置。
///
/// 用 `Border` 包一层还因为 `TextBox` 自己不带键盘 / 失焦事件：
/// `PreviewKeyDown` 是隧道式的，祖先先于输入框收到 Enter / Esc。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn edit_name_cell(
    tokens: &cabin_ui_kit::Tokens,
    icon_side: f64,
    left_pad: f64,
    icon_gap: f64,
    available: f64,
    row: &Row,
    edit: &RowEdit,
    checkbox: Option<char>,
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

    // 模板内边距抵成 `rename_box_inset`：负值把输入框的外框往外拉，文字才会跟着往外。
    let inset_pull = (tokens.rename_edit_inset - tokens.rename_box_inset).max(0.0);
    let checkbox_width = checkbox.map_or(0.0, |_| tokens.checkbox_size + icon_gap);
    let remaining = if tokens.family.is_win11() {
        // 宽度从文件名起点算起，改长时仍留在名称列内。
        (available - left_pad - checkbox_width - icon_side - icon_gap - tokens.hairline_width)
            .max(0.0)
    } else {
        available
    };
    let checkbox = checkbox.map_or_else(
        || Border::new().into(),
        |glyph| checkbox_element(row.selected, glyph, tokens),
    );
    Border::new()
        .grid_column(0)
        .padding(Thickness::new(left_pad, 0.0, 0.0, 0.0))
        .content(
            Grid::new()
                .columns([
                    GridLength::Pixel(checkbox_width),
                    GridLength::Pixel(icon_side + icon_gap),
                    GridLength::STAR,
                ])
                .children((
                    Border::new()
                        .vertical_alignment(VerticalAlignment::Center)
                        .content(checkbox),
                    Border::new()
                        .grid_column(1)
                        .content(icon_element(row, icon_side, tokens)),
                    Border::new()
                        .grid_column(2)
                        .width(rename_box_width(&edit.draft, remaining, tokens))
                        .height(tokens.rename_box_height)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .vertical_alignment(VerticalAlignment::Center)
                        .background(color(tokens.palette.list))
                        .border_brush(color(if tokens.family.is_win11() {
                            tokens.palette.focus
                        } else {
                            tokens.palette.text_primary
                        }))
                        .border_thickness(Thickness::uniform(tokens.hairline_width))
                        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
                        .on_pointer_pressed(edit.on_press.clone())
                        .on_preview_key_down(on_key)
                        .on_lost_focus(edit.on_blur.clone())
                        .content(
                            TextBox::new()
                                .text(&edit.draft)
                                .accepts_return(false)
                                // 输入框自带的最小高度是 32，不放开就又是一个"半行字"。
                                .min_height(0.0)
                                .height(tokens.rename_edit_height)
                                .vertical_alignment(VerticalAlignment::Center)
                                .margin(Thickness::new(-inset_pull, 0.0, -inset_pull, 0.0))
                                .border_thickness(Thickness::uniform(0.0))
                                .background(color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0)))
                                .resource_overrides(cabin_ui_kit::text_box_overrides(tokens))
                                .element_ref(&edit.reference)
                                .on_text_changed(edit.on_draft.clone()),
                        ),
                )),
        )
        .into()
}

/// 行内重命名框的宽度：贴着文字走，最多撑到名称列右边缘。
///
/// 原生就是这样——框跟着名字变宽，打字时一起长。0.108 没有文字测量 API，
/// 用 `estimate_text_width` 的近似值（与列表列宽估算同一套），误差只影响右侧那几个像素。
pub(in crate::explorer) fn rename_box_width(text: &str, available: f64, tokens: &cabin_ui_kit::Tokens) -> f64 {
    let text_width = estimate_text_width(text, tokens.file_font_size);
    let min = tokens.rename_box_min_width.min(available);
    let width = text_width + tokens.rename_box_inset * 2.0 + tokens.rename_box_caret_room;
    width.clamp(min, available.max(min))
}

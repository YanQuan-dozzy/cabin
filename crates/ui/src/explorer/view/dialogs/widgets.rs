use super::*;

pub(in crate::explorer) fn share_fallback_details(name: Option<&str>, reason: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    let mut rows = Vec::new();
    if let Some(name) = name {
        rows.push(
            TextBlock::new()
                .text(name)
                .font_size(tokens.font_size_ui)
                .font_weight(FontWeight::SEMI_BOLD)
                .foreground(color(tokens.palette.text_primary))
                .text_wrapping(TextWrapping::Wrap)
                .into(),
        );
    }
    rows.push(
        TextBlock::new()
            .text(reason)
            .font_size(tokens.font_size_ui)
            .foreground(color(tokens.palette.text_secondary))
            .text_wrapping(TextWrapping::Wrap)
            .into(),
    );
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children(rows)
        .into()
}

/// 表单里的一格。`Grid` 的子项默认排在第 0 列，因此这里显式指定列。
pub(in crate::explorer) fn form_field(control: impl Into<View>, column: i32) -> View {
    Border::new().grid_column(column).content(control).into()
}

/// 详细信息列的最小宽度：表头文字 + 单元格左右内边距（与 `cell` 一致）。
///
/// 内容比表头短时也要能完整显示「修改日期」这类标签，否则双击自动列宽会把列缩到看不清。
/// 详细信息窗格的一行「标签：值」。标签固定宽度，值截断。
pub(in crate::explorer) fn details_pair(label: &str, value: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    let label = tr(label);
    details_field(label, details_value(value, tokens), tokens.details_label_width, tokens)
}

pub(in crate::explorer) fn details_value(value: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    TextBlock::new()
        .text(value)
        .font_size(tokens.font_size_secondary)
        .foreground(color(tokens.palette.text_primary))
        .text_trimming(TextTrimming::CharacterEllipsis)
        .max_lines(1)
        .into()
}

pub(in crate::explorer) fn details_field(
    label: &str,
    value: View,
    label_width: f64,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    Grid::new()
        .columns([GridLength::Pixel(label_width), GridLength::STAR])
        .children((
            TextBlock::new()
                .text(format!("{}:", tr(label)))
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(1),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(value),
        ))
        .into()
}

/// 属性对话框的键值表。左侧标签列宽来自 token，长值自动换行。
pub(in crate::explorer) fn property_rows(items: &[PropertyItem], tokens: &cabin_ui_kit::Tokens) -> View {
    let mut rows: Vec<View> = Vec::with_capacity(items.len());
    for item in items {
        rows.push(
            Grid::new()
                .columns([
                    GridLength::Pixel(tokens.property_label_width),
                    GridLength::STAR,
                ])
                .children((
                    Border::new().grid_column(0).content(
                        TextBlock::new()
                            .text(item.key.label())
                            .text_wrapping(TextWrapping::Wrap)
                            .font_size(tokens.font_size_ui)
                            .foreground(color(tokens.palette.text_secondary)),
                    ),
                    Border::new().grid_column(1).content(
                        TextBlock::new()
                            .text(property_text(&item.value))
                            .font_size(tokens.font_size_ui)
                            .foreground(color(tokens.palette.text_primary))
                            .text_wrapping(TextWrapping::Wrap),
                    ),
                ))
                .into(),
        );
    }
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children(rows)
        .into()
}

pub(in crate::explorer) fn property_text(value: &PropValue) -> String {
    match value {
        PropValue::Text(text) => text.clone(),
        PropValue::Integer(number) => number.to_string(),
        PropValue::Size(bytes) => format::size(*bytes, false),
        PropValue::Time(time) => {
            let text = format::timestamp(*time);
            if text.is_empty() {
                "—".to_string()
            } else {
                text
            }
        }
        PropValue::Flag(flag) => {
            if *flag {
                tr("是").to_string()
            } else {
                tr("否").to_string()
            }
        }
        PropValue::Empty => "—".to_string(),
    }
}

/// 平台无关的文档模型 → `RichTextBlock` 的段落。
///
/// 每个 run 都是独立对象，所以段落数上限（`preview::MAX_PARAGRAPHS`）要在这里生效之前
/// 就截断；`RichText` 持有的是 `Rc<Vec<..>>`，`view()` 里再克隆一次不会复制字符串。
pub(in crate::explorer) fn rich_text(doc: &PreviewDoc) -> RichText {
    RichText::new(doc.paragraphs.iter().map(|paragraph| {
        RichTextParagraph::new(paragraph.inlines.iter().map(|inline| match inline {
            PreviewInline::Run {
                text,
                bold,
                italic,
            } => RichTextInline::Run(RichTextRun {
                text: text.clone(),
                is_bold: *bold,
                is_italic: *italic,
            }),
            PreviewInline::LineBreak => RichTextInline::LineBreak,
        }))
    }))
}

pub(in crate::explorer) fn static_text(text: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    TextBlock::new()
        .text(tr(text))
        .text_wrapping(TextWrapping::Wrap)
        .font_size(tokens.font_size_secondary)
        .foreground(color(tokens.palette.text_secondary))
        .vertical_alignment(VerticalAlignment::Center)
        .into()
}

/// 「选择详细信息」的列清单。
///
/// 每行是「列名 + 显示/隐藏 + ↑ / ↓」。名称列固定第一且不可隐藏（原生也置灰）；
/// 隐藏的列排在清单末尾，勾上之后按出厂顺序插回原位——这一点由 `ColumnSet` 保证，
/// 视图只管把当前状态画出来。
pub(in crate::explorer) fn columns_dialog_view(
    draft: &ColumnSet,
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    let sender = context.sender();
    let on_edit = |edit: ColumnEdit| {
        sender.callback(move |_: PointerEventInfo| Msg::ColumnEdit(edit))
    };

    let mut rows: Vec<View> = Vec::with_capacity(ColumnSet::ALL.len() + 1);
    for column in draft.dialog_order() {
        let shown = draft.contains(column);
        let chips: Vec<View> = if column == ColumnId::Name {
            vec![static_text("始终显示", tokens)]
        } else if shown {
            vec![
                settings_chip(
                    "显示",
                    true,
                    on_edit(ColumnEdit::Toggle(column)),
                    tokens,
                ),
                settings_chip("↑", false, on_edit(ColumnEdit::Up(column)), tokens),
                settings_chip("↓", false, on_edit(ColumnEdit::Down(column)), tokens),
            ]
        } else {
            vec![settings_chip(
                "显示",
                false,
                on_edit(ColumnEdit::Toggle(column)),
                tokens,
            )]
        };
        rows.push(settings_row(column_label(column), chips, tokens));
    }
    rows.push(
        TextBlock::new()
            .text(tr("仅影响详细信息视图；隐藏列不改变排序。"))
            .font_size(tokens.font_size_secondary)
            .foreground(color(tokens.palette.text_secondary))
            .text_wrapping(TextWrapping::Wrap)
            .into(),
    );

    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children(rows)
        .into()
}

/// 「管理集锦」：列出「图片」与用户添加的目录，可加可删。
///
/// 只改草稿：添加文件夹走系统选择器，回到对话框后仍能反悔；点「完成」才落盘重扫。
pub(in crate::explorer) fn gallery_dialog_view(
    draft: &cabin_core::gallery::GalleryRoots,
    pictures: Option<&Path>,
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    let sender = context.sender();
    let mut rows: Vec<View> = Vec::with_capacity(draft.len() + 2);
    if let Some(pictures) = pictures {
        rows.push(gallery_collection_row(
            "图片",
            &pictures.to_string_lossy(),
            None,
            tokens,
        ));
    }
    for (index, path) in draft.paths().iter().enumerate() {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("文件夹");
        let remove = sender.callback(move |_: PointerEventInfo| Msg::GalleryManageRemove(index));
        rows.push(gallery_collection_row(name, &path.to_string_lossy(), Some(remove), tokens));
    }
    if rows.is_empty() {
        rows.push(static_text("还没有可读取的照片文件夹。", tokens));
    }

    let full = draft.len() >= cabin_core::gallery::MAX_COLLECTIONS;
    let mut footer: Vec<View> = Vec::with_capacity(2);
    if full {
        footer.push(static_text(
            &tr_fill(
                "已达到 {} 个集锦的上限，移除一个后才能继续添加。",
                &[&cabin_core::gallery::MAX_COLLECTIONS.to_string()],
            ),
            tokens,
        ));
    } else {
        footer.push(settings_chip(
            &crate::menu::menu_label("添加文件夹…"),
            false,
            sender.callback(|_: PointerEventInfo| Msg::GalleryManageAdd),
            tokens,
        ));
    }
    footer.push(
        TextBlock::new()
            .text(tr("包含所选文件夹及子文件夹中的照片和视频；「图片」始终包含。"))
            .font_size(tokens.font_size_secondary)
            .foreground(color(tokens.palette.text_secondary))
            .text_wrapping(TextWrapping::Wrap)
            .into(),
    );

    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children((
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.hairline_width)
                .children(rows),
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children(footer),
        ))
        .into()
}

/// 集锦清单的一行：名称 + 完整路径，右侧是「移除」（「图片」固定显示「始终包含」）。
pub(in crate::explorer) fn gallery_collection_row(
    name: &str,
    path: &str,
    remove: Option<Callback<PointerEventInfo>>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let labels = StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.hairline_width)
        .children((
            TextBlock::new()
                .text(name)
                .font_size(tokens.font_size_ui)
                .foreground(color(tokens.palette.text_primary))
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(1),
            TextBlock::new()
                .text(path)
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(1),
        ));
    let action: View = match remove {
        Some(remove) => settings_chip("移除", false, remove, tokens),
        None => TextBlock::new()
            .text(tr("始终包含"))
            .font_size(tokens.font_size_secondary)
            .foreground(color(tokens.palette.text_secondary))
            .vertical_alignment(VerticalAlignment::Center)
            .into(),
    };
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(tokens.icon_gap)
        .children((
            labels,
            Border::new()
                .grid_column(1)
                .padding(Thickness::xy(0.0, tokens.icon_gap / 2.0))
                .content(action),
        ))
        .into()
}


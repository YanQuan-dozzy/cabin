use super::*;

/// 「查找重复文件」对话框的正文：进度 / 错误 / 分组表。
pub(in crate::explorer) fn duplicate_results_view(
    state: &crate::explorer::dedupe::DedupeState,
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    let mut rows: Vec<View> = Vec::new();
    rows.push(static_text(
        &format!("{}：{}", tr("扫描位置"), state.root.display()),
        tokens,
    ));
    if let Some(error) = &state.error {
        rows.push(dialog_message(error, tokens));
    } else if state.running() {
        let progress = if state.total > 0 {
            tr_args(
                "已检查 {done} / {total} 个文件",
                &[
                    ("done", &state.done.to_string()),
                    ("total", &state.total.to_string()),
                ],
            )
        } else {
            tr_args("已扫描 {done} 个文件", &[("done", &state.done.to_string())])
        };
        rows.push(dialog_message(&progress, tokens));
        rows.push(static_text("后台扫描中，可随时取消。", tokens));
    } else if let Some(report) = &state.report {
        rows.push(dialog_message(
            &crate::explorer::dedupe::duplicate_summary(report),
            tokens,
        ));
        if report.duplicate_files() > 0 {
            let summary = state.selection.summary(report);
            let hint = if summary.count > 0 {
                tr_args(
                    "已选 {count} 项，可回收 {size}",
                    &[
                        ("count", &summary.count.to_string()),
                        ("size", &crate::format::size(summary.bytes, false)),
                    ],
                )
            } else {
                tr("勾选要删除的副本；建议保留项不会删除。").to_string()
            };
            rows.push(static_text(&hint, tokens));
        }
        let (visible_groups, hidden_groups) =
            crate::explorer::dedupe::group_window(report.groups.len(), state.shown_groups);
        for group in report.groups.iter().take(visible_groups) {
            rows.push(duplicate_group_view(
                group,
                &state.selection,
                state.expanded_groups.contains(&group.keep.path),
                tokens,
                context,
            ));
        }
        if hidden_groups > 0 {
            let sender = context.sender();
            let show_more = sender.callback(|_: ()| Msg::DedupeShowMoreGroups);
            rows.push(
                Button::new()
                    .style(ButtonStyle::Subtle)
                    .content(tr_args(
                        "显示更多组（还有 {count} 组）",
                        &[("count", &hidden_groups.to_string())],
                    ))
                    .on_click(show_more)
                    .into(),
            );
        }
        // 「没找到」与「没读到」是两件事：跳过项必须让用户看见。
        for line in crate::explorer::dedupe::duplicate_skip_lines(report) {
            rows.push(static_text(&line, tokens));
        }
    }
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children(rows)
        .into()
}

/// 一组重复文件：标题行 + 建议保留项 + 候选（可勾选删除，各带「打开所在位置」）。
///
/// 候选默认只显示前几条，其余折叠在「显示其余 N 项」按钮后面；展开后按钮变成「收起」。
/// 折叠只是不再创建行视图，勾选模型仍覆盖整组，展开后可以继续勾选任何副本。
pub(in crate::explorer) fn duplicate_group_view(
    group: &cabin_dedupe::DuplicateGroup,
    selection: &cabin_dedupe::DeletionSelection,
    expanded: bool,
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    let mut rows: Vec<View> = Vec::new();
    rows.push(
        TextBlock::new()
            .text(tr_args(
                "{count} 个文件 · 每个 {size} · 可回收 {reclaimable}",
                &[
                    ("count", &(group.duplicates.len() + 1).to_string()),
                    ("size", &crate::format::size(group.size, false)),
                    ("reclaimable", &crate::format::size(group.reclaimable(), false)),
                ],
            ))
            .font_size(tokens.font_size_ui)
            .foreground(color(tokens.palette.text_primary))
            .text_wrapping(TextWrapping::Wrap)
            .into(),
    );
    rows.push(duplicate_row(&group.keep, true, false, tokens, context));
    let (visible_rows, hidden_rows) =
        crate::explorer::dedupe::row_window(group.duplicates.len(), expanded);
    for file in group.duplicates.iter().take(visible_rows) {
        rows.push(duplicate_row(
            file,
            false,
            selection.is_chosen(&file.path),
            tokens,
            context,
        ));
    }
    if hidden_rows > 0 || (expanded && group.duplicates.len() > crate::explorer::dedupe::DUPLICATE_ROW_PAGE)
    {
        let toggle_path = group.keep.path.clone();
        let toggle = context
            .sender()
            .callback(move |_: ()| Msg::DedupeToggleGroup(toggle_path.clone()));
        let label = if hidden_rows > 0 {
            tr_args("显示其余 {count} 项", &[("count", &hidden_rows.to_string())])
        } else {
            tr("收起").to_string()
        };
        rows.push(
            Button::new()
                .style(ButtonStyle::Subtle)
                .content(label)
                .on_click(toggle)
                .into(),
        );
    }
    Border::new()
        .padding(Thickness::xy(tokens.icon_gap, tokens.icon_gap / 2.0))
        .border_brush(color(tokens.palette.control_border))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .content(
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.hairline_width)
                .children(rows),
        )
        .into()
}

/// 一条文件路径 + 「打开所在位置」。
///
/// 候选副本左侧多一个复选框（保留项固定不可删）；勾选状态只改对话框里的选择集，
/// 点底部「移到回收站」才真正排队删除。
pub(in crate::explorer) fn duplicate_row(
    file: &cabin_dedupe::DuplicateFile,
    keep: bool,
    selected: bool,
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    let sender = context.sender();
    let reveal_path = file.path.clone();
    let reveal = sender.callback(move |_: ()| Msg::DedupeReveal(reveal_path.clone()));
    let shown = file.path.display().to_string();
    let text = if keep {
        tr_args("建议保留：{path}", &[("path", &shown)])
    } else {
        shown.clone()
    };
    let text_color = if keep {
        tokens.palette.text_primary
    } else {
        tokens.palette.text_secondary
    };
    let label = |text: String| {
        TextBlock::new()
            .text(text)
            .font_size(tokens.font_size_secondary)
            .foreground(color(text_color))
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
    };
    if keep {
        return Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(tokens.icon_gap)
            .children((
                label(text),
                Button::new()
                    .grid_column(1)
                    .style(ButtonStyle::Subtle)
                    .content(tr("打开所在位置"))
                    .on_click(reveal),
            ))
            .into();
    }
    let path = file.path.clone();
    let on_toggle = sender.callback(move |checked: Option<bool>| Msg::DedupeSelect {
        path: path.clone(),
        selected: checked.unwrap_or(false),
    });
    let check = CheckBox::new()
        .min_width(0.0)
        .is_checked(selected)
        .automation_name(tr_args("删除 {path}", &[("path", &shown)]))
        .on_is_checked_changed(on_toggle);
    Grid::new()
        .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
        .column_spacing(tokens.icon_gap)
        .children((
            check,
            label(text).grid_column(1),
            Button::new()
                .grid_column(2)
                .style(ButtonStyle::Subtle)
                .content(tr("打开所在位置"))
                .on_click(reveal),
        ))
        .into()
}

/// 对话框里一段会换行的正文。
pub(in crate::explorer) fn dialog_message(text: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    TextBlock::new()
        .text(text)
        .font_size(tokens.font_size_ui)
        .foreground(color(tokens.palette.text_primary))
        .text_wrapping(TextWrapping::Wrap)
        .into()
}

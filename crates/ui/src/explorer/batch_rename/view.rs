use super::*;

/// 批量工具对话框：查找替换 + 匹配规则 + 逐项预览。
pub(in crate::explorer) fn batch_rename_view(
    state: &BatchRenameState,
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    let sender = context.sender();
    let text_edit = |message: fn(String) -> BatchEdit| {
        let sender = sender.clone();
        Callback::new(move |text: Rc<str>| {
            let _ = sender.send(Msg::BatchEdit(message(text.to_string())));
        })
    };
    let toggle = |message: fn(bool) -> BatchEdit| {
        let sender = sender.clone();
        Callback::new(move |on: Option<bool>| {
            let _ = sender.send(Msg::BatchEdit(message(on.unwrap_or(false))));
        })
    };
    let chip = |label: &str, on: bool, message: BatchEdit| {
        settings_chip(
            label,
            on,
            sender.callback(move |_: PointerEventInfo| Msg::BatchEdit(message.clone())),
            tokens,
        )
    };
    // 标签列用设置页的宽标签（96 DIP）：64 DIP 装不下「大小 / 日期」，
    // 折行后会和下一行叠在一起。标签本身不换行，窄窗口截断而不是压到控件上。
    let label_width = tokens.settings_label_width.max(tokens.details_label_width);
    let field = |label: &str, control: View| -> View {
        Grid::new()
            .columns([GridLength::Pixel(label_width), GridLength::STAR])
            .column_spacing(tokens.icon_gap)
            .children((
                TextBlock::new()
                    .text(tr(label))
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_wrapping(TextWrapping::NoWrap)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(1)
                    .vertical_alignment(VerticalAlignment::Center),
                form_field(control, 1),
            ))
            .into()
    };

    let find = TextBox::new()
        .text(&state.find)
        .placeholder_text(tr("要查找的文本"))
        .accepts_return(false)
        .on_text_changed(text_edit(BatchEdit::Find));
    let replace = TextBox::new()
        .text(&state.replace)
        .placeholder_text(tr("替换为（留空 = 删除）"))
        .accepts_return(false)
        .on_text_changed(text_edit(BatchEdit::Replace));
    let match_case = CheckBox::new()
        .min_width(0.0)
        .horizontal_alignment(HorizontalAlignment::Left)
        .content(tr("区分大小写"))
        .is_checked(state.match_case)
        .on_is_checked_changed(toggle(BatchEdit::MatchCase));
    let regex = CheckBox::new()
        .min_width(0.0)
        .horizontal_alignment(HorizontalAlignment::Left)
        .content(tr("使用正则表达式"))
        .is_checked(state.regex)
        .on_is_checked_changed(toggle(BatchEdit::Regex));
    let rename_hint = static_text("同时作用于扩展名。", tokens);

    let actions = [
        (BatchActionKind::Rename, tr("查找替换")),
        (BatchActionKind::Move, tr("移动到文件夹")),
        (BatchActionKind::Attributes, tr("属性")),
    ];
    let action = ComboBox::new()
        .items_source(actions.iter().map(|(_, label)| label.to_string()))
        .selected_index(actions.iter().position(|(kind, _)| *kind == state.action))
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .automation_name(tr("操作"))
        .on_selection_changed(Callback::new({
            let sender = sender.clone();
            move |index: Option<usize>| {
                if let Some((kind, _)) = index.and_then(|index| actions.get(index)) {
                    let _ = sender.send(Msg::BatchEdit(BatchEdit::Action(*kind)));
                }
            }
        }));
    let destination = TextBox::new()
        .text(&state.destination)
        .placeholder_text(tr("目标文件夹的完整路径"))
        .accepts_return(false)
        .on_text_changed(text_edit(BatchEdit::Destination));

    // 四枚属性芯片按内容宽度排：等分列在窄对话框里会把「设为只读」这类标签压成两行。
    let attributes = Grid::new()
        .columns([GridLength::Auto; 4])
        .column_spacing(tokens.icon_gap)
        .children((
            chip("设为只读", state.set_readonly, BatchEdit::SetReadonly(true)),
            chip("设为隐藏", state.set_hidden, BatchEdit::SetHidden(true)),
            chip("清除只读", state.clear_readonly, BatchEdit::ClearReadonly(true)),
            chip("清除隐藏", state.clear_hidden, BatchEdit::ClearHidden(true)),
        ));

    let extensions = TextBox::new()
        .text(&state.extensions)
        .placeholder_text(tr("例如 jpg,png（留空 = 不限）"))
        .accepts_return(false)
        .on_text_changed(text_edit(BatchEdit::Extensions));
    let name_contains = TextBox::new()
        .text(&state.name_contains)
        .placeholder_text(tr("名称包含（留空 = 不限）"))
        .accepts_return(false)
        .on_text_changed(text_edit(BatchEdit::NameContains));
    let min_size = TextBox::new()
        .text(&state.min_size_kb)
        .placeholder_text(tr("最小 KB"))
        .accepts_return(false)
        .on_text_changed(text_edit(BatchEdit::MinSize));
    let max_size = TextBox::new()
        .text(&state.max_size_kb)
        .placeholder_text(tr("最大 KB"))
        .accepts_return(false)
        .on_text_changed(text_edit(BatchEdit::MaxSize));
    let modified_days = TextBox::new()
        .text(&state.modified_days)
        .placeholder_text(tr("最近 N 天"))
        .accepts_return(false)
        .on_text_changed(text_edit(BatchEdit::ModifiedDays));
    let size_row = Grid::new()
        .columns([GridLength::STAR, GridLength::STAR, GridLength::STAR])
        .column_spacing(tokens.icon_gap)
        .children((min_size, max_size, modified_days));
    // 复选框不再塞进等分网格：默认最小宽 + 窄列会把标签压成多行重叠。
    // 只读 / 隐藏两枚芯片一行，复选框单独占一行，宽度足够保持单行。
    let match_attrs = StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap / 2.0)
        .horizontal_alignment(HorizontalAlignment::Left)
        .children((
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(tokens.icon_gap)
                .children((
                    chip("只读", state.match_readonly, BatchEdit::MatchReadonly(true)),
                    chip("隐藏", state.match_hidden, BatchEdit::MatchHidden(true)),
                )),
            CheckBox::new()
                .min_width(0.0)
                .horizontal_alignment(HorizontalAlignment::Left)
                .content(tr("包含文件夹"))
                .is_checked(state.include_dirs)
                .on_is_checked_changed(toggle(BatchEdit::IncludeDirs)),
        ));

    let summary = state.preview.summary();
    let summary_text = tr_args(
        "已选 {selected} / 可执行 {ready}；冲突 {conflicts}，不合法 {invalid}，无变化 {unchanged}，未匹配 {excluded}",
        &[
            ("selected", &summary.selected.to_string()),
            ("ready", &summary.ready.to_string()),
            ("conflicts", &summary.conflicts.to_string()),
            ("invalid", &summary.invalid.to_string()),
            ("unchanged", &summary.unchanged.to_string()),
            ("excluded", &summary.excluded.to_string()),
        ],
    );

    const SHOWN: usize = 200;
    let mut preview_rows: Vec<View> = Vec::with_capacity(state.preview.rows.len().min(SHOWN) + 1);
    for (index, row) in state.preview.rows.iter().take(SHOWN).enumerate() {
        let toggle_row = Callback::new({
            let sender = sender.clone();
            move |checked: Option<bool>| {
                let _ = sender.send(Msg::BatchEdit(BatchEdit::SelectRow {
                    index,
                    selected: checked.unwrap_or(false),
                }));
            }
        });
        let (status, status_color) = preview_status(row.state, tokens);
        let target = match (&row.target, state.action) {
            (Some(target), _) => target.clone(),
            (None, BatchActionKind::Attributes) => tr("（按上方属性操作）").to_string(),
            // 无变化 / 不可执行时目标名缺失，仍显示原名，免得表格右边一片空白。
            (None, _) => row.source.clone(),
        };
        preview_rows.push(
            CheckBox::new()
                .min_width(0.0)
                .is_checked(row.selected)
                .is_enabled(row.state.is_ready())
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .on_is_checked_changed(toggle_row)
                .content(
                    Grid::new()
                        .columns([
                            GridLength::STAR,
                            GridLength::Auto,
                            GridLength::STAR,
                            GridLength::Auto,
                        ])
                        .column_spacing(tokens.icon_gap)
                        .children((
                            TextBlock::new()
                                .text(row.source.as_str())
                                .font_size(tokens.font_size_ui)
                                .foreground(color(tokens.palette.text_primary))
                                .text_trimming(TextTrimming::CharacterEllipsis)
                                .max_lines(1),
                            TextBlock::new()
                                .grid_column(1)
                                .text("→")
                                .font_size(tokens.font_size_ui)
                                .foreground(color(tokens.palette.text_secondary)),
                            TextBlock::new()
                                .grid_column(2)
                                .text(target)
                                .font_size(tokens.font_size_ui)
                                .foreground(color(if row.state.is_ready() {
                                    tokens.palette.text_primary
                                } else {
                                    tokens.palette.text_disabled
                                }))
                                .text_trimming(TextTrimming::CharacterEllipsis)
                                .max_lines(1),
                            TextBlock::new()
                                .grid_column(3)
                                .text(status)
                                .font_size(tokens.font_size_secondary)
                                .foreground(color(status_color))
                                .text_wrapping(TextWrapping::NoWrap),
                        )),
                )
                .into(),
        );
    }
    if state.preview.rows.len() > SHOWN {
        preview_rows.push(static_text(
            &tr_args(
                "还有 {count} 项没有显示，取消勾选或缩小规则后再看",
                &[("count", &(state.preview.rows.len() - SHOWN).to_string())],
            ),
            tokens,
        ));
    }
    if preview_rows.is_empty() {
        preview_rows.push(static_text("没有可预览的项目", tokens));
    }

    let mut body: Vec<View> = vec![
        field("查找", find.into()),
        field("替换为", replace.into()),
        match_case.into(),
        regex.into(),
        rename_hint,
        field("操作", action.into()),
    ];
    if state.regex {
        if let Some(error) = &state.regex_error {
            body.push(
                TextBlock::new()
                    .text(error)
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.drive_low_space))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            );
        } else {
            body.push(static_text(
                "正则替换：$0 整段命中，$1–$9 捕获组，$$ 美元符；写法有误时不能执行。",
                tokens,
            ));
        }
    }
    if state.action == BatchActionKind::Move {
        body.push(field("目标文件夹", destination.into()));
    }
    if state.action == BatchActionKind::Attributes {
        body.push(field("属性操作", attributes.into()));
    }
    let rules_section: Vec<View> = vec![
        TextBlock::new()
            .text(tr("匹配规则（留空 = 全部）"))
            .font_size(tokens.font_size_ui)
            .foreground(color(tokens.palette.text_primary))
            .into(),
        field("扩展名", extensions.into()),
        field("名称包含", name_contains.into()),
        field("大小 / 日期", size_row.into()),
        field("属性包含", match_attrs.into()),
        TextBlock::new()
            .text(summary_text)
            .font_size(tokens.font_size_ui)
            .foreground(color(tokens.palette.text_secondary))
            .text_wrapping(TextWrapping::Wrap)
            .into(),
    ];
    body.extend(rules_section);
    body.extend(preview_rows);

    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children(body)
        .into()
}

/// 预览行的状态文字与颜色。
fn preview_status(state: PreviewState, tokens: &cabin_ui_kit::Tokens) -> (String, cabin_ui_kit::Rgba) {
    use cabin_core::naming::NameError;
    match state {
        PreviewState::Ready => (tr("可执行").to_string(), tokens.palette.text_primary),
        PreviewState::NotMatched => (tr("不满足规则").to_string(), tokens.palette.text_disabled),
        PreviewState::Unchanged => (tr("无变化").to_string(), tokens.palette.text_disabled),
        PreviewState::InvalidName(error) => {
            let text = match error {
                NameError::Empty => tr("名称不能为空").to_string(),
                NameError::InvalidChar(ch) => tr_fill("名称不能包含字符 {}", &[&ch.to_string()]),
                NameError::Reserved => tr("该名称是系统保留名").to_string(),
                NameError::TrailingDotOrSpace => tr("名称不能以点或空格结尾").to_string(),
                NameError::TooLong => tr("名称过长").to_string(),
            };
            (text, tokens.palette.drive_low_space)
        }
        PreviewState::PathTooLong => (
            tr("路径过长（超过 260 个字符）").to_string(),
            tokens.palette.drive_low_space,
        ),
        PreviewState::Conflict => (
            tr("冲突：目标已存在或与本批重复").to_string(),
            tokens.palette.drive_low_space,
        ),
        PreviewState::CaseOnly => (tr("仅大小写不同，暂不支持").to_string(), tokens.palette.text_secondary),
        PreviewState::DestinationUnavailable => (
            tr("目标文件夹不可用").to_string(),
            tokens.palette.drive_low_space,
        ),
    }
}

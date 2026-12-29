//! 从 `explorer::mod` 机械切出的视图/处理代码，行为不变。
use super::super::archive_creation::ARCHIVE_FORMATS;
use super::super::*;
use super::super::update::preview::share_copy_supported;

impl ExplorerView {
    /// 对话框：新建 / 重命名是输入框，属性是只读键值表。
    ///
    /// 返回 `None` 时不生成对象；`Some` 时由调用方挂到根节点上。
    pub(in crate::explorer) fn dialog_view(&self, context: &mut ViewContext<Self>) -> Option<ContentDialog> {
        let dialog = self.dialog.as_ref()?;
        let tokens = self.theme.tokens;
        let on_closed = context.sender().callback(Msg::DialogClosed);
        let (width, height) = tokens.dialog_body_limits(self.viewport_width, self.viewport_height);
        // 只滚动正文。上限必须落在 ScrollViewer 自身，长 StackPanel 才有有限视口；
        // 标题、默认按钮和取消仍由 ContentDialog 管理。
        let panel = |content: View| {
            let body = ScrollViewer::new()
                .max_width(width)
                .max_height(height)
                .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                .content(
                    Border::new()
                        .padding(Thickness::new(0.0, 0.0, tokens.scroll_overlay_gutter(), 0.0))
                        .content(content),
                );
            // 多列布局给足可用宽度，短提示仍按内容收紧。
            let body = match dialog.kind {
                DialogKind::Settings { .. }
                | DialogKind::Shortcuts
                | DialogKind::BatchRename { .. } => body.width(width),
                _ => body,
            };
            ContentDialog::new().is_open(true).content(body).on_closed(on_closed)
        };
        let message = |text: String| -> View {
            TextBlock::new()
                .text(text)
                .font_size(tokens.font_size_ui)
                .foreground(color(tokens.palette.text_primary))
                .text_wrapping(TextWrapping::Wrap)
                .into()
        };

        if let DialogKind::BatchRename { state } = &dialog.kind {
            return Some(
                panel(super::super::batch_rename::batch_rename_view(state, &tokens, context))
                    .title(tr("批量重命名"))
                    .primary_button_text(tr("执行"))
                    .close_button_text(tr("取消"))
                    .default_button(ContentDialogButton::Primary)
                    .is_primary_button_enabled(state.preview.executable_count() > 0),
            );
        }

        if let DialogKind::BatchReport { summary, failures } = &dialog.kind {
            let shown: Vec<&cabin_core::batch_rule::BatchFailure> = failures.iter().take(20).collect();
            let mut body = format!("{}\n", tr_args("完成情况：{summary}", &[("summary", summary)]));
            for failure in shown {
                body.push_str(&format!("\n{}：{}", failure.source, failure.reason));
            }
            let more = failures.len().saturating_sub(20);
            if more > 0 {
                body.push_str(&format!(
                    "\n{}",
                    tr_args("…等 {more} 项", &[("more", &more.to_string())])
                ));
            }
            return Some(
                panel(message(body))
                    .title(tr("批量操作结果"))
                    .primary_button_text(tr("确定"))
                    .default_button(ContentDialogButton::Primary),
            );
        }

        if let DialogKind::CompressArchive { options, .. } = &dialog.kind {
            let sender = context.sender();
            let on_name = sender.callback(|text: Rc<str>| Msg::DialogDraft(text.to_string()));
            let on_format = Callback::new({
                let sender = sender.clone();
                move |index: Option<usize>| {
                    if let Some(format) = index.and_then(|index| ARCHIVE_FORMATS.get(index)).copied() {
                        let _ = sender.send(Msg::ArchiveFormatChanged(format));
                    }
                }
            });
            let on_level = Callback::new(move |index: Option<usize>| {
                if let Some(index) = index {
                    let level = (1..=9).contains(&index).then_some(index as u8);
                    let _ = sender.send(Msg::ArchiveLevelChanged(level));
                }
            });
            let label = |text: &str| {
                TextBlock::new().text(tr(text))
                    .text_wrapping(TextWrapping::Wrap)
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .vertical_alignment(VerticalAlignment::Center)
            };
            let field = |name: &str, control: View| {
                Grid::new()
                    .columns([GridLength::Pixel(tokens.details_label_width), GridLength::STAR])
                    .column_spacing(tokens.icon_gap)
                    .children((label(name), form_field(control, 1)))
            };
            let name = Grid::new()
                .columns([GridLength::STAR, GridLength::Auto])
                .column_spacing(tokens.icon_gap)
                .children((
                    TextBox::new()
                        .text(&dialog.draft)
                        .accepts_return(false)
                        .automation_name(tr("文件名"))
                        .on_text_changed(on_name),
                    label(options.format.extension()).grid_column(1),
                ));
            let format = ComboBox::new()
                .items_source(ARCHIVE_FORMATS.iter().map(|format| format.label()))
                .selected_index(ARCHIVE_FORMATS.iter().position(|format| *format == options.format))
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .automation_name(tr("归档格式"))
                .on_selection_changed(on_format);
            let level = ComboBox::new()
                .items_source(std::iter::once(tr("默认").to_string()).chain((1..=9).map(|level| level.to_string())))
                .selected_index(options.level.map_or(0, usize::from))
                .is_enabled(options.format.supports_level())
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .automation_name(tr("压缩级别"))
                .on_selection_changed(on_level);
            let error = self.dialog_error();
            let content = StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children((
                    field("文件名", name.into()),
                    field("归档格式", format.into()),
                    field("压缩级别", level.into()),
                    label(error.as_deref().unwrap_or_default()),
                ));
            return Some(panel(content.into())
                .title(tr("创建压缩包"))
                .primary_button_text(tr("创建"))
                .close_button_text(tr("取消"))
                .default_button(ContentDialogButton::Primary)
                .is_primary_button_enabled(error.is_none()));
        }

        if let DialogKind::Hashes { state } = &dialog.kind {
            let secondary = |text: String| -> View {
                TextBlock::new()
                    .text(text)
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_wrapping(TextWrapping::Wrap)
                    .into()
            };
            let mut rows: Vec<View> = vec![TextBlock::new()
                .text(state.name.as_str())
                .font_size(tokens.font_size_ui)
                .font_weight(FontWeight::SEMI_BOLD)
                .foreground(color(tokens.palette.text_primary))
                .text_wrapping(TextWrapping::Wrap)
                .into()];
            if state.running {
                rows.push(secondary(tr("正在计算哈希…").to_string()));
                let (read, total) = state.progress;
                if total > 0 {
                    let ratio = (read as f64 / total as f64).clamp(0.0, 1.0);
                    rows.push(
                        ProgressBar::new()
                            .minimum(0.0)
                            .maximum(100.0)
                            .value(ratio * 100.0)
                            .height(tokens.progress_bar_height)
                            .into(),
                    );
                    let read_text = crate::format::size(read, false);
                    let total_text = crate::format::size(total, false);
                    let percent = format!("{:.0}", ratio * 100.0);
                    rows.push(secondary(tr_args(
                        "已读取 {read} / {total}（{percent}%）",
                        &[
                            ("read", &read_text),
                            ("total", &total_text),
                            ("percent", &percent),
                        ],
                    )));
                }
            }
            if let Some(error) = &state.error {
                rows.push(secondary(error.clone()));
            }
            if let Some(results) = &state.results {
                for algorithm in cabin_core::hash::Algorithm::ALL {
                    let value = results.get(algorithm).to_string();
                    rows.push(
                        Grid::new()
                            .columns([GridLength::Pixel(72.0), GridLength::STAR])
                            .column_spacing(tokens.icon_gap)
                            .children((
                                TextBlock::new()
                                    .text(algorithm.label())
                                    .font_size(tokens.font_size_secondary)
                                    .foreground(color(tokens.palette.text_secondary))
                                    .vertical_alignment(VerticalAlignment::Center),
                                TextBlock::new()
                                    .text(value.as_str())
                                    .font_size(tokens.font_size_ui)
                                    .foreground(color(tokens.palette.text_primary))
                                    .text_wrapping(TextWrapping::Wrap)
                                    .is_text_selection_enabled(true)
                                    .grid_column(1),
                            ))
                            .into(),
                    );
                }
                let on_draft = context
                    .sender()
                    .callback(|text: Rc<str>| Msg::DialogDraft(text.to_string()));
                rows.push(
                    TextBox::new()
                        .text(dialog.draft.as_str())
                        .placeholder_text(tr("粘贴摘要以比对"))
                        .accepts_return(false)
                        .on_text_changed(on_draft)
                        .into(),
                );
                let draft = dialog.draft.trim();
                if !draft.is_empty() {
                    let matches = cabin_core::hash::matching_algorithms(draft, results);
                    let text = match matches.first() {
                        Some(algorithm) => tr_args(
                            "与 {algorithm} 匹配",
                            &[("algorithm", algorithm.label())],
                        ),
                        None => tr("没有匹配的算法").to_string(),
                    };
                    rows.push(secondary(text));
                }
            }
            let content = StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children(rows);
            return Some(
                panel(content.into())
                    .title(tr("文件哈希"))
                    .close_button_text(tr("关闭"))
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::DataStreams { state } = &dialog.kind {
            let sender = context.sender();
            let secondary = |text: String| -> View {
                TextBlock::new()
                    .text(text)
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_wrapping(TextWrapping::Wrap)
                    .into()
            };
            let mut rows: Vec<View> = vec![TextBlock::new()
                .text(state.name.as_str())
                .font_size(tokens.font_size_ui)
                .font_weight(FontWeight::SEMI_BOLD)
                .foreground(color(tokens.palette.text_primary))
                .text_wrapping(TextWrapping::Wrap)
                .into()];
            if state.loading {
                rows.push(secondary(tr("正在读取数据流…").to_string()));
            }
            if let Some(error) = &state.error {
                rows.push(secondary(error.clone()));
            }
            for row in &state.streams {
                let is_default = row.name.is_empty();
                let display = if is_default {
                    tr("（默认数据流）").to_string()
                } else {
                    row.name.clone()
                };
                let size = if is_default {
                    String::new()
                } else {
                    format::size(row.size, false)
                };
                let mut header: Vec<View> = vec![
                    TextBlock::new()
                        .text(display.as_str())
                        .font_size(tokens.font_size_ui)
                        .foreground(color(tokens.palette.text_primary))
                        .text_wrapping(TextWrapping::Wrap)
                        .vertical_alignment(VerticalAlignment::Center)
                        .into(),
                    TextBlock::new()
                        .text(size.as_str())
                        .font_size(tokens.font_size_secondary)
                        .foreground(color(tokens.palette.text_secondary))
                        .vertical_alignment(VerticalAlignment::Center)
                        .grid_column(1)
                        .into(),
                ];
                let columns: [GridLength; 3] = if is_default {
                    [GridLength::STAR, GridLength::Auto, GridLength::Pixel(0.0)]
                } else {
                    let name = row.name.clone();
                    let delete = sender.clone().callback(move |_: ()| Msg::DataStreamDelete(name.clone()));
                    header.push(
                        Button::new()
                            .grid_column(2)
                            .style(ButtonStyle::Subtle)
                            .automation_name(tr("删除"))
                            .content(tr("删除"))
                            .on_click(delete)
                            .into(),
                    );
                    [GridLength::STAR, GridLength::Auto, GridLength::Auto]
                };
                rows.push(
                    Grid::new()
                        .columns(columns)
                        .column_spacing(tokens.icon_gap)
                        .children(header)
                        .into(),
                );
                if let Some(zone) = row.zone {
                    let zone_label = tr(cabin_core::streams::zone_label(zone));
                    rows.push(secondary(tr_args(
                        "区域：{zone}",
                        &[("zone", zone_label)],
                    )));
                }
                if let Some(error) = &row.read_error {
                    rows.push(secondary(tr_args(
                        "无法读取数据流：{error}",
                        &[("error", error)],
                    )));
                } else if let Some(preview) = &row.preview {
                    let text = match preview {
                        cabin_core::streams::StreamPreview::Empty => tr("（空）").to_string(),
                        cabin_core::streams::StreamPreview::Text(text) => text.clone(),
                        cabin_core::streams::StreamPreview::Binary { hex, omitted } => {
                            let mut line = if hex.is_empty() {
                                tr("二进制内容").to_string()
                            } else {
                                tr_args("二进制：{hex}", &[("hex", hex)])
                            };
                            if *omitted {
                                line.push_str(tr(" …（已截断）"));
                            }
                            line
                        }
                    };
                    rows.push(
                        TextBlock::new()
                            .text(text.as_str())
                            .font_size(tokens.font_size_secondary)
                            .foreground(color(tokens.palette.text_primary))
                            .text_wrapping(TextWrapping::Wrap)
                            .max_lines(6)
                            .is_text_selection_enabled(true)
                            .into(),
                    );
                }
                rows.push(
                    Border::new()
                        .height(tokens.hairline_width)
                        .background(color(tokens.palette.divider))
                        .into(),
                );
            }
            let on_draft = sender.callback(|text: Rc<str>| Msg::DialogDraft(text.to_string()));
            let add = sender.callback(|_: ()| Msg::DataStreamAdd);
            let draft = dialog.draft.trim();
            let validation = if draft.is_empty() {
                None
            } else {
                cabin_core::streams::validate_stream_name(draft).err()
            };
            rows.push(
                Grid::new()
                    .columns([GridLength::STAR, GridLength::Auto])
                    .column_spacing(tokens.icon_gap)
                    .children((
                        TextBox::new()
                            .text(dialog.draft.as_str())
                            .placeholder_text(tr("新数据流名称"))
                            .automation_name(tr("新数据流名称"))
                            .accepts_return(false)
                            .on_text_changed(on_draft),
                        Button::new()
                            .grid_column(1)
                            .automation_name(tr("新建数据流"))
                            .content(tr("新建"))
                            .is_enabled(validation.is_none() && !draft.is_empty())
                            .on_click(add),
                    ))
                    .into(),
            );
            if let Some(error) = validation {
                rows.push(secondary(error.to_string()));
            }
            if let Some(notice) = &state.notice {
                rows.push(secondary(notice.clone()));
            }
            let content = StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children(rows);
            return Some(
                panel(content.into())
                    .title(tr("数据流"))
                    .close_button_text(tr("关闭"))
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::WorkspaceDeleteConfirm { name } = &dialog.kind {
            return Some(
                panel(message(tr_args(
                    "删除工作区「{name}」？不可撤销，不会删除任何文件。",
                    &[("name", name)],
                )))
                .title(tr("删除工作区"))
                .primary_button_text(tr("删除"))
                .close_button_text(tr("取消"))
                // 不可恢复的删除：回车默认落在「取消」上。
                .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::WorkspaceRestoreConfirm { name, tabs } = &dialog.kind {
            return Some(
                panel(message(tr_args(
                    "恢复工作区「{name}」？当前 {count} 个标签将被替换。",
                    &[("name", name), ("count", &tabs.to_string())],
                )))
                .title(tr("恢复工作区"))
                .primary_button_text(tr("恢复"))
                .close_button_text(tr("取消"))
                // 会丢当前标签的导航历史：默认落在「取消」上。
                .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::Workspaces { draft } = &dialog.kind {
            let sender = context.sender();
            let on_draft = sender.callback(|text: Rc<str>| Msg::WorkspaceDraft(text.to_string()));
            let mut rows: Vec<View> = vec![
                TextBox::new()
                    .text(draft.as_str())
                    .placeholder_text(tr("工作区名称"))
                    .accepts_return(false)
                    .on_text_changed(on_draft)
                    .into(),
                TextBlock::new()
                    .text(tr("同名工作区会被覆盖。"))
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.placeholder))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            ];
            if self.workspaces.is_empty() {
                rows.push(message(tr("还没有保存的工作区。").to_string()));
            }
            for workspace in self.workspaces.list() {
                let name = workspace.name.clone();
                let restore = {
                    let name = name.clone();
                    let sender = sender.clone();
                    sender.callback(move |_: ()| Msg::WorkspaceRestore(name.clone()))
                };
                let delete = {
                    let name = name.clone();
                    let sender = sender.clone();
                    sender.callback(move |_: ()| Msg::WorkspaceDelete(name.clone()))
                };
                rows.push(
                    Grid::new()
                        .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto])
                        .column_spacing(tokens.icon_gap)
                        .children((
                            TextBlock::new()
                                .text(workspace.name.as_str())
                                .font_size(tokens.font_size_ui)
                                .foreground(color(tokens.palette.text_primary))
                                .vertical_alignment(VerticalAlignment::Center)
                                .text_trimming(TextTrimming::CharacterEllipsis)
                                .max_lines(1),
                            Button::new()
                                .grid_column(1)
                                .style(ButtonStyle::Subtle)
                                .automation_name(tr("恢复"))
                                .content(tr("恢复"))
                                .on_click(restore),
                            Button::new()
                                .grid_column(2)
                                .style(ButtonStyle::Subtle)
                                .automation_name(tr("删除"))
                                .content(tr("删除"))
                                .on_click(delete),
                        ))
                        .into(),
                );
            }
            let content = StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children(rows);
            return Some(
                panel(content.into())
                    .title(tr("工作区"))
                    .primary_button_text(tr("保存当前标签为工作区"))
                    .close_button_text(tr("关闭"))
                    // 回车不能落在「保存」上：保存是写盘动作，先看一眼草稿名更稳妥。
                    .default_button(ContentDialogButton::Close),
            );
        }

        if matches!(dialog.kind, DialogKind::Activity) {
            let now = std::time::SystemTime::now();
            // 只显示最近 60 条：再往前的记录翻起来没有意义，也不该把对话框撑到几百行。
            let shown: Vec<&cabin_core::activity::Activity> =
                self.core.activity.entries().iter().take(60).collect();
            let mut rows: Vec<View> = vec![TextBlock::new()
                .text(tr("仅显示本程序可撤销的变更；其它程序改动与永久删除不在其中。"))
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.placeholder))
                .text_wrapping(TextWrapping::Wrap)
                .into()];
            if shown.is_empty() {
                rows.push(message(tr("还没有记录到变更。").to_string()));
            }
            for entry in shown {
                let age = cabin_core::activity::age_text(entry.at, now);
                let verb = tr(entry.kind.label());
                let subject = entry.subject();
                let rest = entry.count.saturating_sub(1);
                let line = if rest > 0 {
                    format!("{age} · {verb} · {subject}（+{rest}）")
                } else {
                    format!("{age} · {verb} · {subject}")
                };
                rows.push(
                    TextBlock::new()
                        .text(line)
                        .font_size(tokens.font_size_ui)
                        .foreground(color(tokens.palette.text_primary))
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .max_lines(1)
                        .into(),
                );
            }
            let content = StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.font_size_secondary / 2.0)
                .children(rows);
            return Some(
                panel(content.into())
                    .title(tr("活动时间线"))
                    .primary_button_text(tr("清空记录"))
                    .close_button_text(tr("关闭"))
                    // 清空不可恢复，回车不能落在它上面。
                    .default_button(ContentDialogButton::Close),
            );
        }

        if matches!(dialog.kind, DialogKind::Shortcuts) {
            return Some(
                panel(shortcuts_view(self.theme.family(), &tokens))
                    .title(tr("键盘快捷方式"))
                    .close_button_text(tr("关闭"))
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::Share { items, name, reason } = &dialog.kind {
            let share = panel(share_fallback_details(name.as_deref(), reason, &tokens))
                .title(tr("共享"))
                .close_button_text(tr("关闭"))
                .default_button(ContentDialogButton::Close);
            return Some(if share_copy_supported(items) {
                share.primary_button_text(tr("复制到剪贴板"))
            } else {
                share
            });
        }

        if let DialogKind::Properties {
            items, error, summary, ..
        } = &dialog.kind
        {
            let content: View = match (items, error, summary) {
                (_, _, Some(summary)) => TextBlock::new()
                    .text(summary)
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.text_primary))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
                (_, Some(error), None) => TextBlock::new()
                    .text(error)
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.placeholder))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
                (Some(items), None, None) if items.is_empty() => TextBlock::new()
                    .text(tr("没有可显示的属性"))
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.placeholder))
                    .into(),
                (Some(items), None, None) => property_rows(items, &tokens),
                (None, None, None) => TextBlock::new()
                    .text(tr("正在读取属性…"))
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.placeholder))
                    .into(),
            };

            return Some(
                panel(content)
                    .title(tr("属性"))
                    .primary_button_text(tr("确定"))
                    .default_button(ContentDialogButton::Primary),
            );
        }

        if let DialogKind::RecycleDelete { count, .. } = &dialog.kind {
            return Some(
                panel(message(tr_args(
                    "确实要将这 {count} 个项目移到回收站吗？",
                    &[("count", &count.to_string())],
                )))
                    .title(tr("删除多个项目"))
                    .primary_button_text(tr("是"))
                    .close_button_text(tr("否"))
                    .default_button(ContentDialogButton::Primary),
            );
        }

        if let DialogKind::PermanentDelete { count, .. } = &dialog.kind {
            return Some(
                panel(message(tr_args(
                    "永久删除这 {count} 个项目？不进入回收站，无法撤销。",
                    &[("count", &count.to_string())],
                )))
                    .title(tr("永久删除"))
                    .primary_button_text(tr("删除"))
                    .close_button_text(tr("取消"))
                    // 危险操作默认落在「取消」上，避免回车误删。
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::RestoreAll { items } = &dialog.kind {
            let body = tr_args("确实要将回收站中的全部 {count} 个项目还原到原位置吗？",
                &[("count", &items.len().to_string())]);
            return Some(
                panel(message(body))
                    .title(tr("还原所有项目"))
                    .primary_button_text(tr("是"))
                    .close_button_text(tr("否"))
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::EmptyRecycleBin { count } = &dialog.kind {
            let body = tr_args("确实要永久删除这 {count} 个项目吗？", &[("count", &count.to_string())]);
            return Some(
                panel(message(body))
                    .title(tr("删除多个项目"))
                    .primary_button_text(tr("是"))
                    .close_button_text(tr("否"))
                    // 与永久删除同一个取向：回车不能落在危险操作上。
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::Conflict { conflicts, .. } = &dialog.kind {
            // 只列前几个：几十项时对话框会被撑出屏幕，数量才是关键信息。
            let shown: Vec<&str> = conflicts.iter().take(6).map(String::as_str).collect();
            let more = conflicts.len().saturating_sub(shown.len());
            let mut body = tr_fill(
                "目标文件夹中已有 {} 个同名项目：\n{}",
                &[&conflicts.len().to_string(), &shown.join("\n")],
            );
            if more > 0 {
                body.push_str(&format!(
                    "\n{}",
                    tr_args("…等 {more} 个", &[("more", &more.to_string())])
                ));
            }
            return Some(
                panel(message(body))
                    .title(tr("确认文件替换"))
                    .primary_button_text(tr("替换"))
                    .secondary_button_text(tr("保留两者"))
                    .close_button_text(tr("跳过"))
                    // 覆盖会丢数据，回车不能落在上面。
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::MapDrive { draft, drive_text } = &dialog.kind {
            let sender = context.sender();
            // 先把两段校验跑出来：盘符输入框错了就说盘符，否则说整张表单。
            let mut settled = draft.clone();
            let drive_error = MapDriveDraft::parse_drive(drive_text)
                .map(|drive| settled.drive = drive)
                .err();
            let error = drive_error.or_else(|| settled.request().err());

            let on_drive = sender
                .callback(|text: Rc<str>| Msg::MapDriveEdit(MapDriveEdit::Drive(text.to_string())));
            let on_remote = sender
                .callback(|text: Rc<str>| Msg::MapDriveEdit(MapDriveEdit::Remote(text.to_string())));
            let on_user = sender
                .callback(|text: Rc<str>| Msg::MapDriveEdit(MapDriveEdit::User(text.to_string())));
            let on_password = sender.callback(|text: Rc<str>| {
                Msg::MapDriveEdit(MapDriveEdit::Password(text.to_string()))
            });
            let on_browse = sender.callback(|_: ()| Msg::MapDriveBrowse);
            let on_persistent = |on: bool| {
                sender.callback(move |_: PointerEventInfo| {
                    Msg::MapDriveEdit(MapDriveEdit::Persistent(on))
                })
            };

            let label = |text: &str| -> View {
                TextBlock::new()
                    .text(tr(text))
                    .text_wrapping(TextWrapping::Wrap)
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .vertical_alignment(VerticalAlignment::Center)
                    .into()
            };

            let content = StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children((
                    Grid::new()
                        .columns([
                            GridLength::Pixel(tokens.details_label_width),
                            GridLength::STAR,
                        ])
                        .row_spacing(tokens.icon_gap)
                        .column_spacing(tokens.icon_gap)
                        .children((
                            label("驱动器:"),
                            form_field(
                                TextBox::new()
                                    .text(drive_text)
                                    .placeholder_text(tr("留空 = 自动（Z:）"))
                                    .accepts_return(false)
                                    .on_text_changed(on_drive),
                                1,
                            ),
                        )),
                    Grid::new()
                        .columns([
                            GridLength::Pixel(tokens.details_label_width),
                            GridLength::STAR,
                        ])
                        .column_spacing(tokens.icon_gap)
                        .children((
                            label("文件夹:"),
                            // 原生这一行右侧有「浏览…」：直接调系统的文件夹选择器选网络共享。
                            form_field(
                                Grid::new()
                                    .columns([GridLength::STAR, GridLength::Auto])
                                    .column_spacing(tokens.icon_gap / 2.0)
                                    .children((
                                        TextBox::new()
                                            .text(draft.remote.as_str())
                                            .placeholder_text(r"\\server\share")
                                            .accepts_return(false)
                                            .on_text_changed(on_remote),
                                        Button::new()
                                            .grid_column(1)
                                            .style(ButtonStyle::Subtle)
                                            .automation_name(tr("浏览文件夹"))
                                            .content(crate::menu::menu_label("浏览…"))
                                            .on_click(on_browse),
                                    )),
                                1,
                            ),
                        )),
                    Grid::new()
                        .columns([
                            GridLength::Pixel(tokens.details_label_width),
                            GridLength::STAR,
                        ])
                        .column_spacing(tokens.icon_gap)
                        .children((
                            label("用户名:"),
                            form_field(
                                TextBox::new()
                                    .text(draft.user.as_str())
                                    .placeholder_text(tr("留空 = 当前 Windows 身份"))
                                    .accepts_return(false)
                                    .on_text_changed(on_user),
                                1,
                            ),
                        )),
                    Grid::new()
                        .columns([
                            GridLength::Pixel(tokens.details_label_width),
                            GridLength::STAR,
                        ])
                        .column_spacing(tokens.icon_gap)
                        .children((
                            label("密码:"),
                            form_field(
                                PasswordBox::new()
                                    .password(draft.password.as_str())
                                    .placeholder_text(tr("留空 = 使用当前凭据"))
                                    .on_password_changed(on_password),
                                1,
                            ),
                        )),
                    Grid::new()
                        .columns([
                            GridLength::Pixel(tokens.details_label_width),
                            GridLength::STAR,
                        ])
                        .column_spacing(tokens.icon_gap)
                        .children((
                            label("重新连接:"),
                            form_field(
                                settings_choices(
                                    vec![
                                        settings_chip(
                                            "登录时重新连接",
                                            draft.persistent,
                                            on_persistent(true),
                                            &tokens,
                                        ),
                                        settings_chip(
                                            "仅本次",
                                            !draft.persistent,
                                            on_persistent(false),
                                            &tokens,
                                        ),
                                    ],
                                    &tokens,
                                ),
                                1,
                            ),
                        )),
                    TextBlock::new()
                        .text(error.clone().unwrap_or_default())
                        .font_size(tokens.font_size_secondary)
                        .foreground(color(tokens.palette.placeholder))
                        .text_wrapping(TextWrapping::Wrap),
                ));

            return Some(
                panel(content.into())
                    .title(tr("映射网络驱动器"))
                    .primary_button_text(tr("完成"))
                    .close_button_text(tr("取消"))
                    .default_button(ContentDialogButton::Primary)
                    .is_primary_button_enabled(error.is_none()),
            );
        }

        if let DialogKind::RestoreConflict {
            action,
            conflicts,
            total,
            redo,
        } = &dialog.kind
        {
            // 与同名冲突一样只列前几个：路径很长，列全了对话框会被撑出屏幕。
            let shown: Vec<String> = conflicts
                .iter()
                .take(4)
                .map(|path| path.display().to_string())
                .collect();
            let more = conflicts.len().saturating_sub(shown.len());
            let count = conflicts.len().to_string();
            let total_text = total.to_string();
            let rest = total.saturating_sub(conflicts.len()).to_string();
            let files = shown.join("\n");
            // 三种来源的标题与正文不同：撤销删除说「还原」，撤销移动说「移回原处」，
            // 重做移动 / 复制说「移动」/「复制」，位置也分成原位置与目标位置。
            let (title, body) = match (action, *redo) {
                (UndoAction::Move { .. }, false) => (
                    tr("撤销移动"),
                    tr_fill(
                        "原位置已有 {} 个同名项目：\n{}\n\n「替换」会把这些同名项删进回收站，\
                         再把原来的 {} 个项目移回原处；「跳过」只移回不冲突的 {} 个。",
                        &[&count, &files, &total_text, &rest],
                    ),
                ),
                (UndoAction::Move { .. }, true) => (
                    tr("重做移动"),
                    tr_fill(
                        "目标位置已有 {} 个同名项目：\n{}\n\n「替换」会把这些同名项删进回收站，\
                         再移动原来的 {} 个项目；「跳过」只移动不冲突的 {} 个。",
                        &[&count, &files, &total_text, &rest],
                    ),
                ),
                (UndoAction::Copy { .. }, _) => (
                    tr("重做复制"),
                    tr_fill(
                        "目标位置已有 {} 个同名项目：\n{}\n\n「替换」会把这些同名项删进回收站，\
                         再复制原来的 {} 个项目；「跳过」只复制不冲突的 {} 个。",
                        &[&count, &files, &total_text, &rest],
                    ),
                ),
                _ => (
                    tr("撤销删除"),
                    tr_fill(
                        "原位置已有 {} 个同名项目：\n{}\n\n「替换」会把这些同名项删进回收站，\
                         再还原原来的 {} 个项目；「跳过」只还原不冲突的 {} 个。",
                        &[&count, &files, &total_text, &rest],
                    ),
                ),
            };
            let mut body = body;
            if more > 0 {
                body.push_str(&format!(
                    "\n{}",
                    tr_args("…等 {more} 个", &[("more", &more.to_string())])
                ));
            }
            return Some(
                panel(message(body))
                    .title(title)
                    .primary_button_text(tr("替换"))
                    .secondary_button_text(tr("跳过"))
                    .close_button_text(tr("取消"))
                    // 删除占位项是破坏性动作，回车不能落在「替换」上。
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::ForceDisconnect { drive } = &dialog.kind {
            let letter = drive.to_ascii_uppercase();
            let body = format!(
                "{letter}: 正在使用中——有打开的文件或程序连着这个网络位置。\n\n\
                 「强制断开」会立刻取消连接，正在读写它的程序会失去句柄，\
                 未保存的内容可能丢失。"
            );
            return Some(
                panel(message(body))
                    .title(tr("断开网络驱动器"))
                    .primary_button_text(tr("强制断开"))
                    .close_button_text(tr("取消"))
                    // 破坏性动作：回车不能落在「强制断开」上（与「撤销删除」同一条理由）。
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::FlattenFolder { name, .. } = &dialog.kind {
            let body = tr_args(
                "展平「{name}」？文件移到顶层，空子文件夹会被删除；同名项保留原处。",
                &[("name", name)],
            );
            return Some(
                panel(message(body))
                    .title(tr("展平文件夹"))
                    .primary_button_text(tr("展平"))
                    .close_button_text(tr("取消"))
                    // 会删掉子目录，默认按钮落在「取消」上。
                    .default_button(ContentDialogButton::Close),
            );
        }

        if let DialogKind::Settings { draft, menu_only, clear_thumbnails } = &dialog.kind {
            let local_folder = self.current_path().is_some() && !self.core.is_searching() && !self.loading;
            let index_rows = self.index_status_rows();
            let content = settings_view(
                draft,
                *menu_only,
                *clear_thumbnails,
                local_folder,
                &index_rows,
                &self.discovered_shell_items,
                &tokens,
                context,
            );
            return Some(
                panel(content)
                    // 「选项」这个名字留给系统的文件夹选项（原生组件），这一页只放
                    // 本程序自己的设置，标题跟着区分开。
                    .title(if *menu_only { tr("自定义菜单") } else { tr("设置") })
                    .primary_button_text(tr("确定"))
                    .close_button_text(tr("取消"))
                    .default_button(ContentDialogButton::Primary),
            );
        }

        if let DialogKind::Columns { draft } = &dialog.kind {
            return Some(
                panel(columns_dialog_view(draft, &tokens, context))
                    .title(tr("选择详细信息"))
                    .primary_button_text(tr("确定"))
                    .close_button_text(tr("取消"))
                    .default_button(ContentDialogButton::Primary),
            );
        }

        if let DialogKind::Gallery { draft } = &dialog.kind {
            return Some(
                panel(gallery_dialog_view(
                    draft,
                    self.gallery_root.as_deref(),
                    &tokens,
                    context,
                ))
                    .title(tr("管理集锦"))
                    .primary_button_text(tr("完成"))
                    .close_button_text(tr("取消"))
                    .default_button(ContentDialogButton::Primary),
            );
        }

        if let DialogKind::Duplicates { state } = &dialog.kind {
            let content = duplicate_results_view(state, &tokens, context);
            // 扫描中「取消」就是关掉对话框：关掉即取消，不留一个后台任务继续读盘。
            let close = if state.running() { tr("取消") } else { tr("关闭") };
            let can_delete = state
                .report
                .as_ref()
                .is_some_and(|report| report.duplicate_files() > 0);
            let selected = state
                .report
                .as_ref()
                .map_or(0, |report| state.selection.summary(report).count);
            let mut dialog = panel(content)
                .title(tr("查找重复文件"))
                .close_button_text(close)
                // 删除不可逆地改磁盘（虽然进回收站可撤销），回车不能落在它上面。
                .default_button(ContentDialogButton::Close);
            if can_delete {
                let label = if selected > 0 {
                    tr_args(
                        "移到回收站（{count}）",
                        &[("count", &selected.to_string())],
                    )
                } else {
                    tr("移到回收站").to_string()
                };
                dialog = dialog
                    .primary_button_text(label)
                    .is_primary_button_enabled(selected > 0);
            }
            return Some(dialog);
        }

        if let DialogKind::DuplicatePermanentDelete { paths, bytes } = &dialog.kind {
            let count = paths.len();
            return Some(
                panel(message(tr_args(
                    "永久删除这 {count} 个重复文件？所在位置没有回收站，无法撤销（可回收 {size}）。",
                    &[
                        ("count", &count.to_string()),
                        ("size", &crate::format::size(*bytes, false)),
                    ],
                )))
                .title(tr("永久删除重复文件"))
                .primary_button_text(tr("删除"))
                .close_button_text(tr("取消"))
                // 危险操作默认落在「取消」上，避免回车误删。
                .default_button(ContentDialogButton::Close),
            );
        }

        let error = self.dialog_error();
        let title = match &dialog.kind {
            DialogKind::NewFolder => tr("新建文件夹").to_string(),
            DialogKind::NewFolderWithSelection { .. } => {
                tr("用所选项目新建文件夹").to_string()
            }
            DialogKind::NewShortcut { .. } => tr("创建快捷方式").to_string(),
            DialogKind::Rename { .. } => tr("重命名").to_string(),
            DialogKind::RenameVolume { drive, .. } => {
                tr_args("重命名驱动器（{drive}）", &[("drive", &drive.to_string())])
            }
            DialogKind::Properties { .. }
            | DialogKind::CompressArchive { .. }
            | DialogKind::Shortcuts
            | DialogKind::Share { .. }
            | DialogKind::PermanentDelete { .. }
            | DialogKind::RecycleDelete { .. }
            | DialogKind::EmptyRecycleBin { .. }
            | DialogKind::RestoreAll { .. }
            | DialogKind::Settings { .. }
            | DialogKind::Columns { .. }
            | DialogKind::Gallery { .. }
            | DialogKind::Conflict { .. }
            | DialogKind::RestoreConflict { .. }
            | DialogKind::MapDrive { .. }
            | DialogKind::ForceDisconnect { .. }
            | DialogKind::BatchRename { .. }
            | DialogKind::BatchReport { .. }
            | DialogKind::Duplicates { .. }
            | DialogKind::DuplicatePermanentDelete { .. }
            | DialogKind::Workspaces { .. }
            | DialogKind::WorkspaceDeleteConfirm { .. }
            | DialogKind::WorkspaceRestoreConfirm { .. }
            | DialogKind::Activity
            | DialogKind::Hashes { .. }
            | DialogKind::DataStreams { .. }
            | DialogKind::FlattenFolder { .. } => {
                unreachable!("上面已经返回")
            }
        };
        let on_text = context
            .sender()
            .callback(|text: Rc<str>| Msg::DialogDraft(text.to_string()));
        let input = TextBox::new()
            .text(&dialog.draft)
            .accepts_return(false)
            .on_text_changed(on_text);
        let input = match dialog.kind {
            DialogKind::RenameVolume { .. } => input.placeholder_text(tr("卷标（留空清除）")),
            DialogKind::NewShortcut { .. } => input
                .placeholder_text(tr("文件或文件夹的完整路径"))
                .automation_name(tr("快捷方式目标路径")),
            _ => input,
        };

        let content = StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .children((
                input,
                TextBlock::new()
                    .text(error.clone().unwrap_or_default())
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.placeholder))
                    .text_wrapping(TextWrapping::Wrap),
            ));

        Some(
            panel(content.into())
                .title(title)
                .primary_button_text(tr("确定"))
                .close_button_text(tr("取消"))
                .default_button(ContentDialogButton::Primary)
                .is_primary_button_enabled(error.is_none()),
        )
    }
}

mod duplicate;
mod widgets;

pub(in crate::explorer) use duplicate::*;
pub(in crate::explorer) use widgets::*;

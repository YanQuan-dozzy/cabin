//! 预览和详细信息窗格。
use super::super::*;
use super::super::details_metadata::{MetadataDraft, MetadataField};

impl ExplorerView {
    /// 预览窗格：标题 + 内容。内容区必须放在 `STAR` 行里，
    /// `RichTextBlock` 的 `ScrollViewer` 才有确定的高度可滚。
    pub(in crate::explorer) fn preview_pane(&self, context: &ViewContext<Self>, column: i32) -> View {
        let tokens = self.theme.tokens;
        let inner = self.side_content_width();

        let mut header: Vec<View> = vec![
            TextBlock::new()
                .text(tr("预览"))
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .into(),
        ];
        if let Some(title) = &self.preview.title {
            header.push(
                TextBlock::new()
                    .text(title)
                    .font_size(tokens.font_size_ui)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .foreground(color(tokens.palette.text_primary))
                    .text_wrapping(TextWrapping::Wrap)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(2)
                    .into(),
            );
        }
        if let Some(meta) = &self.preview.meta {
            header.push(
                TextBlock::new()
                    .text(meta)
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_wrapping(TextWrapping::Wrap)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(2)
                    .into(),
            );
        }
        if let Some(note) = &self.preview.note {
            if !note.is_empty() {
                header.push(
                    TextBlock::new()
                        .text(note)
                        .font_size(tokens.font_size_secondary)
                        .foreground(color(tokens.palette.placeholder))
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .max_lines(1)
                        .into(),
                );
            }
        }

        // 正文内边距加在内容上而不是窗格上：滚动条是 overlay，跟着 `ScrollViewer`
        // 边界走，加在窗格上会把滚动条一起推到窗格右边、顶边以内。
        let padded = |view: View| -> View {
            Border::new()
                .padding(Thickness::new(
                    tokens.preview_padding,
                    0.0,
                    tokens.preview_padding,
                    tokens.preview_padding,
                ))
                .content(view)
                .into()
        };
        // 图像和播放器也需要有界的视口。短窗口里滚动应只发生在正文区，
        // 才能读完整内容并操作底部的播放控件。
        let scroll = |view| pane_scroll(padded(view)).into();
        let body: View = match &self.preview.content {
            PreviewContent::Empty => padded(Border::new().into()),
            PreviewContent::Loading => scroll(
                TextBlock::new()
                    .text(tr("正在读取预览…"))
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.placeholder))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            ),
            PreviewContent::Image(png) => scroll(
                Image::new()
                    .source_data(EncodedImage::new(Arc::clone(png)))
                    .width(inner)
                    .max_height(inner)
                    .stretch(Stretch::Uniform)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .into(),
            ),
            PreviewContent::Media { uri, audio_only } => {
                let generation = self.preview.request_generation;
                let player = MediaPreview::new(uri.clone())
                    .revision(generation)
                    .on_failed(context.callback(move |error: String| {
                        Msg::PreviewMediaFailed { generation, error }
                    }));
                let height = if *audio_only { tokens.preview_audio_height } else { inner };
                scroll(
                    Border::new()
                        .height(height)
                        .media_preview(player)
                        .into(),
                )
            }
            PreviewContent::Shell { .. } => {
                let generation = self.preview.request_generation;
                let ready = self.preview.shell_slot.as_ref().is_some_and(|slot| slot.ready);
                let placeholder = Border::new()
                    .is_tab_stop(ready)
                    .automation_name(tr("系统文档预览"))
                    .on_got_focus(context.callback(move |_: FocusEventInfo| {
                        Msg::PreviewShellFocus { generation }
                    }))
                    .on_native_bounds_changed(context.callback(move |bounds| {
                        Msg::PreviewShellBounds { generation, bounds }
                    }));
                let mut content = vec![keyed(generation.to_string(), placeholder)];
                if !ready {
                    // 等待文案的最小尺寸不能撑大占位点，否则 HWND 会画出视口。
                    content.push(keyed("loading", Canvas::new().children((
                        TextBlock::new()
                            .text(tr("正在读取系统预览…"))
                            .font_size(tokens.font_size_ui)
                            .foreground(color(tokens.palette.placeholder))
                            .max_width(inner)
                            .text_trimming(TextTrimming::CharacterEllipsis)
                            .max_lines(1),
                    ))));
                }
                // 新选择挂载新的占位点。旧 HWND 的延迟回调不能使用这一轮版面。
                padded(Grid::new().keyed_children(content).into())
            }
            PreviewContent::Pdf(pdf) => self.pdf_preview(context, pdf, &tokens, inner),
            PreviewContent::Document(rich) => scroll(
                RichTextBlock::new()
                    .paragraphs(rich.clone())
                    .is_text_selection_enabled(true)
                    .text_wrapping(TextWrapping::Wrap)
                    .font_size(tokens.font_size_ui)
                    .into(),
            ),
            PreviewContent::Message(text) => scroll(
                TextBlock::new()
                    .text(text)
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.placeholder))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            ),
        };

        Border::new()
            .grid_column(column)
            .background(color(tokens.palette.list))
            .content(
                Grid::new()
                    .rows([GridLength::Auto, GridLength::STAR])
                    .row_spacing(tokens.icon_gap)
                    .children((
                        Border::new()
                            .padding(Thickness::new(
                                tokens.preview_padding,
                                tokens.preview_padding,
                                tokens.preview_padding,
                                0.0,
                            ))
                            .content(
                                StackPanel::new()
                                    .orientation(Orientation::Vertical)
                                    .spacing(tokens.icon_gap)
                                    .children(header),
                            ),
                        Border::new().grid_row(1).content(body),
                    )),
            )
            .into()
    }

    fn side_content_width(&self) -> f64 {
        (self.side_pane_width() - self.theme.tokens.preview_padding * 2.0).max(0.0)
    }

    fn pdf_preview(
        &self,
        context: &ViewContext<Self>,
        pdf: &PreviewPdf,
        tokens: &cabin_ui_kit::Tokens,
        width: f64,
    ) -> View {
        let generation = self.preview.request_generation;
        let index = pdf.page;
        let page_name = tr_fill("第 {} 页", &[&(index + 1).to_string()]);
        let text = |message: &str| TextBlock::new()
            .text(message)
            .font_size(tokens.font_size_ui)
            .foreground(color(tokens.palette.text_primary))
            .vertical_alignment(VerticalAlignment::Center)
            .text_wrapping(TextWrapping::Wrap);
        let body: View = if let Some(page) = &pdf.image {
            let height = width * f64::from(page.height_px) / f64::from(page.width_px.max(1));
            Image::new()
                .source_data(EncodedImage::new(Arc::clone(&page.png)))
                .width(width)
                .height(height)
                .stretch(Stretch::Uniform)
                .automation_name(&page_name)
                .horizontal_alignment(HorizontalAlignment::Center)
                .into()
        } else {
            text(tr(if pdf.failed { "不支持预览" } else { "正在读取 PDF…" })).into()
        };
        let footer = if pdf.page_count > 0 {
            // 窗格收窄时为页码保留一列。按钮短到放不下文字就显示箭头，
            // 自动化名称仍保留动作名称。
            let max_button_width = (width - tokens.icon_gap * 2.0).max(0.0) / 3.0;
            let label_width = estimate_text_width(tr("上一页"), tokens.font_size_ui);
            let button_width = max_button_width.min(label_width + tokens.icon_gap * 2.0);
            let page_button = |label: &str, icon, enabled, on_click| {
                let content: View = if button_width >= label_width {
                    text(tr(label)).into()
                } else {
                    FontIcon::new()
                        .glyph(self.theme.glyph(icon).to_string())
                        .font_size(tokens.font_size_ui)
                        .into()
                };
                Button::new()
                    .width(button_width)
                    .min_width(0.0)
                    .resource_overrides(ResourceOverrides::new().set("ButtonPadding", Thickness::uniform(0.0)))
                    .automation_name(tr(label))
                    .content(content)
                    .is_enabled(enabled)
                    .on_click(on_click)
            };
            let previous = context.callback(move |_: ()| Msg::PreviewPdfPage {
                generation, index: index.saturating_sub(1),
            });
            let next = context.callback(move |_: ()| Msg::PreviewPdfPage {
                generation, index: index + 1,
            });
            Grid::new()
                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                .column_spacing(tokens.icon_gap)
                .children((
                    page_button("上一页", IconRef::Back, index > 0, previous),
                    text(&tr_fill("{} / {} 页", &[&page_name, &pdf.page_count.to_string()]))
                        .grid_column(1).text_alignment(TextAlignment::Center),
                    page_button("下一页", IconRef::Forward, index + 1 < pdf.page_count, next)
                        .grid_column(2),
                ))
        } else {
            Grid::new()
        };
        Grid::new()
            .rows([GridLength::STAR, GridLength::Auto])
            .row_spacing(tokens.icon_gap)
            .children((
                // 滚动条浮在窗格右侧。把留白放进视口，避免它压住 PDF 页面的边缘。
                pane_scroll(Border::new()
                    .padding(Thickness::xy(tokens.preview_padding, 0.0))
                    .content(body)
                    .into()),
                Border::new()
                    .grid_row(1)
                    .padding(Thickness::new(
                        tokens.preview_padding,
                        0.0,
                        tokens.preview_padding,
                        tokens.preview_padding,
                    ))
                    .content(footer),
            ))
            .into()
    }

    /// 详细信息窗格：与预览窗格共用一个右侧槽位，竖向排列
    /// （大图标 → 名称 → 类型 → 元数据）。
    ///
    /// 普通目录使用已枚举的 `Entry` 和后台已取回的大小及图标。
    /// Win10 此电脑的磁贴使用卷缓存和对应的 Shell 图标。
    pub(in crate::explorer) fn details_pane(
        &self,
        context: &mut ViewContext<Self>,
        column: i32,
    ) -> View {
        let tokens = self.theme.tokens;
        if tokens.family.is_win11() {
            return self.win11_details_pane(context, column, &tokens);
        }
        if let Some(content) = self.this_pc_details(&tokens) {
            return details_column(column, content, &tokens);
        }
        let selected = self.core.selection.len();
        // 多选时原生只显示数量，不给单个项的图标和属性；`single_selected` 已按 1 个过滤。
        let entry = self.core.single_selected();

        let mut children: Vec<View> = Vec::new();
        match entry {
            Some(entry) => {
                let icon: View = match &self.details_icon {
                    Some(png) => Image::new()
                        .source_data(EncodedImage::new(Arc::clone(png)))
                        .width(tokens.details_icon_size)
                        .height(tokens.details_icon_size)
                        .stretch(Stretch::Uniform)
                        .into(),
                    // 图标还在路上：同尺寸文件夹字形占位，文字起点不跳。
                    None => FontIcon::new()
                        .glyph(self.theme.glyph(IconRef::Folder).to_string())
                        .font_size(tokens.details_icon_size)
                        .foreground(color(tokens.palette.folder_icon))
                        .into(),
                };
                children.push(
                    Border::new()
                        .horizontal_alignment(HorizontalAlignment::Center)
                        .content(icon)
                        .into(),
                );
                children.push(
                    TextBlock::new()
                        .text(display_name(entry, self.core.settings.show_known_extensions))
                        .font_size(tokens.font_size_ui)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .foreground(color(tokens.palette.text_primary))
                        .text_wrapping(TextWrapping::Wrap)
                        .into(),
                );
                // 原生把类型放在名称正下方当副标题，不再重复成一行「类型：…」。
                children.push(
                    TextBlock::new()
                        .text(format::entry_kind(entry))
                        .font_size(tokens.font_size_secondary)
                        .foreground(color(tokens.palette.text_secondary))
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .max_lines(1)
                        .into(),
                );
                children.push(details_pair(
                    "修改日期",
                    &format::timestamp(entry.mtime),
                    &tokens,
                ));
                children.push(details_pair(
                    "创建日期",
                    &format::timestamp(entry.ctime),
                    &tokens,
                ));
                // 访问日期与属性直接取内存里的枚举结果，不额外读属性存储；
                // 虚拟位置没有访问时间时这一行留空，与创建日期的处理一致。
                children.push(details_pair(
                    "访问日期",
                    &format::timestamp(entry.atime),
                    &tokens,
                ));
                children.push(details_pair("大小", &self.details_size_text(entry), &tokens));
                if let Some((width, height)) = self.details_dimensions() {
                    children.push(details_pair(
                        "分辨率",
                        &format::resolution(width, height),
                        &tokens,
                    ));
                }
                if let Some(path) = entry.parent.as_path() {
                    children.push(details_pair("位置", &path.to_string_lossy(), &tokens));
                }
                children.push(details_pair(
                    "属性",
                    // 属性组合串按词元翻译，与属性列 / 分组标题同一份规则。
                    &cabin_core::entry::attributes_display_text(
                        &cabin_core::entry::attributes_text(entry.attrs),
                    ),
                    &tokens,
                ));
                self.append_metadata_fields(context, &mut children, &tokens, details_pair);
            }
            None => {
                children.push(
                    TextBlock::new()
                        .text(if selected > 1 {
                            tr_args("已选择 {selected} 个项目", &[("selected", &selected.to_string())])
                        } else {
                            tr("选择一个项目以查看详细信息").to_string()
                        })
                        .font_size(tokens.font_size_ui)
                        .foreground(color(tokens.palette.text_secondary))
                        .text_wrapping(TextWrapping::Wrap)
                        .into(),
                );
                // 多选时原生也给合计大小（只有全是文件时才给，混了文件夹就没有意义）。
                // 口径直接复用状态栏那份，避免两处各算一遍还给出不同的数。
                if selected > 1 {
                    if let Some(bytes) = self.core.status_segments().size {
                        children.push(details_pair("大小", &format::size(bytes, false), &tokens));
                    }
                }
            }
        }

        details_column(
            column,
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children(children)
                .into(),
            &tokens,
        )
    }

    fn win11_details_pane(
        &self,
        context: &mut ViewContext<Self>,
        column: i32,
        tokens: &cabin_ui_kit::Tokens,
    ) -> View {
        let content: View = if let Some(entry) = self.core.single_selected() {
            let icon_size = tokens.details_icon_size * 2.0;
            // 缩略图按横幅大小铺开（原生就是这样显示图片 / 文档）；类型图标保持固定边长，
            // 把 96px 图标拉满横幅只会糊。
            let preview_width = (self.side_content_width() - tokens.preview_padding * 2.0).max(icon_size);
            let preview_height = (tokens.details_preview_height - tokens.preview_padding).max(icon_size);
            let icon: View = match &self.details_icon {
                Some(png) if self.details_icon_thumbnail => Image::new()
                    .source_data(EncodedImage::new(Arc::clone(png)))
                    .width(preview_width)
                    .height(preview_height)
                    .stretch(Stretch::Uniform)
                    .into(),
                Some(png) => Image::new()
                    .source_data(EncodedImage::new(Arc::clone(png)))
                    .width(icon_size)
                    .height(icon_size)
                    .stretch(Stretch::Uniform)
                    .into(),
                None if entry.is_dir => {
                    cabin_ui_kit::folder_placeholder(icon_size, tokens.palette.folder_icon)
                }
                None => FontIcon::new()
                    .glyph(self.theme.glyph(IconRef::Document).to_string())
                    .font_size(icon_size)
                    .foreground(color(tokens.palette.text_secondary))
                    .into(),
            };
            let file_banner = Border::new()
                .height(tokens.details_preview_height)
                .corner_radius(tokens.corner_radius)
                .background(color(tokens.palette.row_hover))
                .content(
                    Border::new()
                        .horizontal_alignment(HorizontalAlignment::Center)
                        .vertical_alignment(VerticalAlignment::Center)
                        .content(icon),
                );
            let label = TextBlock::new()
                .text(display_name(entry, self.core.settings.show_known_extensions))
                .font_size(tokens.details_title_size)
                .font_weight(FontWeight::SEMI_BOLD)
                .foreground(color(tokens.palette.text_primary))
                .text_wrapping(TextWrapping::Wrap);

            let enabled = |command| self.core.command_state(command).enabled;
            // 极窄窗口会压缩窗格。两个按钮的文字及内边距放不下时改为上下排列。
            let actions_width = estimate_text_width("共享属性", tokens.font_size_secondary)
                + tokens.icon_gap * 9.0;
            let actions = StackPanel::new()
                .orientation(if self.side_content_width() >= actions_width {
                    Orientation::Horizontal
                } else {
                    Orientation::Vertical
                })
                .spacing(tokens.icon_gap)
                .children((
                    state_button(
                        "共享",
                        enabled(CommandId::Share),
                        context.callback(|_: ()| Msg::ShareRequested),
                        tokens,
                    ),
                    state_button(
                        "属性",
                        enabled(CommandId::Properties),
                        context.callback(|_: ()| Msg::Properties),
                        tokens,
                    ),
                ));
            let mut fields = vec![
                win11_details_field("类型", &format::entry_kind(entry), tokens),
                win11_details_field("大小", &self.details_size_text(entry), tokens),
            ];
            if let Some(path) = entry.parent.as_path() {
                fields.push(win11_details_field("文件位置", &path.to_string_lossy(), tokens));
            }
            fields.push(win11_details_field(
                "修改日期",
                &format::timestamp(entry.mtime),
                tokens,
            ));
            if let Some((width, height)) = self.details_dimensions() {
                fields.push(win11_details_field(
                    "分辨率",
                    &format::resolution(width, height),
                    tokens,
                ));
            }
            // 与 Win10 窗格同一组文案：访问日期接在日期字段之后，属性收在基础字段末尾。
            fields.push(win11_details_field(
                "访问日期",
                &format::timestamp(entry.atime),
                tokens,
            ));
            fields.push(win11_details_field(
                "属性",
                &cabin_core::entry::attributes_display_text(
                    &cabin_core::entry::attributes_text(entry.attrs),
                ),
                tokens,
            ));
            self.append_metadata_fields(context, &mut fields, tokens, win11_details_field);

            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.preview_padding)
                .children((
                    file_banner,
                    label,
                    actions,
                    Border::new()
                        .height(tokens.hairline_width)
                        .background(color(tokens.palette.divider)),
                    StackPanel::new()
                        .orientation(Orientation::Vertical)
                        .spacing(tokens.icon_gap)
                        .children(fields),
                ))
                .into()
        } else {
            let count = self.core.selection.len();
            let label = if count > 1 {
                tr_args("已选择 {count} 个项目", &[("count", &count.to_string())])
            } else {
                tr("选择一个项目以查看详细信息").to_string()
            };
            let mut rows = vec![
                TextBlock::new()
                    .text(label)
                    .font_size(tokens.details_title_size)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            ];
            if count > 1 {
                if let Some(bytes) = self.core.status_segments().size {
                    rows.push(win11_details_field("大小", &format::size(bytes, false), tokens));
                }
            }
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children(rows)
                .into()
        };

        details_column(column, content, tokens)
    }

    /// 当前选中项的图片像素尺寸。属性还没读完或不是图片时为空。
    fn details_dimensions(&self) -> Option<(u32, u32)> {
        self.details_metadata
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.dimensions)
    }

    fn details_size_text(&self, entry: &Entry) -> String {
        if !entry.is_dir {
            return format::size(entry.size, false);
        }
        // 用当前目录的后台结果，选择变化时先隐藏上一项的大小。
        match (
            self.details_size_item.as_ref() == Some(&entry.id),
            self.details_size_ready,
            self.details_size,
        ) {
            (true, false, _) => tr("正在计算…").to_string(),
            (true, true, Some(bytes)) => cabin_fs_win::format_size(bytes),
            _ => "—".to_string(),
        }
    }

    fn this_pc_details(&self, tokens: &cabin_ui_kit::Tokens) -> Option<View> {
        let location = self.selected_this_pc_location()?;
        let name = self.selected_this_pc_name()?;
        let drive = self.selected_this_pc_drive();
        let kind = match drive {
            Some(drive) => drive.kind_label().unwrap_or("驱动器"),
            None => match self.this_pc_places.iter().find(|place| place.location == location) {
                Some(place) if place.kind == ThisPcKind::Folder => "文件夹",
                _ => "设备",
            },
        };

        let title = StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap / 2.0)
            .children((
                TextBlock::new()
                    .text(name)
                    .font_size(tokens.details_title_size)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .foreground(color(tokens.palette.text_primary))
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(2),
                static_text(kind, tokens),
            ));
        // 详情区复用此电脑的 96px Shell 位图，给大图标留出固定空间。
        let preview = Grid::new()
            .height(tokens.details_preview_height)
            .rows([GridLength::Auto, GridLength::STAR])
            .children((
                title,
                Border::new()
                    .grid_row(1)
                    .vertical_alignment(VerticalAlignment::Bottom)
                    .horizontal_alignment(HorizontalAlignment::Left)
                    .content(self.this_pc_location_icon(&location, tokens.details_icon_size * 2.0)),
            ));

        let mut fields = Vec::new();
        if let Some(drive) = drive {
            // 卷属性的标签较长，沿用属性对话框的标签列宽。
            let label_width = tokens.property_label_width;
            let pair = |label: &str, value: &str| {
                details_field(label, details_value(value, tokens), label_width, tokens)
            };
            if let Some(space) = drive.space.filter(|space| space.total != 0) {
                let bar_width = (self.side_content_width() - label_width).max(0.0);
                fields.push(details_field(
                    "已用空间",
                    drive_capacity_bar_for_width(space.free, space.total, bar_width, tokens),
                    label_width,
                    tokens,
                ));
                fields.push(pair("可用空间", &format::capacity_amount(space.free, space.total)));
                fields.push(pair("总大小", &format::capacity_amount(space.total, space.total)));
            }
            if let Some(filesystem) = drive.filesystem.as_deref() {
                fields.push(pair("文件系统", filesystem));
            }
            if let Some(status) = self.this_pc_bitlocker_status(drive) {
                fields.push(pair("BitLocker 状态", status));
            }
        } else if let Some(path) = location.as_path() {
            fields.push(details_pair("位置", &path.to_string_lossy(), tokens));
        }

        Some(StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .children((
                preview,
                StackPanel::new()
                    .orientation(Orientation::Vertical)
                    .spacing(tokens.icon_gap / 2.0)
                    .children(fields),
            ))
            .into())
    }
}

impl ExplorerView {
    fn append_metadata_fields(
        &self,
        context: &mut ViewContext<Self>,
        rows: &mut Vec<View>,
        tokens: &cabin_ui_kit::Tokens,
        field_view: fn(&str, &str, &cabin_ui_kit::Tokens) -> View,
    ) {
        if let Some(entry) = self.core.single_selected() {
            let sharing = self.sharing_for(entry);
            if let Some(status) = sharing.status {
                rows.push(field_view("共享", status, tokens));
            }
            if let Some(names) = &sharing.shared_with {
                rows.push(field_view("共享对象", names, tokens));
            }
            if let Some(state) = entry.cloud {
                rows.push(field_view("状态", state.label(), tokens));
            }
        }
        let metadata = &self.details_metadata;
        if let Some(snapshot) = &metadata.snapshot {
            for field in MetadataField::ALL {
                let value = field.display(snapshot);
                let editable = field.writable(snapshot);
                if !value.is_empty() || editable {
                    rows.push(field_view(
                        field.label(),
                        if value.is_empty() { tr("未设置") } else { &value },
                        tokens,
                    ));
                }
                if let Some(draft) = metadata.draft.as_ref().filter(|draft| draft.field == field) {
                    rows.push(self.metadata_editor(context, draft, tokens));
                } else if editable && metadata.draft.is_none() {
                    let generation = metadata.generation;
                    rows.push(state_button(
                        &tr_args("编辑{field}", &[("field", field.label())]),
                        !metadata.saving(),
                        context.callback(move |_: ()| Msg::DetailsMetadata(MetadataMessage::Edit(generation, field))),
                        tokens,
                    ));
                }
            }
            if let Some(date) = snapshot.date_taken {
                rows.push(field_view("拍摄日期", &format::timestamp(date), tokens));
            }
            if snapshot.rating > 0 || snapshot.rating_writable {
                let stars = format::rating(snapshot.rating);
                rows.push(field_view(
                    "评级",
                    if stars.is_empty() { tr("未评级") } else { &stars },
                    tokens,
                ));
                // 原生点第 N 颗星就是 N 星评级；再点当前星级等于清除，省一个"清除"按钮。
                if snapshot.rating_writable && metadata.draft.is_none() {
                    let generation = metadata.generation;
                    let saving = metadata.saving();
                    let current = snapshot.rating;
                    let buttons: Vec<View> = (1..=5u8)
                        .map(|value| {
                            let next = if current == value { 0 } else { value };
                            state_button(
                                "★",
                                !saving,
                                context.callback(move |_: ()| {
                                    Msg::DetailsMetadata(MetadataMessage::SetRating(generation, next))
                                }),
                                tokens,
                            )
                        })
                        .collect();
                    rows.push(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(tokens.icon_gap / 2.0)
                            .children(buttons)
                            .into(),
                    );
                }
            }
        }
        if let Some(notice) = metadata.notice.as_deref().or_else(|| {
            (metadata.saving() && metadata.draft.is_some()).then(|| tr("正在保存…"))
        }) {
            rows.push(TextBlock::new()
                .text(notice)
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .text_wrapping(TextWrapping::Wrap)
                .into());
        }
    }

    fn metadata_editor(
        &self,
        context: &mut ViewContext<Self>,
        draft: &MetadataDraft,
        tokens: &cabin_ui_kit::Tokens,
    ) -> View {
        let metadata = &self.details_metadata;
        let (id, multiline) = (draft.id, draft.field.multiline());
        let saving = metadata.saving();
        let can_save = metadata.can_save();
        let reference = metadata.input.clone();
        context.use_effect("details-metadata-editor", id, move || {
            let _ = reference.request_keyboard_focus();
            None
        });
        let focused = Rc::clone(&metadata.input_focused);
        let blurred = Rc::clone(&metadata.input_focused);
        let keys = context.sender();
        let input = Border::new()
            .on_got_focus(Callback::new(move |_: FocusEventInfo| focused.set(true)))
            .on_lost_focus(Callback::new(move |_: FocusEventInfo| blurred.set(false)))
            .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
                let command = if !saving && info.key == VirtualKey::ESCAPE {
                    MetadataMessage::Cancel(id)
                } else if !multiline && can_save && info.key == VirtualKey::ENTER {
                    MetadataMessage::Save(id)
                } else {
                    return false;
                };
                keys.send(Msg::DetailsMetadata(command))
            }))
            .content(TextBox::new()
                .element_ref(&metadata.input)
                .automation_name(draft.field.label())
                .text(&draft.text)
                .accepts_return(multiline)
                .text_wrapping(TextWrapping::Wrap)
                .is_read_only(saving)
                .on_text_changed(context.callback(move |text: Rc<str>| {
                    Msg::DetailsMetadata(MetadataMessage::Draft(id, text.to_string()))
                })));
        let save = state_button("保存", can_save,
            context.callback(move |_: ()| Msg::DetailsMetadata(MetadataMessage::Save(id))), tokens);
        let cancel = state_button("取消", !saving,
            context.callback(move |_: ()| Msg::DetailsMetadata(MetadataMessage::Cancel(id))), tokens);
        let mut children = vec![input.into()];
        if multiline {
            children.push(TextBlock::new()
                .text(tr_args("每行一个{field}", &[("field", draft.field.label())]))
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .text_wrapping(TextWrapping::Wrap)
                .into());
        }
        children.push(StackPanel::new().orientation(Orientation::Horizontal)
            .spacing(tokens.icon_gap).children((save, cancel)).into());
        StackPanel::new().orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap).children(children).into()
    }
}

fn win11_details_field(label: &str, value: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    Grid::new()
        .columns([GridLength::Pixel(tokens.details_label_width), GridLength::STAR])
        .column_spacing(tokens.icon_gap)
        .children((
            TextBlock::new()
                .text(tr(label))
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary)),
            TextBlock::new()
                .grid_column(1)
                .text(value)
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_primary))
                .text_alignment(TextAlignment::Right)
                .text_wrapping(TextWrapping::Wrap)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(2),
        ))
        .into()
}

fn details_column(column: i32, content: View, tokens: &cabin_ui_kit::Tokens) -> View {
    Border::new()
        .grid_column(column)
        .background(color(tokens.palette.list))
        .content(pane_scroll(
            Border::new()
                .padding(Thickness::uniform(tokens.preview_padding))
                .content(content)
                .into(),
        ))
        .into()
}

fn pane_scroll(content: View) -> ScrollViewer {
    ScrollViewer::new()
        .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
        .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
        .content(content)
}

/// 预览标题下的元数据：`JPG 文件 · 2.35 MB · 2026/11/17 10:23`。
pub(in crate::explorer) fn preview_meta(entry: &Entry) -> String {
    let mut parts = vec![format::entry_kind(entry)];
    if !entry.is_dir {
        parts.push(format::size(entry.size, false));
    }
    let date = format::timestamp(entry.mtime);
    if !date.is_empty() {
        parts.push(date);
    }
    parts.join(" · ")
}

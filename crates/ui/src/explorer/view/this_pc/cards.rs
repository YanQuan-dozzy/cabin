use super::*;

impl ExplorerView {
    /// 非平铺档位的格子尺寸：紧凑行与大图标行按可用宽度平分成列，图标档位用 token 的格子。
    pub(in crate::explorer) fn this_pc_card_metrics(&self, mode: ViewMode) -> (usize, f64) {
        let tokens = self.theme.tokens;
        let available = self.this_pc_available();
        match mode {
            ViewMode::SmallIcons | ViewMode::List | ViewMode::Content => {
                let columns = tile_columns(
                    available,
                    tokens.device_list_width,
                    tokens.icon_gap,
                    self.this_pc_max_columns(),
                );
                (columns, this_pc_room_width(available, columns, tokens.icon_gap))
            }
            _ => {
                let cell = tokens.icon_cell(mode).0.max(tokens.this_pc_tile_width);
                (tile_columns(available, cell, tokens.icon_gap, 8), cell)
            }
        }
    }

    pub(in crate::explorer) fn this_pc_card_height(&self, mode: ViewMode, drive: bool) -> f64 {
        let tokens = self.theme.tokens;
        match mode {
            ViewMode::SmallIcons | ViewMode::List => tokens.row_height,
            ViewMode::Content => tokens.this_pc_device_height,
            _ => {
                let (_, cell_height) = tokens.icon_cell(mode);
                if drive {
                    // 图标档位下盘符在名称下方还有容量条与数值。
                    cell_height
                        + tokens.drive_bar_height
                        + tokens.font_size_secondary
                        + tokens.icon_gap * 2.0
                } else {
                    cell_height
                }
            }
        }
    }

    /// 两组卡片 + 可选的表头放进同一个滚动区，键盘行宽与焦点目标一并算好。
    #[allow(clippy::too_many_arguments)]
    pub(in crate::explorer) fn this_pc_assembled(
        &self,
        context: &mut ViewContext<Self>,
        column: i32,
        leading: Vec<View>,
        folders: Vec<(EntryId, View)>,
        folder_columns: usize,
        folder_gap: f64,
        devices: Vec<(EntryId, View)>,
        device_columns: usize,
        device_gap: f64,
    ) -> View {
        let (folder_views, mut row_lengths, mut ids) = self.this_pc_group(
            context,
            tr("文件夹"),
            false,
            folder_columns,
            folder_gap,
            folders,
        );
        let (device_views, device_rows, device_ids) = self.this_pc_group(
            context,
            tr("设备和驱动器"),
            true,
            device_columns,
            device_gap,
            devices,
        );
        row_lengths.extend(device_rows);
        ids.extend(device_ids);
        let mut sections = leading;
        sections.extend(folder_views);
        sections.extend(device_views);
        let on_key =
            self.this_pc_keys(context, row_lengths, self.this_pc_focus_targets(&ids));
        self.this_pc_container(context, column, sections, on_key)
    }

    /// 一组：折叠标题 + 等宽格子。返回这一组的视图、键盘行宽与项目 id。
    pub(in crate::explorer) fn this_pc_group(
        &self,
        context: &mut ViewContext<Self>,
        label: &str,
        devices: bool,
        columns: usize,
        gap: f64,
        mut cards: Vec<(EntryId, View)>,
    ) -> (Vec<View>, Vec<usize>, Vec<EntryId>) {
        if cards.is_empty() {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        let order = self.this_pc_order();
        let mut views = Vec::new();
        if order.grouped {
            views.push(self.this_pc_group_header(context, label, cards.len(), devices, &self.theme.tokens));
            if self.this_pc_collapsed[usize::from(devices)] {
                return (views, Vec::new(), Vec::new());
            }
        }
        // 和方向键的焦点表共用同一序列，不能只移动画出来的卡片。
        order.arrange(&mut cards, |(id, _)| self.this_pc_fields(id), &WindowsNameOrder);
        let columns = columns.max(1);
        let row_lengths = cards.chunks(columns).map(<[_]>::len).collect();
        let ids = cards.iter().map(|(id, _)| id.clone()).collect();
        views.push(this_pc_grid(
            cards.into_iter().map(|(_, view)| view),
            columns,
            gap,
        ));
        (views, row_lengths, ids)
    }

    pub(in crate::explorer) fn this_pc_container(
        &self,
        context: &ViewContext<Self>,
        column: i32,
        sections: Vec<View>,
        on_key: RoutedCallback<KeyEventInfo>,
    ) -> View {
        let tokens = self.theme.tokens;
        let fluent_tiles = tokens.family.is_win11() && self.listing_view_mode() == ViewMode::Tiles;
        // 空白处只用来清选择 / 呼背景菜单，格子自己会吞掉指针事件。
        let on_background =
            context
                .sender()
                .callback(|info: PointerEventInfo| Msg::ThisPcBackgroundPressed {
                    window_x: info.window_x,
                    window_y: info.window_y,
                    right: info.is_right_button_pressed,
                });
        self.focus_area.files_target(Border::new().grid_column(column))
            .allow_focus_on_interaction(true)
            .background(color(tokens.palette.list))
            .padding(Thickness::new(tokens.list_inset, 0.0, 0.0, 0.0))
            .on_pointer_pressed(on_background)
            .on_preview_key_down(on_key)
            .content(
                ScrollViewer::new()
                    .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                    .content(
                        Border::new()
                            .padding(Thickness::new(
                                0.0,
                                tokens.icon_gap,
                                tokens.scroll_overlay_gutter(),
                                0.0,
                            ))
                            .content(
                                StackPanel::new()
                                    .orientation(Orientation::Vertical)
                                    .spacing(if fluent_tiles { 0.0 } else { tokens.icon_gap })
                                    .children(sections),
                            ),
                    ),
            )
            .into()
    }

    /// 小图标 / 列表 / 内容 / 图标档位里的文件夹、命名空间设备：只在格子内容上有差别。
    pub(in crate::explorer) fn this_pc_place_card(
        &self,
        context: &mut ViewContext<Self>,
        place: &ThisPcPlace,
        mode: ViewMode,
        width: f64,
        height: f64,
    ) -> View {
        let tokens = self.theme.tokens;
        let edge = this_pc_mode_icon_edge(mode, width, &tokens);
        let icon = self.this_pc_location_icon(&place.location, edge);
        let ink = self.this_pc_tile_text(&place.location, tokens.palette.text_primary);
        let label = TextBlock::new()
            .text(&place.name)
            .font_family(tokens.font_ui)
            .font_size(tokens.font_size_ui)
            .foreground(ink)
            .text_trimming(TextTrimming::CharacterEllipsis);
        let content = match mode {
            // 小图标 / 列表 / 内容：图标在左，名称在右。
            ViewMode::SmallIcons | ViewMode::List | ViewMode::Content => {
                this_pc_icon_and_text(icon, edge, label.max_lines(1).into(), &tokens)
            }
            // 各档图标：图标在上、名称居中在下。
            _ => StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap / 2.0)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    icon,
                    label
                        .text_alignment(TextAlignment::Center)
                        .max_width((width - tokens.icon_gap * 2.0).max(0.0))
                        .max_lines(2),
                ))
                .into(),
        };
        self.this_pc_tile(context, &place.location, &place.name, (width, height), content)
    }

    /// 盘符卡片：紧凑行只写名称，内容视图补容量文字，图标档位在名称下方带容量条。
    pub(in crate::explorer) fn this_pc_drive_card(
        &self,
        context: &mut ViewContext<Self>,
        drive: &DriveInfo,
        mode: ViewMode,
        width: f64,
        height: f64,
    ) -> View {
        let tokens = self.theme.tokens;
        let location = EntryId::from(drive.path.as_path());
        let edge = this_pc_mode_icon_edge(mode, width, &tokens);
        let icon = self.this_pc_location_icon(&location, edge);
        let label_text = self.this_pc_drive_label(drive);
        let ink = self.this_pc_tile_text(&location, tokens.palette.text_primary);
        let muted = self.this_pc_tile_text(&location, tokens.palette.text_secondary);
        let space = drive.space.filter(|space| space.total != 0);
        let capacity = space.map(|space| format::capacity_line(space.free, space.total));
        let mut accessible = label_text.clone();
        if let Some(capacity) = &capacity {
            accessible = format!("{label_text}，{capacity}");
        }
        let label = |lines: i32| -> View {
            TextBlock::new()
                .text(&label_text)
                .font_family(tokens.font_ui)
                .font_size(tokens.font_size_ui)
                .foreground(ink)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(lines)
                .into()
        };
        let capacity_text = || -> View {
            TextBlock::new()
                .text(capacity.as_deref().unwrap_or_default())
                .font_family(tokens.font_ui)
                .font_size(tokens.font_size_secondary)
                .foreground(muted)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_width((width - tokens.icon_gap * 4.0).max(0.0))
                .max_lines(1)
                .into()
        };
        let content = match mode {
            ViewMode::SmallIcons | ViewMode::List => {
                this_pc_icon_and_text(icon, edge, label(1), &tokens)
            }
            ViewMode::Content => {
                let mut lines: Vec<View> = vec![label(1)];
                if capacity.is_some() {
                    lines.push(capacity_text());
                }
                this_pc_icon_and_text(
                    icon,
                    edge,
                    StackPanel::new()
                        .orientation(Orientation::Vertical)
                        .spacing(tokens.icon_gap / 3.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children(lines)
                        .into(),
                    &tokens,
                )
            }
            _ => {
                let mut children: Vec<View> = vec![icon, label(2)];
                if let Some(space) = space {
                    // 图标档位下容量条和名称同宽，原生也是这样铺在图标下方。
                    children.push(drive_capacity_bar_for_width(
                        space.free,
                        space.total,
                        edge,
                        &tokens,
                    ));
                    if capacity.is_some() {
                        children.push(capacity_text());
                    }
                }
                StackPanel::new()
                    .orientation(Orientation::Vertical)
                    .spacing(tokens.icon_gap / 3.0)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children(children)
                    .into()
            }
        };
        self.this_pc_tile(context, &location, &accessible, (width, height), content)
    }

    pub(in crate::explorer) fn this_pc_details_place(
        &self,
        context: &mut ViewContext<Self>,
        place: &ThisPcPlace,
        width: f64,
        height: f64,
    ) -> View {
        let content = self.this_pc_details_row(
            &place.location,
            &place.name,
            tr("系统文件夹"),
            "",
            "",
        );
        self.this_pc_tile(context, &place.location, &place.name, (width, height), content)
    }

    pub(in crate::explorer) fn this_pc_details_drive(
        &self,
        context: &mut ViewContext<Self>,
        drive: &DriveInfo,
        width: f64,
        height: f64,
    ) -> View {
        let location = EntryId::from(drive.path.as_path());
        let label = self.this_pc_drive_label(drive);
        let kind = drive.kind_label().unwrap_or_default();
        let (total, free) = drive
            .space
            .filter(|space| space.total != 0)
            .map_or_else(|| (String::new(), String::new()), |space| {
                (
                    format::capacity_amount(space.total, space.total),
                    format::capacity_amount(space.free, space.total),
                )
            });
        let accessible = if free.is_empty() {
            label.clone()
        } else {
            format!("{label}，{free}")
        };
        let content = self.this_pc_details_row(&location, &label, kind, &total, &free);
        self.this_pc_tile(context, &location, &accessible, (width, height), content)
    }

    /// 详细信息的一行：图标 + 名称，后面依次是类型、总共大小、可用空间。
    pub(in crate::explorer) fn this_pc_details_row(
        &self,
        location: &EntryId,
        label: &str,
        kind: &str,
        total: &str,
        free: &str,
    ) -> View {
        let tokens = self.theme.tokens;
        let icon_size = tokens.details_row_icon_size;
        let icon = self.this_pc_location_icon(location, icon_size);
        let ink = self.this_pc_tile_text(location, tokens.palette.text_primary);
        let muted = self.this_pc_tile_text(location, tokens.palette.text_secondary);
        Grid::new()
            .columns([
                GridLength::STAR,
                GridLength::Pixel(tokens.col_type_width),
                GridLength::Pixel(tokens.col_size_width),
                GridLength::Pixel(tokens.col_size_width),
            ])
            .children((
                Border::new().padding(Thickness::xy(tokens.details_column_padding, 0.0)).content(
                    Grid::new()
                        .columns([GridLength::Pixel(icon_size), GridLength::STAR])
                        .column_spacing(tokens.icon_gap)
                        .children((
                            icon,
                            TextBlock::new()
                                .text(label)
                                .grid_column(1)
                                .font_family(tokens.font_ui)
                                .font_size(tokens.font_size_ui)
                                .foreground(ink)
                                .text_trimming(TextTrimming::CharacterEllipsis)
                                .max_lines(1)
                                .vertical_alignment(VerticalAlignment::Center),
                        )),
                ),
                rows::cell(kind, 1, muted, false, &tokens),
                rows::cell(total, 2, muted, true, &tokens),
                rows::cell(free, 3, muted, true, &tokens),
            ))
            .into()
    }

    /// 详细信息列头：名称 / 类型 / 总共大小 / 可用空间，与行共用同一组列宽。
    pub(in crate::explorer) fn this_pc_details_header(&self, tokens: &cabin_ui_kit::Tokens) -> View {
        let cell = |label: &str, column: i32, right: bool| {
            TextBlock::new()
                .text(tr(label))
                .font_family(tokens.font_ui)
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .text_alignment(if right {
                    TextAlignment::Right
                } else {
                    TextAlignment::Left
                })
                .max_lines(1)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .grid_column(column)
                .padding(Thickness::xy(tokens.details_column_padding, 0.0))
                .vertical_alignment(VerticalAlignment::Center)
        };
        Border::new()
            .height(tokens.header_height)
            .content(
                Grid::new()
                    .columns([
                        GridLength::STAR,
                        GridLength::Pixel(tokens.col_type_width),
                        GridLength::Pixel(tokens.col_size_width),
                        GridLength::Pixel(tokens.col_size_width),
                    ])
                    .children((
                        cell("名称", 0, false),
                        cell("类型", 1, false),
                        cell("总共大小", 2, true),
                        cell("可用空间", 3, true),
                    )),
            )
            .into()
    }
}

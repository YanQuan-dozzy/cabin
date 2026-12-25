use super::*;

impl ExplorerView {
    /// 最近文件表格的列头（名称 / 访问日期 / 账户 / 活动）。
    pub(in crate::explorer) fn home_table_header(&self, tokens: &cabin_ui_kit::Tokens) -> View {
        let cell = |label: &str, column: i32| {
            TextBlock::new()
                .text(tr(label))
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .grid_column(column)
                .max_lines(1)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center)
        };
        home_table_grid(tokens)
            .min_height(tokens.header_height)
            .children((
                cell("名称", 1),
                cell("访问日期", 2),
                cell("账户", 3),
                cell("活动", 4),
            ))
            .into()
    }

    /// 一行文件：图标 + 名称（下方是所在位置）+ 访问日期。
    pub(in crate::explorer) fn home_table_row(
        &self,
        sender: &LocalSender<Msg>,
        path: &Path,
        label: &str,
        kind: HomeItemKind,
        used: Option<std::time::SystemTime>,
    ) -> View {
        let tokens = self.theme.tokens;
        let icon = self.home_icon(path, false, tokens.details_row_icon_size);
        // 显示名跟随「文件扩展名」，类型筛选、打开和右键仍使用完整路径。
        let label = if !self.core.settings.show_known_extensions
            && cabin_core::entry::extension_of(label).is_some_and(|ext| cabin_shell_win::is_known_extension(&ext))
        {
            cabin_core::entry::display_stem(label)
        } else {
            label
        };
        let date = used
            .map(|time| crate::format::timestamp(cabin_core::FileTime::from_system_time(time)))
            .unwrap_or_default();
        let row = home_file_row_win11(
            icon,
            label,
            &self.home_location_text(path),
            &date,
            sender.callback({
                let target = path.to_path_buf();
                move |()| Msg::OpenPath(target.clone())
            }),
            &tokens,
        );
        self.home_button(sender, path, label, kind, row, false)
            .tooltip(path.to_string_lossy())
    }

    pub(in crate::explorer) fn home_recent_win10(&self, sender: &LocalSender<Msg>) -> Option<View> {
        let tokens = self.theme.tokens;
        let paths = self.recent_file_paths();
        if paths.len() == 0 {
            return None;
        }
        let collapsed = self.home_recent_collapsed;
        let header = Self::device_group_header(
            tr("最近使用的文件"),
            Some(paths.len()),
            collapsed,
            self.theme.glyph(if collapsed { IconRef::ChevronRight } else { IconRef::ChevronDown }),
            sender.callback(|_: PointerEventInfo| Msg::HomeRecentToggle),
            &tokens,
        );
        if collapsed {
            return Some(header);
        }
        let rows = paths.map(|path| {
            let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
            let location = self.quick_access_location(path);
            let row = recent_file_row_win10(
                self.home_icon(path, false, tokens.home_recent_icon_size),
                &label,
                &location,
                sender.callback({
                    let target = path.to_path_buf();
                    move |()| Msg::OpenPath(target.clone())
                }),
                &tokens,
            );
            keyed(
                Self::nav_key(path),
                self.home_button(sender, path, &label, HomeItemKind::Recent, row, false)
                    .tooltip(path.to_string_lossy()),
            )
        });
        Some(StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .children((
                header,
                Border::new()
                    .padding(Thickness::new(tokens.list_inset + tokens.icon_gap * 2.0, 0.0, 0.0, 0.0))
                    .content(StackPanel::new().orientation(Orientation::Vertical).keyed_children(rows)),
            ))
            .into())
    }

    pub(in crate::explorer) fn home_recommended_section(&self, sender: &LocalSender<Msg>) -> Option<View> {
        let items = self.recommended_items();
        if items.is_empty() {
            return None;
        }
        let tokens = self.theme.tokens;
        let rows = items.iter().enumerate().map(|(index, item)| {
            let id = item.id.clone();
            let open = sender.callback(move |()| Msg::OpenHomeRecommendation(id.clone()));
            let path = item.path.as_deref();
            let surface = self.home_item_surface(path, &item.name, item.is_folder, open);
            // 推荐项没有可执行的主页右键菜单，只保留与卡片一致的悬停底色。
            let item = Border::new()
                .corner_radius(CornerRadius::uniform(tokens.corner_radius))
                .hover_background(Color::transparent(), color(tokens.palette.row_hover))
                .content(surface);
            let row = match path {
                Some(path) => item.tooltip(path.to_string_lossy()),
                None => item.into(),
            };
            keyed(index.to_string(), row)
        });
        Some(home_section(
            "推荐",
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .keyed_children(rows)
                .into(),
            &self.theme.tokens,
        ))
    }

    /// 快速访问卡片：图标 + 名称 + 位置描述 + 图钉（仅固定项）。
    pub(super) fn home_tile(&self, sender: &LocalSender<Msg>, place: &NavPlace, content: bool) -> Border {
        let tokens = self.theme.tokens;
        let win11 = tokens.family.is_win11();
        let edge = if content { ViewMode::Content.icon_size() as f64 } else { tokens.home_icon_size };
        let name_size = if win11 { tokens.file_font_size } else { tokens.tile_font_size };
        let icon = self.home_icon(&place.path, true, edge);
        let name = TextBlock::new()
            .text(&place.name)
            .font_size(name_size)
            .foreground(color(tokens.palette.text_primary))
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1);
        let pin = || FontIcon::new()
            .glyph(self.theme.glyph(IconRef::Pin).to_string())
            .horizontal_alignment(HorizontalAlignment::Left)
            .font_size(tokens.font_size_secondary)
            .foreground(color(if win11 { tokens.palette.text_secondary } else { tokens.palette.placeholder }));
        let pinned = place.pinned == Some(true);
        // 内容行把图钉移到名称右侧，避免单列布局还要为每项保留第三行。
        let first: View = if content && pinned {
            Grid::new()
                .columns([GridLength::STAR, GridLength::Auto])
                .column_spacing(tokens.icon_gap)
                .children((name, pin().grid_column(1)))
                .into()
        } else {
            name.into()
        };
        let mut lines = vec![first];
        let location = if win11 {
            self.home_location_text(&place.path)
        } else {
            self.quick_access_location(&place.path)
        };
        if !location.is_empty() {
            lines.push(
                TextBlock::new()
                    .text(location)
                    .font_size(name_size)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(1)
                    .into(),
            );
        }
        if !content {
            // 未固定项也预留图钉行，同排名称和位置才会对齐。
            lines.push(if pinned {
                pin().into()
            } else {
                Border::new().height(tokens.font_size_secondary).into()
            });
        }
        let open = sender.callback({
            let target = place.path.clone();
            move |()| Msg::Navigate(target.clone())
        });
        let tile = home_icon_and_lines(icon, edge, lines, &place.name, open, &tokens);
        // 最小高度包含拖放边框。同排其余卡片跟随内容最高的一格。
        self.home_button(sender, &place.path, &place.name, HomeItemKind::Folder, tile, true)
            .min_height(if content { tokens.list_row_height } else { tokens.home_tile_height })
    }
}

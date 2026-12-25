use super::*;

impl ExplorerView {
    /// 两套观感都保留 Shell 顺序，固定状态只决定是否画图钉。
    pub(in crate::explorer) fn home_quick_access_section(&self, sender: &LocalSender<Msg>) -> Option<View> {
        let places = self.navigation_items();
        if places.is_empty() {
            return None;
        }
        let tokens = self.theme.tokens;
        let win11 = tokens.family.is_win11();
        let collapsed = self.home_quick_access_collapsed;
        let on_press = sender.callback(|_: PointerEventInfo| Msg::HomeQuickAccessToggle);
        let glyph = self.theme.glyph(if collapsed { IconRef::ChevronRight } else { IconRef::ChevronDown });
        let header = if win11 {
            home_group_header("快速访问", collapsed, glyph, on_press, &tokens)
        } else {
            Self::device_group_header(
                tr("常用文件夹"), Some(places.len()), collapsed, glyph, on_press, &tokens,
            )
        };
        if collapsed {
            return Some(header);
        }
        // content_width 已扣 list_inset。Win10 标题靠左，仅给卡片补回这段缩进。
        let indent = if win11 { 0.0 } else { tokens.list_inset };
        let inset = if win11 { tokens.icon_gap * 4.0 } else { tokens.icon_gap };
        let available = (self.content_width() - inset - tokens.scroll_overlay_gutter()).max(0.0);
        let (columns, tile_width, content) = quick_access_layout(available, self.core.view_mode(), &tokens);
        // 主页平铺按等宽列居中，内容行占整列。Win10 保持原有固定列距。
        let slot = if win11 { GridLength::STAR } else { GridLength::Pixel(tile_width) };
        let cards: Vec<_> = places
            .iter()
            .enumerate()
            .map(|(index, place)| {
                keyed(
                    Self::nav_key(&place.path),
                    self.home_tile(sender, place, content)
                        .max_width(tile_width)
                        .grid_row((index / columns) as i32)
                        .grid_column((index % columns) as i32)
                        .tooltip(place.path.to_string_lossy()),
                )
            })
            .collect();
        let grid = Grid::new()
            .columns(vec![slot; columns])
            .rows(vec![GridLength::Auto; cards.len().div_ceil(columns)])
            .column_spacing(tokens.icon_gap)
            .row_spacing(tokens.hairline_width)
            .keyed_children(cards);
        Some(
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap)
                .children((header, Border::new().padding(Thickness::new(indent, 0.0, 0.0, 0.0)).content(grid)))
                .into(),
        )
    }

    /// Win11 的最近文件、收藏夹与已共享分页。
    pub(in crate::explorer) fn home_recent_section(
        &self,
        context: &mut ViewContext<Self>,
        sender: &LocalSender<Msg>,
    ) -> View {
        let tokens = self.theme.tokens;
        let pills: Vec<View> = home_filters()
            .iter()
            .copied()
            .map(|filter| {
                let (label, icon) = match filter {
                    HomeFilter::Recent => ("最近使用的文件", IconRef::Clock),
                    HomeFilter::Favorites => ("收藏夹", IconRef::FavoriteStarOutline),
                    HomeFilter::Shared => ("已共享", IconRef::People),
                };
                self.home_pill(context, label, icon, filter, &tokens)
            })
            .collect();
        let pills = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(tokens.icon_gap * 1.5)
            .children(pills);
        let type_filter = self.home_type_filter;
        let filtered_empty = type_filter != HomeTypeFilter::All;
        let mut rows: Vec<View> = Vec::new();
        let empty = match self.home_filter {
            HomeFilter::Recent => {
                if self.recent_files_visible() {
                    for (path, used) in self.recent_file_rows() {
                        if !type_filter.matches(path) {
                            continue;
                        }
                        let label = path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy();
                        rows.push(self.home_table_row(sender, path, &label, HomeItemKind::Recent, used));
                    }
                    if filtered_empty {
                        "没有符合筛选条件的文件"
                    } else {
                        "最近使用的文件是空的"
                    }
                } else {
                    "已在文件夹选项中关闭最近使用的文件"
                }
            }
            HomeFilter::Favorites => {
                for path in self.file_favorite_paths() {
                    if !type_filter.matches(path) {
                        continue;
                    }
                    let label = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    rows.push(self.home_table_row(sender, path, &label, HomeItemKind::Favorite, None));
                }
                if filtered_empty {
                    "没有符合筛选条件的文件"
                } else {
                    "还没有收藏的文件"
                }
            }
            HomeFilter::Shared => "没有可显示的共享项目",
        };
        let body: View = if rows.is_empty() {
            empty_state(empty, &tokens)
        } else {
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .children(rows)
                .into()
        };
        StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .children((pills, self.home_table_header(&tokens), body))
            .into()
    }

    /// 原生胶囊按钮：选中项用系统强调色，其余是浅灰底。
    pub(in crate::explorer) fn home_pill(
        &self,
        context: &mut ViewContext<Self>,
        label: &str,
        icon: IconRef,
        filter: HomeFilter,
        tokens: &cabin_ui_kit::Tokens,
    ) -> View {
        let selected = self.home_filter == filter;
        let background = if selected {
            tokens.palette.accent
        } else {
            tokens.palette.row_hover
        };
        let hover = if selected {
            tokens.palette.accent_hover
        } else {
            tokens.palette.menu_hover
        };
        let foreground = if selected {
            tokens.palette.text_on_accent
        } else {
            tokens.palette.text_primary
        };
        let radius = CornerRadius::uniform(tokens.state_button_height / 2.0);
        // 胶囊的底色与圆角画在自己的 Border 上：Button 模板的圆角资源在个别主题里
        // 会把 28px 高的按钮压成小圆角矩形，直接画能保证选中 / 未选中都是完整胶囊。
        let visual = Border::new()
            .min_height(tokens.state_button_height)
            .corner_radius(radius)
            .background(color(background))
            .hover_background(color(background), color(hover))
            .padding(Thickness::new(
                tokens.icon_gap * 2.0 + tokens.hairline_width * 2.0,
                0.0,
                tokens.icon_gap * 2.0 + tokens.hairline_width * 2.0,
                0.0,
            ))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(tokens.icon_gap + tokens.hairline_width * 2.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        FontIcon::new()
                            .glyph(self.theme.glyph(icon).to_string())
                            .font_size(tokens.menu_icon_size)
                            .foreground(color(foreground)),
                        TextBlock::new()
                            .text(tr(label))
                            .font_size(tokens.font_size_secondary)
                            .foreground(color(foreground))
                            .vertical_alignment(VerticalAlignment::Center),
                    )),
            );
        // Button 只负责点击与键盘焦点，所有状态色都清成透明，露出上面的胶囊。
        let resources = quiet_button_overrides(tokens)
            .set("ButtonBackground", Color::transparent())
            .set("ButtonBackgroundPointerOver", Color::transparent())
            .set("ButtonBackgroundPressed", Color::transparent())
            .set("ButtonBorderBrushPointerOver", Color::transparent())
            .set("ButtonForeground", color(foreground))
            .set("ButtonForegroundPointerOver", color(foreground))
            .set("ButtonForegroundPressed", color(foreground))
            .set("ControlCornerRadius", radius)
            .set("ButtonCornerRadius", radius);
        Button::new()
            .automation_name(tr(label))
            .background(Color::transparent())
            .resource_overrides(resources)
            .min_width(0.0)
            .min_height(0.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .on_click(context.sender().callback(move |()| Msg::HomeFilterChanged(filter)))
            .content(visual)
            .into()
    }
}

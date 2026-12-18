use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn status_bar(&self, context: &mut ViewContext<Self>, row: i32) -> View {
        let tokens = self.theme.tokens;
        let special = if self.loading && self.core.is_network() && !self.core.is_empty() {
            Some(tr_fill("{} 个项目　正在发现网络设备…", &[&self.core.len().to_string()]))
        } else if self.loading {
            Some(tr("正在加载…").to_string())
        } else if let Some(error) = &self.error {
            Some(error.clone())
        } else {
            self.notice.clone()
        };
        let segment = |text: String| -> View {
            TextBlock::new()
                // 状态栏三段（总数 / 选中 / 大小）都是纯文本，名称就用文本本身。
                .automation_name(text.clone())
                .text(text)
                .font_family(tokens.font_ui)
                .font_size(tokens.status_font_size)
                .foreground(color(tokens.palette.text_secondary))
                .vertical_alignment(VerticalAlignment::Center)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(1)
                .into()
        };
        let mut segments = Vec::with_capacity(3);
        if special.is_none() && self.is_home() && !self.core.is_searching() {
            segments.push(tr_fill("{} 个项目", &[&self.home_item_count().to_string()]));
        } else if special.is_none() && self.is_this_pc() {
            // 此电脑页把 Shell 设备和盘符合并后，再统计不同的项目。
            segments.push(tr_fill("{} 个项目", &[&self.this_pc_item_count().to_string()]));
            if self.selected_this_pc_location().is_some() {
                segments.push(tr("选中 1 个项目").to_string());
            }
        } else if special.is_none() {
            let status = self.core.status_segments();
            segments.push(status.total);
            if let Some(selected) = status.selected {
                if let Some(size) = status.size {
                    let formatted = format::size(size, false);
                    if tokens.family.is_win11() {
                        segments.push(format!("{selected}  {formatted}"));
                    } else {
                        segments.push(selected);
                        segments.push(formatted);
                    }
                } else {
                    segments.push(selected);
                }
            }
        }
        let mut shared_tip = None;
        if let Some(entry) = self.core.single_selected().filter(|_| {
            special.is_none() && !tokens.family.is_win11() && !self.is_this_pc()
        }) {
            let sharing = self.sharing_for(entry);
            if let Some(status) = sharing.status {
                segments.push(status.to_owned());
            }
            if let Some(names) = &sharing.shared_with {
                shared_tip = Some(tr_args("共享对象：{names}", &[("names", names)]));
                if sharing.status.is_none() {
                    segments.push(tr_args("共享对象：{names}", &[("names", names)]));
                }
            }
        }
        let label_inset = tokens.icon_gap * 2.0;
        let toggle_inset = if tokens.family.is_win11() { label_inset } else { tokens.icon_gap };
        let toggle_spacing = tokens.icon_gap / 3.0;
        let label_width = (self.viewport_width - label_inset - toggle_inset
            - tokens.status_toggle_size * 2.0 - toggle_spacing).max(0.0);
        let segments_width = segments
            .iter()
            .map(|text| estimate_text_width(text, tokens.status_font_size) + tokens.hairline_width)
            .sum::<f64>()
            + tokens.status_segment_spacing * segments.len().saturating_sub(1) as f64;
        let labels: View = match special {
            Some(text) => Border::new()
                .padding(Thickness::new(0.0, 0.0, tokens.status_segment_spacing, 0.0))
                .content(segment(text))
                .into(),
            // 横排 StackPanel 以无限宽测量各段。在窄窗口里用一个能省略的文本块，
            // 避免长字样画到右边的两个视图按钮上。
            None if segments_width > label_width => segment(segments.join("　")),
            None => StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(tokens.status_segment_spacing)
                .vertical_alignment(VerticalAlignment::Center)
                .children(segments.into_iter().map(segment).collect::<Vec<_>>())
                .into(),
        };

        let labels: View = match shared_tip {
            Some(text) => Border::new().content(labels).tooltip(text),
            None => labels,
        };
        let mode = self.listing_view_mode();
        let win11 = tokens.family.is_win11();
        // 图库没有「详细信息 / 大图标」切换：原生图库是固定的缩略图页。
        // 此电脑页现在也跟随视图档位，底部的两个开关同样可用。
        let toggles_enabled = !self.is_gallery()
            && (self.core.is_searching() || !self.is_home());
        let icons_mode = if win11 { ViewMode::LargeIcons } else { ViewMode::MediumIcons };
        let details_active = toggles_enabled && if win11 {
            mode == ViewMode::Details
        } else {
            mode.is_details_like()
        };
        let icons_active = toggles_enabled && if win11 || self.core.is_network() {
            mode == icons_mode
        } else {
            !details_active
        };
        let sender = context.sender();
        let to_details = sender
            .clone()
            .callback(|_: PointerEventInfo| Msg::SetView(ViewMode::Details));
        let to_icons = sender.callback(move |_: PointerEventInfo| Msg::SetView(icons_mode));

        Border::new()
            .grid_row(row)
            .height(tokens.status_bar_height)
            // 状态栏底色单独一个 token：Win11 是纯白、Win10 也是纯白，
            // 但深色下两者都比窗口底略深，不能直接复用 window。
            .background(color(tokens.palette.status_bar))
            .padding(Thickness::new(
                label_inset,
                0.0,
                toggle_inset,
                0.0,
            ))
            .content(
                Grid::new()
                    .columns([GridLength::STAR, GridLength::Auto])
                    .children((
                        labels,
                        StackPanel::new()
                            .grid_column(1)
                            .orientation(Orientation::Horizontal)
                            .spacing(toggle_spacing)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children((
                                status_toggle(
                                    "详细信息视图",
                                    &self.theme.glyph(IconRef::ListView).to_string(),
                                    details_active,
                                    toggles_enabled.then_some(to_details),
                                    &tokens,
                                ),
                                status_toggle(
                                    "大图标视图",
                                    &self.theme.glyph(IconRef::GridView).to_string(),
                                    icons_active,
                                    toggles_enabled.then_some(to_icons),
                                    &tokens,
                                ),
                            )),
                    )),
            )
            .into()
    }
}

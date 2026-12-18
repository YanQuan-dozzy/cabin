use super::*;

impl ExplorerView {
    /// Win10 Ribbon：页签条 + 分组命令区。
    ///
    /// 几何按原生资源管理器量出来：
    /// - 页签条 23px 白底，「文件」是强调色块，标准页签紧贴其后排列；
    /// - 选中页签底 `#F5F6F7`（与功能区同色），未选中白底；
    /// - 内容区 107px `#F5F6F7`，组之间 1px 分隔线，组名贴底；
    /// - 按钮分大 / 中 / 小三档，与原生的混排一致。
    ///
    /// 大、小按钮共享图标配色而使用各自的尺寸。
    pub(in crate::explorer) fn ribbon(&self, context: &mut ViewContext<Self>, row: i32) -> View {
        let tokens = self.theme.tokens;
        let sender = context.sender();

        let file_press = ribbon_left_press(&sender, || Msg::Backstage(true));
        let file_tab = Border::new()
            .width(tokens.ribbon_file_tab_width)
            .height(tokens.ribbon_tab_height)
            .vertical_alignment(VerticalAlignment::Top)
            .background(color(tokens.palette.accent))
            .on_pointer_pressed(file_press)
            .content(
                TextBlock::new()
                    .text(tr("文件"))
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.text_on_accent))
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center),
            );

        let available: Vec<RibbonTab> = self.ribbon_tabs().collect();
        let active = self.effective_ribbon_tab();
        let strip_height = tokens.ribbon_tab_height;
        let transparent = cabin_ui_kit::Rgba::argb(0, 0, 0, 0);
        let mut tabs: Vec<View> = Vec::with_capacity(available.len());
        for tab in available {
            let selected = active == tab;
            let contextual = tab.is_contextual();
            let on_press = ribbon_left_press(&sender, move || Msg::RibbonTab(tab));
            // 未选中的上下文页签沿用各工具原生的说明带底色；选中后与命令区同底色。
            let band = match tab {
                RibbonTab::Pictures => tokens.palette.picture_tools,
                RibbonTab::DriveTools => tokens.palette.drive_tools,
                RibbonTab::Search => tokens.palette.search_tools,
                _ => tokens.palette.accent,
            };
            let background = if selected {
                tokens.palette.ribbon
            } else if contextual {
                band
            } else {
                transparent
            };
            let foreground = if !contextual || selected || tab == RibbonTab::Pictures {
                tokens.palette.text_primary
            } else {
                tokens.palette.text_on_accent
            };
            tabs.push(
                Border::new()
                    .height(tokens.ribbon_tab_height)
                    .vertical_alignment(VerticalAlignment::Top)
                    .background(color(background))
                    .border_brush(color(if selected {
                        tokens.palette.ribbon_border
                    } else {
                        transparent
                    }))
                    .border_thickness(Thickness::new(
                        tokens.hairline_width,
                        tokens.hairline_width,
                        tokens.hairline_width,
                        0.0,
                    ))
                    .padding(Thickness::xy(tokens.icon_gap * 2.0, 0.0))
                    .automation_name(tab.label())
                    .on_pointer_pressed(on_press)
                    .content(
                        TextBlock::new()
                            .text(tab.label())
                            .font_size(tokens.font_size_ui)
                            .foreground(color(foreground))
                            .vertical_alignment(VerticalAlignment::Center),
                    )
                    .into(),
            );
        }

        let tab_list = Border::new()
            .vertical_alignment(VerticalAlignment::Top)
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(0.0)
                    .children(tabs),
            );

        let collapsed = self.command_area_collapsed;
        // 折叠后箭头朝下（原生就是这样提示「可以再展开」），点击切换回命令组。
        let collapse = icon_clickable(
            if collapsed {
                "展开功能区"
            } else {
                "折叠功能区"
            },
            &self
                .theme
                .glyph(if collapsed {
                    IconRef::ChevronDown
                } else {
                    IconRef::ChevronUp
                })
                .to_string(),
            tokens.font_size_secondary,
            tokens.palette.text_secondary,
            true,
            tokens.ribbon_tab_height,
            ribbon_left_press(&sender, move || Msg::CommandAreaCollapsed(!collapsed)),
            &tokens,
        );
        let help = icon_clickable(
            "帮助",
            &self.theme.glyph(IconRef::Help).to_string(),
            tokens.font_size_icon,
            // 帮助图标在原生里是固定蓝，不跟系统强调色。
            tokens.palette.focus,
            true,
            tokens.ribbon_tab_height,
            ribbon_left_press(&sender, || Msg::OpenHelp),
            &tokens,
        );
        let right = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(tokens.icon_gap)
            .vertical_alignment(VerticalAlignment::Center)
            .children((collapse, help));

        let tab_strip = Border::new()
            .height(strip_height)
            .background(color(tokens.palette.window))
            .content(
                Grid::new()
                    .children((
                        Border::new()
                            .height(tokens.hairline_width)
                            .vertical_alignment(VerticalAlignment::Bottom)
                            .background(color(tokens.palette.ribbon_border)),
                        Grid::new()
                            .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                            .children((
                                StackPanel::new()
                                    .orientation(Orientation::Horizontal)
                                    .spacing(0.0)
                                    .children((file_tab, tab_list)),
                                Border::new()
                                    .grid_column(2)
                                    .padding(Thickness::xy(tokens.icon_gap, 0.0))
                                    .content(right),
                            )),
                    )),
            );
        let tab_strip = with_pointer_click(tab_strip, move |button| {
            if button == PointerButton::Right {
                let _ = sender.send(Msg::RibbonContext(None));
            }
        });

        // 折叠时命令组整块不建（也就不用测量三十多个按钮），页签条独占这一行；
        // 这正是原生折叠后的样子：页签还在，右下角只剩 `⌄` 和 `?`。
        let mut rows = vec![GridLength::Pixel(strip_height)];
        let mut children: Vec<View> = vec![tab_strip.into()];
        if !collapsed {
            let gutter = self.ribbon_scroll_gutter();
            let mut group_stack = StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(0.0)
                .children(self.ribbon_groups(context));
            if gutter > 0.0 {
                // 滚动条覆盖在 ScrollViewer 底边；内容按原生 107 高顶对齐，
                // 底部多出来的槽位留给滚动条，组名不再被压住。
                group_stack = group_stack
                    .height(tokens.ribbon_content_height)
                    .vertical_alignment(VerticalAlignment::Top);
            }
            let groups = ScrollViewer::new()
                // 原生在窄窗口会折叠分组。提供横向滚动，仍能到达末尾的命令。
                .horizontal_scroll_bar_visibility(ScrollBarVisibility::Auto)
                .vertical_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                .content(group_stack);
            rows.push(GridLength::Pixel(tokens.ribbon_content_height + gutter));
            children.push(Border::new().grid_row(1).content(groups).into());
        }

        Border::new()
            .grid_row(row)
            .height(self.command_area_height())
            .background(color(tokens.palette.ribbon))
            .content(Grid::new().rows(rows).children(children))
            .into()
    }
}

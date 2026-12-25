use super::*;

impl ExplorerView {
    /// 地址栏：导航按钮、面包屑和搜索框。
    ///
    /// 点击面包屑后的空白或按 Ctrl+L 可切换为地址编辑框。
    pub(in crate::explorer) fn address_bar(&self, context: &mut ViewContext<Self>, row: i32) -> View {
        let tokens = self.theme.tokens;
        let active = self.core.tabs.active();
        let can_back = active.map(|tab| tab.history.can_go_back()).unwrap_or(false);
        let can_forward = active
            .map(|tab| tab.history.can_go_forward())
            .unwrap_or(false);
        // 本地目录看路径父级；虚拟位置看加载时记下的 Shell 父 PIDL。
        // UNC 服务器根没有文件系统父级，「向上」回到「网络」。
        let can_up = match self.current_path() {
            Some(path) => {
                path.parent().is_some()
                    // WSL 发行版对 `Path` 来说是 UNC 根（`parent()` 为 None），上一级是 Linux 根。
                    || (breadcrumb::is_wsl_path(&path) && !breadcrumb::is_wsl_root(&path))
                    || cabin_shell_win::unc_server_root(&path.to_string_lossy()).is_some()
            }
            None => !self.is_this_pc() && self.virtual_parent.is_some(),
        };

        let back = context.callback(|_: ()| Msg::Back);
        let forward = context.callback(|_: ()| Msg::Forward);
        let up = context.callback(|_: ()| Msg::GoUp);
        // 右键后退 / 前进：原生弹出那个方向的历史位置清单（第 137 条）。
        let back_history = context.sender().callback(|info: PointerEventInfo| Msg::HistoryMenu {
            forward: false,
            window_x: info.window_x,
            window_y: info.window_y,
        });
        let forward_history = context.sender().callback(|info: PointerEventInfo| Msg::HistoryMenu {
            forward: true,
            window_x: info.window_x,
            window_y: info.window_y,
        });
        let arrow_edge = tokens.address_arrow_size;
        // 刷新在 Win11 是箭头组里的第四个按钮（截图 x=207..221，中心距 60）；
        // Win10 的箭头组只有三个，刷新贴在地址框右端、和下箭头并排。
        let refresh_in_nav = tokens.command_area == CommandArea::CommandBar;
        let nav_spacing = self.address_nav_spacing();

        let mut nav_children = vec![
            icon_button_quiet(
                "后退",
                &self.theme.glyph(IconRef::Back).to_string(),
                tokens.address_icon_size,
                tokens.palette.text_primary,
                can_back,
                arrow_edge,
                back,
                Some(back_history),
                &tokens,
            ),
            icon_button_quiet(
                "前进",
                &self.theme.glyph(IconRef::Forward).to_string(),
                tokens.address_icon_size,
                tokens.palette.text_secondary,
                can_forward,
                arrow_edge,
                forward,
                Some(forward_history),
                &tokens,
            ),
            icon_button_quiet(
                "上一级",
                &self.theme.glyph(IconRef::Up).to_string(),
                tokens.address_icon_size,
                tokens.palette.text_secondary,
                can_up,
                arrow_edge,
                up,
                None,
                &tokens,
            ),
        ];
        if refresh_in_nav {
            nav_children.push(icon_button_quiet(
                "刷新",
                &self.theme.glyph(IconRef::Refresh).to_string(),
                tokens.address_icon_size,
                tokens.palette.text_secondary,
                true,
                arrow_edge,
                context.sender().callback(|_: ()| Msg::Refresh),
                None,
                &tokens,
            ));
        }

        let nav = StackPanel::new()
            .grid_column(0)
            .orientation(Orientation::Horizontal)
            .spacing(nav_spacing)
            .vertical_alignment(VerticalAlignment::Center)
            .children(nav_children);

        let search_width = self.address_search_width();

        Border::new()
            .grid_row(row)
            .height(tokens.toolbar_height)
            .background(color(tokens.palette.window))
            .padding(Thickness::xy(tokens.address_leading, 0.0))
            .content(
                Grid::new()
                    .columns([
                        GridLength::Auto,
                        GridLength::STAR,
                        GridLength::Pixel(search_width),
                    ])
                    .children((
                        nav,
                        self.focus_area.track(
                            Border::new()
                                .grid_column(1)
                                .margin(Thickness::new(
                                    nav_spacing,
                                    0.0,
                                    tokens.address_search_gap,
                                    0.0,
                                ))
                                .vertical_alignment(VerticalAlignment::Center)
                                .content(self.address_box(context)),
                            FocusRegion::Address,
                        ),
                        // 搜索框必须在第 2 列：第 1 列是 STAR 宽的地址框，两者放同一列会
                        // 让搜索框整块盖住面包屑，连"点地址栏进编辑态"都点不到（行内控件
                        // 后画的在上层）。这条是重构拆文件时丢掉的，别再改回去。
                        self.focus_area.track(
                            Border::new()
                                .grid_column(2)
                                .vertical_alignment(VerticalAlignment::Center)
                                .content(self.search_box(context, search_width)),
                            FocusRegion::Search,
                        ),
                    )),
            )
            .into()
    }
    /// 地址框在面包屑和路径编辑之间切换，Win10 在右端保留刷新入口。
    pub(in crate::explorer) fn address_box(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        let refresh_in_nav = tokens.command_area == CommandArea::CommandBar;
        let content: View = if self.address_editing {
            self.address_editor(context)
        } else {
            let icon_inset = if refresh_in_nav {
                tokens.icon_gap * 2.0
            } else {
                tokens.icon_gap
            };
            // 原生地址框右端有一个下箭头：点开是**本窗口去过的位置**。这里列当前
            // 标签的后退 / 前进历史，不足时用全局最近补齐（`Msg::AddressHistory`）；
            // Ribbon 的「历史记录」仍然是全局最近，两者语义不同。
            let history = icon_clickable(
                "最近访问的位置",
                &self.theme.glyph(IconRef::ChevronDown).to_string(),
                tokens.font_size_secondary,
                tokens.palette.text_secondary,
                true,
                tokens.address_box_height - tokens.hairline_width * 2.0,
                context
                    .sender()
                    .callback(|_: PointerEventInfo| Msg::AddressHistory),
                &tokens,
            );
            // 刷新在 Win11 归箭头组，框里只剩「下箭头」一格；Win10 两格都在框内。
            let fixed = GridLength::Pixel(tokens.address_box_height);
            // 原生在左端图标与第一段之间还有一条分隔箭头（`🖥 › 此电脑 › …`）。
            // 盘符路径前面是「此电脑」段，WSL 路径前面是「Linux」段，两者都有。
            let leading_chevron = if refresh_in_nav {
                self.is_this_pc() || self.core.is_recycle_bin() || self.current_path()
                    .is_some_and(|path| is_drive_path(&path) || breadcrumb::is_wsl_path(&path))
            } else {
                self.is_home()
            };
            let chevron_width = if leading_chevron {
                tokens.address_crumb_chevron_width
            } else {
                0.0
            };
            let icon_width = tokens.font_size_icon + icon_inset + tokens.icon_gap + chevron_width;
            let mut columns = vec![
                GridLength::Pixel(icon_width),
                GridLength::STAR,
                // 下箭头与刷新都固定在右端；用固定列宽避免 Auto 被
                // 面包屑的 ScrollViewer 挤成 0。
                fixed,
            ];
            let location_icon = self.address_location_icon();
            let location_icon = if refresh_in_nav && self.current_path().is_some() {
                // 可点但自绘：`Button` 固定小尺寸会把 16 像素图标裁掉，这里用 `Border` 收按下。
                // 盘符路径回到「此电脑」，WSL 路径回到「Linux」根（发行版列表）。
                let wsl_root = self.current_path().filter(|path| breadcrumb::is_wsl_path(path)).map(|path| {
                    self.wsl
                        .root
                        .clone()
                        .unwrap_or_else(|| breadcrumb::wsl_root(&path).unwrap_or(path))
                });
                let (name, target) = match wsl_root {
                    Some(root) => (tr("Linux").to_string(), Some(root)),
                    None => (tr("此电脑").to_string(), None),
                };
                let on_press = context.sender().callback(move |_: PointerEventInfo| match &target {
                    Some(root) => Msg::Navigate(root.clone()),
                    None => Msg::ThisPc,
                });
                Border::new()
                    .width(tokens.font_size_icon + tokens.icon_gap)
                    .height(tokens.address_box_height - tokens.hairline_width * 2.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .automation_name(name.as_str())
                    .on_pointer_pressed(on_press)
                    .content(location_icon)
                    .tooltip(name)
            } else {
                location_icon
            };
            // 箭头是纯装饰：可点的入口是右边那段「此电脑」和它自己的下拉，不再挂一份菜单。
            let leading: View = if leading_chevron {
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(0.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((location_icon, self.leading_separator()))
                    .into()
            } else {
                location_icon
            };
            let trail_width = self.address_fields_width()
                - self.address_search_width()
                - icon_width
                - tokens.address_box_height
                - tokens.hairline_width * 2.0;
            let mut cells: Vec<View> = vec![
                Border::new()
                    .padding(Thickness::new(icon_inset, 0.0, 0.0, 0.0))
                    .content(leading)
                    .into(),
                Border::new()
                    .grid_column(1)
                    .content(self.breadcrumb_trail(context, trail_width))
                    .into(),
                Border::new().grid_column(2).content(history).into(),
            ];
            if !refresh_in_nav {
                columns.push(fixed);
                cells.push(
                    Border::new()
                        .grid_column(3)
                        .border_brush(color(tokens.palette.control_border))
                        .border_thickness(Thickness::new(tokens.hairline_width, 0.0, 0.0, 0.0))
                        .content(icon_clickable(
                            "刷新",
                            &self.theme.glyph(IconRef::Refresh).to_string(),
                            tokens.address_icon_size,
                            tokens.palette.text_secondary,
                            true,
                            tokens.address_box_height - tokens.hairline_width * 2.0,
                            context
                                .sender()
                                .callback(|_: PointerEventInfo| Msg::Refresh),
                            &tokens,
                        ))
                        .into(),
                );
            }
            Grid::new().columns(columns).children(cells).into()
        };

        self.address_field(self.address_editing)
            .content(content)
            .into()
    }

    pub(in crate::explorer) fn address_location_icon(&self) -> View {
        let tokens = self.theme.tokens;
        if tokens.family.is_win11() && self.core.is_recycle_bin() {
            return SymbolIcon::new()
                .symbol(Symbol::Remote)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into();
        }
        if self.is_gallery() {
            return FontIcon::new()
                .glyph(self.theme.glyph(IconRef::Gallery).to_string())
                .font_size(tokens.font_size_icon)
                .foreground(color(tokens.palette.text_secondary))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into();
        }
        let classic_home_icon = !tokens.family.is_win11()
            && !tokens.high_contrast
            && self.nav_icons.contains_key(HOME_KEY);
        if self.is_home() && !classic_home_icon {
            let icon = if tokens.family.is_win11() { IconRef::Home } else { IconRef::FavoriteStar };
            return FontIcon::new()
                .glyph(self.theme.glyph(icon).to_string())
                .font_size(tokens.font_size_icon)
                .foreground(color(tokens.palette.text_secondary))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into();
        }
        // WSL 路径左端用 Linux 节点自己的图标（Win11 是企鹅，Win10 是带箭头的文件夹），
        // 与导航窗格同源；不再是「此电脑」或当前目录的图标。
        let wsl_path = self
            .current_path()
            .filter(|path| breadcrumb::is_wsl_path(path));
        let computer_icon = tokens.family.is_win11()
            && wsl_path.is_none()
            && (self.is_this_pc() || self.current_path().is_some());
        if !tokens.high_contrast {
            // 可点击的路径起点与「此电脑」导航节点共用 Shell 图标。
            let png = if let Some(path) = wsl_path.as_ref() {
                self.nav_icons.get(LINUX_KEY).or_else(|| self.nav_icons.get(&Self::nav_key(path)))
            } else if computer_icon {
                self.nav_icons.get(THIS_PC_KEY)
            } else {
                self.core.tabs.active().and_then(|tab| match &tab.location {
                    EntryId::Home => self.nav_icons.get(HOME_KEY),
                    EntryId::ThisPc => self.nav_icons.get(THIS_PC_KEY),
                    EntryId::Network => self.nav_icons.get(NETWORK_KEY),
                    EntryId::Path(path) => self.nav_icons.get(&Self::nav_key(path)),
                    _ => None,
                })
            };
            if let Some(png) = png {
                return Image::new()
                    .source_data(EncodedImage::new(Arc::clone(png)))
                    .width(tokens.font_size_icon)
                    .height(tokens.font_size_icon)
                    .stretch(Stretch::Uniform)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .into();
            }
        }
        if computer_icon || self.core.is_network() {
            return SymbolIcon::new()
                .symbol(Symbol::Remote)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into();
        }
        cabin_ui_kit::folder_placeholder(tokens.font_size_icon, tokens.palette.folder_icon)
    }

    /// 左端图标与「此电脑」段之间的分隔箭头，尺寸与面包屑段间的箭头一致。
    pub(in crate::explorer) fn leading_separator(&self) -> View {
        let tokens = self.theme.tokens;
        Border::new()
            .width(tokens.address_crumb_chevron_width)
            .vertical_alignment(VerticalAlignment::Center)
            .content(
                FontIcon::new()
                    .glyph(self.theme.glyph(IconRef::ChevronRight).to_string())
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .horizontal_alignment(HorizontalAlignment::Center),
            )
            .into()
    }

    pub(in crate::explorer) fn address_field(&self, focused: bool) -> Border {
        let tokens = self.theme.tokens;
        let border = if tokens.family.is_win11() && focused {
            tokens.palette.focus
        } else if tokens.corner_radius == 0.0 || tokens.high_contrast {
            tokens.palette.control_border
        } else {
            cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
        };
        // 预留描边宽度，聚焦时面包屑和搜索内容不会移位。
        Border::new()
            .height(tokens.address_box_height)
            .background(color(tokens.palette.list))
            .border_brush(color(border))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .corner_radius(CornerRadius::uniform(tokens.corner_radius))
    }
}

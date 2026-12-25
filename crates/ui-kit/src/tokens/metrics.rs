use super::*;

impl Tokens {
    /// 某个视图下取图标的**像素**边长（已乘超采样倍数，交给 `cabin-thumbs` 的 `CacheKey`）。
    ///
    /// 上限 256：PNG 编码器用的是 zlib 存储块（不压缩），512×512 一张就是 1 MB；
    /// 大图标视图里几十种扩展名会把内存吃掉。256px 在 100%–150% DPI 下已经够清晰。
    pub fn icon_px(&self, mode: ViewMode) -> u32 {
        // 「列表」视图的图标比 `ViewMode::icon_size` 大（Win10 实测 32 DIP），
        // 位图必须跟着放大，否则 32px 的格子里是 16px 图放大后的糊块。
        let dip = if mode == ViewMode::List {
            self.list_icon_size
        } else {
            mode.icon_size() as f64
        };
        let px = (dip * self.icon_supersample).round();
        px.clamp(16.0, 256.0) as u32
    }

    /// 文件区换列、滚动和框选使用含外边距的整格尺寸。
    pub fn listing_cell(&self, mode: ViewMode, network: bool) -> (f64, f64) {
        let cell = self.icon_cell_layout(mode, network);
        (cell.width, cell.height)
    }

    /// 普通图标视图的单元格尺寸（DIP）。
    pub fn icon_cell(&self, mode: ViewMode) -> (f64, f64) {
        self.listing_cell(mode, false)
    }

    /// 图标下方的文件名最多占两行，紧凑视图也保留相同的行数。
    pub const ICON_NAME_LINES: i32 = 2;

    /// 传给 TextBlock 的行高，给中英文混排和下伸字母留出空间。
    pub fn icon_name_line_height(&self) -> f64 {
        (self.file_font_size * 1.5).ceil()
    }

    /// 固定行高必须包含 Border、图标位和文字之间的全部留白，否则第二行会被父容器裁掉。
    pub fn icon_cell_layout(&self, mode: ViewMode, network: bool) -> IconCellLayout {
        let icon = mode.icon_size() as f64;
        let padding = if self.compact { self.icon_gap / 2.0 } else { self.icon_gap };
        if mode == ViewMode::Tiles {
            // 平铺文字在图标右边，网络设备沿用独立的单行主机名尺寸。
            let text_block = self.file_font_size * if self.compact { 2.6 } else { 3.0 };
            return IconCellLayout {
                mode,
                network,
                width: if network { 254.0 } else { icon * 4.0 },
                height: if network { 56.0 } else { icon.max(text_block) + padding * 2.0 },
                icon_side: icon,
                gutter: if network { self.hairline_width * 2.0 } else { 0.0 },
                padding: if network { self.hairline_width } else { self.icon_gap },
            };
        }

        let large = self.family.is_win11() && mode == ViewMode::LargeIcons;
        let icon_side = if large { icon + self.icon_gap * 1.5 } else { icon };
        let gutter = if large { padding / 2.0 } else { 0.0 };
        let inset = gutter + self.hairline_width + padding;
        let width = match mode {
            ViewMode::SmallIcons => icon.max(64.0) + padding * 4.0,
            ViewMode::LargeIcons if large => icon + padding * 6.0,
            _ => icon + padding * 4.0,
        };
        // XAML 还会叠加系统文本缩放。逐行向上取整，给非整数 DPI 下的布局舍入留余量。
        let system_scale = crate::text_measure::system_text_scale().max(1.0);
        let line = (self.icon_name_line_height() * system_scale).ceil();
        let name = (line + self.hairline_width) * f64::from(Self::ICON_NAME_LINES);
        IconCellLayout {
            mode,
            network,
            width: width.max(icon_side + inset * 2.0),
            height: inset * 2.0 + icon_side + self.icon_gap + name,
            icon_side,
            gutter,
            padding,
        }
    }

    /// 一行占的总高度：胶囊高度 + 行间距。
    ///
    /// 所有"第 n 行在哪儿""一屏几行""内容总高"的算式都必须用它，用 `row_height`
    /// 会把行间距算丢，越往下偏差越大。
    pub fn row_pitch(&self) -> f64 {
        self.row_height + self.row_gap
    }

    /// 搜索命中片段的背景和轮廓，高对比度主题继续使用系统文字和选中色。
    pub fn search_match_colors(&self) -> Option<(Rgba, Rgba)> {
        if self.high_contrast {
            return None;
        }
        Some(if self.scheme.is_dark() {
            (Rgba::rgb(0x59, 0x48, 0x0D), Rgba::rgb(0xBC, 0x9F, 0x39))
        } else {
            (Rgba::rgb(0xFF, 0xF6, 0xAA), Rgba::rgb(0xD2, 0xB9, 0x32))
        })
    }

    /// WinUI 的滚动条覆盖视口边缘的 16 DIP，预留其完整范围以免抢走行和按钮的命中。
    pub fn scroll_overlay_gutter(&self) -> f64 {
        const WINUI_SCROLLBAR_OVERLAY: f64 = 16.0;
        self.scroll_gutter.max(WINUI_SCROLLBAR_OVERLAY)
    }

    /// 弹窗正文的可用尺寸（DIP）。先为原生标题与按钮留位，再限制长内容的视口。
    pub fn dialog_body_limits(&self, width: f64, height: f64) -> (f64, f64) {
        (
            (width - self.dialog_horizontal_insets).clamp(0.0, self.dialog_body_width),
            (height - self.dialog_vertical_insets).clamp(0.0, self.dialog_body_max_height),
        )
    }

    /// Win11 回收站的六列保留固定默认宽度。窄窗口横向滚动，避免把名称挤到只剩图标。
    pub fn recycle_bin_details(mut self) -> Self {
        if self.family.is_win11() {
            self.col_name_width = 284.0;
            self.col_origin_width = 300.0;
            self.col_deleted_width = 200.0;
            self.details_column_padding = 8.0;
            self.list_columns_fixed = true;
            self.recycle_bin_columns = true;
        }
        self
    }

    /// 回收站的名称标题在图标上方，启用复选框后由复选框自身占位。
    pub fn name_header_padding(&self, checkbox: bool) -> f64 {
        if self.recycle_bin_columns && !checkbox { 22.0 } else { self.details_column_padding }
    }

    /// 详细信息行的图标前留白，第二项是图标与文件名的间距。
    pub fn details_name_spacing(&self) -> (f64, f64) {
        if self.recycle_bin_columns {
            (self.row_inset + self.hairline_width, self.icon_gap)
        } else if self.family.is_win11() {
            (self.row_inset + self.hairline_width + self.icon_gap / 1.5, self.icon_gap)
        } else {
            (self.details_column_padding / 2.0, self.icon_gap * 2.0 / 3.0)
        }
    }

    /// 回收站命令栏加大点击区，仍保留相邻图标的中心距。
    pub fn recycle_bin_command_bar(mut self) -> Self {
        self.command_button_width = 50.0;
        self.command_button_spacing = 10.0;
        self.command_button_height = 44.0;
        self
    }

    /// 回收站「更多」的两行菜单使用较大图标和行距，跟随用户字号。
    pub fn recycle_bin_menu(mut self) -> Self {
        self.menu_icon_size = 20.0 * self.text_scale;
        self.menu_font_size = 16.0 * self.text_scale;
        self.menu_item_height = 40.0 * self.text_scale;
        self.menu_wrapped_item_height = 56.0 * self.text_scale;
        self
    }

    /// 主页快速访问标题在文件名上方单独占一行。
    pub fn home_group_font_size(&self) -> f64 {
        17.5 * self.text_scale
    }

    /// Win11 主页「查看」与「显示」沿用普通下拉的字号，标记和图标各占一列。
    pub fn home_view_menu(mut self) -> Self {
        // 按原生参考图排布，标记中心、图标中心、文字左缘分别距面板左缘 27、64、89 DIP。
        self.menu_item_padding = 14.0;
        self.menu_mark_slot = 37.0;
        self.menu_icon_gap = 17.0;
        self.command_icon_box = self.menu_icon_size;
        // 两层都是五项、两条分隔线。保留面板总高，把行内留白移到组间。
        self.menu_item_height += self.menu_padding;
        self.menu_wrapped_item_height += self.menu_padding;
        self.menu_separator_height = 12.0;
        self
    }

    /// 原生「此电脑」大号参考尺寸。保留这组测量基准，应用内右键统一使用文件夹的菜单参数。
    pub fn this_pc_menu(mut self, drive: bool) -> Self {
        self.menu_min_width = if drive { 332.0 } else { 322.0 } * self.text_scale;
        self.menu_icon_size = self.command_icon_box;
        self.menu_item_padding = 15.0;
        self.menu_icon_gap = 14.0;
        self.menu_padding = 4.0;
        self.menu_separator_height = 11.0;
        self.menu_font_size = 17.5 * self.text_scale;
        self.font_size_secondary = 14.0 * self.text_scale;
        self.menu_item_height = 40.0 * self.text_scale;
        self.menu_wrapped_item_height = 60.0 * self.text_scale;
        self.menu_corner_radius = 10.0;
        self.menu_item_corner_radius = 5.0;
        self.menu_submenu_overlap = 4.0;
        self
    }

    /// 盘符工具栏靠左排列，隐藏某个按钮后另一枚保留原来的宽度。
    pub fn drive_menu_button_width(&self) -> f64 {
        80.0 * self.text_scale
    }

    /// 名称列未手动设置时的宽度。`remaining` 已扣除其它可见列与滚动条。
    pub fn automatic_details_name_width(&self, remaining: f64) -> f64 {
        if self.list_columns_fixed {
            self.col_name_width
        } else {
            remaining.clamp(ColumnWidths::MIN, self.col_name_width)
        }
    }

    /// 窗口窄时让详细信息窗格与列表一起缩小，宽时为长路径和值留出空间。
    pub fn details_pane_width(&self, viewport_width: f64) -> f64 {
        if self.family.is_win11() {
            (viewport_width / 3.0).clamp(0.0, self.details_width_max)
        } else {
            self.details_width
        }
    }

    /// 从同一组槽位宽度派生渲染、列表视口和拖动限位。窗口收窄只改变实际宽度，
    /// 让用户拖选的宽度能在放大后恢复。
    pub fn body_pane_widths(
        &self,
        viewport: f64,
        navigation: PaneWidth,
        side: PaneWidth,
    ) -> BodyPaneWidths {
        let viewport = viewport.max(0.0);
        let allocation = |pane| match pane {
            PaneWidth::Hidden => (None, 0.0),
            PaneWidth::Collapsed => (None, self.pane_restore_handle),
            PaneWidth::Open(width) => (Some(width), self.pane_resize_handle),
        };
        let (navigation, mut nav_divider) = allocation(navigation);
        let (side, mut side_divider) = allocation(side);
        let dividers = nav_divider + side_divider;
        if dividers > viewport {
            nav_divider *= viewport / dividers;
            side_divider *= viewport / dividers;
        }
        let available = (viewport - nav_divider - side_divider).max(0.0);
        let nav_min = navigation.map_or(0.0, |_| self.nav_min_width);
        let side_min = side.map_or(0.0, |_| self.side_min_width);
        let minimum = nav_min + self.files_min_width + side_min;
        let min_scale = (available / minimum).min(1.0);

        let extra_room = (available - minimum).max(0.0);
        let nav_extra = navigation.map_or(0.0, |width| (width.min(available) - nav_min).max(0.0));
        let side_extra = side.map_or(0.0, |width| (width.min(available) - side_min).max(0.0));
        let requested_extra = nav_extra + side_extra;
        let extra_scale = if requested_extra > extra_room { extra_room / requested_extra } else { 1.0 };
        let navigation = nav_min * min_scale + nav_extra * extra_scale;
        let side = side_min * min_scale + side_extra * extra_scale;
        BodyPaneWidths {
            navigation,
            files: (available - navigation - side).max(0.0),
            side,
            nav_divider,
            side_divider,
        }
    }

    /// 命令区折叠后仍占用的高度。
    ///
    /// Win10 折叠后的高度等于 Ribbon 页签条高度。Win11 留一排恢复、更多和预览按钮。
    pub fn collapsed_command_area_height(&self) -> f64 {
        match self.command_area {
            CommandArea::Ribbon => self.ribbon_tab_height,
            // 按钮行另留细边，底部沿用展开态的分隔线。
            CommandArea::CommandBar => self.command_button_height + self.hairline_width * 2.0,
        }
    }

    /// 列表内容区的可用高度估算（不含命令区/状态栏），给虚拟化的"一屏几行"用。
    pub fn rows_per_screen(&self, client_height: f64) -> usize {
        let pitch = self.row_pitch();
        let usable = (client_height - self.header_height - self.command_area_height
            - self.status_bar_height)
            .max(pitch);
        (usable / pitch).ceil() as usize + 1
    }
}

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

    /// 网络平铺的主机名只有一行，Win10 参考图的相邻图标间距为 254 × 56 DIP。
    pub fn listing_cell(&self, mode: ViewMode, network: bool) -> (f64, f64) {
        if network && mode == ViewMode::Tiles {
            (254.0, 56.0)
        } else {
            self.icon_cell(mode)
        }
    }

    /// 图标视图的单元格尺寸（DIP）：宽、高。
    ///
    /// 图标视图是自绘等宽网格（`IconStripLayout`，每排格子一个 `ItemsRepeater` 虚拟项），
    /// 这组尺寸同时决定列数与命中区；所有项共用同一组尺寸，换行才整齐。名称区按三行文字
    /// 预留（视觉上最多显示两行）。
    pub fn icon_cell(&self, mode: ViewMode) -> (f64, f64) {
        let icon = mode.icon_size() as f64;
        // 紧凑视图收掉一半内边距，并少留一行名称的空间（原生也压这两处）。
        let text_block = self.file_font_size * if self.compact { 2.6 } else { 3.0 };
        let pad = self.icon_gap * if self.compact { 1.0 } else { 2.0 };
        // Win11 大图标格内外还有 4 处固定留白（上下半步 gutter + 内边距 + 图标与名称间距），
        // 图标位也放大 1.5g；名称区必须真的容下两行，否则第二行会被格子下沿裁掉。
        let large_name_block = self.file_font_size * 1.4 * 2.0;
        match mode {
            // 平铺：图标在左、文字在右，比纯图标视图更宽。
            ViewMode::Tiles => {
                let height = icon.max(text_block) + pad;
                (icon * 4.0, height)
            }
            // 小图标已经比文字窄，再按图标宽度定格子会挤成一列。
            ViewMode::SmallIcons => (icon.max(64.0) + pad * 2.0, icon + text_block + pad),
            // 大图标给缩略图留均匀的间距，换行时仍保留两行名称的空间。
            ViewMode::LargeIcons if self.family.is_win11() => (
                icon + pad * 3.0,
                icon + self.icon_gap * 5.5 + large_name_block,
            ),
            _ => (icon + pad * 2.0, icon + text_block + pad),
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

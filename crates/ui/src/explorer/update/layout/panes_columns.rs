use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn update_pane_resize(&mut self, message: Msg, context: &ComponentContext<Self>) {
        match message {
            Msg::PaneResizeStart { divider, pointer_id, window_x } => {
                if self.pane_drag.is_none() && window_x.is_finite() && self.pane_divider_visible(divider) {
                    let widths = self.body_pane_widths();
                    let (start_width, opposite_width) = match divider {
                        PaneDivider::Navigation => (widths.navigation, widths.side),
                        PaneDivider::Side => (widths.side, widths.navigation),
                    };
                    self.pane_drag = Some(PaneDrag {
                        divider,
                        pointer_id,
                        start_x: window_x,
                        start_width,
                        opposite_width,
                        width: start_width,
                        collapse: false,
                    });
                }
            }
            Msg::PaneResizeMove { divider, pointer_id, window_x } => {
                if let Some(drag) = self.pane_drag.filter(|drag| {
                    drag.divider == divider && drag.pointer_id == pointer_id
                }) {
                    self.move_pane_divider(drag, window_x);
                }
            }
            Msg::PaneResizeEnd { divider, pointer_id, canceled } => {
                if let Some(drag) = self.pane_drag.filter(|drag| {
                    drag.divider == divider && pointer_id.is_none_or(|id| drag.pointer_id == id)
                }) {
                    self.pane_drag = None;
                    if canceled {
                        self.bump_rows();
                    } else if drag.collapse {
                        self.collapse_pane(divider, context);
                    } else if drag.width != drag.start_width {
                        self.commit_pane_width(drag);
                    }
                }
            }
            Msg::RestoreCollapsedPane(PaneDivider::Navigation) => {
                if self.nav_collapsed_by_drag && !self.core.settings.nav_pane {
                    self.toggle_nav_pane();
                }
            }
            Msg::RestoreCollapsedPane(PaneDivider::Side) => {
                if !self.pane_divider_visible(PaneDivider::Side) {
                    match self.side_collapsed_by_drag.take() {
                        Some(RightPane::Preview) => self.set_preview_pane(true),
                        Some(RightPane::Details) => self.update_panes(Msg::ToggleDetailsPane, context),
                        None => {}
                    }
                }
            }
            _ => debug_assert!(false, "update_pane_resize 收到不属于本域的消息"),
        }
    }

    pub(in crate::explorer) fn move_pane_divider(&mut self, mut drag: PaneDrag, window_x: f64) {
        if !window_x.is_finite() || !self.pane_divider_visible(drag.divider) {
            return;
        }
        let widths = self.body_pane_widths();
        let tokens = self.theme.tokens;
        let (current, minimum) = match drag.divider {
            PaneDivider::Navigation => (widths.navigation, tokens.nav_min_width),
            PaneDivider::Side => (widths.side, tokens.side_min_width),
        };
        let upper = current + (widths.files - tokens.files_min_width).max(0.0);
        let name_width = (self.listing_view_mode() == ViewMode::Details)
            .then(|| self.name_column_width());
        drag.track(window_x, minimum.min(current), upper, tokens.pane_collapse_slop);
        self.pane_drag = Some(drag);
        if (self.search_results_cards() && widths.files != self.body_pane_widths().files)
            || name_width.is_some_and(|old| old != self.name_column_width()) {
            self.bump_rows();
        }
    }

    pub(in crate::explorer) fn commit_pane_width(&mut self, drag: PaneDrag) {
        let tokens = self.theme.tokens;
        match drag.divider {
            PaneDivider::Navigation => {
                // 原先受窗口压缩的另一侧沿用拖动期间的位置，松手时文件区不会跳动。
                if drag.opposite_width > 0.0 && drag.opposite_width < self.preferred_side_pane_width() {
                    self.core.settings.side_pane_width = Some(drag.opposite_width);
                }
                self.core.settings.nav_pane_width = Some(drag.width);
            }
            PaneDivider::Side => {
                let nav = self.core.settings.nav_pane_width.unwrap_or(tokens.nav_width);
                if drag.opposite_width > 0.0 && drag.opposite_width < nav {
                    self.core.settings.nav_pane_width = Some(drag.opposite_width);
                }
                self.core.settings.side_pane_width = Some(drag.width);
            }
        }
        self.bump_rows();
        self.persist_settings();
    }

    pub(in crate::explorer) fn collapse_pane(&mut self, divider: PaneDivider, context: &ComponentContext<Self>) {
        // 拖动的临时宽度从未写入设置，点击恢复可沿用本轮拖动前的宽度。
        match divider {
            PaneDivider::Navigation if self.core.settings.nav_pane => {
                self.nav_collapsed_by_drag = true;
                self.toggle_nav_pane();
            }
            PaneDivider::Side if self.preview.visible => {
                self.side_collapsed_by_drag = Some(RightPane::Preview);
                self.set_preview_pane(false);
            }
            PaneDivider::Side if self.core.settings.details_pane => {
                self.side_collapsed_by_drag = Some(RightPane::Details);
                self.update_panes(Msg::ToggleDetailsPane, context);
            }
            _ => {}
        }
    }

    /// 名称列现在的实际宽度（拖动起点 / 双击自适应的基准）。
    pub(in crate::explorer) fn name_column_width(&self) -> f64 {
        let tokens = self.details_tokens();
        let manual = self.core.settings.columns.get(ColumnId::Name);
        if manual > 0.0 {
            return manual;
        }
        // 大窗口保留末列后的留白；窄窗口先从默认名称列让出空间给其它列。
        let others: f64 = self
            .visible_columns()
            .into_iter()
            .filter(|column| *column != ColumnId::Name)
            .map(|column| self.effective_column_width(column))
            .sum();
        // 打开右侧窗格不应重排列：保留名字宽度，溢出的列可横向滚动查看。
        let width = self.content_width() + if tokens.family.is_win11() {
            let widths = self.body_pane_widths();
            widths.side + widths.side_divider
        } else {
            0.0
        };
        tokens.automatic_details_name_width(width - tokens.scroll_overlay_gutter() - others)
    }
    /// 「路径」列宽度：搜索时一定有（跨目录看不出来源就没法用），
    /// 普通目录里靠「查看 → 添加到列 → 路径」或「选择详细信息」手动打开。
    pub(in crate::explorer) fn path_column_width(&self) -> Option<f64> {
        (self.core.is_searching() || self.core.settings.column_set.contains(ColumnId::Path))
            .then(|| self.effective_column_width(ColumnId::Path))
    }
    /// 当前显示的详细信息列。顺序与可见性都来自 `ColumnSet`（用户可以在
    /// 「选择详细信息」里改），名称永远第一；搜索态额外补上路径列。
    pub(in crate::explorer) fn visible_columns(&self) -> Vec<ColumnId> {
        let mut columns = self.core.settings.column_set.visible();
        if self.core.is_searching() && !columns.contains(&ColumnId::Path) {
            columns.push(ColumnId::Path);
        }
        columns
    }
    /// 与 `visible_columns` 逐项对齐的 Grid 列定义。
    pub(in crate::explorer) fn column_grid_layout(&self) -> Vec<GridLength> {
        self.visible_columns()
            .into_iter()
            .map(|column| GridLength::Pixel(self.effective_column_width(column)))
            .collect()
    }
    /// 可见列的总宽（行色带与框选排版都按它算）。
    pub(in crate::explorer) fn fixed_columns_total(&self) -> f64 {
        self.visible_columns()
            .into_iter()
            .map(|column| self.effective_column_width(column))
            .sum()
    }
    /// 窄窗口或右窗格打开时，让仍有内容的详细信息表格横向滚动。
    pub(in crate::explorer) fn details_overflow(&self) -> bool {
        let tokens = self.theme.tokens;
        !self.core.is_empty()
            && self.error.is_none()
            && self.fixed_columns_total() > self.content_width() - tokens.scroll_overlay_gutter()
    }
    /// 双击列分隔线：按当前内容估算并写回该列宽度。
    pub(in crate::explorer) fn autofit_column(&mut self, column: ColumnId) {
        let width = autofit_width(&self.row_data(), column, &self.details_tokens());
        self.core.settings.columns.set(column, width);
        self.remember_folder_view();
        self.bump_rows();
        self.persist_settings();
    }
    /// 列头菜单「将所有列调整为合适的大小」：只适配当前显示的列。
    pub(in crate::explorer) fn autofit_columns(&mut self) {
        let rows = self.row_data();
        let tokens = self.details_tokens();
        for column in self.visible_columns() {
            let width = autofit_width(&rows, column, &tokens);
            self.core.settings.columns.set(column, width);
        }
        self.remember_folder_view();
        self.bump_rows();
        self.persist_settings();
    }
}

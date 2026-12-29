use super::*;

impl ExplorerView {
    /// 命令区当前实际占用的高度：折叠后只剩页签条（Win10）或按钮条（Win11）。
    ///
    /// 行高（`rows()` 里的 Pixel）与可视行数必须走同一个来源，不然折叠后列表区
    /// 会多出或少掉一行，滚动位置也会跳。
    pub(in crate::explorer) fn command_area_height(&self) -> f64 {
        // 全屏时命令区整块不渲染（与原生一致：只留地址栏、文件区与状态栏）。
        if self.fullscreen {
            return 0.0;
        }
        if self.command_area_collapsed {
            self.theme.tokens.collapsed_command_area_height()
        } else {
            self.theme.tokens.command_area_height + self.ribbon_scroll_gutter()
        }
    }
    /// 标题栏在当前状态下占的高度：全屏时整条不渲染。
    pub(in crate::explorer) fn visible_title_bar_height(&self) -> f64 {
        if self.fullscreen {
            0.0
        } else {
            self.theme.tokens.title_bar_height
        }
    }
    /// `F11` 全屏切换。
    ///
    /// 只改窗口呈现与标题栏 / 命令区是否渲染，不动标签模型：Win11 全屏下标签条不可见，
    /// `Ctrl+Tab` 等键位仍按原样工作。窗口本身交给系统的全屏 presenter，
    /// 还原时尺寸与最大化状态由系统记住。
    pub(in crate::explorer) fn toggle_fullscreen(&mut self) {
        self.fullscreen = !self.fullscreen;
        self.sync_qat_hit_area();
        self.recompute_viewport_rows();
    }
    /// 按当前客户区高度与命令区状态重算一屏行数（PageUp/PageDown 步长、列表分列）。
    pub(in crate::explorer) fn recompute_viewport_rows(&mut self) {
        let tokens = self.theme.tokens;
        let usable = self.listing_height() - tokens.header_height;
        let next = ((usable / tokens.row_pitch()).floor() as usize).max(1);
        if next != self.viewport_rows {
            self.viewport_rows = next;
            // 列表视图按视口高度分列，行数变了必须重新切块。
            self.bump_rows();
        }
    }
    /// 搜索结果没有列头，PageUp/PageDown 按实际行高计算。
    pub(in crate::explorer) fn search_viewport_rows(&self) -> usize {
        ((self.listing_height() / self.theme.tokens.search_result_row_height).floor() as usize).max(1)
    }

    /// 详细信息表格出现横向滚动条时，PageUp/PageDown 跳过的行数要扣掉底部留白。
    pub(in crate::explorer) fn details_viewport_rows(&self) -> usize {
        if !self.details_overflow() {
            return self.viewport_rows;
        }
        let tokens = self.theme.tokens;
        let usable = self.listing_height() - tokens.header_height - tokens.scroll_overlay_gutter();
        ((usable / tokens.row_pitch()).floor() as usize).max(1)
    }

    pub(in crate::explorer) fn listing_height(&self) -> f64 {
        let tokens = self.theme.tokens;
        self.viewport_height
            - self.visible_title_bar_height()
            - self.command_area_height()
            - self.qat_row_height()
            - tokens.toolbar_height
            - tokens.status_bar_height
    }
    /// 折叠 / 展开命令区。
    ///
    /// 折叠态下命令组不在可视树里，悬停 / 按下状态要一并清掉：留着的话下次展开
    /// 第一个同名按钮会立刻显示高亮（Ribbon 的按钮状态是按标签查的）。
    pub(in crate::explorer) fn set_command_area_collapsed(&mut self, collapsed: bool) {
        if self.command_area_collapsed == collapsed {
            return;
        }
        self.command_area_collapsed = collapsed;
        self.ribbon_hover = None;
        self.ribbon_pressed = None;
        self.recompute_viewport_rows();
    }
    /// 列头、行、拖动起点与横向滚动的宽度取同一套尺寸。
    pub(in crate::explorer) fn details_tokens(&self) -> cabin_ui_kit::Tokens {
        let tokens = self.theme.tokens;
        if self.core.is_recycle_bin() { tokens.recycle_bin_details() } else { tokens }
    }
    pub(in crate::explorer) fn effective_column_width(&self, column: ColumnId) -> f64 {
        let tokens = self.details_tokens();
        let fallback = match column {
            // 名称列可能已因视口变窄而收缩，用实际宽度作为拖动起点。
            ColumnId::Name => return self.name_column_width(),
            ColumnId::DateModified => tokens.col_date_width,
            ColumnId::DateCreated => tokens.col_date_width,
            ColumnId::DateTaken => tokens.col_taken_width,
            ColumnId::Rating => tokens.col_rating_width,
            ColumnId::Type => tokens.col_type_width,
            ColumnId::Size => tokens.col_size_width,
            ColumnId::Path => tokens.col_path_width,
            ColumnId::Tags => tokens.col_tags_width,
            ColumnId::Authors => tokens.col_authors_width,
            ColumnId::Title => tokens.col_title_width,
            ColumnId::Copyright => tokens.col_copyright_width,
            ColumnId::Artist => tokens.col_artist_width,
            ColumnId::Album => tokens.col_album_width,
            ColumnId::Duration => tokens.col_duration_width,
            ColumnId::OriginalLocation => tokens.col_origin_width,
            ColumnId::DateDeleted => tokens.col_deleted_width,
            ColumnId::DateAccessed => tokens.col_accessed_width,
            ColumnId::Attributes => tokens.col_attributes_width,
            ColumnId::Comments => tokens.col_comments_width,
            ColumnId::Subject => tokens.col_subject_width,
            ColumnId::Shared => tokens.col_shared_width,
            ColumnId::SharedWith => tokens.col_shared_with_width,
            ColumnId::Status => tokens.col_status_width,
            // 追加属性列（VIEW-2）共用默认宽度；拖动后按列记住。
            _ => tokens.col_property_width,
        };
        let width = self.core.settings.columns.effective(column, fallback);
        // Win11 列头常驻筛选箭头、内边距更宽：旧观感沿用下来的窄列宽不能把标题截掉。
        width.max(column_min_width(column, &tokens))
    }
    pub(in crate::explorer) fn pane_divider_visible(&self, divider: PaneDivider) -> bool {
        match divider {
            PaneDivider::Navigation => self.core.settings.nav_pane,
            PaneDivider::Side => self.preview.visible || self.core.settings.details_pane,
        }
    }

    pub(in crate::explorer) fn preferred_side_pane_width(&self) -> f64 {
        let tokens = self.theme.tokens;
        self.core.settings.side_pane_width.unwrap_or_else(|| {
            if self.preview.visible {
                tokens.preview_width
            } else {
                tokens.details_pane_width(self.viewport_width)
            }
        })
    }

    pub(in crate::explorer) fn body_pane_widths(&self) -> cabin_ui_kit::tokens::BodyPaneWidths {
        let tokens = self.theme.tokens;
        let live_width = |divider, preferred| self.pane_drag
            .filter(|drag| drag.width != drag.start_width)
            .map_or(preferred, |drag| {
                if drag.divider == divider { drag.width } else { drag.opposite_width }
            });
        let navigation = if self.core.settings.nav_pane {
            let preferred = self.core.settings.nav_pane_width.unwrap_or(tokens.nav_width);
            PaneWidth::Open(live_width(PaneDivider::Navigation, preferred))
        } else if self.nav_collapsed_by_drag {
            PaneWidth::Collapsed
        } else {
            PaneWidth::Hidden
        };
        let side = if self.pane_divider_visible(PaneDivider::Side) {
            PaneWidth::Open(live_width(PaneDivider::Side, self.preferred_side_pane_width()))
        } else if self.side_collapsed_by_drag.is_some() {
            PaneWidth::Collapsed
        } else {
            PaneWidth::Hidden
        };
        tokens.body_pane_widths(self.viewport_width, navigation, side)
    }

    /// 右侧窗格（预览 / 详细信息共用槽位）的实际宽度。
    pub(in crate::explorer) fn side_pane_width(&self) -> f64 {
        self.body_pane_widths().side
    }

    /// 列表区可用宽度，扣掉左侧内缩。
    pub(in crate::explorer) fn content_width(&self) -> f64 {
        (self.body_pane_widths().files - self.theme.tokens.list_inset).max(0.0)
    }
}

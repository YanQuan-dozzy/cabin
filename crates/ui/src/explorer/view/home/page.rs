use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn home_item_count(&self) -> usize {
        self.navigation_items().len()
            + self.file_favorite_paths().len()
            + self.recent_file_paths().len()
            + self.recommended_items().len()
    }

    pub(in crate::explorer) fn home_page(
        &self,
        context: &mut ViewContext<Self>,
        column: i32,
    ) -> View {
        if self.theme.tokens.family.is_win11() {
            return self.home_page_win11(context, column);
        }
        self.home_page_win10(context, column)
    }

    /// Win11 主页：快速访问分组 + 最近文件表格（原生 24H2 起的结构）。
    /// 不展示「驱动器」：盘符入口归「此电脑」，产品口径要求主页只放文件夹与最近文件。
    pub(in crate::explorer) fn home_page_win11(&self, context: &mut ViewContext<Self>, column: i32) -> View {
        let tokens = self.theme.tokens;
        let sender = context.sender();
        let mut sections: Vec<View> = Vec::new();
        sections.extend(self.home_recommended_section(&sender));
        sections.extend(self.home_quick_access_section(&sender));
        sections.push(self.home_recent_section(context, &sender));

        let content: View = ScrollViewer::new()
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
            .vertical_scroll_bar_visibility(scrollbar_visibility(&tokens))
            .content(
                Border::new()
                    .padding(Thickness::new(
                        tokens.list_inset + tokens.icon_gap * 3.0,
                        tokens.icon_gap,
                        tokens.icon_gap + tokens.scroll_overlay_gutter(),
                        tokens.icon_gap,
                    ))
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Vertical)
                            .spacing(tokens.icon_gap * 3.0)
                            .children(sections),
                    ),
            )
            .into();
        self.focus_area.files_target(Border::new().grid_column(column))
            .background(color(tokens.palette.list))
            .content(content)
            .into()
    }

    pub(in crate::explorer) fn home_page_win10(&self, context: &mut ViewContext<Self>, column: i32) -> View {
        let tokens = self.theme.tokens;
        let sender = context.sender();
        let mut sections = Vec::new();
        sections.extend(self.home_quick_access_section(&sender));
        sections.extend(self.home_recent_win10(&sender));

        let content: View = if sections.is_empty() {
            empty_state("这里还没有文件夹或最近使用的文件", &tokens)
        } else {
            ScrollViewer::new()
                .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                .vertical_scroll_bar_visibility(scrollbar_visibility(&tokens))
                .content(
                    Border::new()
                        .padding(Thickness::new(
                            tokens.icon_gap,
                            tokens.icon_gap,
                            tokens.scroll_overlay_gutter(),
                            tokens.icon_gap,
                        ))
                        .content(
                            StackPanel::new()
                                .orientation(Orientation::Vertical)
                                .spacing(tokens.icon_gap * 2.0)
                                .children(sections),
                        ),
                )
                .into()
        };
        self.focus_area.files_target(Border::new().grid_column(column))
            .background(color(tokens.palette.list))
            .content(content)
            .into()
    }
}

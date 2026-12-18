use super::*;

impl ExplorerView {
    /// 「查看 → 添加到列」：与右键列头共用同一张列清单（原生两条入口内容一致）。
    pub(in crate::explorer) fn show_column_chooser(&mut self, context: &ComponentContext<Self>) {
        if self.uses_overlay_menus() {
            let rows = self.column_menu_rows(ColumnId::Name, false);
            self.open_context_menu_here(rows);
            return;
        }
        let state = self.column_menu_state();
        match column_choice_menu(self.hwnd, state) {
            Ok(Some(choice)) => self.toggle_column(choice, context),
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开「添加到列」菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }
    pub(in crate::explorer) fn column_menu_state(&self) -> ColumnMenuState {
        ColumnMenuState {
            date: self
                .core
                .settings
                .column_set
                .contains(ColumnId::DateModified),
            created: self
                .core
                .settings
                .column_set
                .contains(ColumnId::DateCreated),
            type_: self.core.settings.column_set.contains(ColumnId::Type),
            size: self.core.settings.column_set.contains(ColumnId::Size),
            // 搜索态一定显示路径列，与设置里的开关无关。
            path: self.path_column_width().is_some(),
        }
    }
    /// 切换一列的显示。名称列不出现在这里（原生也置灰）。
    pub(in crate::explorer) fn toggle_column(
        &mut self,
        choice: ColumnChoice,
        context: &ComponentContext<Self>,
    ) {
        let column = match choice {
            ColumnChoice::DateModified => ColumnId::DateModified,
            ColumnChoice::DateCreated => ColumnId::DateCreated,
            ColumnChoice::Type => ColumnId::Type,
            ColumnChoice::Size => ColumnId::Size,
            ColumnChoice::Path => ColumnId::Path,
            ColumnChoice::Other => {
                // 原生这里打开「选择详细信息」对话框：勾选列 + 上下调顺序。
                self.open_column_dialog();
                return;
            }
        };
        self.core.settings.column_set.toggle(column);
        self.prune_hidden_column_filters();
        // 显示哪些列是"这个文件夹的视图"的一部分，和视图模式、列宽一样按目录记住。
        self.remember_folder_view();
        self.persist_settings();
        self.bump_rows();
        // 打开 / 关掉标记、作者或标题列会触发一次属性读取。
        self.schedule_property_scan(context);
    }
    /// 打开「选择详细信息」：改动先落在草稿上，点「确定」才写回设置。
    pub(in crate::explorer) fn open_column_dialog(&mut self) {
        self.notice = None;
        self.dialog = Some(DialogState {
            kind: DialogKind::Columns {
                draft: self.core.settings.column_set.clone(),
            },
            draft: String::new(),
        });
    }
    /// 对话框里的一次列操作。
    pub(in crate::explorer) fn edit_columns(&mut self, edit: ColumnEdit) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let DialogKind::Columns { draft } = &mut dialog.kind else {
            return;
        };
        match edit {
            ColumnEdit::Toggle(column) => {
                draft.toggle(column);
            }
            ColumnEdit::Up(column) => {
                draft.move_up(column);
            }
            ColumnEdit::Down(column) => {
                draft.move_down(column);
            }
        }
    }
    /// 列筛选菜单的桶：规范键 + 显示文本 / 是否勾选。
    ///
    /// 选项来自完整快照：用可见项会越筛选越少，取消勾选的桶就再也回不来。
    /// 但要尊重"显示隐藏 / 系统项"——给一个只会得到空列表的桶没有意义。
    pub(in crate::explorer) fn column_filter_entries(
        &self,
        column: ColumnId,
    ) -> Option<ColumnFilterEntries> {
        let criteria = self.column_filters.get(&column);
        let now_days = criteria.map_or_else(today_days, |criteria| criteria.today_days);
        let show_extension = criteria.map_or(self.core.settings.show_known_extensions, |criteria| criteria.show_extension);
        let mut buckets: HashSet<String> = self
            .core
            .all_entries()
            .iter()
            .filter(|entry| self.core.settings.is_entry_visible(entry.attrs))
            .map(|entry| filter_bucket(column, entry, show_extension, now_days))
            .collect();
        // 目录对账之后，已经勾选的桶可能暂时没有条目，仍须允许清除该条件。
        if let Some(criteria) = criteria {
            buckets.extend(criteria.labels.iter().cloned());
        }
        let mut labels: Vec<_> = buckets.into_iter().collect();
        if labels.is_empty() {
            return None;
        }
        labels.sort_by(|left, right| {
            filter_rank(column, left)
                .cmp(&filter_rank(column, right))
                .then_with(|| left.cmp(right))
        });
        let items: Vec<(String, bool)> = labels
            .iter()
            .map(|label| {
                let checked = criteria.is_some_and(|criteria| criteria.labels.contains(label));
                // 菜单显示翻译后的文本，条件键仍是 `labels` 里的中文规范值。
                (display_filter_label(column, label), checked)
            })
            .collect();
        Some((labels, items))
    }

    /// 列筛选的 Win11 弹层行：切换某项后菜单保持打开，可连续勾选。
    pub(in crate::explorer) fn column_filter_rows(&self, column: ColumnId) -> Option<Vec<MenuRow>> {
        let (labels, items) = self.column_filter_entries(column)?;
        Some(
            labels
                .into_iter()
                .zip(items)
                .map(|(label, (display, checked))| {
                    MenuRow::item(display, MenuCommand::ColumnFilterToggle { column, label })
                        .checked(checked)
                })
                .collect(),
        )
    }

    /// 列头右侧箭头的筛选菜单：勾中的桶留下，全部取消就是不筛选。
    pub(in crate::explorer) fn show_column_filter(&mut self, column: ColumnId) {
        if self.uses_overlay_menus() {
            if let Some(rows) = self.column_filter_rows(column) {
                self.open_context_menu_here(rows);
            }
            return;
        }
        let Some((labels, mut items)) = self.column_filter_entries(column) else {
            return;
        };
        let criteria = self.column_filters.get(&column);
        let now_days = criteria.map_or_else(today_days, |criteria| criteria.today_days);
        let show_extension = criteria.map_or(self.core.settings.show_known_extensions, |criteria| criteria.show_extension);
        match column_filter_menu(self.hwnd, &mut items) {
            Ok(false) => {}
            Ok(true) => {
                // 菜单只回勾选状态：按下标回读原始键，切语言 / 重启后条件仍然有效。
                let labels: HashSet<String> = labels
                    .into_iter()
                    .zip(items)
                    .filter_map(|(label, (_, checked))| checked.then_some(label))
                    .collect();
                self.set_column_filter(column, ColumnFilterCriteria { labels, today_days: now_days, show_extension });
            }
            Err(error) => self.notice = Some(tr_args("打开列筛选菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }
}

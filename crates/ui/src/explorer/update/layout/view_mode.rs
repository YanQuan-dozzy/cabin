use super::*;

impl ExplorerView {
    /// 切视图：换 `icon_px`、丢掉当前图标快照、按新尺寸重新取图。
    ///
    /// 不重新枚举目录（切视图不该重扫硬盘），只按 `(IconKey, EntryId)` 重新取一遍图标。
    pub(in crate::explorer) fn switch_view(&mut self, mode: ViewMode, context: &ComponentContext<Self>) {
        if !mode.is_available(self.theme.family()) || mode == self.listing_view_mode() {
            return;
        }
        let searching = self.core.is_searching();
        if searching {
            let Some(state) = &mut self.search else { return };
            state.view_mode = mode;
        } else {
            self.core.set_view_mode(mode);
        }
        self.end_marquee();
        self.icon_px = self.theme.tokens.icon_px(mode);
        self.row_hover = None;
        // 列头只在详细信息里存在，切走时把未完成的拖动排序收掉。
        self.column_reorder = None;
        self.item_info_tip.clear();
        self.icons.clear();
        self.listing_thumbnails.reset();
        self.bump_assets();
        self.last_press = None;
        self.drag.clear();
        self.bump_rows();
        self.reload_icons(context);
        // 切到详细信息且属性列可见时补读标记 / 作者 / 标题。
        self.schedule_property_scan(context);
        if !searching {
            self.remember_folder_view();
            self.persist_settings();
        }
    }

    /// 每次进入搜索先用专用内容布局，显式切换视图后沿用用户选择。
    pub(in crate::explorer) fn search_results_cards(&self) -> bool {
        self.core.is_searching()
            && self.search.as_ref().is_some_and(|state| state.view_mode == ViewMode::Content)
    }

    /// 文件区当前的视图。搜索结果的视图由搜索状态决定。
    pub(in crate::explorer) fn listing_view_mode(&self) -> ViewMode {
        self.search.as_ref().filter(|_| self.core.is_searching())
            .map_or_else(|| self.core.view_mode(), |state| state.view_mode)
    }
    /// 套用某个文件夹记住的视图状态：视图模式、排序、分组、列宽、列集合。
    ///
    /// 没记过就什么都不做——新目录沿用当前视图，与原生首次进入某个目录的行为一致。
    /// 「文件夹优先」是全局开关，不跟着文件夹走（原生也是全局设置）。
    pub(in crate::explorer) fn apply_folder_view(&mut self, path: &Path, preserve_tab_view: bool) {
        let Some(view) = self
            .core
            .settings
            .folder_views
            .get(&path.to_string_lossy())
            .cloned()
        else {
            return;
        };
        self.core.settings.columns = view.columns;
        self.core.settings.group_by = view.group;
        // 旧版记录没有列集合：保留用户当前列，不拿出厂值覆盖。
        if let Some(column_set) = view.column_set {
            self.core.settings.column_set = column_set;
            // 换列集合后，被隐藏列上的筛选条件不再有入口，顺手清掉。
            self.prune_hidden_column_filters();
        }
        if preserve_tab_view {
            return;
        }
        let folder_order = self.core.sort_spec().folder_order;
        // 记住的视图可能来自旧配置或缺档的观感；`is_available` 只作兜底，
        // 26300 起两族都有 8 档，正常情况下这里不会退回。
        let mode = if view.mode.is_available(self.theme.family()) {
            view.mode
        } else {
            self.core.view_mode()
        };
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.view.mode = mode;
            tab.view.sort = SortSpec {
                folder_order,
                ..view.sort
            };
        }
        // 视图模式决定图标边长：变了就把按旧尺寸取的位图丢掉，让加载任务按新 px 重取。
        let px = self.theme.tokens.icon_px(mode);
        if px != self.icon_px {
            self.icon_px = px;
            self.icons.clear();
            self.listing_thumbnails.reset();
            self.bump_assets();
        }
        self.bump_rows();
    }

    /// 首次进入图片文件夹时套用原生「图片」模板的默认大图标视图。
    ///
    /// 只在目录内容已经枚举完（`FolderKind` 已判定）、这个目录没有按文件夹记忆的视图、
    /// 且不在搜索时生效；用户手动切过视图后目录有了记忆，以记忆为准。返回是否切换了
    /// 视图模式——调用方据此改用新尺寸重新取图标（加载任务带回来的旧尺寸请求不能用）。
    pub(in crate::explorer) fn apply_pictures_default_view(&mut self, path: &Path) -> bool {
        let Some(mode) = self.core.folder_kind().default_view() else {
            return false;
        };
        if self.core.is_searching() || !mode.is_available(self.theme.family()) {
            return false;
        }
        let key = path.to_string_lossy();
        if self.core.settings.folder_views.get(&key).is_some() {
            return false;
        }
        if self.listing_view_mode() == mode {
            return false;
        }
        self.core.set_view_mode(mode);
        self.icon_px = self.theme.tokens.icon_px(mode);
        self.icons.clear();
        self.listing_thumbnails.reset();
        self.bump_assets();
        true
    }

    /// 独立目录记录优先于用户模板，最后才使用出厂列。
    pub(in crate::explorer) fn apply_template_columns(&mut self, path: &Path) {
        let views = &self.core.settings.folder_views;
        let columns = views.get(&path.to_string_lossy())
            .and_then(|view| view.column_set.clone())
            .or_else(|| views.get(self.column_template.key()).and_then(|view| view.column_set.clone()))
            .unwrap_or_else(|| {
                let mut columns = self.column_template.columns(&self.general_columns);
                // 只扩展出厂布局，用户明确隐藏状态列后以文件夹 / 模板设置为准。
                if !columns.contains(ColumnId::Status)
                    && self.core.all_entries().iter().any(|entry| entry.cloud.is_some())
                {
                    columns.set_visible(ColumnId::Status, true);
                    columns.move_to(ColumnId::Status, 1);
                }
                columns
            });
        if self.core.settings.column_set != columns {
            self.core.settings.column_set = columns;
            self.prune_hidden_column_filters();
        }
    }

    /// 把当前文件夹的视图状态记下来。
    ///
    /// 只写内存里的映射，**不落盘**：调用方本来就都会跟着调 `persist_settings`
    /// （排序 / 分组 / 列宽 / 视图切换都走那条路），这里再写一次就是每次操作两遍文件。
    pub(in crate::explorer) fn remember_folder_view(&mut self) {
        // 回收站没有文件系统路径，用它的解析名做合成键：与本地目录一样按"文件夹"记住
        // 列集合与列宽，下次进来仍然是用户调过的样子。
        let location = self.core.active_location();
        let key = match location.as_deref() {
            Some(EntryId::Path(path)) => path.to_string_lossy().into_owned(),
            Some(EntryId::RecycleBin) => RECYCLE_VIEW_KEY.to_string(),
            _ => return,
        };
        let view = FolderView {
            mode: self.core.view_mode(),
            sort: self.core.sort_spec(),
            group: self.core.settings.group_by,
            columns: self.core.settings.columns,
            column_set: Some(self.core.settings.column_set.clone()),
        };
        self.core.settings.folder_views.remember(&key, view);
    }

    /// 进入回收站：套用记住的列集合 / 列宽，首次进入用原生默认列（名称 / 原位置 /
    /// 删除日期 / 类型 / 大小），并把进入前的列集合存起来供离开时还原。
    pub(in crate::explorer) fn enter_recycle_bin_columns(&mut self) {
        if self.recycle_columns.is_some() {
            return;
        }
        let previous = self.core.settings.column_set.clone();
        let remembered = self
            .core
            .settings
            .folder_views
            .get(RECYCLE_VIEW_KEY)
            .cloned();
        self.recycle_columns = Some(previous);
        match remembered {
            Some(view) => {
                self.core.settings.column_set = view
                    .column_set
                    .unwrap_or_else(ColumnSet::recycle_bin);
                self.core.settings.columns = view.columns;
            }
            None => self.core.settings.column_set = ColumnSet::recycle_bin(),
        }
        // 换列集合后，被隐藏列上的筛选条件不再有入口，顺手清掉。
        self.prune_hidden_column_filters();
        self.bump_rows();
    }

    /// 离开回收站：先把回收站自己的列设置写进按文件夹记录，再恢复进入前的列集合，
    /// 免得「原位置 / 删除日期」跟着跑到普通目录里。
    ///
    /// 这里**不按 `active_location` 找键**：后退 / 前进会先把标签位置改成目标，
    /// 再调用加载流程；按当前位置记会把回收站的列写到目标目录名下。
    pub(in crate::explorer) fn leave_recycle_bin_columns(&mut self) {
        if self.recycle_columns.is_none() {
            return;
        }
        let view = FolderView {
            mode: self.core.view_mode(),
            sort: self.core.sort_spec(),
            group: self.core.settings.group_by,
            columns: self.core.settings.columns,
            column_set: Some(self.core.settings.column_set.clone()),
        };
        self.core
            .settings
            .folder_views
            .remember(RECYCLE_VIEW_KEY, view);
        // 落盘发生在还原之前：`persist_settings` 见到 stash 时会写进入前的列集合，
        // 并跳过「把回收站的视图 / 排序写成全局默认」这一步。
        self.persist_settings();
        if let Some(previous) = self.recycle_columns.take() {
            self.core.settings.column_set = previous;
        }
        self.prune_hidden_column_filters();
        self.bump_rows();
    }
}

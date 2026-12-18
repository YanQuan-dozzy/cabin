use super::*;

impl AppCore {
    /// 只在目录枚举完成时判定，避免搜索、列筛选和首屏缓存改变默认列。
    pub fn column_template(&self) -> crate::columns::ColumnTemplate {
        crate::columns::ColumnTemplate::classify(self.all_entries.iter()
            .filter(|entry| !entry.is_dir && !entry.attrs.is_hidden())
            .map(|entry| entry.name()))
    }

    /// 当前目录的上下文类型。UI 每帧直接读，不重新遍历目录。
    pub fn folder_kind(&self) -> FolderKind {
        self.folder_kind
    }

    /// 位置或目录内容变化后重算上下文类型。
    pub(super) fn refresh_folder_kind(&mut self) {
        let Some(tab) = self.tabs.active() else {
            self.folder_kind = FolderKind::Files;
            return;
        };
        let entries = self
            .all_entries
            .iter()
            // 隐藏项不参与判定：图片目录常带 desktop.ini。
            .filter(|entry| !entry.attrs.is_hidden())
            .map(|entry| (entry.name(), entry.is_dir));
        self.folder_kind = FolderKind::classify(&tab.location, entries);
    }
    /// 设置 / 清除列筛选。筛选会改变可见集合，旧的选中下标不再可信，一并清空。
    pub fn set_entry_filter(&mut self, filter: Option<Box<dyn EntryFilter>>) {
        self.filter = filter;
        self.selection.clear();
        self.refilter();
    }

    /// 未经过滤的原始项。列筛选菜单要列出所有桶（包括当前没勾的），不能只看可见项。
    pub fn all_entries(&self) -> &[Arc<Entry>] {
        &self.all_entries
    }

    /// 网络根独立记住平铺、分组与排序，进入服务器或返回普通目录时沿用原标签的设置。
    pub fn is_network(&self) -> bool {
        !self.searching && self.tabs.active().is_some_and(|tab| tab.location == EntryId::Network)
    }

    pub(super) fn network_view(&self) -> FolderView {
        self.settings.folder_views.get(NETWORK_VIEW_KEY).cloned().unwrap_or_else(|| FolderView {
            mode: ViewMode::Tiles,
            group: Some(crate::sort::SortKey::Type),
            sort: SortSpec { folder_order: FolderOrder::Mixed, ..SortSpec::default() },
            ..FolderView::default()
        })
    }

    /// 当前列表的分组键，网络页允许显式选择「无」。
    pub fn group_by(&self) -> Option<crate::sort::SortKey> {
        if self.is_network() { self.network_view().group } else { self.settings.group_by }
    }

    /// 更新当前列表的分组偏好，不影响另一种位置。
    pub fn set_group_by(&mut self, group: Option<crate::sort::SortKey>) {
        if self.is_network() {
            let view = FolderView { group, ..self.network_view() };
            self.settings.folder_views.remember(NETWORK_VIEW_KEY, view);
        } else {
            self.settings.group_by = group;
        }
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        if self.is_network() {
            let view = FolderView { mode, ..self.network_view() };
            if self.settings.folder_views.remember(NETWORK_VIEW_KEY, view) {
                if let Some(tab) = self.tabs.active_mut() {
                    tab.view.scroll_offset = [0.0; 2];
                }
            }
            return;
        }
        if self.is_this_pc() {
            let view = FolderView { mode, ..self.this_pc_view() };
            if self.settings.folder_views.remember(THIS_PC_VIEW_KEY, view) {
                if let Some(tab) = self.tabs.active_mut() {
                    tab.view.scroll_offset = [0.0; 2];
                }
            }
            return;
        }
        if let Some(tab) = self.tabs.active_mut() {
            if tab.view.mode != mode {
                tab.view.mode = mode;
                tab.view.scroll_offset = [0.0; 2];
            }
        }
    }

    pub fn view_mode(&self) -> ViewMode {
        if self.is_network() {
            return self.network_view().mode;
        }
        // 「此电脑」有自己的记忆（默认平铺），不跟着进来之前的目录走。
        let mode = if self.is_this_pc() {
            self.this_pc_view().mode
        } else {
            self.tabs
                .active()
                .map(|tab| tab.view.mode)
                .unwrap_or(self.settings.default_view)
        };
        if mode.is_available(self.family) {
            mode
        } else {
            // 保留标签原来的模式，切回支持它的观感时可以继续使用。
            ViewMode::default()
        }
    }

    /// 「此电脑」是不是活动位置（搜索态不算，搜索结果有自己的视图）。
    pub(super) fn is_this_pc(&self) -> bool {
        !self.searching
            && self
                .tabs
                .active()
                .is_some_and(|tab| tab.location == EntryId::ThisPc)
    }

    pub(super) fn this_pc_view(&self) -> FolderView {
        self.settings
            .folder_views
            .get(THIS_PC_VIEW_KEY)
            .cloned()
            .unwrap_or_else(|| FolderView {
                // 原生首次进入此电脑用平铺的容量卡片。
                mode: ViewMode::Tiles,
                ..FolderView::default()
            })
    }

    pub fn sort_spec(&self) -> SortSpec {
        if self.is_network() {
            // 设备是否可展开不参与排序，持久化的目录设置默认会重新启用文件夹优先。
            return SortSpec { folder_order: FolderOrder::Mixed, ..self.network_view().sort };
        }
        let mut spec = self
            .tabs
            .active()
            .map(|tab| tab.view.sort)
            .unwrap_or(self.settings.default_sort);
        // 文件夹与文件的相对位置是全局开关（`settings.txt` 的 `folder_order`），不跟着标签或
        // 目录视图走：图库这类聚合页会把标签上的排序写成「混合」，原样读回会让普通目录
        // 变成文件与文件夹混排，看起来就像"没排在文件夹后面"。
        spec.folder_order = self.settings.folder_order;
        spec
    }

    /// 点列头：同列翻转方向，异列切过去。返回新的排序描述。
    ///
    /// 搜索态下这一下同时把"顺序来源"从相关性切成排序列——原生也允许对搜索结果排序。
    pub fn toggle_sort(&mut self, key: crate::sort::SortKey) -> SortSpec {
        let mut spec = self.sort_spec();
        spec.toggle(key);
        self.set_sort(spec);
        spec
    }

    pub fn active_location(&self) -> Option<Arc<EntryId>> {
        self.tabs.location()
    }

    /// 直接设置排序（「排序方式」菜单选完方向后要写回）。会立刻重排。
    pub fn set_sort(&mut self, spec: SortSpec) {
        if self.is_network() {
            let view = FolderView { sort: spec, ..self.network_view() };
            self.settings.folder_views.remember(NETWORK_VIEW_KEY, view);
        } else if let Some(tab) = self.tabs.active_mut() {
            tab.view.sort = spec;
        }
        if self.searching {
            self.search_sorted = true;
        }
        self.refilter();
    }

    pub fn set_status(&mut self, status: TabStatus) {
        if let Some(tab) = self.tabs.active_mut() {
            tab.status = status;
        }
    }

    /// 开始枚举目录。跨位置时清空列表，刷新同一位置时可暂留当前项目与选择。
    pub fn begin_directory_load(&mut self, keep_entries: bool) {
        if !keep_entries {
            self.all_entries = Arc::default();
            self.entries = Arc::default();
                self.selection.clear();
            self.entries_epoch = self.entries_epoch.wrapping_add(1);
            self.refresh_folder_kind();
        }
        self.set_status(TabStatus::Loading);
    }
}

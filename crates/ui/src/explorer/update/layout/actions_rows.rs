use super::*;

impl ExplorerView {
    /// 中键打开文件夹时在后台新建标签，Win10 观感改为新窗口。文件仍直接打开。
    ///
    /// 中键不改当前选择，也不触发双击计时。虚拟目录的 `EntryId` 可直接交给后台标签。
    pub(in crate::explorer) fn middle_open(
        &mut self,
        index: usize,
        context: &ComponentContext<Self>,
    ) {
        let Some(entry) = self.core.entry(index) else {
            return;
        };
        let location = entry.navigation_target();
        let path = location.as_path();
        match middle_action(entry.is_dir, self.tabs_visible(), path.is_some()) {
            MiddleAction::NewTab => {
                let title = entry.name.to_string();
                self.open_background_tab_at(location, title);
            }
            MiddleAction::NewWindow => {
                let path = path.map(Path::to_path_buf);
                self.open_new_window_at(path, context);
            }
            MiddleAction::OpenFile => self.open(index, context),
            MiddleAction::Ignore => {}
        }
    }
    pub(in crate::explorer) fn goto_parent(&mut self, context: &ComponentContext<Self>) {
        // 搜索结果来自多个目录，没有单一的「上一级」。
        if self.core.is_searching() {
            return;
        }
        if let Some(current) = self.current_path() {
            if cabin_core::breadcrumb::is_wsl_path(&current)
                && !cabin_core::breadcrumb::is_wsl_root(&current)
            {
                if let Some(root) = self
                    .wsl
                    .root
                    .clone()
                    .or_else(|| cabin_core::breadcrumb::wsl_root(&current))
                {
                    self.navigate(root, context);
                    return;
                }
            }
            if cabin_shell_win::unc_server_root(&current.to_string_lossy()).is_some() {
                // 服务器根的上一级是「网络」命名空间，与地址栏 `\\` 同一个入口。
                self.open_network_place(context);
                return;
            }
            if let Some(parent) = current.parent() {
                let parent = parent.to_path_buf();
                self.navigate(parent, context);
            }
            return;
        }
        // 此电脑页没有父级；虚拟位置用加载时取到的 Shell 父 PIDL。
        if self.is_this_pc() {
            return;
        }
        match self.virtual_parent.clone() {
            Some(parent) => self.load_virtual(parent, None, true, context),
            None => self.notice = Some(tr("已经是最上层").to_string()),
        }
    }
    pub(in crate::explorer) fn bump_rows(&mut self) {
        self.row_epoch = self.row_epoch.wrapping_add(1);
        // 分组会改变"第几行是第几项"，映射必须与行同时重建。
        self.refresh_group_slots();
    }

    /// 导航行集合变了（快速访问 / OneDrive 同步根的增删）：丢掉旧的 `ElementRef`。
    ///
    /// 这些引用按行键复用；集合一变就得整体丢弃，否则新行会拿到上一行留下的
    /// 无障碍引用。其余 `bump_rows` 调用只重建文件列表，不碰导航行。
    pub(in crate::explorer) fn bump_navigation_rows(&mut self) {
        self.focus_area.navigation_rows.borrow_mut().clear();
    }
    /// 选择变化后按原生切换 Ribbon 页签（Win11 观感不渲染 Ribbon，但状态保持一致）。
    pub(in crate::explorer) fn sync_manage_ribbon(&mut self) {
        // 渲染时会把不可用的页签回退到第一页，但旧状态一直停在（例如）「图片工具」，
        // 于是离开图片目录后 `manage_ribbon_target` 的守卫不成立，选中 .exe 时
        // 「应用程序工具」再也不出现。先把回退值写回状态，后续判断才有正确起点。
        let effective = self.effective_ribbon_tab();
        if effective != self.ribbon_tab {
            self.ribbon_tab = effective;
            self.ribbon_hover = None;
            self.ribbon_pressed = None;
        }
        if self.core.is_network() {
            // 选择计算机时保留「查看」，不能被普通目录的「管理」页签抢走。
            self.ribbon_had_selection = false;
            return;
        }
        let selected = !self.core.selection.is_empty();
        let media = self.core.media_selection();
        if let Some(next) = manage_ribbon_target(
            self.ribbon_had_selection,
            selected,
            self.ribbon_tab,
            self.core.folder_kind(),
            media,
            self.core.selection_is_pictures(),
            self.core.selection_is_applications(),
        ) {
            self.ribbon_tab = next;
            self.ribbon_hover = None;
            self.ribbon_pressed = None;
        } else if let Some(next) = media_ribbon_target(self.ribbon_tab, media) {
            self.ribbon_tab = next;
            self.ribbon_hover = None;
            self.ribbon_pressed = None;
        }
        self.ribbon_had_selection = selected;
    }
    pub(in crate::explorer) fn listing_revision(&self) -> u64 {
        let mut revision = DefaultHasher::new();
        (self.revision, self.core.entries_epoch(), self.row_epoch, self.assets_epoch,
            self.group_slots_epoch, self.window_active, self.folder_sizes_epoch).hash(&mut revision);
        revision.finish()
    }
    /// 图标 / 缩略图 / 显示设置变化：行数据要重新生成，但外观不必重算。
    ///
    /// 这些输入不进 `AppCore::entries_epoch`（它们不是目录内容），所以单独记一个版本。
    pub(in crate::explorer) fn bump_assets(&mut self) {
        self.assets_epoch = self.assets_epoch.wrapping_add(1);
    }
    /// 重建分组布局：一段标题 + 段内条目（折叠的组只留标题）。
    ///
    /// **分组是主排序键**。原生选「按类型分组」后，列表先按类型成段，段内才按当前
    /// 排序方式排；早先按"排序结果里相邻同组"切段，只要排序键与分组键不同（按名称排 +
    /// 按类型分组）同一个类型就会被切成十几段，标题反复出现。
    ///
    /// 组内顺序保持 `visible_entries` 的结果（稳定排序，不重排），组与组的先后按
    /// 原生语义取组名升序、降序排序时整排倒过来。
    pub(in crate::explorer) fn refresh_group_slots(&mut self) {
        // 图库固定按月份分组（原生没有「分组依据」菜单），不受全局分组设置影响。
        let gallery = self.is_gallery();
        let group_by = if gallery {
            Some(SortKey::DateTaken)
        } else {
            self.core.group_by()
        };
        let Some(group_by) = group_by else {
            if self.group_slots_key.take().is_some() {
                self.group_slots = Arc::default();
                self.group_visible = Arc::default();
                self.group_slots_epoch = self.group_slots_epoch.wrapping_add(1);
            }
            return;
        };
        let show_ext = self.show_listing_extensions();
        let today = today_days();
        let entries_epoch = self.core.entries_epoch();
        let descending = self.core.sort_spec().direction == SortDirection::Descending;
        // 折叠态属于当前标签：先取一份快照，后面比较与排版都用它。
        let collapsed = self.collapsed_groups();
        if self.group_slots_key.as_ref().is_some_and(|key| {
            key.entries_epoch == entries_epoch
                && key.group_by == group_by
                && key.show_ext == show_ext
                && key.today == today
                && key.descending == descending
                && key.collapsed == collapsed
        }) {
            return;
        }
        let slots = if gallery {
            let labels: Vec<_> = self
                .core
                .visible_entries()
                .iter()
                .map(|entry| gallery_month_order(entry))
                .collect();
            gallery_group_layout(&labels, &collapsed)
        } else {
            let labels: Vec<_> = self.core.visible_entries().iter()
                .map(|entry| group_order(group_by, entry, show_ext, today))
                .collect();
            group_layout(&labels, descending, &collapsed)
        };
        self.group_visible = Arc::new(GroupVisible::from_slots(&slots, self.core.len()));
        self.group_slots = Arc::new(slots);
        self.group_slots_epoch = self.group_slots_epoch.wrapping_add(1);
        self.group_slots_key = Some(GroupSlotsKey {
            entries_epoch,
            group_by,
            show_ext,
            today,
            descending,
            collapsed: collapsed.clone(),
        });
        if !collapsed.is_empty() {
            let visible = &self.group_visible;
            // 折叠或目录变化后，删除、剪切和菜单不能作用于藏在组里的选择。
            self.core.selection.remap(|index| visible.visual_at(index).map(|_| index));
            self.row_hover = self.row_hover.filter(|index| visible.visual_at(*index).is_some());
            if self.rename.as_ref().is_some_and(|rename| visible.visual_at(rename.index).is_none()) {
                self.rename = None;
                self.rename_focus_timer = None;
            }
        }
    }
    /// 分组生效时的视觉行 → 条目下标。标题行返回 `None`。
    pub(in crate::explorer) fn entry_at(&self, visual: usize) -> Option<usize> {
        match self.group_slots.get(visual) {
            Some(GroupSlot::Entry(index)) => Some(*index),
            Some(GroupSlot::Header { .. }) => None,
            // 没有分组时恒等映射。
            None if !self.grouped_rows() => (visual < self.core.len()).then_some(visual),
            None => None,
        }
    }
    /// 条目下标 → 当前可见布局中的位置。折叠项需要先展开所在组。
    pub(in crate::explorer) fn visual_index_of_entry(&self, index: usize) -> Option<usize> {
        if self.grouped_rows() {
            self.group_visible.visual_at(index)
        } else {
            (index < self.core.len()).then_some(index)
        }
    }

    pub(in crate::explorer) fn row_projection(&self) -> RowProjection {
        RowProjection {
            data: self.row_data(),
            groups: Arc::clone(&self.group_slots),
            visuals: self.row_visual_state(),
            group_by: self.group_slots_key.as_ref().map(|key| key.group_by),
        }
    }
    /// 视觉行如果是分组标题，返回它的标签（点击折叠 / 展开用）。
    pub(in crate::explorer) fn group_header_at(&self, visual: usize) -> Option<String> {
        match self.group_slots.get(visual) {
            Some(GroupSlot::Header { label, .. }) => Some(label.clone()),
            _ => None,
        }
    }
    /// 折叠 / 展开一个组。折叠会改变视觉行与条目的对应关系，映射必须跟着重建。
    pub(in crate::explorer) fn toggle_group(&mut self, label: &str) {
        if let Some(tab) = self.core.tabs.active_mut() {
            if !tab.view.collapsed_groups.remove(label) {
                tab.view.collapsed_groups.insert(label.to_string());
            }
        }
        self.bump_rows();
    }

    /// 当前标签折叠起来的组。折叠状态存在标签的 `ViewState` 里，切标签不会串。
    pub(in crate::explorer) fn collapsed_groups(&self) -> HashSet<String> {
        self.core
            .tabs
            .active()
            .map(|tab| tab.view.collapsed_groups.clone())
            .unwrap_or_default()
    }

    /// 展开当前标签里指定的组；返回是否真的改动了。
    pub(in crate::explorer) fn expand_collapsed_group(&mut self, label: &str) -> bool {
        self.core
            .tabs
            .active_mut()
            .is_some_and(|tab| tab.view.collapsed_groups.remove(label))
    }

    /// 换目录或改分组方式后收起全部折叠态。
    pub(in crate::explorer) fn clear_collapsed_groups(&mut self) {
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.view.collapsed_groups.clear();
        }
    }
    /// 当前视图是否插了分组标题行（决定视觉行号要不要经过 `entry_at` 换算）。
    pub(in crate::explorer) fn grouped_rows(&self) -> bool {
        !self.group_slots.is_empty()
    }
    /// 按下空白时算一次框选排版参数。
    pub(in crate::explorer) fn marquee_geometry(&self) -> MarqueeGeometry {
        let tokens = self.theme.tokens;
        let layout = match self.listing_view_mode() {
            ViewMode::Content if self.search_results_cards() => RowLayout::Search,
            ViewMode::Content => RowLayout::Content,
            ViewMode::List => RowLayout::List,
            _ => RowLayout::Details,
        };
        let rows = if self.grouped_rows() {
            self.group_slots.len()
        } else {
            self.core.len()
        };
        let (pitch, band, band_offset) = match layout {
            RowLayout::Details => (tokens.row_pitch(), tokens.row_height, tokens.row_gap / 2.0),
            RowLayout::Search => (tokens.search_result_row_height, tokens.search_result_row_height, 0.0),
            RowLayout::List | RowLayout::Content => (
                tokens.list_row_height,
                tokens.list_row_height,
                0.0,
            ),
        };
        let (per_column, column_width, row_width) = match layout {
            RowLayout::Details => (1, 0.0, Some(self.fixed_columns_total())),
            RowLayout::Search => (1, 0.0, None),
            RowLayout::List | RowLayout::Content => {
                let per_column = list_rows_per_column(self.viewport_rows, &tokens).max(1);
                let columns = rows.div_ceil(per_column).max(1);
                let width = self.flow_list_column_width(layout, columns);
                (per_column, width, Some(width))
            }
        };
        MarqueeGeometry {
            layout,
            rows,
            per_column,
            row_width,
            column_width,
            pitch,
            band,
            band_offset,
            inset: tokens.list_inset,
        }
    }
    /// 用行回调采到的左上角反推滚动位移（视口坐标 = 内容坐标 + 位移）。
    ///
    /// 没采到样就返回 `None`：此时宁可先不选，也不能拿错的偏移去框一批无关的项。
    pub(in crate::explorer) fn marquee_shift(&self, geometry: MarqueeGeometry) -> Option<(f64, f64)> {
        Some(geometry.sampled_shift(
            self.marquee_tracker.sample.get()?,
            self.marquee.as_ref()?.list_origin,
            self.theme.tokens.family,
        ))
    }
    /// 框选矩形命中的条目下标（视觉行先经 `entry_at` 换算；标题行跳过）。
    pub(in crate::explorer) fn marquee_hits(
        &self,
        geometry: MarqueeGeometry,
        anchor: (f64, f64),
        current: (f64, f64),
        (shift_x, shift_y): (f64, f64),
    ) -> Vec<usize> {
        let left = anchor.0.min(current.0) - geometry.inset;
        let right = anchor.0.max(current.0) - geometry.inset;
        let top = anchor.1.min(current.1);
        let bottom = anchor.1.max(current.1);
        let mut hits = Vec::new();
        for visual in geometry.candidates(left - shift_x, top - shift_y, right - shift_x, bottom - shift_y) {
            let (row_left, row_top, row_right, row_bottom) = geometry.row_bounds(visual);
            // 把行从内容坐标搬到视口坐标；框选矩形本来就在视口坐标里。
            let (row_left, row_right) = (row_left + shift_x, row_right + shift_x);
            let (row_top, row_bottom) = (row_top + shift_y, row_bottom + shift_y);
            if right < row_left || left > row_right || bottom < row_top || top > row_bottom {
                continue;
            }
            if let Some(index) = self.entry_at(visual) {
                hits.push(index);
            }
        }
        hits
    }
    /// 结束框选并清掉共享采样。
    pub(in crate::explorer) fn end_marquee(&mut self) {
        self.marquee = None;
        self.marquee_timer = None;
        self.marquee_tracker.armed.set(false);
        self.marquee_tracker.sample.set(None);
        self.marquee_tracker.viewport.set(None);
    }
    /// 行数据（名称 / 日期 / 大小 / 图标等不变部分），按内容版本缓存。
    ///
    /// 悬停、选中、行内改名都不在 [`RowCacheKey`] 里：它们由 [`RowVisualState`]
    /// 在渲染时按行号现算，不再触发整目录的重新格式化。
    pub(in crate::explorer) fn row_data(&self) -> Arc<Vec<Row>> {
        let key = self.row_cache_key();
        {
            let cache = self.row_cache.borrow();
            if cache.key == Some(key) {
                return Arc::clone(&cache.rows);
            }
        }
        let rows = Arc::new(self.build_row_data(key));
        let mut cache = self.row_cache.borrow_mut();
        cache.key = Some(key);
        cache.rows = Arc::clone(&rows);
        rows
    }

    pub(in crate::explorer) fn row_cache_key(&self) -> RowCacheKey {
        RowCacheKey {
            entries: self.core.entries_epoch(),
            revision: self.revision,
            assets: self.assets_epoch,
            show_extensions: self.show_listing_extensions(),
            show_created: !self.search_results_cards() && self
                .visible_columns()
                .contains(&ColumnId::DateCreated),
            show_accessed: !self.search_results_cards() && self
                .visible_columns()
                .contains(&ColumnId::DateAccessed),
            show_attributes: !self.search_results_cards() && self
                .visible_columns()
                .contains(&ColumnId::Attributes),
            show_path: self.path_column_width().is_some(),
            compact_sizes: self.listing_view_mode() == ViewMode::Details,
            auto_size_units: self.core.settings.auto_size_units,
            folder_sizes: self.folder_sizes_epoch,
        }
    }

    /// 搜索结果的完整文件名包括扩展名，用户才能看到哪些扩展名命中了搜索词。
    pub(in crate::explorer) fn show_listing_extensions(&self) -> bool {
        self.search_results_cards() || self.core.settings.show_known_extensions
    }
    /// 重新格式化每一行的不变部分。只在 [`Self::row_data`] 的键失效时调用。
    pub(in crate::explorer) fn build_row_data(&self, key: RowCacheKey) -> Vec<Row> {
        self.core
            .visible_entries()
            .iter()
            .map(|entry| {
                let mut row = listing_row(entry, key, &self.icons);
                // 「计算文件夹大小」的结果只覆盖目录行的「大小」文本；枚举来的目录
                // 大小字段本身是 0，不能改它，否则状态栏的选中统计会跟着变。
                if entry.is_dir {
                    if let Some(bytes) = entry
                        .id
                        .as_path()
                        .and_then(|path| self.folder_sizes.get(path))
                    {
                        row.size = if key.compact_sizes {
                            format::size_column(*bytes, false, key.auto_size_units)
                        } else {
                            format::size(*bytes, false)
                        }
                        .into();
                    }
                }
                row
            })
            .collect()
    }
    /// 本帧的行外观快照。只克隆选择集与剪贴板（体量是"已选 / 已剪切项数"，不是目录长度）。
    pub(in crate::explorer) fn row_visual_state(&self) -> RowVisualState {
        RowVisualState::new(
            self.core.selection.clone(),
            self.row_hover,
            self.rename
                .as_ref()
                .map(|rename| (rename.index, rename.item.clone())),
            self.core.clipboard.clone(),
            self.drop_hover.clone(),
        )
    }
}

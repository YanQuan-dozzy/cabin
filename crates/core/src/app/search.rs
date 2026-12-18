use super::*;

impl AppCore {
    /// 搜索结果快照：默认**保持传入顺序**（相关性）。
    ///
    /// 与 [`Self::apply_snapshot`] 的差别是有意的：目录快照要过"隐藏 / 系统项"过滤并按排序列
    /// 重排；搜索结果已经由搜索层按相关度和显示设置筛过一遍。但用户在搜索里点过列头之后
    /// （`search_sorted`）就按排序列走——原生也允许对搜索结果排序。
    ///
    /// 收 `Arc<Entry>`：增量搜索的快照共享命中项，后台不需要复制每个条目。
    pub fn apply_search_results(&mut self, entries: Vec<Arc<Entry>>) {
        // 结果集换了，旧的选中下标指向完全不同的项。
        self.selection.clear();
        self.replace_search_results(Arc::new(entries));
    }

    /// 更新同一搜索中的命中，复用后台快照并按条目身份保留当前选择。
    pub fn refresh_search_results(&mut self, entries: impl Into<Arc<Vec<Arc<Entry>>>>) {
        self.replace_search_results(entries.into());
    }

    pub(super) fn replace_search_results(&mut self, entries: Arc<Vec<Arc<Entry>>>) {
        let previous_visible = Arc::clone(&self.entries);
        let previous_all = Arc::clone(&self.all_entries);
        // 结果按列排序或带列筛选时，旧实现每来一份快照就整表复制、筛选、重排
        // （O(N log N)）。后台发布的快照是旧快照的超序列（新命中归并进来），所以这里
        // 只挑出新增条目、按当前筛选筛一遍，再与已经排好序的旧可见列表线性归并。
        let can_extend = self.searching
            && !self.search_view_patched
            && !previous_all.is_empty()
            && (self.filter.is_some() || self.search_sorted);
        self.all_entries = entries;
        self.searching = true;
        if !(can_extend && self.extend_search_view(&previous_all, &previous_visible)) {
            self.apply_search_view();
        }
        self.search_view_patched = false;
        if let Some(tab) = self.tabs.active_mut() {
            tab.status = TabStatus::Loaded {
                count: self.entries.len(),
            };
        }
    }

    /// 把新快照里新增的命中并入当前已筛选 / 已排序的可见列表。
    ///
    /// 前提：`previous_all` 的条目按顺序出现在 `self.all_entries` 里（同一批 `Arc`）。
    /// 不满足（换了查询、属性回填改写过条目）时返回 `false`，由调用方完整重建。
    /// 旧命中只按 `Arc` 指针比对，不再重复跑列筛选；只有新增命中需要筛选与排序。
    pub(super) fn extend_search_view(
        &mut self,
        previous_all: &[Arc<Entry>],
        previous_visible: &Arc<Vec<Arc<Entry>>>,
    ) -> bool {
        if !self.search_sorted {
            // 相关性顺序：直接沿新快照走一遍。旧命中靠指针认（顺带确认它上次是否可见），
            // 新命中只有它要过列筛选；顺序天然与完整重建一致。
            let filter = self.filter.as_deref();
            let mut merged = Vec::with_capacity(previous_visible.len());
            let mut old = previous_all.iter();
            let mut next_old = old.next();
            let mut visible = previous_visible.iter();
            let mut next_visible = visible.next();
            let mut changed = false;
            for entry in self.all_entries.iter() {
                if next_old.is_some_and(|expected| Arc::ptr_eq(expected, entry)) {
                    next_old = old.next();
                    if next_visible.is_some_and(|shown| Arc::ptr_eq(shown, entry)) {
                        next_visible = visible.next();
                        merged.push(Arc::clone(entry));
                    }
                    continue;
                }
                if filter.is_none_or(|filter| filter.matches(entry.as_ref())) {
                    merged.push(Arc::clone(entry));
                    changed = true;
                }
            }
            if next_old.is_some() || next_visible.is_some() {
                return false;
            }
            if !changed {
                // 新命中全被筛掉：可见列表与选区原样保留，不触发重绘。
                return true;
            }
            self.entries = Arc::new(merged);
            self.entries_epoch = self.entries_epoch.wrapping_add(1);
            self.restore_selection(previous_visible);
            return true;
        }
        let mut added = Vec::new();
        let mut old = previous_all.iter();
        let mut next_old = old.next();
        for entry in self.all_entries.iter() {
            if next_old.is_some_and(|expected| Arc::ptr_eq(expected, entry)) {
                next_old = old.next();
                continue;
            }
            added.push(Arc::clone(entry));
        }
        if next_old.is_some() {
            return false;
        }
        if added.is_empty() {
            return true;
        }
        if let Some(filter) = &self.filter {
            added.retain(|entry| filter.matches(entry.as_ref()));
        }
        if added.is_empty() {
            return true;
        }
        let spec = self.sort_spec();
        added.sort_by(|a, b| compare_entries(a, b, &spec, self.names.as_ref()));
        let mut merged = Vec::with_capacity(previous_visible.len() + added.len());
        let mut left = previous_visible.iter().peekable();
        let mut right = added.into_iter().peekable();
        loop {
            match (left.peek(), right.peek()) {
                (Some(old_entry), Some(new_entry)) => {
                    // 相等时先取已有项：与稳定排序 / 增量归并的既有顺序一致。
                    if compare_entries(new_entry, old_entry, &spec, self.names.as_ref()).is_lt() {
                        merged.push(right.next().expect("已检查 Some"));
                    } else {
                        merged.push(Arc::clone(old_entry));
                        left.next();
                    }
                }
                (Some(_), None) => {
                    merged.extend(left.map(Arc::clone));
                    break;
                }
                (None, Some(_)) => {
                    merged.extend(right);
                    break;
                }
                (None, None) => break,
            }
        }
        self.entries = Arc::new(merged);
        self.entries_epoch = self.entries_epoch.wrapping_add(1);
        self.restore_selection(previous_visible);
        true
    }

    /// 开始一轮全新搜索：清空旧结果并回到相关性顺序。
    ///
    /// 不能只调 `apply_search_results(Vec::new())`：那样上一轮"按大小排"的选择会留下来，
    /// 新查询的第一批结果就直接按大小排，用户会以为搜索坏了。
    pub fn begin_search(&mut self) {
        self.search_sorted = false;
        self.search_view_patched = false;
        self.all_entries = Arc::default();
        self.entries = Arc::default();
        self.entries_epoch = self.entries_epoch.wrapping_add(1);
        self.selection.clear();
        self.searching = true;
    }

    /// 搜索结果当前是否按列排序（而不是相关性）。UI 决定要不要在结束时补一次相关性排序。
    pub fn search_sort_enabled(&self) -> bool {
        self.searching && self.search_sorted
    }

    /// 搜索结果回到相关性顺序（搜索范围菜单里的「按相关性排序」）。
    ///
    /// 返回是否真的改了顺序：不在搜索态、或本来就是相关性时什么也不做，
    /// 调用方据此决定要不要重绘 / 提示。
    pub fn restore_relevance(&mut self) -> bool {
        if !self.search_sort_enabled() {
            return false;
        }
        self.search_sorted = false;
        self.apply_search_view();
        true
    }

    /// 重建搜索结果视图：先过列筛选，按需排序。
    pub(super) fn apply_search_view(&mut self) {
        let previous = (!self.selection.is_empty()).then(|| Arc::clone(&self.entries));
        self.entries = if self.filter.is_none() && !self.search_sorted {
            // 按相关性显示时，后台快照就是列表顺序，避免在 UI 线程复制全部命中。
            Arc::clone(&self.all_entries)
        } else {
            let mut visible: Vec<_> = self
                .all_entries
                .iter()
                .filter(|entry| {
                    self.filter
                        .as_ref()
                        .is_none_or(|filter| filter.matches(entry.as_ref()))
                })
                .cloned()
                .collect();
            if self.search_sorted {
                let spec = self.sort_spec();
                sort_entries(&mut visible, &spec, self.names.as_ref());
            }
            Arc::new(visible)
        };
        self.entries_epoch = self.entries_epoch.wrapping_add(1);
        if let Some(previous) = previous {
            self.restore_selection(&previous);
        }
    }

    /// 进入 / 退出搜索态。退出时不清列表——调用方随后会重新加载目录。
    pub fn set_searching(&mut self, searching: bool) {
        self.searching = searching;
        if !searching {
            self.search_sorted = false;
            self.search_view_patched = false;
        }
    }

    pub fn is_searching(&self) -> bool {
        self.searching
    }

    /// 过滤或排序条件变化后重算可见项。不重扫目录。
    pub fn refilter(&mut self) {
        // 搜索态：默认顺序是相关性，不能拿排序列重排；但用户点过列头之后
        // （`search_sorted`）就按列排，列筛选也始终生效。
        if self.searching {
            self.apply_search_view();
            return;
        }
        let mut visible: Vec<Arc<Entry>> = self
            .all_entries
            .iter()
            .filter(|entry| self.settings.is_entry_visible(entry.attrs))
            .filter(|entry| {
                self.filter
                    .as_ref()
                    .is_none_or(|filter| filter.matches(entry.as_ref()))
            })
            .cloned()
            .collect();

        let spec = self.sort_spec();
        let names: &dyn NameOrder = if self.is_network() {
            &crate::sort::NetworkNameOrder
        } else {
            self.names.as_ref()
        };
        sort_entries(&mut visible, &spec, names);

        // 排序与「显示隐藏 / 系统文件」都会改变下标，而项数可能一个不差：
        // 只 `clamp_to` 会让高亮落到另一个文件上，紧接着的删除 / 剪切 / 改名就作用错项。
        // 与 `apply_snapshot` 同构——先留住旧可见列表，重建后按条目身份找回。
        let previous = (!self.selection.is_empty()).then(|| Arc::clone(&self.entries));
        self.entries = Arc::new(visible);
        self.entries_epoch = self.entries_epoch.wrapping_add(1);
        match previous {
            Some(previous) => {
                self.restore_selection(&previous);
            }
            // 没有选中项时仍要处理焦点 / 锚点（Ctrl+空格可以把它们留在空选择上），
            // 否则命令上下文会指到一个已经不存在的行。
            None => {
                self.selection.clamp_to(self.entries.len());
            }
        }
    }
}

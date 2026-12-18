use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn bump_revision(&mut self) -> u64 {
        self.revision += 1;
        // 虚拟根与服务器可在同一标签往返，不能沿用上一页的 16px 或 48px 图标。
        let px = self.theme.tokens.icon_px(self.listing_view_mode());
        if self.icon_px != px {
            self.icon_px = px;
            self.icons.clear();
        }
        self.watch_refresh = WatchRefresh::default();
        self.loading = true;
        self.cancel_directory_load();
        self.directory_cancel = CancelToken::new();
        self.error = None;
        // 取消已经过期的取图批次，下一目录不用等它们再跑几十次 Shell 往返。
        self.cancel_listing_assets();
        self.bump_assets();
        self.row_hover = None;
        self.item_info_tip.clear();
        // 上一位置的父级 / 解析路径不再适用；虚拟位置加载完成后会重新写入。
        self.virtual_parent = None;
        self.virtual_address = None;
        self.virtual_crumbs.clear();
        // 框选锚在一个已经消失的目录快照上，换目录必须收掉。
        self.end_marquee();
        self.drag.clear();
        // 列头拖动排序属于旧列表的列布局，换目录时一并收掉。
        self.column_reorder = None;
        // 换了目录，正在改名的行已经不存在，编辑态必须收掉。
        self.rename = None;
        // 折叠态由标签视图管理：换目录时 `Tab::navigate` 已清空；
        // 同目录刷新（F5 / 监听重扫）保留折叠，与原生一致。
        // 上一目录的预览图立刻作废：换目录后选中的是另一批项。
        self.clear_details_icon();
        self.revision
    }
    pub(in crate::explorer) fn start_load(&mut self, path: PathBuf, revision: u64, context: &ComponentContext<Self>) {
        self.begin_listing_load(&EntryId::from(path.as_path()));
        // 目录内容会变：上次「计算文件夹大小」写回的覆盖值不能带进新列表。
        self.clear_folder_sizes();
        let shell = self.shell.clone();
        let cancel = self.directory_cancel.clone();
        // 先起监听再枚举：枚举与监听之间的变化只能靠监听补回来（代价是可能多刷一次）。
        // 已知不支持变更通知的目录直接跳过安装，只保留浏览与手动刷新。
        let watch_disabled = self.watch_unavailable.as_deref() == Some(path.as_path());
        if !watch_disabled {
            // 记住的只是某一个目录；换到别的目录照常重试。
            self.watch_unavailable = None;
        }
        self.watch = if watch_disabled {
            None
        } else {
            start_watch(&path, revision, context.completion())
        };
        // cache-first：先把上次落盘的列表垫出来；枚举完成后再用新结果整份替换。
        let cache = self.listing_cache.clone();
        if let Some(cache) = cache.clone() {
            let snapshot_path = path.clone();
            context.spawn_background(move |_| Msg::CachedListing {
                revision,
                location: snapshot_path.clone(),
                entries: cache.read(&snapshot_path),
            });
        }
        self.directory_load = Some(context.spawn_background(move |_| {
            let message = load_directory(path, shell.as_ref(), revision, &cancel);
            if let Msg::Loaded {
                location,
                entries,
                error: None,
                ..
            } = &message
            {
                if let Some(cache) = &cache {
                    cache.write(location, entries);
                }
            }
            message
        }));
    }

    /// 快照回来：只在枚举尚未落地、当前仍停在这个目录时垫出内容。
    ///
    /// 旧快照可能包含已经被删掉的文件，但紧随其后的枚举会整份替换；打开 / 属性等操作
    /// 失败时按正常错误处理，不会误改磁盘。
    pub(super) fn accept_cached_listing(&mut self, revision: u64, location: PathBuf, entries: Option<Vec<Entry>>) {
        let Some(entries) = entries else {
            return;
        };
        if revision != self.revision
            || !self.loading
            || self.displayed_location.is_some()
            || self.core.is_searching()
        {
            return;
        }
        let active = self.core.tabs.active().map(|tab| tab.location.clone());
        if active.as_ref() != Some(&EntryId::from_path(Arc::from(location.as_path()))) {
            return;
        }
        self.core.apply_snapshot(entries);
        self.bump_rows();
    }

    pub(in crate::explorer) fn cancel_directory_load(&mut self) {
        self.directory_cancel.cancel();
        if let Some(task) = self.directory_load.take() {
            task.cancel();
        }
    }

    pub(super) fn begin_listing_load(&mut self, target: &EntryId) {
        let keep_entries = self.displayed_location.as_ref() == Some(target);
        if !keep_entries {
            self.displayed_location = None;
        }
        self.core.begin_directory_load(keep_entries);
    }

    pub(in crate::explorer) fn go_back(&mut self, context: &ComponentContext<Self>) {
        // 先把当前视口与选区记进标签，`Tab::go_back` 才能把它们挂到这条历史记录上。
        self.remember_departure_state();
        let Some(location) = self
            .core
            .tabs
            .active_mut()
            .and_then(|tab| tab.go_back())
            .cloned()
        else {
            return;
        };
        self.restore_history_location(location, context);
    }

    pub(super) fn restore_history_location(&mut self, location: EntryId, context: &ComponentContext<Self>) {
        if !self.replay_search(&location, false, context) {
            // 历史记录带回的目录选区不能应用到搜索结果。
            let remembered = self.core.remembered_selection();
            self.load_location(location, false, context);
            self.pending_selection = (!remembered.is_empty()).then_some(remembered);
        }
        self.schedule_persist_session(context);
    }

    pub(in crate::explorer) fn go_forward(&mut self, context: &ComponentContext<Self>) {
        self.remember_departure_state();
        let Some(location) = self
            .core
            .tabs
            .active_mut()
            .and_then(|tab| tab.go_forward())
            .cloned()
        else {
            return;
        };
        self.restore_history_location(location, context);
    }

    /// 后退 / 前进下拉里跨步跳转。越过的历史项由 `NavigationHistory` 转进另一侧栈，
    /// 与原生一样：从后退菜单直接跳到更早的目录后，前进按钮能逐项走回来。
    pub(in crate::explorer) fn jump_history(
        &mut self,
        forward: bool,
        steps: usize,
        context: &ComponentContext<Self>,
    ) {
        self.remember_departure_state();
        let Some(location) = self
            .core
            .tabs
            .active_mut()
            .and_then(|tab| {
                if forward {
                    tab.go_forward_to(steps)
                } else {
                    tab.go_back_to(steps)
                }
            })
            .cloned()
        else {
            return;
        };
        self.restore_history_location(location, context);
    }

    pub(in crate::explorer) fn current_path(&self) -> Option<PathBuf> {
        self.core
            .tabs
            .active()
            .and_then(|tab| tab.location.as_path().map(Path::to_path_buf))
    }
}

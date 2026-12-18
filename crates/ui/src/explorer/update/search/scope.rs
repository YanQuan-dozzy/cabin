use super::*;

impl ExplorerView {
    /// 弹出搜索范围与结果选项菜单。
    pub(in crate::explorer) fn show_search_scope_menu(&mut self, context: &ComponentContext<Self>) {
        let (all_drives, show_folders, refine, can_refine) = match self.search.as_ref() {
            Some(state) => (
                state.scope == SearchScope::AllDrives,
                state.show_folders,
                state.refine,
                !state.hits.is_empty() || !state.base_hits.is_empty(),
            ),
            None => (self.default_search_scope() == SearchScope::AllDrives, false, false, false),
        };
        let sorted = self.core.search_sort_enabled();
        if self.uses_overlay_menus() {
            let rows = vec![
                MenuRow::item("当前文件夹", MenuCommand::SearchScope(SearchScope::CurrentFolder))
                    .radio(!all_drives),
                MenuRow::item("所有磁盘", MenuCommand::SearchScope(SearchScope::AllDrives))
                    .radio(all_drives),
                MenuRow::separator(),
                MenuRow::item("显示文件夹", MenuCommand::SearchFolders).checked(show_folders),
                MenuRow::item("在结果中搜索", MenuCommand::SearchRefine)
                    .checked(refine)
                    .enabled(can_refine),
                MenuRow::item("按相关性排序", MenuCommand::SearchRelevance).enabled(sorted),
            ];
            self.open_context_menu_here(rows);
            return;
        }
        match search_menu(self.hwnd, all_drives, show_folders, refine, can_refine, sorted) {
            Ok(Some(SearchMenuChoice::CurrentFolder)) => {
                self.choose_search_scope(SearchScope::CurrentFolder, context);
            }
            Ok(Some(SearchMenuChoice::AllDrives)) => {
                self.choose_search_scope(SearchScope::AllDrives, context);
            }
            Ok(Some(SearchMenuChoice::ToggleFolders)) => self.toggle_search_folders(context),
            Ok(Some(SearchMenuChoice::ToggleRefine)) => self.set_search_refine(!refine, context),
            Ok(Some(SearchMenuChoice::RestoreRelevance)) => self.restore_search_relevance(),
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开搜索范围菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }

    pub(super) fn toggle_search_folders(&mut self, context: &ComponentContext<Self>) {
        let state = self.search_state_mut();
        state.show_folders = !state.show_folders;
        self.restart_scoped_search(context);
    }

    pub(super) fn toggle_search_contents(&mut self, context: &ComponentContext<Self>) {
        let Some(state) = self.search.as_mut() else { return };
        let Some(draft) = content_toggle(&state.draft) else { return };
        state.draft = draft;
        state.refine = false;
        self.run_search(context);
    }

    pub(super) fn restore_search_relevance(&mut self) {
        if self.core.restore_relevance() {
            self.bump_rows();
            self.notice = Some(tr("已恢复按相关性排序").to_string());
        }
    }

    pub(super) fn search_in(&mut self, path: PathBuf, context: &ComponentContext<Self>) {
        let state = self.search_state_mut();
        state.root_override = Some(path);
        state.scope = SearchScope::CurrentFolder;
        self.restart_scoped_search(context);
    }

    /// 只记录实际发出的表达式，输入去抖期间仍指向列表对应的上一轮。
    pub(super) fn record_search(&mut self, context: &ComponentContext<Self>) {
        let Some(state) = self.search.as_ref().filter(|state| !state.active_query.is_empty()) else {
            return;
        };
        let saved = SavedSearch {
            query: state.active_query.clone(),
            scope: state.scope,
            root: if state.scope == SearchScope::AllDrives { None } else { self.search_root() },
            show_folders: state.show_folders,
        };
        if let Some(tab) = self.core.tabs.active_mut() {
            if tab.search() == Some(&saved) {
                return;
            }
            tab.record_search(saved);
            if self.core.settings.restore_searches {
                self.schedule_persist_session(context);
            }
        }
    }

    pub(super) fn dismiss_search_record(&mut self, context: &ComponentContext<Self>) {
        if let Some(tab) = self.core.tabs.active_mut().filter(|tab| tab.search().is_some()) {
            tab.dismiss_search();
            if self.core.settings.restore_searches {
                self.schedule_persist_session(context);
            }
        }
    }

    pub(super) fn save_current_search(&self, context: &ComponentContext<Self>) {
        let Some(saved) = self.core.tabs.active().and_then(|tab| tab.search()).cloned() else {
            return;
        };
        context.spawn_background(move |_| {
            let result = search_history::save_search(saved)
                .map(|()| search_history::saved_searches())
                .map_err(|error| error.to_string());
            Msg::SearchSaved(result)
        });
    }
    /// 选一个搜索范围。空输入时只记住范围，不开一轮空搜索——遍历整机是重活。
    pub(in crate::explorer) fn choose_search_scope(
        &mut self,
        scope: SearchScope,
        context: &ComponentContext<Self>,
    ) {
        let state = self.search_state_mut();
        if state.scope == scope {
            return;
        }
        state.scope = scope;
        self.restart_scoped_search(context);
    }

    pub(super) fn restart_scoped_search(&mut self, context: &ComponentContext<Self>) {
        let Some(state) = self.search.as_mut() else {
            return;
        };
        // 旧基线可能缺少新范围或新类型的结果，重新遍历才能补全。
        state.cancel.cancel();
        state.running = false;
        self.search_token += 1;
        state.refine = false;
        state.base_hits = Arc::default();
        state.base_query.clear();
        if state.filters.query_text(&state.draft).trim().is_empty() && !self.core.is_searching() {
            let types = if state.show_folders { tr("文件和文件夹") } else { tr("仅文件") };
            self.notice = Some(tr_args(
                "{scope} · {types}，输入关键词开始",
                &[("scope", state.scope.label()), ("types", types)],
            ));
        } else {
            self.run_search(context);
        }
    }
    /// 打开 / 关闭「在结果中搜索」。
    ///
    /// 打开时以已有命中为基线；关闭时如果草稿没变就恢复基线。
    pub(in crate::explorer) fn set_search_refine(
        &mut self,
        on: bool,
        context: &ComponentContext<Self>,
    ) {
        let Some(state) = self.search.as_mut() else {
            self.notice = Some(tr("先在搜索框里输入关键词，再选择「在结果中搜索」").to_string());
            return;
        };
        if state.refine == on {
            return;
        }
        if !on {
            state.refine = false;
            if state.filters.query_text(&state.draft).trim() != state.base_query.trim() {
                // 草稿在 refine 期间改过，按当前输入重新遍历。
                self.run_search(context);
                return;
            }
            state.cancel.cancel();
            state.running = false;
            self.search_token += 1;
            self.search_timer = None;
            state.active_query.clone_from(&state.base_query);
            let hits = Arc::clone(&state.base_hits);
            let count = hits.len();
            self.record_search(context);
            self.publish_search_results(hits, true, context);
            self.notice = Some(tr_args("已退出「在结果中搜索」：{count} 个结果", &[("count", &count.to_string())]));
            return;
        }
        if state.base_hits.is_empty() && state.hits.is_empty() {
            self.notice = Some(tr("还没有搜索结果，无法「在结果中搜索」").to_string());
            return;
        }
        // 遍历还没结束时，也可以选择用已显示的结果作为基线。
        if state.base_hits.is_empty() {
            state.base_hits = Arc::clone(&state.hits);
            state.base_query.clone_from(&state.active_query);
        }
        state.refine = true;
        if content_clause(&state.draft).is_ok_and(|clause| clause.is_some()) {
            self.notice = Some(tr("输入文件名或属性筛选，在当前内容搜索结果中查找").to_string());
            return;
        }
        self.run_search(context);
    }
    /// 在后台对基线重新打分，保留列表响应。
    pub(super) fn refine_search(&mut self, query: Option<Query>, replay: String, context: &ComponentContext<Self>) {
        let Some(state) = self.search.as_mut() else {
            return;
        };
        state.cancel.cancel();
        let cancel = CancelToken::new();
        state.cancel = cancel.clone();
        state.running = true;
        let base = Arc::clone(&state.base_hits);
        // 跨标签和历史重放没有基线命中，须保存合并后的完整条件。
        state.active_query.clone_from(&replay);
        self.record_search(context);
        self.search_token += 1;
        let token = self.search_token;
        self.notice = Some(tr("正在结果中搜索…").to_string());
        context.spawn_background(move |_| {
            let mut scanned = 0;
            let hits: Vec<_> = base
                .iter()
                .take_while(|_| !cancel.is_cancelled())
                .filter_map(|entry| {
                    scanned += 1;
                    query.as_ref().map_or(Some(0), |query| cabin_search::score_entry(query, entry))
                        .map(|score| (score, Arc::clone(entry)))
                })
                .collect();
            let stats = SearchStats {
                scanned,
                matched: hits.len(),
                cancelled: cancel.is_cancelled(),
            };
            let hits = if stats.cancelled {
                Arc::default()
            } else {
                search_history::remember_recent(&replay);
                if query.is_some() { sorted_entries(hits) } else { base }
            };
            Msg::SearchDone {
                token,
                hits,
                finish: SearchFinish::Walk(Some(stats)),
            }
        });
    }
    /// 退出搜索：取消在途轮次、清状态，并重新加载当前目录。
    pub(in crate::explorer) fn exit_search(&mut self, context: &ComponentContext<Self>) {
        let was_searching = self.core.is_searching();
        self.dismiss_search_record(context);
        if self.search.is_some() {
            self.notice = None;
        }
        self.clear_search_state();
        if was_searching {
            self.restore_browse_column_filters();
            let remembered = self.core.remembered_selection();
            self.pending_selection = (!remembered.is_empty()).then_some(remembered);
            self.reload(context);
        }
    }
    /// 只清搜索态，不重新加载目录——导航 / 切标签的调用方自己会加载。
    pub(in crate::explorer) fn clear_search_state(&mut self) {
        if let Some(state) = self.search.take() {
            state.cancel.cancel();
            // 搜索结果的折叠态不属于之后的目录列表，离开搜索时一起丢掉。
            self.clear_collapsed_groups();
            if self.ribbon_tab == RibbonTab::Search {
                self.ribbon_tab = state.previous_ribbon_tab.unwrap_or(RibbonTab::Home);
                self.ribbon_hover = None;
                self.ribbon_pressed = None;
            }
        }
        self.search_token += 1;
        self.search_timer = None;
        self.search_focus_timer = None;
        self.core.set_searching(false);
        self.icon_px = self.theme.tokens.icon_px(self.listing_view_mode());
    }

    pub(super) fn active_search_snapshot(&self) -> Option<SuspendedSearch> {
        let (state, resume) = self.search.as_ref()?.suspended_copy(self.search_timer.is_some());
        Some(SuspendedSearch {
            state,
            scroll_position: self.search_scroll_position(),
            showing_results: self.core.is_searching(),
            resume,
            sorted: self.core.search_sort_enabled(),
            columns: self.core.settings.columns,
            column_filters: if self.core.is_searching() { self.column_filters.clone() } else { ColumnFilters::default() },
            group_by: self.core.settings.group_by,
            notice: self.notice.clone(),
            selection: self.core.selected_ids(),
            virtual_parent: self.virtual_parent.clone(),
            virtual_address: self.virtual_address.clone(),
            virtual_crumbs: self.virtual_crumbs.clone(),
        })
    }

    pub(in crate::explorer) fn suspend_tab_search(&mut self) {
        self.remember_listing_scroll();
        if let (Some(id), Some(snapshot)) = (self.core.tabs.active_id(), self.active_search_snapshot()) {
            self.tab_searches.insert(id, snapshot);
            self.clear_search_state();
        }
    }

    pub(in crate::explorer) fn detached_tab_search(&self, id: &TabId) -> Option<DetachedSearch> {
        let mut snapshot = if self.core.tabs.active_id().as_ref() == Some(id) {
            self.active_search_snapshot()
        } else {
            self.tab_searches.get(id).cloned()
        }?;
        snapshot.state.cancel = CancelToken::new();
        Some(DetachedSearch(Arc::new(snapshot)))
    }

    pub(in crate::explorer) fn prune_tab_searches(&mut self) {
        self.tab_searches.retain(|id, _| self.core.tabs.get(id).is_some());
        // 命令行待选文件跟着标签走：标签关掉了，它那份选区也不再有意义。
        self.launch_reveal.retain(|(id, _)| self.core.tabs.get(id).is_some());
    }

    /// 切回挂起的标签优先用内存快照。历史、复制、撤销关闭和启动只有查询，重新取结果。
    pub(in crate::explorer) fn replay_search(
        &mut self,
        location: &EntryId,
        preserve_tab_view: bool,
        context: &ComponentContext<Self>,
    ) -> bool {
        let Some(saved) = self.core.tabs.active().and_then(|tab| tab.search()).cloned() else {
            return false;
        };
        self.clear_search_state();
        self.cancel_gallery_scan();
        self.leave_recycle_bin_columns();
        self.watch = None;
        self.reveal_nav = false;
        self.pending_selection = None;
        self.bump_revision();
        // 前进 / 后退和撤销关闭会直接改变活动位置，清掉来源列表和它的目录类型。
        self.core.clear_tab_listing();
        if let Some(path) = location.as_path() {
            self.apply_folder_view(path, preserve_tab_view);
        }
        self.search = Some(SearchState::from_saved(saved));
        self.run_search(context);
        if !self.core.is_searching() {
            // 手改会话里的无效表达式不能留下空白页或在每次启动时反复尝试。
            self.dismiss_search_record(context);
            self.clear_search_state();
            return false;
        }
        true
    }

    pub(in crate::explorer) fn restore_tab_search(
        &mut self,
        location: &EntryId,
        context: &ComponentContext<Self>,
    ) -> bool {
        let Some(snapshot) = self.core.tabs.active_id().and_then(|id| self.tab_searches.remove(&id)) else {
            return self.replay_search(location, true, context);
        };
        if self.search.is_some() {
            self.clear_search_state();
        }
        if snapshot.showing_results {
            // 留在搜索页，无需为底层目录启动一次会马上被取消的枚举。
            self.watch = None;
            self.reveal_nav = false;
            self.pending_selection = None;
            self.core.settings.columns = snapshot.columns;
            self.core.settings.group_by = snapshot.group_by;
            self.bump_revision();
            self.virtual_parent = snapshot.virtual_parent;
            self.virtual_address = snapshot.virtual_address;
            self.virtual_crumbs = snapshot.virtual_crumbs;
        } else {
            self.load_tab_location(location.clone(), context);
            let remembered = self.core.remembered_selection();
            self.pending_selection = (!remembered.is_empty()).then_some(remembered);
        }
        self.search = Some(snapshot.state);
        self.notice = snapshot.notice;
        if snapshot.showing_results {
            self.open_search_ribbon();
            self.begin_search_results();
            self.install_column_filters(snapshot.column_filters);
            self.prune_hidden_column_filters();
            if let Some(state) = &self.search {
                self.core.refresh_search_results(Arc::clone(&state.hits));
            }
            if snapshot.sorted {
                self.core.set_sort(self.core.sort_spec());
            }
            if !snapshot.selection.is_empty() {
                let ids: HashSet<_> = snapshot.selection.iter().collect();
                let selected: Vec<_> = self.core.visible_entries().iter().enumerate()
                    .filter_map(|(index, entry)| ids.contains(&entry.id).then_some(index))
                    .collect();
                self.core.selection.select_many(selected, false);
            }
            self.bump_rows();
        }
        let rerun = snapshot.resume || self.search_preferences_changed();
        let same_query = self.search.as_ref().is_some_and(repeats_displayed_query);
        if rerun {
            self.refresh_search(context);
        }
        if snapshot.showing_results && (!rerun || same_query) && self.core.is_searching() {
            self.restore_search_scroll(snapshot.scroll_position);
        }
        if self.core.is_searching() {
            self.reload_icons(context);
        }
        true
    }

    /// 渲染提交后再把焦点交给搜索框（`Ctrl+F`）。0.108 的元素引用在发布前入队会失败。
    pub(in crate::explorer) fn focus_search_editor(
        &mut self,
        attempt: u8,
        context: &ComponentContext<Self>,
    ) {
        const MAX_ATTEMPTS: u8 = 10;
        if self.search_editor.request_focus() {
            self.search_focus_timer = None;
        } else if attempt < MAX_ATTEMPTS {
            self.search_focus_timer = Some(context.set_timeout(
                std::time::Duration::from_millis(10),
                Msg::FocusSearchEditor {
                    attempt: attempt + 1,
                },
            ));
        } else {
            // 拿不到焦点不是错误：用户点一下搜索框即可。
            tracing::debug!("搜索框未能在重试上限内获得焦点");
            self.search_focus_timer = None;
        }
    }
}

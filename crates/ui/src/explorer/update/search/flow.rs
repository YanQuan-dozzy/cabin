use super::*;

impl ExplorerView {
    /// 搜索框输入变化：同步草稿，并在去抖窗口之后开一轮搜索。
    pub(in crate::explorer) fn on_search_draft(
        &mut self,
        text: String,
        context: &ComponentContext<Self>,
    ) {
        if text.trim().is_empty() {
            // 忽略受控输入框初次发布的空文本。
            if self.search.as_ref().is_none_or(|state| state.draft.is_empty()) {
                return;
            }
            // 清空输入 = 退出搜索。
            self.exit_search(context);
            return;
        }
        let state = self.search_state_mut();
        // 程序把草稿写回 TextBox 时也可能触发 TextChanged，不能因此重置去抖。
        if state.draft == text {
            return;
        }
        state.draft = text;
        // 输入一变就停止旧轮次，去抖期间也不能贴回旧结果。
        state.cancel.cancel();
        state.running = false;
        self.search_token += 1;
        // 去抖：连续敲键只跑最后一轮。替换定时器（丢弃旧值）本身就是取消上一轮。
        self.search_timer = Some(context.set_timeout(
            std::time::Duration::from_millis(SEARCH_DEBOUNCE_MS),
            Msg::SearchRun(self.search_token),
        ));
    }

    pub(super) fn open_search_ribbon(&mut self) {
        if self.theme.tokens.command_area != CommandArea::Ribbon {
            return;
        }
        let previous_tab = self.effective_ribbon_tab();
        let Some(state) = self.search.as_mut() else {
            return;
        };
        // 只在第一次提交时切换，后续查询尊重用户在功能区里选择的页签。
        if state.previous_ribbon_tab.is_some() {
            return;
        }
        state.previous_ribbon_tab = Some(previous_tab);
        self.ribbon_tab = RibbonTab::Search;
        self.ribbon_hover = None;
        self.ribbon_pressed = None;
        self.set_command_area_collapsed(false);
    }

    /// 只有提交有效查询后才显示搜索工具。在没有本地路径的位置也可借此改选搜索范围。
    pub(in crate::explorer) fn search_tools_visible(&self) -> bool {
        self.theme.tokens.command_area == CommandArea::Ribbon
            && self.search.as_ref().is_some_and(|state| {
                self.core.is_searching() || state.previous_ribbon_tab.is_some()
            })
    }

    pub(super) fn search_root(&self) -> Option<PathBuf> {
        self.search
            .as_ref()
            .and_then(|state| state.root_override.clone())
            .or_else(|| self.current_path())
            // 图库没有路径：选中某个集锦时按该目录搜索，否则按「图片」，
            // 与当前页显示的内容范围一致。
            .or_else(|| {
                if !self.is_gallery() {
                    return None;
                }
                self.gallery_selected
                    .clone()
                    .or_else(|| self.gallery_root.clone())
            })
    }

    /// 搜索工具、地址栏和结果列表标题共用同一搜索位置。
    pub(in crate::explorer) fn search_in_title(&self) -> String {
        let Some(state) = self.search.as_ref() else {
            return self.current_title();
        };
        if state.scope == SearchScope::AllDrives {
            return state.scope.label().to_string();
        }
        state.root_override.as_deref().map_or_else(|| self.current_title(), |path| {
            path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
        })
    }
    /// 表达式写错：停掉在途搜索、清空结果并说明原因。
    ///
    /// `message` 必须是**已经可以直接显示**的整句：调用方要么传词典键先过 `tr`，
    /// 要么传 `tr_fill` 拼好的文案。这里不再补一次 `tr`——已经替换过占位符的整句不可能
    /// 在词典里查到，再查一次只会让「为什么这个词没翻译」变成噪声。
    ///
    /// 不清结果的话，用户看到的是上一轮的命中，会误以为新表达式生效了。
    pub(super) fn reject_search(&mut self, message: &str, context: &ComponentContext<Self>) {
        self.dismiss_search_record(context);
        if let Some(state) = self.search.as_mut() {
            state.cancel.cancel();
            state.running = false;
            state.hits = Arc::default();
            state.active_query.clear();
        }
        // 让晚到的批次失效：否则旧一轮的命中会在错误提示之后又贴回来。
        self.search_token += 1;
        if self.core.is_searching() {
            self.begin_search_results();
        }
        self.notice = Some(message.to_string());
    }
    /// 按草稿和筛选发起一轮后台查询。
    pub(in crate::explorer) fn run_search(&mut self, context: &ComponentContext<Self>) {
        self.search_timer = None;
        let preferences = SearchPreferences::from(&self.core.settings);
        let Some(state) = self.search.as_mut() else {
            return;
        };
        // 设置变化使旧基线失效。将正文基线与追加条件合成一轮查询，避免误变成全范围名称搜索。
        if state.refine && state.preferences != preferences
            && content_clause(&state.base_query).is_ok_and(|clause| clause.is_some())
        {
            if let Some(draft) = replayable_refinement(&state.base_query, &state.filters.query_text(&state.draft)) {
                state.draft = draft;
                state.filters = SearchFilters::default();
            }
            state.refine = false;
        }
        let query_text = state.filters.query_text(&state.draft);
        let content = match content_clause(&query_text) {
            Ok(content) => content,
            Err(error) => {
                self.reject_search(tr(error), context);
                return;
            }
        };
        let filter_text = content.as_ref().map_or(query_text.as_str(), |(_, tail)| *tail);
        let mut query = match Query::parse_detailed(filter_text) {
            Ok(query) => query,
            Err(error) => {
                let message = tr_fill("搜索表达式有误：{}", &[error.message()]);
                self.reject_search(&message, context);
                return;
            }
        };
        if query.is_none() && content.is_none() {
            if self.core.is_searching() {
                self.exit_search(context);
            }
            return;
        }
        // 「在结果中搜索」也走同一份查询对象，所以模糊开关只在这里设一次。
        if let Some(query) = query.as_mut() {
            query.set_fuzzy(preferences.fuzzy);
        }
        let phrase = content.map(|(phrase, _)| phrase);
        // 「在结果中搜索」：不扫盘，只拿新表达式过滤上一轮的完整命中。
        if state.refine && state.preferences == preferences && !state.base_hits.is_empty() {
            if let Some(replay) = replayable_refinement(&state.base_query, &query_text) {
                self.refine_search(query, replay, context);
                return;
            }
        }
        let scope = state.scope;
        self.open_search_ribbon();
        let current_root = self.search_root();
        if scope != SearchScope::AllDrives && current_root.is_none() {
            let message = "当前位置没有可搜索的本地文件夹";
            if self.core.is_searching() {
                self.reject_search(tr(message), context);
            } else {
                self.notice = Some(tr(message).to_string());
            }
            return;
        }
        let Some(state) = self.search.as_mut() else {
            return;
        };
        state.cancel.cancel();
        let cancel = CancelToken::new();
        state.cancel = cancel.clone();
        state.running = true;
        state.refine = false;
        state.preferences = preferences;
        state.active_query.clone_from(&query_text);
        state.hits = Arc::default();
        state.base_hits = Arc::default();
        state.base_query.clear();
        let options = SearchOptions {
            include_hidden: preferences.hidden,
            include_system: preferences.system,
            files_only: !state.show_folders,
            threads: search_threads(),
            ..SearchOptions::default()
        };
        self.search_token += 1;
        let token = self.search_token;

        // 立刻清空列表：不清的话用户看到的是旧目录，会以为"搜索没反应"。
        // `begin_search` 同时把顺序来源重置回相关性——新一轮不应该继承上一轮的列排序。
        self.begin_search_results();
        self.record_search(context);
        self.notice = Some(if phrase.is_some() { tr("正在搜索文件内容…") } else { tr("正在搜索…") }.to_string());

        // 预算档位在这里就取好：后台线程只认值，不回头读设置（那次搜索用哪一档，
        // 由发起点这一刻的设置决定，中途改设置不会让在跑的扫描换档）。
        let scan_level = self.core.settings.content_scan_budget;
        let completion = context.completion();
        let shell = self.shell.clone();
        context.spawn_background(move |_| {
            // 盘符枚举会查询卷标和容量，也要离开 UI 线程。
            let roots: Vec<_> = match scope {
                SearchScope::AllDrives => local_search_roots(),
                SearchScope::CurrentFolder | SearchScope::CurrentFolderOnly => {
                    current_root.into_iter().collect()
                }
            };
            let result = match phrase {
                Some(phrase) if !roots.is_empty() => {
                    let result = shell.ok_or(PortError::Unsupported(
                        cabin_core::i18n::tr_key("Windows Shell 当前不可用"),
                    ))
                        .and_then(|shell| content_in_background(&shell, &roots, scope, phrase, query.as_ref(), &options, scan_level, &cancel));
                    match result {
                        Ok((hits, scan)) => Msg::SearchDone { token, hits, finish: SearchFinish::Contents(Ok(scan)) },
                        Err(error) => Msg::SearchDone { token, hits: Arc::default(), finish: SearchFinish::Contents(Err(error)) },
                    }
                }
                _ if scope == SearchScope::AllDrives => {
                    // 全盘范围优先查卷索引，索引不可用时由它自己退回遍历。
                    drive_search_in_background(&roots, query.as_ref(), &options, &cancel, token, |msg| {
                        completion.clone().complete(msg)
                    })
                }
                _ if scope == SearchScope::CurrentFolder && !roots.is_empty() => {
                    // 目录内递归搜索同样优先查卷索引（按当前目录前缀），失败退回遍历。
                    folder_search_in_background(&roots[0], query.as_ref(), &options, &cancel, token, |msg| {
                        completion.clone().complete(msg)
                    })
                }
                _ => search_in_background(&roots, scope, query.as_ref(), &options, &cancel, token, |msg| {
                    completion.clone().complete(msg)
                }),
            };
            if !cancel.is_cancelled() && !roots.is_empty()
                && !matches!(&result, Msg::SearchDone { finish: SearchFinish::Contents(Err(_)), .. })
            {
                search_history::remember_recent(&query_text);
            }
            result
        });
    }

    pub(in crate::explorer) fn refresh_search(&mut self, context: &ComponentContext<Self>) {
        let sorted = self.core.search_sort_enabled();
        let generation = self.listing_search_generation();
        let scroll_position = self.search.as_ref().filter(|state| repeats_displayed_query(state))
            .and_then(|_| self.search_scroll_position());
        self.run_search(context);
        if self.core.is_searching() && self.listing_search_generation() != generation {
            self.restore_search_scroll(scroll_position);
        }
        if sorted && self.core.is_searching() {
            self.core.set_sort(self.core.sort_spec());
        }
    }

    pub(in crate::explorer) fn search_preferences_changed(&self) -> bool {
        self.core.is_searching()
            && self.search.as_ref().is_some_and(|state| {
                state.preferences != SearchPreferences::from(&self.core.settings)
            })
    }

    pub(super) fn begin_search_results(&mut self) {
        self.begin_search_scroll();
        let entering_search = !self.core.is_searching();
        self.menu = None;
        // 搜索结果接管列表，同时停止目录枚举，避免慢盘上的旧任务继续占用 Shell。
        self.cancel_directory_load();
        self.loading = false;
        self.displayed_location = None;
        self.error = None;
        // 搜索会接管列表：先把目录里的选区记到标签上，退出或导航后仍能还原。
        if entering_search {
            self.remember_departure_state();
        }
        self.core.begin_search();
        // 新搜索的命中是新的条目对象，已读记录作废。
        self.reset_property_scan();
        if entering_search {
            self.install_column_filters(ColumnFilters::default());
            // 搜索结果的分组标题与目录里的无关，不能把目录的折叠态带进来。
            self.clear_collapsed_groups();
        }
        self.cancel_listing_assets();
        self.icon_px = self.theme.tokens.icon_px(self.listing_view_mode());
        self.icons.clear();
        self.bump_assets();
        self.bump_rows();
    }
    /// 搜索过程中保留已选中的项。取图只在首批和结束时启动，避免中途反复取消 Shell 任务。
    pub(super) fn publish_search_results(
        &mut self,
        hits: SearchEntries,
        finished: bool,
        context: &ComponentContext<Self>,
    ) {
        let Some(state) = self.search.as_mut() else {
            return;
        };
        let first = state.hits.is_empty();
        if !Arc::ptr_eq(&state.hits, &hits) {
            self.core.refresh_search_results(Arc::clone(&hits));
            state.hits = hits;
            self.bump_rows();
        }
        if first || finished {
            self.reload_icons(context);
        }
        if !finished {
            let count = self.search.as_ref().map_or(0, |state| state.hits.len());
            self.notice = Some(tr_args("正在搜索… 已找到 {count} 个项目", &[("count", &count.to_string())]));
        }
        // 中间的 200 ms 快照不排属性读取：`schedule_property_scan` 要遍历当前全部命中
        // 查 HashSet，结果越多每批越贵，而属性列本来也是后台补。首批先读一小撮让
        // 首屏能出值，结束时再补齐完整结果。
        if first || finished {
            self.schedule_property_scan(context);
        }
    }
    pub(super) fn finish_search(
        &mut self,
        token: u64,
        hits: SearchEntries,
        finish: SearchFinish,
        context: &ComponentContext<Self>,
    ) {
        if token != self.search_token {
            return;
        }
        let Some(state) = self.search.as_mut() else {
            return;
        };
        state.running = false;
        let count = hits.len();
        let notice = match finish {
            SearchFinish::Walk(Some(stats)) if stats.cancelled => return,
            SearchFinish::Walk(Some(_)) if state.refine => {
                let text = state.filters.query_text(&state.draft);
                let query = &text;
                tr_args(
                    "在结果中搜索「{query}」：{matched} / {base} 个项目",
                    &[
                        ("query", query),
                        ("matched", &count.to_string()),
                        ("base", &state.base_hits.len().to_string()),
                    ],
                )
            }
            SearchFinish::Walk(Some(stats)) => search_summary(&state.active_query, count, stats, state.scope),
            SearchFinish::Walk(None) => {
                self.notice = Some(tr("没有可用于搜索的本地磁盘").to_string());
                return;
            }
            SearchFinish::Contents(Ok(scan)) => {
                content_search_summary(count, state.scope, scan)
            }
            SearchFinish::Contents(Err(error)) if error.is_cancelled() => return,
            SearchFinish::Contents(Err(error)) => {
                self.notice = Some(tr_args("Windows 文件内容搜索失败：{error}", &[("error", &error.to_string())]));
                return;
            }
        };
        let query = &state.active_query;
        if !state.refine {
            state.base_hits = Arc::clone(&hits);
            state.base_query.clone_from(query);
        }
        search_history::note_recent(&mut self.search_recent, query);
        self.publish_search_results(hits, true, context);
        self.notice = Some(notice);
    }
}

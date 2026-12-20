//! 搜索输入、后台查询与结果发布。
use super::super::*;
use super::super::search_filters::{content_clause, content_toggle, replayable_refinement};
use cabin_core::search_index::{self, VolumeStatusRow};
use crate::menu::{MenuCommand, MenuRow};


impl ExplorerView {
    pub(in crate::explorer) fn default_search_scope(&self) -> SearchScope {
        if self.is_home() { SearchScope::AllDrives } else { SearchScope::CurrentFolder }
    }

    pub(super) fn search_state_mut(&mut self) -> &mut SearchState {
        let scope = self.default_search_scope();
        self.search.get_or_insert_with(|| SearchState { scope, ..SearchState::new() })
    }

    pub(in crate::explorer) fn update_search(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::SearchDraft { tab, text } => {
                if tab == self.core.tabs.active_id() {
                    self.on_search_draft(text, context);
                }
            }
            Msg::SearchRun(token) => {
                if token == self.search_token {
                    self.run_search(context);
                }
            }
            Msg::SearchSubmit => {
                if !self.search_focused {
                    self.focus_search_editor(0, context);
                }
                // 输入停顿已启动这一轮时，回车无需清空列表再扫描同一批目录。
                if !self.search.as_ref().is_some_and(|state| state.running) {
                    self.run_search(context);
                }
            }
            Msg::SearchCancel => self.exit_search(context),
            Msg::SearchBatch { token, hits, queued } => {
                if token == self.search_token
                    && self.search.as_ref().is_some_and(|state| state.running)
                {
                    self.publish_search_results(hits, false, context);
                }
                queued.store(false, Ordering::Relaxed);
            }
            Msg::SearchDone { token, hits, finish } => {
                self.finish_search(token, hits, finish, context);
            }
            Msg::SearchFocus(focused) => self.search_focused = focused,
            Msg::SearchScopeMenu => self.show_search_scope_menu(context),
            Msg::SearchRefine(on) => self.set_search_refine(on, context),
            Msg::SearchSetScope(scope) => self.choose_search_scope(scope, context),
            Msg::SearchShowFolders => self.toggle_search_folders(context),
            Msg::SearchToggleContents => self.toggle_search_contents(context),
            Msg::SearchRelevance => self.restore_search_relevance(),
            Msg::SearchIn(path) => self.search_in(path, context),
            Msg::SearchPickFolder => {
                let token = self.search_token;
                context.spawn_background(move |_| Msg::SearchFolderPicked {
                    token,
                    result: cabin_shell_win::pick_folder_titled(tr("选择再次搜索的位置"))
                        .map_err(|error| error.to_string()),
                });
            }
            Msg::SearchFolderPicked { token, result } => {
                if token == self.search_token && self.search.is_some() {
                    match result {
                        Ok(Some(path)) => self.search_in(path, context),
                        Ok(None) => {}
                        Err(error) => self.notice = Some(tr_args("打开文件夹选择器失败：{error}", &[("error", &error.to_string())])),
                    }
                }
            }
            Msg::SearchSetFilter(group, choice) => {
                let state = self.search_state_mut();
                if state.filters.set(group, choice) {
                    self.run_search(context);
                }
            }
            Msg::SearchUseRecent(query) => {
                let state = self.search_state_mut();
                state.draft = query;
                state.filters = SearchFilters::default();
                self.restart_scoped_search(context);
            }
            Msg::SearchUseSaved(saved) => {
                let state = self.search_state_mut();
                state.draft = saved.query;
                state.scope = saved.scope;
                state.root_override = saved.root;
                state.show_folders = saved.show_folders;
                state.filters = SearchFilters::default();
                self.restart_scoped_search(context);
            }
            Msg::SearchSave => self.save_current_search(context),
            Msg::SearchSaved(result) => match result {
                Ok(searches) => {
                    self.search_saved = searches;
                    self.notice = Some(tr("已保存搜索").to_string());
                }
                Err(error) => self.notice = Some(tr_args("保存搜索失败：{error}", &[("error", &error.to_string())])),
            },
            Msg::FocusSearchEditor { attempt } => self.focus_search_editor(attempt, context),
            Msg::IndexRebuild(root) => self.rebuild_index(root, context),
            Msg::IndexRebuildCancel => {
                IndexHost::shared().cancel_rebuild();
                self.schedule_index_status_tick(context);
            }
            Msg::IndexStatusTick => {
                // 定时器是一次性的：这一拍用掉之后由下一拍自己续上（建完就不再续）。
                self.index_status_timer = None;
                self.schedule_index_status_tick(context);
            }
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_search 收到不属于本域的消息"),
        }
    }
}

mod background;
mod flow;
mod index;
mod scope;

use background::*;
pub(in crate::explorer) use background::{
    content_search_summary, local_search_roots, search_summary, search_tab_title,
};
#[cfg(test)]
pub(in crate::explorer) use background::{
    minimum_publish_growth, scan_budget, sort_appended_search_hits, sort_search_hits,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// 结果越大发布步长越大：超大结果集不能每 1/16 就整表归并 + UI 重建一次。
    #[test]
    fn publish_growth_backs_off_for_huge_result_sets() {
        // 普通规模仍按 1/16（下限 256）推，条数跟得上进度。
        assert_eq!(minimum_publish_growth(0), 1);
        assert_eq!(minimum_publish_growth(1_000), 1);
        assert_eq!(minimum_publish_growth(2_000), 256);
        assert_eq!(minimum_publish_growth(16_000), 1_000);
        // 超过 4 万后步长拉到 1/4。
        assert_eq!(minimum_publish_growth(40_000), 10_000);
        assert_eq!(minimum_publish_growth(80_000), 20_000);
        // 超过 25 万后按 1/2 推：整个搜索的归并成本是终态的常数倍。
        assert_eq!(minimum_publish_growth(250_000), 125_000);
        assert_eq!(minimum_publish_growth(1_000_000), 500_000);
        // 单调不减，且不会大过当前结果数（否则永远发不出中间快照）。
        let mut previous = 0;
        for count in (0..5_000_000).step_by(9_973) {
            let growth = minimum_publish_growth(count);
            assert!(growth >= previous, "{count} 的步长 {growth} 比前一个 {previous} 小");
            assert!(growth <= count.max(1), "增长阈值 {growth} 超过当前总数 {count}");
            previous = growth;
        }
    }

    /// 索引路线把整批命中先并进累计结果、结束时只发一次终态快照：
    /// 中间不再多渲染一遍同一份大列表。
    #[test]
    fn indexed_hits_accumulate_without_an_intermediate_batch() {
        let cancel = CancelToken::new();
        let published = std::cell::Cell::new(0usize);
        let mut publisher = HitPublisher::new(&cancel, 7, |message| {
            if matches!(message, Msg::SearchBatch { .. }) {
                published.set(published.get() + 1);
            }
            true
        });
        let hit = |name: &str, score: i32| -> Hit {
            let path = PathBuf::from(format!(r"C://a//{name}"));
            Hit {
                score,
                entry: Entry::new(
                    EntryId::from_path(Arc::from(path.as_path())),
                    name,
                    Arc::new(EntryId::from_path(Arc::from(Path::new(r"C://a")))),
                    FileAttrs::default(),
                ),
            }
        };
        publisher.extend(vec![hit("zeta.txt", 10), hit("alpha.txt", 10)]);
        publisher.extend(vec![hit("best.txt", 300)]);
        assert_eq!(published.get(), 0, "extend 不能触发中间快照");

        let message = publisher.finish(SearchStats {
            scanned: 3,
            matched: 3,
            cancelled: false,
        });
        assert_eq!(published.get(), 0, "终态由 SearchDone 一次交付");
        let Msg::SearchDone { token, hits, .. } = message else {
            panic!("finish 应返回 SearchDone");
        };
        assert_eq!(token, 7);
        let names: Vec<&str> = hits.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, vec!["best.txt", "alpha.txt", "zeta.txt"]);
    }

    #[test]
    fn replay_starts_clean_with_the_composed_expression_and_original_options() {
        let query = replayable_refinement("content:报告", "ext:txt").unwrap();
        let root = PathBuf::from(r"C:\docs");
        let state = SearchState::from_saved(SavedSearch {
            query: query.clone(),
            root: Some(root.clone()),
            scope: SearchScope::CurrentFolderOnly,
            show_folders: true,
        });
        assert_eq!(state.filters.query_text(&state.draft), query);
        assert_eq!(state.scope, SearchScope::CurrentFolderOnly);
        assert_eq!(state.root_override, Some(root));
        assert!(state.show_folders);
        assert!(!state.refine && !state.running && !state.cancel.is_cancelled());
        assert!(state.hits.is_empty() && state.base_hits.is_empty());
    }

    #[test]
    fn search_tab_title_keeps_the_searched_folder() {
        assert_eq!(
            search_tab_title(
                "md",
                SearchScope::CurrentFolder,
                Some(Path::new(r"F:\projects\cabin")),
                "cabin",
            ),
            "md - “cabin”中的搜索结果"
        );
        // 起点路径缺失时退回标签原来的名字，而不是丢掉目录那一段。
        assert_eq!(
            search_tab_title(" md ", SearchScope::CurrentFolder, None, "文档"),
            "md - “文档”中的搜索结果"
        );
        // 全盘范围没有目录名，用范围自己的标签。
        assert_eq!(
            search_tab_title("报告", SearchScope::AllDrives, None, "此电脑"),
            "报告 - “所有磁盘”中的搜索结果"
        );
        assert_eq!(
            search_tab_title("", SearchScope::CurrentFolder, Some(Path::new(r"C:\docs")), "docs"),
            "“docs”中的搜索结果"
        );
    }

    /// 回退扫描被预算截断时必须在状态栏说清楚，否则"没找到"会被当成"确实没有"。
    #[test]
    fn content_search_summary_reports_truncation() {
        let report = ContentScanReport {
            scanned: 800,
            truncated: true,
            index_unavailable: false,
            index_covered: false,
        };
        let text = content_search_summary(3, SearchScope::AllDrives, Some(report));
        assert!(text.contains("3"), "结果数要保留：{text}");
        assert!(text.contains("所有磁盘"), "范围要保留：{text}");
        assert!(
            text.contains("已扫描前 800 项，结果可能不完整"),
            "截断提示不能省：{text}"
        );

        // 没截断（或索引直接给结果）时不加这句，免得每轮都像"结果不全"。
        let report = ContentScanReport {
            scanned: 42,
            truncated: false,
            index_unavailable: false,
            index_covered: false,
        };
        let text = content_search_summary(3, SearchScope::CurrentFolder, Some(report));
        assert!(!text.contains("不完整"), "{text}");
        assert!(!text.contains("已扫描"), "完整扫描不必报扫描量：{text}");
        let index_only = content_search_summary(3, SearchScope::CurrentFolder, None);
        assert!(!index_only.contains("不完整") && !index_only.contains("已扫描"));
    }

    /// 系统索引用不了时，状态栏要说清「为什么这轮变慢了」，不能只在日志里记一笔。
    #[test]
    fn content_search_summary_names_an_unavailable_index() {
        let report = ContentScanReport {
            scanned: 120,
            truncated: false,
            index_unavailable: true,
            index_covered: false,
        };
        let text = content_search_summary(2, SearchScope::CurrentFolder, Some(report));
        assert!(text.contains("系统索引不可用"), "要说明索引不可用：{text}");
        assert!(text.contains("本地扫描 120 项"), "要报实际扫描量：{text}");
        assert!(!text.contains("不完整"), "没被预算截断就别暗示结果不全：{text}");

        // 两件事同时发生：原因与「可能不全」都要出现。
        let report = ContentScanReport {
            scanned: 800,
            truncated: true,
            index_unavailable: true,
            index_covered: false,
        };
        let text = content_search_summary(0, SearchScope::AllDrives, Some(report));
        assert!(text.contains("系统索引不可用"), "{text}");
        assert!(text.contains("已扫描前 800 项，结果可能不完整"), "{text}");
    }

    /// 索引有命中时不做本地回退，但结果只覆盖索引收录的位置：状态栏要说明范围限制。
    #[test]
    fn content_search_summary_marks_index_only_coverage() {
        let report = ContentScanReport {
            scanned: 0,
            truncated: false,
            index_unavailable: false,
            index_covered: true,
        };
        let text = content_search_summary(3, SearchScope::AllDrives, Some(report));
        assert!(text.contains("3"), "结果数要保留：{text}");
        assert!(text.contains("所有磁盘"), "范围要保留：{text}");
        assert!(
            text.contains("结果仅覆盖系统索引收录的位置"),
            "索引命中时必须说明只覆盖索引位置：{text}"
        );
        assert!(!text.contains("不完整"), "索引命中不是预算截断：{text}");
    }

    #[test]
    fn suspended_search_retains_its_selected_view_and_new_search_defaults_to_cards() {
        let mut search = SearchState::new();
        assert_eq!(search.view_mode, ViewMode::Content);
        search.view_mode = ViewMode::LargeIcons;

        let (snapshot, _) = search.suspended_copy(false);
        search.view_mode = ViewMode::Details;
        assert_eq!(snapshot.view_mode, ViewMode::LargeIcons);
        assert_eq!(SearchState::new().view_mode, ViewMode::Content);
    }

    #[test]
    fn suspended_search_keeps_query_and_scope_without_sharing_cancellation() {
        let mut state = SearchState::new();
        state.draft = "报告".to_string();
        state.scope = SearchScope::AllDrives;
        state.show_folders = true;
        state.running = true;

        let (snapshot, resume) = state.suspended_copy(false);
        state.cancel.cancel();
        assert!(resume);
        assert!(!snapshot.running);
        assert!(!snapshot.cancel.is_cancelled());
        assert_eq!(snapshot.draft, "报告");
        assert_eq!(snapshot.scope, SearchScope::AllDrives);
        assert!(snapshot.show_folders);
        assert!(Arc::ptr_eq(&state.hits, &snapshot.hits));
        assert!(!snapshot.suspended_copy(false).1);
        assert!(snapshot.suspended_copy(true).1);
    }

    /// 卷索引只认本地盘符根：映射网络盘（`Z:\`）、UNC 与子目录一律走遍历。
    #[test]
    fn indexable_accepts_local_drive_roots_only() {
        for text in [r"C:\", "c:", "D:/"] {
            assert!(is_drive_root_text(text), "{text} 是盘符根写法");
        }
        for text in [r"\\server\share", r"C:\Windows", "", "C:foo"] {
            assert!(!is_drive_root_text(text), "{text} 不是盘符根写法");
        }

        // 映射网络盘：不建索引，而且不再问 NTFS（那一问会卡到 SMB 超时）。
        assert!(
            !indexable_drive(true, || panic!("远程盘不该问 NTFS")),
            "映射网络盘不能进卷索引"
        );
        assert!(indexable_drive(false, || true));
        assert!(!indexable_drive(false, || false), "非 NTFS 仍走遍历");

        // UNC 与子目录在写法判断就返回，不会触到任何系统调用（断网也不会卡）。
        assert!(!indexable(Path::new(r"\\server\share\docs")));
        assert!(!indexable(Path::new(r"C:\Windows")));
    }

    /// 索引线程不可用不能被当作用户取消，否则全盘搜索静默返回空（A 批 review A-I2）。
    #[test]
    fn index_route_failure_is_not_a_user_cancel() {
        let finished = SearchStats::default();
        let host_gone = SearchStats {
            cancelled: true,
            ..SearchStats::default()
        };
        let user = CancelToken::new();
        user.cancel();

        assert!(!index_route_failed(true, &finished, &CancelToken::new()), "正常结束不走回退");
        assert!(
            index_route_failed(true, &host_gone, &CancelToken::new()),
            "宿主回了 cancelled 但本轮没取消：这些盘要退回遍历"
        );
        assert!(!index_route_failed(true, &host_gone, &user), "用户自己取消不算回退");
        assert!(
            index_route_failed(false, &finished, &CancelToken::new()),
            "宿主线程 panic 时不会回 Done，通道断开也必须回退"
        );
    }

    /// 目录内递归搜索的门控：索引就绪且宿主空闲才查索引，否则这一轮走遍历。
    #[test]
    fn folder_search_needs_a_ready_index_and_an_idle_host() {
        let volume = Some(PathBuf::from(r"C:\"));
        assert_eq!(
            folder_index_volume(volume.clone(), false, |_| true),
            volume,
            "索引就绪、宿主空闲时查索引"
        );
        assert!(
            folder_index_volume(volume.clone(), true, |_| true).is_none(),
            "后台正在建索引时不能发查询：查询会排到整轮扫描后面"
        );
        assert!(
            folder_index_volume(volume.clone(), false, |_| false).is_none(),
            "索引没就绪时这一轮走遍历"
        );
        assert!(
            folder_index_volume(None, false, |_| true).is_none(),
            "网络盘 / 虚拟位置没有可查的卷索引"
        );
    }

    /// 目录范围查的是它所在那块卷的索引：`C:\Users\docs` → `C:\`。
    #[test]
    fn folder_search_maps_a_directory_to_its_volume() {
        // UNC 与相对路径在写法判断就返回，不会触到任何系统调用（断网也不会卡）。
        assert_eq!(indexable_volume(Path::new(r"\\server\share\docs")), None);
        assert_eq!(indexable_volume(Path::new(r"relative\docs")), None);
    }
}

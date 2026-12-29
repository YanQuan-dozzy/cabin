use super::*;

impl ExplorerView {
    // —— 标签页 ——
    /// Win10 profile 不显示标签条（靠开窗口），模型层仍然是一个标签。
    pub(in crate::explorer) fn tabs_visible(&self) -> bool {
        self.theme.family().is_win11()
    }
    pub(in crate::explorer) fn active_tab_index(&self) -> Option<usize> {
        let id = self.core.tabs.active_id()?;
        self.core.tabs.tabs().iter().position(|tab| tab.id == id)
    }
    /// 新标签定位到当前目录（与 Explorer 的「+」一致）。
    pub(in crate::explorer) fn new_tab(&mut self, context: &ComponentContext<Self>) {
        if !self.tabs_visible() {
            return;
        }
        let location = self
            .core
            .active_location()
            .map(|id| (*id).clone())
            .unwrap_or_else(|| EntryId::from_path(default_location()));
        self.open_tab_at(location, context);
    }
    /// 在一个新标签里打开 `location`，继承当前视图与排序。
    pub(in crate::explorer) fn open_tab_at(&mut self, location: EntryId, context: &ComponentContext<Self>) {
        // 新标签可能换到别的目录：先收掉回收站的列集合。
        self.leave_recycle_bin_columns();
        let title = match &location {
            EntryId::Home => self.home_label().to_string(),
            EntryId::Gallery => tr("图库").to_string(),
            EntryId::RecycleBin => tr("回收站").to_string(),
            EntryId::Network => tr("网络").to_string(),
            EntryId::Path(path) => title_for(path),
            _ => tr("此电脑").to_string(),
        };
        self.suspend_tab_search();
        self.append_tab(location.clone(), title, true);
        self.reset_tab_transients();
        self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
        // 多了一个标签，标题栏里挖给标签条的那一条也要变宽。
        self.sync_qat_hit_area();
        if location == EntryId::Home {
            self.show_home(context);
        } else if location == EntryId::Gallery {
            self.show_gallery(context);
        } else if matches!(location, EntryId::ThisPc) {
            self.show_this_pc(context);
        } else if let Some(path) = location.as_path().map(Path::to_path_buf) {
            self.apply_folder_view(&path, true);
            self.reveal_nav = true;
            let revision = self.bump_revision();
            self.start_load(path, revision, context);
        } else {
            // 新标签直接进虚拟位置：`open_tab` 已经把 location 写进标签，不必再 navigate。
            self.reveal_nav = false;
            let revision = self.bump_revision();
            self.start_virtual_load(location, revision, context);
        }
        self.persist_settings();
        self.persist_session();
    }

    pub(in crate::explorer) fn open_background_tab_at(&mut self, location: EntryId, title: String) {
        if self.tabs_visible() {
            // 背景标签等到被选中再读取目录，避免重置活动标签的列表、选择或后台加载。
            self.append_tab(location, title, false);
            self.sync_qat_hit_area();
            self.persist_session();
        }
    }

    /// 会话只保存前 `MAX_TABS` 个标签：新增标签后超过上限就在状态栏说清楚，
    /// 别等下次启动才发现少了一批。返回是否已提示。
    pub(super) fn warn_if_tabs_exceed_save_limit(&mut self) -> bool {
        let total = self.core.tabs.tabs().len();
        let dropped = cabin_core::session::session_tabs_over_limit(total);
        if dropped == 0 {
            return false;
        }
        self.notice = Some(tr_args(
            "会话最多保存 {limit} 个标签：超出的 {dropped} 个下次启动时不会恢复",
            &[
                ("limit", &cabin_core::session::MAX_TABS.to_string()),
                ("dropped", &dropped.to_string()),
            ],
        ));
        true
    }

    pub(super) fn append_tab(&mut self, location: EntryId, title: String, activate: bool) {
        // 网络根的特殊布局不应成为新标签下普通目录的默认值。
        let (mode, sort) = self.core.tabs.active().map_or_else(
            || (self.core.view_mode(), self.core.sort_spec()),
            |tab| (tab.view.mode, tab.view.sort),
        );
        if activate {
            self.core.open_tab(location, title);
        } else {
            self.core.tabs.open_background(location, title);
        }
        if let Some(tab) = self.core.tabs.tabs_mut().last_mut() {
            tab.view.mode = mode;
            tab.view.sort = sort;
        }
        self.warn_if_tabs_exceed_save_limit();
    }
    /// 在当前浏览位置开一个新窗口，包括「此电脑」与 Shell 命名空间。
    ///
    /// 新窗口不带位置：会话文件里的矩形属于旧窗口，套到新窗口上只会精确叠放。
    pub(in crate::explorer) fn open_new_window(&mut self, context: &ComponentContext<Self>) {
        let tab = self.core.tabs.active().map(|tab| StartupTab::Location {
            location: tab.location.clone(),
            title: tab.title.clone(),
        });
        self.open_explorer_window(Startup { tab, ..Startup::default() }, context);
    }
    /// 在指定位置开新窗口（此电脑页右键「在新窗口中打开」）。
    ///
    /// `None` 表示没有本地路径（虚拟位置）：新窗口只能按"没有初始目录"启动，
    /// 由它自己落到默认位置。
    pub(in crate::explorer) fn open_new_window_at(
        &mut self,
        path: Option<PathBuf>,
        context: &ComponentContext<Self>,
    ) {
        let input: Vec<PathBuf> = path.into_iter().collect();
        self.open_explorer_window(Startup::from(input), context);
    }

    /// 在指定位置（含虚拟位置）开新窗口：导航窗格「此电脑」行的「在新窗口中打开」。
    pub(in crate::explorer) fn open_new_window_location(
        &mut self,
        location: EntryId,
        title: String,
        context: &ComponentContext<Self>,
    ) {
        self.open_explorer_window(
            Startup {
                tab: Some(StartupTab::Location { location, title }),
                ..Startup::default()
            },
            context,
        );
    }

    pub(super) fn open_explorer_window(&mut self, startup: Startup, context: &ComponentContext<Self>) {
        if !context.open_window_with_result::<ExplorerView>(startup, |result| {
            result.err().map(|error| {
                Msg::Notice(tr_args(
                    "无法打开新窗口：{error}",
                    &[("error", &error.to_string())],
                ))
            })
        }) {
            self.notice = Some(tr("无法打开新窗口").to_string());
        }
    }

    pub(super) fn detach_tab(&mut self, id: TabId, point: (i32, i32), context: &ComponentContext<Self>) {
        if !self.tabs_visible() || self.detaching_tab.is_some() || self.pending_tab_transfer.is_some() {
            return;
        }
        self.remember_listing_scroll();
        let Some(tab) = self.tab_transfer_snapshot(&id) else {
            return;
        };
        let under_pointer = cabin_shell_win::window_at_screen_point(point);
        let Some(target) = crate::instance_windows::endpoint(under_pointer)
            .filter(|target| target.hwnd() != self.hwnd)
        else {
            self.open_detached_tab(id, tab, point, context);
            return;
        };
        let Some(source) = crate::instance_windows::endpoint(self.hwnd) else {
            self.notice = Some(tr("无法从当前窗口移动标签页").to_string());
            return;
        };
        let receipt = Arc::new(TabTransferReceipt::default());
        let request = TabTransferRequest {
            tab,
            point,
            source,
            target: target.clone(),
            receipt: Arc::clone(&receipt),
        };
        if target.send(Msg::AcceptTabTransfer(Box::new(request))) {
            self.pending_tab_transfer = Some(PendingTabTransfer::new(id, point, target, receipt));
        } else {
            self.notice = Some(tr("无法将标签页移到目标窗口").to_string());
        }
    }

    pub(super) fn tab_transfer_snapshot(&self, id: &TabId) -> Option<TransferredTab> {
        let tab = self.core.tab_for_transfer(id)?;
        let settings = &self.core.settings;
        let saved = tab.location.as_path()
            .and_then(|path| settings.folder_views.get(&path.to_string_lossy()));
        // 后台标签优先使用它所在目录记住的列宽、分组与列集合。
        let (columns, group, column_set) = if self.core.tabs.active_id().as_ref() == Some(id) {
            (settings.columns, settings.group_by, Some(settings.column_set.clone()))
        } else {
            saved.map_or(
                (settings.columns, settings.group_by, None),
                |view| (view.columns, view.group, view.column_set.clone()),
            )
        };
        let folder_view = FolderView { mode: tab.view.mode, sort: tab.view.sort, group, columns, column_set };
        Some(TransferredTab { tab, search: self.detached_tab_search(id), folder_view })
    }

    pub(super) fn open_detached_tab(
        &mut self,
        id: TabId,
        tab: TransferredTab,
        point: (i32, i32),
        context: &ComponentContext<Self>,
    ) {
        let startup = Startup {
            placement: cabin_shell_win::tab_detach_placement(self.hwnd, point),
            tab: Some(StartupTab::Detached(Box::new(tab))),
            ..Startup::default()
        };
        if context.open_window_with_result::<ExplorerView>(startup, |result| {
            Some(Msg::TabDetachFinished(result.map_err(|error| error.to_string())))
        }) {
            self.detaching_tab = Some(id);
        } else {
            self.notice = Some(tr("无法将标签页移到新窗口").to_string());
        }
    }

    pub(in crate::explorer) fn accept_tab_transfer(
        &mut self,
        request: TabTransferRequest,
        context: &ComponentContext<Self>,
    ) {
        if !request.receipt.waiting() {
            return;
        }
        let reply = self.receive_transferred_tab(&request, context);
        request.receipt.reply(reply);
        let _ = request.source.send(Msg::TabTransferProgress);
    }

    pub(super) fn receive_transferred_tab(
        &mut self,
        request: &TabTransferRequest,
        context: &ComponentContext<Self>,
    ) -> TabTransferReply {
        if self.hwnd != request.target.hwnd()
            || self.hwnd == request.source.hwnd()
            || !request.target.is_live()
            || !request.source.is_live()
            || cabin_shell_win::window_at_screen_point(request.point) != self.hwnd
        {
            return TabTransferReply::Rejected;
        }
        if !self.tabs_visible() {
            return TabTransferReply::OutsideStrip;
        }
        let Some(local) = cabin_shell_win::screen_client_pixels(self.hwnd, request.point) else {
            return TabTransferReply::Rejected;
        };
        let position = self.tab_drop_layout.borrow().position(local, self.core.tabs.tabs());
        let index = match position {
            TabDropPosition::Insert(index) => index,
            TabDropPosition::OutsideStrip => return TabTransferReply::OutsideStrip,
            TabDropPosition::Unmeasured => return TabTransferReply::Rejected,
        };
        if self.dialog.is_some() || self.rename.is_some() || self.pending_tab_transfer.is_some()
            || self.detaching_tab.is_some()
        {
            return TabTransferReply::Rejected;
        }

        // 两个组件在同一 WinUI 线程上。接收与发布回执之间没有另一个窗口的更新。
        self.suspend_tab_search();
        apply_transferred_folder_view(&mut self.core.settings, &request.tab);
        let id = self.core.attach_tab_at(request.tab.tab.clone(), index);
        if let Some(search) = &request.tab.search {
            self.tab_searches.insert(id, (*search.0).clone());
        }
        self.reset_tab_transients();
        self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
        self.sync_qat_hit_area();
        self.restore_active_tab(request.tab.tab.location.clone(), context);
        self.warn_if_tabs_exceed_save_limit();
        self.persist_settings();
        self.persist_session();
        let _ = context.activate_window();
        TabTransferReply::Accepted
    }

    pub(in crate::explorer) fn poll_tab_transfer(&mut self, context: &ComponentContext<Self>) {
        let Some(reply) = self.pending_tab_transfer.as_ref().and_then(PendingTabTransfer::poll) else {
            return;
        };
        let Some(pending) = self.pending_tab_transfer.take() else {
            return;
        };
        match reply {
            TabTransferReply::Accepted => self.finish_tab_move(&pending.id, context),
            TabTransferReply::OutsideStrip => {
                self.remember_listing_scroll();
                if let Some(tab) = self.tab_transfer_snapshot(&pending.id) {
                    self.open_detached_tab(pending.id.clone(), tab, pending.point, context);
                }
            }
            TabTransferReply::Rejected => {
                self.notice = Some(tr("目标窗口未接收标签页").to_string());
            }
            TabTransferReply::Waiting => {}
        }
    }

    pub(super) fn finish_detach_tab(&mut self, result: Result<(), String>, context: &ComponentContext<Self>) {
        let Some(id) = self.detaching_tab.take() else {
            return;
        };
        if let Err(error) = result {
            self.notice = Some(tr_args("无法将标签页移到新窗口：{error}", &[("error", &error.to_string())]));
            return;
        }
        self.finish_tab_move(&id, context);
    }

    pub(super) fn finish_tab_move(&mut self, id: &TabId, context: &ComponentContext<Self>) {
        if self.core.tabs.len() == 1 && self.core.tabs.active_id().as_ref() == Some(id) {
            // 目标已拥有标签。保留本窗口的画面到关闭为止，避免中间闪过空目录。
            if !context.close_window() {
                self.notice = Some(tr("标签页已在目标窗口打开，原窗口未能关闭").to_string());
            }
            return;
        }
        let was_active = self.core.tabs.active_id().as_ref() == Some(id);
        if !self.core.remove_transferred_tab(id) {
            return;
        }
        self.prune_tab_searches();
        self.sync_qat_hit_area();
        if was_active {
            self.reset_tab_transients();
            self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
            if let Some(location) = self.core.tabs.active().map(|tab| tab.location.clone()) {
                self.restore_active_tab(location, context);
            }
        }
        self.persist_session();
    }
    /// 单实例：另一个进程把目录 / `/select,` 目标交过来。
    ///
    /// 先恢复 / 置前窗口（本函数跑在窗口所属的 UI 线程上）；
    /// 多目标规则与命令行启动一致：Win11 每个目标一个标签并各带自己的选区，
    /// Win10 当前窗口打开第一个，其余各开一个窗口（与原生一致）。
    pub(in crate::explorer) fn open_external_paths(
        &mut self,
        request: cabin_core::cli::OpenRequest,
        context: &ComponentContext<Self>,
    ) {
        cabin_shell_win::activate_window(self.hwnd);
        if request.paths.is_empty() && request.select.is_empty() {
            // 不带目录的第二次启动：只把窗口叫到前面。
            return;
        }
        let launch = launch_plan(&request);
        if launch.is_empty() {
            return;
        }
        let (targets, extra_targets) = launch_window_targets(&launch, self.tabs_visible());
        if self.tabs_visible() {
            for target in targets {
                let location = EntryId::from_path(Arc::from(target.dir.as_path()));
                self.open_tab_at(location, context);
                if !target.files.is_empty() {
                    if let Some(id) = self.core.tabs.active_id() {
                        self.launch_reveal.push((id, target.files.clone()));
                    }
                }
            }
        } else {
            if let Some(target) = targets.first() {
                self.navigate(target.dir.clone(), context);
                // 加载完成时才用得上：这个观感只有一个标签，选区挂在当前标签上即可。
                self.pending_reveal = target.files.clone();
            }
            for target in extra_targets {
                let _ = context.open_window::<ExplorerView>(Startup::launch(
                    launch_target_request(target),
                    Vec::new(),
                ));
            }
        }
    }
    pub(in crate::explorer) fn select_tab(&mut self, index: usize, context: &ComponentContext<Self>) {
        if self.active_tab_index() == Some(index) || index >= self.core.tabs.len() {
            return;
        }
        self.suspend_tab_search();
        let Some(location) = self.core.switch_tab(index) else {
            return;
        };
        self.reset_tab_transients();
        // 每个标签各自保存视图模式；切过去要按新模式的像素边长重新取图。
        self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
        self.restore_active_tab(location, context);
        self.persist_settings();
        self.persist_session();
    }
    pub(super) fn duplicate_tab(&mut self, source: &TabId, context: &ComponentContext<Self>) {
        if !self.tabs_visible() || self.core.tabs.get(source).is_none() {
            return;
        }
        self.suspend_tab_search();
        let Some(location) = self.core.duplicate_tab(source) else {
            return;
        };
        self.reset_tab_transients();
        self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
        self.sync_qat_hit_area();
        self.restore_active_tab(location, context);
        self.warn_if_tabs_exceed_save_limit();
        self.persist_settings();
        self.persist_session();
    }

    pub(super) fn close_tab_group(
        &mut self,
        anchor: &TabId,
        scope: TabCloseScope,
        context: &ComponentContext<Self>,
    ) {
        self.remember_listing_scroll();
        let previous = self.core.tabs.active_id();
        if !self.tabs_visible() || !self.core.close_tab_group(anchor, scope) {
            return;
        }
        self.prune_tab_searches();
        self.sync_qat_hit_area();
        // 批量关闭只加载最后留在前台的目录，保留仍在前台的搜索、选区和地址栏编辑。
        let new_active = self.core.tabs.active()
            .filter(|tab| previous.as_ref() != Some(&tab.id))
            .map(|tab| tab.location.clone());
        if let Some(location) = new_active {
            self.reset_tab_transients();
            self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
            self.restore_active_tab(location, context);
            self.persist_settings();
        }
        self.persist_session();
    }

    pub(in crate::explorer) fn close_tab_by_key(&mut self, key: &str, context: &ComponentContext<Self>) {
        let index = key
            .strip_prefix("tab-")
            .and_then(|id| id.parse::<u64>().ok())
            .and_then(|id| {
                self.core
                    .tabs
                    .tabs()
                    .iter()
                    .position(|tab| tab.id.clone().get() == id)
            })
            // 兜底：如果上游把 payload 归一成位置键（"0" / "1"），也按索引处理。
            .or_else(|| {
                key.parse::<usize>()
                    .ok()
                    .filter(|index| *index < self.core.tabs.len())
            });
        if let Some(index) = index {
            self.close_tab_at(index, context);
        }
    }
    pub(in crate::explorer) fn close_tab_at(&mut self, index: usize, context: &ComponentContext<Self>) {
        if index >= self.core.tabs.len() {
            return;
        }
        // 关掉最后一个标签 = 关窗口（Win11 23H2 起的原生行为）。
        // 会话文件保留当前路径：下次启动仍能回到这个目录。
        if self.core.tabs.len() <= 1 {
            self.persist_session();
            // 关窗口失败只可能是窗口已经没了，没有可恢复的状态。
            let _ = context.close_window();
            return;
        }
        let was_active = self.active_tab_index() == Some(index);
        self.remember_listing_scroll();
        let next = self
            .core
            .close_tab(index)
            .unwrap_or_else(|| EntryId::from_path(default_location()));
        self.prune_tab_searches();
        // 少了一个标签，标题栏里挖给标签条的那一条也要跟着收窄。
        self.sync_qat_hit_area();
        if !was_active {
            // 关后台标签：活动列表没动，重绘一下标签条就够了。
            self.bump_rows();
            self.persist_settings();
            self.persist_session();
            return;
        }
        self.reset_tab_transients();
        self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
        self.restore_active_tab(next, context);
        self.persist_settings();
        self.persist_session();
    }
    /// 恢复最近关掉的标签（`Ctrl+Shift+T`）。
    ///
    /// 与关闭对称：关掉最后一个标签会关窗口，所以这里只在还有窗口时被调用；
    /// 恢复出来的标签沿用关闭时的视图模式与排序，并恢复前进后退历史。
    pub(in crate::explorer) fn reopen_closed_tab(&mut self, context: &ComponentContext<Self>) {
        if !self.tabs_visible() {
            // Win10 观感没有标签条，恢复了也看不见——直接说清楚，不假装成功。
            self.notice = Some(tr("当前外观没有标签页，无法恢复关闭的标签").to_string());
            return;
        }
        if self.core.tabs.closed_count() == 0 {
            self.notice = Some(tr("没有可恢复的标签").to_string());
            return;
        }
        self.suspend_tab_search();
        let Some(id) = self.core.tabs.reopen_last() else {
            return;
        };
        let Some(location) = self.core.tabs.get(&id).map(|tab| tab.location.clone()) else {
            return;
        };
        self.reset_tab_transients();
        self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
        self.sync_qat_hit_area();
        self.restore_active_tab(location, context);
        self.warn_if_tabs_exceed_save_limit();
        self.persist_session();
    }

    pub(in crate::explorer) fn restore_active_tab(
        &mut self,
        location: EntryId,
        context: &ComponentContext<Self>,
    ) {
        if !self.restore_tab_search(&location, context) {
            self.load_tab_location(location, context);
            let remembered = self.core.remembered_selection();
            self.pending_selection = (!remembered.is_empty()).then_some(remembered);
        }
    }
    /// 切/开/关标签时要丢掉的一次性状态：对话框、地址栏编辑、提示、双击计时、上一目录的图标/缩略图快照。
    pub(in crate::explorer) fn reset_tab_transients(&mut self) {
        // 图库扫描属于上一个标签，切标签 / 关标签前必须停掉。
        self.cancel_gallery_scan();
        self.gallery_root = None;
        self.tab_file_hover.clear();
        self.dialog = None;
        self.menu = None;
        self.address_editing = false;
        self.clear_address_suggestions();
        self.notice = None;
        self.last_press = None;
        self.drag.clear();
        // 释放列表正在使用的谓词。离开的标签仍保存自己的列条件。
        self.install_column_filters(ColumnFilters::default());
        // 即时筛选不跟着标签走（也不落盘），切走就清空。
        self.icons.clear();
        self.cancel_listing_assets();
        self.bump_assets();
    }
}

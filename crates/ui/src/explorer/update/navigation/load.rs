use super::*;

impl ExplorerView {
    // —— 设置 ——
    /// 恢复标签当前位置。列宽、分组仍按目录，视图模式和排序沿用该标签。
    pub(in crate::explorer) fn load_tab_location(&mut self, location: EntryId, context: &ComponentContext<Self>) {
        self.load_location(location, true, context);
    }

    /// 显示一个已经记录在标签里的位置（后退 / 前进 / 切标签）。
    ///
    /// 与 `navigate` 的区别：**不写历史**，否则后退一次会把"当前位置"再压进后退栈。
    pub(super) fn load_location(&mut self, location: EntryId, preserve_tab_view: bool, context: &ComponentContext<Self>) {
        // 离开回收站时先还原进入前的列集合，再按目标目录套用它的记录。
        self.leave_recycle_bin_columns();
        self.menu = None;
        // 换位置就不再还原"上个标签的选择"：真正要还原的调用方（`select_tab` /
        // 关标签）会在调用本函数**之后**重新设置它。
        self.pending_selection = None;
        // 导航离开目录时结束搜索；切换标签由 restore_active_tab 管理。
        if self.search.is_some() {
            self.clear_search_state();
        }
        self.restore_browse_column_filters();
        // 离开图库：作废在途扫描，别让旧结果覆盖新目录。
        if location != EntryId::Gallery {
            self.cancel_gallery_scan();
        }
        if location == EntryId::Home {
            self.show_home(context);
        } else if location == EntryId::Gallery {
            self.show_gallery(context);
        } else if matches!(location, EntryId::ThisPc) {
            self.show_this_pc(context);
        } else if let Some(path) = location.as_path().map(Path::to_path_buf) {
            self.apply_folder_view(&path, preserve_tab_view);
            self.reveal_nav = true;
            let revision = self.bump_revision();
            self.start_load(path, revision, context);
        } else {
            // 虚拟位置：历史 / 标签跳转已经由 `Tab::go_back` / 标签激活改好当前位置，
            // 这里只负责重新枚举，不能再往后退栈里塞一条（与本地 `load_location` 一致）。
            self.load_virtual(location, None, false, context);
        }
    }
    /// 导航到某个位置并写入历史（导航窗格 / 此电脑格子）。
    pub(in crate::explorer) fn open_location(&mut self, location: EntryId, context: &ComponentContext<Self>) {
        self.leave_recycle_bin_columns();
        if location != EntryId::Gallery {
            self.cancel_gallery_scan();
        }
        if location == EntryId::Gallery {
            self.enter_gallery(context);
        } else if location == EntryId::Home {
            if !self.is_home() || self.core.is_searching() {
                // 主页也会进历史：先保存离开目录时的视口和选区。
                self.remember_departure_state();
                let title = self.home_label();
                if let Some(tab) = self.core.tabs.active_mut() {
                    tab.navigate(location, title);
                }
                self.schedule_persist_session(context);
            }
            self.show_home(context);
        } else if matches!(location, EntryId::ThisPc) {
            self.enter_this_pc(context);
        } else if let Some(path) = location.as_path().map(Path::to_path_buf) {
            self.navigate(path, context);
        } else {
            // 导航窗格的「网络 / 库」等命名空间：算一次新导航，写入后退历史。
            self.load_virtual(location, None, true, context);
        }
    }

    pub(in crate::explorer) fn is_home(&self) -> bool {
        self.core.tabs.active().is_some_and(|tab| tab.location == EntryId::Home)
    }

    pub(in crate::explorer) fn home_label(&self) -> &'static str {
        home_title(self.theme.family())
    }

    pub(in crate::explorer) fn show_home(&mut self, context: &ComponentContext<Self>) {
        self.prepare_aggregate_page();
        // 主页是本地聚合页，地址栏仍应给出可再次输入的地址。
        self.virtual_address = Some(HOME_ADDRESS.to_string());
        let title = self.home_label();
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.title = title.to_string();
        }
        self.load_quick_access(context);
        self.refresh_recent_files(context);
        self.refresh_file_favorites(context);
        self.refresh_home_recommendations(context);
    }

    /// 「打开文件位置」：跳到选中项所在的文件夹并把它选中。
    ///
    /// 只认**第一个有本地路径**的选中项：原生多选时这一项也指向第一项所在目录。
    /// 已经在这个文件夹（且没在搜索态）时只改选择，不做一次无意义的重新加载。
    pub(in crate::explorer) fn open_file_location(&mut self, context: &ComponentContext<Self>) {
        let Some(index) = self
            .core
            .selection
            .primary()
            .or_else(|| self.core.selection.iter().next())
        else {
            self.notice = Some(tr("先选择一个项目").to_string());
            return;
        };
        let Some(entry) = self.core.entry(index) else {
            return;
        };
        let Some(path) = entry.id.as_path().map(Path::to_path_buf) else {
            // 此电脑 / MTP / 压缩包内的项没有"所在文件夹"。
            self.notice = Some(tr("这个位置没有文件路径，无法打开文件位置").to_string());
            return;
        };
        self.reveal_path(path, context);
    }

    pub(in crate::explorer) fn selected_shortcut_path(&self) -> Option<&Path> {
        let entry = self.core.single_selected()?;
        let path = entry.id.as_path()?;
        (!entry.is_dir && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk")))
            .then_some(path)
    }

    pub(super) fn open_shortcut_target(&mut self, context: &ComponentContext<Self>) {
        let Some(shortcut) = self.selected_shortcut_path().map(Path::to_path_buf) else {
            return;
        };
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法读取快捷方式").to_string());
            return;
        };
        let Some(active) = self.core.tabs.active() else { return };
        let tab = Some(active.id.clone());
        let location = active.location.clone();
        context.spawn_background(move |_| {
            let result = host.shortcut_file_target(shortcut.clone());
            Msg::ShortcutTargetResolved { tab, location, shortcut, result }
        });
    }

    /// 跳到 `path` 所在文件夹并把它选中。
    ///
    /// 「打开文件位置」与「最近使用的文件 → 打开文件位置」共用：两者只有"路径从哪来"
    /// 不同，落点语义必须一样（已在当前目录就只改选择，不重新加载）。
    pub(in crate::explorer) fn reveal_path(
        &mut self,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        let Some(parent) = path.parent().map(Path::to_path_buf) else {
            self.notice = Some(tr("这个项目没有上级文件夹").to_string());
            return;
        };
        let current = self
            .core
            .tabs
            .active()
            .and_then(|tab| tab.location.as_path().map(Path::to_path_buf));
        // 搜索态必须走导航：`navigate` 会退出搜索并换成真实目录。
        if self.search.is_none() && current.as_deref().is_some_and(|current| same_path(current, &parent)) {
            let at = self.core.visible_entries().iter().position(|entry| {
                entry.id.as_path().is_some_and(|candidate| same_path(candidate, &path))
            });
            if let Some(at) = at {
                self.core.selection.set_single(at);
                self.reveal_listing_entry(at);
                self.bump_rows();
                self.notice = None;
            } else {
                self.notice = Some(tr("当前视图中看不到目标项目，请检查文件是否存在或是否被筛选").to_string());
            }
            return;
        }
        // 加载完成后按路径选中它（与命令行传文件同一条通道）。
        self.pending_reveal = vec![path];
        self.navigate(parent, context);
    }
    /// 安排下一次盘符轮询。
    ///
    /// 用轮询而不是 `WM_DEVICECHANGE`：0.108 的窗口过程由 Reactor 持有，拿不到
    /// `WM_DEVICECHANGE` 的分发点；而 `GetLogicalDrives` 是一次系统调用（不进 COM、
    /// 不查卷标），两秒一次的代价可以忽略，只有位图真的变了才走完整枚举。
    pub(in crate::explorer) fn schedule_drive_poll(&mut self, context: &ComponentContext<Self>) {
        self.schedule_drive_poll_in(DRIVE_POLL_INTERVAL, context);
    }
    /// 按指定间隔安排下一次盘符核查。
    ///
    /// 设备通知到达时用短间隔（`DEVICE_RECHECK_DELAY`）：卷挂载完成前看到的位图可能
    /// 还是旧的，隔几百毫秒再看一次就能拿到新盘符，不必等满两秒的常规轮询。
    pub(in crate::explorer) fn schedule_drive_poll_in(
        &mut self,
        delay: std::time::Duration,
        context: &ComponentContext<Self>,
    ) {
        self.drive_timer = Some(context.set_timeout(delay, Msg::PollDrives));
    }
    /// 盘符集合变了之后的收尾：当前目录所在盘没了就退回「此电脑」。
    pub(in crate::explorer) fn on_drives_changed(&mut self, context: &ComponentContext<Self>) {
        if let Some(path) = self.current_path() {
            if !drive_present(&path, self.drive_mask) {
                let letter = path
                    .to_string_lossy()
                    .chars()
                    .next()
                    .map(|letter| letter.to_ascii_uppercase())
                    .unwrap_or('?');
                self.show_this_pc(context);
                self.notice = Some(tr_args("驱动器 {drive}: 已断开，已退回「此电脑」", &[("drive", &letter.to_string())]));
                return;
            }
        }
        if self.is_this_pc() {
            self.load_this_pc_icons(context);
        }
        // 导航窗格的盘符列表也跟着换。
        self.load_this_pc_places(context);
        self.bump_rows();
    }
    pub(in crate::explorer) fn navigate(&mut self, path: PathBuf, context: &ComponentContext<Self>) {
        self.leave_recycle_bin_columns();
        // 离开图库（地址栏、面包屑、导航窗格）：作废在途扫描。
        self.cancel_gallery_scan();
        // 先把当前视口和选区记到标签上：这条导航会把当前位置推进历史。
        self.remember_departure_state();
        self.notice = None;
        // 弹层里的命令（例如「显示更多选项」之后的导航）不应该把菜单带到新目录。
        self.menu = None;
        // 拖动中导航（导航窗格落下）后旧目标已不在列表里，高亮必须清掉。
        self.drop_hover = None;
        self.nav_drop_hover = None;
        self.address_editing = false;
        self.clear_address_suggestions();
        // 列筛选按目录生效（原生换目录就清空）；同目录刷新不会走到这里。
        self.install_column_filters(ColumnFilters::default());
        // 离开当前目录就退出搜索：结果属于上一个目录，跟着导航走只会对不上。
        if self.search.is_some() {
            self.clear_search_state();
        }
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.navigate(
                EntryId::from_path(Arc::from(path.as_path())),
                title_for(&path),
            );
        }
        self.core.selection.clear();
        // 换目录等于换了一批名字：上一次的键入前缀不再有意义。
        self.core.type_ahead_reset();
        self.apply_folder_view(&path, false);
        self.reveal_nav = true;
        let revision = self.bump_revision();
        self.start_load(path, revision, context);
        // 标签路径变了：会话要跟上，否则重启回到旧目录。导航是高频路径，走防抖。
        self.schedule_persist_session(context);
    }
    /// 进入虚拟位置（压缩包内 / MTP / 命名空间）。与 `navigate` 同一套收尾，
    /// 区别是不起目录监听、不记「最近使用的文件」、也不展开导航树。
    ///
    /// `title` 是点击时已知的名字（入口项的显示名）；从历史 / 标签切回来时没有，
    /// 先用占位标题，`Msg::LoadedVirtual` 回来后再换成 Shell 的显示名。
    /// `record_history` 为假时（刷新 / 重新枚举）只更新标题，不往后退栈里塞同一个位置。
    pub(in crate::explorer) fn load_virtual(
        &mut self,
        location: EntryId,
        title: Option<String>,
        record_history: bool,
        context: &ComponentContext<Self>,
    ) {
        if location == EntryId::Home {
            if record_history {
                self.open_location(location, context);
            } else {
                self.show_home(context);
            }
            return;
        }
        if location == EntryId::Gallery {
            if record_history {
                self.open_location(location, context);
            } else {
                self.show_gallery(context);
            }
            return;
        }
        if matches!(location, EntryId::ThisPc) {
            self.enter_this_pc(context);
            return;
        }
        if let Some(path) = location.as_path().map(Path::to_path_buf) {
            self.navigate(path, context);
            return;
        }
        // 刷新 / 重新枚举时只换内容：不关地址栏、不清搜索与列筛选，选择交给
        // `apply_snapshot` 按身份还原（与本地目录的 `reload` 一致）。
        self.menu = None;
        self.drop_hover = None;
        self.nav_drop_hover = None;
        if record_history {
            // 进入新的虚拟位置之前，先保存当前文件区视口与选区供后退恢复。
            self.remember_departure_state();
            self.notice = None;
            self.address_editing = false;
            self.clear_address_suggestions();
            self.install_column_filters(ColumnFilters::default());
            if self.search.is_some() {
                self.clear_search_state();
            }
            self.core.selection.clear();
            self.core.type_ahead_reset();
        }
        if record_history && location == EntryId::Network {
            self.ribbon_tab = RibbonTab::Network;
        }
        let title = if location == EntryId::RecycleBin {
            tr("回收站").to_string()
        } else {
            title.unwrap_or_else(|| {
                tr(if location == EntryId::Network { "网络" } else { "此电脑" }).to_string()
            })
        };
        if let Some(tab) = self.core.tabs.active_mut() {
            if record_history {
                tab.navigate(location.clone(), title);
            } else {
                tab.title = title;
            }
        }
        self.reveal_nav = false;
        let revision = self.bump_revision();
        self.start_virtual_load(location, revision, context);
        self.schedule_persist_session(context);
    }
    pub(super) fn start_network_load(&mut self, revision: u64, context: &ComponentContext<Self>) {
        self.virtual_address = Some(NETWORK_ADDRESS.to_owned());
        self.virtual_crumbs = vec![("网络".into(), EntryId::Network)];
        self.core.set_virtual_paste_target(None);
        let Some(shell) = self.shell.clone() else {
            self.loading = false;
            self.error = Some(tr("Shell 线程不可用，无法读取网络").to_string());
            return;
        };
        let refresh = self.displayed_location == Some(EntryId::Network);
        let cancel = self.directory_cancel.clone();
        let completion = context.completion();
        let px = self.icon_px;
        let cache = Arc::clone(&self.icon_cache);
        self.directory_load = Some(context.spawn_background(move |_| {
            let mut entries = Vec::new();
            let mut icons = LoadedIcons::default();
            let result = shell.network_devices(&cancel, px, |batch| {
                for (entry, bitmap) in batch {
                    if let Some(bitmap) = bitmap {
                        let key = entry.icon_key.clone();
                        let cached = cache.lock().unwrap_or_else(|error| error.into_inner())
                            .insert(CacheKey::new(key.clone(), px), bitmap);
                        icons.insert_shared(key, cached);
                    }
                    entries.push(entry);
                }
                let (icons, overlaid) = std::mem::take(&mut icons).into_parts();
                refresh || completion.clone().complete(Msg::NetworkBatch {
                    revision, px,
                    entries: std::mem::take(&mut entries),
                    icons,
                    overlaid,
                    finished: None,
                })
            });
            let (icons, overlaid) = icons.into_parts();
            Msg::NetworkBatch { revision, px, entries, icons, overlaid, finished: Some(result) }
        }));
    }

    pub(super) fn start_virtual_load(
        &mut self,
        location: EntryId,
        revision: u64,
        context: &ComponentContext<Self>,
    ) {
        // 回收站有自己的原生默认列（原位置 / 删除日期）：进入时套用并按文件夹记住。
        if location == EntryId::RecycleBin {
            self.enter_recycle_bin_columns();
            // 大回收站枚举可能较慢，地址栏和搜索范围要先切到正确的位置。
            self.virtual_address = Some("shell:RecycleBinFolder".into());
            self.virtual_crumbs = vec![(tr("回收站").into(), EntryId::RecycleBin)];
        } else {
            self.leave_recycle_bin_columns();
        }
        // 虚拟位置没有文件系统通知；上一目录的监听必须显式丢掉。
        self.watch = None;
        self.begin_listing_load(&location);
        if location == EntryId::Network {
            self.start_network_load(revision, context);
            return;
        }
        let shell = self.shell.clone();
        let cancel = self.directory_cancel.clone();
        self.directory_load = Some(context.spawn_background(move |_| {
            load_virtual_directory(location, shell.as_ref(), revision, &cancel)
        }));
    }
    /// 枚举或上一轮增量读取结束后，继续对账通知中受影响的名称。
    /// 同一目录的读取按批串行，结果在 UI 线程按同样的顺序落地。
    pub(super) fn reconcile_watch(&mut self, context: &ComponentContext<Self>) {
        if self.watch.as_ref().is_some_and(DirectoryWatch::take_missed) {
            self.refresh_watched_address_suggestions(context);
            self.watch_refresh.require_reload();
        }
        if self.loading || self.core.is_searching() {
            return;
        }
        let Some(path) = self.current_path() else {
            return;
        };
        let Some(work) = self.watch_refresh.next() else {
            return;
        };
        let WatchWork::Read { mut removed, dirty } = work else {
            // 缓冲溢出后名称不全，从新监听开始再做一次完整枚举。
            self.reload(context);
            return;
        };

        let revision = self.revision;
        // 读元数据放后台：一次 `stat` 是几十微秒，但一次改名能带出几百个名字，
        // 而且慢盘 / 网络路径上单次就可能几毫秒，不能压在 UI 线程上。
        let task = context.spawn_background(move |cancel| {
            let mut upserted = Vec::new();
            for name in dirty {
                if cancel.is_cancelled() {
                    break;
                }
                match read_entry(&path, &name) {
                    Ok(mut entry) => {
                        cabin_fs_win::cloud::annotate(&mut entry);
                        upserted.push(entry);
                    }
                    // 写入、改名与删除可以落在同一个通知批次，以实际读到的状态为准。
                    Err(PortError::NotFound) => removed.push(name),
                    Err(error) => tracing::debug!(%name, %error, "暂时无法读取变更项"),
                }
            }
            Msg::DirPatched {
                revision,
                delta: SnapshotDelta { removed, upserted },
            }
        });
        self.watch_refresh.track(task);
    }
    pub(in crate::explorer) fn reload(&mut self, context: &ComponentContext<Self>) {
        // 文件操作完成也会请求刷新。搜索期间列表由搜索结果管理，退出时会重新枚举。
        if self.core.is_searching() {
            return;
        }
        if self.is_home() {
            self.show_home(context);
            return;
        }
        if self.is_gallery() {
            self.show_gallery(context);
            return;
        }
        // 此电脑页没有目录可枚举：刷新盘符 + 容量 + 图标即可。
        if self.is_this_pc() {
            self.drives = drives();
            self.refresh_nav_roots(NavRootReasons::THIS_PC, context);
            self.load_this_pc_icons(context);
            self.bump_rows();
            return;
        }
        let Some(path) = self.current_path() else {
            // 虚拟位置没有本地路径：按标签记下的 `EntryId` 重新枚举。
            if let Some(location) = self.core.active_location().map(|id| (*id).clone()) {
                if !matches!(location, EntryId::Path(_) | EntryId::ThisPc) {
                    self.load_virtual(location, None, false, context);
                }
            }
            return;
        };
        // 刷新不重新展开导航树：用户折叠过的层级不应该被一次自动重扫撑开。
        self.reveal_nav = false;
        let revision = self.bump_revision();
        self.start_load(path, revision, context);
    }

}

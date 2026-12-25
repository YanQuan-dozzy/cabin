use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn select_pending_listing_entries(&mut self) -> Option<usize> {
        // 新建和改名的目标应选中并能看见，即使它落入先前折叠的组。
        let mut reveal = self.pending_select.take()
            .and_then(|name| self.core.index_of_name(&name));
        if let Some(index) = reveal {
            self.expand_listing_group(index);
            self.core.selection.set_single(index);
        }

        // 还原标签选区以条目身份为准。命令行或单实例明确定位的文件优先。
        if let Some(ids) = self.pending_selection.take() {
            let hits: Vec<_> = ids.iter().filter_map(|id| {
                self.core.visible_entries().iter().position(|entry| &entry.id == id)
            }).collect();
            self.core.selection.select_many(hits, false);
        }
        if !self.pending_reveal.is_empty() {
            let hits = reveal_indices(self.core.visible_entries(), &self.pending_reveal);
            self.pending_reveal.clear();
            if !hits.is_empty() {
                for &index in &hits {
                    self.expand_listing_group(index);
                }
                self.core.selection.select_many(hits, false);
                reveal = self.core.selection.focus();
            }
        }
        // 命令行多目标：每个标签只在自己首次加载时恢复自己那份待选文件。
        if let Some(id) = self.core.tabs.active_id() {
            if let Some(position) = self.launch_reveal.iter().position(|(tab, _)| *tab == id) {
                let (_, files) = self.launch_reveal.remove(position);
                let hits = reveal_indices(self.core.visible_entries(), &files);
                if !hits.is_empty() {
                    for &index in &hits {
                        self.expand_listing_group(index);
                    }
                    self.core.selection.select_many(hits, false);
                    reveal = self.core.selection.focus();
                }
            }
        }
        reveal.filter(|index| self.core.selection.contains(*index))
    }

    pub(in crate::explorer) fn update_navigation(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::CachedListing {
                revision,
                location,
                entries,
            } => self.accept_cached_listing(revision, location, entries),
            Msg::Loaded {
                revision,
                location,
                entries,
                icon_requests,
                error,
            } => {
                // 过期结果直接丢：用户已经切走了，再贴上去会闪回旧目录。
                if revision != self.revision
                    || self.directory_cancel.is_cancelled()
                    || self.core.is_searching()
                {
                    return;
                }
                self.directory_load = None;
                let id = EntryId::from_path(Arc::from(location.as_path()));
                self.displayed_location = error.is_none().then(|| id.clone());
                if let Some(tab) = self.core.tabs.active_mut() {
                    tab.location = id;
                    tab.title = title_for(&location);
                }
                self.core.apply_snapshot(entries);
                let mut pictures_default = false;
                if error.is_none() {
                    self.column_template = self.core.column_template();
                    self.apply_template_columns(&location);
                    pictures_default = self.apply_pictures_default_view(&location);
                }
                let reveal = self.select_pending_listing_entries();
                // 历史记录只记真正加载成功的目录：权限不足 / 中途被删的路径不该出现在「最近」里。
                if let Some(text) = location.to_str().filter(|_| error.is_none()) {
                    self.core.settings.recent.visit(text);
                    // 刷新、监听溢出重扫和列布局切换不增加最近位置的访问次数。
                    if self.reveal_nav {
                        if let Some(host) = &self.shell {
                            let _ = host.record_jump_folder(location.clone());
                        }
                    }
                }
                self.loading = false;
                self.error = error;
                self.bump_rows();
                if let Some(index) = reveal {
                    self.reveal_loaded_listing_entry(index, context);
                }
                // 与原生一致：进入目录后把导航树展到它，当前文件夹保持高亮可见。
                // 刷新 / 监听重扫不展开（`reload` 会把标记清掉），免得手动折叠的树被撑开。
                if std::mem::take(&mut self.reveal_nav) && self.core.settings.nav_expand && self.error.is_none() {
                    self.expand_nav_to(&location, context);
                }
                // 枚举期间积累的变化在权威快照落地后对账。
                self.reconcile_watch(context);
                if !self.loading && self.error.is_none() {
                    if pictures_default {
                        // 视图模式刚切到大图标：按新尺寸重新收集图标请求，
                        // 目录加载任务带回来的是旧模式的尺寸。
                        self.reload_icons(context);
                    } else {
                        self.load_icons(icon_requests, context);
                    }
                }
                // 列可见时补读标记 / 作者 / 标题：目录枚举不带这些属性。
                self.schedule_property_scan(context);
            }
            Msg::NetworkBatch { revision, px, entries, icons, overlaid, finished } => {
                if revision != self.revision || !self.loading || !self.core.is_network()
                    || self.directory_cancel.is_cancelled()
                {
                    return;
                }
                if px == self.icon_px && !(icons.is_empty() && overlaid.is_empty()) {
                    self.icons.extend(LoadedIcons::from_parts(icons, overlaid));
                    self.bump_assets();
                }
                if self.displayed_location == Some(EntryId::Network) {
                    // F5 期间保留原有列表，完整结果回来后仍按 PIDL 恢复选区。
                    if matches!(finished, Some(Ok(()))) {
                        self.core.apply_snapshot(entries);
                    }
                } else if !entries.is_empty() {
                    self.core.append_snapshot(entries);
                }
                if let Some(result) = finished {
                    self.directory_load = None;
                    self.loading = false;
                    self.displayed_location = Some(EntryId::Network);
                    if let Err(error) = result {
                        if self.core.is_empty() {
                            self.error = Some(error.to_string());
                        } else {
                            self.notice = Some(tr_args("网络发现未完成：{error}", &[("error", &error.to_string())]));
                        }
                    }
                    if !self.core.selection.is_empty() {
                        self.pending_selection = None;
                    }
                    if let Some(index) = self.select_pending_listing_entries() {
                        self.reveal_loaded_listing_entry(index, context);
                    }
                    if px != self.icon_px {
                        self.reload_icons(context);
                    }
                    self.schedule_property_scan(context);
                }
                self.bump_rows();
            }
            Msg::LoadedVirtual {
                revision,
                location,
                title,
                parent,
                address,
                crumbs,
                paste_target,
                entries,
                icon_requests,
                error,
            } => {
                if revision != self.revision
                    || self.directory_cancel.is_cancelled()
                    || self.core.is_searching()
                {
                    return;
                }
                self.directory_load = None;
                self.core.set_virtual_paste_target(paste_target.then(|| location.clone()));
                self.displayed_location = error.is_none().then(|| location.clone());
                if let Some(tab) = self.core.tabs.active_mut() {
                    tab.location = location;
                    tab.title = title;
                }
                self.core.apply_snapshot(entries);
                self.virtual_parent = parent;
                self.virtual_address = address;
                self.virtual_crumbs = crumbs;
                let reveal = self.select_pending_listing_entries();
                self.loading = false;
                self.error = error;
                self.bump_rows();
                if let Some(index) = reveal {
                    self.reveal_loaded_listing_entry(index, context);
                }
                if self.error.is_none() {
                    self.load_icons(icon_requests, context);
                }
                self.schedule_property_scan(context);
            }
            Msg::DirChanged { revision, change } => {
                // 监听线程已退出：最多补一次整目录重读，并记住这个目录不再安装监听。
                // 否则 WSL 这类不支持 `ReadDirectoryChangesW` 的路径会陷入
                // 「安装失败 → 重载 → 再安装」的死循环，列表持续重置、滚动条跟着卡顿。
                if change.lost {
                    let action = lost_watch_action(revision, self.revision, self.loading);
                    if action == LostWatch::Ignore {
                        return;
                    }
                    // 先记下「这个目录不能再装监听」，再重读；重读里的 `start_load`
                    // 据此跳过安装，循环才会断掉。
                    self.watch = None;
                    self.watch_unavailable = self.current_path();
                    if action == LostWatch::Reload && !self.core.is_searching() {
                        self.reload(context);
                    }
                    return;
                }
                let action = watch_action(revision, self.revision, self.loading, &change);
                if action == WatchAction::Ignore {
                    return;
                }
                if affects_address_suggestions(&change) {
                    self.refresh_watched_address_suggestions(context);
                }
                // 搜索结果不是当前目录的快照。退出搜索会重新枚举，因此无需保留通知。
                if self.core.is_searching() {
                    return;
                }
                self.watch_refresh.queue(change);
                if action == WatchAction::Reload {
                    self.reconcile_watch(context);
                }
            }
            Msg::DirPatched { revision, delta } => {
                // 迟到的补丁：用户已经切目录或手动刷新过，这一批名字属于旧目录。
                if revision != self.revision
                    || !self.watch_refresh.finish()
                    || self.core.is_searching()
                {
                    return;
                }
                // 有溢出时直接等完整快照，免得不完整的补丁先清掉选择。
                self.reconcile_watch(context);
                if self.loading {
                    return;
                }
                // 被监听补丁覆盖的条目可能刚改过属性（例如在详情窗格保存标题）。
                // 记下身份，补丁落地后把它们重新排进属性队列，否则列里一直是旧值。
                let refreshed: Vec<_> = delta
                    .upserted
                    .iter()
                    .map(|entry| entry.id.clone())
                    .collect();
                let link_changed = delta.upserted.iter().any(|entry| entry.icon_key.shortcut.is_some());
                let stats = self.core.apply_delta(delta);
                if stats.is_empty() {
                    return;
                }
                self.bump_rows();
                if stats.added > 0 || link_changed {
                    // 新项可能带来没见过的扩展名；命中缓存时只剩几次查表。
                    self.reload_icons(context);
                }
                // 监听补丁可能带来新文件，把没读过的条目补进属性队列。
                self.invalidate_property_scan(&refreshed);
                self.schedule_property_scan(context);
            }
            Msg::EntryProperties {
                revision,
                mode,
                requested,
                values,
            } => self.update_entry_properties(revision, mode, requested, values, context),
            Msg::WindowHandle(hwnd) => {
                if self.hwnd != hwnd {
                    self.preview.clear_shell();
                    // 系统共享订阅以 HWND 为作用域，换句柄后不能继续使用旧窗口的请求。
                    self.native_share = None;
                    if let Some(task) = self.share_load.take() {
                        task.cancel();
                    }
                }
                self.hwnd = hwnd;
                self.window_active = hwnd != 0 && hwnd == cabin_shell_win::foreground_window();
                let activation = context.completion();
                cabin_shell_win::watch_window_activation(hwnd, move |active| {
                    let _ = activation.clone().complete(Msg::WindowActivationChanged { hwnd, active });
                });
                // 位置已经在 `view()` 的初始声明里恢复过；这里记下快照，避免第一次轮询
                // 把"刚恢复的矩形"当成用户改动又写一遍。
                self.placement_snapshot = cabin_shell_win::window_placement(hwnd);
                self.persist_session();
                crate::instance_windows::register(hwnd, context.completion());
                // 窗口一有句柄就把 QAT 的点击区挖出来（放在这里是因为子类过程要 HWND）。
                self.sync_qat_hit_area();
                // 窗口起来之后才开始轮询：定时器要挂在消息泵上。
                if self.drive_timer.is_none() {
                    self.schedule_drive_poll(context);
                }
                // 卷设备变化先于两秒轮询到达：插拔 U 盘时由系统直接叫醒。
                // 注册失败只影响即时性，轮询仍在兜底（`shell-win/device.rs`）。
                {
                    let completion = context.completion();
                    cabin_shell_win::watch_volumes(hwnd, move || {
                        let _ = completion.clone().complete(Msg::DevicesChanged);
                    });
                }
                // Shell 命名空间变化：桌面镜像 / 快速访问 / 此电脑子项不再只靠窗口激活刷新。
                // 根的 PIDL 要在 Shell 线程上解析，窗口上的注册必须回到 UI 线程（`Msg::ShellWatchRoots`）。
                if let Some(host) = self.shell.clone() {
                    context.spawn_background(move |_| {
                        Msg::ShellWatchRoots(host.shell_watch_roots().unwrap_or_default())
                    });
                }
                // 系统强调色 / 高对比度 / 主题包：Reactor 只交回亮暗，其它系统色在这里跟。
                {
                    let completion = context.completion();
                    cabin_shell_win::watch_system_theme(hwnd, move || {
                        let _ = completion.clone().complete(Msg::SystemThemeChanged);
                    });
                }
                // 上次异常退出时留下的其它窗口：各开一个，并带上它自己那一份位置。
                // 正常退出的文件里只有一个窗口，这里不会做任何事。
                for session in std::mem::take(&mut self.pending_windows) {
                    let Some(startup) = Startup::from_session(session) else {
                        continue;
                    };
                    if !context.open_window::<ExplorerView>(startup) {
                        break;
                    }
                }
            }
            Msg::PollDrives => {
                self.drive_timer = None;
                // 如果接受回执的唤醒因消息队列满而丢失，轮询仍能完成移动。
                self.poll_tab_transfer(context);
                self.load_visible_thumbnails(context);
                // 与其他窗口通知一样，队列满时靠已有轮询重新采样。
                self.window_active = self.hwnd != 0 && self.hwnd == cabin_shell_win::foreground_window();
                self.poll_recent_files(context);
                self.poll_file_favorites(context);
                self.poll_home_recommendations(context);
                // 顺带采样窗口位置：纯窗口移动不触发 `Resized`，靠这两秒一次的轮询兜住。
                self.remember_placement(context);
                let mask = drive_mask();
                if mask != self.drive_mask {
                    self.drive_mask = mask;
                    self.drives = drives();
                    self.on_drives_changed(context);
                }
                if self.directory_load.as_ref().is_some_and(ComponentTask::is_rejected) {
                    // 目录结果可能在消息队列满时丢失，用现有轮询重试并保留导航意图。
                    let reveal_nav = self.reveal_nav;
                    self.reload(context);
                    self.reveal_nav = reveal_nav;
                }
                // 通知或后台结果可能被消息队列拒绝，目录空闲时也要能继续对账。
                self.reconcile_watch(context);
                if matches!(&self.address_suggest_source, AddressSuggestionSource::Loading { task, .. } if task.is_rejected()) {
                    self.request_address_suggestions(context);
                }
                if self.menu.as_ref().is_some_and(OpenMenu::crumb_load_rejected) {
                    self.menu = None;
                    self.notice = Some(tr("未能读取子文件夹，请重试").to_string());
                }
                // 无论变没变都要续上：`ComponentTimer` 是一次性的。
                self.schedule_drive_poll(context);
            }
            Msg::DevicesChanged => {
                self.drive_timer = None;
                // 设备通知可能早于卷挂载完成（`DBT_DEVICEARRIVAL` 之后盘符才出现），
                // 所以先按当前位图刷一次，再在 700ms 后补一次核查；没变化就不重绘。
                let mask = drive_mask();
                if mask != self.drive_mask {
                    self.drive_mask = mask;
                    self.drives = drives();
                    self.on_drives_changed(context);
                }
                self.schedule_drive_poll_in(DEVICE_RECHECK_DELAY, context);
            }
            Msg::Navigate(path) => self.navigate(path, context),
            Msg::NewTab => self.new_tab(context),
            Msg::NewWindow => self.open_new_window(context),
            Msg::TabSelected(Some(index)) => self.select_tab(index, context),
            Msg::TabSelected(None) => {}
            Msg::TabClose(key) => self.close_tab_by_key(&key, context),
            Msg::TabDuplicate(id) => self.duplicate_tab(&id, context),
            Msg::ReopenClosedTab => self.reopen_closed_tab(context),
            Msg::TabCloseGroup(id, scope) => self.close_tab_group(&id, scope, context),
            Msg::TabReorder { source, anchor, before } => {
                if self.core.tabs.move_tab_relative(&source, &anchor, before) {
                    self.persist_session();
                }
            }
            Msg::DetachTab(id, point) => self.detach_tab(id, point, context),
            Msg::TabDetachFinished(result) => self.finish_detach_tab(result, context),
            Msg::GoUp => {
                let Some(current) = self.current_path() else {
                    return;
                };
                // WSL 发行版在 `Path` 里是 UNC 根（`parent()` 为 None），不能落到「此电脑」：
                // 它的上一级是「Linux」根（发行版列表），并选中刚离开的发行版。
                if cabin_core::breadcrumb::is_wsl_path(&current)
                    && !cabin_core::breadcrumb::is_wsl_root(&current)
                {
                    if let Some(root) = self
                        .wsl
                        .root
                        .clone()
                        .or_else(|| cabin_core::breadcrumb::wsl_root(&current))
                    {
                        let child = EntryId::from_path(Arc::from(current.as_path()));
                        self.navigate(root, context);
                        self.pending_selection = Some(vec![child]);
                        return;
                    }
                }
                if cabin_shell_win::unc_server_root(&current.to_string_lossy()).is_some() {
                    // 服务器根的上一级是「网络」，带不带尾部反斜杠都一样。
                    self.open_network_place(context);
                    return;
                }
                let child = EntryId::from_path(Arc::from(current.as_path()));
                match current.parent().map(Path::to_path_buf) {
                    Some(parent) => {
                        self.navigate(parent, context);
                        // 原生「上一级」回到父目录后会选中刚离开的那个文件夹。
                        self.pending_selection = Some(vec![child]);
                    }
                    // 盘根再往上就是「此电脑」，并选中这块盘（原生同款）。
                    None if current.has_root() => {
                        self.enter_this_pc(context);
                        self.this_pc_selected = Some(child);
                    }
                    None => {}
                }
            }
            Msg::Back => self.go_back(context),
            Msg::Forward => self.go_forward(context),
            Msg::HistoryJump { forward, steps } => self.jump_history(forward, steps, context),
            Msg::OpenPaths(request) => self.open_external_paths(request, context),
            Msg::AddressEdit => self.begin_address_edit(context),
            Msg::CrumbControlPressed(x, y) => self.crumb_press = Some((x, y)),
            Msg::CrumbFolderMenu { tab, parent, branch } => {
                if tab == self.core.tabs.active_id() {
                    self.open_crumb_folders(parent, branch, context);
                }
            }
            Msg::CrumbFoldersRead { request, branch, entries } => {
                self.finish_crumb_folders(&request, branch.as_ref(), entries);
            }
            Msg::AddressBarPressed {
                window_x,
                window_y,
            } => {
                // 同一次点击如果先落在面包屑某一段上，那条消息会先到并记下坐标；
                // 这里认出坐标相同就直接吃掉，不然点导航会顺带把地址栏切成编辑态。
                let on_crumb = self.crumb_press.take().is_some_and(|(x, y)| {
                    (x - window_x).abs() <= 0.5 && (y - window_y).abs() <= 0.5
                });
                if !on_crumb {
                    self.begin_address_edit(context);
                }
            }
            Msg::CrumbPressed {
                target,
                window_x,
                window_y,
            } => {
                self.crumb_press = Some((window_x, window_y));
                self.navigate(target, context);
            }
            Msg::CrumbEntry {
                target,
                window_x,
                window_y,
            } => {
                self.crumb_press = Some((window_x, window_y));
                // 已经在这一段上：不重复写后退历史。
                if self.core.active_location().as_deref() != Some(&target) {
                    self.open_location(target, context);
                }
            }
            Msg::FocusAddressEditor { attempt } => self.focus_address_editor(attempt, context),
            Msg::AddressDraft(text) => {
                if self.address_editing {
                    // 我们把补全写进输入框也会回到这里（`TextChanged` 不区分来源）。
                    // 这种回填不算用户输入：草稿仍是敲进去的那一段。
                    if self
                        .address_inline
                        .as_ref()
                        .is_some_and(|inline| inline.text == text)
                    {
                        return;
                    }
                    let displayed = self.address_display().to_string();
                    self.address_inline = None;
                    // 删掉选中后缀（或草稿尾部）时不立刻补回来，否则退格删不动。
                    self.address_inline_suppressed =
                        inline_suppressed_by_edit(&displayed, &text);
                    self.address_draft = text;
                    self.request_address_suggestions(context);
                }
            }
            Msg::AddressSubmit => self.submit_address(context),
            Msg::AddressPathClassified { path, is_dir } => {
                if is_dir {
                    self.navigate(path, context);
                } else {
                    // 原生地址栏回车打开文件；沿用条目打开的 Shell 谓词与最近记录。
                    self.open_path(path, context);
                }
            }
            Msg::AddressCommandLaunched { command, error } => {
                self.notice = Some(match error {
                    Some(error) => tr_args("无法启动「{command}」：{error}", &[("command", &command), ("error", &error.to_string())]),
                    None => tr_args("已启动「{command}」", &[("command", &command)]),
                });
            }
            Msg::AddressCancel => {
                self.address_editing = false;
                self.clear_address_suggestions();
            }
            Msg::AddressSuggestions {
                token,
                prefix,
                scan,
            } => self.apply_address_suggestions(token, prefix, scan, context),
            Msg::NetworkSuggestions {
                token,
                parent,
                entries,
            } => self.apply_network_suggestions(token, parent, entries, context),
            Msg::AddressSuggestionStep(step) => self.step_address_suggestion(step),
            Msg::AddressSuggestionAccept => self.accept_address_suggestion(context),
            Msg::AddressSuggestionChosen { path, is_dir } => {
                self.choose_address_suggestion(path, is_dir, context);
            }
            Msg::AddressCaretToEnd { attempt } => self.focus_address_caret(attempt, context),
            Msg::AddressInlineSelect { attempt } => self.focus_address_inline(attempt, context),
            Msg::AddressResolved(result) => match result {
                // 地址栏是一次新的导航：本地路径与虚拟位置都要写后退历史。
                Ok(location) => self.open_location(location, context),
                Err(error) => self.notice = Some(tr_args("无法解析地址：{error}", &[("error", &error.to_string())])),
            },
            Msg::OpenNamespace(namespace) => self.open_namespace(namespace, context),
            Msg::OpenLocation(id) => self.open_location(id, context),
            Msg::OpenFileLocation => self.open_file_location(context),
            Msg::OpenShortcutTarget => self.open_shortcut_target(context),
            Msg::ShortcutTargetResolved { tab, location, shortcut, result } => {
                if self.core.tabs.active_id() == tab
                    && self.core.tabs.active().is_some_and(|active| active.location == location)
                    && self.selected_shortcut_path() == Some(shortcut.as_path())
                {
                    match result {
                        Ok(path) => self.reveal_path(path, context),
                        Err(error) => self.notice = Some(tr_args("无法打开快捷方式的目标位置：{error}", &[("error", &error.to_string())])),
                    }
                }
            }
            Msg::ThisPc => self.enter_this_pc(context),
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_navigation 收到不属于本域的消息"),
        }
    }
}

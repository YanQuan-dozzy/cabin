use super::*;

impl ExplorerView {
    /// 导航行的系统属性表：右键「属性」与 `Alt+Enter` 共用。
    pub(in crate::explorer) fn open_nav_properties(&mut self, path: PathBuf, context: &ComponentContext<Self>) {
        let id = EntryId::from(path);
        if self.try_open_drive_properties(std::slice::from_ref(&id), context) {
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法打开属性").to_string());
            return;
        };
        context.spawn_background(move |_| {
            let error = host
                .open_properties(&id)
                .err()
                .map(|error| tr_args("属性：{error}", &[("error", &error.to_string())]));
            Msg::NavMenuActionDone(error)
        });
    }
    /// 主页文件的右键菜单需要主窗口作为 Win32 模态菜单的宿主。
    pub(in crate::explorer) fn show_home_file_menu(
        &mut self,
        path: PathBuf,
        can_remove_recent: bool,
        context: &ComponentContext<Self>,
    ) {
        // 收藏夹和最近记录各有移除操作。收藏行只接受取消收藏，避免过时的行再次添加收藏。
        let favorite = self
            .file_favorite_action(&path)
            .filter(|&favorite| !favorite || can_remove_recent);
        if self.uses_overlay_menus() {
            let rows = self.home_file_menu_rows(&path, can_remove_recent, favorite);
            self.open_context_menu_here(rows);
            return;
        }
        match recent_file_menu(self.hwnd, can_remove_recent, favorite) {
            Err(error) => self.notice = Some(tr_args("导航菜单失败：{error}", &[("error", &error.to_string())])),
            Ok(None) => {}
            Ok(Some(RecentFileChoice::Open)) => {
                let _ = context.sender().send(Msg::OpenPath(path));
            }
            Ok(Some(RecentFileChoice::ShowInFolder)) => self.reveal_path(path, context),
            Ok(Some(RecentFileChoice::SetFavorite(favorite))) => {
                self.change_file_favorite(path, favorite, context);
            }
            Ok(Some(RecentFileChoice::Remove)) => {
                self.remove_recent_file(&path, context);
                self.notice = Some(tr("已从 Cabin 的最近使用记录中移除").to_string());
            }
            Ok(Some(RecentFileChoice::Properties)) => self.open_nav_properties(path, context),
        }
    }

    /// 主页的命令栏菜单独立于右键样式，经典视图列表没有窗格和显示开关。
    pub(in crate::explorer) fn show_view_menu(&mut self, context: &ComponentContext<Self>) {
        if self.core.is_win11_home() {
            self.open_home_view_menu();
            return;
        }
        if self.uses_overlay_menus() {
            self.open_dropdown(self.view_menu_rows());
            return;
        }
        match view_menu(self.hwnd, self.listing_view_mode(), self.theme.family()) {
            Ok(Some(mode)) => self.switch_view(mode, context),
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开视图菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }

    /// 文件夹空白处的背景菜单。
    ///
    /// 两种观感（菜单样式为 Win11 时）先弹自绘精简菜单（26H2 形状）；回收站、虚拟位置与
    /// 菜单样式 Win10 仍交给 Win32 的经典菜单。
    pub(in crate::explorer) fn queue_background_menu(
        &mut self,
        context: &ComponentContext<Self>,
        anchor: Option<(f64, f64)>,
        extended: bool,
    ) {
        if self.core.is_network() {
            if self.uses_overlay_menus() && !extended {
                let at = anchor.or_else(|| cursor_client_dip(self.hwnd)).unwrap_or_default();
                self.open_network_background_menu(at, context);
            } else {
                self.queue_classic_background_menu(context, extended);
            }
            return;
        }
        // 图库不是 Shell 文件夹，`TrackPopupMenuEx` 的背景项没有可作用的位置。
        if self.is_gallery() {
            self.notice = Some(tr("图库没有文件夹背景菜单；用命令栏的排序 / 查看即可").to_string());
            return;
        }
        // 样式选 Win10 时整条走经典菜单：自绘层只为 Win11 样式服务。
        let overlay = self.uses_overlay_menus()
            && self.core.folder_kind() != FolderKind::RecycleBin
            && self.current_path().is_some();
        if overlay {
            let one_step = self.core.settings.menu_one_step;
            // 「新建」子菜单直接来自注册表；一步模式下与系统项一起在后台准备，
            // 首次右键不在 UI 线程读注册表。非一步保持原来的同步读取。
            if !one_step && self.new_item_types.is_empty() {
                self.new_item_types = cabin_shell_win::new_item_types();
            }
            if !one_step {
                self.load_new_item_icons(context);
            }
            let target = self
                .current_path()
                .map(|path| ShellMenuTarget::Background(EntryId::from(path)));
            let generation = self.begin_overlay_menu(target, context);
            let at = anchor
                .or_else(|| cursor_client_dip(self.hwnd))
                .unwrap_or((0.0, 0.0));
            let rows = self.background_menu_rows();
            self.open_overlay_menu(at, rows, generation);
            return;
        }
        self.queue_classic_background_menu(context, false);
    }

    /// Win32 经典文件夹背景菜单（菜单样式 Win10、回收站、虚拟位置与「显示更多选项」共用）。
    ///
    /// 原生这张菜单的前半截是视图提供的（查看 / 排序方式 / 分组依据 / 刷新 / 粘贴 / 撤销），
    /// Shell 只给后半截（第三方扩展 / 授予访问权限 / 新建 / 属性），所以把当前视图状态一起
    /// 传过去。菜单在 **UI 线程**上模态显示：`TrackPopupMenuEx` 要求 owner 属于调用线程、
    /// 且是前台窗口；把前台切给别的线程的隐藏窗口会让第三方输入法死锁。
    pub(in crate::explorer) fn queue_classic_background_menu(
        &mut self,
        context: &ComponentContext<Self>,
        extended: bool,
    ) {
        let Some(active) = self.core.tabs.active() else {
            return;
        };
        let tab = active.id.clone();
        let folder = active.location.clone();
        let has_clipboard = self.core.clipboard.is_some();
        let state = BackgroundMenuState {
            view: self.listing_view_mode(),
            family: self.theme.family(),
            sort: self.core.sort_spec(),
            group_by: self.core.group_by(),
            in_recycle_bin: self.core.folder_kind() == FolderKind::RecycleBin,
            can_paste: self.core.command_state(CommandId::Paste).enabled,
            // 原生「粘贴快捷方式」要有东西可粘：剪贴板空着就置灰。
            can_paste_shortcut: has_clipboard && folder.as_path().is_some(),
            undo: self.core.undo_description(),
        };
        let filter = self.classic_menu_filter(cabin_core::menu::MenuSurface::Background);
        let network = self.core.is_network();
        self.queue_context_menu(context, move |owner, position| {
            let outcome = if network {
                cabin_shell_win::network_background_menu(owner, &state, position, &filter, extended)
            } else {
                cabin_shell_win::background_menu(&folder, owner, &state, position, &filter)
            };
            Msg::BackgroundMenuDone {
                tab,
                folder,
                network_root: network,
                outcome,
            }
        });
    }

    pub(in crate::explorer) fn apply_background_menu_outcome(
        &mut self,
        outcome: PortResult<BackgroundMenuChoice>,
        context: &ComponentContext<Self>,
    ) {
        match outcome {
            Ok(BackgroundMenuChoice::Cancelled) => {}
            Ok(BackgroundMenuChoice::View(mode)) => self.switch_view(mode, context),
            Ok(BackgroundMenuChoice::Sort(key)) => {
                self.core.toggle_sort(key);
                self.remember_folder_view();
                self.persist_settings();
                self.bump_rows();
                self.schedule_property_scan(context);
            }
            Ok(BackgroundMenuChoice::SortDirection(direction)) => {
                let mut spec = self.core.sort_spec();
                spec.direction = direction;
                self.core.set_sort(spec);
                self.remember_folder_view();
                self.persist_settings();
                self.bump_rows();
            }
            Ok(BackgroundMenuChoice::Group(key)) => self.run_menu_command(MenuCommand::Group(key), context),
            Ok(BackgroundMenuChoice::Refresh) => self.reload(context),
            Ok(BackgroundMenuChoice::Paste) => self.paste(context),
            Ok(BackgroundMenuChoice::PasteShortcut) => self.paste_shortcut(context),
            Ok(BackgroundMenuChoice::Undo) => self.undo_last(context),
            Ok(BackgroundMenuChoice::OpenTerminal) => self.open_terminal(context),
            Ok(BackgroundMenuChoice::Properties) => self.folder_properties(context),
            Ok(BackgroundMenuChoice::CustomizeMenu) => self.open_settings(true, context),
            // Shell 自己跑完了（新建 / 第三方扩展）：可能动过磁盘。
            Ok(BackgroundMenuChoice::Shell) => self.reload(context),
            Err(error) => self.notice = Some(tr_args("无法打开右键菜单：{error}", &[("error", &error.to_string())])),
        }
    }
    /// 背景菜单的「自定义文件夹…」：系统属性表的「自定义」页。
    ///
    /// 不自己拼 `desktop.ini`：图标 / 文件夹类型 / 提示文字都由系统那一页写入，
    /// 属性位与 `SHChangeNotify` 也归它。失败必须在状态栏说明（不能静默）。
    pub(in crate::explorer) fn customize_folder(&mut self, context: &ComponentContext<Self>) {
        let Some(location) = self.core.tabs.active().map(|tab| tab.location.clone()) else {
            return;
        };
        if location.as_path().is_none() {
            self.notice = Some(tr("这个位置不能自定义文件夹").to_string());
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法打开文件夹自定义").to_string());
            return;
        };
        self.notice = None;
        context.spawn_background(move |_| {
            let error = host
                .customize_folder(&location)
                .err()
                .map(|error| {
                    tr_args(
                        "打开文件夹自定义失败：{error}",
                        &[("error", &error.to_string())],
                    )
                });
            // 「自定义」页可能改过 desktop.ini（图标 / 优化类型），回来要重读目录。
            Msg::OpDone {
                refresh: true,
                clear_clipboard: false,
                error,
                undo: None,
            }
        });
    }
    /// 背景菜单的「属性」：当前目录自己的属性表（原生也是同一个对话框）。
    pub(in crate::explorer) fn folder_properties(&mut self, context: &ComponentContext<Self>) {
        if self.core.is_network() {
            self.run_system_task(SystemTask::NetworkSharingCenter, context);
            return;
        }
        let Some(location) = self.core.tabs.active().map(|tab| tab.location.clone()) else {
            return;
        };
        if location.as_path().is_none() {
            self.notice = Some(tr("这个位置没有属性表").to_string());
            return;
        }
        if self.try_open_drive_properties(std::slice::from_ref(&location), context) {
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法读取属性").to_string());
            return;
        };
        self.notice = None;
        context.spawn_background(move |_| {
            let error = host
                .open_properties(&location)
                .err()
                .map(|error| tr_args("打开属性失败：{error}", &[("error", &error.to_string())]));
            Msg::OpDone {
                refresh: false,
                clear_clipboard: false,
                error,
                undo: None,
            }
        });
    }
    /// 按下即选中，松手才弹菜单。后台采样可以跨过行、窗口和屏幕边缘。
    pub(in crate::explorer) fn wait_for_right_gesture(
        &mut self,
        origin: (f64, f64),
        extended: bool,
        context: &ComponentContext<Self>,
    ) {
        use cabin_shell_win::drag::DragButton;
        self.right_press_generation = self.right_press_generation.wrapping_add(1);
        let generation = self.right_press_generation;
        let hwnd = self.hwnd;
        if hwnd == 0 || !DragButton::Right.down() {
            self.open_pressed_item_menu(origin, extended, context);
            return;
        }
        let items = self.core.selected_ids();
        let revision = self.revision;
        context.spawn_background(move |cancel| {
            let action = loop {
                if cancel.is_cancelled() || DragButton::Right.cancelled()
                    || cabin_shell_win::foreground_window() != hwnd
                {
                    break RightPress::Cancel;
                }
                let Some((x, y)) = cursor_client_dip(hwnd) else { break RightPress::Cancel };
                if let Some(action) = right_press_action(DragButton::Right.down(), x - origin.0, y - origin.1) {
                    break action;
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
            };
            Msg::RightGesture { generation, revision, items, origin, extended, action }
        });
    }

    pub(in crate::explorer) fn open_pressed_item_menu(
        &mut self,
        origin: (f64, f64),
        extended: bool,
        context: &ComponentContext<Self>,
    ) {
        if self.core.is_network() {
            // 多选和打印机、媒体设备等由网络提供程序为整个选区决定可用命令。
            if let Some((item, path)) = self.network_computer().filter(|_| self.uses_overlay_menus() && !extended) {
                self.open_network_menu(origin, item, &path, context);
            } else {
                self.queue_classic_item_menu(extended, context);
            }
        } else if self.uses_overlay_menus() && !extended {
            self.prepare_item_menu(context);
            let target = ShellMenuTarget::Items(self.core.selected_ids());
            let generation = self.begin_overlay_menu(Some(target), context);
            let rows = self.item_menu_rows();
            self.open_overlay_menu(origin, rows, generation);
        } else {
            self.queue_classic_item_menu(extended, context);
        }
    }

    /// Win11 自绘弹层打开前的准备。
    ///
    /// 清掉上一条菜单的一步模式快照；开着「一步直接显示」时把系统项枚举放到后台
    /// （走唯一 Shell STA，不阻塞 UI），先把基础菜单画出来——枚举失败或为空时菜单
    /// 自然保留「显示更多选项」回退。返回的轮次标记在弹层上，迟到结果按它丢弃。
    pub(in crate::explorer) fn begin_overlay_menu(
        &mut self,
        target: Option<ShellMenuTarget>,
        context: &ComponentContext<Self>,
    ) -> Option<u64> {
        self.shell_entries.clear();
        self.shell_menu_target = None;
        // 磁盘清理、设备固定到开始等命令在精简模式也依赖提供程序。
        let network_item = matches!(&target, Some(
            ShellMenuTarget::NetworkComputer(_) | ShellMenuTarget::NavItem(EntryId::Network)
        ));
        let device = network_item || matches!(&target, Some(ShellMenuTarget::ThisPcDrive(_)));
        let network_background = matches!(&target, Some(ShellMenuTarget::Background(EntryId::Network)));
        // Win10 观感保留完整的网络命令集，菜单的排版跟随普通文件夹。
        let classic_network = (network_item || network_background)
            && !crate::explorer::menu_overlay::network_overlay_for(
                self.theme.family(), self.core.settings.menu_style, false,
            );
        let one_step = self.core.settings.menu_one_step || classic_network;
        if !one_step && !device {
            return None;
        }
        let target = target?;
        let host = self.shell.clone()?;
        if self.hwnd == 0 {
            return None;
        }
        self.shell_menu_position = cabin_shell_win::cursor_screen_position().unwrap_or((0, 0));
        self.shell_menu_generation = self.shell_menu_generation.wrapping_add(1);
        let generation = self.shell_menu_generation;
        let owner = self.hwnd;
        let refresh_send_to = !device && !network_background && self.core.settings.menu_send_to;
        let load_new_items =
            matches!(&target, ShellMenuTarget::Background(EntryId::Path(_))) && self.new_item_types.is_empty();
        context.spawn_background(move |_| {
            let result = match &target {
                ShellMenuTarget::Items(items) => host.item_menu_entries(items.clone(), owner, false),
                ShellMenuTarget::NetworkComputer(item) => host.network_menu_entries(item.clone(), owner, one_step),
                ShellMenuTarget::NavItem(EntryId::Network) => host.network_menu_entries(EntryId::Network, owner, one_step),
                ShellMenuTarget::Background(folder) => host.background_menu_entries(folder.clone(), owner),
                ShellMenuTarget::NavItem(item) | ShellMenuTarget::ThisPcDrive(item) => {
                    host.item_menu_entries(vec![item.clone()], owner, false)
                }
            };
            let entries = result
                .ok()
                .map(cabin_core::menu::ShellEntry::sanitize)
                .filter(|entries| !entries.is_empty());
            let send_to = refresh_send_to.then(cabin_shell_win::send_to_entries);
            let new_item_types = load_new_items.then(cabin_shell_win::new_item_types);
            Msg::ShellMenuPrepared {
                generation,
                target,
                entries,
                send_to,
                new_item_types,
            }
        });
        Some(generation)
    }

    pub(in crate::explorer) fn open_overlay_menu(
        &mut self,
        anchor: (f64, f64),
        rows: Vec<MenuRow>,
        generation: Option<u64>,
    ) {
        self.open_menu_at(anchor, rows);
        if let (Some(generation), Some(menu)) = (generation, self.menu.as_mut()) {
            menu.shell_load = Some(generation);
        }
    }

    /// 一步模式：执行自绘菜单里的一条系统项。
    pub(in crate::explorer) fn invoke_shell_entry(
        &mut self,
        id: u32,
        context: &ComponentContext<Self>,
    ) {
        let Some(target) = self.shell_menu_target.take() else {
            return;
        };
        let position = self.shell_menu_position;
        let entries = std::mem::take(&mut self.shell_entries);
        let Some(active) = self.core.tabs.active() else {
            return;
        };
        let tab = active.id.clone();
        let folder = active.location.clone();
        let owner = self.hwnd;
        match target {
            ShellMenuTarget::NetworkComputer(item) | ShellMenuTarget::NavItem(item @ EntryId::Network) => {
                if item != EntryId::Network && !self.is_current_network_computer(&item) {
                    return;
                }
                let Some((_, label)) = cabin_core::menu::ShellEntry::flatten(&entries)
                    .into_iter().find(|(command, _)| *command == id) else { return };
                // 扩展可能弹模态对话框，等弹层关闭并提交后再借主窗口执行。
                if !context.run_window(move |handle| {
                    let outcome = cabin_shell_win::invoke_network_entry(
                        &item, handle.as_raw() as isize, position, id, &label,
                    );
                    if item == EntryId::Network {
                        Msg::NavNetworkMenuDone(outcome.map(|()| None))
                    } else {
                        Msg::NetworkMenuDone { tab, items: vec![item], outcome: outcome.map(|()| None) }
                    }
                }) {
                    self.notice = Some(tr("无法打开右键菜单").to_string());
                }
            }
            ShellMenuTarget::Items(items) => {
                let outcome = cabin_shell_win::invoke_item_entry(&items, owner, position, id, false);
                let _ = context.sender().send(Msg::ClassicItemMenuDone { tab, folder, items, outcome });
            }
            ShellMenuTarget::Background(EntryId::Network) => {
                if !self.is_network_background() {
                    return;
                }
                let Some((_, label)) = cabin_core::menu::ShellEntry::flatten(&entries)
                    .into_iter().find(|(command, _)| *command == id) else { return };
                if !context.run_window(move |handle| {
                    let outcome = cabin_shell_win::invoke_network_background_entry(
                        handle.as_raw() as isize, position, id, &label,
                    );
                    Msg::BackgroundMenuDone { tab, folder: EntryId::Network, network_root: true, outcome }
                }) {
                    self.notice = Some(tr("无法打开右键菜单").to_string());
                }
            }
            ShellMenuTarget::Background(folder) => {
                let outcome = cabin_shell_win::invoke_background_entry(&folder, owner, position, id);
                let _ = context.sender().send(Msg::BackgroundMenuDone { tab, folder, network_root: false, outcome });
            }
            ShellMenuTarget::NavItem(item) => {
                let outcome = cabin_shell_win::invoke_item_entry(
                    std::slice::from_ref(&item),
                    owner,
                    position,
                    id,
                    false,
                );
                let _ = context.sender().send(Msg::NavItemMenuDone { item, outcome });
            }
            ShellMenuTarget::ThisPcDrive(location) => {
                if !self.is_current_drive_target(&location) {
                    return;
                }
                let outcome = cabin_shell_win::invoke_item_entry(
                    std::slice::from_ref(&location), owner, position, id, false,
                );
                let _ = context.sender().send(Msg::ThisPcClassicDone { tab, location, outcome });
            }
        }
    }

    /// 导航窗格文件夹 / 驱动器的右键菜单：内容页同款行 + 导航专属项 + 自定义菜单过滤。
    ///
    /// 目标固定在这一个文件夹上（`OpenMenu::target`）；一步模式的系统项与经典菜单都按
    /// 这个目标枚举 / 回放，不要求它当前被选中或在当前列表中。
    pub(in crate::explorer) fn open_nav_folder_menu(
        &mut self,
        path: PathBuf,
        can_remove: bool,
        context: &ComponentContext<Self>,
    ) {
        let drive = is_drive_root(&path);
        self.prepare_item_menu(context);
        if drive {
            if self.new_item_types.is_empty() {
                self.new_item_types = cabin_shell_win::new_item_types();
            }
            self.load_new_item_icons(context);
        }
        let item = EntryId::from_path(Arc::from(path.as_path()));
        let generation = self.begin_overlay_menu(Some(ShellMenuTarget::NavItem(item.clone())), context);
        let rows = if drive {
            self.nav_drive_menu_rows(&path)
        } else {
            self.nav_folder_menu_rows(&path, can_remove)
        };
        let at = cursor_client_dip(self.hwnd).unwrap_or((0.0, 0.0));
        self.open_overlay_menu(at, rows, generation);
        if let Some(menu) = &mut self.menu {
            menu.target = Some(item);
        }
    }

    /// 一步模式的后台枚举回来时，按当前弹层目标重建行。
    pub(in crate::explorer) fn nav_menu_rows_for_target(&self, item: &EntryId) -> Vec<MenuRow> {
        if *item == EntryId::Network {
            return self.network_navigation_rows();
        }
        let Some(path) = item.as_path() else {
            return Vec::new();
        };
        if is_drive_root(path) {
            return self.nav_drive_menu_rows(path);
        }
        let pinned = self.quick_access_is_pinned(path);
        let can_remove = !pinned && self.quick_access_system_item(path).is_some();
        self.nav_folder_menu_rows(path, can_remove)
    }

    /// 导航窗格行的经典菜单（「显示更多选项」）：只作用在这个路径上，不依赖选区。
    pub(in crate::explorer) fn queue_classic_nav_item_menu(
        &mut self,
        item: EntryId,
        context: &ComponentContext<Self>,
    ) {
        let filter = self.classic_menu_filter(cabin_core::menu::MenuSurface::Item);
        let items = vec![item.clone()];
        self.queue_context_menu(context, move |owner, position| {
            let outcome = cabin_shell_win::context_menu(&items, owner, position, false, &filter);
            Msg::NavItemMenuDone { item: item.clone(), outcome }
        });
    }

    /// 导航窗格行经典菜单 / 一步系统项的结果：删除、改名、属性交回宿主，其余 Shell 已执行。
    pub(in crate::explorer) fn apply_nav_item_menu_outcome(
        &mut self,
        item: EntryId,
        outcome: PortResult<ContextMenuOutcome>,
        context: &ComponentContext<Self>,
    ) {
        match outcome {
            Ok(ContextMenuOutcome::Invoked) => self.reload(context),
            Ok(ContextMenuOutcome::Cancelled) => {}
            Ok(ContextMenuOutcome::OpenSelection) => self.open_location(item, context),
            Ok(ContextMenuOutcome::Clipboard(mode)) => {
                self.copy_items_to_clipboard(mode, vec![item], context);
            }
            Ok(ContextMenuOutcome::CopyPaths) => self.copy_paths_items(vec![item], context),
            Ok(ContextMenuOutcome::Delete) => {
                if self.core.settings.delete_confirm {
                    self.dialog = Some(DialogState {
                        kind: DialogKind::RecycleDelete { items: vec![item], count: 1 },
                        draft: String::new(),
                    });
                } else {
                    self.recycle_items(vec![item], context);
                }
            }
            Ok(ContextMenuOutcome::Rename) => self.begin_rename_target(item),
            Ok(ContextMenuOutcome::Properties) => {
                if let Some(path) = item.as_path().map(Path::to_path_buf) {
                    self.open_nav_properties(path, context);
                }
            }
            Ok(ContextMenuOutcome::CustomizeMenu) => self.open_settings(true, context),
            Err(error) => {
                self.notice = Some(tr_args("无法打开右键菜单：{error}", &[("error", &error.to_string())]));
            }
        }
    }

    /// 经典导航菜单选择后的动作（Win10 样式 / Win11「显示更多选项」共用）。
    pub(in crate::explorer) fn apply_this_pc_row_choice(
        &mut self,
        choice: ThisPcRowChoice,
        context: &ComponentContext<Self>,
    ) {
        match choice {
            ThisPcRowChoice::Refresh => {
                // 与 F5 同一条路径：重新枚举盘符、容量与「此电脑」页图标。
                let _ = context.sender().send(Msg::Refresh);
            }
            ThisPcRowChoice::SystemProperties => {
                self.run_system_task(SystemTask::SystemProperties, context);
            }
            ThisPcRowChoice::ComputerManagement => {
                self.run_system_task(SystemTask::ComputerManagement, context);
            }
            ThisPcRowChoice::MapDrive => self.begin_map_drive(),
            ThisPcRowChoice::NetworkPlace => {
                self.run_system_task(SystemTask::NetworkPlace, context);
            }
            ThisPcRowChoice::Disconnect(drive) => self.disconnect_drive(drive, context),
        }
    }

    /// 等条目选择与浮层的更新提交后，再在 UI 线程弹经典条目菜单。
    pub(in crate::explorer) fn queue_classic_item_menu(
        &mut self,
        extended: bool,
        context: &ComponentContext<Self>,
    ) {
        let Some(active) = self.core.tabs.active() else {
            return;
        };
        let tab = active.id.clone();
        let folder = active.location.clone();
        let items = self.core.selected_ids();
        if items.is_empty() {
            return;
        }
        let filter = self.classic_menu_filter(cabin_core::menu::MenuSurface::Item);
        if self.core.is_network() {
            let pinned = self.network_computer().map(|(_, path)| self.quick_access_is_pinned(&path));
            self.queue_context_menu(context, move |owner, position| {
                let outcome = cabin_shell_win::network_context_menu(
                    &items, owner, position, extended, &filter, pinned,
                );
                Msg::NetworkMenuDone { tab, items, outcome }
            });
            return;
        }
        self.queue_context_menu(context, move |owner, position| {
            let outcome = cabin_shell_win::context_menu(&items, owner, position, extended, &filter);
            Msg::ClassicItemMenuDone {
                tab,
                folder,
                items,
                outcome,
            }
        });
    }

    pub(in crate::explorer) fn queue_context_menu(
        &mut self,
        context: &ComponentContext<Self>,
        show: impl FnOnce(isize, (i32, i32)) -> Msg + 'static,
    ) -> bool {
        let position = match cabin_shell_win::cursor_screen_position() {
            Ok(position) => position,
            Err(error) => {
                self.notice = Some(tr_args("无法打开右键菜单：{error}", &[("error", &error.to_string())]));
                return false;
            }
        };
        // TrackPopupMenuEx 会泵入 WinUI 事件。整个模态调用留在窗口操作中，
        // 否则组件接着规划渲染时会因原生事件尚未处理而 panic。
        let queued = context.run_window(move |handle| show(handle.as_raw() as isize, position));
        if !queued {
            self.notice = Some(tr("无法打开右键菜单").to_string());
        }
        queued
    }

    pub(in crate::explorer) fn is_menu_folder(&self, tab: &TabId, folder: &EntryId) -> bool {
        self.core.tabs.active().is_some_and(|active| {
            &active.id == tab && &active.location == folder
        })
    }

    pub(in crate::explorer) fn apply_item_menu_outcome(
        &mut self,
        outcome: PortResult<ContextMenuOutcome>,
        items: Vec<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        match outcome {
            // Shell 自己执行了命令（打开 / 复制 / 发送到 / 第三方扩展）：
            // 可能动过磁盘，刷新一次最稳妥。
            Ok(ContextMenuOutcome::Invoked) => self.reload(context),
            Ok(ContextMenuOutcome::Cancelled) => {}
            Ok(ContextMenuOutcome::OpenSelection) => self.open_mixed_selection(items, context),
            Ok(ContextMenuOutcome::Clipboard(mode)) => self.copy_items_to_clipboard(mode, items, context),
            Ok(ContextMenuOutcome::CopyPaths) => self.copy_paths(context),
            // 这三项 Shell 那边落不了地（它不是我们的 Shell 视图），菜单只负责
            // 把语义递回来，真正的执行走下面这三条自己的通路。
            Ok(ContextMenuOutcome::Delete) => self.delete_selection(context),
            Ok(ContextMenuOutcome::Rename) => self.begin_rename(context),
            Ok(ContextMenuOutcome::Properties) => self.begin_properties(context),
            Ok(ContextMenuOutcome::CustomizeMenu) => self.open_settings(true, context),
            Err(error) => self.notice = Some(tr_args("无法打开右键菜单：{error}", &[("error", &error.to_string())])),
        }
    }

    pub(in crate::explorer) fn open_mixed_selection(&mut self, items: Vec<EntryId>, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法打开项目").to_string());
            return;
        };
        // 一个搜索结果没有能代表整组选区的父目录。打开每个项目，保留当前搜索列表。
        context.spawn_background(move |_| {
            let mut opened = 0;
            let mut first_error = None;
            for item in items {
                match host.open(&item) {
                    Ok(()) => opened += 1,
                    Err(error) => { first_error.get_or_insert(error); }
                }
            }
            let notice = match first_error {
                Some(error) if opened == 0 => tr_args("打开失败：{error}", &[("error", &error.to_string())]),
                Some(error) => tr_args("已打开 {opened} 个项目，部分项目打开失败（{error}）", &[("opened", &opened.to_string()), ("error", &error.to_string())]),
                None => tr_args("已打开 {opened} 个项目", &[("opened", &opened.to_string())]),
            };
            Msg::Notice(notice)
        });
    }
    pub(in crate::explorer) fn prepare_item_menu(&mut self, context: &ComponentContext<Self>) {
        // 一步模式下「发送到」目录与系统项一起在后台重读，组合进同一次弹层刷新；
        // 两步模式仍按原样同步刷新，保持默认行为不变。
        if self.core.settings.menu_send_to && !self.core.settings.menu_one_step {
            self.refresh_send_to();
        }
        if self.core.settings.menu_send_to {
            self.load_send_to_icons(context);
        }
        self.sync_print_command(context);
    }
}

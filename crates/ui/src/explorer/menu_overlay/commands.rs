use super::*;
use crate::explorer::update::preview::share_hint;

impl ExplorerView {
    /// 「按下 + 松开」都落在同一项上才算点选（见 `OpenMenu::pressed`）。
    pub(in crate::explorer) fn pick_menu(&mut self, index: usize, context: &ComponentContext<Self>) {
        let armed = self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.pressed == Some(index));
        if !armed {
            return;
        }
        self.activate_menu(index, context);
    }

    /// 真正执行主面板第 `index` 项：有子菜单就展开，否则跑命令并关闭。
    pub(in crate::explorer) fn activate_menu(&mut self, index: usize, context: &ComponentContext<Self>) {
        let Some(row) = self.menu.as_ref().and_then(|menu| menu.rows.get(index)).cloned() else {
            return;
        };
        let MenuRow::Item(item) = row else {
            return;
        };
        if !item.enabled {
            return;
        }
        if !item.children.is_empty() {
            if let Some(menu) = &mut self.menu {
                menu.sub = Some(index);
                menu.sub_hover = None;
            }
            return;
        }
        let Some(command) = item.command.clone() else {
            return;
        };
        if command.keeps_open() {
            self.run_menu_command(command, context);
            return;
        }
        let command = self.target_menu_command(command);
        self.menu = None;
        self.run_menu_command(command, context);
    }

    /// 导航窗格菜单里的一行要落到它指向的文件夹上：内容页的命令按选区执行，
    /// 而导航行通常不在当前列表里，所以在这里统一包一层目标。
    fn target_menu_command(&self, command: MenuCommand) -> MenuCommand {
        let Some(menu) = &self.menu else { return command };
        if menu.placement == MenuPlacement::NetworkBackground && !self.is_network_background() {
            return MenuCommand::Dismiss;
        }
        if menu.placement == MenuPlacement::NetworkComputer {
            return match &menu.target {
                Some(item) if self.is_current_network_computer(item) => command,
                _ => MenuCommand::Dismiss,
            };
        }
        if menu.placement == MenuPlacement::ThisPcDrive {
            let Some(item) = &menu.target else { return MenuCommand::Dismiss };
            if !self.is_current_drive_target(item) {
                return MenuCommand::Dismiss;
            }
            return this_pc::drive_command(item, command);
        }
        if menu.placement == MenuPlacement::ThisPcBackground
            && (!self.is_this_pc() || self.core.is_searching())
        {
            return MenuCommand::Dismiss;
        }
        wrap_nav_target_command(menu.target.as_ref(), command)
    }

    /// 子菜单的点选：同样要求先按下（右键弹出的那次松手不能直接执行）。
    pub(in crate::explorer) fn pick_submenu(&mut self, index: usize, context: &ComponentContext<Self>) {
        let armed = self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.sub_pressed == Some(index));
        if !armed {
            return;
        }
        self.activate_submenu(index, context);
    }

    /// 执行子菜单第 `index` 项。子菜单只有一层（原生的「更多」/「分组依据」都是一层）。
    pub(in crate::explorer) fn activate_submenu(&mut self, index: usize, context: &ComponentContext<Self>) {
        let Some(menu) = &self.menu else {
            return;
        };
        let Some(parent) = menu.sub else {
            return;
        };
        let Some(MenuRow::Item(parent_item)) = menu.rows.get(parent) else {
            return;
        };
        let Some(MenuRow::Item(child)) = parent_item.children.get(index) else {
            return;
        };
        if !child.enabled {
            return;
        }
        let Some(command) = child.command.clone() else {
            return;
        };
        if command.keeps_open() {
            self.run_menu_command(command, context);
            return;
        }
        let command = self.target_menu_command(command);
        self.menu = None;
        self.run_menu_command(command, context);
    }

    /// 键盘：上下选、左右进出子菜单、Enter 执行、Esc 关闭。
    pub(in crate::explorer) fn menu_key(&mut self, key: VirtualKey, context: &ComponentContext<Self>) {
        let Some(menu) = &self.menu else {
            return;
        };
        match key {
            VirtualKey::ESCAPE => self.menu = None,
            VirtualKey::DOWN | VirtualKey::UP => {
                let forward = key == VirtualKey::DOWN;
                if let Some(menu) = &mut self.menu {
                    if let Some(rows) = menu.sub_rows() {
                        menu.sub_hover = crate::menu::step(rows, menu.sub_hover, forward);
                    } else {
                        menu.hover = crate::menu::step(&menu.rows, menu.hover, forward);
                        if let Some(row) = menu.hover.and_then(|index| menu.row_focus.get(index)) {
                            // 可滚动面板通过原生焦点机制将当前行带入视口。
                            let _ = row.request_focus();
                        }
                    }
                }
            }
            VirtualKey::LEFT | VirtualKey::RIGHT if menu.hover
                .and_then(|index| menu.rows.get(index)).is_some_and(MenuRow::in_toolbar) => {
                if let Some(menu) = &mut self.menu {
                    let count = menu.rows.iter().take_while(|row| row.in_toolbar()).count();
                    menu.hover = crate::menu::step(&menu.rows[..count], menu.hover, key == VirtualKey::RIGHT);
                    if let Some(row) = menu.hover.and_then(|index| menu.row_focus.get(index)) {
                        let _ = row.request_focus();
                    }
                }
            }
            VirtualKey::RIGHT => {
                if let Some(index) = menu.hover {
                    let opens = menu.rows.get(index).is_some_and(|row| {
                        matches!(row, MenuRow::Item(item) if !item.children.is_empty())
                    });
                    if opens {
                        if let Some(menu) = &mut self.menu {
                            menu.sub = Some(index);
                            menu.sub_hover = menu
                                .sub_rows()
                                .and_then(|rows| crate::menu::step(rows, None, true));
                        }
                    }
                }
            }
            // 左键：子菜单开着就收子菜单，否则关整张菜单（原生同样如此）。
            VirtualKey::LEFT => {
                let has_sub = menu.sub.is_some();
                if has_sub {
                    if let Some(menu) = &mut self.menu {
                        menu.sub = None;
                        menu.sub_hover = None;
                    }
                } else {
                    self.menu = None;
                }
            }
            VirtualKey::ENTER => {
                if menu.sub.is_some() {
                    let index = menu.sub_hover.or_else(|| self.first_submenu_item());
                    if let Some(index) = index {
                        self.activate_submenu(index, context);
                    }
                } else if let Some(index) = menu.hover {
                    self.activate_menu(index, context);
                }
            }
            _ => {}
        }
    }

    /// 悬停到第 `index` 项：高亮立即跟随指针，子菜单等延时后再展开。
    ///
    /// 没有子菜单的行走原生逻辑：立刻收起已开的二级。有子菜单但要换一项时，旧二级先收起，
    /// 新的一项挂一个 `HOVER_DELAY` 的定时器；指针扫过去（定时器被替换 / 掉落）就不会弹。
    pub(in crate::explorer) fn hover_menu(&mut self, index: usize, context: &ComponentContext<Self>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        menu.hover = Some(index);
        let opens = menu.rows.get(index).is_some_and(
            |row| matches!(row, MenuRow::Item(item) if !item.children.is_empty()),
        );
        if opens {
            if menu.sub != Some(index) {
                menu.sub = None;
                menu.sub_hover = None;
                menu.hover_timer = Some(context.set_timeout(HOVER_DELAY, Msg::MenuHoverSettled(index)));
            }
        } else if menu.sub != Some(index) {
            menu.hover_timer = None;
            menu.sub = None;
            menu.sub_hover = None;
        }
    }

    /// 悬停定时器到点：指针仍停在同一行且那行确实有子菜单，才展开二级。
    ///
    /// 中间换过行时 `hover` 已经变了，这一条迟到消息直接丢掉。
    pub(in crate::explorer) fn settle_hover(&mut self, index: usize) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        menu.hover_timer = None;
        if menu.hover != Some(index) {
            return;
        }
        let opens = menu.rows.get(index).is_some_and(
            |row| matches!(row, MenuRow::Item(item) if !item.children.is_empty()),
        );
        if opens {
            menu.sub = Some(index);
            menu.sub_hover = None;
        }
    }

    /// 子菜单里第一个可选项（用键盘 Enter 进子菜单时用）。
    pub(in crate::explorer) fn first_submenu_item(&self) -> Option<usize> {
        crate::menu::step(self.menu.as_ref()?.sub_rows()?, None, true)
    }

    /// 自绘菜单行 → 系统弹出菜单项（Win10 下拉 / 经典菜单用）。
    ///
    /// 这四张下拉都是单层清单；勾选与置灰状态原样交给系统，外观走 Win10 原生菜单。
    pub(in crate::explorer) fn classic_menu_entries(
        rows: &[MenuRow],
    ) -> Vec<cabin_shell_win::PopupMenuEntry> {
        rows.iter()
            .map(|row| match row {
                MenuRow::Separator => cabin_shell_win::PopupMenuEntry::Separator,
                MenuRow::Item(item) => cabin_shell_win::PopupMenuEntry::Item {
                    label: item.label.clone(),
                    checked: item.mark != MenuMark::None,
                    enabled: item.enabled && item.command.is_some(),
                },
            })
            .collect()
    }

    /// 执行菜单命令。语义全部落到已有的消息 / 方法上，避免选择题写两份。
    pub(in crate::explorer) fn run_menu_command(&mut self, command: MenuCommand, context: &ComponentContext<Self>) {
        let send = |message: Msg| {
            let _ = context.sender().send(message);
        };
        match command {
            MenuCommand::Open => send(Msg::OpenSelected),
            MenuCommand::OpenWith => send(Msg::OpenWith),
            MenuCommand::OpenWithApp { handler } => self.open_with_app(handler, context),
            MenuCommand::OpenCrumbFolder(target) => {
                if self.core.active_location().as_deref() != Some(&target) {
                    self.open_location(target, context);
                }
            }
            MenuCommand::OpenLocation => send(Msg::OpenFileLocation),
            MenuCommand::OpenShortcutTarget => send(Msg::OpenShortcutTarget),
            MenuCommand::OpenInNewTab => {
                let id = self.core.single_selected().map(|entry| entry.navigation_target());
                if let Some(id) = id {
                    self.open_tab_at(id, context);
                }
            }
            MenuCommand::OpenInNewWindow => {
                let path = self.single_folder_path();
                self.open_new_window_at(path, context);
            }
            MenuCommand::Compress => send(Msg::Compress),
            MenuCommand::CompressArchive(format) => send(Msg::CompressArchive(format)),
            MenuCommand::CompressArchiveOptions => send(Msg::CompressArchiveOptions),
            MenuCommand::ExtractArchive => send(Msg::ExtractArchive),
            MenuCommand::ExtractArchiveToFolder => send(Msg::ExtractArchiveToFolder),
            MenuCommand::Clip(mode) => send(Msg::Clip(mode)),
            MenuCommand::Rename => send(Msg::Rename),
            MenuCommand::Share => send(Msg::ShareRequested),
            MenuCommand::Delete => send(Msg::Delete),
            MenuCommand::RestoreFromRecycle => {
                send(Msg::RestoreFromRecycle { all: false });
            }
            MenuCommand::Properties => send(Msg::Properties),
            MenuCommand::CopyPath => send(Msg::CopyPath),
            MenuCommand::OpenTerminalSelected => self.open_terminal_selected(context),
            MenuCommand::FolderProperties => self.folder_properties(context),
            MenuCommand::FolderCustomize => self.customize_folder(context),
            MenuCommand::FolderTerminal => self.open_terminal(context),
            MenuCommand::FolderRefresh => send(Msg::Refresh),
            MenuCommand::FolderPaste => send(Msg::Paste),
            MenuCommand::FolderPasteShortcut => send(Msg::PasteShortcut),
            MenuCommand::FolderUndo => send(Msg::Undo),
            MenuCommand::MoreBackgroundOptions => self.queue_classic_background_menu(context, false),
            MenuCommand::PinSelected => self.pin_selected(context),
            MenuCommand::PinToStart => send(Msg::PinToStart),
            MenuCommand::SetFileFavorite { path, favorite } => {
                self.change_file_favorite(path, favorite, context);
            }
            MenuCommand::SendTo(index) => self.send_to_selected(index, context),
            MenuCommand::SendToDrive(index) => self.send_to_drive(index, context),
            MenuCommand::TransferTo(mode) => send(Msg::TransferMenu(mode)),
            MenuCommand::NewItem(index) => self.create_new_item(index, context),
            MenuCommand::BarAction(key) => send(Msg::BarMenu(key.to_string())),
            MenuCommand::Sort(key) => {
                self.core.toggle_sort(key);
                // 由列头或菜单改的排序同样属于"这个文件夹的视图"，要按目录记住。
                self.remember_folder_view();
                self.persist_settings();
                self.bump_rows();
                self.schedule_property_scan(context);
            }
            MenuCommand::SortDirection(direction) => {
                let mut spec = self.core.sort_spec();
                spec.direction = direction;
                self.core.set_sort(spec);
                self.remember_folder_view();
                self.persist_settings();
                self.bump_rows();
            }
            // 排列方式与「…」里那三项走同一条消息，落盘 / 重排都在那边统一处理。
            MenuCommand::FolderOrder(option) => send(Msg::SetFolderOrder(option)),
            MenuCommand::Group(_) if self.is_gallery() => {
                self.notice = Some(tr("图库固定按拍摄月份分组").to_string());
            }
            MenuCommand::Group(key) => {
                self.core.set_group_by(key);
                // 折叠态按组标签记，换了分组方式之后标签全变了。
                self.clear_collapsed_groups();
                self.remember_folder_view();
                self.persist_settings();
                self.bump_rows();
                self.schedule_property_scan(context);
            }
            MenuCommand::View(mode) => self.switch_view(mode, context),
            MenuCommand::HomeTypeFilter(filter) => send(Msg::HomeTypeFilterChanged(filter)),
            MenuCommand::ToggleExtensions => send(Msg::ToggleView(ViewToggle::Extensions)),
            MenuCommand::ToggleHidden => send(Msg::ToggleView(ViewToggle::Hidden)),
            MenuCommand::ToggleCheckboxes => send(Msg::ToggleView(ViewToggle::Checkboxes)),
            MenuCommand::ToggleCompact => send(Msg::ToggleView(ViewToggle::Compact)),
            MenuCommand::ToggleNavPane => send(Msg::ToggleNavPane),
            MenuCommand::TogglePreviewPane => send(Msg::PreviewToggle),
            MenuCommand::ToggleDetailsPane => send(Msg::ToggleDetailsPane),
            MenuCommand::HistoryJump { tab, forward, steps } => {
                // 自绘弹层不是模态的：菜单开着时若用键盘切了标签，旧下标不能作用过去。
                if self.core.tabs.active_id().as_ref() == Some(&tab) {
                    send(Msg::HistoryJump { forward, steps });
                }
            }
            MenuCommand::NavigationOption(option) => {
                let mut settings = self.core.settings.clone();
                settings.set_toggle(option, !settings.toggle(option));
                self.apply_settings(settings, context);
            }
            MenuCommand::MoreKeys { grouping } => {
                // 自绘菜单只支持两层，分组的更多属性在独立面板中选择。
                let rows = SortKey::more_keys(self.core.folder_kind(), grouping).iter().map(|&key| {
                    if grouping {
                        MenuRow::item(key.label(), MenuCommand::Group(Some(key)))
                            .radio(self.core.group_by() == Some(key))
                    } else {
                        MenuRow::item(key.label(), MenuCommand::Sort(key))
                            .radio(self.core.sort_spec().key == key)
                    }
                }).collect();
                self.open_dropdown(rows);
            }
            MenuCommand::Cloud { revision, targets, action } => {
                if self.revision != revision {
                    return;
                }
                // 菜单是按下时算出来的，这一瞬间目录可能已经换了；逐项重查一遍占位状态，
                // 状态变了的项跳过（`cloud::request` 自己也会再复核一次）。
                let paths: Vec<PathBuf> = self
                    .core
                    .selected_entries()
                    .into_iter()
                    .filter(|entry| !entry.is_dir && entry.cloud.is_some_and(|state| state.can_request(action)))
                    .filter_map(|entry| entry.id.as_path().map(Path::to_path_buf))
                    .filter(|path| targets.iter().any(|target| target == path))
                    .collect();
                if paths.is_empty() {
                    self.notice = Some(tr("云文件状态已变化，请刷新后重试").to_string());
                    return;
                }
                context.spawn_background(move |_| {
                    let mut done = 0usize;
                    let mut error = None;
                    for path in &paths {
                        match cabin_fs_win::cloud::request(path, action) {
                            Ok(()) => done += 1,
                            Err(failure) => {
                                error.get_or_insert_with(|| failure.to_string());
                            }
                        }
                    }
                    Msg::CloudRequested { revision, action, done, error }
                });
            }
            MenuCommand::CustomizeMenu => self.open_settings(true, context),
            MenuCommand::ShellEntry(id) => self.invoke_shell_entry(id, context),
            MenuCommand::FolderTarget { item, action } => {
                self.run_folder_target_command(item, *action, context);
            }
            MenuCommand::NavToggleExpand(path) => {
                let _ = context.sender().send(Msg::NavToggle(path));
            }
            MenuCommand::NavFormatDrive(path) => self.begin_format_drive_path(path, context),
            MenuCommand::ThisPcToggleExpand => {
                let _ = context.sender().send(Msg::NavToggleThisPc);
            }
            MenuCommand::ThisPcOpenNewTab => {
                self.open_tab_at(EntryId::ThisPc, context);
            }
            MenuCommand::ThisPcRowMoreOptions => {
                let mapped = mapped_drives();
                match this_pc_row_menu(self.hwnd, &mapped) {
                    Err(error) => {
                        self.notice = Some(tr_args("导航菜单失败：{error}", &[("error", &error.to_string())]));
                    }
                    Ok(Some(choice)) => self.apply_this_pc_row_choice(choice, context),
                    Ok(None) => {}
                }
            }
            MenuCommand::Print(generation) => self.print_selected(generation, context),
            MenuCommand::CreateShortcut => {
                if let Some(path) = self.current_path() {
                    if self.selection_all_local() && self.core.command_state(CommandId::NewFolder).enabled {
                        self.drop_shortcuts(self.core.selected_ids(), EntryId::from(path), context);
                    }
                }
            }
            MenuCommand::MoreItemOptions => self.queue_classic_item_menu(false, context),
            MenuCommand::Network(action) => self.run_network_action(action, context),
            MenuCommand::NetworkNavigation(action) => self.run_network_navigation(action, context),
            MenuCommand::NetworkNavigationMore => self.classic_network_navigation(false, context),
            MenuCommand::ColumnChooser => send(Msg::ColumnChooser),
            MenuCommand::NavRemove(path) => self.remove_from_quick_access(&path),
            MenuCommand::HomeFileOpen(path) => send(Msg::OpenPath(path)),
            MenuCommand::HomeFileShowInFolder(path) => self.reveal_path(path, context),
            MenuCommand::HomeFileRemove(path) => self.remove_recent_file(&path, context),
            MenuCommand::HomeFileProperties(path) => send(Msg::NavProperties(path)),
            MenuCommand::ColumnAutoFit { column } => self.autofit_column(column),
            MenuCommand::ColumnAutoFitAll => self.autofit_columns(),
            MenuCommand::ToggleColumn(choice) => self.toggle_column(choice, context),
            MenuCommand::ColumnFilterToggle { column, label } => {
                let criteria = self.column_filters.get(&column).cloned();
                let now_days = criteria.as_ref().map_or_else(today_days, |c| c.today_days);
                let show_extension = criteria
                    .as_ref()
                    .map_or(self.core.settings.show_known_extensions, |c| c.show_extension);
                let mut labels = criteria.map(|c| c.labels).unwrap_or_default();
                if !labels.remove(&label) {
                    labels.insert(label);
                }
                self.set_column_filter(
                    column,
                    ColumnFilterCriteria { labels, today_days: now_days, show_extension },
                );
                match self.column_filter_rows(column) {
                    Some(rows) => {
                        if let Some(menu) = &mut self.menu {
                            menu.set_rows(rows);
                        }
                    }
                    None => self.menu = None,
                }
            }
            MenuCommand::TransferPlace { mode, path } => {
                let items = self.core.selected_ids();
                self.run_transfer(mode, items, path, context);
            }
            MenuCommand::TransferPick(mode) => self.pick_transfer_target(mode, context),
            MenuCommand::ThisPcOpen(location) => {
                if self.this_pc_item_present(&location) {
                    self.open_location(location, context);
                }
            }
            MenuCommand::ThisPcNewWindow(location) => {
                if location == EntryId::ThisPc {
                    self.open_new_window_location(location, tr("此电脑").to_string(), context);
                } else if self.this_pc_item_present(&location) {
                    match location.as_path().map(Path::to_path_buf) {
                        Some(path) => self.open_new_window_at(Some(path), context),
                        None => self.open_new_window_location(
                            location,
                            tr("此电脑").to_string(),
                            context,
                        ),
                    }
                }
            }
            MenuCommand::ThisPcTogglePin(location) => {
                if !self.this_pc_item_present(&location) {
                    return;
                }
                let Some(path) = location.as_path() else { return };
                let pinned = self.pinned.toggle(path.to_path_buf());
                self.notice = Some(if pinned {
                    tr("已固定到快速访问").to_string()
                } else {
                    tr("已从快速访问取消固定").to_string()
                });
                save_pinned_folders(&self.pinned);
            }
            MenuCommand::ThisPcProperties(location) => {
                if self.this_pc_item_present(&location) {
                    self.select_this_pc_tile(&location);
                    self.begin_properties(context);
                }
            }
            MenuCommand::ThisPcMoreOptions(location) => {
                let Some(tab) = self.core.tabs.active_id() else { return };
                let filter = self.classic_menu_filter(cabin_core::menu::MenuSurface::Item);
                self.queue_context_menu(context, move |owner, position| {
                    let outcome = cabin_shell_win::context_menu(
                        std::slice::from_ref(&location), owner, position, false, &filter,
                    );
                    Msg::ThisPcClassicDone { tab, location, outcome }
                });
            }
            MenuCommand::ThisPcBackgroundMoreOptions => self.queue_classic_this_pc_background_menu(context),
            MenuCommand::ThisPcOrder(order) => {
                if self.is_this_pc() && !self.core.is_searching() {
                    if order.grouped != self.core.settings.this_pc_order.grouped {
                        self.this_pc_collapsed = [false; 2];
                    }
                    self.core.settings.this_pc_order = order;
                    self.this_pc_last_press = None;
                    self.persist_settings();
                    self.bump_rows();
                }
            }
            MenuCommand::ThisPcRefresh | MenuCommand::ThisPcRowRefresh => send(Msg::Refresh),
            MenuCommand::ThisPcSystemProperties | MenuCommand::ThisPcRowSystemProperties => {
                self.run_system_task(SystemTask::SystemProperties, context);
            }
            MenuCommand::ThisPcDisplaySettings => {
                self.run_system_task(SystemTask::DisplaySettings, context);
            }
            MenuCommand::ThisPcPersonalization => {
                self.run_system_task(SystemTask::Personalization, context);
            }
            MenuCommand::ThisPcRowComputerManagement => {
                self.run_system_task(SystemTask::ComputerManagement, context);
            }
            MenuCommand::ThisPcRowNetworkPlace => {
                self.run_system_task(SystemTask::NetworkPlace, context);
            }
            MenuCommand::ThisPcRowMapDrive => self.begin_map_drive(),
            MenuCommand::ThisPcDisconnect(drive) => self.disconnect_drive(drive, context),
            MenuCommand::RecentOpen(path) => self.navigate(path, context),
            MenuCommand::RecentClear => {
                if self.core.settings.recent.clear() {
                    self.persist_settings();
                }
                if let Some(host) = &self.shell {
                    let _ = host.clear_jump_folders();
                }
                self.notice = Some(tr("已清除历史记录").to_string());
            }
            MenuCommand::AddressHistoryOpen(location) => self.open_location(location, context),
            MenuCommand::SearchScope(scope) => send(Msg::SearchSetScope(scope)),
            MenuCommand::SearchFolders => send(Msg::SearchShowFolders),
            MenuCommand::SearchRefine => {
                let refine = self.search.as_ref().is_some_and(|state| state.refine);
                self.set_search_refine(!refine, context);
            }
            MenuCommand::SearchRelevance => send(Msg::SearchRelevance),
            MenuCommand::RightDrop { items, dest, action } => {
                send(Msg::RightDropChosen {
                    items,
                    dest,
                    choice: Ok(Some(action)),
                });
            }
            MenuCommand::Dismiss => {}
        }
    }

    /// 把本次 Shell 枚举里发现的**非内置**顶层项记下来，供自定义菜单对话框展示。
    ///
    /// 只记顶层条目（条目 / 子菜单标题），不把子菜单里的每个子项铺成一长串——隐藏是按
    /// 顶层文案匹配的，整棵子菜单一起隐藏。与内置项文案相同的（「属性」「新建」「在终端中
    /// 打开」这类）不记：它们本来就是宿主自己画的内置项，有自己的开关。
    pub(in crate::explorer) fn remember_discovered_shell_items(&mut self, entries: &[ShellEntry]) {
        use cabin_core::menu::visibility_key;
        use cabin_core::settings::MenuItemId;
        let builtin: std::collections::HashSet<String> = MenuItemId::ITEM_ALL
            .into_iter()
            .chain(MenuItemId::BACKGROUND_ALL)
            .flat_map(|id| {
                [visibility_key(id.raw_label()), visibility_key(id.label())]
            })
            .collect();
        for entry in entries {
            if matches!(entry.kind, ShellEntryKind::Separator) {
                continue;
            }
            let label = entry.text.trim();
            if label.is_empty() {
                continue;
            }
            let key = visibility_key(label);
            if builtin.contains(&key) {
                continue;
            }
            if self
                .discovered_shell_items
                .iter()
                .any(|known| visibility_key(known) == key)
            {
                continue;
            }
            if self.discovered_shell_items.len() >= 64 {
                break;
            }
            self.discovered_shell_items.push(label.to_string());
        }
    }

    /// 一步模式里宿主菜单之外还要补的系统项。
    ///
    /// 宿主自己已经画了「新建 / 属性 / 在终端中打开…」，系统菜单也带着同义项；不滤掉
    /// 就会出现两个「新建」。按显示文案去掉重名项，剩下的才是第三方扩展和宿主没做的命令。
    pub(super) fn extra_shell_entries(&self, host_rows: &[MenuRow], extra_labels: &[&str]) -> Vec<ShellEntry> {
        let mut host_labels: Vec<String> = host_rows
            .iter()
            .filter_map(|row| match row {
                MenuRow::Item(item) => Some(item.label.clone()),
                MenuRow::Separator => None,
            })
            .collect();
        // 「属性」在「移到底部」时是宿主菜单末尾才追加的，还没进 `host_rows`；
        // 不补上这一份，系统菜单里的「属性(&R)」就会留成第二个。
        host_labels.extend(extra_labels.iter().map(|label| tr(label).to_owned()));
        let unique = ShellEntry::drop_duplicate_labels(self.shell_entries.clone(), &host_labels);
        // 「其他应用的功能」的显示开关：按归一化文案匹配顶层项与子菜单（含子项）。
        ShellEntry::filter_hidden(unique, &self.core.settings.menu_hidden_extensions)
    }

    /// 把枚举出来的系统项映射成自绘菜单行。
    ///
    /// 只有扩展通过菜单位图接口（`MIIM_BITMAP` / `SetMenuItemBitmaps`）挂上的位图才画：
    /// owner-draw 扩展在 `WM_DRAWITEM` 里现画，快照拿不到，宁缺勿猜。子菜单递归，空行
    /// 已由 `ShellEntry::sanitize` 清掉；Win32 里被置灰的项保持不可点。
    pub(super) fn shell_entry_rows(&self, entries: &[ShellEntry]) -> Vec<MenuRow> {
        entries
            .iter()
            .filter_map(|entry| {
                let with_icon = |row: MenuRow| match &entry.icon {
                    Some(icon) => row.image(CachedIcon::new(icon.clone()).png),
                    None => row,
                };
                match &entry.kind {
                    ShellEntryKind::Separator => Some(MenuRow::separator()),
                    ShellEntryKind::Item => Some(
                        with_icon(
                            MenuRow::item(entry.text.clone(), MenuCommand::ShellEntry(entry.id))
                                .enabled(entry.enabled),
                        ),
                    ),
                    ShellEntryKind::Submenu(children) => {
                        let rows = self.shell_entry_rows(children);
                        if rows.is_empty() {
                            None
                        } else {
                            Some(with_icon(
                                MenuRow::submenu(entry.text.clone(), rows).enabled(entry.enabled),
                            ))
                        }
                    }
                }
            })
            .collect()
    }

    /// 新建菜单的项，顺序与 `new_item_types` 一致；文件夹在前（原生如此）。
    pub(in crate::explorer) fn new_item_menu_rows(&self) -> Vec<MenuRow> {
        self.new_item_types
            .iter()
            .enumerate()
            .map(|(index, kind)| {
                let icon = match kind.kind {
                    NewItemKind::Folder => IconRef::Folder,
                    NewItemKind::File(_) | NewItemKind::Shortcut => IconRef::Document,
                };
                MenuRow::item(kind.label.clone(), MenuCommand::NewItem(index))
                    .glyph(self.theme.glyph(icon))
            })
            .collect()
    }

    /// 菜单可以先打开。后台为注册类型取系统图标，每个窗口只读取一轮。
    pub(in crate::explorer) fn load_new_item_icons(&mut self, context: &ComponentContext<Self>) {
        if self.new_item_icons.is_some() {
            return;
        }
        let Some(shell) = self.shell.clone() else {
            return;
        };
        self.new_item_icons = Some(HashMap::new());
        let types = self.new_item_types.clone();
        // 缓存较大的原生 Shell 图标，弹层按 DIP 显示，在高 DPI 下也有足够像素。
        context.spawn_background(move |task| {
            let icons = types
                .iter()
                .enumerate()
                .take_while(|_| !task.is_cancelled())
                .filter(|(_, kind)| !kind.ext.is_empty())
                .filter_map(|(index, kind)| {
                    let icon = kind.icon_path.as_deref()
                        .and_then(|path| shell.registered_icon(path, NAV_ICON_PX).ok())
                        .or_else(|| shell.file_type_icon(&kind.ext, NAV_ICON_PX).ok())?;
                    Some((index, CachedIcon::new(icon).png))
                })
                .collect();
            Msg::NewItemIcons(icons)
        });
    }

    /// 导航窗格单文件夹 / 驱动器行的命令：把内容页菜单项的作用对象换成这个目标。
    pub(in crate::explorer) fn run_folder_target_command(
        &mut self,
        item: EntryId,
        action: MenuCommand,
        context: &ComponentContext<Self>,
    ) {
        let Some(path) = item.as_path().map(Path::to_path_buf) else {
            return;
        };
        match action {
            MenuCommand::Open => {
                self.open_location(item, context);
            }
            MenuCommand::OpenInNewTab => self.open_tab_at(item, context),
            MenuCommand::OpenInNewWindow => self.open_new_window_at(Some(path), context),
            MenuCommand::Clip(mode) => self.copy_items_to_clipboard(mode, vec![item], context),
            MenuCommand::Rename if is_drive_root(&path) => {
                let Some(drive) = self
                    .drives
                    .iter()
                    .find(|drive| same_path(&drive.path, &path) && drive.can_rename_volume())
                else {
                    return;
                };
                match cabin_fs_win::VolumeLabelTarget::from_drive(drive) {
                    Ok(target) => {
                        self.dialog = Some(DialogState {
                            kind: DialogKind::RenameVolume {
                                target,
                                drive: path.display().to_string(),
                            },
                            draft: drive.label.clone(),
                        });
                    }
                    Err(error) => {
                        self.notice = Some(tr_args(
                            "无法读取驱动器：{error}",
                            &[("error", &error.to_string())],
                        ));
                    }
                }
            }
            MenuCommand::Rename => self.begin_rename_target(item),
            MenuCommand::Share => {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
                let reason = share_hint(1);
                self.share_fallback(vec![item], name, reason);
            }
            MenuCommand::Delete => self.delete_nav_item(item, context),
            MenuCommand::CopyPath => self.copy_paths_items(vec![item], context),
            MenuCommand::Properties => self.open_nav_properties(path, context),
            MenuCommand::PinSelected => self.toggle_pin_at(path, context),
            MenuCommand::PinToStart => self.pin_to_start_paths(vec![path], true),
            MenuCommand::TransferTo(mode) => self.pick_transfer_target_for(vec![item], mode, context),
            MenuCommand::TransferPlace { mode, path: dest } => {
                self.run_transfer(mode, vec![item], dest, context);
            }
            MenuCommand::CreateShortcut => {
                if let Some(parent) = path.parent().map(Path::to_path_buf) {
                    self.drop_shortcuts(vec![item], EntryId::from_path(Arc::from(parent.as_path())), context);
                }
            }
            MenuCommand::SendTo(index) => self.send_to_items(index, vec![item], context),
            MenuCommand::SendToDrive(index) => self.send_to_drive_items(index, vec![item], context),
            MenuCommand::OpenTerminalSelected => self.open_terminal_for(path, context),
            MenuCommand::Compress => {
                self.compress_target(cabin_core::archive::ArchiveFormat::Zip, &path, context);
            }
            MenuCommand::CompressArchive(format) => self.compress_target(format, &path, context),
            MenuCommand::CompressArchiveOptions => self.begin_archive_options_target(&path, context),
            MenuCommand::NewItem(index) => self.create_new_item_in(item, index, context),
            MenuCommand::ShellEntry(id) => self.invoke_nav_shell_entry(item, id, context),
            MenuCommand::MoreItemOptions => self.queue_classic_nav_item_menu(item, context),
            MenuCommand::CustomizeMenu => self.open_settings(true, context),
            // 打印对文件夹置灰，不会走到这里；其余命令不属于文件夹目标菜单。
            MenuCommand::Print(_) | MenuCommand::Dismiss => {}
            _ => {}
        }
    }

    /// 导航窗格行的删除：本地真实文件夹走回收站（开启确认框时先确认），与内容页一致。
    fn delete_nav_item(&mut self, item: EntryId, context: &ComponentContext<Self>) {
        if self.core.settings.delete_confirm {
            self.dialog = Some(DialogState {
                kind: DialogKind::RecycleDelete { items: vec![item], count: 1 },
                draft: String::new(),
            });
            return;
        }
        self.recycle_items(vec![item], context);
    }

    /// 一步模式下导航行菜单里的系统项。
    pub(in crate::explorer) fn invoke_nav_shell_entry(
        &mut self,
        item: EntryId,
        id: u32,
        context: &ComponentContext<Self>,
    ) {
        self.shell_entries.clear();
        let owner = self.hwnd;
        let position = self.shell_menu_position;
        let outcome = cabin_shell_win::invoke_item_entry(std::slice::from_ref(&item), owner, position, id, false);
        let _ = context.sender().send(Msg::NavItemMenuDone { item, outcome });
    }

}


/// 把内容页命令绑定到导航窗格行指向的目标。
///
/// 已经带路径的导航命令（展开 / 移除 / 格式化 / 此电脑专用项）与「自定义菜单」直接放行；
/// 其余按选区编写的命令包成 `FolderTarget`，由 `run_folder_target_command` 换目标执行。
fn wrap_nav_target_command(target: Option<&EntryId>, command: MenuCommand) -> MenuCommand {
    let Some(item) = target else {
        return command;
    };
    if matches!(
        command,
        MenuCommand::FolderTarget { .. }
            | MenuCommand::NavRemove(_)
            | MenuCommand::NavToggleExpand(_)
            | MenuCommand::NavFormatDrive(_)
            | MenuCommand::ThisPcToggleExpand
            | MenuCommand::ThisPcOpenNewTab
            | MenuCommand::ThisPcRowMoreOptions
            | MenuCommand::ThisPcNewWindow(_)
            | MenuCommand::ThisPcRowRefresh
            | MenuCommand::ThisPcRowSystemProperties
            | MenuCommand::ThisPcRowComputerManagement
            | MenuCommand::ThisPcRowNetworkPlace
            | MenuCommand::ThisPcRowMapDrive
            | MenuCommand::ThisPcDisconnect(_)
            | MenuCommand::CustomizeMenu
    ) {
        return command;
    }
    MenuCommand::FolderTarget {
        item: item.clone(),
        action: Box::new(command),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_target_wrapping_only_binds_selection_commands() {
        let item = EntryId::from_path(Arc::from(Path::new(r"C://Folder")));
        assert_eq!(
            wrap_nav_target_command(Some(&item), MenuCommand::Open),
            MenuCommand::FolderTarget {
                item: item.clone(),
                action: Box::new(MenuCommand::Open),
            }
        );
        assert_eq!(
            wrap_nav_target_command(Some(&item), MenuCommand::CustomizeMenu),
            MenuCommand::CustomizeMenu
        );
        assert_eq!(
            wrap_nav_target_command(Some(&item), MenuCommand::NavFormatDrive(PathBuf::from(r"F://"))),
            MenuCommand::NavFormatDrive(PathBuf::from(r"F://"))
        );
        assert_eq!(
            wrap_nav_target_command(None, MenuCommand::Open),
            MenuCommand::Open
        );
    }
}

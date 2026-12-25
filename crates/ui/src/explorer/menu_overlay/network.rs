//! 「网络」根的空白菜单与设备菜单。设备菜单认原始 PIDL，浏览与固定认服务器根。
use super::*;
use cabin_shell_win::{NetworkAction, NetworkNavAction};

fn computer_target(entry: &Entry) -> Option<(EntryId, PathBuf)> {
    entry.network.as_ref()?.server.as_ref()?;
    Some((entry.id.clone(), entry.navigation_target().as_path()?.to_owned()))
}

/// 网络页的分组和排序只使用设备本身能提供的字段。
fn background_rows(
    view: ViewMode, spec: SortSpec, group_by: Option<SortKey>, undo: Option<&str>, extra: Vec<MenuRow>,
) -> Vec<MenuRow> {
    let views = ViewMode::available_for(ThemeFamily::Win11).into_iter().map(|mode| {
        MenuRow::item(mode.label(), MenuCommand::View(mode)).radio(mode == view)
    }).collect();
    let mut sort = ExplorerView::sort_key_rows(spec, SortKey::NETWORK_KEYS);
    sort.push(MenuRow::separator());
    sort.extend(direction_rows(spec));
    let mut group = vec![MenuRow::item("(无)", MenuCommand::Group(None)).radio(group_by.is_none())];
    group.extend(SortKey::NETWORK_KEYS.iter().map(|&key| {
        MenuRow::item(key.label(), MenuCommand::Group(Some(key))).radio(group_by == Some(key))
    }));
    let mut rows = vec![
        MenuRow::submenu("查看", views).menu_id(MenuItemId::BackgroundView),
        MenuRow::submenu("排序方式", sort).menu_id(MenuItemId::BackgroundSort),
        MenuRow::submenu("分组依据", group).menu_id(MenuItemId::BackgroundGroup),
        MenuRow::item("刷新", MenuCommand::FolderRefresh).menu_id(MenuItemId::BackgroundRefresh),
    ];
    if !extra.is_empty() {
        rows.push(MenuRow::separator());
        rows.extend(extra);
    }
    if let Some(label) = undo {
        rows.push(MenuRow::separator());
        rows.push(MenuRow::item(label, MenuCommand::FolderUndo)
            .shortcut("Ctrl+Z").menu_id(MenuItemId::BackgroundUndo));
    }
    rows.extend([
        MenuRow::separator(),
        MenuRow::item("属性", MenuCommand::FolderProperties)
            .shortcut("Alt+Enter").menu_id(MenuItemId::FolderProperties),
        MenuRow::separator(),
        MenuRow::item("显示更多选项", MenuCommand::MoreBackgroundOptions),
    ]);
    rows
}

fn computer_rows(pinned: bool, extra: Vec<MenuRow>, settings: &cabin_core::Settings) -> Vec<MenuRow> {
    use NetworkAction::*;
    let row = |action: NetworkAction| MenuRow::item(action.label(pinned), MenuCommand::Network(action));
    let mut rows = vec![
        row(Open).shortcut("Enter").menu_id(MenuItemId::Open),
        row(NewTab).menu_id(MenuItemId::OpenInNewTab),
        row(NewWindow).menu_id(MenuItemId::OpenInNewWindow),
        row(TogglePin).menu_id(MenuItemId::PinSelected),
        row(RemoteDesktop),
    ];
    if !extra.is_empty() {
        rows.push(MenuRow::separator());
        rows.extend(extra);
    }
    // 某些 owner-draw 扩展只有在原生菜单弹出时才能读到子命令，一步模式也保留入口。
    rows.push(MenuRow::separator());
    rows.push(MenuRow::item("显示更多选项", MenuCommand::MoreItemOptions));
    crate::menu::filter_hidden_items(rows, &settings.menu_hidden_items)
}

fn navigation_rows(
    expanded: bool, tabs: bool, mut extra: Vec<MenuRow>, settings: &cabin_core::Settings,
) -> Vec<MenuRow> {
    use NetworkNavAction::*;
    let mut rows = Vec::new();
    for action in NetworkNavAction::commands(expanded, tabs) {
        let row = MenuRow::item(action.label(), MenuCommand::NetworkNavigation(action));
        let row = match action {
            Expand | Collapse => row,
            NewTab => row.menu_id(MenuItemId::OpenInNewTab),
            NewWindow => row.menu_id(MenuItemId::OpenInNewWindow),
            MapDrive => {
                rows.push(MenuRow::separator());
                if !extra.is_empty() {
                    rows.append(&mut extra);
                    rows.push(MenuRow::separator());
                }
                row
            }
            DisconnectDrive => row,
            Properties => {
                rows.push(MenuRow::separator());
                row.shortcut("Alt+Enter").menu_id(MenuItemId::Properties)
            }
        };
        rows.push(row);
    }
    rows.push(MenuRow::separator());
    rows.push(MenuRow::item("显示更多选项", MenuCommand::NetworkNavigationMore));
    crate::menu::filter_hidden_items(rows, &settings.menu_hidden_items)
}

impl ExplorerView {
    pub(in crate::explorer) fn open_network_navigation(&mut self, context: &ComponentContext<Self>) {
        let at = cursor_client_dip(self.hwnd).unwrap_or_default();
        let target = ShellMenuTarget::NavItem(EntryId::Network);
        let generation = self.begin_overlay_menu(Some(target), context);
        let mut menu = OpenMenu::new(at, self.network_navigation_rows());
        // 不绑定路径。导航根的所有命令都有自己的目标，不经过文件夹的选区分派。
        menu.placement = MenuPlacement::NetworkNavigation;
        menu.shell_load = generation;
        self.menu = Some(menu);
    }

    pub(in crate::explorer) fn network_navigation_rows(&self) -> Vec<MenuRow> {
        let extra = self.network_extra_rows(ShellMenuTarget::NavItem(EntryId::Network));
        let mut rows = navigation_rows(
            self.nav_expanded.contains(NETWORK_KEY), self.tabs_visible(), extra, &self.core.settings,
        );
        for row in &mut rows {
            if let MenuRow::Item(item) = row {
                let icon = match item.command {
                    Some(MenuCommand::NetworkNavigation(NetworkNavAction::Expand)) => IconRef::ChevronRight,
                    Some(MenuCommand::NetworkNavigation(NetworkNavAction::Collapse)) => IconRef::ChevronDown,
                    Some(MenuCommand::NetworkNavigation(NetworkNavAction::DisconnectDrive)) => IconRef::Network,
                    _ => continue,
                };
                item.glyph = Some(self.theme.glyph(icon));
            }
        }
        rows
    }

    pub(in crate::explorer) fn classic_network_navigation(
        &mut self, extended: bool, context: &ComponentContext<Self>,
    ) {
        let filter = self.classic_menu_filter(cabin_core::menu::MenuSurface::Item);
        let expanded = self.nav_expanded.contains(NETWORK_KEY);
        let tabs = self.tabs_visible();
        self.queue_context_menu(context, move |owner, position| {
            Msg::NavNetworkMenuDone(cabin_shell_win::network_navigation_menu(
                owner, position, extended, expanded, tabs, &filter,
            ))
        });
    }

    pub(in crate::explorer) fn run_network_navigation(
        &mut self, action: NetworkNavAction, context: &ComponentContext<Self>,
    ) {
        use NetworkNavAction::*;
        match action {
            Expand | Collapse => {
                if self.nav_expanded.contains(NETWORK_KEY) != (action == Expand) {
                    self.toggle_network_tree(context);
                }
            }
            NewTab => self.open_tab_at(EntryId::Network, context),
            NewWindow => self.open_new_window_location(EntryId::Network, tr("网络").to_owned(), context),
            MapDrive => self.begin_map_drive(),
            DisconnectDrive => {
                if !context.run_window(|handle| {
                    let result = cabin_shell_win::disconnect_drive_dialog(handle.as_raw() as isize);
                    Msg::NavMenuActionDone(result.err().map(|error| error.to_string()))
                }) {
                    self.notice = Some(tr("窗口尚未就绪").to_owned());
                }
            }
            Properties => self.run_system_task(SystemTask::NetworkSharingCenter, context),
        }
    }

    pub(in crate::explorer) fn is_network_background(&self) -> bool {
        self.core.is_network() && self.core.selection.is_empty()
    }

    pub(in crate::explorer) fn open_network_background_menu(
        &mut self, origin: (f64, f64), context: &ComponentContext<Self>,
    ) {
        let target = ShellMenuTarget::Background(EntryId::Network);
        let generation = self.begin_overlay_menu(Some(target), context);
        let mut menu = OpenMenu::new(origin, self.network_background_rows());
        menu.placement = MenuPlacement::NetworkBackground;
        menu.shell_load = generation;
        self.menu = Some(menu);
    }

    pub(in crate::explorer) fn network_background_rows(&self) -> Vec<MenuRow> {
        let extra = if self.shell_menu_target == Some(ShellMenuTarget::Background(EntryId::Network)) {
            let entries = ShellEntry::filter_hidden(
                self.shell_entries.clone(), &self.core.settings.menu_hidden_extensions,
            );
            self.shell_entry_rows(&entries)
        } else {
            Vec::new()
        };
        let rows = background_rows(
            self.listing_view_mode(), self.core.sort_spec(), self.core.group_by(),
            self.core.peek_undo().map(cabin_core::undo::UndoAction::menu_label), extra,
        );
        crate::menu::filter_hidden_items(rows, &self.core.settings.menu_hidden_items)
    }

    pub(in crate::explorer) fn network_computer(&self) -> Option<(EntryId, PathBuf)> {
        if !self.core.is_network() {
            return None;
        }
        computer_target(self.core.single_selected()?)
    }

    pub(in crate::explorer) fn is_current_network_computer(&self, item: &EntryId) -> bool {
        self.network_computer().is_some_and(|(id, _)| id == *item)
    }

    pub(in crate::explorer) fn open_network_menu(
        &mut self, origin: (f64, f64), item: EntryId, path: &Path, context: &ComponentContext<Self>,
    ) {
        let target = ShellMenuTarget::NetworkComputer(item.clone());
        let generation = self.begin_overlay_menu(Some(target), context);
        let mut menu = OpenMenu::new(origin, self.network_menu_rows(&item, path));
        menu.placement = MenuPlacement::NetworkComputer;
        menu.target = Some(item);
        menu.shell_load = generation;
        self.menu = Some(menu);
    }

    fn network_extra_rows(&self, target: ShellMenuTarget) -> Vec<MenuRow> {
        if self.shell_menu_target.as_ref() != Some(&target) {
            return Vec::new();
        }
        let filter = self.classic_menu_filter(cabin_core::menu::MenuSurface::Item);
        let mut hidden = self.core.settings.menu_hidden_extensions.clone();
        for entry in &self.shell_entries {
            if filter.hides_label(&entry.text) {
                hidden.insert(cabin_core::menu::visibility_key(&entry.text));
            }
        }
        let entries = ShellEntry::filter_hidden(self.shell_entries.clone(), &hidden);
        self.shell_entry_rows(&entries)
    }

    pub(in crate::explorer) fn network_menu_rows(&self, item: &EntryId, path: &Path) -> Vec<MenuRow> {
        let extra = self.network_extra_rows(ShellMenuTarget::NetworkComputer(item.clone()));
        let rows = computer_rows(self.quick_access_is_pinned(path), extra, &self.core.settings);
        if self.tabs_visible() {
            rows
        } else {
            crate::menu::filter_hidden_items(rows, &[MenuItemId::OpenInNewTab].into_iter().collect())
        }
    }

    pub(in crate::explorer) fn run_network_action(
        &mut self, action: NetworkAction, context: &ComponentContext<Self>,
    ) {
        let Some((_, path)) = self.network_computer() else { return };
        match action {
            NetworkAction::Open => self.open_location(EntryId::from(path), context),
            NetworkAction::NewTab => self.open_tab_at(EntryId::from(path), context),
            NetworkAction::NewWindow => {
                let title = title_for(&path);
                self.open_new_window_location(EntryId::from(path), title, context);
            }
            NetworkAction::TogglePin => self.toggle_pin_at(path, context),
            NetworkAction::RemoteDesktop => self.run_system_task(SystemTask::RemoteDesktop, context),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::entry::{FileAttrs, NetworkDevice};
    use cabin_core::id::Pidl;

    fn item(row: &MenuRow) -> &crate::menu::MenuItem {
        let MenuRow::Item(item) = row else { panic!("应为菜单项") };
        item
    }

    #[test]
    fn network_navigation_is_independent_of_the_folder_and_windows_version() {
        use NetworkNavAction::*;
        let commands = |rows: Vec<MenuRow>| rows.into_iter().filter_map(|row| match row {
            MenuRow::Item(item) => item.command,
            MenuRow::Separator => None,
        }).collect::<Vec<_>>();
        let mut settings = Settings::default();
        assert_eq!(commands(navigation_rows(false, false, vec![], &settings)), [
            MenuCommand::NetworkNavigation(Expand), MenuCommand::NetworkNavigation(NewWindow),
            MenuCommand::NetworkNavigation(MapDrive), MenuCommand::NetworkNavigation(DisconnectDrive),
            MenuCommand::NetworkNavigation(Properties), MenuCommand::NetworkNavigationMore,
        ]);
        settings.set_menu_item_hidden(MenuItemId::OpenInNewWindow, true);
        let extra = vec![MenuRow::item("固定到开始", MenuCommand::ShellEntry(11))];
        assert_eq!(commands(navigation_rows(true, true, extra, &settings)), [
            MenuCommand::NetworkNavigation(Collapse), MenuCommand::NetworkNavigation(NewTab),
            MenuCommand::ShellEntry(11), MenuCommand::NetworkNavigation(MapDrive),
            MenuCommand::NetworkNavigation(DisconnectDrive), MenuCommand::NetworkNavigation(Properties),
            MenuCommand::NetworkNavigationMore,
        ]);
    }

    #[test]
    fn network_background_has_view_commands_and_no_file_operations() {
        let rows = background_rows(ViewMode::Tiles, SortSpec::default(), Some(SortKey::Type), None, vec![]);
        let labels: Vec<_> = rows.iter().map(|row| match row {
            MenuRow::Item(item) => item.label.as_str(),
            MenuRow::Separator => "|",
        }).collect();
        assert_eq!(labels, [
            tr("查看"), tr("排序方式"), tr("分组依据"), tr("刷新"), "|", tr("属性"), "|", tr("显示更多选项"),
        ]);
        assert_eq!(item(&rows[3]).command, Some(MenuCommand::FolderRefresh));
        assert_eq!(item(&rows[5]).command, Some(MenuCommand::FolderProperties));
        assert_eq!(item(&rows[7]).command, Some(MenuCommand::MoreBackgroundOptions));
        let views = &item(&rows[0]).children;
        assert_eq!(views.len(), ViewMode::available_for(ThemeFamily::Win11).len());
        assert!(views.iter().any(|row| item(row).command == Some(MenuCommand::View(ViewMode::Tiles))
            && item(row).mark == MenuMark::Radio));
        let sort = &item(&rows[1]).children;
        assert_eq!(sort.len(), 5);
        assert_eq!(item(&sort[0]).command, Some(MenuCommand::Sort(SortKey::Name)));
        assert_eq!(item(&sort[0]).mark, MenuMark::Radio);
        assert_eq!(item(&sort[1]).command, Some(MenuCommand::Sort(SortKey::Type)));
        assert_eq!(item(&sort[3]).mark, MenuMark::Radio);
        let group = &item(&rows[2]).children;
        assert_eq!(group.len(), 3);
        assert_eq!(item(&group[0]).command, Some(MenuCommand::Group(None)));
        assert_eq!(item(&group[2]).command, Some(MenuCommand::Group(Some(SortKey::Type))));
        assert_eq!(item(&group[2]).mark, MenuMark::Radio);
    }

    #[test]
    fn network_background_preserves_extension_ids_undo_and_customization() {
        let sort = SortSpec { key: SortKey::Type, direction: SortDirection::Descending, ..SortSpec::default() };
        let rows = background_rows(ViewMode::List, sort, None, Some("撤消 移动"),
            vec![MenuRow::item("扩展", MenuCommand::ShellEntry(5000))]);
        assert_eq!(item(&item(&rows[1]).children[4]).mark, MenuMark::Radio);
        assert_eq!(item(&item(&rows[2]).children[0]).mark, MenuMark::Radio);
        let rows = crate::menu::filter_hidden_items(rows, &[
            MenuItemId::BackgroundGroup, MenuItemId::FolderProperties,
        ].into_iter().collect());
        assert_eq!(rows.iter().filter_map(|row| match row {
            MenuRow::Item(item) => item.command.clone(), MenuRow::Separator => None,
        }).collect::<Vec<_>>(), [
            MenuCommand::FolderRefresh, MenuCommand::ShellEntry(5000),
            MenuCommand::FolderUndo, MenuCommand::MoreBackgroundOptions,
        ]);
        assert!(!rows.windows(2).any(|pair| matches!(pair, [MenuRow::Separator, MenuRow::Separator])));
    }

    #[test]
    fn network_computer_keeps_the_device_id_separate_from_its_server() {
        let id = EntryId::from_pidl(Pidl::from_bytes([4, 0, 1, 2, 0, 0]));
        let device = |server| Entry::new(
            id.clone(), "display.name", Arc::new(EntryId::Network), FileAttrs::DIRECTORY,
        ).with_network_device(NetworkDevice { category: "设备".into(), server, webpage: None });
        assert_eq!(computer_target(&device(None)), None);
        assert_eq!(computer_target(&device(Some("office-pc".into()))),
            Some((id.clone(), PathBuf::from(r"\\office-pc"))));
    }

    #[test]
    fn network_computer_uses_classic_on_win10_and_for_extended_verbs() {
        for style in [MenuStyle::Win10, MenuStyle::Win11] {
            assert!(!network_overlay_for(ThemeFamily::Win10, style, false));
            assert!(!network_overlay_for(ThemeFamily::Win11, style, true));
        }
        assert!(!network_overlay_for(ThemeFamily::Win11, MenuStyle::Win10, false));
        assert!(network_overlay_for(ThemeFamily::Win11, MenuStyle::Win11, false));
    }

    #[test]
    fn network_computer_commands_replace_file_operations_and_keep_more_options() {
        use NetworkAction::*;
        let mut settings = cabin_core::Settings::default();
        let commands = |rows: Vec<MenuRow>| rows.into_iter().filter_map(|row| match row {
            MenuRow::Item(item) => item.command,
            MenuRow::Separator => None,
        }).collect::<Vec<_>>();
        assert_eq!(commands(computer_rows(false, vec![], &settings)), [
            MenuCommand::Network(Open), MenuCommand::Network(NewTab), MenuCommand::Network(NewWindow),
            MenuCommand::Network(TogglePin), MenuCommand::Network(RemoteDesktop), MenuCommand::MoreItemOptions,
        ]);
        settings.menu_hidden_items.insert(MenuItemId::OpenInNewTab);
        settings.menu_one_step = true;
        let extra = vec![MenuRow::item("比较", MenuCommand::ShellEntry(37))];
        let rows = computer_rows(true, extra, &settings);
        assert!(rows.iter().any(|row| matches!(row, MenuRow::Item(item) if item.label == pin_label(true))));
        assert!(!rows.iter().any(MenuRow::in_toolbar));
        assert_eq!(commands(rows), [
            MenuCommand::Network(Open), MenuCommand::Network(NewWindow), MenuCommand::Network(TogglePin),
            MenuCommand::Network(RemoteDesktop), MenuCommand::ShellEntry(37), MenuCommand::MoreItemOptions,
        ]);
    }
}

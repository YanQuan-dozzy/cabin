//! 「此电脑」内容区的两张 Win11 菜单。盘符、命名空间设备和导航树有不同的命令目标。
use super::*;
use cabin_core::this_pc::{ThisPcOrder, ThisPcSort};

pub(super) fn sort_rows(order: ThisPcOrder) -> Vec<MenuRow> {
    let mut rows: Vec<_> = ThisPcSort::CHOICES.into_iter().map(|(sort, _, label)| {
        MenuRow::item(label, MenuCommand::ThisPcOrder(ThisPcOrder { sort, ..order }))
            .radio(order.sort == sort)
    }).collect();
    rows.push(MenuRow::separator());
    for (label, direction) in [("递增", SortDirection::Ascending), ("递减", SortDirection::Descending)] {
        rows.push(MenuRow::item(label, MenuCommand::ThisPcOrder(ThisPcOrder { direction, ..order }))
            .radio(order.direction == direction));
    }
    rows
}

pub(super) fn group_rows(order: ThisPcOrder) -> Vec<MenuRow> {
    [("(无)", false), ("类型", true)].into_iter().map(|(label, grouped)| {
        MenuRow::item(label, MenuCommand::ThisPcOrder(ThisPcOrder { grouped, ..order }))
            .radio(order.grouped == grouped)
    }).collect()
}

fn background_rows(view: Vec<MenuRow>, order: ThisPcOrder, undo: Option<&str>) -> Vec<MenuRow> {
    let mut rows = vec![
        MenuRow::submenu("查看", view).menu_id(MenuItemId::BackgroundView),
        MenuRow::submenu("排序方式", sort_rows(order)).menu_id(MenuItemId::BackgroundSort),
        MenuRow::submenu("分组依据", group_rows(order)).menu_id(MenuItemId::BackgroundGroup),
        MenuRow::separator(),
        MenuRow::item("添加一个网络位置", MenuCommand::ThisPcRowNetworkPlace),
    ];
    if let Some(label) = undo {
        rows.push(MenuRow::item(label, MenuCommand::FolderUndo)
            .shortcut("Ctrl+Z").menu_id(MenuItemId::BackgroundUndo));
    }
    rows.extend([
        MenuRow::item("属性", MenuCommand::ThisPcSystemProperties)
            .shortcut("Alt+Enter").menu_id(MenuItemId::FolderProperties),
        MenuRow::separator(),
        MenuRow::item("显示更多选项", MenuCommand::ThisPcBackgroundMoreOptions),
    ]);
    rows
}

fn drive_rows(
    path: &Path,
    settings: &cabin_core::Settings,
    pinned: bool,
    can_rename: bool,
    can_format: bool,
    extensions: impl FnOnce(&[MenuRow]) -> Vec<MenuRow>,
) -> Vec<MenuRow> {
    let mut rows = vec![
        MenuRow::item("复制", MenuCommand::Clip(ClipMode::Copy)).menu_id(MenuItemId::Copy),
        MenuRow::item("重命名", MenuCommand::Rename).enabled(can_rename).menu_id(MenuItemId::Rename),
    ];
    if !settings.menu_text {
        for row in &mut rows {
            if let MenuRow::Item(item) = row {
                item.toolbar = true;
            }
        }
        rows.push(MenuRow::separator());
    }
    let mut format = MenuRow::item("格式化…", MenuCommand::NavFormatDrive(path.to_owned()))
        .enabled(can_format);
    // 只有此处保留原生的对话框提示，通用 MenuRow 会去掉末尾的省略号。
    if let MenuRow::Item(item) = &mut format {
        item.label.push_str("...");
    }
    rows.extend([
        MenuRow::item("打开", MenuCommand::Open).shortcut("Enter").menu_id(MenuItemId::Open),
        MenuRow::item("在新标签页中打开", MenuCommand::OpenInNewTab).menu_id(MenuItemId::OpenInNewTab),
        MenuRow::item("在新窗口中打开", MenuCommand::OpenInNewWindow).menu_id(MenuItemId::OpenInNewWindow),
        format,
        MenuRow::item(pin_label(pinned), MenuCommand::PinSelected).menu_id(MenuItemId::PinSelected),
        MenuRow::item("固定到“开始”", MenuCommand::PinToStart).menu_id(MenuItemId::PinToStart),
    ]);
    let properties = MenuRow::item("属性", MenuCommand::Properties)
        .shortcut("Alt+Enter").menu_id(MenuItemId::Properties);
    if !settings.menu_properties_last {
        rows.push(properties.clone());
    }
    let extra = extensions(&rows);
    let more = !settings.menu_one_step || extra.is_empty();
    if !extra.is_empty() {
        rows.push(MenuRow::separator());
        rows.extend(extra);
    }
    if more {
        rows.push(MenuRow::separator());
        rows.push(MenuRow::item("显示更多选项", MenuCommand::MoreItemOptions));
    }
    if settings.menu_properties_last {
        rows.push(MenuRow::separator());
        rows.push(properties);
    }
    crate::menu::filter_hidden_items(rows, &settings.menu_hidden_items)
}

/// 精简模式只提升实际注册的磁盘清理项。子命令、可用状态与位图全部来自当前卷的 Shell 快照。
fn disk_space_entry(entry: &ShellEntry) -> bool {
    matches!(cabin_core::menu::visibility_key(&entry.text).as_str(),
        "释放磁盘空间" | "free up disk space")
}

/// 磁盘的属性与经典菜单要走格子回调，其余操作复用已有的单路径命令。
pub(super) fn drive_command(item: &EntryId, command: MenuCommand) -> MenuCommand {
    match command {
        MenuCommand::Properties => MenuCommand::ThisPcProperties(item.clone()),
        MenuCommand::MoreItemOptions => MenuCommand::ThisPcMoreOptions(item.clone()),
        MenuCommand::ShellEntry(_) | MenuCommand::NavFormatDrive(_) => command,
        action => MenuCommand::FolderTarget { item: item.clone(), action: Box::new(action) },
    }
}

impl ExplorerView {
    pub(in crate::explorer) fn is_current_drive_target(&self, item: &EntryId) -> bool {
        self.is_this_pc() && !self.core.is_searching()
            && self.this_pc_selected.as_ref() == Some(item)
            && self.this_pc_drive_for(item).is_some()
    }

    pub(in crate::explorer) fn open_this_pc_background_menu(&mut self) {
        let settings = &self.core.settings;
        let rows = background_rows(
            self.background_view_rows(), settings.this_pc_order,
            self.core.peek_undo().map(cabin_core::undo::UndoAction::menu_label),
        );
        let at = cursor_client_dip(self.hwnd).unwrap_or_default();
        let mut menu = OpenMenu::new(at, crate::menu::filter_hidden_items(rows, &settings.menu_hidden_items));
        menu.placement = MenuPlacement::ThisPcBackground;
        self.menu = Some(menu);
    }

    pub(in crate::explorer) fn open_this_pc_drive_menu(
        &mut self, item: EntryId, context: &ComponentContext<Self>,
    ) {
        let target = ShellMenuTarget::ThisPcDrive(item.clone());
        let at = cursor_client_dip(self.hwnd).unwrap_or_default();
        let generation = self.begin_overlay_menu(Some(target), context);
        let mut menu = OpenMenu::new(at, self.this_pc_drive_menu_rows(&item));
        menu.placement = MenuPlacement::ThisPcDrive;
        menu.target = Some(item);
        menu.shell_load = generation;
        self.menu = Some(menu);
    }

    pub(in crate::explorer) fn this_pc_drive_menu_rows(&self, item: &EntryId) -> Vec<MenuRow> {
        let Some(drive) = self.this_pc_drive_for(item) else { return Vec::new() };
        let settings = &self.core.settings;
        drive_rows(
            &drive.path, settings, self.quick_access_is_pinned(&drive.path),
            drive.can_rename_volume(), drive.can_format(),
            |host| {
                let mut extra = self.extra_shell_entries(host, &["属性", "固定到「开始」菜单", "自定义菜单"]);
                if !settings.menu_one_step {
                    extra.retain(disk_space_entry);
                }
                self.shell_entry_rows(&extra)
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::undo::UndoAction;
    use cabin_ui_kit::Tokens;

    fn labels(rows: &[MenuRow]) -> Vec<&str> {
        rows.iter().map(|row| match row {
            MenuRow::Separator => "|",
            MenuRow::Item(item) => item.label.as_str(),
        }).collect()
    }

    fn item(row: &MenuRow) -> &crate::menu::MenuItem {
        let MenuRow::Item(item) = row else { panic!("预期菜单项") };
        item
    }

    #[test]
    fn this_pc_background_has_three_submenus_and_real_undo() {
        let view = vec![MenuRow::item("平铺", MenuCommand::View(ViewMode::Tiles))];
        let undo = UndoAction::Delete { items: vec![PathBuf::from(r"F:\file")] };
        let order = ThisPcOrder::default();
        let rows = background_rows(view.clone(), order, Some(undo.menu_label()));
        assert_eq!(labels(&rows), [
            "查看", "排序方式", "分组依据", "|", "添加一个网络位置", "撤消 删除", "属性", "|", "显示更多选项",
        ]);
        assert!(rows[..3].iter().all(|row| !item(row).children.is_empty()));
        assert_eq!(item(&rows[5]).command, Some(MenuCommand::FolderUndo));
        assert_eq!(item(&rows[5]).shortcut.as_deref(), Some("Ctrl+Z"));
        assert_eq!(item(&rows[6]).shortcut.as_deref(), Some("Alt+Enter"));
        assert_eq!(item(&rows[8]).command, Some(MenuCommand::ThisPcBackgroundMoreOptions));
        let no_undo = background_rows(view, order, None);
        assert_eq!(item(&no_undo[5]).command, Some(MenuCommand::ThisPcSystemProperties));
        let tokens = Tokens::for_family(ThemeFamily::Win11).this_pc_menu(false);
        let size = crate::menu::panel_size_within(&rows, &tokens, tokens.menu_max_width);
        assert_eq!((size.0, size.1 + tokens.hairline_width * 2.0), (322.0, 312.0));
    }

    #[test]
    fn this_pc_order_menu_preserves_other_choices() {
        let order = ThisPcOrder {
            sort: ThisPcSort::Free, direction: SortDirection::Descending, grouped: false,
        };
        let sort = sort_rows(order);
        assert_eq!(labels(&sort), ["默认", "名称", "类型", "总共大小", "可用空间", "|", "递增", "递减"]);
        assert_eq!(item(&sort[4]).mark, MenuMark::Radio);
        assert_eq!(item(&sort[7]).mark, MenuMark::Radio);
        assert_eq!(item(&sort[1]).command,
            Some(MenuCommand::ThisPcOrder(ThisPcOrder { sort: ThisPcSort::Name, ..order })));
        let group = group_rows(order);
        assert_eq!(item(&group[0]).mark, MenuMark::Radio);
        assert_eq!(item(&group[1]).command,
            Some(MenuCommand::ThisPcOrder(ThisPcOrder { grouped: true, ..order })));
    }

    #[test]
    fn drive_menu_matches_the_two_button_layout_and_only_promotes_real_extensions() {
        let settings = Settings::default();
        let path = Path::new(r"F:\");
        let plain = drive_rows(path, &settings, false, true, true, |_| vec![]);
        assert_eq!(labels(&plain), [
            "复制", "重命名", "|", "打开", "在新标签页中打开", "在新窗口中打开", "格式化...",
            "固定到快速访问", "固定到“开始”", "属性", "|", "显示更多选项",
        ]);
        assert_eq!(plain.iter().take_while(|row| row.in_toolbar()).count(), 2);
        assert_eq!(item(&plain[3]).shortcut.as_deref(), Some("Enter"));
        assert_eq!(item(&plain[9]).shortcut.as_deref(), Some("Alt+Enter"));
        let shell = ShellEntry::submenu("释放磁盘空间", vec![ShellEntry::item(40, "清理")]);
        assert!(disk_space_entry(&shell));
        assert!(!disk_space_entry(&ShellEntry::item(12, "格式化…")));
        let extended = drive_rows(path, &settings, false, true, true, |_| {
            vec![MenuRow::submenu(shell.text, vec![MenuRow::item("清理", MenuCommand::ShellEntry(40))])]
        });
        assert_eq!(labels(&extended[10..]), ["|", "释放磁盘空间", "|", "显示更多选项"]);
        let tokens = Tokens::for_family(ThemeFamily::Win11).this_pc_menu(true);
        let size = crate::menu::panel_size_within(&extended, &tokens, tokens.menu_max_width);
        assert_eq!((size.0, size.1 + tokens.hairline_width * 2.0), (332.0, 467.0));
    }

    #[test]
    fn drive_menu_honors_capabilities_hidden_actions_and_text_layout() {
        let mut settings = Settings::default();
        let path = Path::new(r"C:\");
        let rows = drive_rows(path, &settings, true, false, false, |_| vec![]);
        assert!(!item(&rows[1]).enabled);
        assert!(!item(&rows[6]).enabled);
        assert_eq!(item(&rows[7]).label, "从快速访问取消固定");
        assert_eq!(crate::menu::step(&rows, Some(0), true), Some(3));
        settings.menu_hidden_items.extend([MenuItemId::Copy, MenuItemId::Rename]);
        let hidden = drive_rows(path, &settings, false, true, false, |_| vec![]);
        assert_eq!(item(&hidden[0]).command, Some(MenuCommand::Open));
        settings.menu_text = true;
        settings.menu_properties_last = true;
        settings.menu_hidden_items.clear();
        let text = drive_rows(path, &settings, false, true, false, |_| vec![]);
        assert!(text.iter().all(|row| !row.in_toolbar()));
        assert_eq!(item(&text[text.len() - 1]).command, Some(MenuCommand::Properties));
    }

    #[test]
    fn drive_actions_keep_the_volume_target_and_use_tile_callbacks() {
        let id = EntryId::from(Path::new(r"F:\"));
        for action in [MenuCommand::Clip(ClipMode::Copy), MenuCommand::Rename, MenuCommand::Open,
            MenuCommand::OpenInNewTab, MenuCommand::OpenInNewWindow, MenuCommand::PinSelected,
            MenuCommand::PinToStart]
        {
            assert_eq!(drive_command(&id, action.clone()), MenuCommand::FolderTarget {
                item: id.clone(), action: Box::new(action),
            });
        }
        assert_eq!(drive_command(&id, MenuCommand::Properties), MenuCommand::ThisPcProperties(id.clone()));
        assert_eq!(drive_command(&id, MenuCommand::MoreItemOptions), MenuCommand::ThisPcMoreOptions(id));
    }
}

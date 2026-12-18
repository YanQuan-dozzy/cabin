use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn search_options_menu(&self, sender: &LocalSender<Msg>) -> Option<Menu> {
        let state = self.search.as_ref().filter(|_| self.core.is_searching())?;
        let can_scope_folder = state.root_override.is_some() || self.current_path().is_some();
        // 索引状态：一行汇总放在选项里，用户能直接看出这一轮搜索会不会走索引；
        // 每块卷的明细与重建入口在子菜单里（设置页有同样的内容与操作）。
        let index_rows = self.index_status_rows();
        let notice = self.search_scope_exclusion(state);
        let (index_items, rebuild_targets) = index_status_menu(&index_rows, &notice);
        let mut items = vec![
            search_option("folder", "仅当前文件夹", state.scope == SearchScope::CurrentFolderOnly, can_scope_folder),
            search_option("tree", "当前文件夹及子文件夹", state.scope == SearchScope::CurrentFolder, can_scope_folder),
            search_option("drives", "所有磁盘", state.scope == SearchScope::AllDrives, true),
            MenuItem::item("choose", crate::menu::menu_label("选择文件夹…")),
            MenuItem::submenu(
                "index",
                cabin_core::search_index::summary(&index_rows),
                index_items,
            ),
            MenuItem::separator("filters"),
        ];
        for (key, label, group) in SEARCH_FILTER_MENUS {
            items.push(MenuItem::submenu(
                key,
                search_option_label(tr(label), state.filters.is_active(group)),
                state.filters.items(group, |index| format!("{key}-{index}")),
            ));
        }
        items.extend([
            MenuItem::separator("advanced"),
            search_option(
                "contents", "文件内容",
                crate::explorer::search_filters::content_clause(&state.draft).is_ok_and(|clause| clause.is_some()),
                crate::explorer::search_filters::content_toggle(&state.draft).is_some(),
            ),
            search_option("show-folders", "显示文件夹", state.show_folders, true),
            // 流式结果到来时保留已打开的菜单，是否有可筛选的命中在执行时检查。
            search_option("refine", "在结果中搜索", state.refine, true),
            search_option("relevance", "按相关性排序", false, self.core.search_sort_enabled()),
            MenuItem::item("close", tr("关闭搜索")),
        ]);
        let refine = state.refine;
        let sender = sender.clone();
        Some(Menu::new(items, move |key: Key| {
            let Some(name) = key.as_str() else {
                return;
            };
            // 索引子菜单的三类键：重建某块卷、取消重建、跳到设置页。
            if let Some(index) = name
                .strip_prefix("rebuild-")
                .and_then(|rest| rest.parse::<usize>().ok())
            {
                if let Some(root) = rebuild_targets.get(index) {
                    let _ = sender.send(Msg::IndexRebuild(root.clone()));
                }
                return;
            }
            match name {
                "index-cancel" => {
                    let _ = sender.send(Msg::IndexRebuildCancel);
                    return;
                }
                "index-settings" => {
                    let _ = sender.send(Msg::OpenSettings);
                    return;
                }
                _ => {}
            }
            if let Some(message) = search_options_action(name, refine) {
                let _ = sender.send(message);
            }
        }))
    }

    /// 「更多」保留移出命令栏的入口，并沿用同一套可用状态与宽度预算。
    pub(in crate::explorer) fn command_bar_menu_rows(&self) -> Vec<MenuRow> {
        let layout = self.command_bar_layout();
        let enabled = |id: CommandId| self.core.command_state(id).enabled;
        let item = |on: bool, key: &'static str, label: &str, icon: IconRef| {
            MenuRow::item(label, MenuCommand::BarAction(key))
                .glyph(self.theme.glyph(icon))
                .enabled(on)
        };
        let mut items = Vec::new();
        if self.command_area_collapsed {
            items.extend([
                item(true, "command_bar", "展开命令栏", IconRef::ChevronDown),
                MenuRow::separator(),
            ]);
        }
        // 回收站的还原入口：主命令栏只放「还原选定」，全部还原放进「…」。
        if self.core.folder_kind() == FolderKind::RecycleBin {
            items.extend([
                item(
                    !self.core.selection.is_empty(),
                    "restore_selected",
                    "还原选定的项目",
                    IconRef::Refresh,
                ),
                item(true, "restore_all", "还原所有项目", IconRef::Refresh),
            ]);
            // 宽档下「排序」不在主命令栏，从「…」补回；窄档下面会统一列出，别重复。
            if matches!(
                layout.density,
                CommandBarDensity::Full | CommandBarDensity::Icons
            ) {
                items.push(item(true, "sort", "排序方式…", IconRef::Sort));
            }
            items.push(MenuRow::separator());
        }
        if layout.density == CommandBarDensity::Overflow {
            items.extend([
                item(enabled(CommandId::NewFolder), "new", "新建…", IconRef::New),
                item(enabled(CommandId::Cut), "cut", "剪切", IconRef::Cut),
                item(enabled(CommandId::Copy), "copy", "复制", IconRef::Copy),
                item(enabled(CommandId::Paste), "paste", "粘贴", IconRef::Paste),
                MenuRow::separator(),
            ]);
        }
        if matches!(layout.density, CommandBarDensity::Minimal | CommandBarDensity::Overflow) {
            items.extend([
                item(true, "sort", "排序方式…", IconRef::Sort),
                item(true, "view", "查看方式…", IconRef::View),
                MenuRow::separator(),
                item(self.rename_enabled(), "rename", "重命名", IconRef::Rename),
                item(enabled(CommandId::Share), "share", "共享", IconRef::Share),
                item(enabled(CommandId::Delete), "delete", "删除", IconRef::Delete),
                MenuRow::separator(),
            ]);
            // 窄档把「筛选器」收进「…」子菜单，主页入口不随窗口变窄消失。
            if layout.home_filter {
                items.push(MenuRow::submenu("筛选器", self.home_type_filter_rows()));
            }
        }
        // 窗格开关不进「…」：命令栏右端已有当前窗格，另一个窗格在「查看」菜单里
        // （`Alt+P` / `Alt+Shift+P` 同样直达），原生「…」也不重复这两项。
        if layout.wallpaper_in_more {
            items.push(item(true, "wallpaper", WALLPAPER_LABEL, IconRef::Preview));
        }
        // 原生 26H2 的「…」主体：撤销 / 压缩 / 收藏夹 / 复制路径 ‖ 选择组 ‖ 属性 / 选项。
        // 顺序按原生观感排列，不按功能聚类重排。
        items.push(item(enabled(CommandId::Undo), "undo", "撤销", IconRef::Undo));
        items.push(item(
            self.batch_tools_enabled(),
            "batch_rename",
            "批量重命名…",
            IconRef::Rename,
        ));
        // 查重自己选目录，所以不依赖选区是否为本地路径。
        items.push(item(true, "dedupe", "查找重复文件…", IconRef::Search));
        items.push(item(self.hashes_enabled(), "hashes", "文件哈希…", IconRef::Copy));
        items.push(item(
            self.data_streams_enabled(),
            "data_streams",
            "数据流…",
            IconRef::ListView,
        ));
        items.extend(self.archive_compression_menu());
        if let Some(row) = self.archive_extract_folder_row() {
            items.push(row);
        }
        if let Some(row) = self.archive_extract_row() {
            items.push(row);
        }
        items.extend(self.file_favorite_menu_item());
        items.extend([
            item(enabled(CommandId::Copy), "copy_path", "复制路径", IconRef::Copy),
            MenuRow::separator(),
            item(true, "select_all", "全部选择", IconRef::SelectAll),
            item(enabled(CommandId::SelectNone), "select_none", "全部取消", IconRef::GridView),
            item(enabled(CommandId::InvertSelection), "invert", "反向选择", IconRef::Checkbox),
            MenuRow::separator(),
            item(
                enabled(CommandId::Properties) || self.current_path().is_some() || self.selected_this_pc_location().is_some(),
                "properties",
                "属性",
                IconRef::Properties,
            ),
            // 「选项」交给系统自己的「文件夹选项」（原生组件）：单击打开、索引、同一窗口
            // 打开这些都在那边，Cabin 不再画一份仿制的三页。
            item(true, "folder_options", "选项", IconRef::Folder),
            MenuRow::separator(),
        ]);
        // 以下原生「…」没有，但仍是全局入口：命令面板 / 键盘快捷方式 / 设置 /
        // 折叠命令栏 / 帮助。Cabin 的功能命令各有更就近的入口（条目 / 背景右键、
        // 查看 / 排序 / 新建菜单、命令面板 `Ctrl+Shift+P`，或在 Win10 功能区 / QAT），
        // 不在这张一级菜单里再重复一遍——否则「…」会比原生还长一倍、必须滚动。
        items.extend([
            item(true, "palette", "命令面板", IconRef::Search).shortcut("Ctrl+Shift+P"),
            item(true, "shortcuts", "键盘快捷方式", IconRef::Help),
            // 本程序自己的设置页（外观 / 窗格 / 自定义菜单 / 搜索 / 行为）。
            item(true, "cabin_settings", "设置…", IconRef::Properties),
            MenuRow::separator(),
        ]);
        if !self.command_area_collapsed {
            items.push(item(true, "command_bar", "折叠命令栏", IconRef::ChevronUp));
        }
        // Win11 的命令栏「…」不出现「帮助」（原生没有这个入口）；Win10 保留。
        if !self.theme.family().is_win11() {
            items.push(item(true, "help", "帮助", IconRef::Help));
        }
        items
    }
}

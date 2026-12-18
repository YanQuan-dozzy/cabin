use super::*;

impl ExplorerView {
    /// 文件夹空白处的 Win11 精简菜单（26H2 形状）。
    ///
    /// 原生把视图、排序、分组、新建、属性、终端和「显示更多选项」放在一张圆角浮层里，
    /// 第三方扩展项仍在经典菜单里。子菜单只展开一层：`查看` 里的「显示」开关直接平铺，
    /// 避免出现点不开的二级入口。
    pub(in crate::explorer) fn background_menu_rows(&self) -> Vec<MenuRow> {
        let current = self.listing_view_mode();
        let settings = &self.core.settings;
        let mut view_rows: Vec<MenuRow> = ViewMode::available_for(self.theme.family())
            .iter()
            .map(|mode| {
                MenuRow::item(mode.label(), MenuCommand::View(*mode)).radio(*mode == current)
            })
            .collect();
        view_rows.push(MenuRow::separator());
        view_rows.push(
            MenuRow::item("详细信息窗格", MenuCommand::ToggleDetailsPane)
                .checked(settings.details_pane),
        );
        view_rows.push(
            MenuRow::item("预览窗格", MenuCommand::TogglePreviewPane)
                .checked(self.preview.visible),
        );
        view_rows.push(MenuRow::separator());
        // 背景菜单的「查看」是平铺版：顺序与「查看 → 显示」一致，紧凑视图紧跟窗格开关。
        view_rows.push(
            MenuRow::item("紧凑视图", MenuCommand::ToggleCompact).checked(settings.compact),
        );
        view_rows.push(
            MenuRow::item("文件扩展名", MenuCommand::ToggleExtensions)
                .checked(settings.show_known_extensions),
        );
        view_rows.push(
            MenuRow::item("隐藏的项目", MenuCommand::ToggleHidden).checked(settings.show_hidden),
        );
        view_rows.push(
            MenuRow::item("项目复选框", MenuCommand::ToggleCheckboxes)
                .checked(settings.checkboxes),
        );

        let spec = self.core.sort_spec();
        let mut sort_rows = Self::sort_key_rows(spec, SortKey::menu_keys(self.core.folder_kind()));
        sort_rows.push(MenuRow::separator());
        sort_rows.push(
            MenuRow::item(
                "递增",
                MenuCommand::SortDirection(SortDirection::Ascending),
            )
            .radio(spec.direction == SortDirection::Ascending),
        );
        sort_rows.push(
            MenuRow::item(
                "递减",
                MenuCommand::SortDirection(SortDirection::Descending),
            )
            .radio(spec.direction == SortDirection::Descending),
        );

        let mut rows = vec![
            MenuRow::submenu("查看", view_rows)
                .glyph(self.theme.glyph(IconRef::GridView))
                .menu_id(MenuItemId::BackgroundView),
            MenuRow::submenu("排序方式", sort_rows)
                .glyph(self.theme.glyph(IconRef::Sort))
                .menu_id(MenuItemId::BackgroundSort),
            MenuRow::submenu("分组依据", self.group_menu_rows())
                .glyph(self.theme.glyph(IconRef::ListView))
                .menu_id(MenuItemId::BackgroundGroup),
        ];
        // 原生顺序：查看 / 排序方式 / 分组依据 / 刷新 │ 粘贴 / 粘贴快捷方式 / 撤销。
        // 可用性直接复用命令表与剪贴板状态，不在这里另写判断。
        rows.push(
            MenuRow::item("刷新", MenuCommand::FolderRefresh)
                .glyph(self.theme.glyph(IconRef::Refresh))
                .enabled(self.core.command_state(CommandId::Refresh).enabled)
                .menu_id(MenuItemId::BackgroundRefresh),
        );
        rows.push(MenuRow::separator());
        rows.push(
            MenuRow::item("粘贴", MenuCommand::FolderPaste)
                .glyph(self.theme.glyph(IconRef::Paste))
                .enabled(self.core.command_state(CommandId::Paste).enabled)
                .menu_id(MenuItemId::BackgroundPaste),
        );
        rows.push(
            MenuRow::item("粘贴快捷方式", MenuCommand::FolderPasteShortcut)
                .glyph(self.theme.glyph(IconRef::Paste))
                // 与经典背景菜单一致：剪贴板空着就置灰。
                .enabled(self.core.clipboard.is_some())
                .menu_id(MenuItemId::BackgroundPasteShortcut),
        );
        rows.push(
            MenuRow::item("撤销", MenuCommand::FolderUndo)
                .glyph(self.theme.glyph(IconRef::Undo))
                .enabled(self.core.command_state(CommandId::Undo).enabled)
                .menu_id(MenuItemId::BackgroundUndo),
        );
        rows.push(MenuRow::separator());
        let new_rows = self.new_item_menu_rows();
        if !new_rows.is_empty() {
            rows.push(
                MenuRow::submenu("新建", new_rows)
                    .glyph(self.theme.glyph(IconRef::New))
                    .menu_id(MenuItemId::BackgroundNew),
            );
        }
        rows.push(
            MenuRow::item("属性", MenuCommand::FolderProperties)
                .glyph(self.theme.glyph(IconRef::Properties))
                .shortcut("Alt+Enter")
                .menu_id(MenuItemId::FolderProperties),
        );
        // 原生的「自定义此文件夹…」在 Win11 精简菜单里没有，但它是 Win10 经典菜单的
        // 最后一项；这里按同一位置补上，动作仍是系统的「自定义」页（desktop.ini）。
        // 虚拟位置没有 desktop.ini，禁用而不是点了报错。
        rows.push(
            MenuRow::item("自定义文件夹…", MenuCommand::FolderCustomize)
                .glyph(self.theme.glyph(IconRef::Folder))
                .enabled(self.current_path().is_some())
                .menu_id(MenuItemId::FolderCustomize),
        );
        if self.current_path().is_some() {
            rows.push(MenuRow::separator());
            rows.push(
                MenuRow::item("在终端中打开", MenuCommand::FolderTerminal)
                    .glyph(self.theme.glyph(IconRef::Terminal))
                    .menu_id(MenuItemId::OpenTerminal),
            );
        }
        // 一步模式：系统项直接铺开；枚举不到就退回原来的「显示更多选项」，菜单不会变空。
        if self.shell_menu_target.is_some() {
            let entries = self.extra_shell_entries(&rows, &[]);
            if !entries.is_empty() {
                rows.push(MenuRow::separator());
                rows.extend(self.shell_entry_rows(&entries));
            }
        } else {
            rows.push(MenuRow::separator());
            rows.push(
                MenuRow::item("显示更多选项", MenuCommand::MoreBackgroundOptions)
                    .glyph(self.theme.glyph(IconRef::Preview)),
            );
        }
        // 自定义入口跟着菜单走，设置页不再重复一份。
        rows.push(MenuRow::item("自定义菜单…", MenuCommand::CustomizeMenu));
        crate::menu::filter_hidden_items(rows, &self.core.settings.menu_hidden_items)
    }

    /// 选中项里有没有"不在当前文件夹"的（搜索结果、聚合视图）——决定要不要给
    /// 「打开文件位置」：都在当前目录时这一项点下去只是重载同一个文件夹。
    pub(super) fn selection_outside_current_folder(&self) -> bool {
        let current = self
            .core
            .tabs
            .active()
            .and_then(|tab| tab.location.as_path().map(std::path::Path::to_path_buf));
        self.core.selection.iter().any(|index| {
            self.core
                .entry(index)
                .and_then(|entry| entry.id.as_path())
                .and_then(std::path::Path::parent)
                .is_some_and(|parent| current.as_deref() != Some(parent))
        })
    }

    /// 选中项的右键菜单（Win11 精简版）。
    ///
    /// 顶部命令可切回文字行，两种布局共用可用性、图标与命令。
    pub(in crate::explorer) fn item_menu_rows(&self) -> Vec<MenuRow> {
        let enabled = |id: CommandId| self.core.command_state(id).enabled;
        // 单选文件夹：原生会在「打开」下面多给「在新标签页 / 新窗口中打开」两行。
        let folder = self.single_folder_path();
        let settings = &self.core.settings;
        let mut rows = Vec::with_capacity(24);
        let mut actions = Vec::with_capacity(5);
        actions.push(
            MenuRow::item("剪切", MenuCommand::Clip(ClipMode::Cut))
                .glyph(self.theme.glyph(IconRef::Cut))
                .enabled(enabled(CommandId::Cut))
                .menu_id(MenuItemId::Cut),
        );
        actions.push(
            MenuRow::item("复制", MenuCommand::Clip(ClipMode::Copy))
                .glyph(self.theme.glyph(IconRef::Copy))
                .enabled(enabled(CommandId::Copy))
                .menu_id(MenuItemId::Copy),
        );
        actions.push(
            MenuRow::item("重命名", MenuCommand::Rename)
                .glyph(self.theme.glyph(IconRef::Rename))
                .enabled(self.rename_enabled())
                .menu_id(MenuItemId::Rename),
        );
        actions.push(
            MenuRow::item("共享", MenuCommand::Share)
                .glyph(self.theme.glyph(IconRef::Share))
                .enabled(enabled(CommandId::Share))
                .menu_id(MenuItemId::Share),
        );
        actions.push(
            MenuRow::item("删除", MenuCommand::Delete)
                .glyph(self.theme.glyph(IconRef::Delete))
                .enabled(enabled(CommandId::Delete))
                .menu_id(MenuItemId::Delete),
        );
        if !settings.menu_text {
            // 文字模式下这五枚收成横排工具按钮；被隐藏的项在末尾过滤，剩下的照常
            // 排在工具行里，全隐藏时工具行连同其下的分隔线一起收掉。
            for row in &mut actions {
                if let MenuRow::Item(item) = row {
                    item.toolbar = true;
                }
            }
            rows.append(&mut actions);
            rows.push(MenuRow::separator());
        }
        // 回收站的原生右键菜单第一项是「还原」；其余打开 / 剪贴板等入口保持原样。
        if self.core.folder_kind() == FolderKind::RecycleBin {
            rows.push(
                MenuRow::item("还原", MenuCommand::RestoreFromRecycle)
                    .glyph(self.theme.glyph(IconRef::Refresh))
                    .enabled(!self.core.selection.is_empty())
                    .menu_id(MenuItemId::RestoreRecycle),
            );
            rows.push(MenuRow::separator());
        }
        rows.push(
            MenuRow::item("打开", MenuCommand::Open)
                .glyph(self.theme.glyph(IconRef::Open))
                .enabled(enabled(CommandId::Open))
                .menu_id(MenuItemId::Open),
        );
        rows.extend(Self::open_in_rows(folder.is_some()));
        // 原生的「打开方式」只对**文件**出现（文件夹没有第二个程序能开），而且整个条目不画，
        // 不是置灰——多选与文件夹时这里少一行，与原生一致。
        if enabled(CommandId::OpenWith) {
            // 有系统推荐的应用时是子菜单（原生 22H2 起把应用平铺在菜单里）；
            // 列表还没回来 / 系统没给推荐时仍是原来那一条，弹系统的应用选择框。
            rows.push(self.open_with_menu_row().menu_id(MenuItemId::OpenWith));
        }
        if let Some(row) = self.archive_extract_folder_row() {
            rows.push(row.menu_id(MenuItemId::Extract));
        }
        if let Some(row) = self.archive_extract_row() {
            rows.push(row.menu_id(MenuItemId::Extract));
        }
        if self.selected_shortcut_path().is_some() {
            rows.push(
                MenuRow::item("打开目标文件位置", MenuCommand::OpenShortcutTarget)
                    .glyph(self.theme.glyph(IconRef::Folder))
                    .menu_id(MenuItemId::OpenShortcutTarget),
            );
        }
        // 「打开文件位置」只在**真的会跳走**时出现：搜索结果里的项来自别的目录，
        // 当前目录里的项点它只会重载一次同一个文件夹。原生在搜索态也一定给这一项。
        if self.selection_outside_current_folder() {
            rows.push(
                MenuRow::item("打开文件位置", MenuCommand::OpenLocation)
                    .glyph(self.theme.glyph(IconRef::Folder))
                    .menu_id(MenuItemId::OpenLocation),
            );
        }
        rows.push(MenuRow::separator());
        if settings.menu_text && !actions.is_empty() {
            rows.append(&mut actions);
            rows.push(MenuRow::separator());
        }
        // 「固定到快速访问」只对**单选文件夹**出现：原生对文件与多选都不画这一项。
        if let Some(path) = &folder {
            rows.push(
                MenuRow::item(
                    pin_label(self.quick_access_is_pinned(path)),
                    MenuCommand::PinSelected,
                )
                .menu_id(MenuItemId::PinSelected),
            );
        }
        rows.extend(
            self.file_favorite_menu_item()
                .map(|row| row.menu_id(MenuItemId::Favorite)),
        );
        // 「固定到开始菜单」：原生只给文件夹、程序与快捷方式，多选时要求全部符合。
        if self.pin_to_start_enabled() {
            rows.push(
                MenuRow::item("固定到「开始」菜单", MenuCommand::PinToStart)
                    .glyph(self.theme.glyph(IconRef::Pin))
                    .menu_id(MenuItemId::PinToStart),
            );
        }
        // 云占位文件的驻留策略：单选看该项状态，多选时整组都是占位文件才出现。
        // 目录不在内——目录的部分填充只说明子项枚举情况，读不出目录本身的驻留状态。
        let cloud = cabin_core::entry::cloud_placeholders(self.core.selected_entries());
        if !cloud.is_empty() {
            use cabin_core::entry::CloudAction;
            let targets: Vec<PathBuf> = cloud
                .iter()
                .filter_map(|(entry, _)| entry.id.as_path().map(Path::to_path_buf))
                .collect();
            for (label, action, id) in [
                ("始终保留在此设备上", CloudAction::Keep, MenuItemId::CloudKeep),
                ("释放空间", CloudAction::Free, MenuItemId::CloudFree),
            ] {
                let can_request = cloud.iter().any(|(_, state)| state.can_request(action));
                let command = MenuCommand::Cloud {
                    revision: self.revision,
                    targets: targets.clone(),
                    action,
                };
                // 只用一项时把"已经这个状态"标出来；多选的状态可能各不相同，不标。
                let checked = cloud.len() == 1
                    && action == CloudAction::Keep
                    && !cloud[0].1.can_request(action);
                rows.push(
                    MenuRow::item(label, command)
                        .checked(checked)
                        .enabled(can_request)
                        .menu_id(id),
                );
            }
        }
        // 移动 / 复制到在原生归「发送到」一类的二级命令；放在复制路径前比塞进
        // 「显示更多选项」好找，也符合 Win10 菜单的既有顺序。
        rows.push(
            MenuRow::item("移动到…", MenuCommand::TransferTo(ClipMode::Cut))
                .enabled(enabled(CommandId::Cut))
                .menu_id(MenuItemId::Transfer),
        );
        rows.push(
            MenuRow::item("复制到…", MenuCommand::TransferTo(ClipMode::Copy))
                .enabled(enabled(CommandId::Copy))
                .menu_id(MenuItemId::Transfer),
        );
        // 「发送到」的候选来自系统 SendTo 文件夹 + 驱动器；全是虚拟位置时没法交给 Shell，
        // 整条不画（比画出来点不动好）。
        if settings.menu_shortcut && self.selection_all_local() && enabled(CommandId::NewFolder) {
            rows.push(
                MenuRow::item("创建快捷方式", MenuCommand::CreateShortcut)
                    .menu_id(MenuItemId::CreateShortcut),
            );
        }
        if settings.menu_print {
            rows.push(
                MenuRow::item("打印", MenuCommand::Print(self.print_command_generation()))
                    .enabled(self.print_command_enabled())
                    .menu_id(MenuItemId::Print),
            );
        }
        let drives = self.send_to_drive_labels();
        if settings.menu_send_to && (!self.send_to.is_empty() || !drives.is_empty()) && self.selection_all_local() {
            rows.push(
                MenuRow::submenu("发送到", self.send_to_menu_rows())
                    .menu_id(MenuItemId::SendTo),
            );
        }
        if folder.is_some() {
            rows.push(
                MenuRow::item("在终端中打开", MenuCommand::OpenTerminalSelected)
                    .glyph(self.theme.glyph(IconRef::Terminal))
                    .menu_id(MenuItemId::OpenTerminal),
            );
        }
        // 压缩与「复制路径」在原生里自成一组（在属性之前）。
        rows.push(MenuRow::separator());
        rows.extend(
            self.archive_compression_menu()
                .map(|row| row.menu_id(MenuItemId::Compress)),
        );
        rows.push(
            MenuRow::item("复制路径", MenuCommand::CopyPath)
                .glyph(self.theme.glyph(IconRef::Copy))
                .enabled(enabled(CommandId::CopyPath))
                .menu_id(MenuItemId::CopyPath),
        );
        let properties = MenuRow::item("属性", MenuCommand::Properties)
            .glyph(self.theme.glyph(IconRef::Document))
            .enabled(enabled(CommandId::Properties))
            .menu_id(MenuItemId::Properties);
        if !settings.menu_properties_last {
            rows.push(properties.clone());
        }
        if self.shell_menu_target.is_some() {
            let entries = self.extra_shell_entries(&rows, &["属性", "自定义菜单"]);
            if !entries.is_empty() {
                rows.push(MenuRow::separator());
                rows.extend(self.shell_entry_rows(&entries));
            }
        } else {
            rows.push(MenuRow::separator());
            rows.push(
                MenuRow::item("显示更多选项", MenuCommand::MoreItemOptions)
                    .glyph(self.theme.glyph(IconRef::More)),
            );
        }
        rows.push(MenuRow::item("自定义菜单", MenuCommand::CustomizeMenu));
        if settings.menu_properties_last {
            rows.push(MenuRow::separator());
            rows.push(properties);
        }
        // 内置项隐藏与扩展项隐藏都在拼完「单元」之后统一过滤：`extra_shell_entries`
        // 还拿着带全部内建项的 `rows` 判重，被隐藏的内置项的同名系统项不会重新冒出来。
        crate::menu::filter_hidden_items(rows, &settings.menu_hidden_items)
    }

    /// 导航窗格行的右键菜单（Win11 弹层版）。行文案与顺序和 Win32 版保持一致。
    pub(in crate::explorer) fn nav_menu_rows(
        &self,
        path: &Path,
        pinned: bool,
        can_remove: bool,
        can_new_tab: bool,
    ) -> Vec<MenuRow> {
        let path = path.to_path_buf();
        let mut rows = vec![
            MenuRow::item(pin_label(pinned), MenuCommand::NavTogglePin(path.clone()))
                .glyph(self.theme.glyph(IconRef::Pin)),
        ];
        if can_remove {
            rows.push(MenuRow::item("从快速访问中移除", MenuCommand::NavRemove(path.clone())));
        }
        rows.push(MenuRow::separator());
        if can_new_tab {
            rows.push(MenuRow::item("在新标签页中打开", MenuCommand::NavOpenNewTab(path.clone())));
        }
        rows.push(MenuRow::item("在新窗口中打开", MenuCommand::NavOpenNewWindow(path.clone())));
        rows.push(
            MenuRow::item("属性", MenuCommand::NavProperties(path))
                .glyph(self.theme.glyph(IconRef::Properties)),
        );
        rows
    }

    /// 主页最近文件 / 收藏文件行的右键菜单（Win11 弹层版）。
    pub(in crate::explorer) fn home_file_menu_rows(
        &self,
        path: &Path,
        can_remove_recent: bool,
        favorite: Option<bool>,
    ) -> Vec<MenuRow> {
        let path = path.to_path_buf();
        let mut rows = vec![
            MenuRow::item("打开", MenuCommand::HomeFileOpen(path.clone()))
                .glyph(self.theme.glyph(IconRef::Open)),
            MenuRow::separator(),
            MenuRow::item("打开文件位置", MenuCommand::HomeFileShowInFolder(path.clone()))
                .glyph(self.theme.glyph(IconRef::Folder)),
        ];
        if let Some(favorite) = favorite {
            let label = if favorite { "添加到收藏夹" } else { "从收藏夹中移除" };
            rows.push(
                MenuRow::item(label, MenuCommand::SetFileFavorite { path: path.clone(), favorite })
                    .glyph(self.theme.glyph(IconRef::FavoriteStar)),
            );
        }
        if can_remove_recent {
            rows.push(
                MenuRow::item("从列表中移除", MenuCommand::HomeFileRemove(path.clone()))
                    .glyph(self.theme.glyph(IconRef::Delete)),
            );
        }
        rows.push(
            MenuRow::item("属性", MenuCommand::HomeFileProperties(path))
                .glyph(self.theme.glyph(IconRef::Properties)),
        );
        rows
    }

    /// 列头的右键菜单（Win11 弹层版）。
    pub(in crate::explorer) fn column_menu_rows(
        &self,
        column: ColumnId,
        auto_fit: bool,
    ) -> Vec<MenuRow> {
        let state = self.column_menu_state();
        let mut rows = Vec::new();
        if auto_fit {
            rows.push(MenuRow::item("将列调整为合适的大小", MenuCommand::ColumnAutoFit { column }));
            rows.push(MenuRow::item("将所有列调整为合适的大小", MenuCommand::ColumnAutoFitAll));
            rows.push(MenuRow::separator());
        }
        // 名称列固定显示、置灰；其余列勾选表示可见。
        rows.push(MenuRow::status("名称"));
        rows.push(
            MenuRow::item("修改日期", MenuCommand::ToggleColumn(ColumnChoice::DateModified))
                .checked(state.date),
        );
        rows.push(
            MenuRow::item("创建日期", MenuCommand::ToggleColumn(ColumnChoice::DateCreated))
                .checked(state.created),
        );
        rows.push(
            MenuRow::item("类型", MenuCommand::ToggleColumn(ColumnChoice::Type)).checked(state.type_),
        );
        rows.push(
            MenuRow::item("大小", MenuCommand::ToggleColumn(ColumnChoice::Size)).checked(state.size),
        );
        rows.push(
            MenuRow::item("路径", MenuCommand::ToggleColumn(ColumnChoice::Path)).checked(state.path),
        );
        rows.push(MenuRow::separator());
        rows.push(MenuRow::item("其他…", MenuCommand::ToggleColumn(ColumnChoice::Other)));
        rows
    }

    /// 「移动到 / 复制到」下拉的常用位置（Win11 弹层版）。
    pub(in crate::explorer) fn transfer_menu_rows(&self, mode: ClipMode) -> Vec<MenuRow> {
        let places: Vec<(String, PathBuf)> = self
            .this_pc_places
            .iter()
            .filter(|place| place.kind == ThisPcKind::Folder)
            .filter_map(|place| {
                let path = place.location.as_path().filter(|path| path.is_dir())?;
                Some((place.name.clone(), path.to_path_buf()))
            })
            .collect();
        let mut rows: Vec<MenuRow> = places
            .into_iter()
            .map(|(label, path)| {
                MenuRow::item(label, MenuCommand::TransferPlace { mode, path })
                    .glyph(self.theme.glyph(IconRef::Folder))
            })
            .collect();
        rows.push(MenuRow::separator());
        rows.push(MenuRow::item("选择位置…", MenuCommand::TransferPick(mode)));
        rows
    }

    /// 最近记录 / 地址栏历史列表（Win11 弹层版）。
    pub(in crate::explorer) fn recent_menu_rows(
        items: &[String],
        with_clear: bool,
        commands: impl Fn(usize) -> MenuCommand,
    ) -> Vec<MenuRow> {
        if items.is_empty() {
            return vec![MenuRow::status("(无最近记录)")];
        }
        let mut rows: Vec<MenuRow> = items
            .iter()
            .enumerate()
            .map(|(index, label)| MenuRow::item(label.clone(), commands(index)))
            .collect();
        if with_clear {
            rows.push(MenuRow::separator());
            rows.push(MenuRow::item("清除历史记录", MenuCommand::RecentClear));
        }
        rows
    }

    /// 导航窗格「此电脑」行的右键菜单（Win11 弹层版）。
    pub(in crate::explorer) fn nav_this_pc_menu_rows(&self, mapped: &[(char, String)]) -> Vec<MenuRow> {
        let mut rows = vec![
            MenuRow::item("刷新", MenuCommand::ThisPcRowRefresh)
                .glyph(self.theme.glyph(IconRef::Refresh)),
            MenuRow::separator(),
            MenuRow::item("系统属性", MenuCommand::ThisPcRowSystemProperties),
            MenuRow::item("计算机管理", MenuCommand::ThisPcRowComputerManagement),
            MenuRow::item("添加网络位置", MenuCommand::ThisPcRowNetworkPlace),
            MenuRow::separator(),
            MenuRow::item("映射网络驱动器…", MenuCommand::ThisPcRowMapDrive),
        ];
        if !mapped.is_empty() {
            rows.push(MenuRow::submenu(
                "断开网络驱动器",
                mapped
                    .iter()
                    .map(|(letter, target)| {
                        MenuRow::item(format!("{letter}:  {target}"), MenuCommand::ThisPcDisconnect(*letter))
                    })
                    .collect(),
            ));
        }
        rows
    }

    /// 此电脑页格子的右键菜单（Win11 弹层版）。
    pub(in crate::explorer) fn this_pc_tile_menu_rows(&self, location: &EntryId) -> Vec<MenuRow> {
        let has_path = location.as_path().is_some();
        let pinned = location.as_path().is_some_and(|path| self.pinned.contains(path));
        let pin = if pinned {
            "从“快速访问”取消固定"
        } else {
            "固定到“快速访问”"
        };
        let mut rows = vec![
            MenuRow::item("打开", MenuCommand::ThisPcOpen(location.clone()))
                .glyph(self.theme.glyph(IconRef::Open)),
            MenuRow::item("在新窗口中打开", MenuCommand::ThisPcNewWindow(location.clone())).enabled(has_path),
            MenuRow::separator(),
            MenuRow::item(pin, MenuCommand::ThisPcTogglePin(location.clone())).enabled(has_path),
            MenuRow::separator(),
            MenuRow::item("属性", MenuCommand::ThisPcProperties(location.clone()))
                .glyph(self.theme.glyph(IconRef::Properties)),
        ];
        if has_path {
            rows.push(MenuRow::separator());
            rows.push(
                MenuRow::item("显示更多选项", MenuCommand::ThisPcMoreOptions(location.clone()))
                    .glyph(self.theme.glyph(IconRef::More)),
            );
        }
        rows
    }

    /// 此电脑页空白处的右键菜单（Win11 弹层版）。
    pub(in crate::explorer) fn this_pc_background_menu_rows(&self) -> Vec<MenuRow> {
        vec![
            MenuRow::item("刷新", MenuCommand::ThisPcRefresh)
                .glyph(self.theme.glyph(IconRef::Refresh)),
            MenuRow::separator(),
            MenuRow::item("系统属性", MenuCommand::ThisPcSystemProperties),
            MenuRow::separator(),
            MenuRow::item("显示设置", MenuCommand::ThisPcDisplaySettings),
            MenuRow::item("个性化", MenuCommand::ThisPcPersonalization),
        ]
    }

    /// 右键拖入菜单（Win11 弹层版）。
    pub(in crate::explorer) fn right_drop_menu_rows(
        &self,
        items: &[EntryId],
        dest: &EntryId,
        options: cabin_core::drag::RightDropOptions,
    ) -> Vec<MenuRow> {
        use cabin_core::drag::RightDropAction::{Copy, Link, Move};
        let command = |action| MenuCommand::RightDrop {
            items: items.to_vec(),
            dest: dest.clone(),
            action,
        };
        vec![
            MenuRow::item("复制到当前位置", command(Copy)).enabled(options.allows(Copy)),
            MenuRow::item("移动到当前位置", command(Move)).enabled(options.allows(Move)),
            MenuRow::item("在当前位置创建快捷方式", command(Link)).enabled(options.allows(Link)),
            MenuRow::separator(),
            MenuRow::item("取消", MenuCommand::Dismiss),
        ]
    }
}


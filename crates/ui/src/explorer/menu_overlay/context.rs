use super::*;

/// 条目菜单的构造对象：内容页当前选区，或导航窗格里的一个具体文件夹。
#[derive(Clone, Copy)]
enum ItemMenuSubject<'a> {
    Selection,
    Folder(&'a Path),
}

impl ExplorerView {
    /// 文件夹空白处的 Win11 精简菜单（26H2 形状）。
    ///
    /// 原生把视图、排序、分组、新建、属性、终端和「显示更多选项」放在一张圆角浮层里，
    /// 第三方扩展项仍在经典菜单里。子菜单只展开一层：`查看` 里的「显示」开关直接平铺，
    /// 避免出现点不开的二级入口。
    pub(in crate::explorer) fn background_menu_rows(&self) -> Vec<MenuRow> {
        let view_rows = self.background_view_rows();
        self.folder_background_rows(view_rows)
    }

    /// 右键只展开一层，文件夹与「此电脑」共用这一份平铺的查看选项。
    pub(super) fn background_view_rows(&self) -> Vec<MenuRow> {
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
        view_rows
    }

    fn folder_background_rows(&self, view_rows: Vec<MenuRow>) -> Vec<MenuRow> {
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
        self.item_menu_rows_for(ItemMenuSubject::Selection)
    }

    /// 导航窗格文件夹行的菜单：与内容页单选文件夹共用同一份构造。
    ///
    /// 命令在执行时统一按 `OpenMenu::target` 绑定到该文件夹（见 `target_menu_command`），
    /// 所以标签、顺序、`MenuItemId` 与隐藏规则天然和内容页一致。
    pub(in crate::explorer) fn item_menu_rows_for_folder(&self, path: &Path) -> Vec<MenuRow> {
        self.item_menu_rows_for(ItemMenuSubject::Folder(path))
    }

    /// 内容页命令表按「当前选区」算可用性；导航行没有选区，按单个本地文件夹重算。
    fn item_menu_subject_enabled(&self, subject: ItemMenuSubject<'_>, id: CommandId) -> bool {
        match subject {
            ItemMenuSubject::Selection => self.core.command_state(id).enabled,
            ItemMenuSubject::Folder(_) => {
                let context = cabin_core::command::CommandContext {
                    selection_len: 1,
                    selection_count_known: true,
                    single_is_dir: true,
                    location_writable: true,
                    virtual_writable: false,
                    virtual_paste_target: false,
                    clipboard_has_files: self.core.clipboard.is_some(),
                    can_undo: false,
                    can_redo: false,
                    in_recycle_bin: false,
                };
                id.state(&context, self.theme.family()).enabled
            }
        }
    }

    fn item_menu_rows_for(&self, subject: ItemMenuSubject<'_>) -> Vec<MenuRow> {
        let selection = matches!(subject, ItemMenuSubject::Selection);
        let enabled = |id: CommandId| self.item_menu_subject_enabled(subject, id);
        // 单选文件夹：原生会在「打开」下面多给「在新标签页 / 新窗口中打开」两行。
        let folder = match subject {
            ItemMenuSubject::Selection => self.single_folder_path(),
            ItemMenuSubject::Folder(path) => Some(path.to_path_buf()),
        };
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
                .enabled(match subject {
                    ItemMenuSubject::Selection => self.rename_enabled(),
                    ItemMenuSubject::Folder(_) => enabled(CommandId::Rename),
                })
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
        if selection && self.core.folder_kind() == FolderKind::RecycleBin {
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
        if selection && enabled(CommandId::OpenWith) {
            // 有系统推荐的应用时是子菜单（原生 22H2 起把应用平铺在菜单里）；
            // 列表还没回来 / 系统没给推荐时仍是原来那一条，弹系统的应用选择框。
            rows.push(self.open_with_menu_row().menu_id(MenuItemId::OpenWith));
        }
        if selection {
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
        if selection {
            rows.extend(
                self.file_favorite_menu_item()
                    .map(|row| row.menu_id(MenuItemId::Favorite)),
            );
        }
        // 「固定到开始菜单」：原生只给文件夹、程序与快捷方式，多选时要求全部符合。
        let pin_to_start = match subject {
            ItemMenuSubject::Selection => self.pin_to_start_enabled(),
            ItemMenuSubject::Folder(path) => is_start_pinnable(path, true),
        };
        if pin_to_start {
            rows.push(
                MenuRow::item("固定到「开始」菜单", MenuCommand::PinToStart)
                    .glyph(self.theme.glyph(IconRef::Pin))
                    .menu_id(MenuItemId::PinToStart),
            );
        }
        // 云占位文件的驻留策略：单选看该项状态，多选时整组都是占位文件才出现。
        // 目录不在内——目录的部分填充只说明子项枚举情况，读不出目录本身的驻留状态。
        if selection {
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
        let all_local = match subject {
            ItemMenuSubject::Selection => self.selection_all_local(),
            ItemMenuSubject::Folder(_) => true,
        };
        if settings.menu_shortcut && all_local && enabled(CommandId::NewFolder) {
            rows.push(
                MenuRow::item("创建快捷方式", MenuCommand::CreateShortcut)
                    .menu_id(MenuItemId::CreateShortcut),
            );
        }
        let print_enabled = selection && self.print_command_enabled();
        if settings.menu_print {
            rows.push(
                MenuRow::item("打印", MenuCommand::Print(self.print_command_generation()))
                    .enabled(print_enabled)
                    .menu_id(MenuItemId::Print),
            );
        }
        let drives = self.send_to_drive_labels();
        if settings.menu_send_to && (!self.send_to.is_empty() || !drives.is_empty()) && all_local {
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
        let compression = match subject {
            ItemMenuSubject::Selection => self.archive_compression_menu(),
            ItemMenuSubject::Folder(path) => self.archive_compression_menu_for_folder(path),
        };
        rows.extend(compression.map(|row| row.menu_id(MenuItemId::Compress)));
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

    /// 导航行是否可展开以及当前展开态；快速访问固定项与 WSL 根按叶节点 / 专用开关处理。
    ///
    /// 快速访问固定项在两种观感下都是叶节点（`tree.rs` 的 `expandable = false`），
    /// 其余能出现在导航树里的目录按 `nav_expanded` 判定当前是否展开。
    fn nav_folder_expanded(&self, path: &Path) -> Option<bool> {
        if self.wsl.root.as_deref().is_some_and(|root| same_path(root, path)) {
            return None;
        }
        if self.navigation_items().iter().any(|item| same_path(&item.path, path)) {
            return None;
        }
        Some(self.nav_expanded.contains(&Self::nav_key(path)))
    }

    fn nav_toggle_expand_row(&self, path: &Path) -> Option<MenuRow> {
        let expanded = self.nav_folder_expanded(path)?;
        Some(
            MenuRow::item(
                if expanded { "折叠" } else { "展开" },
                MenuCommand::NavToggleExpand(path.to_path_buf()),
            )
            .glyph(
                self.theme
                    .glyph(if expanded { IconRef::ChevronDown } else { IconRef::ChevronRight }),
            ),
        )
    }

    /// 导航窗格文件夹行的右键菜单（Win11 弹层版）。
    ///
    /// 条目部分与内容页单选文件夹完全共用 `item_menu_rows_for_folder`（顺序、图标、
    /// 隐藏项、第三方扩展与自定义菜单入口都一致）；导航窗格只额外补顶层「展开 / 折叠」，
    /// 以及「从快速访问中移除」这条 Cabin 自己的入口。
    pub(in crate::explorer) fn nav_folder_menu_rows(
        &self,
        path: &Path,
        can_remove: bool,
    ) -> Vec<MenuRow> {
        let base = self.item_menu_rows_for_folder(path);
        let toolbar = base.iter().take_while(|row| row.in_toolbar()).count();
        let mut rows: Vec<MenuRow> = base[..toolbar].to_vec();
        if let Some(expand) = self.nav_toggle_expand_row(path) {
            rows.push(expand);
        }
        rows.extend_from_slice(&base[toolbar..]);
        if can_remove {
            let remove = MenuRow::item("从快速访问中移除", MenuCommand::NavRemove(path.to_path_buf()));
            // 跟在「固定到快速访问」后面（与旧导航菜单的位置一致）；该行被隐藏时
            // 退到「自定义菜单」之前，入口不丢。
            let after_pin = rows.iter().position(|row| {
                matches!(row, MenuRow::Item(item) if item.menu_id == Some(MenuItemId::PinSelected))
            });
            let at = after_pin.map(|index| index + 1).unwrap_or_else(|| {
                rows.iter()
                    .position(|row| matches!(row, MenuRow::Item(item) if item.command == Some(MenuCommand::CustomizeMenu)))
                    .unwrap_or(rows.len())
            });
            rows.insert(at, remove);
        }
        rows
    }

    /// 导航窗格驱动器行的右键菜单（Win11 弹层版）。
    ///
    /// 原生 26H2 的驱动器行只给驱动器自己的命令（展开 / 新标签 / 新窗口 / 格式化 /
    /// 固定 / 新建 / 属性），其余经典项仍在「显示更多选项」后。这里同样接上一步模式
    /// 的系统项与自定义菜单过滤，避免驱动器右键绕开自定义菜单。
    pub(in crate::explorer) fn nav_drive_menu_rows(&self, path: &Path) -> Vec<MenuRow> {
        let settings = &self.core.settings;
        let pinned = self.quick_access_is_pinned(path);
        let drive = self.drives.iter().find(|drive| same_path(&drive.path, path));
        let can_format = drive.is_some_and(DriveInfo::can_format);
        let can_rename = drive.is_some_and(DriveInfo::can_rename_volume);
        let mut rows = Vec::new();
        let toolbar = !settings.menu_text;
        let action = |mut row: MenuRow| {
            if toolbar {
                if let MenuRow::Item(item) = &mut row {
                    item.toolbar = true;
                }
            }
            row
        };
        rows.push(action(
            MenuRow::item("复制", MenuCommand::Clip(ClipMode::Copy))
                .glyph(self.theme.glyph(IconRef::Copy))
                .menu_id(MenuItemId::Copy),
        ));
        rows.push(action(
            MenuRow::item("重命名", MenuCommand::Rename)
                .glyph(self.theme.glyph(IconRef::Rename))
                .enabled(can_rename)
                .menu_id(MenuItemId::Rename),
        ));
        if toolbar {
            rows.push(MenuRow::separator());
        }
        if let Some(expand) = self.nav_toggle_expand_row(path) {
            rows.push(expand);
        }
        rows.push(
            MenuRow::item("在新标签页中打开", MenuCommand::OpenInNewTab)
                .menu_id(MenuItemId::OpenInNewTab),
        );
        rows.push(
            MenuRow::item("在新窗口中打开", MenuCommand::OpenInNewWindow)
                .menu_id(MenuItemId::OpenInNewWindow),
        );
        rows.push(
            MenuRow::item("格式化…", MenuCommand::NavFormatDrive(path.to_path_buf()))
                .glyph(self.theme.glyph(IconRef::Properties))
                .enabled(can_format),
        );
        rows.push(
            MenuRow::item(pin_label(pinned), MenuCommand::PinSelected)
                .menu_id(MenuItemId::PinSelected),
        );
        rows.push(
            MenuRow::item("固定到「开始」菜单", MenuCommand::PinToStart)
                .glyph(self.theme.glyph(IconRef::Pin))
                .menu_id(MenuItemId::PinToStart),
        );
        let new_rows: Vec<MenuRow> = self
            .new_item_menu_rows()
            .into_iter()
            .filter(|row| {
                !matches!(
                    row,
                    MenuRow::Item(item)
                        if matches!(
                            item.command,
                            Some(MenuCommand::NewItem(index))
                                if self.new_item_types.get(index).is_some_and(|kind| {
                                    matches!(kind.kind, NewItemKind::Shortcut)
                                })
                        )
                )
            })
            .collect();
        if !new_rows.is_empty() {
            rows.push(
                MenuRow::submenu("新建", new_rows)
                    .glyph(self.theme.glyph(IconRef::New))
                    .menu_id(MenuItemId::BackgroundNew),
            );
        }
        rows.push(
            MenuRow::item("属性", MenuCommand::Properties)
                .glyph(self.theme.glyph(IconRef::Document))
                .shortcut("Alt+Enter")
                .menu_id(MenuItemId::Properties),
        );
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
        crate::menu::filter_hidden_items(rows, &settings.menu_hidden_items)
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
    ///
    /// 按 Win11 26H2 的顺序：展开 / 折叠 → 在新标签页 / 新窗口中打开 → 网络位置与映射驱动器
    /// → 刷新 / 计算机管理 / 属性 → 显示更多选项与自定义菜单。断开网络驱动器仍以已映射盘符
    /// 为子菜单；没有映射时保留置灰的一行，位置与原生一致。
    pub(in crate::explorer) fn nav_this_pc_menu_rows(&self, mapped: &[(char, String)]) -> Vec<MenuRow> {
        let expanded = self.nav_this_pc_expanded;
        let mut rows = vec![
            MenuRow::item(
                if expanded { "折叠" } else { "展开" },
                MenuCommand::ThisPcToggleExpand,
            )
            .glyph(
                self.theme
                    .glyph(if expanded { IconRef::ChevronDown } else { IconRef::ChevronRight }),
            ),
            MenuRow::item("在新标签页中打开", MenuCommand::ThisPcOpenNewTab)
                .menu_id(MenuItemId::OpenInNewTab),
            MenuRow::item(
                "在新窗口中打开",
                MenuCommand::ThisPcNewWindow(EntryId::ThisPc),
            )
            .menu_id(MenuItemId::OpenInNewWindow),
            MenuRow::separator(),
            MenuRow::item("添加一个网络位置", MenuCommand::ThisPcRowNetworkPlace),
            MenuRow::item("映射网络驱动器…", MenuCommand::ThisPcRowMapDrive),
        ];
        if mapped.is_empty() {
            rows.push(
                MenuRow::item("断开网络驱动器的连接…", MenuCommand::Dismiss).enabled(false),
            );
        } else {
            rows.push(MenuRow::submenu(
                "断开网络驱动器的连接",
                mapped
                    .iter()
                    .map(|(letter, target)| {
                        MenuRow::item(
                            format!("{letter}:  {target}"),
                            MenuCommand::ThisPcDisconnect(*letter),
                        )
                    })
                    .collect(),
            ));
        }
        rows.push(MenuRow::separator());
        rows.push(MenuRow::item("刷新", MenuCommand::ThisPcRowRefresh).glyph(self.theme.glyph(IconRef::Refresh)));
        rows.push(MenuRow::item("计算机管理", MenuCommand::ThisPcRowComputerManagement));
        rows.push(
            MenuRow::item("属性", MenuCommand::ThisPcRowSystemProperties)
                .glyph(self.theme.glyph(IconRef::Properties))
                .shortcut("Alt+Enter")
                .menu_id(MenuItemId::Properties),
        );
        rows.push(MenuRow::separator());
        rows.push(
            MenuRow::item("显示更多选项", MenuCommand::ThisPcRowMoreOptions)
                .glyph(self.theme.glyph(IconRef::More)),
        );
        rows.push(MenuRow::item("自定义菜单", MenuCommand::CustomizeMenu));
        crate::menu::filter_hidden_items(rows, &self.core.settings.menu_hidden_items)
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


use super::*;

impl ExplorerView {

    /// 排序键的顺序与原生一致：名称 / 修改日期 / 类型 / 大小 / 创建日期 / 作者 / 标记 / 标题。
    ///
    /// 对照 Win10 实测，第八项「标题」与
    /// 标记 / 作者共用同一条属性读取管线。抽成纯函数便于单测顺序与圆点。
    pub(in crate::explorer) fn sort_key_rows(spec: SortSpec, keys: &[SortKey]) -> Vec<MenuRow> {
        keys.iter()
            .map(|key| {
                MenuRow::item(key.label(), MenuCommand::Sort(*key))
                    .radio(spec.key == *key)
            })
            .collect()
    }

    /// 排序菜单：排列方式 + 排序键 + 递增 / 递减 + 分组依据。
    ///
    /// Win11 26H2 只把前三项留在顶层，其余键收进「更多 ▸」；Win10 仍是八项平铺。
    /// 分组在功能区另有按钮，
    /// 这里以子菜单保留（不放进「查看」菜单，避免入口丢失）。
    ///
    /// 「文件夹优先 / 文件优先 / 混合排列」原先各自是命令栏「…」里的一级项，原生放在
    /// 「排序」下拉顶部，这里同步归位（与 QAT 三枚按钮读同一份 `settings.folder_order`）。
    pub(in crate::explorer) fn sort_menu_rows(&self) -> Vec<MenuRow> {
        if self.theme.family().is_win11() && self.is_this_pc() && !self.core.is_searching() {
            let mut rows = this_pc::sort_rows(self.core.settings.this_pc_order);
            rows.push(MenuRow::separator());
            rows.push(MenuRow::submenu("分组依据", self.group_menu_rows()));
            return rows;
        }
        let spec = self.core.sort_spec();
        let kind = self.core.folder_kind();
        let order = self.core.settings.folder_order;
        let mut rows: Vec<MenuRow> = cabin_core::sort::FolderOrder::ALL
            .iter()
            .map(|option| {
                MenuRow::item(option.label(), MenuCommand::FolderOrder(*option))
                    .radio(*option == order)
            })
            .collect();
        rows.push(MenuRow::separator());
        rows.extend(if self.theme.family().is_win11() {
            Self::win11_sort_rows(spec, kind)
        } else {
            // 回收站只列原生那五项（名称 / 原位置 / 删除日期 / 类型 / 大小）。
            let mut key_rows = Self::sort_key_rows(spec, SortKey::menu_keys(kind));
            key_rows.push(MenuRow::separator());
            key_rows.extend(direction_rows(spec));
            key_rows
        });
        rows.push(MenuRow::separator());
        // 「更多排序键…」「选择列…」原生 Win11 菜单没有，但「路径 / 拍摄日期…」这些
        // 扩展键与列选择只有这个入口，保留在此。
        let extra_keys = !SortKey::more_keys(kind, false).is_empty();
        if self.theme.family().is_win11() {
            // 26H2 原图里「分组依据」是最后一项，扩展入口排到它下面。
            rows.push(MenuRow::submenu("分组依据", self.group_menu_rows()));
            rows.push(MenuRow::separator());
            if extra_keys {
                rows.push(MenuRow::item("更多排序键…", MenuCommand::MoreKeys { grouping: false }));
            }
            rows.push(MenuRow::item("选择列…", MenuCommand::ColumnChooser));
        } else {
            if extra_keys {
                rows.push(MenuRow::item("更多…", MenuCommand::MoreKeys { grouping: false }));
            }
            rows.push(MenuRow::item("选择列…", MenuCommand::ColumnChooser));
            rows.push(MenuRow::submenu("分组依据", self.group_menu_rows()));
        }
        rows
    }

    /// Win11 26H2 的排序键区块：名称 / 修改日期 / 类型 / 更多 ▸ + 递增 / 递减。
    ///
    /// 回收站只有原生五项，直接平铺——原生回收站菜单没有「更多」这一层。
    pub(in crate::explorer) fn win11_sort_rows(spec: SortSpec, kind: FolderKind) -> Vec<MenuRow> {
        let keys = SortKey::menu_keys(kind);
        let split = if kind == FolderKind::RecycleBin {
            keys.len()
        } else {
            keys.len().min(3)
        };
        let (top, more) = keys.split_at(split);
        let mut rows = Self::sort_key_rows(spec, top);
        if !more.is_empty() {
            // 「更多」只是入口，圆点留在子菜单里，原生也不在这行点圆点。
            rows.push(MenuRow::submenu("更多", Self::sort_key_rows(spec, more)));
        }
        rows.push(MenuRow::separator());
        rows.extend(direction_rows(spec));
        rows
    }

    /// 「分组依据」的选项：(无) + 分组键，当前项带圆点。
    ///
    /// Win11 26H2 的子菜单把八个原生键全部列出（对照「排序 → 分组依据」截图）；
    /// Win10 沿用四个常用键 + 「更多…」。
    pub(in crate::explorer) fn group_menu_rows(&self) -> Vec<MenuRow> {
        if self.theme.family().is_win11() && self.is_this_pc() && !self.core.is_searching() {
            return this_pc::group_rows(self.core.settings.this_pc_order);
        }
        let mut rows = vec![
            MenuRow::item("(无)", MenuCommand::Group(None))
                .radio(self.core.group_by().is_none()),
        ];
        let kind = self.core.folder_kind();
        let keys = if self.theme.family().is_win11() {
            SortKey::menu_keys(kind)
        } else {
            SortKey::group_keys(kind)
        };
        for &key in keys {
            rows.push(MenuRow::item(key.label(), MenuCommand::Group(Some(key)))
                .radio(self.core.group_by() == Some(key)));
        }
        if !SortKey::more_keys(kind, true).is_empty() {
            rows.push(MenuRow::item("更多分组键…", MenuCommand::MoreKeys { grouping: true }));
        }
        rows
    }

    /// 「显示」子菜单：导航窗格与四个显示开关。
    ///
    /// 原生 24H2 / 26300 把这几项收在「查看 → 显示」里，导航窗格不在顶层；
    /// 抽成纯函数是为了钉住顺序与勾选状态（菜单行没有独立的窗口测试）。
    pub(in crate::explorer) fn view_show_rows(settings: &cabin_core::Settings) -> Vec<MenuRow> {
        // 顺序照 26H2 原图：导航窗格 / 紧凑视图 / 项目复选框 / 文件扩展名 / 隐藏的项目。
        vec![
            MenuRow::item("导航窗格", MenuCommand::ToggleNavPane).checked(settings.nav_pane),
            MenuRow::item("紧凑视图", MenuCommand::ToggleCompact).checked(settings.compact),
            MenuRow::item("项目复选框", MenuCommand::ToggleCheckboxes)
                .checked(settings.checkboxes),
            MenuRow::item("文件扩展名", MenuCommand::ToggleExtensions)
                .checked(settings.show_known_extensions),
            MenuRow::item("隐藏的项目", MenuCommand::ToggleHidden).checked(settings.show_hidden),
        ]
    }

    pub(in crate::explorer) fn navigation_options(settings: &Settings) -> Vec<MenuRow> {
        [
            ("显示所有文件夹", Toggle::NavAllFolders),
            ("显示库", Toggle::NavLibraries),
            ("展开到打开的文件夹", Toggle::NavExpand),
        ].into_iter().map(|(label, option)| {
            MenuRow::item(label, MenuCommand::NavigationOption(option))
                .checked(settings.toggle(option))
        }).collect()
    }

    /// Win10 功能区「查看 → 导航窗格 ▾」下拉：对照原生 19045 截图，
    /// 勾选「导航窗格」、分隔线、展开到打开的文件夹 / 显示所有文件夹 / 显示库。
    pub(in crate::explorer) fn win10_nav_dropdown_rows(settings: &Settings) -> Vec<MenuRow> {
        vec![
            MenuRow::item("导航窗格", MenuCommand::ToggleNavPane).checked(settings.nav_pane),
            MenuRow::separator(),
            MenuRow::item(
                "展开到打开的文件夹",
                MenuCommand::NavigationOption(Toggle::NavExpand),
            )
            .checked(settings.nav_expand),
            MenuRow::item(
                "显示所有文件夹",
                MenuCommand::NavigationOption(Toggle::NavAllFolders),
            )
            .checked(settings.nav_all_folders),
            MenuRow::item(
                "显示库",
                MenuCommand::NavigationOption(Toggle::NavLibraries),
            )
            .checked(settings.nav_libraries),
        ]
    }

    /// Win10 功能区「删除 ▾」菜单。原生顺序：回收 / 永久删除 ‖ 显示回收确认。
    ///
    /// `can_recycle` 在回收站与没有回收站的虚拟位置为假：那里「回收」无处可去，
    /// 「永久删除」仍可用（回收站里主按钮也走永久删除确认）。
    pub(in crate::explorer) fn delete_dropdown_rows(
        confirm: bool,
        delete_enabled: bool,
        can_recycle: bool,
    ) -> Vec<MenuRow> {
        vec![
            MenuRow::item("回收", MenuCommand::Delete).enabled(delete_enabled && can_recycle),
            MenuRow::item("永久删除", MenuCommand::BarAction("delete_permanent"))
                .enabled(delete_enabled),
            MenuRow::separator(),
            MenuRow::item(
                "显示回收确认",
                MenuCommand::BarAction("toggle_delete_confirm"),
            )
            .checked(confirm),
        ]
    }

    /// Win10 功能区「重命名 ▾」菜单：主按钮仍是就地重命名，箭头里补批量重命名入口。
    pub(in crate::explorer) fn rename_dropdown_rows(
        can_rename: bool,
        can_batch: bool,
    ) -> Vec<MenuRow> {
        vec![
            MenuRow::item("重命名", MenuCommand::Rename).enabled(can_rename),
            MenuRow::item("批量重命名…", MenuCommand::BarAction("batch_rename"))
                .enabled(can_batch),
        ]
    }

    /// Win10 功能区「更多 ▾」：Win11 命令栏 / 观感里有、而 Win10 功能区没有直接按钮的功能。
    ///
    /// 顺序：Cabin 工具（查重 / 哈希 / 数据流 / 工作区 / 活动时间线）‖
    /// Win11 观感组件（图库 / 紧凑视图）‖ 全局入口（键盘快捷方式 / 设置）。
    pub(in crate::explorer) fn more_dropdown_rows(
        compact: bool,
        hashes: bool,
        data_streams: bool,
    ) -> Vec<MenuRow> {
        vec![
            MenuRow::item("查找重复文件…", MenuCommand::BarAction("dedupe")),
            MenuRow::item("文件哈希…", MenuCommand::BarAction("hashes")).enabled(hashes),
            MenuRow::item("数据流…", MenuCommand::BarAction("data_streams")).enabled(data_streams),
            MenuRow::item("工作区…", MenuCommand::BarAction("workspaces")),
            MenuRow::item("活动时间线…", MenuCommand::BarAction("activity")),
            MenuRow::separator(),
            MenuRow::item("图库", MenuCommand::BarAction("gallery")),
            MenuRow::item("紧凑视图", MenuCommand::ToggleCompact).checked(compact),
            MenuRow::separator(),
            MenuRow::item("键盘快捷方式", MenuCommand::BarAction("shortcuts")),
            MenuRow::item("设置…", MenuCommand::BarAction("cabin_settings")),
        ]
    }

    pub(in crate::explorer) fn delete_menu_rows(&self) -> Vec<MenuRow> {
        let context = self.core.command_context();
        let delete_enabled = self.core.command_state(CommandId::Delete).enabled;
        let can_recycle = !context.in_recycle_bin && !context.virtual_writable;
        Self::delete_dropdown_rows(
            self.core.settings.delete_confirm,
            delete_enabled,
            can_recycle,
        )
    }

    pub(in crate::explorer) fn rename_menu_rows(&self) -> Vec<MenuRow> {
        Self::rename_dropdown_rows(self.rename_enabled(), self.batch_tools_enabled())
    }

    pub(in crate::explorer) fn organize_more_menu_rows(&self) -> Vec<MenuRow> {
        Self::more_dropdown_rows(
            self.core.settings.compact,
            self.hashes_enabled(),
            self.data_streams_enabled(),
        )
    }

    /// 主页把布局、互斥的右侧窗格各列为一组，两组可以同时有圆点。
    pub(in crate::explorer) fn home_view_rows(
        current: ViewMode,
        settings: &Settings,
        preview: bool,
    ) -> Vec<MenuRow> {
        let mut rows: Vec<_> = ViewMode::HOME.into_iter()
            .map(|mode| MenuRow::item(mode.label(), MenuCommand::View(mode)).radio(mode == current))
            .collect();
        // 只在主页分组，普通目录沿用连续的五项开关。
        let mut show = Vec::new();
        for row in Self::view_show_rows(settings) {
            if matches!(&row, MenuRow::Item(item) if matches!(
                item.command, Some(MenuCommand::ToggleCompact | MenuCommand::ToggleCheckboxes)
            )) {
                show.push(MenuRow::separator());
            }
            show.push(row);
        }
        rows.extend([
            MenuRow::separator(),
            MenuRow::item("详细信息窗格", MenuCommand::ToggleDetailsPane)
                .radio(settings.details_pane && !preview),
            MenuRow::item("预览窗格", MenuCommand::TogglePreviewPane).radio(preview),
            MenuRow::separator(),
            MenuRow::submenu("显示", show),
        ]);
        rows
    }

    /// 查看菜单：视图档位 + 两个窗格开关 + 「显示」子菜单。
    ///
    /// 对照 26300 原图：视图项带圆点（当前档）；「详细信息窗格 / 预览窗格」直接列在档位之后，
    /// 带勾选与图标；最后才是「显示」子菜单。排序 / 分组不在查看菜单里——它们留在
    /// 「排序」下拉和命令栏「…」中，与原生一致。
    pub(in crate::explorer) fn view_menu_rows(&self) -> Vec<MenuRow> {
        let current = self.listing_view_mode();
        let settings = &self.core.settings;
        let mut rows: Vec<MenuRow> = ViewMode::available_for(self.theme.family())
            .iter()
            .map(|mode| {
                MenuRow::item(mode.label(), MenuCommand::View(*mode)).radio(*mode == current)
            })
            .collect();
        rows.push(MenuRow::separator());
        // 原生 26300 的「查看」菜单把两个窗格开关直接列出来，带勾选标记与图标。
        rows.push(
            MenuRow::item("详细信息窗格", MenuCommand::ToggleDetailsPane)
                .glyph(self.theme.glyph(IconRef::Panel))
                .checked(settings.details_pane),
        );
        rows.push(
            MenuRow::item("预览窗格", MenuCommand::TogglePreviewPane)
                .glyph(self.theme.glyph(IconRef::Preview))
                .checked(self.preview.visible),
        );
        rows.push(MenuRow::separator());
        rows.push(MenuRow::submenu("显示", Self::view_show_rows(settings)));
        rows.push(MenuRow::submenu("导航窗格选项", Self::navigation_options(settings)));
        rows
    }

    /// Win11 主页命令栏「筛选器」下拉：七项单选，当前项带圆点。
    pub(in crate::explorer) fn home_type_filter_rows(&self) -> Vec<MenuRow> {
        HomeTypeFilter::ALL
            .iter()
            .map(|&filter| {
                MenuRow::item(filter.label(), MenuCommand::HomeTypeFilter(filter))
                    .radio(self.home_type_filter == filter)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_view_groups_layout_panes_and_show_without_losing_toggle_state() {
        let settings = Settings {
            details_pane: true,
            nav_pane: true,
            compact: false,
            checkboxes: false,
            show_known_extensions: true,
            show_hidden: false,
            ..Settings::default()
        };
        let rows = ExplorerView::home_view_rows(ViewMode::Tiles, &settings, false);
        let [MenuRow::Item(tiles), MenuRow::Item(content), MenuRow::Separator,
            MenuRow::Item(details), MenuRow::Item(preview), MenuRow::Separator,
            MenuRow::Item(show)] = rows.as_slice() else { panic!("主页查看菜单分组") };
        assert_eq!(tiles.command, Some(MenuCommand::View(ViewMode::Tiles)));
        assert_eq!(content.command, Some(MenuCommand::View(ViewMode::Content)));
        assert_eq!(details.command, Some(MenuCommand::ToggleDetailsPane));
        assert_eq!(preview.command, Some(MenuCommand::TogglePreviewPane));
        assert_eq!([tiles.mark, content.mark, details.mark, preview.mark],
            [MenuMark::Radio, MenuMark::None, MenuMark::Radio, MenuMark::None]);
        assert_eq!(show.label, tr("显示"));
        let [MenuRow::Item(nav), MenuRow::Separator, MenuRow::Item(compact), MenuRow::Separator,
            MenuRow::Item(boxes), MenuRow::Item(extensions), MenuRow::Item(hidden)] =
            show.children.as_slice() else { panic!("主页显示菜单分组") };
        assert_eq!([nav.mark, compact.mark, boxes.mark, extensions.mark, hidden.mark],
            [MenuMark::Check, MenuMark::None, MenuMark::None, MenuMark::Check, MenuMark::None]);
        assert_eq!(crate::menu::step(&show.children, Some(0), true), Some(2));
        assert_eq!(crate::menu::step(&show.children, Some(2), true), Some(4));

        let marks = |preview| ExplorerView::home_view_rows(ViewMode::Content, &Settings::default(), preview)
            .into_iter().filter_map(|row| match row {
                MenuRow::Item(item) if item.mark == MenuMark::Radio => item.command,
                _ => None,
            }).collect::<Vec<_>>();
        assert_eq!(marks(false), [MenuCommand::View(ViewMode::Content)]);
        assert_eq!(marks(true), [MenuCommand::View(ViewMode::Content), MenuCommand::TogglePreviewPane]);
    }
}


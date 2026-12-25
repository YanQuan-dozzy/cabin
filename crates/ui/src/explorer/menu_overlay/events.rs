use super::*;

impl ExplorerView {
    // —— Win11 自绘弹层菜单 ——
    //
    // 原生 24H2 的右键菜单与命令栏下拉都是 XAML `MenuFlyout`：圆角浮层、32px 行高、图标列、
    // 勾选标记、子菜单。0.108 的 `Menu` 只能挂在元素上由框架自己弹——行是虚拟化的，右键会
    // 先改选择再整行重建，挂上去的浮出会被换掉；命令栏按钮的 `on_click` 又不带坐标。
    // 所以弹层自己画：`crate::menu` 管数据与几何，下面这几个方法管视图与交互。
    // 观感只换 tokens，不换菜单实现：Win10 模式同样用自绘弹层；只有 `MenuStyle::Win10`
    // 或 Shell 自带内容的菜单（`显示更多选项` / `Shift+右键` / 回收站等）才走 Win32 经典菜单。

    /// 当前观感与菜单样式是否走自绘弹层。
    ///
    /// 观感只管配色与字号，不限制弹层能力：Win10 观感同样使用自定义右键菜单（隐藏内置项 /
    /// 第三方扩展、一步直接显示、条目布局）；只有用户明确选「Win10 样式」时才交给系统经典菜单。
    pub(in crate::explorer) fn uses_overlay_menus(&self) -> bool {
        overlay_menus_for(self.theme.family(), self.core.settings.menu_style)
    }

    /// 经典 Win32 菜单（Win10 样式 / 显示更多选项）的隐藏过滤条件：把自定义菜单里的
    /// 隐藏内置项与第三方扩展清单一起交给 `shell-win`，在弹出前从 HMENU 删掉对应项。
    pub(in crate::explorer) fn classic_menu_filter(
        &self,
        surface: cabin_core::menu::MenuSurface,
    ) -> cabin_core::menu::ClassicMenuFilter {
        cabin_core::menu::ClassicMenuFilter::from_settings(&self.core.settings, surface)
    }

    /// 在光标处打开弹层菜单（右键 / 键盘唤起的入口共用）。
    pub(in crate::explorer) fn open_context_menu_here(&mut self, rows: Vec<MenuRow>) {
        let at = cursor_client_dip(self.hwnd).unwrap_or((0.0, 0.0));
        self.open_menu_at(at, rows);
    }

    /// 打开一份弹层菜单。`rows` 为空时什么都不做（菜单里一项没有等于没反应）。
    pub(in crate::explorer) fn open_menu_at(&mut self, anchor: (f64, f64), rows: Vec<MenuRow>) {
        if rows.is_empty() {
            return;
        }
        self.menu = Some(OpenMenu::new(anchor, rows));
    }

    /// 命令栏下拉按各自按钮横向定位，面板上沿统一贴着命令栏底边。
    fn command_dropdown_y(&self) -> f64 {
        let tokens = self.theme.tokens;
        self.visible_title_bar_height() + tokens.toolbar_height
            + self.command_area_height() + tokens.menu_anchor_margin / 2.0
    }

    /// 回收站的短菜单在「…」右边缘下方展开，键盘操作时也不跟随鼠标跑到别处。
    pub(in crate::explorer) fn open_command_more(&mut self) {
        let rows = self.command_bar_menu_rows();
        if !self.core.is_recycle_bin() || self.command_area_collapsed {
            self.open_dropdown(rows);
            return;
        }
        let x = self.command_bar_layout().more_right;
        let mut menu = OpenMenu::new((x, self.command_dropdown_y()), rows);
        menu.placement = MenuPlacement::RecycleMore;
        self.menu = Some(menu);
    }

    /// 从键盘或窄窗口的「…」打开，也要对齐实际承载入口的按钮。
    pub(in crate::explorer) fn open_home_view_menu(&mut self) {
        let x = self.command_bar_layout().home_view_center(&self.theme.tokens);
        let rows = Self::home_view_rows(self.core.view_mode(), &self.core.settings, self.preview.visible);
        let mut menu = OpenMenu::new((x, self.command_dropdown_y()), rows);
        menu.placement = MenuPlacement::HomeView;
        self.menu = Some(menu);
    }

    /// 命令栏下拉：贴着命令栏底边弹。
    ///
    /// 按钮是 `Button`，`on_click` 里拿不到指针坐标；用光标位置取横坐标，纵坐标按布局算
    /// （标题栏 + 地址栏 + 命令栏），这样菜单永远在按钮下方，而不是盖住按钮本身。
    pub(in crate::explorer) fn open_dropdown(&mut self, rows: Vec<MenuRow>) {
        if rows.is_empty() {
            return;
        }
        let x = cursor_client_dip(self.hwnd).map_or(self.theme.tokens.icon_gap, |(x, _)| x);
        let mut menu = OpenMenu::new((x, self.command_dropdown_y()), rows);
        menu.placement = MenuPlacement::Dropdown;
        self.menu = Some(menu);
    }

    /// 路径段下拉的「就地」版本：清单已经在内存里（「此电脑」的命名空间项），
    /// 不必再起一次后台枚举，也不能沿用 `open_dropdown` 的「贴命令栏」定位。
    pub(in crate::explorer) fn open_crumb_dropdown(&mut self, anchor: (f64, f64), rows: Vec<MenuRow>) {
        if rows.is_empty() {
            return;
        }
        let mut menu = OpenMenu::new(anchor, rows);
        menu.placement = MenuPlacement::Dropdown;
        self.menu = Some(menu);
    }

    /// 重读系统 SendTo 目录。
    ///
    /// 打开条目菜单前调一次：SendTo 是用户可自由增删的文件夹，缓存到进程结束会漏掉
    /// 刚放进去的项；读一个只有十几个文件的目录可以忽略成本。
    pub(in crate::explorer) fn refresh_send_to(&mut self) {
        self.send_to = cabin_shell_win::send_to_entries();
    }

    /// 为当前「发送到」候选排一次后台取图。取到的 PNG 按路径缓存；同一路径只试一次。
    ///
    /// SendTo 里多是快捷方式（蓝牙、邮件、压缩文件夹…），原生菜单每项带自己的图标。
    /// 图标来自 Shell 的快捷方式解析，必须在后台线程上问，菜单先弹、结果回来再贴图。
    pub(in crate::explorer) fn load_send_to_icons(&mut self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        let missing: Vec<PathBuf> = self
            .send_to
            .iter()
            .map(|entry| entry.path.clone())
            .filter(|path| {
                !self.send_to_icons.contains_key(path) && !self.send_to_icons_tried.contains(path)
            })
            .collect();
        if missing.is_empty() {
            return;
        }
        self.send_to_icons_tried.extend(missing.iter().cloned());
        let targets = missing;
        context.spawn_background(move |task| {
            let mut icons = HashMap::new();
            for path in targets {
                if task.is_cancelled() {
                    break;
                }
                let id = EntryId::from_path(Arc::from(path.as_path()));
                if let Ok(bitmap) = host.icon_for(&id, NAV_ICON_PX) {
                    icons.insert(path, CachedIcon::new(bitmap).png);
                }
            }
            Msg::SendToIcons(icons)
        });
    }

    /// 「发送到」子菜单的行，按已取回的图标贴图（未取到的行保持无图）。
    pub(in crate::explorer) fn send_to_menu_rows(&self) -> Vec<MenuRow> {
        let drives = self.send_to_drive_labels();
        let mut rows = send_to_rows(&self.send_to, &drives, self.send_to_excluded_drives());
        for row in &mut rows {
            let MenuRow::Item(item) = row else { continue };
            let Some(MenuCommand::SendTo(index)) = item.command else { continue };
            let Some(png) = self
                .send_to
                .get(index)
                .and_then(|entry| self.send_to_icons.get(&entry.path))
            else {
                continue;
            };
            item.image = Some(crate::menu::MenuImage::new(png.clone()));
        }
        rows
    }

    /// 图标回来时如果当前弹着条目菜单，就地替换「发送到」子菜单的行，不重建整张菜单。
    pub(in crate::explorer) fn patch_send_to_icons(&mut self) {
        let rows = self.send_to_menu_rows();
        let Some(menu) = &mut self.menu else {
            return;
        };
        for row in &mut menu.rows {
            if let MenuRow::Item(item) = row {
                if item.menu_id == Some(MenuItemId::SendTo) {
                    item.children = rows;
                    return;
                }
            }
        }
    }

    /// 「在新标签页 / 新窗口中打开」两行。只对单选文件夹出现；文件与多选时不画。
    ///
    /// 纯数据，便于单测钉住「文件夹才出现」；执行仍落在 `open_tab_at` /
    /// `open_new_window_at` 上，与导航窗格、此电脑页共用同一套开窗逻辑。
    pub(in crate::explorer) fn open_in_rows(folder: bool) -> Vec<MenuRow> {
        if !folder {
            return Vec::new();
        }
        vec![
            MenuRow::item("在新标签页中打开", MenuCommand::OpenInNewTab)
                .menu_id(MenuItemId::OpenInNewTab),
            MenuRow::item("在新窗口中打开", MenuCommand::OpenInNewWindow)
                .menu_id(MenuItemId::OpenInNewWindow),
        ]
    }

    /// 单选且是**本地文件夹**时返回路径。「固定 / 在终端中打开」只对目录出现。
    pub(in crate::explorer) fn single_folder_path(&self) -> Option<PathBuf> {
        let entry = self.core.single_selected()?;
        if !entry.is_dir {
            return None;
        }
        entry.id.as_path().map(Path::to_path_buf)
    }

    /// 「发送到」的目标需要一组完整的文件系统路径。
    pub(in crate::explorer) fn selection_all_local(&self) -> bool {
        let ids = self.core.selected_ids();
        !ids.is_empty() && ids.iter().all(|id| id.as_path().is_some())
    }

    /// 「固定到快速访问」：作用于选中的文件夹，不是当前目录。
    pub(in crate::explorer) fn pin_selected(&mut self, context: &ComponentContext<Self>) {
        let Some(path) = self.single_folder_path() else {
            self.notice = Some(tr("只能把文件夹固定到快速访问").to_string());
            return;
        };
        self.toggle_pin_at(path, context);
    }

    /// 「发送到」子菜单的第 `index` 项：把选区交给所选系统目标。
    pub(in crate::explorer) fn send_to_selected(
        &mut self,
        index: usize,
        context: &ComponentContext<Self>,
    ) {
        self.send_to_items(index, self.core.selected_ids(), context);
    }

    /// 「发送到」指定项；内容页选区与导航窗格文件夹共用这条执行路径。
    pub(in crate::explorer) fn send_to_items(
        &mut self,
        index: usize,
        items: Vec<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        let Some(target) = self.send_to.get(index).map(|entry| entry.path.clone()) else {
            return;
        };
        if items.is_empty() || items.iter().any(|id| id.as_path().is_none()) {
            self.notice = Some(tr("发送到需要选中有文件系统路径的项目").to_string());
            return;
        }
        let native = cabin_shell_win::uses_shell_drop(&target);
        let host = self.shell.clone();
        context.spawn_background(move |_| Msg::OpDone {
            refresh: false,
            clear_clipboard: false,
            error: if native {
                host.ok_or(PortError::Io(tr("Shell 线程不可用").to_string()))
                    .and_then(|host| host.send_to_drop(target, items))
            } else {
                let paths: Vec<_> = items.iter().filter_map(|id| id.as_path().map(Path::to_path_buf)).collect();
                cabin_shell_win::invoke_send_to(&target, &paths)
            }
            .err()
            .map(|error| tr_args("发送到失败：{error}", &[("error", &error.to_string())])),
            undo: None,
        });
    }

    /// 「发送到 ▸」末尾的驱动器文案（固定盘 + 可移动盘）。
    ///
    /// 网络盘 / 光驱 / RAM 盘不列：断线的 SMB 复制会长时间卡住，光驱只读必然写失败，
    /// 原生 SendTo 也常把这些藏起来。判据是 `DriveInfo::can_send_to`，与全盘搜索的
    /// `is_search_scope` 分开（后者允许有盘片的光驱）。顺序与 `send_to_drive` 的过滤
    /// 完全一致，下标才能对上。
    pub(in crate::explorer) fn send_to_drive_labels(&self) -> Vec<String> {
        self.drives
            .iter()
            .filter(|drive| drive.can_send_to() && !self.cloud_hidden(drive.cloud))
            .map(|drive| drive.display_name())
            .collect()
    }

    /// 被「发送到」排除的盘符数（网络盘 / 光驱 / RAM 盘），菜单末尾据此给一行说明。
    ///
    /// 只数被排除的，不数云存储设置隐藏的：那是用户自己关掉的，不需要解释。
    pub(in crate::explorer) fn send_to_excluded_drives(&self) -> usize {
        self.drives
            .iter()
            .filter(|drive| !drive.can_send_to() && !self.cloud_hidden(drive.cloud))
            .count()
    }

    /// 「发送到 → 驱动器」：复制到盘根。
    ///
    /// 走与「复制到」同一条链路（同名预检 + 可撤销），不调 SendTo 快捷方式——
    /// 驱动器项在原生里就是"复制到那个盘"。
    pub(in crate::explorer) fn send_to_drive(
        &mut self,
        index: usize,
        context: &ComponentContext<Self>,
    ) {
        self.send_to_drive_items(index, self.core.selected_ids(), context);
    }

    pub(in crate::explorer) fn send_to_drive_items(
        &mut self,
        index: usize,
        items: Vec<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        let Some(path) = self
            .drives
            .iter()
            .filter(|drive| drive.can_send_to() && !self.cloud_hidden(drive.cloud))
            .nth(index)
            .map(|drive| drive.path.clone())
        else {
            return;
        };
        if items.is_empty() {
            self.notice = Some(tr("先选择要发送的项目").to_string());
            return;
        }
        self.run_transfer(ClipMode::Copy, items, path, context);
    }

    /// 「在终端中打开」选中的文件夹（背景菜单那一项打开的是当前目录）。
    pub(in crate::explorer) fn open_terminal_selected(&mut self, context: &ComponentContext<Self>) {
        let Some(path) = self.single_folder_path() else {
            return;
        };
        self.open_terminal_for(path, context);
    }

    /// 「在终端中打开」指定目录（导航窗格行 & 内容页选区共用）。
    pub(in crate::explorer) fn open_terminal_for(
        &mut self,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        context.spawn_background(move |_| Msg::OpDone {
            refresh: false,
            clear_clipboard: false,
            error: cabin_shell_win::open_in_terminal(&path)
                .err()
                .map(|error| tr_args("打开终端失败：{error}", &[("error", &error.to_string())])),
            undo: None,
        });
    }
}

impl ExplorerView {
    /// 按 `new_item_types` 的下标建一项（Win32 菜单与自绘菜单共用这条路径）。
    pub(in crate::explorer) fn create_new_item(&mut self, index: usize, context: &ComponentContext<Self>) {
        let Some(parent) = self.core.active_location().map(|id| (*id).clone()) else {
            return;
        };
        self.create_new_item_in(parent, index, context);
    }

    /// 在指定目录里新建一项（导航窗格驱动器行的「新建」复用同一条落盘通路）。
    pub(in crate::explorer) fn create_new_item_in(
        &mut self,
        parent: EntryId,
        index: usize,
        context: &ComponentContext<Self>,
    ) {
        let Some(kind) = self.new_item_types.get(index).cloned() else {
            return;
        };
        if matches!(kind.kind, NewItemKind::Shortcut) {
            self.new_shortcut();
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法新建").to_string());
            return;
        };

        // 重名时按「(2) (3)…」编号：与 Explorer 的「新建文本文档 (2).txt」一致。
        let base = kind.base_name();
        let (stem, ext) = naming::split_extension(&base);
        let same_folder = self.core.active_location().as_deref() == Some(&parent);
        let parent_path = parent.as_path().map(Path::to_path_buf);
        let name = naming::unique_new_name(stem, ext, |candidate| {
            if same_folder {
                self.core.has_name(candidate)
            } else {
                parent_path.as_ref().is_some_and(|dir| dir.join(candidate).exists())
            }
        });
        // 新建文件夹可撤销（原生 `Ctrl+Z` 同款）；新建文件重放的字节不一定原样，不记。
        let undo = if matches!(&kind.kind, NewItemKind::Folder) {
            parent.as_path().map(|dir| UndoAction::CreateFolder {
                parent: dir.to_path_buf(),
                name: name.clone(),
            })
        } else {
            None
        };
        let op = match kind.kind {
            NewItemKind::Folder => FileOp::NewFolder {
                parent,
                name: name.clone(),
            },
            NewItemKind::File(contents) => FileOp::NewFile {
                parent,
                name: name.clone(),
                contents,
            },
            NewItemKind::Shortcut => return,
        };
        self.pending_notice = Some(tr_args("已新建{item}", &[("item", &kind.label)]));
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let error = host
                .operate_with_owner(owner, op)
                .err()
                .map(|error| file_operation_notice("新建", &error));
            Msg::OpDone {
                refresh: true,
                clear_clipboard: false,
                error,
                undo,
            }
        });
    }
}


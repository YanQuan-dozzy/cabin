use super::*;

impl ExplorerView {
    /// 地址栏历史只取本标签，跨窗口的最近目录仍由「最近访问」菜单提供。
    pub(in crate::explorer) fn show_address_history(&mut self, context: &ComponentContext<Self>) {
        const LIMIT: usize = 12;
        let mut items = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        {
            // 这个借用要在 `navigate` 之前结束：先把路径拷成 `String` 收齐。
            let visited = self
                .core
                .tabs
                .active()
                .map(|tab| tab.history.visited(LIMIT))
                .unwrap_or_default();
            for location in visited {
                let text = match location {
                    EntryId::Home => self.home_label().to_string(),
                    EntryId::ThisPc => tr("此电脑").to_string(),
                    EntryId::Gallery => tr("图库").to_string(),
                    EntryId::RecycleBin => tr("回收站").to_string(),
                    EntryId::Network => tr("网络").to_string(),
                    EntryId::Path(path) => path.to_string_lossy().into_owned(),
                    _ => continue,
                };
                let key = text.to_lowercase();
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                items.push((text, location.clone()));
            }
        }
        if items.is_empty() {
            return;
        }
        let labels: Vec<_> = items.iter().map(|(text, _)| text.clone()).collect();
        if self.uses_overlay_menus() {
            let targets = items.clone();
            let rows = Self::recent_menu_rows(&labels, false, move |index| {
                MenuCommand::AddressHistoryOpen(targets[index].1.clone())
            });
            self.open_context_menu_here(rows);
            return;
        }
        match cabin_shell_win::recent_menu(self.hwnd, &labels, false) {
            Ok(Some(cabin_shell_win::RecentChoice::Open(index))) => {
                if let Some((_, location)) = items.get(index) {
                    self.open_location(location.clone(), context);
                }
            }
            // 没让菜单画「清除历史记录」，回传 Clear 说明实现变了；当没点处理，
            // 免得"清空全局历史"这种副作用从地址栏漏进去。
            Ok(Some(cabin_shell_win::RecentChoice::Clear)) | Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开位置历史失败：{error}", &[("error", &error.to_string())])),
        }
    }

    /// 后退 / 前进按钮右键：列出本标签那个方向去过的位置，选中后跨步跳转。
    ///
    /// 原生两种观感都是这个入口。Win11 用自绘弹层（与条目菜单同一套圆角浮层），
    /// Win10 走系统菜单；两边的行文案与顺序完全一致，避免两份语义。
    pub(in crate::explorer) fn show_history_menu(
        &mut self,
        forward: bool,
        at: (f64, f64),
        context: &ComponentContext<Self>,
    ) {
        const LIMIT: usize = 16;
        let Some(tab) = self.core.tabs.active() else {
            return;
        };
        // 弹层不是模态的：把标签记进命令，菜单开着时切了标签也不会跳到别人的历史。
        let tab_id = tab.id.clone();
        let entries: Vec<(String, IconRef)> = if forward {
            tab.history.forward_entries(LIMIT)
        } else {
            tab.history.back_entries(LIMIT)
        }
        .into_iter()
        .map(|entry| {
            (
                crate::explorer::menu_overlay::history_label(entry, self.home_label()),
                match entry.location {
                    _ if entry.search.is_some() => IconRef::Search,
                    EntryId::Home => IconRef::Home,
                    EntryId::Gallery => IconRef::Gallery,
                    _ => IconRef::Folder,
                },
            )
        })
        .collect();
        if entries.is_empty() {
            return;
        }
        if !self.uses_overlay_menus() {
            let labels: Vec<String> = entries.iter().map(|(label, _)| label.clone()).collect();
            match cabin_shell_win::recent_menu(self.hwnd, &labels, false) {
                Ok(Some(cabin_shell_win::RecentChoice::Open(index))) => {
                    self.jump_history(forward, index, context);
                }
                // 没让菜单画「清除历史记录」，回传 Clear 说明实现变了；当没点处理。
                Ok(Some(cabin_shell_win::RecentChoice::Clear)) | Ok(None) => {}
                Err(error) => self.notice = Some(tr_args("打开位置历史失败：{error}", &[("error", &error.to_string())])),
            }
            return;
        }
        let rows: Vec<MenuRow> = entries
            .into_iter()
            .enumerate()
            .map(|(steps, (label, icon))| {
                MenuRow::item(label, MenuCommand::HistoryJump { tab: tab_id.clone(), forward, steps })
                    .glyph(self.theme.glyph(icon))
            })
            .collect();
        self.open_menu_at(at, rows);
    }

    pub(in crate::explorer) fn show_sort_menu(&mut self, context: &ComponentContext<Self>) {
        // Win11：命令栏下拉用自绘弹层（圆角浮层 + 圆点标记），不再走 Win32 菜单。
        if self.uses_overlay_menus() {
            self.open_dropdown(self.sort_menu_rows());
            return;
        }
        let sort = self.core.sort_spec();
        let order = self.core.settings.folder_order;
        // 回收站的原生排序菜单没有修改日期 / 创建日期，只有名称 / 原位置 / 删除日期 / 类型 / 大小。
        match sort_menu(
            self.hwnd,
            self.core.folder_kind(),
            sort.key,
            sort.direction,
            order,
        ) {
            // 排列方式与 Win11 下拉、QAT 三枚按钮共用一条消息，落盘 / 重排都在那边做。
            Ok(Some(SortMenuChoice::Order(order))) => self.update(Msg::SetFolderOrder(order), context),
            Ok(Some(SortMenuChoice::ByKey(key))) => {
                self.core.toggle_sort(key);
                // 换列时 `toggle_sort` 会给出该列的默认方向；这里还要让「递增 / 递减」
                // 的选择结果与列头一致地落盘。
                self.remember_folder_view();
                self.persist_settings();
                self.bump_rows();
                self.schedule_property_scan(context);
            }
            Ok(Some(SortMenuChoice::ToggleDirection)) => {
                let mut spec = self.core.sort_spec();
                spec.direction = match spec.direction {
                    SortDirection::Ascending => SortDirection::Descending,
                    SortDirection::Descending => SortDirection::Ascending,
                };
                self.core.set_sort(spec);
                self.remember_folder_view();
                self.persist_settings();
                self.bump_rows();
            }
            Ok(Some(SortMenuChoice::ChooseColumns)) => self.show_column_chooser(context),
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开排序菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }
    /// 统一由分组命令保存视图并按需启动后台属性读取。
    pub(in crate::explorer) fn show_group_menu(&mut self, context: &ComponentContext<Self>) {
        if self.is_gallery() {
            self.notice = Some(tr("图库固定按拍摄月份分组").to_string());
            return;
        }
        if self.uses_overlay_menus() {
            self.open_dropdown(self.group_menu_rows());
            return;
        }
        match group_menu(self.hwnd, self.core.folder_kind(), self.core.group_by()) {
            Ok(Some(GroupMenuChoice::Ungroup)) => self.run_menu_command(MenuCommand::Group(None), context),
            Ok(Some(GroupMenuChoice::ByKey(key))) => self.run_menu_command(MenuCommand::Group(Some(key)), context),
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开「分组依据」菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }
}

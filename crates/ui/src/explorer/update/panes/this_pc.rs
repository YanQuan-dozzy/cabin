use super::*;

impl ExplorerView {
    /// 展开一个导航目录（点击箭头与拖动悬停共用）。已展开时什么都不做。
    pub(in crate::explorer) fn expand_nav_node(
        &mut self,
        key: String,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        if self.nav_expanded.contains(&key) {
            return;
        }
        self.nav_expanded.insert(key.clone());
        self.load_nav_children(key, path, context);
    }

    pub(in crate::explorer) fn select_this_pc_tile(&mut self, location: &EntryId) {
        if self.this_pc_selected.as_ref() != Some(location) {
            self.this_pc_last_press = None;
            self.this_pc_selected = Some(location.clone());
            self.bump_rows();
        }
    }

    pub(in crate::explorer) fn clear_this_pc_selection(&mut self) {
        self.this_pc_last_press = None;
        if self.this_pc_selected.take().is_some() {
            self.bump_rows();
        }
    }

    /// 复用格子和背景的系统菜单，供文件区和窗口级菜单键调用。
    pub(in crate::explorer) fn open_this_pc_keyboard_menu(
        &mut self,
        location: Option<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        if !self.is_this_pc() || self.core.is_searching() {
            return;
        }
        if let Some(location) = location {
            self.queue_this_pc_menu(location, context);
        } else {
            self.clear_this_pc_selection();
            self.queue_this_pc_background_menu(context);
        }
    }

    pub(in crate::explorer) fn queue_this_pc_menu(&mut self, location: EntryId, context: &ComponentContext<Self>) {
        if !self.this_pc_item_present(&location) {
            return;
        }
        let Some(tab) = self.core.tabs.active().map(|tab| tab.id.clone()) else {
            return;
        };
        self.select_this_pc_tile(&location);
        if self.uses_overlay_menus() {
            if self.theme.family().is_win11() && self.this_pc_drive_for(&location).is_some() {
                self.open_this_pc_drive_menu(location, context);
                return;
            }
            let rows = self.this_pc_tile_menu_rows(&location);
            self.open_context_menu_here(rows);
            return;
        }
        let has_path = location.as_path().is_some();
        let pinned = location.as_path().is_some_and(|path| self.pinned.contains(path));
        // 等格子选中态提交后再显示模态菜单，让 Reactor 可以处理菜单期间收到的事件。
        if !context.run_window(move |handle| Msg::ThisPcMenuDone {
            tab,
            location,
            result: cabin_shell_win::this_pc_menu(handle.as_raw() as isize, pinned, has_path),
        }) {
            self.notice = Some(tr("无法打开右键菜单").to_string());
        }
    }

    pub(in crate::explorer) fn queue_this_pc_background_menu(&mut self, context: &ComponentContext<Self>) {
        if !self.is_this_pc() || self.core.is_searching() {
            return;
        }
        if self.uses_overlay_menus() {
            if self.theme.family().is_win11() {
                self.open_this_pc_background_menu();
            } else {
                self.open_context_menu_here(self.this_pc_background_menu_rows());
            }
            return;
        }
        self.queue_classic_this_pc_background_menu(context);
    }

    pub(in crate::explorer) fn queue_classic_this_pc_background_menu(&mut self, context: &ComponentContext<Self>) {
        let Some(tab) = self.core.tabs.active_id() else { return };
        if !context.run_window(move |handle| Msg::ThisPcBackgroundMenuDone {
            tab,
            result: cabin_shell_win::this_pc_background_menu(handle.as_raw() as isize),
        }) {
            self.notice = Some(tr("无法打开右键菜单").to_string());
        }
    }

    pub(in crate::explorer) fn apply_this_pc_menu(
        &mut self,
        location: EntryId,
        result: PortResult<Option<cabin_shell_win::ThisPcChoice>>,
        context: &ComponentContext<Self>,
    ) {
        use cabin_shell_win::ThisPcChoice;

        if !self.this_pc_item_present(&location) {
            return;
        }
        match result {
            Err(error) => self.notice = Some(tr_args("打开菜单失败：{error}", &[("error", &error.to_string())])),
            Ok(None) => {}
            Ok(Some(ThisPcChoice::Open)) => self.open_location(location, context),
            Ok(Some(ThisPcChoice::NewWindow)) => {
                self.open_new_window_at(location.as_path().map(Path::to_path_buf), context);
            }
            Ok(Some(ThisPcChoice::TogglePin)) => {
                let Some(path) = location.as_path() else { return };
                let pinned = self.pinned.toggle(path.to_path_buf());
                self.notice = Some(if pinned {
                    tr("已固定到快速访问").to_string()
                } else {
                    tr("已从快速访问取消固定").to_string()
                });
                save_pinned_folders(&self.pinned);
            }
            Ok(Some(ThisPcChoice::MoreOptions)) => {
                let Some(tab) = self.core.tabs.active_id() else { return };
                // 格子选择独立于列表选择，不能套用会读取 core.selected_ids() 的条目菜单。
                let filter = self.classic_menu_filter(cabin_core::menu::MenuSurface::Item);
                self.queue_context_menu(context, move |owner, position| {
                    let outcome = cabin_shell_win::context_menu(
                        std::slice::from_ref(&location), owner, position, false, &filter,
                    );
                    Msg::ThisPcClassicDone { tab, location, outcome }
                });
            }
            Ok(Some(ThisPcChoice::Properties)) => {
                self.select_this_pc_tile(&location);
                self.begin_properties(context);
            }
        }
    }
}

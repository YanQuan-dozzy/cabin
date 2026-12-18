use super::*;

impl ExplorerView {
    /// 键盘唤起的上下文菜单（`Shift+F10` / 菜单键）。
    ///
    /// 原生把菜单贴在选中项右下角；行矩形没有回传通路，按光标位置弹——与命令栏下拉
    /// 同一条取点方式（`cursor_client_dip` 的注释也把键盘触发归到这条路）。
    pub(in crate::explorer) fn keyboard_menu(&mut self, context: &ComponentContext<Self>) {
        if self.is_this_pc() && !self.core.is_searching() {
            self.open_this_pc_keyboard_menu(self.selected_this_pc_location(), context);
            return;
        }
        match keyboard_menu_target(self.core.selection.is_empty()) {
            KeyboardMenuTarget::Item => {
                if self.uses_overlay_menus() {
                    let at = cursor_client_dip(self.hwnd).unwrap_or((0.0, 0.0));
                    self.prepare_item_menu(context);
                    let target = ShellMenuTarget::Items(self.core.selected_ids());
                    let generation = self.begin_overlay_menu(Some(target), context);
                    let rows = self.item_menu_rows();
                    self.open_overlay_menu(at, rows, generation);
                    return;
                }
                self.queue_classic_item_menu(false, context);
            }
            KeyboardMenuTarget::Background => self.queue_background_menu(context, None),
        }
    }
    /// Win10 功能区的下拉（导航窗格 / 删除 / 重命名 / 更多）。
    ///
    /// 自绘弹层在 `uses_overlay_menus` 时使用（两种观感都可用）；菜单样式选 Win10 时
    /// 交给系统 Win32 弹出菜单，保持和原生 Explorer 一样的方角 / 系统高亮 / 勾选样式。
    pub(in crate::explorer) fn show_ribbon_dropdown(&mut self, rows: Vec<MenuRow>, context: &ComponentContext<Self>) {
        if self.uses_overlay_menus() {
            self.open_dropdown(rows);
            return;
        }
        let entries = Self::classic_menu_entries(&rows);
        match cabin_shell_win::popup_menu(self.hwnd, &entries) {
            Ok(Some(index)) => {
                if let Some(MenuRow::Item(item)) = rows.get(index) {
                    if let Some(command) = item.command.clone() {
                        self.run_menu_command(command, context);
                    }
                }
            }
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args(
                "打开菜单失败：{error}",
                &[("error", &error.to_string())],
            )),
        }
    }

    pub(in crate::explorer) fn show_ribbon_context(&mut self, command: Option<QatCommand>, on_toolbar: bool) {
        let target = match command {
            Some(_) if on_toolbar => RibbonMenuTarget::QuickAccessButton,
            Some(command) => RibbonMenuTarget::Command {
                pinned: self.core.settings.qat.contains(&command),
            },
            None => RibbonMenuTarget::Background,
        };
        match ribbon_context_menu(
            self.hwnd,
            target,
            self.core.settings.qat_below_ribbon,
            self.command_area_collapsed,
        ) {
            Ok(Some(RibbonMenuChoice::AddOrRemove)) => {
                if let Some(command) = command {
                    self.set_qat_command(command, !on_toolbar);
                }
            }
            Ok(Some(RibbonMenuChoice::TogglePosition)) => self.toggle_qat_position(),
            Ok(Some(RibbonMenuChoice::ToggleCollapsed)) => {
                self.set_command_area_collapsed(!self.command_area_collapsed);
            }
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开功能区右键菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }

    pub(in crate::explorer) fn show_qat_menu(&mut self) {
        let entries: Vec<(String, bool)> = QatCommand::CUSTOMIZE
            .iter()
            .map(|&command| {
                (
                    self.qat_item(command).label.to_string(),
                    self.core.settings.qat.contains(&command),
                )
            })
            .collect();
        match qat_menu(
            self.hwnd,
            &entries,
            self.core.settings.qat_below_ribbon,
            self.command_area_collapsed,
        ) {
            Ok(Some(QatMenuChoice::ToggleCommand(index))) => {
                if let Some(&command) = QatCommand::CUSTOMIZE.get(index) {
                    self.set_qat_command(command, !self.core.settings.qat.contains(&command));
                }
            }
            Ok(Some(QatMenuChoice::TogglePosition)) => self.toggle_qat_position(),
            Ok(Some(QatMenuChoice::ToggleCollapsed)) => {
                self.set_command_area_collapsed(!self.command_area_collapsed);
            }
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开快速访问工具栏菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }

    pub(in crate::explorer) fn set_qat_command(&mut self, command: QatCommand, pin: bool) {
        let qat = &mut self.core.settings.qat;
        if qat.contains(&command) == pin {
            return;
        }
        if pin {
            qat.push(command);
        } else {
            qat.retain(|&item| item != command);
        }
        self.persist_settings();
        // 按钮数变了：标题栏上留给工具栏的点击范围也要更新。
        self.sync_qat_hit_area();
    }

    pub(in crate::explorer) fn toggle_qat_position(&mut self) {
        self.core.settings.qat_below_ribbon = !self.core.settings.qat_below_ribbon;
        self.persist_settings();
        self.sync_qat_hit_area();
        self.recompute_viewport_rows();
    }
    /// 「历史记录」：最近访问过的文件夹，最新的在前。
    ///
    /// 与其它菜单一样在 UI 线程上以主窗口为 owner 弹出；选中后走普通导航，
    /// 会写历史并刷新会话，行为与从导航窗格点进去完全一致。
    pub(in crate::explorer) fn show_recent_menu(&mut self, context: &ComponentContext<Self>) {
        let items: Vec<String> = self.core.settings.recent.list().to_vec();
        if self.uses_overlay_menus() {
            let labels = items.clone();
            let rows = Self::recent_menu_rows(&items, true, move |index| {
                MenuCommand::RecentOpen(PathBuf::from(&labels[index]))
            });
            self.open_context_menu_here(rows);
            return;
        }
        match cabin_shell_win::recent_menu(self.hwnd, &items, true) {
            Ok(Some(cabin_shell_win::RecentChoice::Open(index))) => {
                if let Some(path) = items.get(index) {
                    self.navigate(PathBuf::from(path), context);
                }
            }
            Ok(Some(cabin_shell_win::RecentChoice::Clear)) => {
                if self.core.settings.recent.clear() {
                    self.persist_settings();
                }
                if let Some(host) = &self.shell {
                    let _ = host.clear_jump_folders();
                }
                self.notice = Some(tr("已清除历史记录").to_string());
            }
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开历史记录失败：{error}", &[("error", &error.to_string())])),
        }
    }
}

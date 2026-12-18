use super::*;

impl ExplorerView {
    /// 「移动到 / 复制到」的小三角：常用位置 + 选择位置…。
    ///
    /// 与直接点按钮（走文件夹选择器）分开：原生就是"点主体=选择器、点小三角=菜单"。
    pub(in crate::explorer) fn show_transfer_menu(&mut self, mode: ClipMode, context: &ComponentContext<Self>) {
        if self.core.selection.is_empty() {
            self.notice = Some(tr("先选择要移动 / 复制的项目").to_string());
            return;
        }
        if self.uses_overlay_menus() {
            let rows = self.transfer_menu_rows(mode);
            self.open_context_menu_here(rows);
            return;
        }
        let places: Vec<(String, PathBuf)> = self
            .this_pc_places
            .iter()
            .filter(|place| place.kind == ThisPcKind::Folder)
            .filter_map(|place| {
                let path = place.location.as_path().filter(|path| path.is_dir())?;
                Some((place.name.clone(), path.to_path_buf()))
            })
            .collect();
        match folder_menu(self.hwnd, &places) {
            Ok(Some(TransferTarget::Folder(path))) => {
                let items = self.core.selected_ids();
                self.run_transfer(mode, items, path, context);
            }
            Ok(Some(TransferTarget::Pick)) => self.pick_transfer_target(mode, context),
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开位置菜单失败：{error}", &[("error", &error.to_string())])),
        }
    }
    /// 执行「文件」Backstage 菜单命令。菜单选完即收起（与原生一致）。
    pub(in crate::explorer) fn run_backstage_command(&mut self, command: BackstageCommand, context: &ComponentContext<Self>) {
        self.backstage = false;
        self.backstage_hover = None;
        match command {
            BackstageCommand::OpenNewWindow => self.open_new_window(context),
            // 外部程序都放后台线程：`ShellExecuteW` 可能等 DDE / 对端响应，
            // 在 UI 线程上调用会让窗口卡住（与 `open.rs` 的注释同因）。
            BackstageCommand::OpenTerminal => {
                let dir = self.current_path();
                context.spawn_background(move |_| {
                    Msg::BackstageResult(open_terminal(dir.as_deref()).map_err(|error| error.to_string()))
                });
            }
            BackstageCommand::FolderOptions => {
                context.spawn_background(move |_| {
                    Msg::BackstageResult(open_folder_options().map_err(|error| error.to_string()))
                });
            }
            BackstageCommand::Help => {
                context.spawn_background(move |_| {
                    Msg::BackstageResult(open_windows_help().map_err(|error| error.to_string()))
                });
            }
            BackstageCommand::WindowsVersion => {
                context.spawn_background(move |_| {
                    Msg::BackstageResult(open_windows_version().map_err(|error| error.to_string()))
                });
            }
            BackstageCommand::Workspaces => {
                self.update_workspaces(Msg::OpenWorkspaces, context);
            }
            BackstageCommand::Activity => {
                self.update_workspaces(Msg::OpenActivity, context);
            }
            BackstageCommand::Close => {
                let _ = context.close_window();
            }
        }
    }
}

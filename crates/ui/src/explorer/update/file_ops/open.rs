use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn open(&mut self, index: usize, context: &ComponentContext<Self>) {
        let Some(entry) = self.core.entry(index) else {
            return;
        };
        let id = entry.navigation_target();
        if entry.is_dir {
            let name = entry.name.to_string();
            if let Some(path) = id.as_path() {
                let path = path.to_path_buf();
                self.navigate(path, context);
            } else {
                // 压缩包内 / MTP 的目录：按 `EntryId` 重新枚举，标题先用条目名。
                self.load_virtual(id, Some(name), true, context);
            }
            return;
        }

        self.open_file_target(id, context);
    }

    /// 打开一个本地文件路径（主页「最近使用的文件」）。
    ///
    /// 路径可能已经不存在（在别的程序里删掉了）：`ShellExecuteW` 会失败，
    /// 状态栏报错，并把这一条从列表里摘掉——死项留着没有任何意义。
    pub(in crate::explorer) fn open_path(
        &mut self,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        let id = EntryId::from_path(Arc::from(path.as_path()));
        self.open_file_target(id, context);
    }

    /// 在默认程序打开文件并记录最近使用历史。
    pub(in crate::explorer) fn spawn_open(&mut self, id: EntryId, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法打开文件").to_string());
            return;
        };
        let path = id.as_path().map(Path::to_path_buf);
        let check_recent = path.as_deref().is_some_and(|path| self.is_visible_recent_file(path));
        let recent_at = (path.is_some() && cabin_shell_win::explorer_shows_recent_files())
            .then(std::time::SystemTime::now);
        context.spawn_background(move |_| {
            let error = host
                .open(&id)
                .err()
                .map(|error| tr_args("打开失败：{error}", &[("error", &error.to_string())]));
            let missing = error.is_some()
                && check_recent
                && path.as_deref().is_some_and(|path| {
                    // 离线卷和暂时无法访问的目录也可能返回找不到路径，保留原有记录。
                    path.try_exists().is_ok_and(|exists| !exists)
                        && path.parent().is_some_and(|parent| parent.try_exists().is_ok_and(|exists| exists))
                });
            Msg::FileOpened { path, error, recent_at, missing }
        });
    }

    /// 打开成功：记进「最近使用的文件」（只记本地路径）。
    pub(in crate::explorer) fn handle_file_opened(
        &mut self,
        path: Option<PathBuf>,
        error: Option<String>,
        recent_at: Option<std::time::SystemTime>,
        missing: bool,
        context: &ComponentContext<Self>,
    ) {
        if let Some(error) = error {
            self.notice = Some(error);
            // 后台已确认缺失才清理。关联或权限故障仍保留这个入口。
            if let Some(path) = path.as_deref().filter(|_| missing) {
                self.remove_recent_file(path, context);
            }
            return;
        }
        if let (Some(path), Some(used)) = (path.as_deref(), recent_at) {
            self.record_recent_file(path, used, context);
        }
    }

    // —— 文件操作 ——
    /// 「打开方式」：系统的应用选择框。
    ///
    /// 「在终端中打开」：在当前目录起终端。
    ///
    /// `ShellExecuteW` 可能在对端启动时等一会儿（终端冷启动更明显），所以放后台线程，
    /// 与「打开」同一条原则：不要让一次慢启动堵住枚举 / 图标 / 缩略图。
    pub(in crate::explorer) fn open_terminal(&mut self, context: &ComponentContext<Self>) {
        let Some(path) = self.current_path() else {
            self.notice = Some(tr("这个位置没有文件路径，无法在终端里打开").to_string());
            return;
        };
        context.spawn_background(move |_| Msg::OpDone {
            refresh: false,
            clear_clipboard: false,
            error: cabin_shell_win::open_in_terminal(&path)
                .err()
                .map(|error| tr_args("打开终端失败：{error}", &[("error", &error.to_string())])),
            undo: None,
        });
    }

    /// `Ctrl+Shift+Enter`：用 `runas` 谓词以管理员身份运行选中的程序。
    ///
    /// 原生只对可执行程序和可执行快捷方式给出入口；`shell-win` 负责 UAC 与取消映射。
    pub(in crate::explorer) fn run_as_admin_selected(&mut self, context: &ComponentContext<Self>) {
        let Some(entry) = self.core.single_selected() else {
            self.notice = Some(tr("以管理员身份运行只支持单个程序").to_string());
            return;
        };
        let Some(path) = entry.id.as_path().map(Path::to_path_buf) else {
            self.notice = Some(tr("虚拟位置的项目不能以管理员身份运行").to_string());
            return;
        };
        if !is_admin_runnable(&path) {
            self.notice = Some(tr("只有程序或快捷方式能以管理员身份运行").to_string());
            return;
        }
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let notice = match cabin_shell_win::run_as_admin(&path, owner) {
                Ok(()) => tr("已请求以管理员身份运行").to_string(),
                Err(error) if error.is_cancelled() => tr("已取消以管理员身份运行").to_string(),
                Err(error) => tr_args("以管理员身份运行失败：{error}", &[("error", &error.to_string())]),
            };
            Msg::Notice(notice)
        });
    }

    /// 应用程序工具「兼容性疑难解答」：交给 Shell 为选中程序注册的兼容性命令。
    pub(in crate::explorer) fn troubleshoot_compatibility(
        &mut self,
        context: &ComponentContext<Self>,
    ) {
        let Some(entry) = self.core.single_selected() else {
            self.notice = Some(tr("兼容性疑难解答只支持单个程序").to_string());
            return;
        };
        let Some(path) = entry.id.as_path() else {
            self.notice = Some(tr("虚拟位置的项目不能运行兼容性疑难解答").to_string());
            return;
        };
        if entry.is_dir
            || !cabin_core::folder_kind::is_application_name(&entry.name)
            || !cabin_shell_win::is_local_file_path(path)
        {
            self.notice = Some(tr("只有程序能运行兼容性疑难解答").to_string());
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法运行兼容性疑难解答").to_string());
            return;
        };
        let id = entry.id.clone();
        let owner = self.hwnd;
        self.notice = None;
        context.spawn_background(move |_| {
            Msg::TroubleshootDone(host.troubleshoot_compatibility(vec![id], owner))
        });
    }

    /// 由发起窗口承载系统选择器或命名空间自己的菜单，避免共享 Shell 队列被模态命令占用。
    pub(in crate::explorer) fn open_with(&mut self, context: &ComponentContext<Self>) {
        let Some(entry) = self.core.single_selected() else {
            self.notice = Some(tr("「打开方式」一次只处理一个文件").to_string());
            return;
        };
        if entry.is_dir {
            self.notice = Some(tr("文件夹没有「打开方式」").to_string());
            return;
        }
        let id = entry.id.clone();
        self.notice = None;
        if !context.run_window(move |window| {
            let owner = window.as_raw() as isize;
            let result = if id.as_path().is_some() {
                cabin_shell_win::open_with_dialog(owner, &id)
            } else {
                cabin_shell_win::invoke_namespace_command(
                    owner, std::slice::from_ref(&id), cabin_shell_win::NamespaceCommand::OpenWith,
                ).and_then(|invoked| {
                    invoked
                        .then_some(())
                        .ok_or(PortError::Unsupported(cabin_core::i18n::tr_key("虚拟项目的打开方式")))
                })
            };
            Msg::OpenWithDone(result)
        }) {
            self.notice = Some(tr("窗口尚未就绪，无法打开「打开方式」").to_string());
        }
    }
}

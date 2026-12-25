use super::*;

impl ExplorerView {
    /// 把当前选中项写入系统剪贴板（复制 / 剪切）。
    ///
    /// 语义先落到 `AppCore`，让「粘贴」按钮立刻变亮；系统剪贴板写入是跨线程调用，
    /// 放到后台，失败再回滚语义并提示。
    pub(in crate::explorer) fn copy_to_clipboard(&mut self, mode: ClipMode, context: &ComponentContext<Self>) {
        self.copy_items_to_clipboard(mode, self.core.selected_ids(), context);
    }

    pub(in crate::explorer) fn copy_items_to_clipboard(
        &mut self,
        mode: ClipMode,
        items: Vec<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        self.core.set_clipboard(mode, items);
        let Some(content) = self.core.clipboard.clone() else {
            return;
        };
        let Some(host) = self.shell.clone() else {
            self.core.clear_clipboard();
            self.notice = Some(tr("Shell 线程不可用，无法写入剪贴板").to_string());
            return;
        };
        context.spawn_background(move |_| Msg::ClipboardWritten {
            error: host.clipboard_set(&content).err(),
        });
    }
    /// 复制选中项的完整路径到剪贴板（`Ctrl+Shift+C`），每行一个、带引号（与 Explorer 一致）。
    pub(in crate::explorer) fn copy_paths(&mut self, context: &ComponentContext<Self>) {
        self.copy_paths_items(self.core.selected_ids(), context);
    }

    /// 复制指定项的完整路径；导航窗格行用同一份实现，目标不依赖当前选区。
    pub(in crate::explorer) fn copy_paths_items(
        &mut self,
        items: Vec<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法复制路径").to_string());
            return;
        };
        if items.is_empty() {
            self.notice = Some(tr("先选择要复制路径的项目").to_string());
            return;
        }
        // 虚拟项要靠 Shell 解析路径，放在后台一次排队；整个列表在一次调用里算完。
        context.spawn_background(move |_| {
            let Some(text) = host.path_text(&items).ok().flatten() else {
                return Msg::Notice(tr("选中项没有可复制的路径").to_string());
            };
            match host.clipboard_text(&text) {
                Ok(()) => Msg::Notice(tr("已复制路径").to_string()),
                Err(error) => Msg::Notice(tr_args(
                    "复制路径失败：{error}",
                    &[("error", &error.to_string())],
                )),
            }
        });
    }
    /// 粘贴：**以系统剪贴板为准**（别的程序复制进来的文件也能粘），
    /// 剪切模式用 `Move`，成功后清掉剪贴板。
    ///
    /// 真正执行前先在后台做一次同名预检：目标目录里已有同名项时必须由用户选择
    /// 覆盖 / 保留两者 / 跳过，不能让 Shell 带着 `FOF_NOCONFIRMATION` 静默覆盖。
    pub(in crate::explorer) fn paste(&mut self, context: &ComponentContext<Self>) {
        let Some(location) = self.core.tabs.active().map(|tab| tab.location.clone()) else {
            return;
        };
        if location.is_known_virtual() && !self.core.can_paste_into_virtual_location() {
            self.notice = Some(tr("请进入目标文件夹后再粘贴").to_string());
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法粘贴").to_string());
            return;
        };
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let snapshot = match host.clipboard_snapshot() {
                Ok(Some(snapshot)) => snapshot,
                Ok(None) => {
                    return Msg::OpDone {
                        refresh: false,
                        clear_clipboard: false,
                        error: Some(tr("剪贴板里没有文件").to_string()),
                        undo: None,
                    };
                }
                Err(error) => {
                    return Msg::OpDone {
                        refresh: false,
                        clear_clipboard: false,
                        error: Some(tr_args(
                            "读取剪贴板失败：{error}",
                            &[("error", &error.to_string())],
                        )),
                        undo: None,
                    };
                }
            };
            if location.is_known_virtual() {
                return Msg::VirtualPasteDone {
                    result: host.paste_virtual(owner, location.clone(), snapshot.sequence),
                    folder: location,
                };
            }
            let content = snapshot.content;
            let conflicts = transfer_conflicts(&content.items, &location);
            Msg::TransferChecked {
                op: TransferOp {
                    mode: content.mode,
                    items: content.items.clone(),
                    dest: location.clone(),
                    rename_on_collision: false,
                    cut_sequence: content.clears_after_paste().then_some(snapshot.sequence),
                    undo: paste_undo(&content, &location),
                },
                conflicts,
            }
        });
    }
    /// 移动到 / 复制到第一步：在后台线程弹出原生文件夹选择器。
    ///
    /// 选择器是模态的，需要自己的消息泵；放到后台线程可以避免在 Reactor 的事件回调里
    /// 嵌套消息泵造成重入（`picker.rs` 里自己初始化 STA）。
    pub(in crate::explorer) fn pick_transfer_target(&mut self, mode: ClipMode, context: &ComponentContext<Self>) {
        self.pick_transfer_target_for(self.core.selected_ids(), mode, context);
    }

    /// 「移动到 / 复制到」指定项：导航窗格行也能把目标文件夹作为源。
    pub(in crate::explorer) fn pick_transfer_target_for(
        &mut self,
        items: Vec<EntryId>,
        mode: ClipMode,
        context: &ComponentContext<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        if self.shell.is_none() {
            self.notice = Some(tr("Shell 线程不可用，无法移动 / 复制").to_string());
            return;
        }
        context.spawn_background(move |_| Msg::TransferTarget {
            mode,
            items,
            target: cabin_shell_win::pick_folder().map_err(|error| error.to_string()),
        });
    }
    /// 移动到 / 复制到第二步：拿到目标目录后先做同名预检，再交给 `execute_transfer`。
    pub(in crate::explorer) fn run_transfer(
        &mut self,
        mode: ClipMode,
        items: Vec<EntryId>,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        if self.shell.is_none() {
            self.notice = Some(tr("Shell 线程不可用，无法移动 / 复制").to_string());
            return;
        }
        let dest = EntryId::from_path(Arc::from(path.as_path()));
        let undo = transfer_undo(mode, &items, &dest);
        context.spawn_background(move |_| {
            let conflicts = transfer_conflicts(&items, &dest);
            Msg::TransferChecked {
                op: TransferOp {
                    mode,
                    items,
                    dest,
                    rename_on_collision: false,
                    cut_sequence: None,
                    undo,
                },
                conflicts,
            }
        });
    }
    /// 执行一次复制 / 移动（冲突策略已经确定）。
    ///
    /// `rename_on_collision = true` 对应「保留两者」，由 Shell 生成 `名字 (2).ext`；
    /// `false` 时同名项会被覆盖——调用方必须先让用户确认过。
    pub(in crate::explorer) fn execute_transfer(&mut self, op: TransferOp, context: &ComponentContext<Self>) {
        if op.items.is_empty() {
            return;
        }
        if self.shell.is_none() {
            self.notice = Some(tr("Shell 线程不可用，无法复制 / 移动").to_string());
            return;
        }
        // 传词典键而不是译文：`file_operation_notice` 自己会翻，这里先翻一遍再让它翻
        // 第二遍就是"内层再 tr"——英文下虽然恰好无害，但会让"这个词有没有译文"变成噪声。
        let action = match op.mode {
            ClipMode::Copy => "复制",
            ClipMode::Cut => "移动",
        };
        let title = tr_args(
            "正在{action} {count} 个项目",
            &[("action", tr(action)), ("count", &op.items.len().to_string())],
        );
        let owner = self.hwnd;
        let work: FileOpWork = Box::new(move |host, sink, abort| {
            let TransferOp {
                mode,
                items,
                dest,
                rename_on_collision,
                cut_sequence,
                undo,
            } = op;
            // 原地复制的原名就是源文件。漏掉这一步，撤销会把原件当作副本移进回收站。
            let rename_on_collision = rename_on_collision || preserve_copy_source(mode, &items, &dest);
            // 「保留两者」会让 Shell 改名（`报告.docx` → `报告 (2).docx`），按原名写的
            // 撤销记录会去删一个不存在的项。操作前后各枚举一次目标目录，用差集认出
            // 副本的真实名字；枚举失败就不记撤销（宁可 Ctrl+Z 不可用，也不能删错）。
            let reconcile = rename_on_collision && undo.is_some();
            let before = if reconcile {
                folder_names(host, &dest)
            } else {
                None
            };
            let file_op = match mode {
                ClipMode::Copy => FileOp::Copy {
                    items,
                    dest: dest.clone(),
                    rename_on_collision,
                },
                ClipMode::Cut => FileOp::Move {
                    items,
                    dest: dest.clone(),
                    rename_on_collision,
                },
            };
            match host.operate_with_progress(owner, file_op, sink, abort) {
                Ok(_) => {
                    let clear_clipboard = cut_sequence.is_some_and(|sequence| {
                        host.clear_clipboard_if_current(sequence).unwrap_or(false)
                    });
                    let undo = if reconcile {
                        // 枚举失败（`before` 为 `None`）时不记撤销：没有基线就没法区分
                        // 新副本和目录里原本的同名项。
                        before.and_then(|before| reconcile_undo(host, &dest, &before, undo))
                    } else {
                        undo
                    };
                    Msg::OpDone {
                        refresh: true,
                        clear_clipboard,
                        error: None,
                        undo,
                    }
                }
                Err(error) => Msg::OpDone {
                    refresh: true,
                    clear_clipboard: false,
                    error: Some(file_operation_notice(action, &error)),
                    undo: None,
                },
            }
        });
        self.enqueue_file_op(title, work, context);
    }
    /// 拉起「计算机」与「网络」页签的系统工具。
    ///
    /// `ShellExecuteW` 可能被 DDE 程序拖住，在后台调用。媒体命令由 Shell STA 执行。
    pub(in crate::explorer) fn run_system_task(
        &mut self,
        task: SystemTask,
        context: &ComponentContext<Self>,
    ) {
        let media = matches!(task, SystemTask::ConnectMediaServer | SystemTask::DisconnectMediaServer);
        if media && !self.is_this_pc() {
            return;
        }
        let network = self.core.single_selected().and_then(|entry| entry.network.clone());
        let host = media.then(|| self.shell.clone()).flatten();
        let device = (task == SystemTask::DisconnectMediaServer)
            .then(|| self.selected_this_pc_media_server())
            .flatten();
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let server = network.as_ref().and_then(|device| device.server.as_deref());
            let webpage = network.as_ref().and_then(|device| device.webpage.as_deref());
            let unavailable = cabin_core::ports::PortError::Unsupported(
                cabin_core::i18n::tr_key("系统媒体服务器命令不可用"),
            );
            let result = match task {
                SystemTask::WindowsSettings => cabin_shell_win::open_windows_settings(),
                SystemTask::SystemProperties => cabin_shell_win::open_system_properties(),
                SystemTask::ProgramsAndFeatures => cabin_shell_win::open_programs_and_features(),
                SystemTask::ComputerManagement => cabin_shell_win::open_computer_management(),
                SystemTask::NetworkPlace => cabin_shell_win::open_network_place_wizard(),
                SystemTask::RemoteDesktop => cabin_shell_win::remote_desktop(server),
                SystemTask::AddNetworkDevice => cabin_shell_win::add_network_device(),
                SystemTask::NetworkPrinters => cabin_shell_win::network_printers(server),
                SystemTask::DeviceWebpage => cabin_shell_win::open_device_webpage(webpage),
                SystemTask::NetworkSharingCenter => cabin_shell_win::network_sharing_center(),
                SystemTask::EaseOfAccess => cabin_shell_win::open_ease_of_access(),
                SystemTask::DisplaySettings => cabin_shell_win::open_display_settings(),
                SystemTask::Personalization => cabin_shell_win::open_personalization(),
                SystemTask::StorageSense => cabin_shell_win::open_storage_sense(),
                SystemTask::ConnectMediaServer => host
                    .ok_or(unavailable)
                    .and_then(|host| host.connect_media_server(owner)),
                SystemTask::DisconnectMediaServer => host
                    .ok_or(unavailable)
                    .and_then(|host| {
                        let device = device.ok_or(cabin_core::ports::PortError::Unsupported(
                            cabin_core::i18n::tr_key("请选中可断开的媒体服务器"),
                        ))?;
                        host.disconnect_media_server(owner, device)
                    }),
            };
            Msg::OpDone {
                refresh: media && result.is_ok(),
                clear_clipboard: false,
                error: result.err().map(|error| {
                    let action = task.label();
                    let error = error.to_string();
                    if media {
                        tr_args("{action}失败：{error}", &[("action", action), ("error", &error)])
                    } else {
                        tr_args("打开{action}失败：{error}", &[("action", action), ("error", &error)])
                    }
                }),
                undo: None,
            }
        });
    }
}

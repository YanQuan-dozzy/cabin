use super::*;

impl ExplorerView {
    /// 「映射网络驱动器」：打开对话框。草稿默认自动盘符 + 登录时重连。
    pub(in crate::explorer) fn begin_map_drive(&mut self) {
        self.dialog = Some(DialogState {
            kind: DialogKind::MapDrive {
                draft: MapDriveDraft::new(),
                drive_text: String::new(),
            },
            draft: String::new(),
        });
    }

    /// 断开一个映射的盘符。
    ///
    /// 先不强制：`force = false` 时系统会在「有文件被占用」时报 1201，UI 据此弹一句确认，
    /// 用户同意后再走 [`Self::force_disconnect_drive`]。强制断开会让正在写的程序突然丢句柄，
    /// 所以不能默认强制，也不能静默重试。
    pub(in crate::explorer) fn disconnect_drive(
        &mut self,
        drive: char,
        context: &ComponentContext<Self>,
    ) {
        self.request_disconnect(drive, false, context);
    }

    /// 用户确认「仍要断开」之后的那一次：`force = true`。
    pub(in crate::explorer) fn force_disconnect_drive(
        &mut self,
        drive: char,
        context: &ComponentContext<Self>,
    ) {
        self.request_disconnect(drive, true, context);
    }

    pub(super) fn request_disconnect(
        &mut self,
        drive: char,
        force: bool,
        context: &ComponentContext<Self>,
    ) {
        context.spawn_background(move |_| {
            let result = cabin_shell_win::disconnect_drive(drive, force);
            Msg::DisconnectDone {
                drive,
                error: result
                    .as_ref()
                    .err()
                    .map(|error| tr_args("断开失败：{error}", &[("error", &error.to_string())])),
                in_use: result.is_err_and(|error| error.is_in_use()),
            }
        });
    }

    /// 对话框里改一项。只改草稿，不碰系统映射。
    pub(in crate::explorer) fn edit_map_drive(&mut self, edit: MapDriveEdit) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let DialogKind::MapDrive { draft, drive_text } = &mut dialog.kind else {
            return;
        };
        match edit {
            MapDriveEdit::Drive(text) => *drive_text = text,
            MapDriveEdit::Remote(text) => draft.remote = text,
            MapDriveEdit::User(text) => draft.user = text,
            MapDriveEdit::Password(text) => draft.password = text,
            MapDriveEdit::Persistent(on) => draft.persistent = on,
        }
    }

    /// 「浏览…」：挑一个网络共享。
    ///
    /// 选择器是模态的、要自己的消息泵，所以放到后台线程（与「移动到 / 复制到」同一套做法），
    /// 结果异步回来填进「文件夹」。代价与那边一样：对话框不随主窗口置顶。
    pub(in crate::explorer) fn browse_map_drive(&mut self, context: &ComponentContext<Self>) {
        context.spawn_background(|_| {
            let (path, error) = match cabin_shell_win::pick_folder_titled(tr("选择网络共享文件夹")) {
                Ok(Some(path)) => (
                    Some(path.to_string_lossy().into_owned()),
                    None,
                ),
                Ok(None) => (None, None),
                Err(error) => (None, Some(error.to_string())),
            };
            Msg::MapDriveBrowsed { path, error }
        });
    }

    /// Shift+Delete：先弹自绘确认框，确认后才真正永久删除。
    pub(in crate::explorer) fn begin_permanent_delete(&mut self) {
        let items = self.core.selected_ids();
        let count = items.len();
        if count == 0 {
            return;
        }
        self.dialog = Some(DialogState {
            kind: DialogKind::PermanentDelete { items, count },
            draft: String::new(),
        });
    }
    pub(in crate::explorer) fn drop_shortcuts(
        &mut self,
        items: Vec<EntryId>,
        dest: EntryId,
        context: &ComponentContext<Self>,
    ) {
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法创建快捷方式").to_string());
            return;
        };
        context.spawn_background(move |_| {
            Msg::ShortcutDropDone(host.create_shortcuts_with_history(items, dest))
        });
    }

    pub(super) fn replay_shortcuts(
        &mut self,
        host: ShellHost,
        action: UndoAction,
        changes: Vec<cabin_core::undo::ShortcutChange>,
        redo: bool,
        context: &ComponentContext<Self>,
    ) {
        self.shortcut_replay_running = true;
        context.spawn_background(move |_| Msg::ShortcutReplayDone {
            action,
            redo,
            result: host.replay_shortcuts(changes, redo),
        });
    }

    pub(super) fn finish_drop_shortcuts(
        &mut self,
        result: PortResult<cabin_shell_win::ShortcutReport>,
        history: Option<(UndoAction, bool)>,
        context: &ComponentContext<Self>,
    ) {
        let report = result.unwrap_or_else(|error| cabin_shell_win::ShortcutReport {
            error: Some(error),
            ..Default::default()
        });
        // 传词典键而不是译文：`file_operation_notice` 自己会翻，先翻一遍就是"内层再 tr"。
        let operation = match history.as_ref() {
            Some((_, true)) => "重做创建快捷方式",
            Some((_, false)) => "撤销创建快捷方式",
            None => "创建快捷方式",
        };
        let count = report.completed.len();
        self.notice = Some(match report.error {
            Some(error) if count == 0 => file_operation_notice(operation, &error),
            Some(error) => tr_args(
                "{operation}完成 {count} 项，其余项目未完成（{error}）",
                &[
                    ("operation", tr(operation)),
                    ("count", &count.to_string()),
                    ("error", &error.to_string()),
                ],
            ),
            None => tr_args(
                "{operation}完成 {count} 项",
                &[("operation", tr(operation)), ("count", &count.to_string())],
            ),
        });
        if report.completed.first().is_some_and(|change| {
            change.path.parent().is_some_and(|parent| {
                !self.core.is_searching() && self.current_path().is_some_and(|path| same_path(&path, parent))
            })
        }) {
            if history.as_ref().is_none_or(|(_, redo)| *redo) {
                self.pending_reveal = report.completed.iter().map(|change| change.path.clone()).collect();
            }
            self.reload(context);
        }
        let completed = (count != 0).then_some(UndoAction::CreateShortcuts { changes: report.completed });
        match history {
            None => {
                if let Some(action) = completed {
                    self.core.record_undo(action);
                }
            }
            Some((original, redo)) => {
                let UndoAction::CreateShortcuts { changes } = &original else { return };
                let remaining = changes.get(count..).filter(|changes| !changes.is_empty())
                    .map(|changes| UndoAction::CreateShortcuts { changes: changes.to_vec() });
                self.core.finish_partial_replay(&original, redo, completed, remaining);
            }
        }
    }

    /// `Ctrl+Z`：反向执行最近一条操作。
    pub(in crate::explorer) fn undo_last(&mut self, context: &ComponentContext<Self>) {
        if self.batch_rename_running || self.shortcut_replay_running {
            return;
        }
        // 先看一眼再取：还原删除可能撞上同名项，得先问用户，问之前不能让动作离开栈。
        let Some(candidate) = self.core.peek_undo().cloned() else {
            self.notice = Some(tr("没有可撤销的操作").to_string());
            return;
        };
        if self.shell.is_none() {
            // 拿不到 Shell 不代表这次撤销被消费掉了：还没取，栈原样不动。
            self.notice = Some(tr("Shell 线程不可用，无法撤销").to_string());
            return;
        }
        // 原位置已被占用：Shell 会在 `FOF_NOCONFIRMATION` 下直接覆盖，这里必须先问。
        let conflicts = replay_conflicts(&candidate, false);
        if !conflicts.is_empty() {
            self.dialog = Some(DialogState {
                kind: DialogKind::RestoreConflict {
                    total: replay_count(&candidate),
                    action: candidate,
                    conflicts,
                    redo: false,
                },
                draft: String::new(),
            });
            return;
        }
        let action = self.core.take_undo().unwrap_or(candidate);
        self.run_undo(action, context);
    }

    /// 真正执行一条撤销动作（动作已经从撤销栈取出）。
    pub(in crate::explorer) fn run_undo(
        &mut self,
        action: UndoAction,
        context: &ComponentContext<Self>,
    ) {
        let Some(host) = self.shell.clone() else {
            self.core.restore_undo(action);
            self.notice = Some(tr("Shell 线程不可用，无法撤销").to_string());
            return;
        };
        let description = action.description();
        if matches!(action, UndoAction::MoveIntoNewFolder { .. }) {
            self.replay_move_into_new_folder(action, false, context);
            return;
        }
        let op = inverse_op(&action);
        if let FileOp::RenameMany { dir, changes } = op {
            self.replay_batch_rename(dir, changes, action, false, host, context);
            return;
        }
        if let FileOp::ReplayShortcuts { changes, redo } = op {
            self.replay_shortcuts(host, action, changes, redo, context);
            return;
        }
        self.pending_notice = Some(tr_args("已撤销：{description}", &[("description", &description.to_string())]));
        let owner = self.hwnd;
        let title = tr_args("正在撤销：{description}", &[("description", &description)]);
        let work: FileOpWork = Box::new(move |host, sink, abort| {
            match host.operate_with_progress(owner, op, sink, abort) {
                Ok(_) => Msg::OpDone {
                    refresh: true,
                    clear_clipboard: false,
                    error: None,
                    undo: None,
                },
                // 撤销没生效：动作要放回撤销栈，否则重做栈里会留下一条"撤销过"的假记录。
                Err(error) => Msg::UndoFailed {
                    action,
                    redo: false,
                    message: file_operation_notice("撤销", &error),
                },
            }
        });
        self.enqueue_file_op(title, work, context);
    }

    /// 撤销 / 重做时用户选了「替换」：先把占位的同名项删进回收站，再继续。
    ///
    /// 两步都在一个后台任务里连着做：中间态（占位项已删、原项还没落位）不该让 UI
    /// 刷新一次，否则用户会看到文件凭空消失一下。
    pub(in crate::explorer) fn replace_and_replay(
        &mut self,
        action: UndoAction,
        conflicts: Vec<PathBuf>,
        redo: bool,
        context: &ComponentContext<Self>,
    ) {
        let Some(host) = self.shell.clone() else {
            if redo {
                self.core.restore_redo(action);
                self.notice = Some(tr("Shell 线程不可用，无法重做").to_string());
            } else {
                self.core.restore_undo(action);
                self.notice = Some(tr("Shell 线程不可用，无法撤销").to_string());
            }
            return;
        };
        let description = action.description();
        let replay = if redo {
            forward_op(&action)
        } else {
            inverse_op(&action)
        };
        let remove = FileOp::Delete {
            items: conflicts
                .iter()
                .map(|path| EntryId::from_path(Arc::from(path.as_path())))
                .collect(),
            permanent: false,
        };
        self.pending_notice = Some(if redo {
            tr_args("已重做：{description}", &[("description", &description.to_string())])
        } else {
            tr_args("已撤销：{description}", &[("description", &description.to_string())])
        });
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            // 占位项删不掉（被占用 / 无权限）就别继续，否则 Shell 仍会覆盖它。
            match host
                .operate_with_owner(owner, remove)
                .and_then(|_| host.operate_with_owner(owner, replay))
            {
                Ok(_) => Msg::OpDone {
                    refresh: true,
                    clear_clipboard: false,
                    error: None,
                    undo: None,
                },
                Err(error) => Msg::UndoFailed {
                    action,
                    redo,
                    message: file_operation_notice(if redo { "重做" } else { "撤销" }, &error),
                },
            }
        });
    }
    /// `Ctrl+Y` / 标题栏「重做」：把刚撤销的那条**原样**再执行一次。
    ///
    /// 重做不重新入撤销栈——`take_redo` 已经把它搬回去了，再记一次会让 `Ctrl+Z`
    /// 需要按两下才生效。
    pub(in crate::explorer) fn redo_last(&mut self, context: &ComponentContext<Self>) {
        if self.batch_rename_running || self.shortcut_replay_running {
            return;
        }
        // 与撤销同理：先看一眼再取，冲突确认期间动作不能离开栈。
        let Some(candidate) = self.core.peek_redo().cloned() else {
            self.notice = Some(tr("没有可重做的操作").to_string());
            return;
        };
        if self.shell.is_none() {
            self.notice = Some(tr("Shell 线程不可用，无法重做").to_string());
            return;
        }
        // 目标目录已被占用：`FOF_NOCONFIRMATION` 下 Shell 会直接覆盖，必须先问。
        let conflicts = replay_conflicts(&candidate, true);
        if !conflicts.is_empty() {
            self.dialog = Some(DialogState {
                kind: DialogKind::RestoreConflict {
                    total: replay_count(&candidate),
                    action: candidate,
                    conflicts,
                    redo: true,
                },
                draft: String::new(),
            });
            return;
        }
        let action = self.core.take_redo().unwrap_or(candidate);
        self.run_redo(action, context);
    }

    /// 真正执行一条重做动作（动作已经从重做栈取出）。
    pub(in crate::explorer) fn run_redo(
        &mut self,
        action: UndoAction,
        context: &ComponentContext<Self>,
    ) {
        let Some(host) = self.shell.clone() else {
            self.core.restore_redo(action);
            self.notice = Some(tr("Shell 线程不可用，无法重做").to_string());
            return;
        };
        let description = action.description();
        if matches!(action, UndoAction::MoveIntoNewFolder { .. }) {
            self.replay_move_into_new_folder(action, true, context);
            return;
        }
        let op = forward_op(&action);
        if let FileOp::RenameMany { dir, changes } = op {
            self.replay_batch_rename(dir, changes, action, true, host, context);
            return;
        }
        if let FileOp::ReplayShortcuts { changes, redo } = op {
            self.replay_shortcuts(host, action, changes, redo, context);
            return;
        }
        self.pending_notice = Some(tr_args("已重做：{description}", &[("description", &description)]));
        let owner = self.hwnd;
        let title = tr_args("正在重做：{description}", &[("description", &description)]);
        let work: FileOpWork = Box::new(move |host, sink, abort| {
            match host.operate_with_progress(owner, op, sink, abort) {
                Ok(_) => Msg::OpDone {
                    refresh: true,
                    clear_clipboard: false,
                    error: None,
                    undo: None,
                },
                Err(error) => Msg::UndoFailed {
                    action,
                    redo: true,
                    message: file_operation_notice("重做", &error),
                },
            }
        });
        self.enqueue_file_op(title, work, context);
    }
    /// 撤销 / 重做「用所选项目新建文件夹」。
    ///
    /// 两步（建目录 + 移动；或移回 + 删目录）放进同一个队列任务：中间态不该被界面看到，
    /// 中途失败就把动作交回 `UndoFailed` 放回栈里。
    pub(super) fn replay_move_into_new_folder(
        &mut self,
        action: UndoAction,
        redo: bool,
        context: &ComponentContext<Self>,
    ) {
        let UndoAction::MoveIntoNewFolder { parent, folder, names } = action.clone() else {
            return;
        };
        let description = action.description();
        self.pending_notice = Some(if redo {
            tr_args("已重做：{description}", &[("description", &description)])
        } else {
            tr_args("已撤销：{description}", &[("description", &description)])
        });
        let owner = self.hwnd;
        let title = if redo {
            tr_args("正在重做：{description}", &[("description", &description)])
        } else {
            tr_args("正在撤销：{description}", &[("description", &description)])
        };
        let work: FileOpWork = Box::new(move |host, _sink, _abort| {
            let parent_id = || EntryId::from_path(Arc::from(parent.as_path()));
            let folder_path = parent.join(&folder);
            let result = if redo {
                host.operate_with_owner(
                    owner,
                    FileOp::NewFolder {
                        parent: parent_id(),
                        name: folder.clone(),
                    },
                )
                .and_then(|_| {
                    host.operate_with_owner(
                        owner,
                        FileOp::Move {
                            items: names
                                .iter()
                                .map(|name| {
                                    EntryId::from_path(Arc::from(parent.join(name).as_path()))
                                })
                                .collect(),
                            dest: EntryId::from_path(Arc::from(folder_path.as_path())),
                            rename_on_collision: false,
                        },
                    )
                })
            } else {
                host.operate_with_owner(
                    owner,
                    FileOp::Move {
                        items: names
                            .iter()
                            .map(|name| {
                                EntryId::from_path(Arc::from(folder_path.join(name).as_path()))
                            })
                            .collect(),
                        dest: parent_id(),
                        rename_on_collision: false,
                    },
                )
                .and_then(|_| {
                    host.operate_with_owner(
                        owner,
                        FileOp::Delete {
                            items: vec![EntryId::from_path(Arc::from(folder_path.as_path()))],
                            permanent: false,
                        },
                    )
                })
            };
            match result {
                Ok(_) => Msg::OpDone {
                    refresh: true,
                    clear_clipboard: false,
                    error: None,
                    undo: None,
                },
                Err(error) => Msg::UndoFailed {
                    action,
                    redo,
                    message: file_operation_notice(if redo { "重做" } else { "撤销" }, &error),
                },
            }
        });
        self.enqueue_file_op(title, work, context);
    }
}

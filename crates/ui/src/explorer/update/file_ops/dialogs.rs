use super::*;

impl ExplorerView {
    /// 对话框当前输入的校验结果。`None` 表示可以提交。
    pub(in crate::explorer) fn dialog_error(&self) -> Option<String> {
        let dialog = self.dialog.as_ref()?;
        if matches!(dialog.kind, DialogKind::RenameVolume { .. }) {
            return cabin_fs_win::VolumeLabelTarget::validate_label(&dialog.draft)
                .err()
                .map(|error| error.to_string());
        }
        if let DialogKind::CompressArchive { options, .. } = &dialog.kind {
            return self.archive_name_error(&dialog.draft, *options);
        }
        if matches!(dialog.kind, DialogKind::NewShortcut { .. }) {
            return shortcut_target(&dialog.draft)
                .is_none()
                .then(|| tr("请输入本地完整路径或 UNC 路径").to_string());
        }
        // 属性、快捷键、冲突确认都是只读展示，没有「输入合法」这回事。
        if matches!(
            dialog.kind,
            DialogKind::Properties { .. }
                | DialogKind::Shortcuts
                | DialogKind::Share { .. }
                | DialogKind::PermanentDelete { .. }
                | DialogKind::RecycleDelete { .. }
                | DialogKind::EmptyRecycleBin { .. }
                | DialogKind::RestoreAll { .. }
                | DialogKind::Settings { .. }
                | DialogKind::Columns { .. }
                | DialogKind::Gallery { .. }
                | DialogKind::Conflict { .. }
                | DialogKind::RestoreConflict { .. }
                | DialogKind::MapDrive { .. }
                | DialogKind::ForceDisconnect { .. }
                | DialogKind::BatchRename { .. }
                | DialogKind::BatchReport { .. }
                | DialogKind::Duplicates { .. }
                | DialogKind::Workspaces { .. }
                | DialogKind::WorkspaceDeleteConfirm { .. }
                | DialogKind::WorkspaceRestoreConfirm { .. }
                | DialogKind::Activity
                | DialogKind::Hashes { .. }
                | DialogKind::DataStreams { .. }
                | DialogKind::FlattenFolder { .. }
        ) {
            return None;
        }
        if let Err(error) = naming::validate(&dialog.draft) {
            return Some(error.to_string());
        }
        let duplicate = match &dialog.kind {
            DialogKind::NewFolder | DialogKind::NewFolderWithSelection { .. } => {
                self.core.has_name(&dialog.draft)
            }
            // 重命名要排除自己，否则「只改大小写」永远提交不了。
            DialogKind::Rename { item, .. } => self.rename_target_conflicts(item, &dialog.draft),
            DialogKind::NewShortcut { .. }
            | DialogKind::RenameVolume { .. }
            | DialogKind::CompressArchive { .. }
            | DialogKind::Properties { .. }
            | DialogKind::Shortcuts
            | DialogKind::Share { .. }
            | DialogKind::PermanentDelete { .. }
            | DialogKind::RecycleDelete { .. }
            | DialogKind::EmptyRecycleBin { .. }
            | DialogKind::RestoreAll { .. }
            | DialogKind::Settings { .. }
            | DialogKind::Columns { .. }
            | DialogKind::Gallery { .. }
            | DialogKind::Conflict { .. }
            | DialogKind::RestoreConflict { .. }
            | DialogKind::MapDrive { .. }
            | DialogKind::ForceDisconnect { .. }
            | DialogKind::BatchRename { .. }
            | DialogKind::BatchReport { .. }
            | DialogKind::Duplicates { .. }
            | DialogKind::DuplicatePermanentDelete { .. }
            | DialogKind::Workspaces { .. }
            | DialogKind::WorkspaceDeleteConfirm { .. }
            | DialogKind::WorkspaceRestoreConfirm { .. }
            | DialogKind::Activity
            | DialogKind::Hashes { .. }
            | DialogKind::DataStreams { .. }
            | DialogKind::FlattenFolder { .. } => false,
        };
        duplicate.then(|| tr("此文件夹中已存在同名项目").to_string())
    }
    /// 改名后的重名判断：目标在当前列表里就问列表，否则直接看文件系统（导航窗格行）。
    fn rename_target_conflicts(&self, item: &EntryId, name: &str) -> bool {
        let Some(path) = item.as_path() else {
            return self.core.has_other_name(name, item);
        };
        let parent = path.parent();
        let in_listing = parent.is_some_and(|parent| {
            self.current_path().is_some_and(|current| same_path(&current, parent))
        });
        if in_listing {
            self.core.has_other_name(name, item)
        } else {
            parent.is_some_and(|parent| parent.join(name).exists())
        }
    }

    pub(in crate::explorer) fn finish_dialog(
        &mut self,
        result: ContentDialogResult,
        context: &ComponentContext<Self>,
    ) {
        if matches!(self.dialog.as_ref().map(|dialog| &dialog.kind), Some(DialogKind::BatchRename { .. })) {
            let Some(DialogState { kind: DialogKind::BatchRename { state }, .. }) = self.dialog.take()
            else {
                return;
            };
            if result == ContentDialogResult::Primary {
                self.start_batch(state, context);
            }
            return;
        }
        // 查重结果：关闭 / 取消会停掉后台扫描；主按钮把勾选的副本移到回收站。
        if matches!(self.dialog.as_ref().map(|dialog| &dialog.kind), Some(DialogKind::Duplicates { .. })) {
            self.finish_duplicate_dialog(result, context);
            return;
        }
        // 没有回收站的位置上的查重副本：只有主按钮（删除）才真的永久删除。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::DuplicatePermanentDelete { .. })
        ) {
            let Some(DialogState {
                kind: DialogKind::DuplicatePermanentDelete { paths, bytes },
                ..
            }) = self.dialog.take()
            else {
                return;
            };
            if result == ContentDialogResult::Primary {
                self.confirm_duplicate_permanent_delete(paths, bytes, context);
            }
            return;
        }
        // 批量结果只是统计与失败清单，点「确定」收起来。
        if matches!(self.dialog.as_ref().map(|dialog| &dialog.kind), Some(DialogKind::BatchReport { .. })) {
            self.dialog = None;
            return;
        }
        if matches!(self.dialog.as_ref().map(|dialog| &dialog.kind), Some(DialogKind::CompressArchive { .. })) {
            let Some(DialogState { kind: DialogKind::CompressArchive { source, options, .. }, draft }) =
                self.dialog.take()
            else {
                return;
            };
            if result == ContentDialogResult::Primary {
                self.start_archive(source, &draft, options, context);
            }
            return;
        }
        if matches!(self.dialog.as_ref().map(|dialog| &dialog.kind), Some(DialogKind::Share { .. })) {
            let Some(DialogState {
                kind: DialogKind::Share { items, .. },
                ..
            }) = self.dialog.take() else {
                return;
            };
            if result == ContentDialogResult::Primary && crate::explorer::update::preview::share_copy_supported(&items) {
                self.copy_items_to_clipboard(ClipMode::Copy, items, context);
            }
            return;
        }
        // 删除工作区：确认后不可撤销，只有主按钮（删除）才执行。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::WorkspaceDeleteConfirm { .. })
        ) {
            let Some(DialogState {
                kind: DialogKind::WorkspaceDeleteConfirm { name },
                ..
            }) = self.dialog.take()
            else {
                return;
            };
            if result == ContentDialogResult::Primary {
                self.delete_workspace(&name);
            }
            return;
        }
        // 恢复工作区：会先关掉当前窗口所有标签，只有主按钮（恢复）才执行。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::WorkspaceRestoreConfirm { .. })
        ) {
            let Some(DialogState {
                kind: DialogKind::WorkspaceRestoreConfirm { name, .. },
                ..
            }) = self.dialog.take()
            else {
                return;
            };
            if result == ContentDialogResult::Primary {
                self.restore_workspace(&name, context);
            }
            return;
        }
        // 工作区：主按钮是「保存当前标签为工作区」，保存后收起；关闭 = 放弃。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::Workspaces { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            if result == ContentDialogResult::Primary {
                if let DialogKind::Workspaces { draft } = dialog.kind {
                    self.save_workspace_named(&draft);
                }
            }
            return;
        }
        // 时间线只读：主按钮「清空记录」才真的清，关闭什么都不做。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::Activity)
        ) {
            self.dialog = None;
            if result == ContentDialogResult::Primary {
                self.core.activity.clear();
            }
            return;
        }
        // 哈希是只读对话框，但关掉时要停后台读盘：20 GB 镜像或断线网络位置
        // 不该在按钮消失后继续整份读。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::Hashes { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            if let DialogKind::Hashes { state } = dialog.kind {
                state.cancel.cancel();
            }
            return;
        }
        // 只读对话框没有提交动作，点「确定 / 关闭」都只是收起来。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(
                DialogKind::Properties { .. }
                    | DialogKind::Shortcuts
                    | DialogKind::DataStreams { .. }
            )
        ) {
            self.dialog = None;
            return;
        }
        if matches!(self.dialog.as_ref().map(|dialog| &dialog.kind), Some(DialogKind::RestoreAll { .. })) {
            if let Some(DialogKind::RestoreAll { items }) = self.dialog.take().map(|dialog| dialog.kind) {
                if result == ContentDialogResult::Primary {
                    self.restore_recycle_items(items, context);
                }
            }
            return;
        }
        // 清空回收站：确认后不可撤销，只有主按钮（清空）才执行。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::EmptyRecycleBin { .. })
        ) {
            self.dialog = None;
            if result == ContentDialogResult::Primary {
                self.empty_recycle_bin(context);
            }
            return;
        }
        // 展平文件夹：说明性确认框，只有主按钮（展平）才执行。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::FlattenFolder { .. })
        ) {
            let Some(DialogState { kind: DialogKind::FlattenFolder { path, .. }, .. }) =
                self.dialog.take()
            else {
                return;
            };
            if result == ContentDialogResult::Primary {
                self.start_flatten(path, context);
            }
            return;
        }
        // 有打开的文件时断开网络驱动器：只有主按钮（强制断开）才真的强制。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::ForceDisconnect { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            let DialogKind::ForceDisconnect { drive } = dialog.kind else {
                return;
            };
            match result {
                ContentDialogResult::Primary => self.force_disconnect_drive(drive, context),
                // 「取消」= 什么都不做，保留现有连接。
                _ => self.notice = Some(tr_args("{drive}: 保持连接", &[("drive", &drive.to_ascii_uppercase().to_string())])),
            }
            return;
        }
        // 设置窗口：点「确定」才落地，取消 / 关闭直接丢弃草稿。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::Settings { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            if result == ContentDialogResult::Primary {
                if let DialogKind::Settings { draft, clear_thumbnails, .. } = dialog.kind {
                    self.apply_settings(*draft, context);
                    if clear_thumbnails {
                        self.clear_thumbnail_cache(context);
                    }
                }
            }
            return;
        }
        // 选择详细信息：与设置窗口同一套草稿语义。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::Columns { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            if result == ContentDialogResult::Primary {
                if let DialogKind::Columns { draft } = dialog.kind {
                    self.core.settings.column_set = draft;
                    self.prune_hidden_column_filters();
                    self.remember_folder_view();
                    self.persist_settings();
                    self.bump_rows();
                    // 新打开 / 关掉的列可能改变属性列可见性。
                    self.schedule_property_scan(context);
                }
            }
            return;
        }
        // 管理集锦：点「完成」才落盘并重扫；取消 / 关闭直接丢弃草稿。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::Gallery { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            if result == ContentDialogResult::Primary {
                if let DialogKind::Gallery { draft } = dialog.kind {
                    self.gallery_roots = draft;
                    save_gallery_roots(&self.gallery_roots);
                    if self.is_gallery() {
                        // 删掉的目录如果正在被查看，回落到「所有照片」。
                        if let Some(selected) = self.gallery_selected.clone() {
                            if !self
                                .gallery_collections()
                                .iter()
                                .any(|(path, _)| same_folder(path, &selected))
                            {
                                self.gallery_selected = None;
                            }
                        }
                        // 集锦列表变了，旧照片可能来自刚移除的目录；`show_gallery` 会清空重扫。
                        self.show_gallery(context);
                    }
                }
            }
            return;
        }
        // 同名冲突：三个按钮都是"继续执行"的变体，关闭按钮（跳过）不算取消整个操作。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::Conflict { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            let DialogKind::Conflict { op, conflicts } = dialog.kind else {
                return;
            };
            match result {
                // 「替换」：由 Shell 覆盖目标中的同名项。覆盖后原文件已经没了，
                // 撤销记录按原名写的会撤错，置 `None`。
                ContentDialogResult::Primary => self.execute_transfer(
                    TransferOp {
                        rename_on_collision: false,
                        undo: None,
                        ..op
                    },
                    context,
                ),
                // 「保留两者」：交给 Shell 生成 `名字 (2).ext`。撤销记录里写的是原名，
                // 由 `execute_transfer` 在操作前后枚举目标目录、按差集换成实际名字，
                // 所以这里仍然把 `undo` 传下去。
                ContentDialogResult::Secondary => self.execute_transfer(
                    TransferOp {
                        rename_on_collision: true,
                        ..op
                    },
                    context,
                ),
                // 「跳过」：只处理不冲突的项；剪切时被跳过的源还在原处，
                // 所以不能清剪贴板，否则用户没法再粘。
                _ => {
                    let TransferOp { items, .. } = op;
                    let remaining: Vec<EntryId> = items
                        .into_iter()
                        .filter(|item| !item_conflicts(item, &conflicts))
                        .collect();
                    let skipped = conflicts.len();
                    if remaining.is_empty() {
                        self.notice = Some(tr_args("已跳过 {skipped} 个同名项目", &[("skipped", &skipped.to_string())]));
                    } else {
                        self.pending_notice = Some(tr_args("已跳过 {skipped} 个同名项目", &[("skipped", &skipped.to_string())]));
                        // 被跳过的项可能来自剪切，源还在，剪贴板要留着。
                        self.execute_transfer(
                            TransferOp {
                                items: remaining,
                                cut_sequence: None,
                                undo: None,
                                ..op
                            },
                            context,
                        );
                    }
                }
            }
            return;
        }
        // 映射网络驱动器：点「确定」时才真正调 `WNetAddConnection2W`。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::MapDrive { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            if result != ContentDialogResult::Primary {
                return;
            }
            let DialogKind::MapDrive {
                mut draft,
                drive_text,
            } = dialog.kind
            else {
                return;
            };
            // 主按钮在校验不通过时是灰的，走到这里说明应当合法；仍然兜一次底。
            let request = MapDriveDraft::parse_drive(&drive_text).and_then(|drive| {
                draft.drive = drive;
                draft.request()
            });
            let Ok(request) = request else {
                self.notice = Some(tr("网络位置填写有误，请重新打开对话框").to_string());
                return;
            };
            // `WNetAddConnection2W` 会同步访问网络（可能卡十几秒），不能占 UI 线程。
            context.spawn_background(move |_| match cabin_shell_win::map_drive(&request) {
                Ok(drive) => Msg::MapDriveDone {
                    drive: Some(drive),
                    error: None,
                },
                Err(error) => Msg::MapDriveDone {
                    drive: None,
                    error: Some(tr_args("映射失败：{error}", &[("error", &error.to_string())])),
                },
            });
            return;
        }

        // 撤销 / 重做撞上同名项：替换（删掉占位项再继续）/ 跳过（只处理不冲突的）/ 取消。
        if matches!(
            self.dialog.as_ref().map(|dialog| &dialog.kind),
            Some(DialogKind::RestoreConflict { .. })
        ) {
            let Some(dialog) = self.dialog.take() else {
                return;
            };
            let DialogKind::RestoreConflict {
                action,
                conflicts,
                total,
                redo,
            } = dialog.kind
            else {
                return;
            };
            match result {
                ContentDialogResult::Primary => {
                    // 动作还在原栈顶（弹框期间没动它），这里才真正取走。
                    let action = if redo {
                        self.core.take_redo().unwrap_or_else(|| action.clone())
                    } else {
                        self.core.take_undo().unwrap_or_else(|| action.clone())
                    };
                    self.replace_and_replay(action, conflicts, redo, context);
                }
                ContentDialogResult::Secondary => {
                    let action = if redo {
                        self.core.take_redo().unwrap_or_else(|| action.clone())
                    } else {
                        self.core.take_undo().unwrap_or_else(|| action.clone())
                    };
                    let remaining = without_conflicts(&action, &conflicts);
                    let kept = replay_count(&remaining);
                    if kept == 0 {
                        // 一项都没处理：这次撤销 / 重做等于没发生，动作回到原栈等用户下次决定。
                        if redo {
                            self.core.restore_redo(action);
                        } else {
                            self.core.restore_undo(action);
                        }
                        self.notice = Some(tr_args("已跳过 {count} 个同名项目，没有可处理的项", &[("count", &total.to_string())]));
                        return;
                    }
                    // 另一侧的历史只能记真正处理过的那几项（被跳过的路径上是用户自己的文件）。
                    if redo {
                        self.core.finish_partial_replay(&action, true, Some(remaining.clone()), None);
                    } else {
                        self.core.adjust_redo(remaining.clone());
                    }
                    let description = remaining.description();
                    let skipped = total.saturating_sub(kept).to_string();
                    if redo {
                        self.run_redo(remaining, context);
                    } else {
                        self.run_undo(remaining, context);
                    }
                    // 覆盖 `run_undo` / `run_redo` 写的通用提示：这里还要说清跳过了几个。
                    self.pending_notice = Some(tr_args(
                        if redo {
                            "已跳过 {count} 个同名项目，已重做：{description}"
                        } else {
                            "已跳过 {count} 个同名项目，已撤销：{description}"
                        },
                        &[("count", &skipped), ("description", &description)],
                    ));
                }
                // 「取消」：动作一直在栈里，什么都不用做。
                _ => {}
            }
            return;
        }
        if result != ContentDialogResult::Primary {
            self.dialog = None;
            return;
        }
        // 主按钮理论上只有合法时才可点；这里保底再校验一次。
        if self.dialog_error().is_some() {
            return;
        }
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        if let DialogKind::RenameVolume { target, .. } = dialog.kind {
            context.spawn_background(move |_| {
                let error = target
                    .set_label(&dialog.draft)
                    .err()
                    .map(|error| tr_args("修改卷标失败：{error}", &[("error", &error.to_string())]));
                Msg::OpDone {
                    refresh: error.is_none(),
                    clear_clipboard: false,
                    error,
                    undo: None,
                }
            });
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用").to_string());
            return;
        };
        let name = dialog.draft;
        let owner = self.hwnd;
        match dialog.kind {
            DialogKind::NewShortcut { parent, tab } => {
                if self.core.tabs.active_id() != tab
                    || self.current_path().as_deref() != Some(parent.as_path())
                    || !self.core.command_state(CommandId::NewFolder).enabled
                {
                    self.notice = Some(tr("位置已变化，请重新新建快捷方式").to_string());
                    return;
                }
                let Some(target) = shortcut_target(&name) else {
                    return;
                };
                let destination = EntryId::from(parent.as_path());
                // 目标可能在网络共享上，存在性校验与写入一并交给 Shell 线程。
                context.spawn_background(move |_| {
                    let result = host
                        .create_shortcuts(&[EntryId::from(target)], &destination)
                        .and_then(|paths| {
                            paths
                                .first()
                                .and_then(|path| path.file_name())
                                .map(|name| name.to_string_lossy().into_owned())
                                .ok_or_else(|| {
                                    PortError::Io(tr("Shell 未返回快捷方式文件名").to_string())
                                })
                        });
                    Msg::ShortcutCreated { parent, tab, result }
                });
            }
            DialogKind::NewFolderWithSelection { parent, items } => {
                let dir = parent;
                let names: Vec<String> = items
                    .iter()
                    .filter_map(|id| {
                        id.as_path()
                            .and_then(|path| path.file_name())
                            .map(|name| name.to_string_lossy().into_owned())
                    })
                    .collect();
                if names.len() != items.len() || names.is_empty() {
                    self.notice = Some(tr("选中的项目里含有虚拟位置，无法移入新文件夹").to_string());
                    return;
                }
                let folder_path = dir.join(&name);
                let dest = EntryId::from_path(Arc::from(folder_path.as_path()));
                self.pending_select = Some(name.clone());
                let undo = UndoAction::MoveIntoNewFolder {
                    parent: dir.clone(),
                    folder: name.clone(),
                    names,
                };
                context.spawn_background(move |_| {
                    let parent_id = EntryId::from_path(Arc::from(dir.as_path()));
                    let error = match host.operate_with_owner(
                        owner,
                        FileOp::NewFolder {
                            parent: parent_id,
                            name: name.clone(),
                        },
                    ) {
                        Err(error) => Some(file_operation_notice("新建", &error)),
                        Ok(_) => host
                            .operate_with_owner(
                                owner,
                                FileOp::Move {
                                    items,
                                    dest,
                                    rename_on_collision: false,
                                },
                            )
                            .err()
                            .map(|error| file_operation_notice("移动", &error)),
                    };
                    let undo = error.is_none().then_some(undo);
                    Msg::OpDone {
                        refresh: true,
                        clear_clipboard: false,
                        error,
                        undo,
                    }
                });
            }
            DialogKind::NewFolder => {
                let Some(parent) = self.core.tabs.active().map(|tab| tab.location.clone()) else {
                    return;
                };
                // 新建完把这一项选中（原生同款），否则用户还要在一屏里自己找。
                self.pending_select = Some(name.clone());
                // 原生 `Ctrl+Z` 能撤掉刚建的文件夹；撤销时移进回收站，重做再建同名空目录。
                let undo = parent.as_path().map(|dir| UndoAction::CreateFolder {
                    parent: dir.to_path_buf(),
                    name: name.clone(),
                });
                context.spawn_background(move |_| {
                    let error = host
                        .operate_with_owner(owner, FileOp::NewFolder { parent, name })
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
            DialogKind::Rename { item, original } => {
                let undo = local_rename_undo(&item, &original, &name);
                let in_listing = item.as_path().and_then(Path::parent).is_some_and(|parent| {
                    self.current_path().is_some_and(|current| same_path(&current, parent))
                });
                if in_listing {
                    self.pending_select = Some(name.clone());
                }
                context.spawn_background(move |_| {
                    let error = host
                        .operate_with_owner(
                            owner,
                            FileOp::Rename {
                                item,
                                new_name: name,
                            },
                        )
                        .err()
                        .map(|error| file_operation_notice("重命名", &error));
                    Msg::OpDone {
                        refresh: true,
                        clear_clipboard: false,
                        error,
                        undo,
                    }
                });
            }
            // 清空回收站 / 选择详细信息在 `finish_dialog` 里已经处理掉，这里不可能遇到；
            // 兜底写成空操作，避免将来新增对话框时被误建成文件。
            DialogKind::EmptyRecycleBin { .. }
            | DialogKind::RestoreAll { .. }
            | DialogKind::CompressArchive { .. }
            | DialogKind::Columns { .. }
            | DialogKind::Gallery { .. }
            | DialogKind::RestoreConflict { .. }
            | DialogKind::ForceDisconnect { .. }
            | DialogKind::MapDrive { .. } => {}
            DialogKind::RecycleDelete { items, .. } => {
                self.recycle_items(items, context);
            }
            DialogKind::PermanentDelete { items, count } => {
                let title = tr_args("正在删除 {count} 个项目", &[("count", &count.to_string())]);
                let work: FileOpWork = Box::new(move |host, sink, abort| {
                    let error = host
                        .operate_with_progress(
                            owner,
                            FileOp::Delete {
                                items,
                                permanent: true,
                            },
                            sink,
                            abort,
                        )
                        .err()
                        .map(|error| file_operation_notice("删除", &error));
                    Msg::OpDone {
                        refresh: true,
                        clear_clipboard: false,
                        error,
                        undo: None,
                    }
                });
                self.enqueue_file_op(title, work, context);
            }
            // 上面已经提前返回；这里保留分支让枚举保持穷尽。
            DialogKind::Properties { .. }
            | DialogKind::Shortcuts
            | DialogKind::Share { .. }
            | DialogKind::Settings { .. }
            | DialogKind::RenameVolume { .. }
            | DialogKind::Conflict { .. }
            | DialogKind::BatchRename { .. }
            | DialogKind::BatchReport { .. }
            | DialogKind::Duplicates { .. }
            | DialogKind::DuplicatePermanentDelete { .. }
            | DialogKind::Workspaces { .. }
            | DialogKind::WorkspaceDeleteConfirm { .. }
            | DialogKind::WorkspaceRestoreConfirm { .. }
            | DialogKind::Activity
            | DialogKind::Hashes { .. }
            | DialogKind::DataStreams { .. }
            | DialogKind::FlattenFolder { .. } => {}
        }
    }
}

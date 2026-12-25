//! 文件操作：复制粘贴、删除、撤销、对话框、剪贴板监听。
//!
//! 从 `explorer::mod` 的 `update` 机械切出：只换文件边界，行为不变。
use crate::explorer::*;

impl ExplorerView {
    pub(in crate::explorer) fn update_file_ops(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::RenameDraft(text) => {
                if let Some(rename) = &mut self.rename {
                    rename.draft = text;
                }
            }
            Msg::RenameSubmit => self.commit_inline_rename(context),
            Msg::RenameBatchDone { dir, tab, history, result } => {
                self.finish_batch_rename(dir, tab, history, result, context);
            }
            Msg::RenameCancel => {
                if self.rename.take().is_some() {
                    self.bump_rows();
                }
            }
            Msg::RenameBoxPressed => self.press_in_rename_box = true,
            Msg::FocusRenameEditor { attempt } => self.focus_rename_editor(attempt, context),
            Msg::BatchRename => self.begin_batch_tools(),
            Msg::BatchEdit(edit) => self.edit_batch(edit),
            Msg::BatchDone {
                dir,
                tab,
                action,
                destination,
                report,
                attribute_changes,
            } => {
                self.finish_batch(
                    dir,
                    tab,
                    action,
                    destination,
                    crate::explorer::batch_rename::BatchOutcome {
                        report,
                        attribute_changes,
                    },
                    context,
                );
            }
            Msg::Undo => self.undo_last(context),
            Msg::MapDrive => self.begin_map_drive(),
            Msg::MapDriveEdit(edit) => self.edit_map_drive(edit),
            Msg::MapDriveBrowse => self.browse_map_drive(context),
            Msg::MapDriveBrowsed { path, error } => {
                if let Some(error) = error {
                    self.notice = Some(tr_args("浏览失败：{error}", &[("error", &error.to_string())]));
                }
                if let Some(path) = path {
                    if let Some(dialog) = &mut self.dialog {
                        if let DialogKind::MapDrive { draft, .. } = &mut dialog.kind {
                            draft.remote = path;
                        }
                    }
                    // 文本框是自己持有内容的：只改草稿不会更新已挂载的输入框，
                    // 要重绘一次让它按新草稿重建。
                    self.bump_rows();
                }
            }
            Msg::DisconnectDone {
                drive,
                error,
                in_use,
            } => {
                // 有打开的文件：不直接报错，先问一句（原生同款）。
                if in_use {
                    self.dialog = Some(DialogState {
                        kind: DialogKind::ForceDisconnect { drive },
                        draft: String::new(),
                    });
                    self.notice = Some(tr_args(
                        "{drive}: 有打开的文件或程序在使用",
                        &[("drive", &drive.to_ascii_uppercase().to_string())],
                    ));
                    return;
                }
                // 成功断开才刷新；不能用提示文案判断，英文界面下前缀对不上。
                let disconnected = error.is_none();
                self.notice = match error {
                    Some(error) => Some(error),
                    None => Some(tr_args("已断开 {drive}:", &[("drive", &drive.to_ascii_uppercase().to_string())])),
                };
                if disconnected {
                    let _ = context.sender().send(Msg::Refresh);
                }
            }
            Msg::MapDriveDone { drive, error } => {
                let mapped = drive.is_some() && error.is_none();
                self.notice = match (drive, error) {
                    (_, Some(error)) => Some(error),
                    (Some(drive), None) => Some(tr_args("已映射到 {drive}", &[("drive", &drive_label(drive))])),
                    // 成功但拿不到盘符：不该发生（自动挑选也一定返回一个字母）。
                    (None, None) => None,
                };
                if mapped {
                    // 新盘符要出现在「此电脑」与导航里：重载当前目录顺带刷盘符列表。
                    let _ = context.sender().send(Msg::Refresh);
                }
            }
            Msg::Redo => self.redo_last(context),
            Msg::TransferTo(mode) => self.pick_transfer_target(mode, context),
            Msg::TransferTarget {
                mode,
                items,
                target,
            } => match target {
                Ok(Some(path)) => self.run_transfer(mode, items, path, context),
                Ok(None) => {}
                Err(error) => self.notice = Some(tr_args("选择目标文件夹失败：{error}", &[("error", &error.to_string())])),
            },
            Msg::EditSelected => self.edit_selected(context),
            Msg::Refresh => {
                if self.core.is_searching() {
                    self.refresh_search(context);
                } else {
                    self.reload(context);
                }
                // 常用文件夹与盘符都会随使用变化；F5 顺便重新问一次系统。
                self.drives = drives();
                if !self.is_home() {
                    self.load_quick_access(context);
                    self.refresh_recent_files(context);
                    self.refresh_file_favorites(context);
                }
                self.load_this_pc_places(context);
                self.load_nav_icons(context);
            }
            Msg::Clip(mode) => self.copy_to_clipboard(mode, context),
            Msg::Paste => self.paste(context),
            Msg::VirtualPasteDone { folder, result } => match result {
                Ok(()) => {
                    self.notice = Some(tr("已交给 Windows 粘贴").to_string());
                    if self.core.active_location().as_deref() == Some(&folder) {
                        self.reload(context);
                    }
                }
                Err(error) => self.notice = Some(file_operation_notice("粘贴", &error)),
            },
            Msg::OpenWith => self.open_with(context),
            Msg::OpenWithDone(result) => match result {
                Ok(()) | Err(PortError::Cancelled) => {},
                Err(PortError::Unsupported(_)) => {
                    self.notice = Some(tr("系统未为所选项目提供「打开方式」").to_string());
                }
                Err(error) => self.notice = Some(tr_args("打开「打开方式」失败：{error}", &[("error", &error.to_string())])),
            },
            Msg::OpenPath(path) => self.open_path(path, context),
            Msg::FileOpened { path, error, recent_at, missing } => {
                self.handle_file_opened(path, error, recent_at, missing, context);
            }
            Msg::Compress => self.compress_selection(cabin_core::archive::ArchiveFormat::Zip, context),
            Msg::CompressArchive(format) => self.compress_selection(format, context),
            Msg::CompressArchiveOptions => self.begin_archive_options(context),
            Msg::ArchiveFormatChanged(format) => self.set_archive_format(format),
            Msg::ArchiveLevelChanged(level) => self.set_archive_level(level),
            Msg::TransferChecked { op, conflicts } => {
                let conflicts = match conflicts {
                    Ok(conflicts) => conflicts,
                    Err(error) => {
                        self.notice = Some(tr_args("无法检查目标中的同名项目：{error}", &[("error", &error.to_string())]));
                        return;
                    }
                };
                if conflicts.is_empty() {
                    self.execute_transfer(op, context);
                } else {
                    // 有冲突时撤销记录按"整批原名"写的，跳过 / 改名后都不再准确，
                    // 宁可不记也不能让 Ctrl+Z 去删一个不该删的项。
                    self.dialog = Some(DialogState {
                        kind: DialogKind::Conflict { op, conflicts },
                        draft: String::new(),
                    });
                }
            }
            Msg::UndoFailed {
                action,
                redo,
                message,
            } => {
                // 动作放回原栈：这次撤销 / 重做等于没发生，另一侧不该留下可执行的记录。
                if redo {
                    self.core.restore_redo(action);
                } else {
                    self.core.restore_undo(action);
                }
                self.pending_notice = None;
                self.notice = Some(message);
                // 多项操作中止前可能已经更改了目录。
                self.reload(context);
            }
            Msg::Delete => self.delete_selection(context),
            Msg::NewFolder => self.begin_new_folder(),
            Msg::CreateFolderWithSelection => self.begin_new_folder_with_selection(),
            Msg::Rename => self.begin_rename(context),
            Msg::DialogDraft(text) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.draft = text;
                }
            }
            Msg::DialogClosed(result) => self.finish_dialog(result, context),
            Msg::ClipboardWritten { error } => {
                if let Some(error) = error {
                    self.notice = Some(tr_args("写入剪贴板失败：{error}", &[("error", &error.to_string())]));
                    // 拒绝不受支持的虚拟选区不会覆盖此前的系统剪贴板。
                    let _ = context.sender().send(Msg::ClipboardChanged);
                } else {
                    self.notice = None;
                }
            }
            Msg::ClipboardRead(content) => {
                // 只接受启动阶段的结果：用户已经自己复制过的话，后到的旧内容不能覆盖。
                if self.core.clipboard.is_none() {
                    self.core.clipboard = content;
                    self.bump_rows();
                }
            }
            Msg::ClipboardChanged => {
                // 具体内容在后台读：监听线程只负责说"变了"。
                if let Some(host) = self.shell.clone() {
                    context.spawn_background(move |_| {
                        Msg::ClipboardUpdated(host.clipboard_get().ok().flatten())
                    });
                }
            }
            Msg::ClipboardUpdated(content) => {
                if self.core.clipboard != content {
                    self.core.clipboard = content;
                    // 剪切态影响行外观（置灰）。
                    self.bump_rows();
                }
            }
            Msg::CopyPath => self.copy_paths(context),
            Msg::PasteShortcut => self.paste_shortcut(context),
            Msg::ShortcutCreated { parent, tab, result } => match result {
                Ok(name) => {
                    self.notice = Some(tr_args("已创建 {name}", &[("name", &name)]));
                    if self.core.tabs.active_id() == tab
                        && self.current_path().as_deref() == Some(parent.as_path())
                        && !self.core.is_searching()
                    {
                        self.pending_select = Some(name);
                        self.reload(context);
                    }
                }
                Err(error) => self.notice = Some(file_operation_notice("创建快捷方式", &error)),
            },
            Msg::ShortcutDropDone(result) => self.finish_drop_shortcuts(result, None, context),
            Msg::ShortcutReplayDone { action, redo, result } => {
                self.shortcut_replay_running = false;
                self.finish_drop_shortcuts(result, Some((action, redo)), context);
            }
            Msg::NewItemMenu => self.new_item_menu(context),
            Msg::RestoreFromRecycle { all } => self.restore_from_recycle(all, context),
            Msg::RecycleRestored(result) => {
                self.notice = Some(match result {
                    Ok(count) => tr_args("已还原 {count} 个项目", &[("count", &count.to_string())]),
                    Err(error) => file_operation_notice("还原", &error),
                });
                if self.core.is_recycle_bin() {
                    self.reload(context);
                }
            }
            Msg::EmptyRecycleBin => self.begin_empty_recycle_bin(),
            Msg::SetWallpaper => self.set_wallpaper(context),
            Msg::RunAsAdmin => self.run_as_admin_selected(context),
            Msg::TroubleshootCompatibility => self.troubleshoot_compatibility(context),
            Msg::TroubleshootDone(result) => {
                self.notice = result
                    .err()
                    .map(|error| tr_args("无法打开兼容性疑难解答：{error}", &[("error", &error.to_string())]));
            }
            Msg::SystemTask(task) => self.run_system_task(task, context),
            Msg::OpDone {
                refresh,
                clear_clipboard,
                error,
                undo,
            } => {
                // 只记真正成功的操作；失败的进撤销栈会让 Ctrl+Z 变成"随机破坏"。
                if error.is_none() {
                    if let Some(action) = undo {
                        self.core.record_undo(action);
                    }
                }
                let pending = self.pending_notice.take();
                if error.is_some() {
                    // 操作没成功：不会有新项出现，别让下一次 `Loaded` 去选一个不存在的东西。
                    self.pending_select = None;
                }
                self.notice = error.or(pending);
                if clear_clipboard {
                    let _ = context.sender().send(Msg::ClipboardChanged);
                }
                if refresh {
                    self.reload(context);
                }
            }
            Msg::CancelOp => {
                // 没有在跑的操作时静默：Esc 在别的场景另有归属，这里不该抢。
                if let Some(op) = &self.running_op {
                    op.cancel.cancel();
                    self.notice = Some(tr(op.label).to_string());
                    self.bump_rows();
                }
                self.cancel_file_op();
            }
            Msg::FileOpProgress { id, done, total } => self.file_op_progress(id, done, total),
            Msg::FileOpItemDone { id, name } => self.file_op_item_done(id, name),
            Msg::FileOpFinished { id } => self.file_op_finished(id, context),
            Msg::ArchiveDone { parent, tab, file_name, result } =>
                self.finish_archive(parent, tab, file_name, result, context),
            Msg::ArchiveProgress(progress) => {
                // `tar.exe -v` 逐条把条目名写出来；shell-win 已按控制台代码页解码，
                // 这里只管把「已写入几条 + 当前文件」合并进进度卡。
                if let Some(op) = self.running_op.as_mut() {
                    op.entries = op.entries.max(progress.entries);
                    if !progress.current.is_empty() {
                        op.current = progress.current;
                    }
                }
                // 已经按过 Esc 时不要用迟到的条目数盖掉「正在取消压缩…」。
                if self.running_op.as_ref().is_some_and(|op| !op.cancel.is_cancelled()) {
                    self.notice = self.archive_progress_notice();
                }
            }
            Msg::ArchiveExtractDone { parent, tab, outcome } =>
                self.finish_archive_extract(parent, tab, outcome, context),
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_file_ops 收到不属于本域的消息"),
        }
    }

}

mod create;
mod delete;
mod dialogs;
mod open;
mod recycle;
mod transfer;
mod undo;

fn shortcut_target(input: &str) -> Option<PathBuf> {
    breadcrumb::parse_input(input).filter(|path| path.is_absolute())
}

/// 用户关闭 Shell 对话框后，状态栏沿用取消文案。
///
/// `action` 是**词典键**（"复制" / "删除"…），由本函数负责翻译。调用方不要先 `tr`
/// 一遍再传进来：那样这里查不到词条，同一个动作在两条提示里会一个翻译一个不翻译。
pub(in crate::explorer) fn file_operation_notice(action: &str, error: &PortError) -> String {
    let action = tr(action);
    if error.is_cancelled() {
        tr_args("已取消{action}", &[("action", action)])
    } else {
        tr_args(
            "{action}失败：{error}",
            &[("action", action), ("error", &error.to_string())],
        )
    }
}

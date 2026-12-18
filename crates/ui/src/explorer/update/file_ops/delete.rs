use super::*;

impl ExplorerView {
    /// 用 `edit` 谓词打开选中项（没有注册编辑器的类型会在状态栏提示）。
    pub(in crate::explorer) fn edit_selected(&mut self, context: &ComponentContext<Self>) {
        let Some(item) = self.core.single_selected().map(|entry| entry.id.clone()) else {
            self.notice = Some(tr("编辑只支持单个文件").to_string());
            return;
        };
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法编辑").to_string());
            return;
        };
        context.spawn_background(move |_| {
            let error = host
                .open_with(&item, "edit")
                .err()
                .map(|error| tr_args("编辑失败：{error}", &[("error", &error.to_string())]));
            Msg::OpDone {
                refresh: false,
                clear_clipboard: false,
                error,
                undo: None,
            }
        });
    }
    /// 删除到回收站（可撤销）。永久删除走 [`Self::begin_permanent_delete`] 的确认框。
    pub(in crate::explorer) fn delete_selection(&mut self, context: &ComponentContext<Self>) {
        // 回收站里没有"再进一次回收站"：原生把 `Delete` 当作永久删除并先弹确认框。
        // 压缩包 / MTP / 库这类虚拟位置同样没有回收站，Shell 会直接永久删除，
        // 所以也先走确认框（`IFileOperation::DeleteItem` 实测可用）。
        if self.core.folder_kind() == FolderKind::RecycleBin
            || self.core.command_context().virtual_writable
        {
            self.begin_permanent_delete();
            return;
        }
        let items = self.core.selected_ids();
        if items.is_empty() {
            return;
        }
        // 「显示回收确认」：原生 Delete 下拉里的开关，打开后主按钮也先问一句。
        if self.core.settings.delete_confirm {
            let count = items.len();
            self.dialog = Some(DialogState {
                kind: DialogKind::RecycleDelete { items, count },
                draft: String::new(),
            });
            return;
        }
        self.recycle_items(items, context);
    }
    /// 把一批项目移入回收站（记录撤销、排后台文件操作队列）。
    pub(in crate::explorer) fn recycle_items(
        &mut self,
        items: Vec<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        let count = items.len();
        if self.shell.is_none() {
            self.notice = Some(tr("Shell 线程不可用，无法删除").to_string());
            return;
        }
        // 进度由自绘进度卡片显示；状态栏只在完成后报结果。
        self.pending_notice = Some(tr_args("已删除 {count} 个项目", &[("count", &count.to_string())]));
        // 撤销记录必须在删除前算：删完原路径就不存在了。
        let undo = delete_undo(&items);
        let owner = self.hwnd;
        let title = tr_args("正在删除 {count} 个项目", &[("count", &count.to_string())]);
        let work: FileOpWork = Box::new(move |host, sink, abort| {
            let error = host
                .operate_with_progress(
                    owner,
                    FileOp::Delete {
                        items,
                        permanent: false,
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
                undo,
            }
        });
        self.enqueue_file_op(title, work, context);
    }
}

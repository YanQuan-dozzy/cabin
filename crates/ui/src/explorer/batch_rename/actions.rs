use super::*;

impl ExplorerView {
    /// 选择项是否都在当前普通本地文件夹里。批量工具对 1 项也开放（查找替换有意义）。
    pub(super) fn batch_tools_dir(&self) -> Option<PathBuf> {
        if self.core.selection.is_empty() || self.core.is_searching() {
            return None;
        }
        let first = self.core.selection.iter().next().and_then(|index| self.core.entry(index))?;
        let path = first.id.as_path()?;
        let dir = self.current_path()?;
        (is_local_file_path(path) && path.parent().is_some_and(|parent| same_path(parent, &dir)))
            .then_some(dir)
    }

    pub(in crate::explorer) fn batch_tools_enabled(&self) -> bool {
        self.batch_tools_dir().is_some()
    }

    pub(in crate::explorer) fn begin_batch_tools(&mut self) {
        let Some(dir) = self.batch_tools_dir() else {
            self.notice = Some(tr("批量重命名需要同一普通本地文件夹中的项目").to_string());
            return;
        };
        let mut selection: Vec<_> = self
            .core
            .selection
            .iter()
            .filter_map(|index| {
                let entry = self.core.entry(index)?;
                let visual = self.visual_index_of_entry(index)?;
                let path = entry.id.as_path()?;
                if !path.parent().is_some_and(|parent| same_path(parent, &dir)) {
                    return None;
                }
                let name = path.file_name()?.to_str()?.to_owned();
                Some((
                    visual,
                    BatchItem {
                        name,
                        is_dir: entry.is_dir,
                        size: entry.size,
                        modified: entry.mtime,
                        attrs: entry.attrs,
                    },
                ))
            })
            .collect();
        if selection.len() != self.core.selection.len() {
            self.notice = Some(tr("所选项目不在同一普通本地文件夹中").to_string());
            return;
        }
        selection.sort_unstable_by_key(|(visual, _)| *visual);
        let items: Vec<BatchItem> = selection.into_iter().map(|(_, item)| item).collect();
        let existing = match std::fs::read_dir(&dir) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .collect(),
            Err(error) => {
                self.notice = Some(tr_args(
                    "无法读取当前文件夹：{error}",
                    &[("error", &error.to_string())],
                ));
                return;
            }
        };
        self.dialog = Some(DialogState {
            kind: DialogKind::BatchRename {
                state: Box::new(BatchRenameState::new(dir, items, existing)),
            },
            draft: String::new(),
        });
        self.notice = None;
    }

    pub(in crate::explorer) fn edit_batch(&mut self, edit: BatchEdit) {
        let Some(DialogState { kind: DialogKind::BatchRename { state }, .. }) = &mut self.dialog else {
            return;
        };
        state.apply(edit);
    }

    /// 开始逐项执行。放到后台线程：Shell 调用会阻塞，不能占着 UI 线程。
    pub(in crate::explorer) fn start_batch(&mut self, state: Box<BatchRenameState>, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用").to_string());
            return;
        };
        let preview = state.preview.clone();
        let action = state.action();
        if let Some(error) = state.regex_error.clone() {
            self.notice = Some(error);
            return;
        }
        if preview.executable_count() == 0 {
            self.notice = Some(tr("没有可执行的批量操作").to_string());
            return;
        }
        let dir = state.dir.clone();
        let destination = match &action {
            BatchAction::Move { destination } => Some(destination.clone()),
            _ => None,
        };
        let initial_attrs: HashMap<String, FileAttrs> = state
            .items
            .iter()
            .map(|item| (item.name.clone(), item.attrs))
            .collect();
        let kind = state.action;
        let cancel = CancelToken::new();
        self.batch_rename_running = true;
        self.running_op = Some(RunningOp {
            cancel: cancel.clone(),
            entries: 0,
            current: String::new(),
            label: "正在取消批量操作…",
        });
        self.notice = Some(tr_args(
            "正在执行批量操作，共 {count} 项…（Esc 取消）",
            &[("count", &preview.executable_count().to_string())],
        ));
        let owner = self.hwnd;
        let tab = self.core.tabs.active_id();
        context.spawn_background(move |_| {
            let mut executor = ShellBatchExecutor {
                host,
                owner,
                dir: dir.clone(),
                initial_attrs,
                attribute_changes: Vec::new(),
            };
            let report = batch_rule::execute(&preview, &action, &mut executor, &cancel);
            Msg::BatchDone {
                dir,
                tab,
                action: kind,
                destination,
                report,
                attribute_changes: executor.attribute_changes,
            }
        });
    }

    pub(in crate::explorer) fn finish_batch(
        &mut self,
        dir: PathBuf,
        tab: Option<TabId>,
        action: BatchActionKind,
        destination: Option<PathBuf>,
        outcome: BatchOutcome,
        context: &ComponentContext<Self>,
    ) {
        let BatchOutcome {
            report,
            attribute_changes,
        } = outcome;
        self.batch_rename_running = false;
        self.running_op = None;
        self.notice = Some(tr_args("批量操作：{summary}", &[("summary", &report.summary())]));

        // 撤销只记真正成功的项：改名按实际改写结果、移动按实际目标目录、属性逐项记前后位。
        match action {
            BatchActionKind::Rename => {
                let changes: Vec<RenameChange> = report
                    .done
                    .iter()
                    .filter(|(from, to)| from != to)
                    .map(|(from, to)| RenameChange { from: from.clone(), to: to.clone() })
                    .collect();
                if let Some(action) = batch_action(&dir, changes) {
                    self.core.record_undo(action);
                }
            }
            BatchActionKind::Move => {
                if let Some(destination) = destination.filter(|_| !report.done.is_empty()) {
                    self.core.record_undo(UndoAction::Move {
                        from: dir.clone(),
                        to: destination,
                        names: report.done.iter().map(|(from, _)| from.clone()).collect(),
                    });
                }
            }
            BatchActionKind::Attributes => {
                if !attribute_changes.is_empty() {
                    self.core.record_undo(UndoAction::Attributes { changes: attribute_changes });
                }
            }
        }

        if !report.failures.is_empty() {
            self.dialog = Some(DialogState {
                kind: DialogKind::BatchReport {
                    summary: report.summary(),
                    failures: report.failures.clone(),
                },
                draft: String::new(),
            });
        }

        let still_showing_folder = self.core.tabs.active_id() == tab
            && !self.core.is_searching()
            && self.current_path().is_some_and(|current| same_path(&current, &dir));
        if still_showing_folder && !report.done.is_empty() {
            if action == BatchActionKind::Rename {
                self.pending_reveal = report
                    .done
                    .iter()
                    .map(|(_, to)| dir.join(to))
                    .collect();
            }
            self.reload(context);
        }
    }
}

impl ExplorerView {
    pub(in crate::explorer) fn rename_enabled(&self) -> bool {
        !self.batch_rename_running
            && (self.core.command_state(CommandId::Rename).enabled || self.batch_rename_dir().is_some())
    }

    pub(super) fn batch_rename_dir(&self) -> Option<PathBuf> {
        if self.core.selection.len() < 2 || self.core.is_searching() {
            return None;
        }
        let first = self.core.selection.iter().next().and_then(|index| self.core.entry(index))?;
        let path = first.id.as_path()?;
        let dir = self.current_path()?;
        (is_local_file_path(path) && path.parent().is_some_and(|parent| same_path(parent, &dir)))
            .then_some(dir)
    }

    pub(in crate::explorer) fn begin_batch_rename(&mut self, context: &ComponentContext<Self>) {
        let Some(dir) = self.batch_rename_dir() else {
            self.notice = Some(tr("批量重命名需要同一普通本地文件夹中的项目").to_string());
            return;
        };
        let mut selection: Vec<_> = self.core.selection.iter().filter_map(|index| {
            let visual = self.visual_index_of_entry(index)?;
            let entry = self.core.entry(index)?;
            let path = entry.id.as_path()?;
            if !path.parent().is_some_and(|parent| same_path(parent, &dir)) {
                return None;
            }
            let name = path.file_name()?.to_str()?.to_owned();
            Some((visual, index, name, entry.is_dir))
        }).collect();
        if selection.len() != self.core.selection.len() {
            self.notice = Some(tr("所选项目不在同一普通本地文件夹中").to_string());
            return;
        }
        selection.sort_unstable_by_key(|(visual, _, _, _)| *visual);
        let Some((_, index, name, is_dir)) = selection.iter()
            .find(|(_, index, _, _)| Some(*index) == self.core.selection.primary())
            .or_else(|| selection.first()) else { return };
        let Some(entry) = self.core.entry(*index) else { return };
        let stem = if *is_dir { name } else { naming::split_extension(name).0 };
        self.rename = Some(InlineRename {
            index: *index,
            item: entry.id.clone(),
            original: stem.to_owned(),
            draft: stem.to_owned(),
            select: rename_selection_len(stem, false),
            batch: Some(BatchRenameDraft {
                dir,
                sources: selection.into_iter().map(|(_, _, name, is_dir)| (name, is_dir)).collect(),
            }),
        });
        self.notice = None;
        self.bump_rows();
        self.queue_rename_focus(context, 0);
    }

    pub(in crate::explorer) fn submit_batch_rename(
        &mut self,
        draft: BatchRenameDraft,
        stem: String,
        context: &ComponentContext<Self>,
    ) {
        self.bump_rows();
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用").to_string());
            return;
        };
        self.run_batch_rename(
            draft.dir, RenameBatchRequest::Numbered { stem, sources: draft.sources },
            BatchRenameHistory::New, host, context,
        );
    }

    pub(in crate::explorer) fn replay_batch_rename(
        &mut self,
        dir: PathBuf,
        changes: Vec<RenameChange>,
        original: UndoAction,
        redo: bool,
        host: ShellHost,
        context: &ComponentContext<Self>,
    ) {
        let history = if redo { BatchRenameHistory::Redo(original) } else { BatchRenameHistory::Undo(original) };
        self.run_batch_rename(dir, RenameBatchRequest::Exact(changes), history, host, context);
    }

    pub(super) fn run_batch_rename(
        &mut self,
        dir: PathBuf,
        request: RenameBatchRequest,
        history: BatchRenameHistory,
        host: ShellHost,
        context: &ComponentContext<Self>,
    ) {
        self.batch_rename_running = true;
        let owner = self.hwnd;
        let tab = self.core.tabs.active_id();
        context.spawn_background(move |_| {
            let result = host.rename_batch(owner, dir.clone(), request);
            Msg::RenameBatchDone { dir, tab, history, result }
        });
    }

    pub(in crate::explorer) fn finish_batch_rename(
        &mut self,
        dir: PathBuf,
        tab: Option<TabId>,
        history: BatchRenameHistory,
        result: Result<RenameBatchReport, PortError>,
        context: &ComponentContext<Self>,
    ) {
        self.batch_rename_running = false;
        let report = result.unwrap_or_else(|error| RenameBatchReport { error: Some(error), ..Default::default() });
        let action = match &history {
            BatchRenameHistory::New => "批量重命名",
            BatchRenameHistory::Undo(_) => "撤销批量重命名",
            BatchRenameHistory::Redo(_) => "重做批量重命名",
        };
        let count = report.completed.len();
        self.notice = match report.error {
            Some(error) if count == 0 => Some(file_operation_notice(action, &error)),
            Some(error) => Some(tr_args(
                "{operation}完成 {count} 项，其余项目未完成（{error}）",
                &[
                    ("operation", tr(action)),
                    ("count", &count.to_string()),
                    ("error", &error.to_string()),
                ],
            )),
            None if count == 0 => Some(tr("项目名称没有变化").to_string()),
            None => Some(tr_args(
                "{operation}完成 {count} 项",
                &[("operation", tr(action)), ("count", &count.to_string())],
            )),
        };

        let still_showing_folder = self.core.tabs.active_id() == tab && !self.core.is_searching()
            && self.current_path().is_some_and(|current| same_path(&current, &dir));
        if still_showing_folder && count > 0 {
            self.pending_reveal = report.completed.iter().map(|change| dir.join(&change.to)).collect();
            self.reload(context);
        }

        match history {
            BatchRenameHistory::New => {
                if let Some(action) = batch_action(&dir, report.completed) {
                    self.core.record_undo(action);
                }
            }
            BatchRenameHistory::Undo(original) => self.finish_batch_replay(original, false, report.completed),
            BatchRenameHistory::Redo(original) => self.finish_batch_replay(original, true, report.completed),
        }
    }

    pub(super) fn finish_batch_replay(&mut self, original: UndoAction, redo: bool, performed: Vec<RenameChange>) {
        let UndoAction::RenameMany { dir, changes } = &original else { return };
        let performed_names: HashSet<_> = performed.iter().map(|change| change.from.as_str()).collect();
        let remaining = changes.iter().filter(|change| {
            !performed_names.contains(if redo { change.from.as_str() } else { change.to.as_str() })
        }).cloned().collect();
        // 撤销按反向顺序调用 Shell。写回重做历史时恢复原始顺序，并使用实际还原的名称。
        let completed = if redo { performed } else { performed.iter().rev().map(RenameChange::reversed).collect() };
        self.core.finish_partial_replay(&original, redo, batch_action(dir, completed), batch_action(dir, remaining));
    }
}

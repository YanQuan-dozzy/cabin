use super::*;

pub(super) fn batch_action(dir: &Path, changes: Vec<RenameChange>) -> Option<UndoAction> {
    (!changes.is_empty()).then(|| UndoAction::RenameMany { dir: dir.to_path_buf(), changes })
}

/// 把 core 的逐项执行接到 Shell 上。
///
/// 每项一次 Shell 调用：慢一点，但一项失败不会把整批带走，失败原因也能落到具体项上
/// （这正是任务要求的「逐项记录、不中断其余项」）。
pub(super) struct ShellBatchExecutor {
    pub(super) host: ShellHost,
    pub(super) owner: isize,
    pub(super) dir: PathBuf,
    pub(super) initial_attrs: HashMap<String, FileAttrs>,
    pub(super) attribute_changes: Vec<AttributeChange>,
}

impl BatchExecutor for ShellBatchExecutor {
    fn rename(&mut self, from: &str, to: &str) -> Result<String, String> {
        let request = RenameBatchRequest::Exact(vec![RenameChange {
            from: from.to_string(),
            to: to.to_string(),
        }]);
        match self.host.rename_batch(self.owner, self.dir.clone(), request) {
            Ok(report) => match report.completed.into_iter().next() {
                Some(change) => Ok(change.to),
                None => Err(report
                    .error
                    .map(|error| error.to_string())
                    .unwrap_or_else(|| tr("Shell 未报告改名结果").to_string())),
            },
            Err(error) => Err(error.to_string()),
        }
    }

    fn move_item(&mut self, from: &str, to: &str) -> Result<(), String> {
        let source = self.dir.join(from);
        let Some(destination) = Path::new(to).parent() else {
            return Err(tr("目标路径没有父目录").to_string());
        };
        self.host
            .operate_with_owner(
                self.owner,
                FileOp::Move {
                    items: vec![EntryId::from_path(Arc::from(source))],
                    dest: EntryId::from_path(Arc::from(destination)),
                    // 预览已经排除同名项；到执行时仍出现同名说明目录被并发改动，
                    // 不能静默覆盖，交给 Shell 报错并落到这一项上。
                    rename_on_collision: false,
                },
            )
            .map_err(|error| error.to_string())
    }

    fn set_attributes(&mut self, name: &str, set: FileAttrs, clear: FileAttrs) -> Result<(), String> {
        let path = self.dir.join(name);
        let id = EntryId::from_path(Arc::from(path.as_path()));
        match self.host.set_attribute_bits(&[id], set.0, clear.0) {
            Ok(1..) => {
                let before = self.initial_attrs.get(name).copied().unwrap_or_default();
                let after = FileAttrs((before.0 | set.0) & !clear.0);
                self.attribute_changes.push(AttributeChange {
                    path,
                    before,
                    after,
                });
                Ok(())
            }
            Ok(_) => Err(tr("没有项目被更改").to_string()),
            Err(error) => Err(error.to_string()),
        }
    }
}

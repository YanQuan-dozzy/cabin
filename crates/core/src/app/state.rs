use super::*;

impl AppCore {
    /// 命令可用性快照。UI 每帧渲染按钮时直接查，避免每个按钮自己算条件。
    pub fn command_context(&self) -> CommandContext {
        let selection_len = self.selection.len();
        let primary = self.selection.primary().and_then(|i| self.entries.get(i));
        CommandContext {
            selection_len,
            selection_count_known: !self.entries.is_empty() || selection_len == 0,
            single_is_dir: primary.is_some_and(|entry| entry.is_dir),
            // M0：只有本地路径视为可写；虚拟位置一律先按不可写处理，宁严不宽。
            location_writable: self
                .active_location()
                .is_some_and(|id| !id.is_known_virtual()),
            // 压缩包 / MTP / 库这类 PIDL 位置没有本地路径，但 Shell 能删除与移出条目；
            // 新建 / 改名没有可用的 Shell 通路（见 `CommandContext::virtual_writable`）。
            virtual_writable: self
                .active_location()
                .is_some_and(|id| matches!(id.as_ref(), EntryId::Pidl(_))),
            virtual_paste_target: self.can_paste_into_virtual_location(),
            clipboard_has_files: self.clipboard.is_some(),
            can_undo: !self.undo.is_empty(),
            can_redo: self.undo.can_redo(),
            // 回收站里「删除」是永久删除：位置本身不可写，但这一条必须单独放行。
            in_recycle_bin: self.folder_kind == FolderKind::RecycleBin,
        }
    }

    pub fn command_state(&self, id: CommandId) -> CommandState {
        id.state(&self.command_context(), self.family)
    }

    /// 记录成功枚举的虚拟位置是否可接收系统粘贴。
    pub fn set_virtual_paste_target(&mut self, location: Option<EntryId>) {
        self.virtual_paste_target = location;
    }

    pub fn can_paste_into_virtual_location(&self) -> bool {
        !self.searching && self.tabs.active().is_some_and(|tab| {
            self.virtual_paste_target.as_ref() == Some(&tab.location)
        })
    }
}

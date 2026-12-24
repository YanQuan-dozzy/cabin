use super::*;

impl AppCore {
    // —— 撤销 ——

    /// 记一次可撤销操作。失败的操作不要记：撤销栈只放已经生效的动作。
    ///
    /// 时间线（`activity`）挂在这里而不是各个调用点：撤销栈是「已经生效的变更」
    /// 的唯一入口，挂在别处早晚会漏掉新增的动作类型（B7）。
    pub fn record_undo(&mut self, action: UndoAction) {
        self.activity.record_undo(&action);
        self.undo.push(action);
    }

    /// 取走最近一条待撤销操作（同时转入重做栈）。
    pub fn take_undo(&mut self) -> Option<UndoAction> {
        self.undo.take_undo()
    }

    /// 下一条待撤销操作（不取走）。
    ///
    /// 撤销前要先看一眼：还原删除时原位置可能已经被占用，那种情况得先弹确认框，
    /// 在用户决定之前不能把动作从栈里拿走。
    pub fn peek_undo(&self) -> Option<&UndoAction> {
        self.undo.peek()
    }

    /// 下一条待重做操作（不取走）。
    ///
    /// 与 `peek_undo` 同一个理由：重做移动 / 复制时目标位置可能已被占用，
    /// 得先问用户，问之前不能让动作离开栈。
    pub fn peek_redo(&self) -> Option<&UndoAction> {
        self.undo.peek_redo()
    }

    /// 替换重做栈顶（撤销删除时选了「跳过」，只还原了一部分）。
    pub fn adjust_redo(&mut self, action: UndoAction) -> bool {
        self.undo.adjust_redo(action)
    }

    /// 按批量文件操作实际完成的部分更新撤销与重做历史。
    pub fn finish_partial_replay(
        &mut self,
        original: &UndoAction,
        redo: bool,
        completed: Option<UndoAction>,
        remaining: Option<UndoAction>,
    ) {
        self.undo.finish_partial_replay(original, redo, completed, remaining);
    }

    /// 取走最近一条待重做操作（同时转回撤销栈）。
    pub fn take_redo(&mut self) -> Option<UndoAction> {
        self.undo.take_redo()
    }

    /// 撤销 / 重做执行失败时把动作放回原栈。
    ///
    /// 返回 `false` 表示对面栈顶已经不是这一条（期间有别的栈操作），动作没有放回——
    /// 调用方据此把这次失败如实报出来，而不是留下"两栈各有一份"的状态。
    pub fn restore_undo(&mut self, action: UndoAction) -> bool {
        self.undo.restore_undo(action)
    }

    pub fn restore_redo(&mut self, action: UndoAction) -> bool {
        self.undo.restore_redo(action)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    /// 下一条撤销的描述，用于状态栏提示。
    pub fn undo_description(&self) -> Option<String> {
        self.undo.peek().map(UndoAction::description)
    }

    /// 下一条重做的描述。
    pub fn redo_description(&self) -> Option<String> {
        self.undo.peek_redo().map(UndoAction::description)
    }
}

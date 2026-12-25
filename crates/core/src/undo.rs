//! 撤销栈。
//!
//! 只记录**能可靠反向执行**的操作，而且只记录本地路径：虚拟位置（MTP / 压缩包）改名后
//! 拿不到新的 `EntryId`，硬记会让撤销作用到错误的项上。
//!
//! ## 删除到回收站怎么撤销
//!
//! 撤销栈只记**原路径**（`UndoAction::Delete`），不记回收站里的临时名：`$R` 名字由系统分配，
//! 同一路径还可能被删过多次。还原时由平台层在各卷的 `$Recycle.Bin` 里按
//! `System.Recycle.DeletedFrom` 找回对应项（见 `shell-win/recycle.rs`），
//! 找不到时明确报错，不让 `Ctrl+Z` 假装成功。

use std::path::PathBuf;

use crate::entry::FileAttrs;
use crate::id::EntryId;
use crate::naming::RenameChange;

/// 已创建的快捷方式及其实际落盘身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutChange {
    pub target: EntryId,
    pub path: PathBuf,
    pub stamp: ShortcutFileStamp,
}

/// 拒绝撤销已经被替换或编辑的快捷方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutFileStamp {
    pub volume: u32,
    pub file: u64,
    pub created: u64,
    pub modified: u64,
}

/// 批量属性修改的一项：路径、修改前与修改后的属性位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeChange {
    pub path: PathBuf,
    pub before: FileAttrs,
    pub after: FileAttrs,
}

impl AttributeChange {
    /// 从一端走到另一端需要置位 / 清除的掩码；`redo` 为真表示 before → after。
    pub fn masks(&self, redo: bool) -> (u32, u32) {
        let (from, to) = if redo {
            (self.before.0, self.after.0)
        } else {
            (self.after.0, self.before.0)
        };
        (to & !from, from & !to)
    }
}

/// 一条可撤销的操作。全部基于本地路径，UI 层负责翻译成 Shell 文件操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoAction {
    /// 重命名：`dir` 是所在目录，`from` 是原名，`to` 是现名。
    Rename {
        dir: PathBuf,
        from: String,
        to: String,
    },
    /// 批量改名只记录系统确认已改名的项目。
    RenameMany { dir: PathBuf, changes: Vec<RenameChange> },
    /// 创建快捷方式，撤销时仅移除实际落盘的 .lnk。
    CreateShortcuts { changes: Vec<ShortcutChange> },
    /// 移动：把这些名字从 `to` 移回 `from`。
    Move {
        from: PathBuf,
        to: PathBuf,
        names: Vec<String>,
    },
    /// 复制：撤销时删除 `to` 下新建的这些名字（进回收站，误删还能找回），
    /// 重做时从 `from` 再复制一遍——所以源目录也必须记下来。
    Copy {
        from: PathBuf,
        to: PathBuf,
        names: Vec<String>,
    },
    /// 删除到回收站：`items` 是删除前的完整路径。
    ///
    /// 撤销＝从回收站按原路径找回；重做＝把找回的项再删一次。**永久删除（Shift+Delete）
    /// 不记录**，它在 UI 层就明确告诉用户不可撤销，记了只会让 `Ctrl+Z` 去回收站里空找。
    Delete { items: Vec<PathBuf> },
    /// 新建文件夹：撤销＝把它（连同后来放进去的内容）移进回收站；重做＝再建一个同名空目录。
    ///
    /// 与原生一致：`Ctrl+Shift+N` 建完按 `Ctrl+Z` 能撤掉。只记文件夹，不记新建文件——
    /// 模板和注册类型写回的字节不一定能原样重放。
    CreateFolder { parent: PathBuf, name: String },
    /// 批量属性修改：逐项记修改前后的属性位；撤销恢复 before，重做恢复 after。
    Attributes { changes: Vec<AttributeChange> },
    /// 用所选项目新建文件夹：`names` 是移进 `parent/folder` 的那批项目。
    ///
    /// 复合动作：撤销＝把它们移回父目录再删掉这个空文件夹；重做＝建同名目录再移进去。
    /// 单个 `FileOp` 表达不了两步，所以由 UI 的撤销 / 重做流程专门处理。
    MoveIntoNewFolder { parent: PathBuf, folder: String, names: Vec<String> },
}

impl UndoAction {
    /// 「此电脑」右键菜单只显示可撤消的动作，不把文件名或条数带进窄菜单。
    pub fn menu_label(&self) -> &'static str {
        crate::i18n::tr(match self {
            Self::Delete { .. } => "撤消 删除",
            Self::Rename { .. } | Self::RenameMany { .. } => "撤消 重命名",
            Self::Copy { .. } => "撤消 复制",
            Self::Move { .. } | Self::MoveIntoNewFolder { .. } => "撤消 移动",
            Self::CreateFolder { .. } => "撤消 新建文件夹",
            Self::CreateShortcuts { .. } => "撤消 创建快捷方式",
            Self::Attributes { .. } => "撤消 修改属性",
        })
    }

    /// 状态栏 / 菜单里展示的短描述。
    ///
    /// 文案走 `i18n::tr_args`：这里是 core 里少数直接产出用户可见句子的地方，
    /// 拼死的 `format!` 会让英文界面里只剩这一段中文（I18N-2）。
    pub fn description(&self) -> String {
        use crate::i18n::tr_args;
        match self {
            Self::Rename { from, to, .. } => {
                tr_args("重命名 {to} → {from}", &[("to", to), ("from", from)])
            }
            Self::RenameMany { changes, .. } => {
                tr_args("重命名 {count} 个项目", &[("count", &changes.len().to_string())])
            }
            Self::CreateShortcuts { changes } => tr_args(
                "创建 {count} 个快捷方式",
                &[("count", &changes.len().to_string())],
            ),
            Self::Move { names, .. } => {
                tr_args("移动 {count} 个项目", &[("count", &names.len().to_string())])
            }
            Self::Copy { names, .. } => {
                tr_args("复制 {count} 个项目", &[("count", &names.len().to_string())])
            }
            Self::Delete { items } => {
                tr_args("删除 {count} 个项目", &[("count", &items.len().to_string())])
            }
            Self::CreateFolder { name, .. } => tr_args("新建文件夹 {name}", &[("name", name)]),
            Self::Attributes { changes } => tr_args(
                "修改 {count} 个项目的属性",
                &[("count", &changes.len().to_string())],
            ),
            Self::MoveIntoNewFolder { folder, .. } => {
                tr_args("用所选项目新建文件夹 {folder}", &[("folder", folder)])
            }
        }
    }
}

/// 撤销栈上限。文件管理器不需要无限历史，超过就丢最旧的。
const MAX_ENTRIES: usize = 32;

/// 双向操作栈。
///
/// `undo` 存"已经发生、还能撤回"的动作，`redo` 存"刚被撤回、还能重做"的动作。
/// 重做就是**原样再执行一次**原来的动作（重命名 A→B、移动、复制），
/// 所以两边存的是同一种 `UndoAction`，不需要另造一套"反向动作"类型。
///
/// 一旦有新的操作入栈，`redo` 必须清空——否则 `Ctrl+Y` 会把用户在撤销之后
/// 手动做过的改动覆盖掉（浏览器与 Explorer 都是这个语义）。
#[derive(Clone, Debug, Default)]
pub struct UndoStack {
    undo: Vec<UndoAction>,
    redo: Vec<UndoAction>,
}

impl UndoStack {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记一条新操作：清空重做栈。
    pub fn push(&mut self, action: UndoAction) {
        if self.undo.len() == MAX_ENTRIES {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.undo.push(action);
    }

    /// 取走最近一条待撤销操作，并把它转入重做栈。
    pub fn take_undo(&mut self) -> Option<UndoAction> {
        let action = self.undo.pop()?;
        self.redo.push(action.clone());
        Some(action)
    }

    /// 取走最近一条待重做操作，并把它转回撤销栈。
    pub fn take_redo(&mut self) -> Option<UndoAction> {
        let action = self.redo.pop()?;
        self.undo.push(action.clone());
        Some(action)
    }

    /// 撤销 / 重做执行失败时把动作放回原栈。
    ///
    /// 与 `push` 不同，它不整体清空重做栈——只把 `take_undo` 刚才搬到对面的那一份取回来。
    /// 语义上等价于"这次撤销没有发生"：撤销失败后不应该留下一个可重做的动作。
    ///
    /// 按"刚取走的那条就在对面栈顶"出栈，而不是按值搜索：动作可以完全相等（同一个文件
    /// 连续两次同名改名），按值找会碰到"删哪一条都合法"的歧义。
    ///
    /// 栈顶对不上（`take_undo` 与这里之间插进了别的栈操作：撤销前弹确认框时用户又做了
    /// 别的事）时**什么都不改**并返回 `false`——release 构建里不能再靠断言兜底，否则这条
    /// 动作会同时留在两个栈上，下一次 `Ctrl+Y` 会把已撤销的删除 / 改名再执行一遍。
    pub fn restore_undo(&mut self, action: UndoAction) -> bool {
        if self.redo.last() != Some(&action) {
            return false;
        }
        self.redo.pop();
        self.undo.push(action);
        true
    }

    pub fn restore_redo(&mut self, action: UndoAction) -> bool {
        if self.undo.last() != Some(&action) {
            return false;
        }
        self.undo.pop();
        self.redo.push(action);
        true
    }

    /// 用调整过的动作替换重做栈顶。
    ///
    /// 用在「撤销删除时选了跳过」：只还原了一部分，重做也只能再删掉真正还原的那几项。
    /// 沿用原动作会让 `Ctrl+Y` 去删那些**从来没有被还原**的路径——那里现在是用户自己的
    /// 文件（正是撤销时的冲突项），删掉就是数据丢失。
    ///
    /// 只允许改刚由 `take_undo` 放到栈顶的那一条；栈空时什么都不做（返回 `false`）。
    pub fn adjust_redo(&mut self, action: UndoAction) -> bool {
        match self.redo.last_mut() {
            Some(top) => {
                *top = action;
                true
            }
            None => false,
        }
    }

    /// 批量撤销或重做完成后，把实际完成和尚未完成的部分分别保留。
    pub fn finish_partial_replay(
        &mut self,
        original: &UndoAction,
        redo: bool,
        completed: Option<UndoAction>,
        remaining: Option<UndoAction>,
    ) {
        let (source, destination) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        // 重放期间可以有其他文件操作完成。撤销侧可能追加新动作，重做侧也可能已被清空。
        //
        // 按"刚转过来的那条就在目标栈顶"定位，不按值搜索：同一目录连续两次相同的批量
        // 改名 / 属性修改会产生完全相等的动作，`rposition` 可能命中另一条，把 `completed`
        // 替换到错项上、或误删一条本该保留的重做记录（与 `restore_*` 同一纪律）。
        let transferred = destination
            .len()
            .checked_sub(1)
            .filter(|index| destination[*index] == *original);
        let redo_still_valid = transferred.is_some();
        if let Some(index) = transferred {
            match completed {
                Some(action) => destination[index] = action,
                None => { destination.remove(index); }
            }
        }
        // 新操作已经开辟新历史时，不复活失效的重做动作。
        if let Some(action) = remaining.filter(|_| !redo || redo_still_valid) {
            if source.len() == MAX_ENTRIES {
                source.remove(0);
            }
            source.push(action);
        }
    }

    /// 下一条撤销会做什么；`None` 表示栈空。
    pub fn peek(&self) -> Option<&UndoAction> {
        self.undo.last()
    }

    /// 下一条重做会做什么。
    pub fn peek_redo(&self) -> Option<&UndoAction> {
        self.redo.last()
    }

    /// 待撤销条数（不含重做栈）。
    pub fn len(&self) -> usize {
        self.undo.len()
    }

    pub fn is_empty(&self) -> bool {
        self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 清空两侧。换目录不调用它——撤销是跨目录的；只在会话重建时用。
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rename(from: &str, to: &str) -> UndoAction {
        UndoAction::Rename {
            dir: PathBuf::from("C:/a"),
            from: from.to_string(),
            to: to.to_string(),
        }
    }

    #[test]
    fn create_folder_describes_the_name() {
        let action = UndoAction::CreateFolder {
            parent: PathBuf::from("C:/a"),
            name: "新建文件夹".to_string(),
        };
        assert_eq!(action.description(), "新建文件夹 新建文件夹");
    }

    #[test]
    fn delete_describes_its_item_count() {
        let action = UndoAction::Delete {
            items: vec![PathBuf::from("C:/a/one.txt"), PathBuf::from("C:/a/two.txt")],
        };
        assert_eq!(action.description(), "删除 2 个项目");
    }

    #[test]
    fn pops_in_reverse_order() {
        let mut stack = UndoStack::new();
        stack.push(rename("a", "b"));
        stack.push(rename("b", "c"));
        assert_eq!(stack.take_undo(), Some(rename("b", "c")));
        assert_eq!(stack.take_undo(), Some(rename("a", "b")));
        assert_eq!(stack.take_undo(), None);
    }

    #[test]
    fn oldest_entries_are_dropped_past_the_limit() {
        let mut stack = UndoStack::new();
        for index in 0..MAX_ENTRIES + 5 {
            stack.push(rename("x", &format!("x{index}")));
        }
        assert_eq!(stack.len(), MAX_ENTRIES);
        // 最旧的 5 条被丢掉，栈底应当是第 5 条。
        let mut actions = Vec::new();
        while let Some(action) = stack.take_undo() {
            actions.push(action);
        }
        assert_eq!(actions.len(), MAX_ENTRIES);
        assert_eq!(
            actions.last(),
            Some(&rename("x", &format!("x{}", MAX_ENTRIES + 5 - MAX_ENTRIES)))
        );
    }

    #[test]
    fn undo_moves_action_to_redo_and_back() {
        let mut stack = UndoStack::new();
        stack.push(rename("a", "b"));

        assert_eq!(stack.take_undo(), Some(rename("a", "b")));
        assert!(stack.is_empty());
        assert!(stack.can_redo(), "撤销过的动作必须能重做");

        assert_eq!(stack.take_redo(), Some(rename("a", "b")));
        assert_eq!(stack.len(), 1);
        assert!(!stack.can_redo());
    }

    #[test]
    fn new_action_clears_redo() {
        let mut stack = UndoStack::new();
        stack.push(rename("a", "b"));
        let undone = stack.take_undo().expect("刚压入的动作应能撤销");
        assert!(stack.can_redo());

        // 撤销之后又做了别的事：旧的重做分支必须作废。
        stack.push(rename("c", "d"));
        assert!(!stack.can_redo());
        assert_eq!(undone, rename("a", "b"));
    }

    #[test]
    fn restoring_undo_undoes_the_move_between_stacks() {
        let mut stack = UndoStack::new();
        stack.push(rename("a", "b"));
        let action = stack.take_undo().expect("可撤销");
        assert!(stack.is_empty());
        assert!(stack.can_redo(), "撤销之后应当能重做");

        // 撤销执行失败：动作回到撤销栈，重做栈清掉——这次撤销等于没发生。
        stack.restore_undo(action);
        assert_eq!(stack.len(), 1);
        assert!(!stack.can_redo());
    }

    #[test]
    fn restoring_redo_undoes_the_move_between_stacks() {
        let mut stack = UndoStack::new();
        stack.push(rename("a", "b"));
        stack.take_undo().expect("可撤销");
        let action = stack.take_redo().expect("可重做");
        assert_eq!(stack.len(), 1);

        // 重做执行失败：动作留在重做栈，撤销栈里不该多出一份。
        stack.restore_redo(action);
        assert!(stack.is_empty());
        assert!(stack.can_redo());
    }

    #[test]
    fn restoring_a_duplicate_action_only_touches_the_top() {
        let mut stack = UndoStack::new();
        // 同一个文件连续两次同名改名：两条动作完全相等。
        stack.push(rename("a", "b"));
        stack.push(rename("a", "b"));

        let first = stack.take_undo().expect("可撤销");
        let second = stack.take_undo().expect("可撤销");
        assert_eq!(stack.len(), 0);

        // 只把刚取走的这一条放回去：另一条留在重做栈里，不能被连带删掉。
        stack.restore_undo(second);
        assert_eq!(stack.len(), 1);
        assert_eq!(stack.peek_redo(), Some(&first), "另一条重做记录应当保留");
    }

    #[test]
    fn adjusting_redo_replaces_only_the_top() {
        let mut stack = UndoStack::new();
        let full = UndoAction::Delete {
            items: vec![PathBuf::from("C:/a/1.txt"), PathBuf::from("C:/a/2.txt")],
        };
        stack.push(rename("a", "b"));
        stack.push(full.clone());
        // 撤销把整条动作搬到重做栈顶，此时才允许调整它。
        assert_eq!(stack.take_undo(), Some(full));

        let narrowed = UndoAction::Delete {
            items: vec![PathBuf::from("C:/a/2.txt")],
        };
        assert!(stack.adjust_redo(narrowed.clone()));
        assert_eq!(stack.peek_redo(), Some(&narrowed));
        // 更早的那条撤销记录不受影响。
        assert_eq!(stack.peek(), Some(&rename("a", "b")));
    }

    /// `take_undo` 与 `restore_undo` 之间插进了别的栈操作（撤销前弹确认框，用户
    /// 期间又做了别的事）时，对面栈顶已经不是那一条。release 构建里也必须拒绝放回，
    /// 否则同一动作同时留在两个栈上，下一次 `Ctrl+Y` 会把已撤销的删除再执行一遍。
    #[test]
    fn restoring_a_stale_action_is_rejected_instead_of_duplicating_it() {
        let mut stack = UndoStack::new();
        stack.push(rename("a", "b"));
        let stale = stack.take_undo().expect("可撤销");
        // 撤销执行期间用户又做了别的事：重做分支作废。
        stack.push(rename("c", "d"));

        assert!(!stack.restore_undo(stale));
        assert_eq!(stack.peek(), Some(&rename("c", "d")), "撤销栈不能被塞进旧动作");
        assert!(!stack.can_redo());
    }

    #[test]
    fn restoring_a_stale_redo_is_rejected() {
        let mut stack = UndoStack::new();
        stack.push(rename("a", "b"));
        stack.take_undo().expect("可撤销");
        let stale = stack.take_redo().expect("可重做");
        stack.push(rename("c", "d"));

        assert!(!stack.restore_redo(stale));
        assert_eq!(stack.len(), 2, "撤销栈里只有既有的两条");
        assert_eq!(stack.peek(), Some(&rename("c", "d")));
        assert!(!stack.can_redo());
    }

    /// 目标栈里可能还留着一条**相等**的动作（同一目录连续两次相同的批量改名）。
    /// `finish_partial_replay` 必须按栈顶定位：栈顶已经不是它时什么都不改，
    /// 不能把 `completed` 替换到更早的那条相等动作上。
    #[test]
    fn partial_replay_only_touches_the_top_of_the_target_stack() {
        let mut stack = UndoStack::new();
        let original = rename("a", "b");
        // 撤销栈里先压两条：后压的在栈顶。
        stack.push(rename("c", "d"));
        stack.push(original.clone());
        assert_eq!(stack.take_undo(), Some(original.clone()));
        // 重放窗口里又取走一条：目标栈（重做栈）顶换成了另一条，原动作落到下面。
        let later = stack.take_undo().expect("可撤销");
        assert_eq!(stack.peek_redo(), Some(&later));

        let completed = rename("e", "f");
        stack.finish_partial_replay(&original, false, Some(completed), None);

        assert_eq!(
            stack.redo,
            vec![original, later],
            "栈顶不是那一条时不能替换，更不能连带删掉更早的相等动作"
        );
    }

    #[test]
    fn partial_batch_undo_keeps_completed_and_blocked_items_on_different_stacks() {
        let first = RenameChange { from: "a.txt".into(), to: "name (1).txt".into() };
        let blocked = RenameChange { from: "b.txt".into(), to: "name (2).txt".into() };
        let action = |changes| UndoAction::RenameMany { dir: PathBuf::from("C:/a"), changes };
        let mut stack = UndoStack::new();
        stack.push(action(vec![first.clone(), blocked.clone()]));
        let original = stack.take_undo().unwrap();

        let completed = action(vec![first]);
        let remaining = action(vec![blocked]);
        stack.finish_partial_replay(&original, false, Some(completed.clone()), Some(remaining.clone()));
        assert_eq!(stack.peek(), Some(&remaining));
        assert_eq!(stack.peek_redo(), Some(&completed));
    }

    #[test]
    fn adjust_redo_reports_an_empty_redo_stack() {
        let mut stack = UndoStack::new();
        assert!(!stack.adjust_redo(rename("a", "b")), "没有可调整的重做记录");
        assert!(stack.is_empty());
    }

    #[test]
    fn peeks_do_not_consume() {
        let mut stack = UndoStack::new();
        stack.push(rename("a", "b"));
        assert_eq!(stack.peek(), Some(&rename("a", "b")));
        assert_eq!(stack.len(), 1);

        let action = stack.take_undo().expect("可撤销");
        assert_eq!(stack.peek_redo(), Some(&action));
        assert!(stack.can_redo());
    }

    #[test]
    fn descriptions_mention_counts() {
        let action = UndoAction::Move {
            from: PathBuf::from("C:/a"),
            to: PathBuf::from("C:/b"),
            names: vec!["1".into(), "2".into(), "3".into()],
        };
        assert_eq!(action.description(), "移动 3 个项目");
        assert_eq!(rename("a.txt", "b.txt").description(), "重命名 b.txt → a.txt");
    }

    #[test]
    fn attribute_change_masks_cover_both_directions() {
        let change = AttributeChange {
            path: PathBuf::from("C:/a/one.txt"),
            before: FileAttrs(0b0011),
            after: FileAttrs(0b0101),
        };
        assert_eq!(change.masks(true), (0b0100, 0b0010), "重做只置新位、清旧位");
        assert_eq!(change.masks(false), (0b0010, 0b0100), "撤销正好反过来");
        let action = UndoAction::Attributes {
            changes: vec![change.clone(), change],
        };
        assert_eq!(action.description(), "修改 2 个项目的属性");
    }
}

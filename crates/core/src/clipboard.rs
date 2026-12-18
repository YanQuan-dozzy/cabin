//! 剪贴板模型（只描述「剪切板里有什么」，不碰系统剪贴板）。
//!
//! 真正的 `CF_HDROP` / `Preferred DropEffect` 读写由 `cabin-shell-win` 在 STA 线程上做，
//! 这里只保存语义，让命令可用性（粘贴按钮灰不灰）能纯函数判断、可单测。
//!
//! 为什么粘一个「模式」而不是两个列表：Explorer 的剪切语义是「粘贴成功后删除源」，
//! 且一次剪切只能粘一次；复制可以反复粘。把模式随条目一起保存，粘贴端只读一次即可。

use crate::id::EntryId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipMode {
    Copy,
    Cut,
}

impl ClipMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "复制",
            Self::Cut => "剪切",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardContent {
    pub mode: ClipMode,
    pub items: Vec<EntryId>,
}

impl ClipboardContent {
    pub fn new(mode: ClipMode, items: Vec<EntryId>) -> Option<Self> {
        if items.is_empty() {
            // 空剪贴板与「没有剪贴板」在 UI 上没区别，构造端直接拒绝，省掉下游的空判断。
            None
        } else {
            Some(Self { mode, items })
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 剪切后要清理剪贴板；复制可以留着继续粘。
    pub fn clears_after_paste(&self) -> bool {
        self.mode == ClipMode::Cut
    }

    /// 这一项是否在剪贴板里（路径按 Windows 语义忽略大小写）。
    pub fn contains(&self, item: &EntryId) -> bool {
        self.items.iter().any(|candidate| match (candidate.as_path(), item.as_path()) {
            (Some(left), Some(right)) => left
                .to_string_lossy()
                .eq_ignore_ascii_case(&right.to_string_lossy()),
            _ => candidate == item,
        })
    }

    /// 这一项是否处于「已剪切、等待移动」的置灰态。
    pub fn is_cut_item(&self, item: &EntryId) -> bool {
        self.mode == ClipMode::Cut && self.contains(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Arc;

    fn id(path: &str) -> EntryId {
        EntryId::from_path(Arc::from(Path::new(path)))
    }

    #[test]
    fn empty_content_is_rejected() {
        assert!(ClipboardContent::new(ClipMode::Copy, Vec::new()).is_none());
        let content = ClipboardContent::new(ClipMode::Cut, vec![id("C:/a")]).unwrap();
        assert_eq!(content.len(), 1);
        assert!(content.clears_after_paste());
    }

    #[test]
    fn copy_survives_repeated_pastes() {
        let content = ClipboardContent::new(ClipMode::Copy, vec![id("C:/a")]).unwrap();
        assert!(!content.clears_after_paste());
    }

    #[test]
    fn membership_ignores_path_case_and_marks_cut_items_only() {
        let content = ClipboardContent::new(ClipMode::Cut, vec![id("C:/Work/Alpha.txt")]).unwrap();
        assert!(content.is_cut_item(&id("c:/work/alpha.TXT")));
        assert!(!content.is_cut_item(&id("C:/Work/Beta.txt")));

        let copied = ClipboardContent::new(ClipMode::Copy, vec![id("C:/a")]).unwrap();
        assert!(copied.contains(&id("C:/A")));
        assert!(!copied.is_cut_item(&id("C:/a")), "复制不该置灰");
    }

}

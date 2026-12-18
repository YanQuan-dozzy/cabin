//! 目录快照的增量对账（reconcile）。
//!
//! 设计取自 `nexus-explorer` 的"缓存优先 + 差量推送"：目录监听报来的变化（新增 / 删除 /
//! 改名 / 写盘）只影响少数几行，没必要整目录重扫——整扫会重排整张表、把选择与滚动位置冲掉，
//! 几十毫秒的 Shell 往返还会让大目录闪一下。
//!
//! 这里只放**语义**：怎么按名字对齐、哪些项该消失、选择怎么跟着项走。读盘与 COM 在
//! `cabin-fs-win` / `cabin-shell-win`，消息搬运在 UI 层。
//!
//! 名字对齐用"小写化后比较"：Windows 文件名不区分大小写，而 `Path` 的 `PartialEq` 是逐字节
//! 比较，改名只改大小写（`abc.txt` → `ABC.txt`）时按路径对齐会认成"删一个再添一个"。

use std::collections::HashSet;

use crate::entry::Entry;

/// 一批增量变化。
///
/// `removed` 是**文件名**（不含父路径），`upserted` 里既有新增项也有元数据变了的项——
/// 两者对 core 是同一件事：按名字覆盖或插入。
#[derive(Debug, Default)]
pub struct SnapshotDelta {
    /// 需要从列表里拿掉的项（删除、改名前的旧名）。
    pub removed: Vec<String>,
    /// 新增或更新后的条目，元数据已经是落盘后的最新值。
    pub upserted: Vec<Entry>,
}

impl SnapshotDelta {
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.upserted.is_empty()
    }
}

/// 一次增量对账的实际结果，状态栏与调试日志用。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeltaStats {
    pub added: usize,
    /// 名字已在、元数据被替换（大小 / 修改时间变了）。
    pub updated: usize,
    pub removed: usize,
    /// 因为对应项消失而丢掉的选择数。
    pub deselected: usize,
}

impl DeltaStats {
    pub fn is_empty(&self) -> bool {
        self.added == 0 && self.updated == 0 && self.removed == 0
    }
}

/// 名字的对齐键。
///
/// 用 `to_lowercase` 而不是 `eq_ignore_ascii_case`：目录里可能同时有 `报告.TXT` 与 `报告.txt`，
/// 只在 ASCII 上忽略大小写会把它们当成两项（Windows 上这种情况只可能来自非 NTFS 介质）。
pub fn name_key(name: &str) -> String {
    name.to_lowercase()
}

/// 两个名字是否指同一个名字（Windows 的 NTFS 语义：全量忽略大小写）。
///
/// 与 [`name_key`] 同一口径，不要退回 `eq_ignore_ascii_case`：目录里已有 `Ä.txt` 时
/// 新建 `ä.txt`，NTFS 视为同名，ASCII 版本却判成两项，Shell 随后把用户的输入静默改成
/// `ä (2).txt`——用户看到的和输入的不一致。
pub fn name_eq(left: &str, right: &str) -> bool {
    left == right || name_key(left) == name_key(right)
}

/// 把监听到的一批变化分成"删掉哪些名字"和"重新读哪些名字"。
///
/// 纯逻辑，方便单测；读元数据那一步由调用方做（`cabin_fs_win::entry_for`）。
/// 返回的 `(removed, dirty)` 都已经去重，`dirty` 里不会包含同一批里被删掉的名字。
pub fn split_change(
    added: &[String],
    removed: &[String],
    modified: &[String],
    renamed: &[(String, String)],
) -> (Vec<String>, Vec<String>) {
    let mut gone: HashSet<String> = HashSet::new();
    for name in removed {
        gone.insert(name_key(name));
    }
    for (old, _) in renamed {
        gone.insert(name_key(old));
    }

    let mut dirty: HashSet<String> = HashSet::new();
    for name in added.iter().chain(modified.iter()) {
        dirty.insert(name_key(name));
    }
    for (_, new) in renamed {
        dirty.insert(name_key(new));
    }

    // 同一批里先删后建的项（覆盖保存）按"重新读"处理，留在列表里；只有真的不再出现才删。
    let mut removed_names: Vec<String> = Vec::new();
    let mut seen_gone: HashSet<String> = HashSet::new();
    for name in removed.iter().chain(renamed.iter().map(|(old, _)| old)) {
        let key = name_key(name);
        if !dirty.contains(&key) && seen_gone.insert(key) {
            removed_names.push(name.clone());
        }
    }

    let mut dirty_names: Vec<String> = Vec::new();
    let mut seen_dirty: HashSet<String> = HashSet::new();
    for name in added
        .iter()
        .chain(modified.iter())
        .chain(renamed.iter().map(|(_, new)| new))
    {
        let key = name_key(name);
        if dirty.contains(&key) && seen_dirty.insert(key) {
            dirty_names.push(name.clone());
        }
    }

    (removed_names, dirty_names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_split_merges_rename_into_remove_and_add() {
        let (removed, dirty) = split_change(
            &[],
            &[],
            &["doc.txt".to_string()],
            &[("old.txt".to_string(), "new.txt".to_string())],
        );
        assert_eq!(removed, vec!["old.txt".to_string()]);
        assert_eq!(dirty, vec!["doc.txt".to_string(), "new.txt".to_string()]);
    }

    #[test]
    fn overwrite_save_keeps_the_item() {
        // 文本编辑器"写临时文件再改名"：b.txt 删掉、b.txt 又出现，净效果是元数据变了。
        let (removed, dirty) = split_change(
            &["b.txt".to_string()],
            &["b.txt".to_string()],
            &[],
            &[],
        );
        assert!(removed.is_empty());
        assert_eq!(dirty, vec!["b.txt".to_string()]);
    }

    #[test]
    fn duplicates_are_dropped_and_case_is_folded() {
        let (removed, dirty) = split_change(
            &["A.TXT".to_string(), "a.txt".to_string()],
            &["gone.txt".to_string(), "GONE.TXT".to_string()],
            &[],
            &[],
        );
        assert_eq!(removed, vec!["gone.txt".to_string()]);
        assert_eq!(dirty, vec!["A.TXT".to_string()]);
    }
}

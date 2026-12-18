//! 结果对话框里的删除勾选。
//!
//! 只接受报告里明确列为「候选」的路径：建议保留项不在候选里，天然不可勾选；
//! 报告之外的路径被忽略——对话框重绘或调用方传错路径时不能删到别的文件。
//! 输出顺序跟随报告（组顺序 + 组内路径序），排队删除时结果稳定可复现。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::scan::{DuplicateFile, ScanReport};

/// 一组待删副本的规模：项数与能回收的字节数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeletionSummary {
    pub count: usize,
    pub bytes: u64,
}

/// 用户在重复文件结果里勾选的副本集合。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeletionSelection {
    chosen: BTreeSet<PathBuf>,
}

impl DeletionSelection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_chosen(&self, path: &Path) -> bool {
        self.chosen.contains(path)
    }

    pub fn is_empty(&self) -> bool {
        self.chosen.is_empty()
    }

    /// 勾选 / 取消一个候选副本。不是候选（保留项或报告外的路径）时返回 `false` 且不改动。
    pub fn set(&mut self, report: &ScanReport, path: &Path, chosen: bool) -> bool {
        if !is_candidate(report, path) {
            return false;
        }
        if chosen {
            self.chosen.insert(path.to_path_buf());
        } else {
            self.chosen.remove(path);
        }
        true
    }

    /// 按报告顺序列出已勾选的副本。
    pub fn chosen_files(&self, report: &ScanReport) -> Vec<DuplicateFile> {
        report
            .groups
            .iter()
            .flat_map(|group| group.duplicates.iter())
            .filter(|file| self.chosen.contains(&file.path))
            .cloned()
            .collect()
    }

    /// 已勾选的项数与可回收空间。
    pub fn summary(&self, report: &ScanReport) -> DeletionSummary {
        let files = self.chosen_files(report);
        DeletionSummary {
            count: files.len(),
            bytes: files.iter().map(|file| file.len).sum(),
        }
    }
}

fn is_candidate(report: &ScanReport, path: &Path) -> bool {
    report
        .groups
        .iter()
        .flat_map(|group| group.duplicates.iter())
        .any(|file| file.path == path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::DuplicateGroup;
    use std::path::PathBuf;

    fn file(path: &str, len: u64) -> DuplicateFile {
        DuplicateFile {
            path: PathBuf::from(path),
            len,
        }
    }

    fn report() -> ScanReport {
        ScanReport {
            root: PathBuf::from("C:/root"),
            groups: vec![
                DuplicateGroup {
                    size: 30,
                    keep: file("C:/root/a/keep.bin", 30),
                    duplicates: vec![
                        file("C:/root/a/dup1.bin", 30),
                        file("C:/root/b/dup2.bin", 30),
                    ],
                },
                DuplicateGroup {
                    size: 7,
                    keep: file("C:/root/keep2.bin", 7),
                    duplicates: vec![file("C:/root/dup3.bin", 7)],
                },
            ],
            ..ScanReport::default()
        }
    }

    #[test]
    fn only_candidates_can_be_chosen_and_keep_is_rejected() {
        let report = report();
        let mut selection = DeletionSelection::new();
        assert!(!selection.set(&report, Path::new("C:/root/a/keep.bin"), true));
        assert!(!selection.set(&report, Path::new("C:/root/other.bin"), true));
        assert!(selection.is_empty());
        assert!(selection.set(&report, Path::new("C:/root/a/dup1.bin"), true));
        assert!(selection.is_chosen(Path::new("C:/root/a/dup1.bin")));
        assert!(!selection.is_chosen(Path::new("C:/root/a/keep.bin")));
    }

    #[test]
    fn unchecking_removes_the_file_and_unknown_paths_do_not_change_state() {
        let report = report();
        let mut selection = DeletionSelection::new();
        assert!(selection.set(&report, Path::new("C:/root/a/dup1.bin"), true));
        assert!(selection.set(&report, Path::new("C:/root/a/dup1.bin"), false));
        assert!(!selection.set(&report, Path::new("C:/root/keep2.bin"), false));
        assert!(selection.is_empty());
        assert_eq!(selection.summary(&report), DeletionSummary::default());
    }

    #[test]
    fn chosen_files_follow_report_order_and_sum_bytes() {
        let report = report();
        let mut selection = DeletionSelection::new();
        // 先勾第三组（报告里靠后），再勾第一组（组内也故意倒着勾）。
        assert!(selection.set(&report, Path::new("C:/root/dup3.bin"), true));
        assert!(selection.set(&report, Path::new("C:/root/b/dup2.bin"), true));
        assert!(selection.set(&report, Path::new("C:/root/a/dup1.bin"), true));

        let chosen: Vec<PathBuf> = selection
            .chosen_files(&report)
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert_eq!(
            chosen,
            vec![
                PathBuf::from("C:/root/a/dup1.bin"),
                PathBuf::from("C:/root/b/dup2.bin"),
                PathBuf::from("C:/root/dup3.bin"),
            ]
        );
        assert_eq!(
            selection.summary(&report),
            DeletionSummary {
                count: 3,
                bytes: 67,
            }
        );
    }
}

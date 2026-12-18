//! 用户手动固定到「快速访问」的目录。
//!
//! 系统「常用文件夹」来自 Shell 的快速访问命名空间（`cabin-shell-win::quick`），本模块只管
//! **用户显式固定**的那些：格式简单、可测、不依赖 Shell。
//!
//! 持久化格式是一行一个路径（Windows 文件名不允许换行，所以这条假设是安全的）：
//!
//! ```text
//! # Cabin quick access v1
//! C:\Users\me\Documents
//! D:\Projects
//! ```
//!
//! 空行与 `#` 开头的行会被忽略，未知行原样当路径。读失败 / 文件损坏时宁可少几个固定项，
//! 也不能让导航窗格打不开。

use std::path::{Path, PathBuf};

/// 固定项上限。Explorer 也不鼓励无限固定；20 个足够覆盖日常入口。
pub const MAX_PINS: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinnedFolders {
    paths: Vec<PathBuf>,
}

impl PinnedFolders {
    /// 从已有清单构造。不做 [`MAX_PINS`] 截断：上限只约束交互式固定，
    /// 读盘 / 过滤时要原样保留「已移除」这类簿记。
    pub fn new(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut pinned = Self::default();
        for path in paths {
            pinned.insert(path);
        }
        pinned
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.paths.iter().any(|pinned| same_path(pinned, path))
    }

    /// 返回 `false` 表示已经固定过（或路径为空）。
    ///
    /// 上限只约束真正的固定项。「已从快速访问移除」清单也复用这个类型，但它不是固定项：
    /// 原生不会把移除次数卡在 20 条，命中上限时必须改用 [`Self::insert`]。
    pub fn pin(&mut self, path: PathBuf) -> bool {
        if self.paths.len() >= MAX_PINS {
            return false;
        }
        self.insert(path)
    }

    /// 追加一条记录，不受 [`MAX_PINS`] 限制。
    ///
    /// 供「已移除」这类只增不减的簿记使用；固定项仍走 [`Self::pin`]。
    pub fn insert(&mut self, path: PathBuf) -> bool {
        if path.as_os_str().is_empty() || self.contains(&path) {
            return false;
        }
        self.paths.push(path);
        true
    }

    /// 返回 `false` 表示本来就没固定。
    pub fn unpin(&mut self, path: &Path) -> bool {
        let before = self.paths.len();
        self.paths.retain(|pinned| !same_path(pinned, path));
        self.paths.len() != before
    }

    /// 固定 / 取消固定，返回操作后的状态（`true` = 现在是固定项）。
    pub fn toggle(&mut self, path: PathBuf) -> bool {
        if self.contains(&path) {
            self.unpin(&path);
            false
        } else {
            self.pin(path);
            true
        }
    }

    pub fn serialize(&self) -> String {
        let mut text = String::from("# Cabin quick access v1\n");
        for path in &self.paths {
            text.push_str(&path.to_string_lossy());
            text.push('\n');
        }
        text
    }

    pub fn parse(text: &str) -> Self {
        let paths = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(PathBuf::from);
        Self::new(paths)
    }
}

/// Windows 路径比较忽略大小写。
fn same_path(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinning_is_case_insensitive_and_idempotent() {
        let mut pinned = PinnedFolders::default();
        assert!(pinned.pin(PathBuf::from(r"C:\Users\Me\Documents")));
        assert!(!pinned.pin(PathBuf::from(r"c:\users\me\documents")));
        assert_eq!(pinned.paths().len(), 1);
        assert!(pinned.contains(Path::new(r"C:\USERS\ME\DOCUMENTS")));
    }

    #[test]
    fn unpin_removes_the_right_entry() {
        let mut pinned = PinnedFolders::new([
            PathBuf::from(r"C:\A"),
            PathBuf::from(r"C:\B"),
        ]);
        assert!(pinned.unpin(Path::new(r"c:\a")));
        assert_eq!(pinned.paths(), [PathBuf::from(r"C:\B")]);
        assert!(!pinned.unpin(Path::new(r"C:\A")));
    }

    #[test]
    fn toggle_returns_the_new_state() {
        let mut pinned = PinnedFolders::default();
        assert!(pinned.toggle(PathBuf::from(r"C:\Work")));
        assert!(pinned.contains(Path::new(r"C:\Work")));
        assert!(!pinned.toggle(PathBuf::from(r"C:\Work")));
        assert!(!pinned.contains(Path::new(r"C:\Work")));
    }

    #[test]
    fn pins_are_capped() {
        let mut pinned = PinnedFolders::default();
        for index in 0..MAX_PINS + 5 {
            pinned.pin(PathBuf::from(format!(r"C:\Folder{index}")));
        }
        assert_eq!(pinned.paths().len(), MAX_PINS);
    }

    #[test]
    fn hidden_records_are_not_capped_like_pins() {
        let mut hidden = PinnedFolders::default();
        for index in 0..MAX_PINS + 5 {
            assert!(hidden.insert(PathBuf::from(format!(r"C:\Removed{index}"))));
        }
        assert_eq!(hidden.paths().len(), MAX_PINS + 5);
        // 重复记录仍然只保留一条。
        assert!(!hidden.insert(PathBuf::from(r"C:\removed0")));
        assert_eq!(hidden.paths().len(), MAX_PINS + 5);
        // 读盘不能把超出的记录截掉，否则重启后移除记录会失效。
        assert_eq!(PinnedFolders::parse(&hidden.serialize()), hidden);
    }

    #[test]
    fn serialization_round_trips_and_skips_comments() {
        let pinned = PinnedFolders::new([
            PathBuf::from(r"C:\Users\Me\Documents"),
            PathBuf::from(r"D:\Projects"),
        ]);
        let text = pinned.serialize();
        assert_eq!(PinnedFolders::parse(&text), pinned);

        let messy = "# comment\n\n  C:\\A  \nnot-a-comment\n";
        assert_eq!(
            PinnedFolders::parse(messy).paths(),
            [PathBuf::from(r"C:\A"), PathBuf::from("not-a-comment")]
        );
    }

    #[test]
    fn empty_paths_are_ignored() {
        let mut pinned = PinnedFolders::default();
        assert!(!pinned.pin(PathBuf::new()));
        assert!(pinned.is_empty());
    }
}

//! 展平文件夹：把选中目录里的全部文件上移到顶层，再删掉变空的子目录。
//!
//! 语义对齐 Files 的 `FlattenFolderAction`：
//! - 递归处理每个子目录，把其中的文件直接搬到顶层；
//! - 顶层已有同名项的留在原处（不覆盖、不改名），计入 `conflicts`；
//! - 重解析点（符号链接 / 目录联接）一律跳过，既不改链接目标也不跟着钻进去；
//! - 只有处理完仍然空的子目录才删除，根目录本身绝不动。
//!
//! 纯本地文件系统操作，不需要 Shell / COM；失败按项收集，不打断其余项。

use std::fs;
use std::path::{Path, PathBuf};

/// 重解析点标志（`FILE_ATTRIBUTE_REPARSE_POINT`）。windows 绑定没有导出常量，值固定。
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// 一次展平的结果统计。`errors` 里的每条形如 `路径: 系统错误`，由界面拼接展示。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlattenReport {
    /// 成功上移的文件 / 子目录数。
    pub moved: usize,
    /// 因为顶层已有同名项而留下的数量。
    pub conflicts: usize,
    /// 处理完变空后删除的子目录数。
    pub removed_dirs: usize,
    /// 逐项失败原因。
    pub errors: Vec<String>,
}

/// 展平一个本地目录。`root` 必须是存在的普通目录。
pub fn flatten_folder(root: &Path) -> Result<FlattenReport, String> {
    let meta = fs::symlink_metadata(root).map_err(|error| format!("{}: {error}", root.display()))?;
    if !meta.is_dir() {
        return Err(format!("{}: 不是文件夹", root.display()));
    }
    if is_reparse(&meta) {
        return Err(format!("{}: 不支持展平链接或联接点", root.display()));
    }
    // 统一成绝对路径：后面要拿它拼目标路径并判断"是不是根目录自己"。
    let root = root
        .canonicalize()
        .map_err(|error| format!("{}: {error}", root.display()))?;
    let mut report = FlattenReport::default();
    flatten_core(&root, &root, &mut report);
    Ok(report)
}

fn flatten_core(root: &Path, current: &Path, report: &mut FlattenReport) {
    let entries = match fs::read_dir(current) {
        Ok(entries) => entries,
        Err(error) => {
            report.errors.push(format!("{}: {error}", current.display()));
            return;
        }
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                report.errors.push(format!("{}: {error}", current.display()));
                continue;
            }
        };
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) => {
                report.errors.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        // 重解析点在读取前就跳过：不跟着链接进别的目录，也不搬走链接本身。
        if is_reparse(&meta) || !under_root(root, &path) {
            continue;
        }
        if meta.is_dir() {
            dirs.push(path);
        } else if meta.is_file() {
            files.push(path);
        }
    }

    // 先递归子目录、再搬文件，顺序与 Files 一致：深层文件逐层上移，最后留下的
    // 只有那些在顶层撞名、无法搬走而被保留在原目录里的项。
    for dir in dirs {
        flatten_core(root, &dir, report);
        if !dir.exists() {
            // 子目录已经变空并被删掉。
            continue;
        }
        let Some(name) = dir.file_name() else {
            continue;
        };
        let dest = root.join(name);
        if same_path(&dir, &dest) {
            continue;
        }
        if path_exists(&dest) {
            report.conflicts += 1;
            continue;
        }
        match fs::rename(&dir, &dest) {
            Ok(()) => report.moved += 1,
            Err(error) => report.errors.push(format!("{}: {error}", dir.display())),
        }
    }

    for file in files {
        let Some(name) = file.file_name() else {
            continue;
        };
        let dest = root.join(name);
        if same_path(&file, &dest) {
            continue;
        }
        if path_exists(&dest) {
            report.conflicts += 1;
            continue;
        }
        match fs::rename(&file, &dest) {
            Ok(()) => report.moved += 1,
            Err(error) => report.errors.push(format!("{}: {error}", file.display())),
        }
    }

    if !same_path(current, root) && dir_is_empty(current) {
        match fs::remove_dir(current) {
            Ok(()) => report.removed_dirs += 1,
            Err(error) => report.errors.push(format!("{}: {error}", current.display())),
        }
    }
}

fn is_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// 路径存在（含断开的链接与无权限读的项）：`Path::exists` 会跟链接走，
/// 不能用它判断目标位置是否被占。
fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn dir_is_empty(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false)
}

/// `Path::starts_with` 在 Windows 上按分量比较且区分大小写；从 `read_dir` 拿到的
/// 路径一定在根下面，这里只防 `..` 之类逃逸，先统一成小写文本再比。
fn under_root(root: &Path, path: &Path) -> bool {
    let root = root.to_string_lossy().to_ascii_lowercase();
    let path = path.to_string_lossy().to_ascii_lowercase();
    path.starts_with(&root)
        && path
            .as_bytes()
            .get(root.len())
            .is_some_and(|byte| *byte == b'\\' || *byte == b'/')
}

fn same_path(left: &Path, right: &Path) -> bool {
    left.to_string_lossy().eq_ignore_ascii_case(&right.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "cabin-flatten-{name}-{}-{stamp}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, text).expect("write file");
    }

    #[test]
    fn nested_files_rise_to_the_top_and_empty_folders_are_removed() {
        let dir = scratch("basic");
        write(&dir.join("top.txt"), "top");
        write(&dir.join("a/b/deep.txt"), "deep");
        write(&dir.join("a/inner.txt"), "inner");
        fs::create_dir_all(dir.join("empty/child")).unwrap();

        let report = flatten_folder(&dir).expect("flatten");
        assert_eq!(report.errors, Vec::<String>::new());
        assert!(dir.join("top.txt").is_file());
        assert!(dir.join("deep.txt").is_file());
        assert!(dir.join("inner.txt").is_file());
        assert!(!dir.join("a").exists(), "nested folder should be removed");
        assert!(!dir.join("empty").exists(), "empty folder should be removed");
        assert_eq!(report.moved, 2, "deep.txt and inner.txt moved once each");
        assert_eq!(report.removed_dirs, 4, "a/b, a, empty/child and empty were emptied");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_named_items_stay_in_place_without_overwriting() {
        let dir = scratch("conflict");
        write(&dir.join("same.txt"), "top");
        write(&dir.join("sub/same.txt"), "nested");
        write(&dir.join("sub/only.txt"), "only");

        let report = flatten_folder(&dir).expect("flatten");
        assert_eq!(report.conflicts, 1);
        assert_eq!(fs::read_to_string(dir.join("same.txt")).unwrap(), "top");
        assert_eq!(report.moved, 1);
        assert!(dir.join("only.txt").is_file());
        // 撞名的文件还留在 sub 里，所以 sub 不能被删。
        assert!(dir.join("sub/same.txt").is_file());
        assert_eq!(fs::read_to_string(dir.join("sub/same.txt")).unwrap(), "nested");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn conflicting_subfolder_stays_where_it_is() {
        let dir = scratch("folder-conflict");
        // 顶层已有同名文件；`docs` 与 `a/docs` 里的同名文件都撞在它上面，
        // 所以两个子目录都还有内容、都不会被删，`a/docs` 搬上来时又撞上 `docs`。
        write(&dir.join("top.md"), "top");
        write(&dir.join("docs/top.md"), "first");
        write(&dir.join("a/docs/top.md"), "second");
        write(&dir.join("a/other.txt"), "other");

        let report = flatten_folder(&dir).expect("flatten");
        assert_eq!(report.errors, Vec::<String>::new());
        assert_eq!(report.conflicts, 3, "two file conflicts + one folder conflict");
        assert_eq!(report.moved, 1, "only a/other.txt moves");
        assert_eq!(fs::read_to_string(dir.join("top.md")).unwrap(), "top");
        assert_eq!(fs::read_to_string(dir.join("docs/top.md")).unwrap(), "first");
        assert_eq!(fs::read_to_string(dir.join("a/docs/top.md")).unwrap(), "second");
        assert_eq!(fs::read_to_string(dir.join("other.txt")).unwrap(), "other");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_folder_target_is_rejected() {
        let dir = scratch("file");
        let file = dir.join("sample.txt");
        write(&file, "x");
        assert!(flatten_folder(&file).is_err());
        let missing = dir.join("missing");
        assert!(flatten_folder(&missing).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}

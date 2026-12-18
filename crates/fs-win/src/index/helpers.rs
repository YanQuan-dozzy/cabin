use super::*;

/// `path` 相对 `root` 的各段名字，供 [`Index::row_for_path`] 逐段落到索引行。
///
/// 分隔符统一成 `\`、大小写按 ASCII 折叠（盘符与 Windows 路径都不区分大小写）。
/// 非 ASCII 的大小写差异会判为不同路径，调用方随之退回遍历——慢一点但结果正确，
/// 比猜错目录强。相对路径、UNC 与含 `.` / `..` 的路径一律返回 `None`。
pub(super) fn relative_names(root: &Path, path: &Path) -> Option<Vec<String>> {
    let root = root.to_string_lossy().replace('/', "\\");
    let root = root.trim_end_matches('\\');
    let text = path.to_string_lossy().replace('/', "\\");
    let text = text.trim_end_matches('\\');
    let rest = text
        .get(..root.len())
        .filter(|prefix| prefix.eq_ignore_ascii_case(root))
        .map(|_| &text[root.len()..])?;
    let mut names = Vec::new();
    for name in rest.split('\\').filter(|name| !name.is_empty()) {
        if name == "." || name == ".." {
            return None;
        }
        names.push(name.to_lowercase());
    }
    Some(names)
}

/// 开发目录默认排除：这些目录下的文件永远搜不到，但目录本身保留，
/// 免得用户以为"文件夹消失了"。
///
/// 清单在 `cabin_core::search_index`：设置页要按同一份清单向用户解释
/// 「为什么在这些目录里搜索会变慢」，两边各写一份迟早会飘。
pub fn excluded_name(name: &str) -> bool {
    cabin_core::search_index::is_excluded_dir_name(name)
}

/// 子树行迭代器：深度优先，压入子行再产出；死行与被排除目录连同子树一起跳过
/// （它们的后代在 `searchable` 里同样不成立，不必逐个交给查询层）。
pub(super) struct SubtreeRows<'a> {
    pub(super) index: &'a Index,
    pub(super) pending: Vec<u32>,
}

impl Iterator for SubtreeRows<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        while let Some(row) = self.pending.pop() {
            let flags = self.index.flags.get(row as usize).copied().unwrap_or(0);
            if flags & (DEAD | BLOCKED | EXCLUDED) != 0 {
                continue;
            }
            self.index.push_children(row, &mut self.pending);
            return Some(row);
        }
        None
    }
}

/// 索引行的紧凑标志位 → 查询层认的 `FileAttrs`。属性查询与扫描热路径共用。
pub(super) fn attrs_from_flags(flags: u8) -> FileAttrs {
    let mut bits = 0u32;
    if flags & DIRECTORY != 0 {
        bits |= FileAttrs::DIRECTORY.0;
    }
    if flags & REPARSE != 0 {
        bits |= FileAttrs::REPARSE_POINT.0;
    }
    if flags & HIDDEN != 0 {
        bits |= FileAttrs::HIDDEN.0;
    }
    if flags & SYSTEM != 0 {
        bits |= FileAttrs::SYSTEM.0;
    }
    FileAttrs(bits)
}

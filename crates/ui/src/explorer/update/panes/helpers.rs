use super::*;

pub(in crate::explorer) fn merge_navigation_items(
    pinned: &PinnedFolders,
    system: &[NavPlace],
    hidden: &PinnedFolders,
) -> Vec<NavPlace> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for path in pinned.paths() {
        let key = path.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        // 同时出现在系统列表和本地列表时，保留本地固定状态与 Shell 显示名。
        let name = system
            .iter()
            .find(|item| same_path(&item.path, path))
            .map(|item| item.name.clone())
            .or_else(|| path.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        items.push(NavPlace {
            name,
            path: path.clone(),
            pinned: Some(true),
            // 固定项只有路径；云存储属性由 `pinned_path_cloud` 在装配时补。
            cloud: cabin_core::cloud::CloudTraits::LOCAL,
        });
    }
    for item in system {
        if !hidden.contains(&item.path) && seen.insert(item.path.to_string_lossy().to_ascii_lowercase()) {
            items.push(item.clone());
        }
    }
    items
}

/// Windows 路径比较忽略大小写：集锦去重与「当前选中」的判断共用。
pub(in crate::explorer) fn same_folder(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}


pub(in crate::explorer) fn file_extension(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_lowercase()
}

pub(in crate::explorer) fn nav_file_type_key(extension: &str) -> String {
    format!("::filetype:{extension}")
}

/// 路径所在的盘符还在不在位图里。UNC 路径（`\\server\share`）不判断，直接当作在线。
pub(in crate::explorer) fn drive_present(path: &Path, mask: u32) -> bool {
    let Some(letter) = path.to_string_lossy().chars().next() else {
        return true;
    };
    if !letter.is_ascii_alphabetic() {
        return true;
    }
    let index = (letter.to_ascii_uppercase() as u8 - b'A') as u32;
    mask & (1 << index) != 0
}

/// 导航树要展开到当前文件夹的祖先链：从盘根（或 UNC 共享根）到直接父目录，不含当前目录。
///
/// 原生 Explorer 会自动展开左树、把当前文件夹露出来并高亮；这里用同一组祖先。
/// 相对路径不参与（树里没有对应节点），盘根本身也没有祖先。
pub(in crate::explorer) fn nav_ancestors(path: &Path) -> Vec<PathBuf> {
    if !path.is_absolute() {
        return Vec::new();
    }
    let mut chain: Vec<PathBuf> = path
        .ancestors()
        .skip(1)
        .map(Path::to_path_buf)
        .collect();
    chain.reverse();
    chain
}

/// `path` 是否就在 `root` 下面（含根自己）。
///
/// 不能用 `Path::starts_with`：`\\wsl.localhost\Ubuntu` 的 UNC 前缀是「服务器 + 共享」，
/// 而根 `\\wsl.localhost` 只有服务器，按分量比不出包含关系——实测 `starts_with` 返回
/// `false`，`Path::parent` 也把发行版直接当根。
pub(in crate::explorer) fn path_within(root: &Path, path: &Path) -> bool {
    let root = root.to_string_lossy();
    let root = root.trim_end_matches(['\\', '/']);
    let path = path.to_string_lossy();
    let Some(head) = path.get(..root.len()) else {
        return false;
    };
    head.eq_ignore_ascii_case(root)
        && matches!(path.as_bytes().get(root.len()), None | Some(b'\\') | Some(b'/'))
}

/// 导航惰性子树的子项：
pub(in crate::explorer) fn nav_children(entries: Vec<Entry>) -> Vec<(String, PathBuf)> {
    let mut children: Vec<(String, PathBuf)> = entries
        .into_iter()
        .filter(|entry| entry.is_dir && !entry.attrs.is_hidden() && !entry.attrs.is_system())
        .filter_map(|entry| {
            let name = entry.name.to_string();
            entry
                .id
                .as_path()
                .map(|path| (name, path.to_path_buf()))
        })
        .collect();
    children.sort_by_key(|child| child.0.to_lowercase());
    children
}

/// 回到前台时要不要顺带重扫「此电脑」。
///
/// 只有盘符真的可见时才值得：导航窗格收着、节点折起来、当前页也不是此电脑时，
/// 这一趟就是白枚举所有磁盘（断线的映射盘还要等一次超时）。
pub(in crate::explorer) fn wants_this_pc_on_activation(
    nav_pane: bool,
    this_pc_expanded: bool,
    home: bool,
    this_pc: bool,
) -> bool {
    home || this_pc || (nav_pane && this_pc_expanded)
}

//! 系统文件收藏的路径比较。UI 和 Shell 使用同一个规则判断收藏归属。

use std::path::Path;

/// 所选文件路径与系统收藏快照的关系。
#[derive(Debug, PartialEq, Eq)]
pub enum FavoritePathMatch<'a> {
    /// 找到了代表相同盘符路径的收藏项。
    Exact(&'a Path),
    /// 路径只能按忽略大小写的规则匹配，或无法安全比较。
    Uncertain,
    /// 快照中没有该路径。
    Missing,
}

/// 查找收藏中的路径。文件名与各级目录名均区分大小写。
pub fn find_path<'a>(
    path: &Path,
    candidates: impl IntoIterator<Item = &'a Path>,
) -> FavoritePathMatch<'a> {
    let key = path_key(path);
    let folded = key.as_ref().map(|key| key.to_uppercase());
    let mut equivalent = None;
    let mut uncertain = key.is_none();
    for candidate in candidates {
        // 保留 Shell 提供的原始路径，拔掉本地盘后仍可定位这一收藏项。
        if path.as_os_str() == candidate.as_os_str() {
            return FavoritePathMatch::Exact(candidate);
        }
        if let (Some(key), Some(candidate_key)) = (&key, path_key(candidate)) {
            if key == &candidate_key {
                equivalent.get_or_insert(candidate);
            } else if folded.as_ref().is_some_and(|folded| *folded == candidate_key.to_uppercase()) {
                // Windows 的目录可能区分大小写。哪怕快照中只有一个近似项，也不能代替选中文件。
                uncertain = true;
            }
        }
    }
    match equivalent {
        Some(candidate) => FavoritePathMatch::Exact(candidate),
        None if uncertain => FavoritePathMatch::Uncertain,
        None => FavoritePathMatch::Missing,
    }
}

/// 生成普通本地盘符路径的比较键，保留盘符以外的大小写。
///
/// 普通路径归一正反斜杠。仅当各路径成分按普通 Win32 路径解释也等价时，才去除长路径前缀。
pub fn path_key(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    let drive_path = match text.strip_prefix(r"\\?\") {
        Some(path) if path.contains('/') => return None,
        Some(path) => path,
        None => text,
    };
    let [drive, b':', b'\\' | b'/', ..] = drive_path.as_bytes() else {
        return None;
    };
    if !drive.is_ascii_alphabetic() {
        return None;
    }
    let mut key = drive_path.replace('/', "\\");
    if !key[3..].split('\\').all(ordinary_component) {
        return None;
    }
    key[..1].make_ascii_uppercase();
    Some(key)
}

fn ordinary_component(component: &str) -> bool {
    // 去掉长路径前缀会改变空段、点段、尾部点或空格、数据流及 DOS 保留设备名的解析方式。
    if component.is_empty()
        || component.ends_with(['.', ' '])
        || component.chars().any(|ch| matches!(ch, '\0'..='\u{1f}' | ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    let stem = component
        .split_once('.')
        .map_or(component, |(stem, _)| stem)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return false;
    }
    !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| matches!(suffix, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_only_path_is_uncertain_even_with_one_favorite() {
        let favorite = Path::new(r"C:\work\Foo.txt");
        let other = Path::new(r"C:\work\foo.txt");
        assert_eq!(find_path(other, [favorite]), FavoritePathMatch::Uncertain);
        assert_eq!(find_path(favorite, [other, favorite]), FavoritePathMatch::Exact(favorite));
        assert_eq!(find_path(Path::new(r"C:\WORK\Foo.txt"), [favorite]), FavoritePathMatch::Uncertain);
        assert_eq!(find_path(Path::new(r"C:\work\bar.txt"), [favorite]), FavoritePathMatch::Missing);
    }

    #[test]
    fn drive_path_aliases_preserve_all_components_and_prefer_raw_match() {
        let plain = Path::new(r"C:\work\Foo.txt");
        let extended = Path::new(r"\\?\c:\work\Foo.txt");
        let mixed = Path::new("c:/work/Foo.txt");
        let case_neighbor = Path::new(r"C:\work\foo.txt");
        assert_eq!(find_path(mixed, [case_neighbor, extended]), FavoritePathMatch::Exact(extended));
        assert_eq!(find_path(extended, [plain, case_neighbor, extended]), FavoritePathMatch::Exact(extended));
        assert_eq!(path_key(plain), path_key(extended));
        assert_ne!(path_key(plain), path_key(case_neighbor));
    }

    #[test]
    fn extended_path_only_matches_literal_when_win32_parsing_can_change_it() {
        for (plain, extended) in [
            (r"C:\work\Name.", r"\\?\C:\work\Name."),
            (r"C:\work\..\Name", r"\\?\C:\work\..\Name"),
            (r"C:\work\COM².txt", r"\\?\C:\work\COM².txt"),
            (r"C:\work\Name.txt:stream", r"\\?\C:\work\Name.txt:stream"),
        ] {
            let plain = Path::new(plain);
            let extended = Path::new(extended);
            assert_eq!(find_path(plain, [extended]), FavoritePathMatch::Uncertain);
            assert_eq!(find_path(extended, [extended]), FavoritePathMatch::Exact(extended));
        }
    }
}

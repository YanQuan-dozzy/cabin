//! 文件夹的上下文类型：决定 Ribbon 显示哪些上下文页签 / 组。
//!
//! 原生 Explorer 按「当前位置 + 目录内容」切换功能区：此电脑有「计算机」页签，
//! 图片文件夹有「图片工具」，回收站有「回收站工具」。这里只做纯判定，渲染留给 UI。

use std::path::Path;

use crate::id::EntryId;

/// 图片扩展名（小写、无点）。只收常见格式：判定的目标是"这看起来是个图片文件夹"，
/// 不是"这个文件能不能解码"。
const PICTURE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "gif", "bmp", "webp", "tif", "tiff", "ico", "heic",
    "heif", "avif", "dng", "cr2", "nef", "arw",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FolderKind {
    /// 普通文件夹：只有标准页签。
    #[default]
    Files,
    /// 图片文件夹：追加「图片工具」上下文页签。
    Pictures,
    /// 回收站：追加「回收站工具」上下文页签。
    RecycleBin,
    /// 此电脑：标准页签换成「计算机」。
    ThisPc,
    /// 主页 / 快速访问：聚合页面，使用标准页签。
    Home,
    /// 图库：Win11 观感的照片聚合页，使用标准页签。
    Gallery,
}

impl FolderKind {
    /// 按位置与目录内容判定上下文。
    ///
    /// `entries` 传**排除隐藏项**后的列表：图片目录常带一个 `desktop.ini`，
    /// 把它算进去就永远不会被判成图片文件夹。
    pub fn classify<'a>(
        location: &EntryId,
        entries: impl IntoIterator<Item = (&'a str, bool)>,
    ) -> Self {
        if matches!(location, EntryId::Home) {
            return Self::Home;
        }
        if matches!(location, EntryId::Gallery) {
            return Self::Gallery;
        }
        if matches!(location, EntryId::ThisPc) {
            return Self::ThisPc;
        }
        if matches!(location, EntryId::RecycleBin) {
            return Self::RecycleBin;
        }
        if let Some(path) = location.as_path() {
            if is_recycle_bin_path(path) {
                return Self::RecycleBin;
            }
        }
        if is_picture_folder(entries) {
            Self::Pictures
        } else {
            Self::Files
        }
    }

    /// 原生按文件夹类型给的默认视图：图片文件夹用大图标缩略图。
    ///
    /// 只在新目录没有按文件夹记忆的视图时使用（`ExplorerView::apply_pictures_default_view`），
    /// 用户手动切过视图的目录以记忆为准。
    pub fn default_view(self) -> Option<crate::view_mode::ViewMode> {
        matches!(self, Self::Pictures).then_some(crate::view_mode::ViewMode::LargeIcons)
    }
}

/// 回收站在文件系统上表现为每个卷的 `\$Recycle.Bin`；大小写按 Windows 规则忽略。
fn is_recycle_bin_path(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str().to_string_lossy().eq_ignore_ascii_case("$Recycle.Bin"))
}

/// 至少有一个文件，且图片占多数。
///
/// 原生按「图片占多数」判定「图片」文件夹类型：混着 `README.md`
/// 的截图目录仍然出现「图片工具」并默认大图标。早先要求「全部都是图片」会让这类目录
/// 退回普通文件夹——一个说明文件就吞掉整个图片模式。恰好一半不算多数，避免
/// 「一张图 + 一个文本」的临时目录被误判。
fn is_picture_folder<'a>(entries: impl IntoIterator<Item = (&'a str, bool)>) -> bool {
    let mut files = 0usize;
    let mut pictures = 0usize;
    for (name, is_dir) in entries {
        if is_dir {
            continue;
        }
        files += 1;
        if is_picture_name(name) {
            pictures += 1;
        }
    }
    files > 0 && pictures * 2 > files
}

/// 文件名是否属于图片工具识别的常见格式。
pub fn is_picture_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    PICTURE_EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

/// 应用程序工具（Win10 上下文页签）识别的可执行文件类型（无点、小写）。
///
/// 覆盖系统直接能运行的程序、安装包与脚本：
/// - 原生程序 / 安装包：`.exe` / `.com` / `.msi`；
/// - 批处理与 PowerShell：`.bat` / `.cmd` / `.ps1`；
/// - Windows Script Host：`.vbs` / `.vbe` / `.js` / `.jse` / `.wsf` / `.wsh`；
/// - 系统管理单元与旧式可执行包装：`.msc` / `.cpl` / `.scr` / `.pif` / `.hta`。
///
/// 快捷方式 `.lnk` 在原生是另一支「快捷方式工具」，不在这里。
const APPLICATION_EXTENSIONS: &[&str] = &[
    "exe", "com", "msi", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msc",
    "cpl", "scr", "pif", "hta",
];

/// 文件名是否属于应用程序工具识别的可执行类型。
pub fn is_application_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    // `.bat` 这种只有扩展名的名字按隐藏文件处理，不算程序。
    if stem.is_empty() {
        return false;
    }
    APPLICATION_EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn path(value: &str) -> EntryId {
        EntryId::from_path(PathBuf::from(value))
    }

    #[test]
    fn application_names_cover_programs_and_scripts_only() {
        for name in [
            "run.bat", "setup.EXE", "tool.cmd", "old.com", "pkg.msi", "deploy.ps1",
            "script.vbs", "legacy.vbe", "helper.js", "helper.jse", "task.wsf", "task.wsh",
            "gpedit.msc", "applet.cpl", "saver.scr", "legacy.pif", "page.hta",
        ] {
            assert!(is_application_name(name), "{name}");
        }
        for name in [
            "notes.txt", "photo.jpg", "archive.zip", "shortcut.lnk", "module.psm1",
            "manifest.psd1", ".bat", "folder",
        ] {
            assert!(!is_application_name(name), "{name}");
        }
    }

    #[test]
    fn all_files_pictures_is_a_picture_folder() {
        let kind = FolderKind::classify(&path("C:/pics"), [
            ("a.jpg", false),
            ("b.PNG", false),
            ("sub", true),
        ]);
        assert_eq!(kind, FolderKind::Pictures);
    }

    #[test]
    fn a_minority_of_non_pictures_keeps_the_picture_folder() {
        // 截图目录的形态：十几张截图混一个 README.md，原生仍是图片文件夹。
        let mut entries = vec![("a.png", false), ("b.png", false), ("c.png", false)];
        entries.push(("README.md", false));
        assert_eq!(FolderKind::classify(&path("C:/shots"), entries), FolderKind::Pictures);
        // 恰好一半不算多数。
        let half = FolderKind::classify(&path("C:/half"), [("a.jpg", false), ("readme.md", false)]);
        assert_eq!(half, FolderKind::Files);
    }

    #[test]
    fn picture_folders_default_to_large_icons() {
        assert_eq!(
            FolderKind::Pictures.default_view(),
            Some(crate::view_mode::ViewMode::LargeIcons)
        );
        assert_eq!(FolderKind::Files.default_view(), None);
        assert_eq!(FolderKind::RecycleBin.default_view(), None);
    }

    #[test]
    fn one_non_picture_file_keeps_it_a_normal_folder() {
        let kind = FolderKind::classify(&path("C:/mixed"), [
            ("a.jpg", false),
            ("readme.txt", false),
        ]);
        assert_eq!(kind, FolderKind::Files);
    }

    #[test]
    fn empty_folder_is_not_a_picture_folder() {
        let kind = FolderKind::classify(&path("C:/empty"), []);
        assert_eq!(kind, FolderKind::Files);
    }

    #[test]
    fn folders_only_is_not_a_picture_folder() {
        let kind = FolderKind::classify(&path("C:/dirs"), [("a", true), ("b", true)]);
        assert_eq!(kind, FolderKind::Files);
    }

    #[test]
    fn recycle_bin_paths_are_recognised_case_insensitively() {
        let kind = FolderKind::classify(&path("C:/$Recycle.Bin/S-1-5-21"), []);
        assert_eq!(kind, FolderKind::RecycleBin);
        let lowercase = FolderKind::classify(&path("d:/$recycle.bin/S-1-5-21"), []);
        assert_eq!(lowercase, FolderKind::RecycleBin);
    }

    #[test]
    fn recycle_bin_namespace_is_the_dedicated_location_variant() {
        assert_eq!(
            FolderKind::classify(&EntryId::RecycleBin, []),
            FolderKind::RecycleBin
        );
        // 有内容也仍是回收站，不会被内容判成图片文件夹。
        assert_eq!(
            FolderKind::classify(&EntryId::RecycleBin, [("a.jpg", false)]),
            FolderKind::RecycleBin
        );
    }

    #[test]
    fn gallery_is_the_dedicated_location_variant() {
        assert_eq!(FolderKind::classify(&EntryId::Gallery, []), FolderKind::Gallery);
        // 与主页一样是聚合页，不按目录内容再判成图片文件夹。
        assert_eq!(
            FolderKind::classify(&EntryId::Gallery, [("a.jpg", false)]),
            FolderKind::Gallery
        );
    }

    #[test]
    fn this_pc_is_the_dedicated_location_variant() {
        assert_eq!(FolderKind::classify(&EntryId::ThisPc, []), FolderKind::ThisPc);
        // 同样是虚拟位置但标题不同（MTP / 压缩包）不会误判
        let pidl = EntryId::from_pidl(crate::id::Pidl::from_bytes([1, 2, 0, 0].as_slice()));
        assert_eq!(FolderKind::classify(&pidl, []), FolderKind::Files);
    }
}

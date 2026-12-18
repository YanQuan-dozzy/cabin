//! 「图库」页收录哪些文件、集锦来自哪些目录。
//!
//! 原生图库靠 Windows 索引里的 `System.Kind`，普通进程拿不到同等质量的分类；Cabin 用扩展名
//! 白名单代替——判错一个冷门格式最多是少一张图，比把 `.txt` 塞进图库要好。
//!
//! 纯逻辑：`cabin-fs-win` 的递归枚举与 UI 的说明文案共用同一份名单。

use std::path::{Path, PathBuf};

/// 视频扩展名（小写、无点）。图片沿用 [`crate::folder_kind::is_picture_name`]，
/// 这样「图片文件夹」上下文页签与图库不会一边认 jfif、另一边不认。
const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "avi", "wmv", "mkv", "webm", "flv", "mpg", "mpeg", "3gp", "3g2", "mts",
    "m2ts", "ts", "ogv",
];

/// 文件名是否属于图库收录的媒体：常见图片或视频。
pub fn is_media_name(name: &str) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    VIDEO_EXTENSIONS
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
        || crate::folder_kind::is_picture_name(name)
}

/// 集锦数量上限。原生也只允许少量集锦；20 个足够覆盖日常照片目录。
pub const MAX_COLLECTIONS: usize = 20;

/// 「管理集锦」里用户添加的额外目录，**不含**系统「图片」文件夹本身。
///
/// 持久化格式一行一个路径；空行与 `#` 开头的行忽略。读失败 / 文件损坏时宁可少几个
/// 集锦，也不能让图库打不开。
///
/// ```text
/// # Cabin gallery collections v1
/// D:\照片
/// \\nas\photos
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GalleryRoots {
    paths: Vec<PathBuf>,
}

impl GalleryRoots {
    pub fn new(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut roots = Self::default();
        for path in paths {
            roots.add(path);
        }
        roots
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub fn len(&self) -> usize {
        self.paths.len()
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.paths.iter().any(|root| same_path(root, path))
    }

    /// 返回 `false` 表示目录为空、已在集锦里，或已经到上限。
    pub fn add(&mut self, path: PathBuf) -> bool {
        if path.as_os_str().is_empty()
            || self.contains(&path)
            || self.paths.len() >= MAX_COLLECTIONS
        {
            return false;
        }
        self.paths.push(path);
        true
    }

    /// 返回 `false` 表示本来就不在集锦里。
    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.paths.len();
        self.paths.retain(|root| !same_path(root, path));
        self.paths.len() != before
    }

    pub fn serialize(&self) -> String {
        let mut text = String::from("# Cabin gallery collections v1\n");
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
    fn pictures_and_videos_are_included() {
        for name in ["a.jpg", "b.JPEG", "c.png", "d.heic", "e.mp4", "f.MKV", "g.mov"] {
            assert!(is_media_name(name), "{name} 应当进图库");
        }
    }

    #[test]
    fn documents_and_extensionless_files_are_excluded() {
        for name in ["readme.txt", "报告.docx", "archive.zip", "README", ".gitignore"] {
            assert!(!is_media_name(name), "{name} 不该进图库");
        }
    }

    #[test]
    fn a_dot_in_the_directory_part_does_not_count() {
        // 只看最后一段：`照片.v2/readme` 不能被当成 `.v2` 文件。
        assert!(!is_media_name("readme"));
        assert!(is_media_name("照片.v2.jpg"));
    }

    #[test]
    fn collections_are_case_insensitive_and_capped() {
        let mut roots = GalleryRoots::default();
        assert!(roots.add(PathBuf::from(r"D:\照片")));
        assert!(!roots.add(PathBuf::from(r"d:\照片")), "同一目录换个大小写不算新集锦");
        assert!(roots.contains(Path::new(r"D:\照片")));
        for index in 0..MAX_COLLECTIONS + 3 {
            roots.add(PathBuf::from(format!(r"D:\Collection{index}")));
        }
        assert_eq!(roots.len(), MAX_COLLECTIONS);
        assert!(roots.remove(Path::new(r"d:\照片")));
        assert!(!roots.remove(Path::new(r"D:\照片")));
        assert!(!roots.add(PathBuf::new()), "空路径不能加进集锦");
    }

    #[test]
    fn collections_round_trip_and_skip_comments() {
        let roots = GalleryRoots::new([
            PathBuf::from(r"D:\照片"),
            PathBuf::from(r"\\nas\photos"),
        ]);
        assert_eq!(GalleryRoots::parse(&roots.serialize()), roots);

        let messy = "# comment\n\n  D:\\A  \n# another\n";
        assert_eq!(
            GalleryRoots::parse(messy).paths(),
            [PathBuf::from(r"D:\A")]
        );
    }
}

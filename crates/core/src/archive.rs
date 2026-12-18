//! 压缩格式与候选名称。格式识别不代表系统已关联相应的 Shell 命令。

use std::path::Path;

use crate::ports::{PortError, PortResult};

/// Cabin 可创建的归档格式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArchiveFormat {
    #[default]
    Zip,
    SevenZip,
    Tar,
    TarGzip,
    TarBzip2,
    TarXz,
}

impl ArchiveFormat {
    /// 压缩选项中的格式名称。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::SevenZip => "7z",
            Self::Tar => "TAR",
            Self::TarGzip => "TAR.GZ",
            Self::TarBzip2 => "TAR.BZ2",
            Self::TarXz => "TAR.XZ",
        }
    }

    /// 生成归档名称用的后缀，包含起始的点。
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::SevenZip => ".7z",
            Self::Tar => ".tar",
            Self::TarGzip => ".tar.gz",
            Self::TarBzip2 => ".tar.bz2",
            Self::TarXz => ".tar.xz",
        }
    }

    /// 不带压缩滤镜的 TAR 没有压缩级别。
    pub const fn supports_level(self) -> bool {
        !matches!(self, Self::Tar)
    }
}

/// 为一次创建操作选定的容器与级别。空级别交给编解码器按默认值处理。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArchiveOptions {
    pub format: ArchiveFormat,
    pub level: Option<u8>,
}

impl ArchiveOptions {
    /// 用指定格式和默认压缩级别创建选项。
    pub const fn new(format: ArchiveFormat) -> Self {
        Self { format, level: None }
    }

    /// 校验可调级别。裸 TAR 只接受默认选项。
    pub fn validate(self) -> PortResult<()> {
        if self.level.is_some_and(|level| !self.format.supports_level() || !(1..=9).contains(&level)) {
            return Err(PortError::Unsupported("该归档格式的压缩级别"));
        }
        Ok(())
    }
}

/// 归档文件名去掉容器后缀后的默认文件夹名（`样例.tar.gz` → `样例`）。
///
/// 「解压到「<名>」」用它生成目标目录名。和 [`archive_stem`](crate::naming::archive_stem)
/// 只去一层扩展名不同：`.tar.gz` / `.tar.bz2` / `.tar.xz` / `.tar.zst` 是「容器 + 滤镜」，
/// 当成两层后缀一起去掉，否则会得到「样例.tar」这种看着像压缩包的目录名。
pub fn archive_folder_stem(name: &str) -> String {
    let name = name.trim_end_matches(['\\', '/']);
    let (stem, extension) = crate::naming::split_extension(name);
    let compound = matches!(
        extension.to_ascii_lowercase().as_str(),
        ".gz" | ".bz2" | ".xz" | ".zst"
    ) && crate::naming::split_extension(stem).1.eq_ignore_ascii_case(".tar");
    let stem = if compound {
        crate::naming::split_extension(stem).0
    } else {
        stem
    };
    if stem.is_empty() { name.to_string() } else { stem.to_string() }
}

/// 从 `tar.exe -v` 的一行输出里取出「刚写入的条目名」。
///
/// bsdtar 写 `a <名字>`；名字的字节按控制台代码页编码，解码留给平台层
/// （core 不依赖 `windows`，也不该假定它是 UTF-8）。名字可能为空——空名只计一条、
/// 不展示，所以这里仍返回 `Some("")` 而不是 `None`。
pub fn tar_written_entry(line: &[u8]) -> Option<&[u8]> {
    let name = line.strip_prefix(b"a ")?;
    // Windows 管道里是 CRLF：行尾的 `\r` 不是名字的一部分。
    Some(name.strip_suffix(b"\r").unwrap_or(name))
}

/// 识别应尝试查询 Shell 能力的归档后缀。真实浏览和提取仍由操作系统确认。
pub fn is_archive_path(path: &Path) -> bool {
    const EXTENSIONS: &[&str] = &[
        "zip", "7z", "rar", "tar", "cab", "tgz", "tbz", "tbz2", "txz", "tzst",
        "gz", "bz2", "xz", "zst", "cpio", "uu", "xar", "nupkg",
    ];
    path.extension().is_some_and(|ext| EXTENSIONS.iter().any(|candidate| ext.eq_ignore_ascii_case(candidate)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbose_entry_lines_yield_the_written_name() {
        assert_eq!(
            tar_written_entry(b"a report.docx"),
            Some(b"report.docx".as_slice())
        );
        // Windows 管道是 CRLF，行尾 `\r` 不能进名字。
        assert_eq!(tar_written_entry(b"a one.txt\r"), Some(b"one.txt".as_slice()));
        // 空名字仍算一条：只计条目数，不展示。
        assert_eq!(tar_written_entry(b"a \r"), Some(b"".as_slice()));
        for not_an_entry in [
            b"tar: warning".as_slice(),
            b"a".as_slice(),
            b"x a one.txt".as_slice(),
            b"".as_slice(),
        ] {
            assert_eq!(tar_written_entry(not_an_entry), None);
        }
    }

    #[test]
    fn archive_recognition_keeps_compound_extensions_and_ignores_suffix_lookalikes() {
        for name in ["示例.ZIP", "collection.7z", "backup.TAR.XZ", "backup.tbz2", "file.rar"] {
            assert!(is_archive_path(Path::new(name)));
        }
        for name in ["collection.7z.txt", "backup.tar.lnk", "book.xlsx", "文件"] {
            assert!(!is_archive_path(Path::new(name)));
        }
    }

    #[test]
    fn options_reject_nonnative_tuning_for_plain_tar_and_invalid_levels() {
        assert_eq!(ArchiveFormat::TarGzip.extension(), ".tar.gz");
        assert!(ArchiveOptions::new(ArchiveFormat::Tar).validate().is_ok());
        assert!(ArchiveOptions { format: ArchiveFormat::Tar, level: Some(5) }.validate().is_err());
        assert!(ArchiveOptions { format: ArchiveFormat::SevenZip, level: Some(9) }.validate().is_ok());
        assert!(ArchiveOptions { format: ArchiveFormat::Zip, level: Some(0) }.validate().is_err());
    }

    #[test]
    fn folder_name_drops_compound_archive_suffixes() {
        for (name, stem) in [
            ("样例.zip", "样例"),
            ("样例.ZIP", "样例"),
            ("样例.7z", "样例"),
            ("样例.tar", "样例"),
            ("样例.tar.gz", "样例"),
            ("样例.TAR.GZ", "样例"),
            ("样例.tar.bz2", "样例"),
            ("样例.tar.xz", "样例"),
            ("样例.tgz", "样例"),
            // 单层滤镜后缀不能把主干也吃掉。
            ("备份.gz", "备份"),
            ("报告.docx", "报告"),
        ] {
            assert_eq!(archive_folder_stem(name), stem, "{name}");
        }
        // 点开头没有扩展名，整个名字都是主干；空主干不能生成空目录名。
        assert_eq!(archive_folder_stem(".gitignore"), ".gitignore");
        assert_eq!(archive_folder_stem(".zip"), ".zip");
    }
}

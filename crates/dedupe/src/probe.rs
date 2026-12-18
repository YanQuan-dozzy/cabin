//! 文件探测：一次 `stat` 拿到分组需要的信息，并给出跳过原因。
//!
//! 平台差异只在这一层：
//! - **软链接 / 重解析点**：标准库的 `symlink_metadata` 跨平台可用；
//! - **云占位符**：Windows 的文件属性里有 `OFFLINE` / `RECALL_ON_*` 位，标准库
//!   `MetadataExt::file_attributes` 就能读，不需要 `windows` crate；
//! - **硬链接身份**：Unix 有 `(dev, ino)`；Windows 的 `file_index` 在标准库里还没稳定
//!   （`windows_by_handle`），所以 [`StdProbe`] 在 Windows 上返回 `None`，
//!   由平台层用 [`WithIdentity`] 补一层（见 `cabin_fs_win::dedupe_probe`）。

use std::fmt;
use std::path::Path;
use std::time::SystemTime;

/// 文件在卷里的身份：`(卷序列号 / 设备号, 文件索引 / inode)`。
///
/// 两个路径身份相同 = 同一份数据挂了两个名字（硬链接），删掉一个不省空间。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileIdentity {
    pub volume: u64,
    pub index: u64,
}

/// 一个可以参与查重的普通文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbedFile {
    pub len: u64,
    /// `None` 表示这个平台/这一层给不出身份，硬链接无法识别（保守地当成两个不同文件）。
    pub identity: Option<FileIdentity>,
    /// 「建议保留」用修改时间挑最旧的一份；读不到时按路径排序，结果仍然确定。
    pub modified: Option<SystemTime>,
}

/// 没进候选集的原因。全部是**正常情况**，不是错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SkipReason {
    /// 符号链接 / 目录联接：跟进去会成环，内容也会在别处再扫到一次。
    Symlink,
    /// 云占位符（仅联机可用）：读它会把文件从云端拉下来。
    CloudPlaceholder,
    /// 目录、设备等非普通文件。
    NotRegular,
    /// 读不到属性（权限不足、扫描途中被删）。
    Unreadable,
}

impl SkipReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Symlink => "链接",
            Self::CloudPlaceholder => "云占位符",
            Self::NotRegular => "非普通文件",
            Self::Unreadable => "不可读",
        }
    }
}

/// `probe` 的结果：要么是一个候选文件，要么是跳过原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    File(ProbedFile),
    Skipped(SkipReason),
}

/// 探测一个路径。测试注入假实现，平台层注入带文件身份的实现。
pub trait FileProbe: Send + Sync {
    fn probe(&self, path: &Path) -> ProbeOutcome;

    /// 遍历阶段用的探测：调用方已经通过 `DirEntry::metadata` 拿到目录项元数据。
    ///
    /// Windows 上这份元数据是 `FindFirstFile` 顺带返回的，比按路径再 `stat` 一次省一次
    /// 系统调用。默认退回 [`FileProbe::probe`]，只覆盖了元数据快路径的实现才需要重写。
    fn probe_entry(&self, path: &Path, meta: &std::fs::Metadata) -> ProbeOutcome {
        let _ = meta;
        self.probe(path)
    }

    /// 为候选文件补硬链接身份。
    ///
    /// 默认 `None`：身份已经由 `probe` 给出（Unix 的 `(dev, ino)` 或测试注入的假身份）。
    /// 扫描只在「同大小且不止一个文件」的分组里调用它——Windows 上取身份要开一次句柄，
    /// 给所有文件都开一遍在几十万文件的目录里是纯粹的浪费。
    fn identity(&self, _path: &Path) -> Option<FileIdentity> {
        None
    }
}

/// 纯标准库的探测：跨平台，Windows 上额外认云占位符与重解析点。
#[derive(Clone, Copy, Debug, Default)]
pub struct StdProbe;

impl FileProbe for StdProbe {
    fn probe(&self, path: &Path) -> ProbeOutcome {
        // `symlink_metadata` 不跟随链接：链接本身的大小与目标无关，跟进去还会成环。
        let meta = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(_) => return ProbeOutcome::Skipped(SkipReason::Unreadable),
        };
        probe_metadata(&meta)
    }

    fn probe_entry(&self, _path: &Path, meta: &std::fs::Metadata) -> ProbeOutcome {
        // `DirEntry::metadata` 在 Windows 上直接复用目录枚举结果，Unix 上也是 lstat 语义。
        probe_metadata(meta)
    }
}

/// 从已拿到的元数据判定跳过原因并组装候选；`probe` 与 `probe_entry` 共用。
fn probe_metadata(meta: &std::fs::Metadata) -> ProbeOutcome {
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        return ProbeOutcome::Skipped(SkipReason::Symlink);
    }
    if !file_type.is_file() {
        return ProbeOutcome::Skipped(SkipReason::NotRegular);
    }
    if let Some(reason) = platform_skip(meta) {
        return ProbeOutcome::Skipped(reason);
    }
    ProbeOutcome::File(ProbedFile {
        len: meta.len(),
        identity: platform_identity(meta),
        modified: meta.modified().ok(),
    })
}

/// 给任意 probe 补一层文件身份。
///
/// Windows 的标准库拿不到 `nFileIndex`（`windows_by_handle` 还没稳定），但平台层
/// （`cabin-fs-win`）能通过 `GetFileInformationByHandle` 拿到。这里只接受一个函数指针，
/// 保持本 crate 不依赖 `windows`。
pub struct WithIdentity<P> {
    inner: P,
    identity: fn(&Path) -> Option<FileIdentity>,
}

impl<P: fmt::Debug> fmt::Debug for WithIdentity<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WithIdentity").field("inner", &self.inner).finish()
    }
}

impl<P> WithIdentity<P> {
    pub fn new(inner: P, identity: fn(&Path) -> Option<FileIdentity>) -> Self {
        Self { inner, identity }
    }
}

impl<P: FileProbe> FileProbe for WithIdentity<P> {
    fn probe(&self, path: &Path) -> ProbeOutcome {
        match self.inner.probe(path) {
            ProbeOutcome::File(mut file) => {
                if file.identity.is_none() {
                    file.identity = (self.identity)(path);
                }
                ProbeOutcome::File(file)
            }
            other => other,
        }
    }

    fn probe_entry(&self, path: &Path, meta: &std::fs::Metadata) -> ProbeOutcome {
        // 遍历阶段只关心大小与属性；身份留到同大小分组后再按需补。
        self.inner.probe_entry(path, meta)
    }

    fn identity(&self, path: &Path) -> Option<FileIdentity> {
        (self.identity)(path)
    }
}

#[cfg(unix)]
fn platform_identity(meta: &std::fs::Metadata) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    Some(FileIdentity {
        volume: meta.dev(),
        index: meta.ino(),
    })
}

#[cfg(not(unix))]
fn platform_identity(_meta: &std::fs::Metadata) -> Option<FileIdentity> {
    // Windows：标准库没有稳定的 `file_index`，交给 `WithIdentity` 补。
    None
}

/// 重解析点：符号链接 / 目录联接 / OneDrive 同步根都会置这一位。
#[cfg(any(windows, test))]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
/// 离线文件。
#[cfg(any(windows, test))]
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
/// 打开时要回填（云占位符）。
#[cfg(any(windows, test))]
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
/// 首次访问数据时要回填（OneDrive 的「仅联机」）。
#[cfg(any(windows, test))]
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// 只按属性位判定跳过原因（Windows 语义，但在任何平台上都能单测）。
///
/// **顺序是契约**：云占位符同时带 `REPARSE_POINT`（cloud 标签就是一层重解析点），
/// 先判重解析点会把「仅联机」的 OneDrive 文件全算成符号链接——`skipped_cloud` 恒为 0，
/// 而且 `Symlink` 的"跟进去会成环"这层理由对云文件根本不成立。
#[cfg(any(windows, test))]
fn skip_for_attributes(attributes: u32) -> Option<SkipReason> {
    if attributes
        & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
    {
        return Some(SkipReason::CloudPlaceholder);
    }
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Some(SkipReason::Symlink);
    }
    None
}

#[cfg(windows)]
fn platform_skip(meta: &std::fs::Metadata) -> Option<SkipReason> {
    use std::os::windows::fs::MetadataExt;

    skip_for_attributes(meta.file_attributes())
}

#[cfg(not(windows))]
fn platform_skip(_meta: &std::fs::Metadata) -> Option<SkipReason> {
    // 其它平台没有「云占位符」这层属性；符号链接已经由 `file_type` 判掉。
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{cleanup, temp_root};

    /// OneDrive「仅联机」文件同时带重解析点与回填位：必须记成云占位符而不是链接。
    #[test]
    fn cloud_placeholder_wins_over_the_reparse_point_flag() {
        assert_eq!(
            skip_for_attributes(FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS),
            Some(SkipReason::CloudPlaceholder)
        );
        assert_eq!(
            skip_for_attributes(FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_OPEN),
            Some(SkipReason::CloudPlaceholder)
        );
        assert_eq!(
            skip_for_attributes(FILE_ATTRIBUTE_OFFLINE),
            Some(SkipReason::CloudPlaceholder),
            "离线文件同样读不动，算云占位符"
        );
    }

    #[test]
    fn plain_reparse_point_stays_a_link_and_ordinary_files_are_kept() {
        assert_eq!(
            skip_for_attributes(FILE_ATTRIBUTE_REPARSE_POINT),
            Some(SkipReason::Symlink)
        );
        assert_eq!(skip_for_attributes(0), None);
        assert_eq!(skip_for_attributes(0x0000_0020), None, "ARCHIVE 位不该触发跳过");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_is_skipped_and_counted_as_link() {
        let root = temp_root("probe-symlink");
        let target = root.join("target.txt");
        std::fs::write(&target, b"data").expect("写目标文件");
        let link = root.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("建符号链接");

        assert_eq!(
            StdProbe.probe(&link),
            ProbeOutcome::Skipped(SkipReason::Symlink),
            "链接本身不能进候选集"
        );
        assert!(matches!(StdProbe.probe(&target), ProbeOutcome::File(_)));
        cleanup(&root);
    }

    #[test]
    fn directory_is_not_a_candidate() {
        let root = temp_root("probe-dir");
        assert_eq!(
            StdProbe.probe(&root),
            ProbeOutcome::Skipped(SkipReason::NotRegular)
        );
        cleanup(&root);
    }

    #[test]
    fn missing_file_is_unreadable_not_a_panic() {
        let root = temp_root("probe-missing");
        assert_eq!(
            StdProbe.probe(&root.join("nope.bin")),
            ProbeOutcome::Skipped(SkipReason::Unreadable)
        );
        cleanup(&root);
    }

    #[test]
    fn with_identity_fills_only_missing_identities() {
        /// 模拟一个「拿不到身份」的平台（Windows 的 `StdProbe` 就是这样）。
        #[derive(Debug)]
        struct NoIdentity;
        impl FileProbe for NoIdentity {
            fn probe(&self, path: &Path) -> ProbeOutcome {
                match StdProbe.probe(path) {
                    ProbeOutcome::File(mut file) => {
                        file.identity = None;
                        ProbeOutcome::File(file)
                    }
                    other => other,
                }
            }
        }
        fn fixed(_: &Path) -> Option<FileIdentity> {
            Some(FileIdentity {
                volume: 7,
                index: 42,
            })
        }
        let root = temp_root("probe-identity");
        let file = root.join("a.bin");
        std::fs::write(&file, b"abc").expect("写文件");
        let injected = FileIdentity {
            volume: 7,
            index: 42,
        };
        let probe = WithIdentity::new(NoIdentity, fixed);
        match probe.probe(&file) {
            ProbeOutcome::File(probed) => assert_eq!(probed.identity, Some(injected)),
            other => panic!("应当是文件：{other:?}"),
        }
        // 跳过项不受身份注入影响。
        assert_eq!(
            probe.probe(&root.join("missing")),
            ProbeOutcome::Skipped(SkipReason::Unreadable)
        );
        cleanup(&root);
    }

    /// 遍历阶段用 `probe_entry` 时不碰文件身份；身份等分组后再按需查。
    #[test]
    fn with_identity_defers_lookup_when_entry_metadata_is_available() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static LOOKUPS: AtomicUsize = AtomicUsize::new(0);
        fn counted(_: &Path) -> Option<FileIdentity> {
            LOOKUPS.fetch_add(1, Ordering::Relaxed);
            Some(FileIdentity {
                volume: 7,
                index: 42,
            })
        }
        let root = temp_root("probe-deferred-identity");
        let file = root.join("a.bin");
        std::fs::write(&file, b"abc").expect("写文件");
        let meta = std::fs::symlink_metadata(&file).expect("读元数据");
        let probe = WithIdentity::new(StdProbe, counted);
        match probe.probe_entry(&file, &meta) {
            // 身份只能来自元数据本身：Windows 的标准库拿不到 `nFileIndex`，这里是 `None`；
            // Unix 的 `(dev, ino)` 直接在 `Metadata` 里。两边都不该调用注入的查询函数
            // （下面的 LOOKUPS 断言守住这一点），所以按平台实现比对，而不是写死 `None`。
            ProbeOutcome::File(probed) => assert_eq!(probed.identity, platform_identity(&meta)),
            other => panic!("应当是文件：{other:?}"),
        }
        assert_eq!(LOOKUPS.load(Ordering::Relaxed), 0, "遍历阶段不该开句柄查身份");
        assert_eq!(
            probe.identity(&file),
            Some(FileIdentity {
                volume: 7,
                index: 42,
            })
        );
        assert_eq!(LOOKUPS.load(Ordering::Relaxed), 1);
        cleanup(&root);
    }
}

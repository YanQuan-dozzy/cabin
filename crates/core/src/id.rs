//! 位置标识（D2：PIDL 优先）。
//!
//! 一个 `EntryId` 回答的问题是"**这是哪儿**"，而不是"这在哪个盘上"。原生 Explorer 的第一性
//! 差异就在这里：`C:\Windows` 与 `\\wsl$\Ubuntu\etc` 与 `shell:RecycleBinFolder` 与压缩包内的
//! 一个文件，在 Explorer 眼里是同一类东西。所以本类型的第一变体是 PIDL，路径只是快路径。

use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

/// 一段不透明的 PIDL 字节（原始 `ITEMIDLIST` 布局，含结尾的双 0）。
///
/// 类型放在 core 是为了让 `EntryId` 不依赖 `windows` crate；解释字节、调用 Shell 一律由
/// `cabin-shell-win` 负责。构造时不做任何校验——字节来自 Shell，反过来只用于"还给" Shell 当 key。
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Pidl(Arc<[u8]>);

impl Pidl {
    /// 从原始字节构造。`bytes` 必须是完整的 PIDL（以全 0 的 `u16` 结尾）。
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Self {
        Self(bytes.into())
    }

    /// 原始字节视图，可直接转成 `*const ITEMIDLIST` 交还给 Shell。
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn len_bytes(&self) -> usize {
        self.0.len()
    }
}

impl fmt::Debug for Pidl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // PIDL 可能上千字节，日志里只需要"能区分两个位置"。
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.0.hash(&mut hasher);
        write!(f, "pidl({}B, #{:08x})", self.0.len(), hasher.finish() as u32)
    }
}

/// 目录项或位置的标识。
///
/// **相等性按来源判定**：同一个位置如果分别以 `Pidl` 和 `Path` 形式出现，两者不相等。这是刻意的
/// ——比较在热路径上（选择模型、diff），不能为了"语义正确"去调 Shell 解析。跨来源的同一性统一
/// 靠 `FileId`（NTFS 稳定标识，rename 不换 id）来对齐。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum EntryId {
    /// 虚拟聚合位置「此电脑」。
    ///
    /// 没有路径也没有 PIDL：内容由 `fs-win` 的盘符枚举 + 已知文件夹拼出来。
    /// 单独做一个变体，避免拿一个假的 PIDL 当哨兵，也让历史栈 / 标签能原样记住它。
    ThisPc,
    /// 虚拟聚合位置「主页 / 快速访问」。由 Cabin 汇总固定项、常用文件夹和最近使用的文件。
    Home,
    /// 虚拟聚合位置「图库」：把「图片」已知文件夹（含子目录）里的照片和视频汇成一页。
    ///
    /// 与主页一样没有路径也没有 PIDL：内容来自 Cabin 自己的递归枚举，不是一次 Shell 目录枚举，
    /// 单独做变体才能让历史、标签和会话序列化原样记住它。
    Gallery,
    /// 回收站命名空间（`shell:RecycleBinFolder`）。
    ///
    /// 为什么不直接存成 PIDL：`FolderKind` 需要按位置判定「回收站工具」页签、默认列与
    /// 删除语义，而 PIDL 是不透明字节，core 无法安全识别。给出专属变体后，平台层负责
    /// 把它换成已知文件夹 PIDL，core 只按语义分派。
    RecycleBin,
    /// 网络发现的根。服务器和共享仍保留各自的 PIDL 或 UNC 路径。
    Network,
    /// 非文件系统命名空间：MTP 手机、`\\wsl$`、压缩包内、库、搜索结果、控制面板。
    Pidl(Arc<Pidl>),
    /// NTFS 稳定标识，与 USN 索引（M3）对齐用。
    FileId { volume: u32, index: u64 },
    /// 兜底 / 快路径：已知是本地路径时，省一次 Shell 解析。
    Path(Arc<Path>),
}

impl EntryId {
    pub fn from_pidl(pidl: Pidl) -> Self {
        Self::Pidl(Arc::new(pidl))
    }

    pub fn from_path(path: impl Into<Arc<Path>>) -> Self {
        Self::Path(path.into())
    }

    /// 本地文件系统路径。虚拟位置返回 `None`——这是 D2 的核心约束，调用方必须处理。
    pub fn as_path(&self) -> Option<&Path> {
        match self {
            Self::Path(path) => Some(path),
            // PIDL 也可能有文件系统路径，但要走 Shell 解析（且可能失败），不在纯 Rust 层做。
            Self::Home
            | Self::Gallery
            | Self::Network
            | Self::RecycleBin
            | Self::ThisPc
            | Self::Pidl(_)
            | Self::FileId { .. } => None,
        }
    }

    /// 是否**确定**不是本地文件系统（不能再走 `std::fs`）。
    pub fn is_known_virtual(&self) -> bool {
        matches!(
            self,
            Self::Home | Self::Gallery | Self::Network | Self::RecycleBin | Self::ThisPc | Self::Pidl(_)
        )
    }

    pub fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

impl From<&Path> for EntryId {
    fn from(path: &Path) -> Self {
        Self::from_path(Arc::from(path))
    }
}

impl From<std::path::PathBuf> for EntryId {
    fn from(path: std::path::PathBuf) -> Self {
        Self::from_path(Arc::from(path.as_path()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_and_pidl_are_never_equal() {
        // 同一个位置、两种来源：不相等。比较必须廉价，跨来源对齐靠 FileId。
        let by_path = EntryId::from_path(Path::new("C:/Windows"));
        let by_pidl = EntryId::from_pidl(Pidl::from_bytes([0u8; 8].as_slice()));
        assert_ne!(by_path, by_pidl);
        assert!(!by_path.same_kind(&by_pidl));
    }

    #[test]
    fn virtual_entries_have_no_path() {
        let id = EntryId::from_pidl(Pidl::from_bytes([1u8, 2, 3, 0, 0].as_slice()));
        assert!(id.as_path().is_none());
        assert!(id.is_known_virtual());
    }

    #[test]
    fn this_pc_is_virtual_and_has_no_path() {
        assert!(EntryId::ThisPc.as_path().is_none());
        assert!(EntryId::ThisPc.is_known_virtual());
        assert_ne!(EntryId::ThisPc, EntryId::from_path(Path::new("C:/")));
    }

    #[test]
    fn gallery_is_virtual_and_has_no_path() {
        assert!(EntryId::Gallery.as_path().is_none());
        assert!(EntryId::Gallery.is_known_virtual());
        assert_ne!(EntryId::Gallery, EntryId::Home);
        assert_ne!(EntryId::Gallery, EntryId::ThisPc);
    }

    #[test]
    fn recycle_bin_is_a_known_virtual_location() {
        assert!(EntryId::RecycleBin.as_path().is_none());
        assert!(EntryId::RecycleBin.is_known_virtual());
        assert_ne!(EntryId::RecycleBin, EntryId::ThisPc);
        assert_ne!(
            EntryId::RecycleBin,
            EntryId::from_pidl(Pidl::from_bytes([0u8; 8].as_slice()))
        );
    }

    #[test]
    fn pidl_clone_shares_bytes() {
        let pidl = Pidl::from_bytes(vec![7u8; 4096]);
        let a = EntryId::from_pidl(pidl);
        let b = a.clone();
        match (&a, &b) {
            (EntryId::Pidl(left), EntryId::Pidl(right)) => assert!(Arc::ptr_eq(left, right)),
            _ => panic!("variant changed"),
        }
    }
}

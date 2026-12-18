//! 查重用的文件探测：把平台能给的文件身份补进 `cabin-dedupe` 的 `StdProbe`。
//!
//! Windows 的标准库还没稳定暴露 `nFileIndex`（`windows_by_handle`），但硬链接识别非要它
//! 不可——同一份数据挂两个名字，删掉一个不省空间，报成「重复」就是在骗用户。
//! 这里用 `GetFileInformationByHandle`（`native::identity`）补上 `(卷序列号, 文件索引)`。
//!
//! 代价是每个需要判重的文件多一次只读属性句柄的打开；扫描只在「同大小且不止一个文件」
//! 的分组里按需调用它（`FileProbe::identity`），大小唯一的文件不会为此开句柄。
//! 其它平台用 `StdProbe` 自带的 `(dev, ino)`，不需要这一层。

/// 给查重扫描准备的 probe。
///
/// 调用方（UI）只看到 `dyn FileProbe`，不需要知道当前平台有没有硬链接身份。
pub fn dedupe_probe() -> Box<dyn cabin_dedupe::FileProbe> {
    #[cfg(windows)]
    {
        /// `native_identity` 返回 `(卷序列号, 文件索引, 属性)`；查重只要前两项。
        fn identity(path: &std::path::Path) -> Option<cabin_dedupe::FileIdentity> {
            match crate::native_identity(path) {
                Ok((volume, index, _)) => Some(cabin_dedupe::FileIdentity {
                    volume: u64::from(volume),
                    index,
                }),
                // 打不开就返回 `None`：查重会把两条路径当不同文件，宁可多报也不错报。
                Err(_) => None,
            }
        }
        Box::new(cabin_dedupe::WithIdentity::new(
            cabin_dedupe::StdProbe,
            identity,
        ))
    }
    #[cfg(not(windows))]
    {
        Box::new(cabin_dedupe::StdProbe)
    }
}

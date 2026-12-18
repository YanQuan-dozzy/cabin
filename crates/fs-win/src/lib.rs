//! # cabin-fs-win
//!
//! 本地文件系统的**快路径**：能拿到 `std::fs` 的地方就不走 COM。
//!
//! 它只对"确实有本地路径"的项有效（D2 的代价）：MTP 手机、`\\wsl$`、压缩包内一律走
//! `cabin-shell-win`。这里实现的是 `ShellPort` 的一个**子集语义**——同一份 `Entry` 模型，
//! 但只在 `EntryId::Path` 上工作。
//!
//! 另外带一层 **NTFS 索引底座**（`usn` / `native` / `index` / `volume`）：MFT 枚举、
//! USN 变更读取与紧凑列存索引。它只服务 `cabin-search` 的全盘搜索，不是 UI 目录枚举；
//! 移植来源与许可证见 `THIRD-PARTY-NOTICES.md`。

/// 移植模块沿用的轻量断言：条件不成立时返回 `Err(String)`，由 `?` 转成 crate 的错误类型。
#[cfg(windows)]
macro_rules! ensure {
    ($cond:expr, $($arg:tt)*) => {
        if !$cond {
            return Err(format!($($arg)*).into());
        }
    };
}

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cabin_core::entry::{Entry, FileAttrs, FileTime};
use cabin_core::id::EntryId;
use cabin_core::ports::{CancelToken, PortError, PortResult};
use cabin_core::sort::NameOrder;

mod drives;
pub use cloud::{is_sync_root_location, path_cloud_traits};
pub use drives::{DriveInfo, DriveSpace, drive_mask, drives, is_ntfs, is_remote_root, remote_search_roots};
mod volume_label;
pub use volume_label::VolumeLabelTarget;

mod completion;
pub use completion::{
    CompletionScan, CompletionSnapshot, InlineCompletion, PathCompletion, complete_path,
    completed_draft, inline_completion, split_completion,
};

mod preview;
pub use preview::{TextEncoding, TextPreview, decode_with_codepage, read_text_preview};
mod media;
pub use media::media_preview_uri;
mod gallery;
pub use gallery::{gallery_entries, gallery_entries_streaming};
mod listing_cache;
pub use listing_cache::{ListingCache, MAX_SNAPSHOT_ENTRIES, MAX_SNAPSHOTS};

mod dedupe;
pub use dedupe::dedupe_probe;

#[cfg(windows)]
mod content_search;
#[cfg(windows)]
pub use content_search::{
    ALL_DRIVES_SCAN_BUDGET, FOLDER_SCAN_BUDGET, LocalContentScan, LocalScanBudget,
    content_search_entries, search_contents_locally,
};

mod watch;
pub use watch::{DirChange, DirWatcher};

#[cfg(windows)]
mod folder_size;
mod flatten;
pub use flatten::{FlattenReport, flatten_folder};
mod streams;
pub use streams::{StreamInfo, delete_stream, list_streams, read_stream, stream_path, write_stream};
#[cfg(windows)]
pub mod cloud;
#[cfg(windows)]
pub use folder_size::{folder_size, format_size, FolderSize, SizeError};


#[cfg(windows)]
mod index;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod usn;
#[cfg(windows)]
mod volume;
#[cfg(windows)]
mod host;

#[cfg(windows)]
pub use host::{Event as IndexEvent, IndexHost, IndexSearch, is_elevated};
#[cfg(windows)]
pub use index::{excluded_name, Attributes, Index, Names, VolumeIndex};
#[cfg(windows)]
pub use native::{
    directory as enumerate_native, identity as native_identity, volume_root, Entry as NativeEntry,
};
#[cfg(windows)]
pub use usn::{Journal, Page, Record, Volume as UsnVolume};
#[cfg(windows)]
pub use volume::{build_from_mft, build_from_scan};

/// 每枚举多少项检查一次取消。查得太勤会拖慢 10 万项目录，太懒则切目录时卡住。
const CANCEL_CHECK_INTERVAL: usize = 256;

/// 把一个路径解析成 `EntryId`（存在性检查）。
pub fn resolve_path(target: &str) -> PortResult<EntryId> {
    let path = PathBuf::from(target);
    if !path.exists() {
        return Err(PortError::NotFound);
    }
    Ok(EntryId::from_path(Arc::from(path.as_path())))
}

/// 枚举一个本地目录。
///
/// 只填**一次枚举就能拿到**的元数据（名称、属性、大小、修改时间）——这几项在 Windows 上是
/// `FindFirstFile/FindNextFile` 顺带返回的，零额外系统调用。缩略图与详细属性是后续批次（M1）。
pub fn enumerate_dir(dir: &Path, cancel: &CancelToken) -> PortResult<Vec<Entry>> {
    cancel.check()?;
    let parent = Arc::new(EntryId::from_path(Arc::from(dir)));

    let read_dir = std::fs::read_dir(dir).map_err(map_io_error)?;
    let mut entries = Vec::with_capacity(64);

    for (index, item) in read_dir.enumerate() {
        if index % CANCEL_CHECK_INTERVAL == 0 {
            cancel.check()?;
        }
        let Ok(item) = item else {
            // 单项读失败（权限/竞态删除）不该让整个目录失败——Explorer 也是跳过继续。
            continue;
        };

        let name = item.file_name();
        let Some(name) = name.to_str() else {
            // 非 UTF-8 文件名：Windows 上应当不可能（NTFS 是 UTF-16），真遇到就跳过而不是 panic。
            continue;
        };

        // 用 symlink_metadata 语义：不给快捷方式/符号链接解引用，否则图标与"类型"列会对不上。
        // `DirEntry::metadata` 在 Windows 上直接复用 `FindFirstFile` 的结果，不额外开句柄。
        let Ok(meta) = item.metadata() else {
            continue;
        };

        entries.push(build_entry(&parent, name, item.path(), &meta));
    }

    Ok(entries)
}

/// 读单个目录项的元数据（增量对账用）。
///
/// 目录监听只报**文件名**，不报大小与修改时间；增量刷新时必须补这一次 `stat`，
/// 否则新行的大小与日期是空的，改过的文件也看不出变化。
///
/// 返回 `None` 表示这一项在这期间已经没了（删除 / 改名 / 权限被收回）——那是常态，
/// 调用方直接跳过即可，不要当成错误。
pub fn entry_for(dir: &Path, name: &str) -> Option<Entry> {
    read_entry(dir, name).ok()
}

/// 读取单项元数据，保留「已消失」与「暂时读不到」的区别，供目录监听对账。
pub fn read_entry(dir: &Path, name: &str) -> PortResult<Entry> {
    let path = dir.join(name);
    // 与枚举用同一套语义（不解引用符号链接），否则同一行在两轮里的属性会不一致。
    let meta = std::fs::symlink_metadata(&path).map_err(map_io_error)?;
    let parent = Arc::new(EntryId::from_path(Arc::from(dir)));
    Ok(build_entry(&parent, name, path, &meta))
}

/// 由 `FindFirstFile` / `stat` 的结果拼一个 `Entry`。枚举与增量刷新共用，避免两处字段走样。
fn build_entry(
    parent: &Arc<EntryId>,
    name: &str,
    path: PathBuf,
    meta: &std::fs::Metadata,
) -> Entry {
    let attrs = FileAttrs(metadata_attributes(meta));
    Entry::new(
        EntryId::from_path(Arc::from(path.as_path())),
        name,
        parent.clone(),
        attrs,
    )
    .with_size(if attrs.contains(FileAttrs::DIRECTORY) {
        0
    } else {
        meta.len()
    })
    .with_mtime(
        meta.modified()
            .map(FileTime::from_system_time)
            .unwrap_or(FileTime::ZERO),
    )
    // 「创建日期」列依赖 ctime：枚举与增量刷新都走这里，少一处就会让新行日期变空。
    .with_ctime(
        meta.created()
            .map(FileTime::from_system_time)
            .unwrap_or(FileTime::ZERO),
    )
    // 「访问日期」列同样来自这次枚举顺带返回的时间，不额外问系统。
    .with_atime(
        meta.accessed()
            .map(FileTime::from_system_time)
            .unwrap_or(FileTime::ZERO),
    )
}

#[cfg(windows)]
pub(crate) fn metadata_attributes(meta: &std::fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes()
}

#[cfg(not(windows))]
pub(crate) fn metadata_attributes(_meta: &std::fs::Metadata) -> u32 {
    0
}

fn map_io_error(error: std::io::Error) -> PortError {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound => PortError::NotFound,
        ErrorKind::PermissionDenied => PortError::AccessDenied,
        _ => PortError::Io(error.to_string()),
    }
}

/// `StrCmpLogicalW`：Explorer 的排序就是它。
///
/// 用系统实现而不是自研，因为差异会出现在"上千个文件里有两三个顺序不对"这种地方——
/// 用户说不清哪里怪，但会一眼看出来。
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsNameOrder;

#[cfg(windows)]
impl NameOrder for WindowsNameOrder {
    fn compare(&self, a: &str, b: &str) -> std::cmp::Ordering {
        use std::mem::MaybeUninit;
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::UI::Shell::StrCmpLogicalW;

        // 常见文件名（UTF-16 不超过 255 码元）走栈上的 `MaybeUninit` 缓冲，不每次比较
        // 都在堆上造两个 `HSTRING`：大目录排序是 `n log n` 次比较，每条文件名两次分配。
        // UTF-8 字节数 ≥ UTF-16 码元数，所以字节长度小于缓冲就一定能放下。
        const INLINE: usize = 260;
        let fill = |text: &str, buffer: &mut [MaybeUninit<u16>; INLINE]| {
            let mut len = 0usize;
            for unit in text.encode_utf16() {
                buffer[len].write(unit);
                len += 1;
            }
            buffer[len].write(0);
        };
        if a.len() < INLINE && b.len() < INLINE {
            let mut left = [MaybeUninit::<u16>::uninit(); INLINE];
            let mut right = [MaybeUninit::<u16>::uninit(); INLINE];
            fill(a, &mut left);
            fill(b, &mut right);
            // SAFETY: 两个缓冲都填了 NUL（写满 `encode_utf16` 的全部码元后补 0），
            // 在调用期间存活；`PCWSTR` 指向已初始化的 u16 序列。
            let result = unsafe {
                StrCmpLogicalW(
                    PCWSTR(left.as_ptr().cast()),
                    PCWSTR(right.as_ptr().cast()),
                )
            };
            return result.cmp(&0);
        }

        let left = HSTRING::from(a);
        let right = HSTRING::from(b);
        // SAFETY: 两个 HSTRING 在整个调用期间存活，指向有效 UTF-16 缓冲。
        let result = unsafe { StrCmpLogicalW(&left, &right) };
        result.cmp(&0)
    }
}

#[cfg(not(windows))]
impl NameOrder for WindowsNameOrder {
    fn compare(&self, a: &str, b: &str) -> std::cmp::Ordering {
        cabin_core::sort::compare_natural(a, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows 名称排序：常见短名走栈缓冲、超长名退回 HSTRING，两条路径语义一致。
    #[cfg(windows)]
    #[test]
    fn windows_name_order_handles_inline_and_overlong_names() {
        let order = WindowsNameOrder;
        assert_eq!(order.compare("Report2.txt", "Report10.txt"), std::cmp::Ordering::Less);
        assert_eq!(order.compare("报告2", "报告10"), std::cmp::Ordering::Less);

        let long_suffix = |number: &str| format!("{}{number}", "a".repeat(300));
        assert_eq!(
            order.compare(&long_suffix("2"), &long_suffix("10")),
            std::cmp::Ordering::Less,
            "超过 260 字节走 HSTRING 回退路径仍按自然序"
        );
    }

    #[test]
    fn missing_path_is_not_found() {
        let err = resolve_path("Z:/definitely-not-here-9f3a").unwrap_err();
        assert_eq!(err, PortError::NotFound);
    }

    #[test]
    fn enumerating_a_real_directory_returns_entries() {
        // 用 CARGO_MANIFEST_DIR 而不是硬编码路径：在任何机器上都成立。
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let entries = enumerate_dir(dir, &CancelToken::new()).unwrap();
        assert!(
            entries.iter().any(|entry| entry.name() == "Cargo.toml"),
            "至少要能看见 Cargo.toml"
        );
        assert!(entries.iter().all(|entry| !entry.name().is_empty()));
    }

    #[test]
    fn cancelled_enumeration_stops() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(
            enumerate_dir(dir, &cancel).unwrap_err(),
            PortError::Cancelled
        );
    }

    /// `ERROR_MORE_DATA` 之后要按所需长度扩容，并保留「翻倍」的下限。
    #[cfg(windows)]
    #[test]
    fn a_long_key_name_grows_the_buffer_to_the_size_the_api_asked_for() {
        assert_eq!(grown_name_buffer(600, 256), Some(600));
        assert_eq!(grown_name_buffer(300, 256), Some(512), "所需小于当前两倍时仍翻倍");
        assert_eq!(grown_name_buffer(MAX_SUBKEY_NAME + 1, 256), None, "病态长度要放弃这一项");
    }

    /// 枚举 `HKCU\Software` 必须能列出几条无论装了什么软件都在的子键。
    #[cfg(windows)]
    #[test]
    fn enumerating_a_known_key_returns_its_subkeys() {
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_READ, RegOpenKeyExW};
        use windows::core::w;

        let mut software = windows::Win32::System::Registry::HKEY::default();
        // SAFETY: 常量 `w!("Software")` 自带 NUL 结尾；`software` 是本地变量，
        // 成功后由 `RegistryKey` 负责 `RegCloseKey`。
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software"),
                None,
                KEY_READ,
                &mut software,
            )
        };
        assert_eq!(status.0, 0, "HKCU\\Software 必须能打开");
        let software = RegistryKey(software);

        let names = enum_subkeys(software.0);
        let found: Vec<String> = names
            .iter()
            .map(|name| String::from_utf16_lossy(name))
            .collect();
        assert!(found.iter().any(|name| name == "Classes"), "缺少 Classes：{found:?}");
        assert!(found.iter().any(|name| name == "Microsoft"), "缺少 Microsoft：{found:?}");
        assert!(
            names.iter().all(|name| !name.is_empty()),
            "子键名不该有空串（含 NUL 的长度算错了）"
        );

        // `open_subkey` 用的是同一套名字编码：能开到的和枚举到的一致。
        let classes = open_subkey(software.0, &"Classes".encode_utf16().collect::<Vec<_>>());
        assert!(classes.is_some());
        let missing = "Cabin-No-Such-Key-9f3a".encode_utf16().collect::<Vec<_>>();
        assert!(open_subkey(software.0, &missing).is_none());
    }

    #[test]
    fn windows_natural_order_puts_file2_before_file10() {
        use std::cmp::Ordering;
        let order = WindowsNameOrder;
        assert_eq!(order.compare("file2", "file10"), Ordering::Less);
        assert_eq!(order.compare("file10", "file2"), Ordering::Greater);
    }

    #[test]
    fn entry_for_reads_one_item_the_same_way_as_enumeration() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let entry = entry_for(dir, "Cargo.toml").expect("Cargo.toml 应当存在");
        assert_eq!(entry.name(), "Cargo.toml");
        assert!(!entry.is_dir);
        assert!(entry.size > 0, "文件大小应与 stat 一致");
        assert_ne!(entry.mtime, FileTime::ZERO, "修改时间不能丢");

        // 枚举出来的同一项，字段必须逐项相同——增量刷新不能和整目录刷新给出两种结果。
        let from_scan = enumerate_dir(dir, &CancelToken::new())
            .unwrap()
            .into_iter()
            .find(|item| item.name() == "Cargo.toml")
            .expect("枚举里应当有 Cargo.toml");
        assert_eq!(from_scan.id, entry.id);
        assert_eq!(from_scan.size, entry.size);
        assert_eq!(from_scan.mtime, entry.mtime);
        assert_eq!(from_scan.attrs, entry.attrs);
    }

    #[test]
    fn entry_for_returns_none_when_the_name_vanished() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(entry_for(dir, "definitely-missing-9f3a.tmp").is_none());
    }
}

/// 后台读取账户提供的同步根。仅接受实际存在的绝对目录，避免凭目录名猜测账户。
///
/// 注册表（`HKCU\Software\Microsoft\OneDrive\Accounts\*\UserFolder`）是 OneDrive
/// 登录 / 切换账户时更新的活数据；环境变量（`OneDriveConsumer` 等）是进程启动时的
/// 快照。两者**合并去重**而不是「注册表非空就不看环境变量」：注册表里可能留着已删除
/// 账户的陈旧路径，只认它会在 `is_dir` 过滤之后什么都不剩，OneDrive 入口整块消失。
pub fn onedrive_roots() -> Vec<std::path::PathBuf> {
    sync_roots(registry_sync_roots(), environment_sync_roots())
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

/// 合并两个来源的同步根并去重（注册表在前，决定排序）。
///
/// 单独成函数是为了能在没有注册表 / 没有 OneDrive 的机器上直接测合并规则。
fn sync_roots(
    registry: Vec<std::path::PathBuf>,
    environment: Vec<std::path::PathBuf>,
) -> Vec<std::path::PathBuf> {
    let mut paths = registry;
    paths.extend(environment);
    distinct_sync_roots(paths.into_iter())
}

/// 环境变量兜底。保留旧名字的含义：只有 OneDrive 自己写过的变量才可信。
fn environment_sync_roots() -> Vec<std::path::PathBuf> {
    ["OneDriveConsumer", "OneDriveCommercial", "OneDrive"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(std::path::PathBuf::from)
        .collect()
}

/// `HKCU\Software\Microsoft\OneDrive\Accounts` 下每个账户的 `UserFolder`。
///
/// 注册表键名（`Personal` / `Business1`）和显示名无关，不能拿来猜路径；只读值。
/// 失败一律返回空表，由调用方退回环境变量——这里不该因为注册表异常打断导航。
///
/// 已知限制：多账户或已登出账户的残留 `UserFolder` 仍可能被枚举出来，当前未做活跃态过滤，
/// 只靠调用方的 `is_dir` 兜底（路径还在磁盘上就会进导航列表）。
#[cfg(windows)]
fn registry_sync_roots() -> Vec<std::path::PathBuf> {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegOpenKeyExW};

    let mut accounts = HKEY::default();
    // SAFETY: 常量带 NUL；成功后由 `RegistryKey` 关闭句柄。
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\OneDrive\\Accounts"),
            None,
            KEY_READ,
            &mut accounts,
        )
    };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }
    let accounts = RegistryKey(accounts);

    let mut roots = Vec::new();
    for name in enum_subkeys(accounts.0) {
        let Some(account) = open_subkey(accounts.0, &name) else {
            continue;
        };
        if let Some(path) = user_folder(account.0) {
            roots.push(path);
        }
    }
    roots
}

#[cfg(not(windows))]
fn registry_sync_roots() -> Vec<std::path::PathBuf> {
    Vec::new()
}

/// 只读的注册表子键句柄，离开作用域时自动 `RegCloseKey`。
///
/// 放这里是因为导航（OneDrive 同步根）与 shell-win 的 WSL 发行版枚举用的是同一套
/// 注册表读写，各自复制一份迟早出现「一边补了 `ERROR_MORE_DATA`、另一边没有」。
#[cfg(windows)]
pub struct RegistryKey(pub windows::Win32::System::Registry::HKEY);

#[cfg(windows)]
impl std::fmt::Debug for RegistryKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 句柄数值对排查没有帮助，写进日志还会被当成有效句柄去复制粘贴。
        formatter.debug_struct("RegistryKey").finish_non_exhaustive()
    }
}

#[cfg(windows)]
impl Drop for RegistryKey {
    fn drop(&mut self) {
        // SAFETY: 只关闭本类型从 RegOpenKeyExW 取得的句柄。
        unsafe {
            let _ = windows::Win32::System::Registry::RegCloseKey(self.0);
        }
    }
}

/// 打开 `parent` 下名为 `name`（不含 NUL）的子键。
#[cfg(windows)]
pub fn open_subkey(
    parent: windows::Win32::System::Registry::HKEY,
    name: &[u16],
) -> Option<RegistryKey> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY, KEY_READ, RegOpenKeyExW};

    let mut path = Vec::with_capacity(name.len() + 1);
    path.extend_from_slice(name);
    path.push(0);
    let mut key = HKEY::default();
    // SAFETY: path 在调用期间存活且以 NUL 结尾；句柄交给 RegistryKey 关闭。
    let status = unsafe { RegOpenKeyExW(parent, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) };
    (status == ERROR_SUCCESS).then_some(RegistryKey(key))
}

/// 注册表键名的长度上限。注册表键名远小于此值，超过只可能是缓冲区被反复要大的病态情况。
#[cfg(windows)]
const MAX_SUBKEY_NAME: usize = 16 * 1024;

/// `ERROR_MORE_DATA` 之后该把缓冲区开到多大。
///
/// 返回 `None` 表示所需长度已经超出 [`MAX_SUBKEY_NAME`]：这个子键没法正常枚举，
/// 调用方跳过它，而不是在原地反复要更大的缓冲区。
#[cfg(windows)]
fn grown_name_buffer(needed: usize, current: usize) -> Option<usize> {
    let needed = needed.max(current * 2);
    (needed <= MAX_SUBKEY_NAME).then_some(needed)
}

/// 枚举 `parent` 下的子键名（UTF-16，不含 NUL）。
///
/// `RegEnumKeyExW` 在名字超出缓冲区时返回 `ERROR_MORE_DATA`，并把**含 NUL** 的所需长度
/// 写回 `len`。早先的写法直接 `continue`（而且先把下标加了 1）：既丢掉这个子键，又让
/// 后续下标整体偏一位。这里按所需长度扩容后重试**同一个下标**，只有病态长度才放弃这一项。
#[cfg(windows)]
pub fn enum_subkeys(parent: windows::Win32::System::Registry::HKEY) -> Vec<Vec<u16>> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows::Win32::System::Registry::RegEnumKeyExW;

    let mut names = Vec::new();
    let mut buffer = vec![0u16; 256];
    let mut index = 0u32;
    loop {
        let mut len = buffer.len() as u32;
        // SAFETY: buffer / len 都是局部变量，长度按元素个数给出，缓冲区可写。
        let status = unsafe {
            RegEnumKeyExW(
                parent,
                index,
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        match status {
            ERROR_SUCCESS => {
                names.push(buffer[..len as usize].to_vec());
                index += 1;
            }
            ERROR_NO_MORE_ITEMS => break,
            ERROR_MORE_DATA => match grown_name_buffer(len as usize, buffer.len()) {
                Some(size) => buffer.resize(size, 0),
                // 再要就不合理了：跳过这一项，别在这里死循环。
                None => index += 1,
            },
            _ => break,
        }
    }
    names
}

/// 账户键下的 `UserFolder`。REG_EXPAND_SZ 由 `RegGetValueW` 默认展开。
#[cfg(windows)]
fn user_folder(account: windows::Win32::System::Registry::HKEY) -> Option<std::path::PathBuf> {
    use windows::core::{PCWSTR, w};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
    };

    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut bytes = 0u32;
    // SAFETY: 只问长度，data 传 None 是文档允许的用法。
    let status = unsafe {
        RegGetValueW(
            account,
            PCWSTR::null(),
            w!("UserFolder"),
            flags,
            None,
            None,
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS || bytes < 2 {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2) + 1];
    // SAFETY: buffer 按字节容量给足（多留一个终止位）；bytes 会被回写成实际长度。
    let status = unsafe {
        RegGetValueW(
            account,
            PCWSTR::null(),
            w!("UserFolder"),
            flags,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..len]);
    let text = text.trim();
    (!text.is_empty()).then(|| std::path::PathBuf::from(text))
}

fn distinct_sync_roots(paths: impl Iterator<Item = std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    let mut seen = std::collections::HashSet::new();
    paths.filter(|path| path.is_absolute() && seen.insert(path.to_string_lossy()
        .replace('/', "\\").trim_end_matches('\\').to_lowercase())).collect()
}

#[test]
fn sync_roots_skip_relative_paths_and_duplicate_account_aliases() {
    let roots = distinct_sync_roots([r"C:\Cloud", "c:/cloud/", "local", r"D:\Work"]
        .into_iter().map(std::path::PathBuf::from));
    assert_eq!(roots, [std::path::PathBuf::from(r"C:\Cloud"), std::path::PathBuf::from(r"D:\Work")]);
}

/// 注册表与环境变量**合并**，不是"注册表非空就不看环境变量"。
///
/// 旧写法在注册表留着已删账户的陈旧路径时，会整份丢掉环境变量，`is_dir` 过滤后
/// 什么都不剩——OneDrive 入口整块消失。
#[test]
fn sync_roots_merge_registry_and_environment() {
    let merged = sync_roots(
        vec![std::path::PathBuf::from(r"C:\Users\a\OneDrive")],
        vec![
            // 同一账户的别名写法：大小写与尾斜杠归一后必须去重。
            std::path::PathBuf::from("c:/users/A/OneDrive/"),
            std::path::PathBuf::from(r"D:\Business"),
        ],
    );
    assert_eq!(
        merged,
        [
            std::path::PathBuf::from(r"C:\Users\a\OneDrive"),
            std::path::PathBuf::from(r"D:\Business")
        ]
    );

    let stale_registry = sync_roots(
        vec![std::path::PathBuf::from(r"E:\gone")],
        vec![std::path::PathBuf::from(r"C:\Users\a\OneDrive")],
    );
    assert_eq!(
        stale_registry.len(),
        2,
        "注册表里的陈旧项不能把环境变量整份顶掉，去留交给 is_dir"
    );
}

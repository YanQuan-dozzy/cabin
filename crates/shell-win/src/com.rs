//! COM 侧实现：解析位置、枚举文件夹。
//!
//! 全部函数**只能在 Shell STA 线程上调用**（`lib.rs` 保证这一点）。这里不加锁、不重入。
//!
//! 枚举刻意**不经过 `IShellItem`**：`SHCreateItemWithParent` 对"pidlparent/psfparent 都为 NULL、
//! pidl 为绝对 PIDL"的组合会返回 E_INVALIDARG（已实测）。经典且稳定的做法是从桌面文件夹
//! `BindToObject(绝对 PIDL)` 直接拿 `IShellFolder`，少一层接口、少一次分配。

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;

use cabin_core::entry::{Entry, FileAttrs};
use cabin_core::id::{EntryId, Pidl};
use cabin_core::ports::{CancelToken, PortError, PortResult};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx};
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
use windows::Win32::UI::Shell::{
    FOLDERID_ComputerFolder, FOLDERID_NetworkFolder, FOLDERID_RecycleBinFolder, IEnumIDList, IPersistIDList, IShellFolder, IShellItem,
    KF_FLAG_DONT_VERIFY,
    SHCONTF_FOLDERS, SHCONTF_NONFOLDERS, SHBindToParent,
    SHCreateItemFromParsingName, SHCreateItemWithParent, SHGDN_INFOLDER, SHGetIDListFromObject,
    SHGetKnownFolderIDList, SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, StrRetToStrW,
};

use crate::pidl;

/// 每枚举多少项检查一次取消。
const CANCEL_CHECK_INTERVAL: usize = 128;

/// HRESULT 检查。本版本 `HRESULT::ok()` 返回 `Option`，为了语义清晰自己包一层。
pub(crate) fn check(hr: windows::core::HRESULT, what: &str) -> PortResult<()> {
    if hr.is_ok() {
        Ok(())
    } else {
        Err(PortError::shell(hr.0, what))
    }
}

pub(crate) fn map_error(error: windows::core::Error) -> PortError {
    match error.code().0 as u32 {
        0x8007_0002 | 0x8007_0003 => PortError::NotFound,
        0x8007_0005 => PortError::AccessDenied,
        _ => PortError::shell(error.code().0, error.message()),
    }
}

/// 回收站命名空间的两种常见写法：`shell:RecycleBinFolder` 与它自己的解析名（GUID）。
///
/// 单独识别成 [`EntryId::RecycleBin`]：core 的 `FolderKind` 要按语义分派上下文页签 /
/// 默认列 / 删除语义，而 PIDL 对它是不透明字节。
const RECYCLE_BIN_TARGETS: [&str; 2] = [
    "shell:RecycleBinFolder",
    "::{645FF040-5081-101B-9F08-00AA002F954E}",
];

/// 把用户输入 / 路径 / `shell:` 命名空间解析成 `EntryId`（PIDL 优先）。
pub(crate) fn resolve(target: &str) -> PortResult<EntryId> {
    if target.eq_ignore_ascii_case("shell:NetworkPlacesFolder")
        || target.eq_ignore_ascii_case("::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}")
    {
        return Ok(EntryId::Network);
    }
    if RECYCLE_BIN_TARGETS
        .iter()
        .any(|known| target.eq_ignore_ascii_case(known))
    {
        return Ok(EntryId::RecycleBin);
    }
    let known_folder = if target.eq_ignore_ascii_case("shell:MyComputerFolder") {
        // SAFETY: 在 Shell STA 查询系统固定虚拟根，避免通用解析器访问其它命名空间扩展。
        unsafe {
            SHGetKnownFolderIDList(&FOLDERID_ComputerFolder, KF_FLAG_DONT_VERIFY.0 as u32, None)
        }.ok().filter(|raw| !raw.is_null())
    } else {
        None
    };
    let raw = match known_folder {
        Some(raw) => raw,
        None => {
            let path = HSTRING::from(target);
            // SAFETY: 在 Shell STA，路径和 item 在各自的调用期间有效。
            unsafe {
                let item: IShellItem = SHCreateItemFromParsingName(&path, None).map_err(map_error)?;
                SHGetIDListFromObject(&item).map_err(map_error)?
            }
        }
    };
    // SAFETY: 两条路径返回的 PIDL 均归 COM 任务分配器所有，复制后释放。
    unsafe {
        let bytes = pidl::to_bytes(raw);
        CoTaskMemFree(Some(raw as *const core::ffi::c_void));
        if bytes.is_empty() {
            return Err(PortError::NotFound);
        }
        Ok(EntryId::from_pidl(Pidl::from_bytes(bytes)))
    }
}

/// 取某个位置的**绝对 PIDL 字节**。Path 变体要先让 Shell 解析一次。
pub(crate) fn pidl_bytes(id: &EntryId) -> PortResult<Vec<u8>> {
    match id {
        EntryId::Path(path) => {
            let item = item_from_file_path(path)?;
            // SAFETY: item 有效；返回的 PIDL 归任务分配器所有，取完即释放。
            let bytes = unsafe {
                let raw = SHGetIDListFromObject(&item).map_err(map_error)?;
                let bytes = pidl::to_bytes(raw);
                CoTaskMemFree(Some(raw as *const core::ffi::c_void));
                bytes
            };
            if bytes.is_empty() {
                return Err(PortError::NotFound);
            }
            Ok(bytes)
        }
        EntryId::Pidl(pidl) => Ok(pidl.as_bytes().to_vec()),
        // 使用系统的已知文件夹 PIDL，保留命名空间原有的父子关系。
        // SAFETY: 在 Shell STA 上查询已知文件夹；返回的 PIDL 归任务分配器所有。
        EntryId::RecycleBin | EntryId::Network => unsafe {
            let folder = if *id == EntryId::Network { &FOLDERID_NetworkFolder } else { &FOLDERID_RecycleBinFolder };
            let raw = SHGetKnownFolderIDList(
                folder,
                KF_FLAG_DONT_VERIFY.0 as u32,
                None,
            )
            .map_err(map_error)?;
            let bytes = pidl::to_bytes(raw);
            CoTaskMemFree(Some(raw as *const core::ffi::c_void));
            if bytes.is_empty() {
                return Err(PortError::NotFound);
            }
            Ok(bytes)
        },
        EntryId::ThisPc => Err(PortError::Unsupported("此电脑没有对应的 PIDL")),
        EntryId::Home => Err(PortError::Unsupported("Cabin 主页没有对应的 PIDL")),
        EntryId::Gallery => Err(PortError::Unsupported("Cabin 图库没有对应的 PIDL")),
        EntryId::FileId { .. } => Err(PortError::Unsupported("按 FileId 定位（M3）")),
    }
}

fn item_from_file_path(path: &Path) -> PortResult<IShellItem> {
    // Win32 文件 I/O 接受普通路径中的 `/`，Shell 解析名则需要 `\`。长路径前缀下保留原始字符。
    let name = path.as_os_str();
    let bytes = name.as_encoded_bytes();
    if bytes.contains(&0) {
        return Err(PortError::Io("文件路径含有 NUL 字符".to_string()));
    }
    let verbatim = bytes.starts_with(br"\\?\");
    let mut wide: Vec<_> = name.encode_wide().collect();
    if !verbatim {
        for character in &mut wide {
            if *character == u16::from(b'/') {
                *character = u16::from(b'\\');
            }
        }
    }
    wide.push(0);
    // SAFETY: 在 Shell STA 上，NUL 结尾的 UTF-16 路径在此次调用期间保持有效。
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.map_err(map_error)
}

pub(crate) fn folder_from_pidl(bytes: &[u8]) -> PortResult<IShellFolder> {
    if bytes.len() < 2 {
        return Err(PortError::NotFound);
    }
    let buffer = pidl::OwnedPidl::new(bytes)?;
    // SAFETY: 在 STA 线程上；`buffer` 在本函数作用域内存活，且由任务分配器保证对齐。
    //
    // 用 `SHBindToParent` 而不是"桌面 + 绝对 PIDL"：虚拟命名空间（`shell:RecycleBinFolder`）
    // 的 PIDL 交给桌面 `BindToObject` 会 E_INVALIDARG，必须让它真正的父文件夹去 bind。
    unsafe {
        let mut last: *mut ITEMIDLIST = std::ptr::null_mut();
        let parent: IShellFolder = SHBindToParent(buffer.as_ptr(), Some(&mut last))
            .map_err(|e| PortError::shell(e.code().0, format!("SHBindToParent: {e}")))?;
        if last.is_null() {
            // 传进来的就是根（桌面）本身
            return Ok(parent);
        }
        parent
            .BindToObject(last, None::<&IBindCtx>)
            .map_err(|e| PortError::shell(e.code().0, format!("BindToObject: {e}")))
    }
}

/// 单个项 → `IShellItem`。
///
/// 有路径时走 `SHCreateItemFromParsingName`（省一次 bind）；纯 PIDL 项必须用
/// `SHCreateItemWithParent`，且**父文件夹必须是真父**——传 `None` 配绝对 PIDL 会
/// `E_INVALIDARG`。
pub(crate) fn item(id: &EntryId) -> PortResult<IShellItem> {
    if let Some(path) = id.as_path() {
        return item_from_file_path(path);
    }

    let bytes = pidl_bytes(id)?;
    let buffer = pidl::OwnedPidl::new(&bytes)?;
    let mut last: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: buffer 在本函数作用域内存活，且由任务分配器保证对齐。
    unsafe {
        let parent: IShellFolder =
            SHBindToParent(buffer.as_ptr(), Some(&mut last)).map_err(
                |error| PortError::shell(error.code().0, format!("SHBindToParent: {error}")),
            )?;
        if last.is_null() {
            // 命名空间根没有"可作为操作对象"的父，这类操作在根上无意义。
            return Err(PortError::NotFound);
        }
        SHCreateItemWithParent(None, Some(&parent), last).map_err(map_error)
    }
}

/// 用 `IPersistIDList` 重新序列化一个虚拟位置，供会话跨进程保存。
///
/// 不是直接抄 `EntryId::Pidl` 的字节：绑定命名空间后 `GetIDList` 给出的是该命名空间
/// 认为可持久的那一份，压缩包 / MTP 这类位置更可能跨进程还原。拿不到就返回 `None`，
/// 调用方退回 `EntryId` 自带的 PIDL 字节——会话不能因为一个位置序列化失败丢标签。
pub(crate) fn persist_id_list(id: &EntryId) -> PortResult<Option<Vec<u8>>> {
    // 只有非文件系统位置需要这一层；路径由 `tab=` 直接存。
    let EntryId::Pidl(pidl) = id else {
        return Ok(None);
    };
    if pidl.len_bytes() > cabin_core::session::MAX_SESSION_PIDL_BYTES {
        return Ok(None);
    }
    let item = item(id)?;
    let persist: IPersistIDList = item.cast().map_err(map_error)?;
    // SAFETY: item 在 Shell STA 上有效；返回的 PIDL 归 COM 任务分配器所有。
    unsafe {
        let Ok(raw) = persist.GetIDList() else {
            return Ok(None);
        };
        if raw.is_null() {
            return Ok(None);
        }
        let bytes = pidl::to_bytes(raw);
        CoTaskMemFree(Some(raw as *const core::ffi::c_void));
        if bytes.is_empty() || bytes.len() > cabin_core::session::MAX_SESSION_PIDL_BYTES {
            return Ok(None);
        }
        Ok(Some(bytes))
    }
}

/// 把会话里持久化的 PIDL 还原成可用位置；命名空间已不可用时返回 `None`。
///
/// 校验要真的绑定一次父文件夹与子项：MTP 拔掉、压缩包删掉、命名空间扩展缺失
/// 都只有这一步能发现。失败由调用方静默回退到语义位置 / 跳过，不能在这里重试。
pub(crate) fn restore_id_list(bytes: &[u8]) -> Option<EntryId> {
    if bytes.len() < 2 || bytes.len() > cabin_core::session::MAX_SESSION_PIDL_BYTES {
        return None;
    }
    // core 侧已经校验过 `cb` 链，这里再走一遍 `OwnedPidl` 的对齐与长度检查。
    let buffer = pidl::OwnedPidl::new(bytes).ok()?;
    let mut last: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: buffer 在本函数作用域内有效且按任务分配器对齐；调用发生在 Shell STA 线程。
    unsafe {
        let parent: IShellFolder = SHBindToParent(buffer.as_ptr(), Some(&mut last)).ok()?;
        if last.is_null() {
            // 命名空间根（桌面本身）：没有可枚举父项，但仍是可用的位置。
            return Some(EntryId::from_pidl(Pidl::from_bytes(bytes.to_vec())));
        }
        // 绑定子项会真正访问命名空间（MTP / 压缩包），失败说明这条位置已经不可用。
        let _: IShellFolder = parent.BindToObject(last, None::<&IBindCtx>).ok()?;
        let _: IShellItem = SHCreateItemWithParent(None, Some(&parent), last).ok()?;
    }
    Some(EntryId::from_pidl(Pidl::from_bytes(bytes.to_vec())))
}

/// `IShellItem::GetDisplayName` → `String`（`SIGDN_FILESYSPATH` / `SIGDN_NORMALDISPLAY`）。
///
/// 返回值由 COM 任务分配器持有，这里拷成 Rust 字符串后立刻释放。
pub(crate) fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: item 在 STA 线程上有效；返回的 PWSTR 由 COM 任务分配器持有。
    let raw = unsafe { item.GetDisplayName(kind) }.ok()?;
    // SAFETY: 指针可读到结尾 0；释放前先拷成 Rust 字符串。
    let text = unsafe { raw.to_string() }.ok();
    // SAFETY: 与 GetDisplayName 的分配约定配对，只释放一次。
    unsafe { CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void)) };
    text.filter(|value| !value.is_empty())
}

/// 某个位置的**父位置**（按 Shell 的命名空间，而不是文件系统字符串）。
///
/// 压缩包内的子目录、MTP 目录、命名空间节点都靠它实现「上一级」：`SHBindToParent` 给出
/// 父文件夹对象，`SHGetIDListFromObject` 再把父文件夹变成绝对 PIDL。
/// 根节点（`last` 为空）没有父位置，返回 `None`。
pub(crate) fn parent(id: &EntryId) -> PortResult<Option<EntryId>> {
    let bytes = pidl_bytes(id)?;
    let buffer = pidl::OwnedPidl::new(&bytes)?;
    let mut last: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: buffer 在本函数作用域内存活；`last` 指向 buffer 内部。
    let parent: IShellFolder =
        unsafe { SHBindToParent(buffer.as_ptr(), Some(&mut last)) }.map_err(|error| {
            PortError::shell(error.code().0, format!("SHBindToParent: {error}"))
        })?;
    if last.is_null() {
        return Ok(None);
    }
    // SAFETY: parent 是本函数持有的有效接口；返回的 PIDL 归任务分配器所有，取完即释放。
    unsafe {
        let raw = SHGetIDListFromObject(&parent).map_err(map_error)?;
        let bytes = pidl::to_bytes(raw);
        CoTaskMemFree(Some(raw as *const core::ffi::c_void));
        if bytes.is_empty() {
            return Ok(None);
        }
        Ok(Some(EntryId::from_pidl(Pidl::from_bytes(bytes))))
    }
}

/// 位置的解析路径（`SIGDN_DESKTOPABSOLUTEPARSING`）。地址栏编辑态用它：
/// 压缩包内是 `C:\a.zip\sub` 这类可再次解析的路径，MTP 是命名空间字符串。
pub(crate) fn parsing_name(id: &EntryId) -> PortResult<String> {
    let item = item(id)?;
    display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING).ok_or(PortError::NotFound)
}

/// 位置在 Shell 里的显示名（`SIGDN_NORMALDISPLAY`）。虚拟标签的标题用它。
pub(crate) fn display_name_of(id: &EntryId) -> PortResult<String> {
    let item = item(id)?;
    display_name(&item, SIGDN_NORMALDISPLAY).ok_or(PortError::NotFound)
}

/// 枚举一个位置。
pub(crate) fn enumerate(id: &EntryId, cancel: &CancelToken) -> PortResult<Vec<Entry>> {
    let mut entries = Vec::with_capacity(64);
    enumerate_into(id, cancel, |entry| {
        entries.push(entry);
        Ok(())
    })?;
    Ok(entries)
}

/// 网络发现会在最后一项后继续等待，允许调用方在下一次 Next 之前交付已到的项目。
pub(crate) fn enumerate_into(
    id: &EntryId,
    cancel: &CancelToken,
    mut emit: impl FnMut(Entry) -> PortResult<()>,
) -> PortResult<()> {
    cancel.check()?;
    let parent_bytes = pidl_bytes(id)?;
    let parent_id = Arc::new(if matches!(id, EntryId::Network | EntryId::RecycleBin) {
        id.clone()
    } else {
        EntryId::from_pidl(Pidl::from_bytes(parent_bytes.clone()))
    });
    let folder = folder_from_pidl(&parent_bytes)?;

    let flags = (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0) as u32;
    let mut enumer: Option<IEnumIDList> = None;
    // SAFETY: 标准 EnumObjects 调用；`enumer` 出参由我们持有。
    let hr = unsafe { folder.EnumObjects(HWND::default(), flags, &mut enumer) };
    check(hr, "EnumObjects")?;
    // 网络发现关闭或尚未发现设备时，Shell 可返回 S_FALSE 和空枚举器。
    if enumer.is_none() && hr.0 == 1 {
        return Ok(());
    }
    let enumer = enumer.ok_or(PortError::NotFound)?;

    let mut servers = std::collections::HashSet::new();
    let mut index = 0usize;

    loop {
        if *id == EntryId::Network || index.is_multiple_of(CANCEL_CHECK_INTERVAL) {
            cancel.check()?;
        }

        let mut raw: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: 一次取一项；raw 由 COM 分配，下面释放。
        let hr = unsafe { enumer.Next(std::slice::from_mut(&mut raw), None) };
        // S_OK = 0；S_FALSE / 失败都表示没有更多项
        if hr.0 != 0 || raw.is_null() {
            break;
        }

        // SAFETY: raw 是刚取到的一项（相对 PIDL），在释放前使用。
        let built = unsafe { build_entry(&folder, raw, &parent_bytes, parent_id.clone()) };
        // SAFETY: 该项由 IEnumIDList 分配，必须用 CoTaskMemFree 释放。
        unsafe { CoTaskMemFree(Some(raw as *const core::ffi::c_void)) };

        match built {
            Ok(entry) => {
                // 不同发现提供程序可能公布同一台计算机，只按明确的 UNC 名跨批次去重。
                let server = entry.network.as_ref().and_then(|device| device.server.as_ref());
                if server.is_none_or(|name| servers.insert(name.to_lowercase())) {
                    emit(entry)?;
                }
            }
            // 单项失败（损坏的扩展、权限）不影响整个目录——Explorer 同样跳过。
            Err(error) => tracing::debug!(?error, "跳过无法读取的目录项"),
        }
        index += 1;
    }

    Ok(())
}

/// # Safety
/// `raw` 必须是当前 `folder` 下有效的一项，且调用方负责释放它。
unsafe fn build_entry(
    folder: &IShellFolder,
    raw: *const ITEMIDLIST,
    parent_bytes: &[u8],
    parent: Arc<EntryId>,
) -> PortResult<Entry> {
    let folder_mask = (SFGAO_FOLDER | SFGAO_STREAM).0;
    let mut shell_attrs = folder_mask;
    // SAFETY: raw 属于当前 folder。shell_attrs 指定要查询的 Shell 属性并接收结果。
    unsafe { folder.GetAttributesOf(&[raw], &mut shell_attrs) }.map_err(map_error)?;
    // 压缩包本身可以同时是文件夹和数据流，由默认关联决定如何打开。
    let attrs = if shell_attrs & folder_mask == SFGAO_FOLDER.0 {
        FileAttrs::DIRECTORY
    } else {
        FileAttrs::default()
    };

    // SAFETY: STRRET 是 POD，零初始化是它文档允许的初始状态。
    let mut strret: STRRET = unsafe { std::mem::zeroed() };
    // SAFETY: 标准 GetDisplayNameOf 调用。用 SHGDN_INFOLDER 取"显示名"，
    // 与 Explorer 列里看到的一致（不是解析名，也不是完整路径）。
    unsafe { folder.GetDisplayNameOf(raw, SHGDN_INFOLDER, &mut strret) }
        .map_err(|e| PortError::shell(e.code().0, format!("GetDisplayNameOf: {e}")))?;

    let mut text = PWSTR::null();
    // SAFETY: STRRET 已由 GetDisplayNameOf 填好。`StrRetToStrW` 会消耗 STRRET 所持的
    // Shell 分配（`STRRET_WSTR` 的 `pOleStr`），返回的字符串同由 COM 任务分配器给出，
    // 必须配对 `CoTaskMemFree`。`StrRetToBufW` 只拷贝不释放，是这里唯一漏掉的分配。
    unsafe { StrRetToStrW(&mut strret, Some(raw), &mut text) }.map_err(map_error)?;
    if text.is_null() {
        return Err(PortError::NotFound);
    }
    // SAFETY: text 由 `StrRetToStrW` 分配并保证以 NUL 结尾。
    let name = unsafe { text.as_wide() }.to_vec();
    // SAFETY: 与 `StrRetToStrW` 的分配配对；名字为空时也要释放。
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    let name = String::from_utf16_lossy(&name);
    if name.is_empty() {
        return Err(PortError::NotFound);
    }

    // 绝对 PIDL = 父 PIDL + 这一项
    // SAFETY: raw 是本 folder 下刚取到的有效相对 PIDL。
    let child = unsafe { pidl::to_bytes(raw) };
    let absolute = pidl::combine(parent_bytes, &child);

    let id = EntryId::from_pidl(Pidl::from_bytes(absolute));
    if *parent == EntryId::Network {
        // SAFETY: raw 仍是本次枚举的相对 PIDL，取完设备信息后再由调用方释放。
        let device = unsafe { crate::netpath::network_device(folder, raw, &name) };
        let attrs = if device.server.is_some() { FileAttrs::DIRECTORY } else { attrs };
        return Ok(Entry::new(id, name, parent, attrs).with_network_device(device));
    }
    Ok(Entry::new(id, name, parent, attrs))
}


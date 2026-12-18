//! 系统「快速访问」的只读枚举。
//!
//! 不自己解析 `f01b4d95cf55d32a.automaticDestinations-ms`（OLE 复合文档 + Jump List 二进制，
//! 格式没有稳定文档），而是直接打开「快速访问」这个 Shell 命名空间——Explorer 自己也是把
//! 固定项与常用文件夹挂在这里。这样拿到的是**系统当前真实状态**，包含 OneDrive 重定向与
//! 用户改过名的固定项。
//!
//! 只保留**本地目录**：UI 的导航目前只接受 `PathBuf`，最近使用的文件会被过滤。
//! 命名空间换了 CLSID（Win11 22H2 的「主页」）时按顺序回退。
//!
//! 「常用文件夹」要跟 Explorer 的「查看 → 选项 → 显示常用文件夹」开关保持一致：枚举时读
//! `HKCU\…\Explorer\Advanced\ShowFrequent`，关掉时只留下**固定项**。是否固定取 Shell 的
//! `System.Home.IsPinned` 属性——`System.Home.Grouping` 在 Win11（26200）对所有项都返回 1，
//! 区分不出固定与常用。
//!
//! 注意：这个命名空间**不能**用 `SHBindToParent` + `BindToObject` 打开（实测返回
//! `0x80070490`），必须走 `IShellItem::BindToHandler(BHID_SFObject)` 拿 `IShellFolder`。

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;

use cabin_core::id::EntryId;
use cabin_core::ports::{NavPlace, PortError, PortResult};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, WIN32_ERROR};
use windows::Win32::Storage::EnhancedStorage::PKEY_Home_IsPinned;
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFObject, IEnumIDList, IShellFolder, IShellItem, IShellItem2, SHCONTF_FOLDERS,
    SHCreateItemWithParent, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
};
use windows::core::{Interface, PCWSTR};

use crate::com;

/// Win10 / Win11 21H2 的「快速访问」，以及 Win11 22H2 起的「主页」。
pub(crate) const NAMESPACES: [&str; 2] = [
    "shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}",
    HOME_NAMESPACE,
];

pub(crate) const HOME_NAMESPACE: &str = "shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}";

pub(crate) fn read() -> PortResult<Vec<NavPlace>> {
    let show_frequent = show_frequent_folders();
    let mut last_error = PortError::NotFound;
    let mut saw_namespace = false;
    for namespace in NAMESPACES {
        let id = match com::resolve(namespace) {
            Ok(id) => id,
            Err(error) => {
                last_error = error;
                continue;
            }
        };
        match enumerate(&id, show_frequent) {
            Ok(items) => {
                saw_namespace = true;
                if !items.is_empty() {
                    return Ok(items);
                }
                // 命名空间存在但为空：可能是新配置，也可能是被 Win11 22H2 废弃的旧 CLSID。
                // 继续试下一个；都为空时返回空列表（不是错误）。
            }
            Err(error) => last_error = error,
        }
    }
    if saw_namespace {
        Ok(Vec::new())
    } else {
        Err(last_error)
    }
}

fn enumerate(id: &EntryId, show_frequent: bool) -> PortResult<Vec<NavPlace>> {
    let folder = bind_namespace(id)?;

    let mut enumer: Option<IEnumIDList> = None;
    // 只要文件夹：Quick Access 里的最近使用文件在这里就被排除了。
    let flags = SHCONTF_FOLDERS.0 as u32;
    // SAFETY: 标准 EnumObjects 调用；`enumer` 出参由我们持有。
    let hr = unsafe { folder.EnumObjects(HWND::default(), flags, &mut enumer) };
    com::check(hr, "EnumObjects")?;
    let enumer = enumer.ok_or(PortError::NotFound)?;

    let mut positions = HashMap::new();
    let mut items: Vec<NavPlace> = Vec::new();
    loop {
        let mut raw: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: 一次取一项；raw 由 COM 分配，下面释放。
        let hr = unsafe { enumer.Next(std::slice::from_mut(&mut raw), None) };
        // S_OK = 0；S_FALSE / 失败都表示没有更多项。
        if hr.0 != 0 || raw.is_null() {
            break;
        }

        // SAFETY: raw 是 `folder` 下的相对 PIDL；创建 IShellItem 时不转移 raw 的所有权。
        let child = unsafe { SHCreateItemWithParent(None, Some(&folder), raw) };
        // SAFETY: raw 由 IEnumIDList 分配，必须用 CoTaskMemFree 释放。
        unsafe { CoTaskMemFree(Some(raw as *const c_void)) };

        let Ok(child) = child else {
            continue;
        };
        // 「常用文件夹」是 Shell 的推荐项，不是用户固定项。Explorer 关掉「显示常用文件夹」时
        // 导航里只剩固定项；属性读不到就按保留处理——宁可多显示，也不误删固定项。
        let pinned = home_is_pinned(&child);
        if !show_frequent && pinned == Some(false) {
            continue;
        }
        let Some(path) = com::display_name(&child, SIGDN_FILESYSPATH).map(PathBuf::from) else {
            // 虚拟项（库、网络聚合）没有文件系统路径，导航接不了。
            continue;
        };
        let name = com::display_name(&child, SIGDN_NORMALDISPLAY)
            .or_else(|| path.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let key = path.to_string_lossy().to_ascii_lowercase();
        // 云存储属性随项一起带走：固定项里也有 OneDrive 目录，隐藏开关要在 UI 层过滤。
        let cloud = child.cast::<IShellItem2>().ok()
            .map(|item| crate::cloud::traits(&item, Some(&path)))
            .unwrap_or_default();
        let place = NavPlace { name, path, pinned, cloud };
        // Shell 可能同时列出固定和常用入口。保留首次出现的顺序，并优先使用固定项及其名称。
        match positions.entry(key) {
            std::collections::hash_map::Entry::Vacant(position) => {
                position.insert(items.len());
                items.push(place);
            }
            std::collections::hash_map::Entry::Occupied(position) => {
                let existing = &mut items[*position.get()];
                if prefer_pin_status(place.pinned, existing.pinned) {
                    *existing = place;
                }
            }
        }
    }
    Ok(items)
}

/// 以 `BHID_SFObject` 绑定已解析的快速访问或主页位置。
pub(crate) fn bind_namespace(id: &EntryId) -> PortResult<IShellFolder> {
    let item = com::item(id)?;
    // SAFETY: `item` 在 STA 线程上有效；绑定结果由 COM 管理引用计数。
    unsafe { item.BindToHandler(None::<&IBindCtx>, &BHID_SFObject) }.map_err(com::map_error)
}

fn prefer_pin_status(candidate: Option<bool>, existing: Option<bool>) -> bool {
    matches!((candidate, existing), (Some(true), None | Some(false)) | (Some(false), None))
}

/// `System.Home.IsPinned`：用户是否把这个项固定到了快速访问 / 主页。
///
/// 不用 `System.Home.Grouping`：Win11 24H2 上它对所有项（含"常用"）都返回 1，
/// 无法区分固定与常用。`IsPinned` 实测能正确给出 7 个固定 / 4 个常用。
pub(crate) fn home_is_pinned(item: &IShellItem) -> Option<bool> {
    let item: IShellItem2 = item.cast().ok()?;
    // SAFETY: `item` 在 STA 线程上有效；GetBool 只读，不转移所有权。
    unsafe { item.GetBool(&PKEY_Home_IsPinned) }
        .ok()
        .map(|value| value.as_bool())
}

/// Explorer 的「显示常用文件夹」开关（`ShowFrequent`）。
///
/// 键不存在表示用户从未改过，系统默认是**开**；类型不是 DWORD 时同样按默认处理。
fn show_frequent_folders() -> bool {
    const SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    const VALUE: &str = "ShowFrequent";
    let subkey = wide(SUBKEY);
    let value = wide(VALUE);
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: 两个 NUL 结尾的 UTF-16 缓冲在调用期间存活；data / size 是有效出参。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    parse_show_frequent(status, size, data)
}

/// 把注册表读取结果翻译成开关值；单独拆出来是为了能在没有该键的机器上单测。
fn parse_show_frequent(status: WIN32_ERROR, size: u32, data: u32) -> bool {
    if status != ERROR_SUCCESS || size != 4 {
        return true;
    }
    data != 0
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::ports::ShellPort;

    #[test]
    fn reads_the_system_quick_access_list() {
        let host = crate::ShellHost::spawn().expect("Shell 线程应能启动");
        let items = host
            .quick_access()
            .unwrap_or_else(|error| panic!("快速访问应能枚举：{error:?}"));

        for item in &items {
            assert!(!item.name.is_empty(), "名字不该为空");
            assert!(item.path.is_absolute(), "路径应当是绝对路径：{:?}", item.path);
            // 不检查 `is_dir()`：离线的网络固定项仍是有效入口，只是暂时打不开。
        }
        if items.is_empty() {
            println!("跳过：本机快速访问为空（全新配置下可能发生）");
        }
    }

    #[test]
    fn frequent_folders_follow_the_explorer_setting() {
        // 键不存在 / 不是 DWORD：系统默认开。
        assert!(parse_show_frequent(WIN32_ERROR(2), 0, 0));
        assert!(parse_show_frequent(ERROR_SUCCESS, 8, 0));
        // 明确关掉 / 打开。
        assert!(!parse_show_frequent(ERROR_SUCCESS, 4, 0));
        assert!(parse_show_frequent(ERROR_SUCCESS, 4, 1));
    }

    #[test]
    fn duplicate_places_prefer_pinned_and_known_status() {
        assert!(prefer_pin_status(Some(true), Some(false)));
        assert!(prefer_pin_status(Some(true), None));
        assert!(prefer_pin_status(Some(false), None));
        assert!(!prefer_pin_status(Some(false), Some(true)));
        assert!(!prefer_pin_status(None, Some(false)));
        assert!(!prefer_pin_status(Some(true), Some(true)));
    }
}

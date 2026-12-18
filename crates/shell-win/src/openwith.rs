//! 「打开方式」的应用列表：`SHAssocEnumHandlers` + `IAssocHandler`。
//!
//! 原生右键菜单的「打开方式」不是一句"弹个对话框"，而是一串**系统为该扩展名推荐的
//! 关联处理程序**，点其中一项直接用那个程序打开当前文件。这里把两件事分开：
//!
//! 1. [`apps`] 只做枚举，交给 UI 拼菜单（菜单是全同步构造的，COM 对象不能跨线程
//!    保存，所以交出去的是名字字符串）；
//! 2. [`invoke`] 点击时**重新枚举一次**并按 `IAssocHandler::GetName` 找回那个处理程序，
//!    再拿整个文件的 `IDataObject` 调 `Invoke`——重新枚举是为了不依赖"两次调用之间
//!    系统关联没变"，也避免把接口指针跨消息存活。
//!
//! 只处理**本地路径**：虚拟项（压缩包内、MTP）没有稳定的扩展名与数据对象，
//! 它们的「打开方式」仍由各自的 Shell 命名空间菜单提供（见 `context_menu`）。

use std::ffi::c_void;
use std::path::Path;

use cabin_core::id::EntryId;
use cabin_core::ports::{IconBitmap, OpenWithApp, PortError, PortResult};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::UI::Shell::{
    ASSOC_FILTER_RECOMMENDED, BHID_DataObject, IAssocHandler, IEnumAssocHandlers, IShellItem,
    SHAssocEnumHandlers,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use crate::com;

/// 菜单里应用图标的像素边长。与界面普通图标同档（16 DIP 在 200% 缩放下需要 32px）。
const APP_ICON_PX: u32 = 32;

/// 该文件的扩展名（带点、小写）。没有扩展名时返回 `None`：系统只按扩展名推荐处理程序，
/// 无扩展名的文件在原生菜单里也没有应用列表。
fn extension(id: &EntryId) -> Option<String> {
    let path = id.as_path()?;
    let ext = path.extension()?.to_str()?;
    (!ext.is_empty()).then(|| format!(".{}", ext.to_ascii_lowercase()))
}

/// 枚举系统为该扩展名推荐的关联处理程序，顺序沿用 Shell 给的建议顺序（默认程序在前）。
///
/// 每一项的 `name` 是显示用的 UI 名（`GetUIName`），`handler` 是处理程序自己的名字。
/// 取不到 UI 名时退回处理程序名的文件名部分——菜单里不能出现空行。
pub(crate) fn apps(id: &EntryId) -> PortResult<Vec<OpenWithApp>> {
    let Some(ext) = extension(id) else {
        return Ok(Vec::new());
    };
    // SAFETY: 扩展名是本次调用独占的 HSTRING，枚举器返回的接口在循环内使用。
    let enumer: IEnumAssocHandlers =
        unsafe { SHAssocEnumHandlers(&HSTRING::from(ext), ASSOC_FILTER_RECOMMENDED) }
            .map_err(com::map_error)?;
    let mut out = Vec::new();
    // 单条一批地取：推荐列表通常只有几个，一次取一条不必自己管缓冲区大小。
    loop {
        let mut batch: [Option<IAssocHandler>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: batch 是本地数组，`fetched` 是本地计数；接口由 enumer 填充。
        unsafe { enumer.Next(&mut batch, Some(&mut fetched)) }.map_err(com::map_error)?;
        if fetched == 0 {
            break;
        }
        let Some(handler) = batch[0].take() else { break };
        let name = ui_name(&handler).unwrap_or_default();
        let Some(own_name) = handler_name(&handler) else {
            continue;
        };
        let icon = handler_icon(&handler, &own_name, APP_ICON_PX);
        out.push(OpenWithApp {
            name,
            handler: own_name,
            icon,
        });
    }
    Ok(out)
}

/// 处理程序自己的图标。先按 `GetIconLocation` 给的文件与资源号取，取不到再把
/// `GetName` 当可执行文件/快捷方式按路径取一次；拿不到就留空，菜单只画文字。
fn handler_icon(handler: &IAssocHandler, own_name: &str, px: u32) -> Option<IconBitmap> {
    if let Some((path, index)) = icon_location(handler) {
        if let Ok(bitmap) = crate::icon::load_location(Path::new(&path), index, px) {
            return Some(bitmap);
        }
    }
    let path = Path::new(own_name);
    // 打包应用的 GetName 可能是 AUMID 而不是路径，不能把它当文件查询。
    path.is_file().then(|| crate::icon::load_path_icon(path, px).ok()).flatten()
}

/// `IAssocHandler::GetIconLocation`：图标文件路径 + 资源号（返回值归任务分配器，拷走后释放）。
fn icon_location(handler: &IAssocHandler) -> Option<(String, i32)> {
    let mut raw = PWSTR::null();
    let mut index = 0i32;
    // SAFETY: `raw` 是本地出参，成功后由我们按任务分配器约定释放；`index` 同时在调用期间可写。
    if unsafe { handler.GetIconLocation(&mut raw, &mut index) }.is_err() || raw.is_null() {
        return None;
    }
    // SAFETY: 指针来自上一行，按 COM 约定是 NUL 结尾的宽字符串。
    let path = unsafe { raw.to_string() }.ok();
    // SAFETY: 与 `GetIconLocation` 的分配约定配对，只释放一次。
    unsafe { CoTaskMemFree(Some(raw.0 as *const c_void)) };
    let path = path?.trim().to_string();
    (!path.is_empty()).then_some((path, index))
}

/// 用名字指定的处理程序打开该项。返回值表示"系统提供了这个处理程序并已调用"。
///
/// 没找到同名处理程序时返回 `Ok(false)`：关联可能在这期间被改过，调用方退回
/// 系统的「选择其他应用」对话框（与原生在列表为空时的行为一致）。
pub(crate) fn invoke(id: &EntryId, wanted: &str) -> PortResult<bool> {
    let Some(ext) = extension(id) else {
        return Ok(false);
    };
    let item: IShellItem = com::item(id)?;
    // 数据对象要在找到处理程序之前准备好：`Invoke` 只接受 `IDataObject`，
    // 传文件名或 PIDL 都不行。
    // SAFETY: item 在 STA 线程上有效；返回的接口由本函数持有。
    let data: IDataObject = unsafe { item.BindToHandler(None, &BHID_DataObject) }
        .map_err(com::map_error)?;
    // SAFETY: 同 `apps`：枚举器与 HSTRING 在本次调用内有效。
    let enumer: IEnumAssocHandlers =
        unsafe { SHAssocEnumHandlers(&HSTRING::from(ext), ASSOC_FILTER_RECOMMENDED) }
            .map_err(com::map_error)?;
    loop {
        let mut batch: [Option<IAssocHandler>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: 同上。
        unsafe { enumer.Next(&mut batch, Some(&mut fetched)) }.map_err(com::map_error)?;
        if fetched == 0 {
            return Ok(false);
        }
        let Some(handler) = batch[0].take() else { return Ok(false) };
        let matches = handler_name(&handler).is_some_and(|own| own.eq_ignore_ascii_case(wanted));
        if !matches {
            continue;
        }
        // SAFETY: data 是该项自己的数据对象，接口在调用期间存活。
        match unsafe { handler.Invoke(&data) } {
            Ok(()) => return Ok(true),
            // 用户在处理程序自己的界面里取消（例如应用启动后被关掉）不算错误。
            Err(error) if error.code() == windows::Win32::Foundation::E_ABORT => return Ok(true),
            Err(error) => return Err(com::map_error(error)),
        }
    }
}

/// `IAssocHandler::GetUIName`：换成应用名（"记事本"），取不到返回 `None`。
fn ui_name(handler: &IAssocHandler) -> Option<String> {
    // SAFETY: 返回的 PWSTR 归 COM 任务分配器所有，下面拷走并释放。
    let raw = unsafe { handler.GetUIName() }.ok()?;
    // SAFETY: 指针来自上一行，按 COM 约定以 NUL 结尾且归任务分配器所有。
    let text = unsafe { raw.to_string() }.ok();
    // SAFETY: 与 `GetUIName` 的分配约定配对，只释放一次。
    unsafe { CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void)) };
    text.filter(|value| !value.trim().is_empty())
}

/// `IAssocHandler::GetName`：处理程序自己的名字（通常是可执行文件路径）。
fn handler_name(handler: &IAssocHandler) -> Option<String> {
    // SAFETY: 同 `ui_name`。
    let raw = unsafe { handler.GetName() }.ok()?;
    // SAFETY: 同 `ui_name`：NUL 结尾的宽字符串由任务分配器持有。
    let text = unsafe { raw.to_string() }.ok();
    // SAFETY: 与 `GetName` 的分配约定配对，只释放一次。
    unsafe { CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void)) };
    text.filter(|value| !value.trim().is_empty())
}

/// 「打开」下拉菜单的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenWithChoice {
    /// 用 `app_names` 里的第 `index` 项打开（0 基，与传入列表同序）。
    App(usize),
    /// 按扩展名打开 Microsoft Store 的关联应用搜索页。
    StoreSearch,
    /// 系统的「选择其他应用」对话框。
    ChooseOther,
}

/// 固定命令号从 0x4000 起，应用项用 1..=len，不会撞上（列表上限 8 项）。
const STORE_COMMAND: usize = 0x4000;
const CHOOSE_COMMAND: usize = 0x4001;
const _: () = assert!(STORE_COMMAND > cabin_core::ports::OPEN_WITH_LIMIT);

/// 在光标处弹出「打开」应用列表菜单（Win10 功能区「打开」按钮）。
///
/// 顺序与原生 Win10 一致：推荐处理程序（默认程序在前）、分隔线、
/// 「搜索 Microsoft Store(S)」「选择其他应用(C)」。`owner` 必须是调用线程（UI）的
/// 主窗口：`TrackPopupMenuEx` 要求 owner 属于调用线程且在前台（同 `historymenu`）。
/// 窗口还没建好（`owner == 0`）时不弹无主菜单，返回 `Ok(None)`。
///
/// 应用行带各自图标：`SetMenuItemBitmaps` 的位图由调用方单独释放，不能交给菜单托管；
/// 所以 `MenuBitmaps` 在函数退出时统一删，菜单本身先 `DestroyMenu`。
pub fn open_with_menu(owner: isize, apps: &[OpenWithApp]) -> PortResult<Option<OpenWithChoice>> {
    if owner == 0 {
        return Ok(None);
    }
    let mut bitmaps = crate::menu_icon::MenuBitmaps::default();
    let edge = crate::menu_icon::menu_icon_edge(crate::menu_icon::owner_window(owner));
    // SAFETY: 创建后在函数末尾对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;
    for (index, app) in apps.iter().enumerate() {
        let label = wide(&app.name);
        // SAFETY: label 在调用期间存活；menu 有效；命令号 1 基（0 是取消）。
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, index + 1, PCWSTR(label.as_ptr()));
        }
        if let Some(icon) = &app.icon {
            // 应用项之间没有分隔线，位置就是下标。
            bitmaps.attach(menu, index as u32, icon, edge);
        }
    }
    let separator = wide("");
    let store = wide("搜索 Microsoft Store(&S)");
    let choose = wide("选择其他应用(&C)");
    // SAFETY: 三个标签在调用期间存活；menu 有效；命令号与列表项不重叠。
    unsafe {
        if !apps.is_empty() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_STRING, STORE_COMMAND, PCWSTR(store.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, CHOOSE_COMMAND, PCWSTR(choose.as_ptr()));
    }

    let mut point = POINT::default();
    // SAFETY: point 是本函数的局部变量。
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        // SAFETY: 与 CreatePopupMenu 配对。
        unsafe {
            let _ = DestroyMenu(menu);
        }
        return Err(PortError::Io("GetCursorPos 失败".to_string()));
    }
    // SAFETY: menu 已填充；`TPM_RETURNCMD` 让返回值直接是命令号。
    let command = unsafe {
        TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD.0 | TPM_LEFTALIGN.0 | TPM_TOPALIGN.0 | TPM_RIGHTBUTTON.0,
            point.x,
            point.y,
            owner_window(owner),
            None,
        )
    }
    .0 as usize;
    // SAFETY: 与 CreatePopupMenu 配对；取消也要销毁。
    unsafe {
        let _ = DestroyMenu(menu);
    }
    Ok(choice(command, apps.len()))
}

/// 菜单命令号 → 要交给调用方的结果。单独拿出来让换算出错时单测能直接抓到。
fn choice(command: usize, app_count: usize) -> Option<OpenWithChoice> {
    match command {
        0 => None,
        STORE_COMMAND => Some(OpenWithChoice::StoreSearch),
        CHOOSE_COMMAND => Some(OpenWithChoice::ChooseOther),
        index if index <= app_count => Some(OpenWithChoice::App(index - 1)),
        _ => None,
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 菜单 owner：调用方没有窗口时退回 `NULL`。
fn owner_window(owner: isize) -> HWND {
    if owner != 0 {
        HWND(owner as *mut core::ffi::c_void)
    } else {
        HWND::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_is_taken_from_the_file_name_only() {
        let file = EntryId::from_path(std::path::Path::new("C:\\docs\\Report.TXT"));
        assert_eq!(extension(&file).as_deref(), Some(".txt"));
        // 没有扩展名 / 目录都没有可推荐的关联处理程序。
        let bare = EntryId::from_path(std::path::Path::new("C:\\docs\\README"));
        assert_eq!(extension(&bare), None);
        // 虚拟项（PIDL 身份）不猜扩展名。
        let virtual_item = EntryId::from_pidl(
            cabin_core::id::Pidl::from_bytes([1u8, 2, 3, 0, 0].as_slice()),
        );
        assert_eq!(extension(&virtual_item), None);
    }

    /// `PortError` 要能表达"系统没有这个名字的处理程序"，而不是 panic 或静默。
    #[test]
    fn missing_handler_is_reported_as_no_result() {
        let bare = EntryId::from_path(std::path::Path::new("C:\\docs\\README"));
        assert!(!invoke(&bare, "notepad.exe").unwrap_or(false));
    }

    /// 菜单命令号换算：0 是取消，1..=n 对应应用下标，末尾两个固定项各自独立。
    #[test]
    fn menu_commands_map_to_apps_store_or_picker() {
        assert_eq!(choice(0, 2), None);
        assert_eq!(choice(1, 2), Some(OpenWithChoice::App(0)));
        assert_eq!(choice(2, 2), Some(OpenWithChoice::App(1)));
        // 超出传入列表的命令号不能被当成某个应用（索引越界或认错项）。
        assert_eq!(choice(3, 2), None);
        assert_eq!(choice(STORE_COMMAND, 2), Some(OpenWithChoice::StoreSearch));
        assert_eq!(choice(CHOOSE_COMMAND, 2), Some(OpenWithChoice::ChooseOther));
        // 空应用列表时 1 号命令不合法；两个固定入口仍然有效。
        assert_eq!(choice(1, 0), None);
        assert_eq!(choice(STORE_COMMAND, 0), Some(OpenWithChoice::StoreSearch));
        assert_eq!(choice(CHOOSE_COMMAND, 0), Some(OpenWithChoice::ChooseOther));
    }
}

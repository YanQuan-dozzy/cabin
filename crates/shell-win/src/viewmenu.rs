//! 「查看」弹出菜单（Win10 标题栏快速访问工具栏）。
//!
//! 与列头 / 导航菜单同一套做法：0.108 没有 `MenuFlyout`，视图列表又必须能标出当前项，
//! 所以用 Win32 弹出菜单（`MF_CHECKED`）。原生 Win10 的 QAT「查看」是一个下拉，
//! 内容就是 8 种视图（26300 起两族都是 8 档，含「内容」）。
//!
//! 模态，**必须在 UI 线程上调用并传入宿主窗口**：线程池线程没有消息队列，
//! 菜单会立刻消失。

use cabin_core::ports::{PortError, PortResult};
use cabin_core::FolderKind;
use cabin_core::sort::{FolderOrder, SortDirection, SortKey};
use cabin_core::view_mode::{ThemeFamily, ViewMode};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HMENU, MF_POPUP, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::PCWSTR;

/// 弹出视图菜单，返回用户选中的视图；取消返回 `None`。
pub fn view_menu(
    owner: isize,
    current: ViewMode,
    family: ThemeFamily,
) -> PortResult<Option<ViewMode>> {
    let modes = ViewMode::available_for(family);
    // SAFETY: 创建后在下面对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    for (index, mode) in modes.iter().enumerate() {
        let label = wide(mode.label());
        let flags = if *mode == current {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        // SAFETY: label 在调用期间存活；menu 有效；命令号 = 下标 + 1（0 是 TrackPopupMenuEx 的取消）。
        unsafe {
            let _ = AppendMenuW(menu, flags, index + 1, PCWSTR(label.as_ptr()));
        }
    }

    let mut point = POINT::default();
    // SAFETY: point 是本函数的局部变量。
    let positioned = unsafe { GetCursorPos(&mut point) }.is_ok();
    if !positioned {
        // SAFETY: 与 CreatePopupMenu 配对。
        unsafe {
            let _ = DestroyMenu(menu);
        }
        return Err(PortError::Io("GetCursorPos 失败".to_string()));
    }

    // SAFETY: menu 已填充且有效；`TPM_RETURNCMD` 让返回值直接是命令号。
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

    Ok(command
        .checked_sub(1)
        .and_then(|index| modes.get(index).copied()))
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

/// 「排序方式」菜单的选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortMenuChoice {
    ByKey(SortKey),
    /// 递增 / 递减互换。
    ToggleDirection,
    /// 「选择列…」：交给 UI 打开列选择对话框。
    ChooseColumns,
    /// 排列方式：文件夹优先 / 文件优先 / 混合排列（原先在命令栏「…」里）。
    Order(FolderOrder),
}

// 与首层键、方向和列选择的编号分开，避免添加新属性时覆盖既有动作。
const MORE_FIRST: usize = 64;

fn append_more(menu: HMENU, keys: &[SortKey], current: Option<SortKey>) {
    if keys.is_empty() {
        return;
    }
    // SAFETY: 挂载成功后由父菜单销毁，失败则在本函数释放子菜单。
    unsafe {
        let Ok(sub) = CreatePopupMenu() else { return };
        for (index, &key) in keys.iter().enumerate() {
            let flags = if Some(key) == current { MF_CHECKED | MF_STRING } else { MF_STRING };
            let _ = AppendMenuW(sub, flags, MORE_FIRST + index, PCWSTR(wide(key.label()).as_ptr()));
        }
        if AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(wide("更多…").as_ptr())).is_err() {
            let _ = DestroyMenu(sub);
        }
    }
}

/// 弹出「排序方式」菜单：排列方式 + 排序键 + 递增 / 递减 + 选择列。
///
/// `keys` 由 `SortKey::menu_keys(kind)` 决定：普通目录是八项（对照 Win10 实测），
/// 回收站是名称 / 原位置 / 删除日期 / 类型 / 大小。
/// 与列头右键菜单的区别：列头只能选列（方向靠再点一次翻转），而原生 Ribbon 的这个
/// 按钮把方向也列出来，用户能一眼看到当前方向。
///
/// `order` 是文件夹 / 文件的相对位置，与 Win11「排序」下拉顶部那三项同一份设置；
/// 命令号从 1 起算，排序键整体后移，避免重排时串到别的动作上。
pub fn sort_menu(
    owner: isize,
    kind: FolderKind,
    key: SortKey,
    direction: SortDirection,
    order: FolderOrder,
) -> PortResult<Option<SortMenuChoice>> {
    // SAFETY: 创建后在下面对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    for (index, option) in FolderOrder::ALL.iter().enumerate() {
        let label = wide(option.label());
        let flags = if *option == order {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        // SAFETY: label 在调用期间存活；menu 有效。
        unsafe {
            let _ = AppendMenuW(menu, flags, index + 1, PCWSTR(label.as_ptr()));
        }
    }
    // 排列方式与「按什么排」是两件事，用分隔线断开（与 Win11 下拉一致）。
    // SAFETY: 同上。
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }

    let base = FolderOrder::ALL.len();
    let keys = SortKey::menu_keys(kind);
    for (index, item) in keys.iter().enumerate() {
        let label = wide(item.label());
        let flags = if *item == key {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        // SAFETY: label 在调用期间存活；menu 有效。
        unsafe {
            let _ = AppendMenuW(menu, flags, base + index + 1, PCWSTR(label.as_ptr()));
        }
    }
    let more = SortKey::more_keys(kind, false);
    append_more(menu, more, Some(key));
    let directions = [("递增", SortDirection::Ascending), ("递减", SortDirection::Descending)];
    for (index, (label, item_direction)) in directions.into_iter().enumerate() {
        let label = wide(label);
        let flags = if item_direction == direction {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        // SAFETY: 同上；分隔线把"按什么排"和"怎么排"分开。
        unsafe {
            if index == 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            let _ = AppendMenuW(menu, flags, base + keys.len() + 1 + index, PCWSTR(label.as_ptr()));
        }
    }
    {
        // 「选择列…」是原生排序菜单的最后一项，单独一段。
        let label = wide("选择列…");
        // SAFETY: 同上；命令号紧跟在递增 / 递减之后。
        unsafe {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, base + keys.len() + 3, PCWSTR(label.as_ptr()));
        }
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
    // SAFETY: menu 已填充且有效；`TPM_RETURNCMD` 让返回值直接是命令号。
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

    Ok(match command {
        id if id >= MORE_FIRST => more.get(id - MORE_FIRST).copied().map(SortMenuChoice::ByKey),
        // 排列方式占 1..=3，排序键从 4 起算，顺序与菜单一致。
        id if (1..=base).contains(&id) => {
            FolderOrder::ALL.get(id - 1).copied().map(SortMenuChoice::Order)
        }
        id if (base + 1..=base + keys.len()).contains(&id) => {
            keys.get(id - base - 1).copied().map(SortMenuChoice::ByKey)
        }
        id if id == base + keys.len() + 1 || id == base + keys.len() + 2 => {
            Some(SortMenuChoice::ToggleDirection)
        }
        id if id == base + keys.len() + 3 => Some(SortMenuChoice::ChooseColumns),
        _ => None,
    })
}

/// 「分组依据」菜单的选择。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupMenuChoice {
    /// 「(无)」：取消分组。
    Ungroup,
    ByKey(SortKey),
}

/// 弹出「分组依据」菜单：无 / 名称 / 修改日期 / 类型 / 大小。
///
/// 与「排序方式」的区别：分组的项前面带勾，且第一项是「(无)」——原生也是这么排的，
/// 让人能一眼看出"现在到底分组了没有"。
pub fn group_menu(owner: isize, kind: FolderKind, current: Option<SortKey>) -> PortResult<Option<GroupMenuChoice>> {
    // SAFETY: 创建后在下面对应 `DestroyMenu`。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    let keys = SortKey::group_keys(kind);
    for (index, key) in std::iter::once(None).chain(keys.iter().copied().map(Some)).enumerate() {
        let command = index + 1;
        let label = key.map_or("(无)", SortKey::label);
        let label = wide(label);
        let flags = if key == current {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        // SAFETY: label 在调用期间存活；menu 有效。
        unsafe {
            let _ = AppendMenuW(menu, flags, command, PCWSTR(label.as_ptr()));
        }
    }

    let more = SortKey::more_keys(kind, true);
    append_more(menu, more, current);
    let mut point = POINT::default();
    // SAFETY: point 是本函数的局部变量。
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        // SAFETY: 与 CreatePopupMenu 配对。
        unsafe {
            let _ = DestroyMenu(menu);
        }
        return Err(PortError::Io("GetCursorPos 失败".to_string()));
    }
    // SAFETY: menu 已填充且有效；`TPM_RETURNCMD` 让返回值直接是命令号。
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

    Ok(match command {
        1 => Some(GroupMenuChoice::Ungroup),
        id if id >= MORE_FIRST => more.get(id - MORE_FIRST).copied().map(GroupMenuChoice::ByKey),
        id if id >= 2 => keys.get(id - 2).copied().map(GroupMenuChoice::ByKey),
        _ => None,
    })
}

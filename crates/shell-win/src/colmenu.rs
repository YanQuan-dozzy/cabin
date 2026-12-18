//! 列头菜单（按 Win10 原生对齐）。
//!
//! 两个入口：
//! - 右键列头：自动列宽两项 + 列显示勾选 +「其他…」；
//! - 列头右侧的小箭头：该列的筛选桶，勾选后真实过滤列表。
//!
//! 与导航菜单一样用 Win32 弹出菜单：0.108 没有 `MenuFlyout`，而列头只需要固定命令。
//! 模态，**必须在 UI 线程上调用并传入宿主窗口**（线程池线程上没有可用的消息队列，
//! 菜单会立刻消失）。模态期间菜单自己的消息循环继续分发窗口消息。

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HMENU, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
    TrackPopupMenuEx,
};
use windows::core::PCWSTR;

use cabin_core::ports::{PortError, PortResult};

/// 列菜单里可切换的列。名称固定，不提供切换项（原生里它也是置灰的）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnChoice {
    DateModified,
    /// 创建日期。原生默认不显示，在列清单里排在修改日期之后。
    DateCreated,
    Type,
    Size,
    Path,
    /// 「其他…」：原生打开「选择详细信息」对话框。
    Other,
}

/// 打开列菜单时各列是否可见。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ColumnMenuState {
    pub date: bool,
    pub created: bool,
    pub type_: bool,
    pub size: bool,
    pub path: bool,
}

/// 右键列头的选择。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnMenuChoice {
    /// 「将列调整为合适的大小」：只作用于右键命中的那一列。
    AutoFit,
    /// 「将所有列调整为合适的大小」。
    AutoFitAll,
    Toggle(ColumnChoice),
}

const CMD_AUTO_FIT: usize = 1;
const CMD_AUTO_FIT_ALL: usize = 2;
const CMD_DATE: usize = 3;
const CMD_CREATED: usize = 4;
const CMD_TYPE: usize = 5;
const CMD_SIZE: usize = 6;
const CMD_PATH: usize = 7;
const CMD_OTHER: usize = 8;

/// 右键列头：自动列宽 + 列显示勾选。
pub fn column_menu(owner: isize, state: ColumnMenuState) -> PortResult<Option<ColumnMenuChoice>> {
    // SAFETY: 创建后交给 `track`，由它配对 `DestroyMenu`。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    let auto_fit = wide("将列调整为合适的大小(S)");
    let auto_fit_all = wide("将所有列调整为合适的大小(A)");
    // SAFETY: label 在调用期间存活；menu 有效。
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, CMD_AUTO_FIT, PCWSTR(auto_fit.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, CMD_AUTO_FIT_ALL, PCWSTR(auto_fit_all.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
    append_columns(menu, state);

    let command = track(menu, owner)?;
    Ok(match command {
        CMD_AUTO_FIT => Some(ColumnMenuChoice::AutoFit),
        CMD_AUTO_FIT_ALL => Some(ColumnMenuChoice::AutoFitAll),
        CMD_DATE => Some(ColumnMenuChoice::Toggle(ColumnChoice::DateModified)),
        CMD_CREATED => Some(ColumnMenuChoice::Toggle(ColumnChoice::DateCreated)),
        CMD_TYPE => Some(ColumnMenuChoice::Toggle(ColumnChoice::Type)),
        CMD_SIZE => Some(ColumnMenuChoice::Toggle(ColumnChoice::Size)),
        CMD_PATH => Some(ColumnMenuChoice::Toggle(ColumnChoice::Path)),
        CMD_OTHER => Some(ColumnMenuChoice::Toggle(ColumnChoice::Other)),
        _ => None,
    })
}

/// 「添加到列」按钮的菜单：只有列显示勾选，没有自动列宽（原生也是两条入口）。
pub fn column_choice_menu(
    owner: isize,
    state: ColumnMenuState,
) -> PortResult<Option<ColumnChoice>> {
    // SAFETY: 创建后交给 `track`，由它配对 `DestroyMenu`。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;
    append_columns(menu, state);

    Ok(match track(menu, owner)? {
        CMD_DATE => Some(ColumnChoice::DateModified),
        CMD_CREATED => Some(ColumnChoice::DateCreated),
        CMD_TYPE => Some(ColumnChoice::Type),
        CMD_SIZE => Some(ColumnChoice::Size),
        CMD_PATH => Some(ColumnChoice::Path),
        CMD_OTHER => Some(ColumnChoice::Other),
        _ => None,
    })
}

/// 列筛选菜单。
///
/// 原生勾选后菜单不关闭，可以连续勾几项；Win32 的 `TrackPopupMenuEx` 每次选择都会
/// 关掉菜单，所以这里在每次选择后按原位置重新弹出，直到用户点菜单外面。
/// 返回是否有任何一项被切换。
pub fn column_filter_menu(owner: isize, items: &mut [(String, bool)]) -> PortResult<bool> {
    if items.is_empty() {
        return Ok(false);
    }
    let mut point = POINT::default();
    // SAFETY: point 是本函数的局部变量。
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        return Err(PortError::Io("GetCursorPos 失败".to_string()));
    }

    let mut changed = false;
    loop {
        // SAFETY: 每轮创建、每轮销毁；菜单句柄不跨线程。
        let menu = unsafe { CreatePopupMenu() }
            .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;
        for (index, (label, checked)) in items.iter().enumerate() {
            let label = wide(label);
            let flags = if *checked {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            // SAFETY: label 在调用期间存活；menu 有效。
            unsafe {
                let _ = AppendMenuW(menu, flags, index + 1, PCWSTR(label.as_ptr()));
            }
        }
        let command = track_at(menu, owner, point)?;
        // 0 表示点菜单外面 / Esc：结束循环。
        if command == 0 {
            break;
        }
        if let Some(item) = items.get_mut(command - 1) {
            item.1 = !item.1;
            changed = true;
        }
    }
    Ok(changed)
}

/// 追加「名称（固定，置灰）+ 四个可切换列 + 其他…」。
fn append_columns(menu: HMENU, state: ColumnMenuState) {
    let rows = [
        ("名称", false, 0usize, true),
        ("修改日期", state.date, CMD_DATE, false),
        ("创建日期", state.created, CMD_CREATED, false),
        ("类型", state.type_, CMD_TYPE, false),
        ("大小", state.size, CMD_SIZE, false),
        ("路径", state.path, CMD_PATH, false),
    ];
    for (label, checked, command, disabled) in rows {
        let label = wide(label);
        let mut flags = MF_STRING;
        if checked {
            flags |= MF_CHECKED;
        }
        if disabled {
            flags |= MF_GRAYED;
        }
        // SAFETY: label 在调用期间存活；menu 有效。
        unsafe {
            let _ = AppendMenuW(menu, flags, command, PCWSTR(label.as_ptr()));
        }
    }
    let other = wide("其他(M)...");
    // SAFETY: 同上；分隔线把列清单与「其他」分开。
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_OTHER, PCWSTR(other.as_ptr()));
    }
}

/// 在鼠标位置弹出并销毁菜单，返回命令号。
fn track(menu: HMENU, owner: isize) -> PortResult<usize> {
    let mut point = POINT::default();
    // SAFETY: point 是本函数的局部变量。
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        // SAFETY: 与 `CreatePopupMenu` 配对。
        unsafe {
            let _ = DestroyMenu(menu);
        }
        return Err(PortError::Io("GetCursorPos 失败".to_string()));
    }
    track_at(menu, owner, point)
}

fn track_at(menu: HMENU, owner: isize, point: POINT) -> PortResult<usize> {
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
    // SAFETY: 与 `CreatePopupMenu` 配对；取消也要销毁。
    unsafe {
        let _ = DestroyMenu(menu);
    }
    Ok(command)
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

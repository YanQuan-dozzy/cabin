//! 导航窗格的自绘右键菜单。
//!
//! 为什么不用 `IContextMenu`：原生导航窗格的「固定到快速访问 / 在新标签页中打开 /
//! 在新窗口中打开 / 属性」是 Explorer 自己加的，标准 Shell 菜单里不一定有
//! （第三方扩展也可能塞进别的项）。这里只要这几项固定命令，用 Win32 弹出菜单最直接，
//! 且不依赖 Shell 扩展。
//!
//! 菜单是模态的。**必须在 UI 线程上调用并传入宿主窗口**：0.108 的 `spawn_background`
//! 是线程池线程，`TrackPopupMenuEx` 在那类线程上没有可用的消息队列，菜单会立刻消失。
//! 模态期间由菜单自己的消息循环继续分发窗口消息。
//!
//! owner 为空时仍会弹菜单，但主窗口不会被自动禁用，点击外部也不一定能关掉。

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HMENU, MF_SEPARATOR, MF_STRING,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::PCWSTR;

use cabin_core::ports::{PortError, PortResult};

/// 用户在菜单里选中的命令。
///
/// `NewTab` / `NewWindow` 是原生导航窗格右键菜单里并排的两项（先新标签、后新窗口）；
/// Win10 观感没有标签条，调用方传 `can_new_tab = false` 时不出现「在新标签页中打开」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavMenuChoice {
    Pin,
    Unpin,
    Remove,
    NewTab,
    NewWindow,
    Properties,
}

/// 「最近使用的文件」或「收藏夹」文件行的右键命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecentFileChoice {
    Open,
    ShowInFolder,
    SetFavorite(bool),
    Remove,
    Properties,
}

const CMD_PIN: usize = 1;
const CMD_UNPIN: usize = 2;
const CMD_NEW_WINDOW: usize = 3;
const CMD_PROPERTIES: usize = 4;
const CMD_REMOVE: usize = 5;
const CMD_NEW_TAB: usize = 6;

const CMD_RECENT_OPEN: usize = 1;
const CMD_RECENT_SHOW: usize = 2;
const CMD_RECENT_REMOVE: usize = 3;
const CMD_RECENT_PROPERTIES: usize = 4;
const CMD_RECENT_FAVORITE: usize = 5;

/// 弹出主页或导航窗格文件行的右键菜单。
///
/// `favorite` 指定收藏操作后的状态。只有最近使用的文件行才提供「从列表中移除」。
pub fn recent_file_menu(
    owner: isize,
    can_remove_recent: bool,
    favorite: Option<bool>,
) -> PortResult<Option<RecentFileChoice>> {
    // SAFETY: 创建后在下面对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    let open = wide("打开");
    let show = wide("打开文件位置");
    let remove = wide("从列表中移除");
    let properties = wide("属性");
    let favorite_label = favorite.map(|favorite| {
        wide(if favorite {
            "添加到收藏夹"
        } else {
            "从收藏夹中移除"
        })
    });
    // SAFETY: 标签缓冲区在调用期间存活；menu 有效。
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, CMD_RECENT_OPEN, PCWSTR(open.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_RECENT_SHOW, PCWSTR(show.as_ptr()));
        if let Some(label) = &favorite_label {
            let _ = AppendMenuW(menu, MF_STRING, CMD_RECENT_FAVORITE, PCWSTR(label.as_ptr()));
        }
        if can_remove_recent {
            let _ = AppendMenuW(menu, MF_STRING, CMD_RECENT_REMOVE, PCWSTR(remove.as_ptr()));
        }
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_RECENT_PROPERTIES,
            PCWSTR(properties.as_ptr()),
        );
    }

    let command = popup_at_cursor(menu, owner)?;
    // SAFETY: 与 CreatePopupMenu 配对；取消也要销毁。
    unsafe {
        let _ = DestroyMenu(menu);
    }

    Ok(match command {
        CMD_RECENT_OPEN => Some(RecentFileChoice::Open),
        CMD_RECENT_SHOW => Some(RecentFileChoice::ShowInFolder),
        CMD_RECENT_FAVORITE => favorite.map(RecentFileChoice::SetFavorite),
        CMD_RECENT_REMOVE if can_remove_recent => Some(RecentFileChoice::Remove),
        CMD_RECENT_PROPERTIES => Some(RecentFileChoice::Properties),
        _ => None,
    })
}

/// 弹出导航项菜单。`owner` 是宿主窗口句柄（0 表示没有）；返回 `Ok(None)` 表示用户取消。
///
/// `can_new_tab` 为假时不画「在新标签页中打开」：Win10 观感没有标签条。
pub fn nav_menu(
    owner: isize,
    pinned: bool,
    can_remove: bool,
    can_new_tab: bool,
) -> PortResult<Option<NavMenuChoice>> {
    // SAFETY: 创建后在下面对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }.map_err(|error| {
        PortError::Io(format!("CreatePopupMenu: {error}"))
    })?;

    let pin_label = wide(if pinned {
        "从快速访问取消固定"
    } else {
        "固定到快速访问"
    });
    let new_tab = wide("在新标签页中打开");
    let new_window = wide("在新窗口中打开");
    let properties = wide("属性");
    let pin_command = if pinned { CMD_UNPIN } else { CMD_PIN };
    let remove = wide("从快速访问中移除");

    // 菜单项追加失败只意味着少一项，不值得让整次右键失败；继续弹其余项。
    // SAFETY: 标签缓冲区在调用期间存活；menu 有效。
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, pin_command, PCWSTR(pin_label.as_ptr()));
        if can_remove {
            let _ = AppendMenuW(menu, MF_STRING, CMD_REMOVE, PCWSTR(remove.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        if can_new_tab {
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_NEW_TAB,
                PCWSTR(new_tab.as_ptr()),
            );
        }
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_NEW_WINDOW,
            PCWSTR(new_window.as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_PROPERTIES,
            PCWSTR(properties.as_ptr()),
        );
    }

    let command = popup_at_cursor(menu, owner)?;

    // SAFETY: 与 CreatePopupMenu 配对；取消也要销毁。
    unsafe {
        let _ = DestroyMenu(menu);
    }

    Ok(match command {
        CMD_PIN => Some(NavMenuChoice::Pin),
        CMD_UNPIN => Some(NavMenuChoice::Unpin),
        CMD_REMOVE => Some(NavMenuChoice::Remove),
        CMD_NEW_TAB => Some(NavMenuChoice::NewTab),
        CMD_NEW_WINDOW => Some(NavMenuChoice::NewWindow),
        CMD_PROPERTIES => Some(NavMenuChoice::Properties),
        _ => None,
    })
}

/// 在光标处弹出菜单并返回命令号（0 = 用户取消）。
///
/// 失败路径自己销毁菜单：菜单句柄是这里接手的，调用方拿到 `Err` 之后不该再碰它。
fn popup_at_cursor(menu: HMENU, owner: isize) -> PortResult<usize> {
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

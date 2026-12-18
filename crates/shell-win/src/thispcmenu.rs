//! 「此电脑」页格子的右键菜单。
//!
//! 与「历史记录 / 排序 / 分组」同一套做法：Win32 `TrackPopupMenuEx`，模态、必须在 UI 线程上
//! 以主窗口为 owner 调用。「显示更多选项」由宿主带原格子身份打开 Shell 经典菜单。
//!
//! 命令号从 1 开始，顺序与菜单一致，调用方直接映射成枚举。

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HMENU, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::PCWSTR;

/// 菜单结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThisPcChoice {
    /// 在当前窗口打开。
    Open,
    /// 在新窗口打开。
    NewWindow,
    /// 固定到 / 取消固定「快速访问」。
    TogglePin,
    /// 打开系统属性表。
    Properties,
    /// 打开该格子的 Shell 经典菜单。
    MoreOptions,
}

/// 弹出「此电脑」格子菜单。打开新窗口与固定需要实际路径。
pub fn this_pc_menu(owner: isize, pinned: bool, has_path: bool) -> PortResult<Option<ThisPcChoice>> {
    // SAFETY: 创建后在下面对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    let open = wide("打开(&O)");
    let new_window = wide("在新窗口中打开(&W)");
    let pin = wide(if pinned {
        "从“快速访问”取消固定(&P)"
    } else {
        "固定到“快速访问”(&P)"
    });
    let properties = wide("属性(&R)");
    let more = wide("显示更多选项(&M)");
    let separator = wide("");
    let path_command = if has_path { MF_STRING } else { MF_STRING | MF_GRAYED };
    // SAFETY: 每个 label 在 append 调用期间存活；menu 有效。命令号与枚举顺序一致。
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(open.as_ptr()));
        let _ = AppendMenuW(menu, path_command, 2, PCWSTR(new_window.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
        let _ = AppendMenuW(menu, path_command, 3, PCWSTR(pin.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 4, PCWSTR(properties.as_ptr()));
        if has_path {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 5, PCWSTR(more.as_ptr()));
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

    Ok(match command {
        1 => Some(ThisPcChoice::Open),
        2 => Some(ThisPcChoice::NewWindow),
        3 => Some(ThisPcChoice::TogglePin),
        4 => Some(ThisPcChoice::Properties),
        5 if has_path => Some(ThisPcChoice::MoreOptions),
        _ => None,
    })
}

/// 导航窗格「此电脑」行右键菜单的结果。
///
/// 与格子的菜单分开：行上操作的是"这台电脑"本身（刷新 / 系统级入口），
/// 格子上操作的是某个具体位置（打开 / 固定 / 属性）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThisPcRowChoice {
    /// 重新枚举盘符与「此电脑」页。
    Refresh,
    SystemProperties,
    ComputerManagement,
    /// 「添加网络位置」向导。
    NetworkPlace,
    /// 「映射网络驱动器」：由 UI 弹自绘表单，再调 `WNetAddConnection2W`。
    MapDrive,
    /// 「断开网络驱动器 ▸ 某个盘符」。参数是盘符。
    Disconnect(char),
}

/// 导航窗格「此电脑」行右键。
///
/// 「断开网络驱动器」列出的是 `mapped`（调用方先用 `netdrive::mapped_drives` 枚举）。
/// 没有映射时这一项不出现——空子菜单点了也没有意义。
pub fn this_pc_row_menu(
    owner: isize,
    mapped: &[(char, String)],
) -> PortResult<Option<ThisPcRowChoice>> {
    // SAFETY: 创建后交给 `track`，由它配对 `DestroyMenu`。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    let refresh = wide("刷新(&E)");
    let separator = wide("");
    let properties = wide("系统属性(&R)");
    let manage = wide("计算机管理(&G)");
    let network_place = wide("添加网络位置(&N)");
    let map_drive = wide("映射网络驱动器(&M)…");
    let disconnect = wide("断开网络驱动器(&D)");
    // 子菜单要单独销毁：`DestroyMenu` 对父菜单只释放父层。
    let mut submenu: Option<HMENU> = None;
    // SAFETY: 每个 label 在 append 期间存活；menu 有效。命令号与枚举顺序一致。
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(refresh.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(properties.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(manage.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 4, PCWSTR(network_place.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 5, PCWSTR(map_drive.as_ptr()));
        if !mapped.is_empty() {
            // 子菜单：一项一个盘符（`Z: \\server\share`）。命令号从 100 起，
            // 与上面几项分开，`row_choice` 用下标还原盘符。
            // SAFETY: 子菜单同样在本函数末尾随父菜单一起销毁。
            let sub = CreatePopupMenu()
                .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;
            submenu = Some(sub);
            for (index, (letter, target)) in mapped.iter().enumerate() {
                let label = wide(&format!("{letter}:  {target}"));
                let _ = AppendMenuW(sub, MF_STRING, 100 + index, PCWSTR(label.as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(disconnect.as_ptr()));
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
    // SAFETY: 与 CreatePopupMenu 配对；取消也要销毁。子菜单先销毁，再销毁父菜单。
    unsafe {
        if let Some(sub) = submenu {
            let _ = DestroyMenu(sub);
        }
        let _ = DestroyMenu(menu);
    }

    Ok(row_choice(command, mapped))
}

/// 命令号 → 语义（抽出来便于单测；菜单本身是模态的）。
fn row_choice(command: usize, mapped: &[(char, String)]) -> Option<ThisPcRowChoice> {
    match command {
        1 => Some(ThisPcRowChoice::Refresh),
        2 => Some(ThisPcRowChoice::SystemProperties),
        3 => Some(ThisPcRowChoice::ComputerManagement),
        4 => Some(ThisPcRowChoice::NetworkPlace),
        5 => Some(ThisPcRowChoice::MapDrive),
        // 100 起是「断开」子菜单：下标对回盘符。
        100.. => mapped
            .get(command - 100)
            .map(|(letter, _)| ThisPcRowChoice::Disconnect(*letter)),
        _ => None,
    }
}

/// 此电脑**页空白处**右键菜单的结果。
///
/// 与格子 / 导航行的菜单分开：这里作用于"这台电脑"这个页面本身，原生给的是
/// 查看 / 排序 / 刷新 / 系统属性 / 显示设置 / 个性化。查看与排序在这一页没有对象
/// （格子是固定两组、不参与排序），所以只留四项宿主做得到的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThisPcBackgroundChoice {
    /// 重新枚举磁盘与「此电脑」页。
    Refresh,
    SystemProperties,
    /// 「设置 → 系统 → 显示」。
    DisplaySettings,
    /// 「设置 → 个性化」。
    Personalization,
}

/// 此电脑页空白处右键菜单。
pub fn this_pc_background_menu(owner: isize) -> PortResult<Option<ThisPcBackgroundChoice>> {
    // SAFETY: 创建后交给 `track`，由它配对 `DestroyMenu`。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    let refresh = wide("刷新(&E)");
    let separator = wide("");
    let properties = wide("系统属性(&R)");
    let display = wide("显示设置(&D)");
    let personalization = wide("个性化(&I)");
    // SAFETY: 每个 label 在 append 期间存活；menu 有效。命令号与枚举顺序一致。
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(refresh.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(properties.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(display.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 4, PCWSTR(personalization.as_ptr()));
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

    Ok(background_choice(command))
}

/// 空白菜单命令号 → 语义（抽出来便于单测；菜单本身是模态的）。
fn background_choice(command: usize) -> Option<ThisPcBackgroundChoice> {
    match command {
        1 => Some(ThisPcBackgroundChoice::Refresh),
        2 => Some(ThisPcBackgroundChoice::SystemProperties),
        3 => Some(ThisPcBackgroundChoice::DisplaySettings),
        4 => Some(ThisPcBackgroundChoice::Personalization),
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
    fn row_menu_commands_map_to_the_five_entries() {
        let mapped = [('Z', r"\\server\share".to_string())];
        assert_eq!(row_choice(1, &mapped), Some(ThisPcRowChoice::Refresh));
        assert_eq!(row_choice(2, &mapped), Some(ThisPcRowChoice::SystemProperties));
        assert_eq!(row_choice(3, &mapped), Some(ThisPcRowChoice::ComputerManagement));
        assert_eq!(row_choice(4, &mapped), Some(ThisPcRowChoice::NetworkPlace));
        assert_eq!(row_choice(5, &mapped), Some(ThisPcRowChoice::MapDrive));
        // 0 = 取消；越界命令不能误判成某一项。
        assert_eq!(row_choice(0, &mapped), None);
        assert_eq!(row_choice(6, &mapped), None);
    }

    /// 「断开」子菜单：命令号 100 + 下标，对回盘符；没有映射时同号不产生动作。
    #[test]
    fn disconnect_submenu_maps_indices_back_to_drives() {
        let mapped = [
            ('Z', r"\\server\share".to_string()),
            ('Y', r"\\server\other".to_string()),
        ];
        assert_eq!(row_choice(100, &mapped), Some(ThisPcRowChoice::Disconnect('Z')));
        assert_eq!(row_choice(101, &mapped), Some(ThisPcRowChoice::Disconnect('Y')));
        assert_eq!(row_choice(102, &mapped), None, "越界的子菜单命令");
        assert_eq!(row_choice(100, &[]), None, "没有映射时不该有可执行项");
    }

    #[test]
    fn background_menu_commands_map_to_the_four_entries() {
        assert_eq!(background_choice(1), Some(ThisPcBackgroundChoice::Refresh));
        assert_eq!(
            background_choice(2),
            Some(ThisPcBackgroundChoice::SystemProperties)
        );
        assert_eq!(
            background_choice(3),
            Some(ThisPcBackgroundChoice::DisplaySettings)
        );
        assert_eq!(
            background_choice(4),
            Some(ThisPcBackgroundChoice::Personalization)
        );
        assert_eq!(background_choice(0), None);
        assert_eq!(background_choice(5), None);
    }
}

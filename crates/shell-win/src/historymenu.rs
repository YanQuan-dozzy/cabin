//! 「历史记录」菜单：最近访问的文件夹。
//!
//! 与「查看 / 排序 / 分组」菜单同一套做法（Win32 `TrackPopupMenuEx`，模态、必须在 UI 线程
//! 上以主窗口为 owner 调用）。内容由 `cabin-core` 的 `RecentPlaces` 决定，这里只负责画。
//!
//! 菜单项命令号从 1 开始，`CLEAR_COMMAND` 给末尾的「清除历史记录」——返回下标时
//! 调用方用 `choice - 1` 取列表项，不会与"清除"混在一起。

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::PCWSTR;

/// 「清除历史记录」的命令号。列表项用 `1..=len`，不会撞。
const CLEAR_COMMAND: usize = 0x4000;
/// 编译期钉住「列表不会长到撞上清除命令」。
const _: () = assert!(CLEAR_COMMAND > cabin_core::recent::MAX_RECENT);

/// 菜单结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecentChoice {
    /// 打开列表里的第几项（0 基）。
    Open(usize),
    /// 清除历史记录。
    Clear,
}

/// 弹出历史记录菜单。`items` 是最新在前的完整路径。
///
/// 传空列表时菜单只有一项置灰的「(无最近记录)」——比弹一个空菜单好，
/// 至少用户能确认命令点到了。
///
/// `with_clear = false` 不追加「清除历史记录」：地址栏那个下拉列的是本窗口走过的
/// 位置（外加全局最近补齐），清空全局记录跟它不是一个语义，原生那里也没有这一项。
pub fn recent_menu(owner: isize, items: &[String], with_clear: bool) -> PortResult<Option<RecentChoice>> {
    // SAFETY: 创建后在下面对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    if items.is_empty() {
        let label = wide("(无最近记录)");
        // SAFETY: label 在调用期间存活；menu 有效。
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(label.as_ptr()));
        }
    } else {
        for (index, path) in items.iter().enumerate() {
            let label = wide(path);
            // SAFETY: 同上；命令号 1 基，方便与 `CLEAR_COMMAND` 区分。
            unsafe {
                let _ = AppendMenuW(menu, MF_STRING, index + 1, PCWSTR(label.as_ptr()));
            }
        }
        if with_clear {
            let separator = wide("");
            let clear = wide("清除历史记录");
            // SAFETY: 同上；分隔线把"去哪"和"清空"分开，避免误点。
            unsafe {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
                let _ = AppendMenuW(menu, MF_STRING, CLEAR_COMMAND, PCWSTR(clear.as_ptr()));
            }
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
        0 => None,
        CLEAR_COMMAND => Some(RecentChoice::Clear),
        index if index <= items.len() => Some(RecentChoice::Open(index - 1)),
        _ => None,
    })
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

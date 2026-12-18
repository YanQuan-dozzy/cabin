//! 「移动到 / 复制到」的下拉菜单。
//!
//! 原生这两颗按钮点小三角时先给一份常用位置（文档 / 图片 / 桌面 / 下载 / 音乐 / 视频），
//! 最后一项是「选择位置…」打开文件夹选择器。Cabin 之前直接跳选择器，等于把最常用的
//! 一步变成了三步。
//!
//! 模态，**必须在 UI 线程上调用并传入宿主窗口**。

use std::path::PathBuf;

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetMenuItemCount, MF_SEPARATOR,
    MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::PCWSTR;

/// 菜单选择：某个常用位置，或者「选择位置…」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferTarget {
    Folder(PathBuf),
    Pick,
}

/// 弹出位置菜单。`places` 是「显示名 + 路径」的常用位置列表。
pub fn folder_menu(owner: isize, places: &[(String, PathBuf)]) -> PortResult<Option<TransferTarget>> {
    // 位图在菜单之后释放：`bitmaps` 先声明，DestroyMenu 在函数末尾先执行。
    let mut bitmaps = crate::menu_icon::MenuBitmaps::default();
    let edge = crate::menu_icon::menu_icon_edge(owner_window(owner));
    // SAFETY: 创建后在下面对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    for (index, (label, path)) in places.iter().enumerate() {
        // SAFETY: menu 有效，只读项数。
        let position = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
        let wide_label = wide(label);
        // SAFETY: wide_label 在调用期间存活；menu 有效；命令号从 1 开始（0 = 取消）。
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, index + 1, PCWSTR(wide_label.as_ptr()));
        }
        // 原生的常用位置每行带对应文件夹的系统图标；取不到就退回通用文件夹图标，
        // 再失败才留空——不因为图标让菜单弹不出来。
        if let Some(icon) = folder_icon(path, edge) {
            bitmaps.attach(menu, position, &icon, edge);
        }
    }
    // SAFETY: menu 有效，只读项数。
    let position = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
    let pick = wide("选择位置…");
    // SAFETY: 与上面同一套；分隔线把常用位置和"选别的"分开。
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, places.len() + 1, PCWSTR(pick.as_ptr()));
    }
    if let Ok(icon) = crate::icon::load_folder(edge) {
        // 「选择位置…」也占一个图标位，和上方常用位置排成同一列。
        bitmaps.attach(menu, position + 1, &icon, edge);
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

    if command == 0 {
        return Ok(None);
    }
    if command == places.len() + 1 {
        return Ok(Some(TransferTarget::Pick));
    }
    Ok(places
        .get(command - 1)
        .map(|(_, path)| TransferTarget::Folder(path.clone())))
}

/// 位置下拉里一行目录的图标：先按真实路径取 Shell 图标（保留文件夹自定义图标），
/// 失败再退回通用文件夹图标。
fn folder_icon(path: &std::path::Path, edge: u32) -> Option<cabin_core::ports::IconBitmap> {
    crate::icon::load_path_icon(path, edge)
        .or_else(|_| crate::icon::load_folder(edge))
        .ok()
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

    /// 命令号到选项的映射：最后一项永远是「选择位置…」。
    #[test]
    fn command_indices_map_to_the_right_target() {
        let places = [
            ("文档".to_string(), PathBuf::from(r"C:\Users\x\Documents")),
            ("图片".to_string(), PathBuf::from(r"C:\Users\x\Pictures")),
        ];
        // 复用真实函数的映射规则（不弹菜单）：1-based 命令号。
        let resolve = |command: usize| -> Option<TransferTarget> {
            if command == 0 {
                None
            } else if command == places.len() + 1 {
                Some(TransferTarget::Pick)
            } else {
                places
                    .get(command - 1)
                    .map(|(_, path)| TransferTarget::Folder(path.clone()))
            }
        };
        assert_eq!(resolve(0), None);
        assert_eq!(
            resolve(1),
            Some(TransferTarget::Folder(PathBuf::from(r"C:\Users\x\Documents")))
        );
        assert_eq!(resolve(3), Some(TransferTarget::Pick));
        assert_eq!(resolve(9), None);
    }
}

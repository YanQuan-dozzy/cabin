//! 搜索范围菜单：搜索框左侧的小按钮。
//!
//! 目录范围决定从哪里遍历，「显示文件夹」决定目录本身能否出现在结果中。
//!
//! 与其它自绘菜单一样：Win32 `TrackPopupMenuEx`，模态、必须在 UI 线程以主窗口为 owner。

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_CHECKED, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::PCWSTR;

/// 菜单结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchMenuChoice {
    /// 只搜当前文件夹（递归子目录）。
    CurrentFolder,
    /// 所有固定盘 / 可移动盘。
    AllDrives,
    /// 在上一轮命中里再过滤。
    ToggleRefine,
    /// 把搜索结果从「按列排序」改回相关性顺序。
    RestoreRelevance,
    /// 切换是否显示文件夹类型的结果。
    ToggleFolders,
}

const CMD_CURRENT: usize = 1;
const CMD_ALL_DRIVES: usize = 2;
const CMD_REFINE: usize = 3;
const CMD_RELEVANCE: usize = 4;
const CMD_FOLDERS: usize = 6;

/// 弹出搜索范围菜单。
///
/// `can_refine` 为假（还没有命中）时「在结果中搜索」置灰：勾一个空基线只会得到空结果；
/// `sorted` 为假（结果本来就是相关性顺序）时「按相关性排序」置灰——菜单里总要有这一项，
/// 但点了不做事比置灰更让人困惑。
pub fn search_menu(
    owner: isize,
    all_drives: bool,
    show_folders: bool,
    refine: bool,
    can_refine: bool,
    sorted: bool,
) -> PortResult<Option<SearchMenuChoice>> {
    // SAFETY: 创建后交给下面的 `track` 配对 `DestroyMenu`。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    let current = wide("当前文件夹(&F)");
    let all = wide("所有磁盘(&A)");
    let folders_label = wide("显示文件夹(&D)");
    let refine_label = wide("在结果中搜索(&R)");
    let relevance_label = wide("按相关性排序(&V)");
    let separator = wide("");
    // SAFETY: 每个 label 在 append 期间存活；menu 有效。
    unsafe {
        let current_flags = if all_drives {
            MF_STRING
        } else {
            MF_STRING | MF_CHECKED
        };
        let all_flags = if all_drives {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let mut refine_flags = MF_STRING;
        if refine {
            refine_flags |= MF_CHECKED;
        }
        if !can_refine {
            refine_flags |= MF_GRAYED;
        }
        let _ = AppendMenuW(menu, current_flags, CMD_CURRENT, PCWSTR(current.as_ptr()));
        let _ = AppendMenuW(menu, all_flags, CMD_ALL_DRIVES, PCWSTR(all.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR(separator.as_ptr()));
        let folder_flags = if show_folders { MF_STRING | MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(menu, folder_flags, CMD_FOLDERS, PCWSTR(folders_label.as_ptr()));
        let _ = AppendMenuW(menu, refine_flags, CMD_REFINE, PCWSTR(refine_label.as_ptr()));
        let relevance_flags = if sorted {
            MF_STRING
        } else {
            MF_STRING | MF_GRAYED
        };
        let _ = AppendMenuW(
            menu,
            relevance_flags,
            CMD_RELEVANCE,
            PCWSTR(relevance_label.as_ptr()),
        );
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
    Ok(choice(command))
}

/// 命令号 → 语义。单独抽出来是为了能单测（菜单本身是模态的，测试跑不了）。
fn choice(command: usize) -> Option<SearchMenuChoice> {
    match command {
        CMD_CURRENT => Some(SearchMenuChoice::CurrentFolder),
        CMD_ALL_DRIVES => Some(SearchMenuChoice::AllDrives),
        CMD_REFINE => Some(SearchMenuChoice::ToggleRefine),
        CMD_RELEVANCE => Some(SearchMenuChoice::RestoreRelevance),
        CMD_FOLDERS => Some(SearchMenuChoice::ToggleFolders),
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
    fn command_ids_map_to_search_menu_entries() {
        assert_eq!(choice(CMD_CURRENT), Some(SearchMenuChoice::CurrentFolder));
        assert_eq!(choice(CMD_ALL_DRIVES), Some(SearchMenuChoice::AllDrives));
        assert_eq!(choice(CMD_REFINE), Some(SearchMenuChoice::ToggleRefine));
        assert_eq!(choice(CMD_FOLDERS), Some(SearchMenuChoice::ToggleFolders));
        assert_eq!(
            choice(CMD_RELEVANCE),
            Some(SearchMenuChoice::RestoreRelevance)
        );
        // 0 = 点菜单外面 / Esc；其它值是越界命令，都不能误判成某一项。
        assert_eq!(choice(0), None);
        assert_eq!(choice(5), None);
    }
}

use super::*;

/// 背景菜单里宿主自己的命令号区间：1 起（0 是取消），到 `SHELL_FIRST` 之前。
pub(crate) const OWN_VIEW_FIRST: u32 = 1;
/// 排序键占 16..24（八个键），递增 / 递减必须排在它们之后：
/// 之前只留了 5 个键的位置，补到 7 个键时 21/22 与递增 / 递减撞号，
/// 「作者 / 标记」两项点了只会翻方向。
pub(crate) const OWN_SORT_FIRST: u32 = 16;
pub(crate) const OWN_SORT_ASC: u32 = 24;
pub(crate) const OWN_SORT_DESC: u32 = 25;
pub(crate) const OWN_GROUP_NONE: u32 = 32;
pub(crate) const OWN_GROUP_FIRST: u32 = 33;
pub(crate) const OWN_REFRESH: u32 = 48;
pub(crate) const OWN_PASTE: u32 = 56;
pub(crate) const OWN_PASTE_SHORTCUT: u32 = 57;
pub(crate) const OWN_UNDO: u32 = 58;
pub(crate) const OWN_OPEN_TERMINAL: u32 = 59;
pub(crate) const OWN_SORT_MORE: u32 = 64;
pub(crate) const OWN_GROUP_MORE: u32 = 96;

pub(crate) fn background_kind(recycle: bool) -> cabin_core::FolderKind {
    if recycle { cabin_core::FolderKind::RecycleBin } else { cabin_core::FolderKind::Files }
}

pub(crate) fn append_more_keys(parent: HMENU, state: &BackgroundMenuState, grouping: bool) {
    let keys = cabin_core::sort::SortKey::more_keys(background_kind(state.in_recycle_bin), grouping);
    if keys.is_empty() {
        return;
    }
    let Ok(menu) = submenu() else { return };
    let (base, current) = if grouping {
        (OWN_GROUP_MORE, state.group_by)
    } else {
        (OWN_SORT_MORE, Some(state.sort.key))
    };
    for (index, &key) in keys.iter().enumerate() {
        append(menu, key.label(), base + index as u32, current == Some(key), true);
    }
    append_submenu(parent, "更多…", menu);
}
/// Shell 追加项从这里编号（与自己的区间留足空隙）。
pub(crate) const SHELL_FIRST: u32 = 0x1000;

pub(crate) fn is_own_menu(handle: isize) -> bool {
    OWN_MENUS.with(|slot| slot.borrow().contains(&handle))
}

/// 新建子菜单并登记，避免 `WM_INITMENUPOPUP` 被转给 Shell。
pub(crate) fn submenu() -> PortResult<HMENU> {
    // SAFETY: 创建后挂到父菜单上，父菜单销毁时一起销毁。
    let menu = unsafe { CreatePopupMenu() }.map_err(com::map_error)?;
    OWN_MENUS.with(|slot| slot.borrow_mut().push(menu.0 as isize));
    Ok(menu)
}

pub(crate) fn append(menu: HMENU, label: &str, command: u32, checked: bool, enabled: bool) {
    let label = wide(label);
    let mut flags = MF_STRING;
    if checked {
        flags |= MF_CHECKED;
    }
    if !enabled {
        flags |= MF_GRAYED;
    }
    // SAFETY: label 在调用期间存活；menu 有效；`AppendMenuW` 会复制字符串。
    unsafe {
        let _ = AppendMenuW(menu, flags, command as usize, PCWSTR(label.as_ptr()));
    }
}

/// UTF-16（带终止符）——`AppendMenuW` 要的就是这个。
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn append_separator(menu: HMENU) {
    // SAFETY: menu 有效；分隔线不需要字符串。
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
}

pub(crate) fn append_submenu(parent: HMENU, title: &str, sub: HMENU) {
    let title = wide(title);
    // SAFETY: title 在调用期间存活；两个菜单句柄都有效；`MF_POPUP` 要求把子菜单句柄
    // 当命令号传。
    unsafe {
        let _ = AppendMenuW(parent, MF_POPUP, sub.0 as usize, PCWSTR(title.as_ptr()));
    }
}

/// 背景菜单里属于宿主自己的那半截（原生由视图提供）。
///
/// 顺序与原生一致：查看 / 排序方式 / 分组依据 / 刷新 │ 粘贴 / 粘贴快捷方式 / 撤销。
/// Shell 会把这些之后的内容（第三方扩展、授予访问权限、新建、属性）追加在同一张菜单里。
pub(crate) fn build_own_part(menu: HMENU, state: &BackgroundMenuState) {
    // 查看：8 种（26300 起两族都有「内容」），当前项打勾。
    if let Ok(view) = submenu() {
        for (index, mode) in ViewMode::available_for(state.family).iter().enumerate() {
            append(
                view,
                mode.label(),
                OWN_VIEW_FIRST + index as u32,
                *mode == state.view,
                true,
            );
        }
        append_submenu(menu, "查看(V)", view);
    }

    // 排序方式：与功能区那个菜单同构。回收站用原生的五项（名称 / 原位置 / 删除日期 / 类型 / 大小）。
    if let Ok(sort) = submenu() {
        let keys = cabin_core::sort::SortKey::menu_keys(background_kind(state.in_recycle_bin));
        for (offset, key) in keys.iter().enumerate() {
            append(
                sort,
                key.label(),
                OWN_SORT_FIRST + offset as u32,
                *key == state.sort.key,
                true,
            );
        }
        append_more_keys(sort, state, false);
        append_separator(sort);
        append(
            sort,
            "递增",
            OWN_SORT_ASC,
            state.sort.direction == SortDirection::Ascending,
            true,
        );
        append(
            sort,
            "递减",
            OWN_SORT_DESC,
            state.sort.direction == SortDirection::Descending,
            true,
        );
        append_submenu(menu, "排序方式(O)", sort);
    }

    // 分组依据：(无) + 四项。
    if let Ok(group) = submenu() {
        append(
            group,
            "(无)",
            OWN_GROUP_NONE,
            state.group_by.is_none(),
            true,
        );
        let keys = cabin_core::sort::SortKey::group_keys(background_kind(state.in_recycle_bin));
        for (offset, &key) in keys.iter().enumerate() {
            append(group, key.label(), OWN_GROUP_FIRST + offset as u32, state.group_by == Some(key), true);
        }
        append_more_keys(group, state, true);
        append_submenu(menu, "分组依据(P)", group);
    }

    append(menu, "刷新(E)", OWN_REFRESH, false, true);
    append_separator(menu);

    append(menu, "粘贴(P)", OWN_PASTE, false, state.can_paste);
    append(
        menu,
        "粘贴快捷方式(S)",
        OWN_PASTE_SHORTCUT,
        false,
        state.can_paste_shortcut,
    );
    // 原生的撤销项把动作描述带上（「撤销 删除(U)」），没有可撤销项时置灰。
    let undo_label = match &state.undo {
        Some(description) => format!("撤销 {}", undo_short_label(description)),
        None => "撤销".to_string(),
    };
    append(menu, &undo_label, OWN_UNDO, false, state.undo.is_some());
    append_separator(menu);
}

/// 菜单里给撤销项用的短标签：只留第一个词（「删除 3 个项目」→「删除」），
/// 完整描述会把菜单撑得太宽。
pub(crate) fn undo_short_label(description: &str) -> String {
    description.split_whitespace().next().unwrap_or(description).to_string()
}

/// 找出 Shell 的终端项，保留它的标题与图标。终端扩展可能只给出本地化标题。
pub(crate) fn shell_terminal_command(menu: HMENU, shell_menu: &IContextMenu, shell_start: u32) -> Option<u32> {
    // SAFETY: menu 由调用方的 MenuGuard 持有，Shell 已追加完毕。
    let end = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
    for position in shell_start..end {
        // SAFETY: position 在有效菜单项范围内。弹出子菜单没有命令号，会返回 u32::MAX。
        let command = unsafe { GetMenuItemID(menu, position as i32) };
        if !(SHELL_FIRST..=CMD_LAST).contains(&command) {
            continue;
        }
        let mut label = [0u16; 128];
        // SAFETY: label 在调用期间可写，有效菜单句柄和位置同上。
        let len = unsafe { GetMenuStringW(menu, position, Some(&mut label), MF_BYPOSITION) };
        let label = String::from_utf16_lossy(&label[..len.max(0) as usize]).replace('&', "");
        let caption = label.split(['(', '（', '\t']).next().unwrap_or_default().trim();
        if matches!(caption, "在终端中打开" | "在 Windows 终端中打开")
            || caption.eq_ignore_ascii_case("Open in Terminal")
            || caption.eq_ignore_ascii_case("Open in Windows Terminal")
            || command_verb(shell_menu, (command - SHELL_FIRST) as usize)
                .is_some_and(|verb| {
                    verb.eq_ignore_ascii_case("OpenTerminalHere")
                        || verb.eq_ignore_ascii_case("WindowsTerminalOpenHere")
                })
        {
            return Some(command);
        }
    }
    None
}

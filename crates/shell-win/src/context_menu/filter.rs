use super::*;

use cabin_core::menu::ClassicMenuFilter;
use windows::Win32::UI::WindowsAndMessaging::{DeleteMenu, GetMenuItemID, GetMenuState, GetSubMenu};

/// 按设置过滤经典 Win32 菜单：删掉隐藏的内置项 / 扩展项、空出来的子菜单与分隔线。
///
/// `shell_first` 是 Shell 命令号基准（条目菜单 `CMD_FIRST`，背景菜单 `SHELL_FIRST`），
/// 用来把菜单项命令号换算成 `GetCommandString` 的下标；低于基准的是宿主自己的项，只按文案匹配。
/// `menu` 是菜单提供者，用于读取规范谓词（`delete` / `properties` 等）。
///
/// 返回过滤后菜单里是否还有可显示项。只改本函数拿到的 HMENU，不碰注册表。
pub(crate) fn filter_classic_menu(
    handle: HMENU,
    filter: &ClassicMenuFilter,
    shell_first: u32,
    menu: Option<&IContextMenu>,
) -> bool {
    if filter.is_empty() {
        return menu_has_content(handle);
    }
    filter_level(handle, filter, shell_first, menu);
    cleanup_separators(handle);
    menu_has_content(handle)
}

fn filter_level(
    handle: HMENU,
    filter: &ClassicMenuFilter,
    shell_first: u32,
    menu: Option<&IContextMenu>,
) {
    // SAFETY: handle 是调用方持有的有效菜单；下面按项数遍历并删除命中项。
    let count = unsafe { GetMenuItemCount(Some(handle)) }.max(0);
    for position in (0..count).rev() {
        // SAFETY: position 在当前菜单项范围内，state 只读。
        if is_separator(handle, position) {
            continue;
        }
        let mut label = menu_string(handle, position);
        // SAFETY: 同一个有效菜单句柄；子菜单无效时返回空句柄。
        let submenu = unsafe { GetSubMenu(handle, position) };
        if !submenu.is_invalid() {
            if filter.hides_label(&label) {
                // SAFETY: position 有效；删除弹出菜单项会一并销毁子菜单。
                let _ = unsafe { DeleteMenu(handle, position as u32, MF_BYPOSITION) };
                continue;
            }
            filter_level(submenu, filter, shell_first, menu);
            cleanup_separators(submenu);
            if !menu_has_content(submenu) {
                // SAFETY: 位置同上；被删空的子菜单入口整项删掉。
                let _ = unsafe { DeleteMenu(handle, position as u32, MF_BYPOSITION) };
            }
            continue;
        }
        // SAFETY: 非子菜单项的命令号，position 有效。
        let id = unsafe { GetMenuItemID(handle, position) };
        let offset = id
            .checked_sub(shell_first)
            .map(|offset| offset as usize);
        let verb = menu.and_then(|menu| {
            let offset = offset?;
            command_verb(menu, offset).or_else(|| command_verb_ascii(menu, offset))
        });
        // owner-draw 扩展可能没有菜单字符串，只给了规范谓词；用同一个文案参与隐藏匹配。
        if label.trim().is_empty() {
            if let Some(verb) = &verb {
                label = verb.clone();
            }
        }
        let hidden = filter.hides_label(&label)
            || verb.as_deref().is_some_and(|verb| filter.hides_verb(verb));
        if hidden {
            // SAFETY: position 有效；只移除当前弹出菜单里的这一项。
            let _ = unsafe { DeleteMenu(handle, position as u32, MF_BYPOSITION) };
        }
    }
}

/// 去掉开头 / 结尾以及连续重复的分隔线。
pub(super) fn cleanup_separators(handle: HMENU) {
    loop {
        // SAFETY: handle 有效；只读项数。
        let count = unsafe { GetMenuItemCount(Some(handle)) }.max(0);
        if count == 0 {
            return;
        }
        let mut changed = false;
        for position in 0..count {
            if !is_separator(handle, position) {
                continue;
            }
            let previous_separator = position > 0 && is_separator(handle, position - 1);
            if position == 0 || previous_separator || position + 1 == count {
                // SAFETY: position 有效；删完从头重扫，索引不会失效。
                let _ = unsafe { DeleteMenu(handle, position as u32, MF_BYPOSITION) };
                changed = true;
                break;
            }
        }
        if !changed {
            return;
        }
    }
}

/// 菜单里是否还有非分隔线项（子菜单已先经过过滤，空子菜单会被删掉）。
fn menu_has_content(handle: HMENU) -> bool {
    // SAFETY: handle 有效；只读遍历。
    let count = unsafe { GetMenuItemCount(Some(handle)) }.max(0);
    (0..count).any(|position| !is_separator(handle, position))
}

fn is_separator(handle: HMENU, position: i32) -> bool {
    // SAFETY: position 在调用方给出的有效菜单项范围内。
    let state = unsafe { GetMenuState(handle, position as u32, MF_BYPOSITION) };
    state & MF_SEPARATOR.0 != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::menu::{ClassicMenuFilter, MenuSurface};
    use cabin_core::settings::MenuItemId;

    fn labels(menu: HMENU) -> Vec<String> {
        // SAFETY: menu 由测试创建且仍存活，只读项数。
        let count = unsafe { GetMenuItemCount(Some(menu)) }.max(0);
        (0..count)
            .map(|position| {
                if is_separator(menu, position) {
                    "—".to_string()
                } else {
                    menu_string(menu, position)
                }
            })
            .collect()
    }

    fn append(menu: HMENU, label: &str, id: usize) {
        let label = wide(label);
        // SAFETY: label 在调用期间存活，menu 由本测试创建并负责销毁。
        let _ = unsafe { AppendMenuW(menu, MF_STRING, id, PCWSTR(label.as_ptr())) };
    }

    #[test]
    fn filters_hidden_labels_submenus_and_separators() {
        let mut settings = cabin_core::Settings::default();
        settings.set_menu_item_hidden(MenuItemId::Properties, true);
        settings.menu_hidden_extensions.insert("winrar".to_string());
        let filter = ClassicMenuFilter::from_settings(&settings, MenuSurface::Item);
        // SAFETY: 本测试只操作自己创建并销毁的弹出菜单，不涉及 Shell / COM。
        let menu = unsafe { CreatePopupMenu() }.unwrap();
        append(menu, "打开(&O)", 1);
        append(menu, "属性(&R)", 2);
        // SAFETY: 追加分隔线不需要字符串。
        let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
        append(menu, "Grant access to(&G)", 3);
        // SAFETY: 同上。
        let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
        // 子菜单被隐藏时整项删除；只隐藏子项的菜单保留外壳并清掉分隔线。
        // SAFETY: 本测试只操作自己创建并销毁的弹出菜单，不涉及 Shell / COM。
        let sub_a = unsafe { CreatePopupMenu() }.unwrap();
        append(sub_a, "Add to archive...", 4);
        let wide_title = wide("WinRAR(&R)");
        // SAFETY: 标题缓冲区在调用期间存活，两个菜单句柄都由本测试持有。
        let _ = unsafe { AppendMenuW(menu, MF_POPUP, sub_a.0 as usize, PCWSTR(wide_title.as_ptr())) };
        // SAFETY: 本测试只操作自己创建并销毁的弹出菜单，不涉及 Shell / COM。
        let sub_b = unsafe { CreatePopupMenu() }.unwrap();
        append(sub_b, "属性(&R)", 5);
        append(sub_b, "打开(&O)", 6);
        let wide_title = wide("7-Zip");
        // SAFETY: 标题缓冲区在调用期间存活，两个菜单句柄都由本测试持有。
        let _ = unsafe { AppendMenuW(menu, MF_POPUP, sub_b.0 as usize, PCWSTR(wide_title.as_ptr())) };

        let has_entries = filter_classic_menu(menu, &filter, CMD_FIRST, None);
        assert!(has_entries);
        assert_eq!(
            labels(menu),
            vec!["打开(&O)", "—", "Grant access to(&G)", "—", "7-Zip"]
        );
        // SAFETY: menu 仍有效，索引 4 是刚检查过的子菜单项。
        let sub_b = unsafe { GetSubMenu(menu, 4) };
        assert_eq!(labels(sub_b), vec!["打开(&O)"], "只有「属性」被删掉，子菜单保留");
        // SAFETY: 菜单由本测试创建，函数末尾销毁（会连带销毁子菜单）。
        let _ = unsafe { DestroyMenu(menu) };
    }
}

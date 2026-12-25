//! 「网络」根没有文件系统路径。视图命令由宿主执行，附加命令来自网络文件夹自身。
use super::*;
use cabin_core::i18n::tr;
use cabin_core::menu::ClassicMenuFilter;
use cabin_core::sort::SortKey;
use windows::Win32::UI::WindowsAndMessaging::{CheckMenuRadioItem, MF_BYCOMMAND};

const NETWORK_PROPERTIES: u32 = 60;

struct Background {
    popup: MenuGuard,
    provider: Option<(IContextMenu, pidl::OwnedPidl)>,
}

impl Background {
    fn query(owner: HWND, extended: bool) -> PortResult<Self> {
        let (menu, pidl) = background_shell_menu(&EntryId::Network, owner)?;
        let popup = MenuGuard::new()?;
        let handle = popup.handle();
        // SAFETY: 空白处请求的是文件夹自身的 IContextMenu。命令号低段留给视图。
        let hr = unsafe {
            menu.QueryContextMenu(handle, 0, SHELL_FIRST, CMD_LAST, query_flags(0, extended))
        };
        com::check(hr, "QueryContextMenu(network background)")?;
        filter_classic_menu(handle, &ClassicMenuFilter::network_background_exclusions(), SHELL_FIRST, Some(&menu));
        Ok(Self { popup, provider: Some((menu, pidl)) })
    }

    fn entries(&self) -> Vec<ShellEntry> {
        let Some((menu, _)) = &self.provider else { return Vec::new() };
        // SAFETY: 快照只读，菜单及其提供程序活到遍历结束。
        unsafe { walk_menu(self.popup.handle(), menu, SHELL_FIRST) }
    }
}

pub(super) fn entries(owner: HWND) -> PortResult<Vec<ShellEntry>> {
    Ok(Background::query(owner, false)?.entries())
}

/// 在主窗口线程回放网络背景扩展。与设备菜单一样，重新核对命令号和文案。
pub fn invoke_network_background_entry(
    owner: isize, position: (i32, i32), id: u32, label: &str,
) -> PortResult<BackgroundMenuChoice> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let native = Background::query(owner, false)?;
    if !(SHELL_FIRST..=CMD_LAST).contains(&id)
        || !network::enabled_entry(&ShellEntry::sanitize(native.entries()), id, label)
    {
        return Err(PortError::Unsupported("菜单项已失效"));
    }
    let Some((menu, _)) = &native.provider else { return Err(PortError::NotFound) };
    invoke_extension(menu, owner, id, POINT { x: position.0, y: position.1 })
}

fn invoke_extension(menu: &IContextMenu, owner: HWND, id: u32, point: POINT) -> PortResult<BackgroundMenuChoice> {
    match invoke(menu, owner, (id - SHELL_FIRST) as usize, point) {
        Err(PortError::Shell { hr, .. }) if hr == HRESULT::from_win32(ERROR_CANCELLED.0).0 => {
            Ok(BackgroundMenuChoice::Cancelled)
        }
        result => result.map(|()| BackgroundMenuChoice::Shell),
    }
}

fn prepend_submenu(parent: HMENU, title: &str, child: MenuGuard) -> PortResult<()> {
    let title = wide(title);
    let handle = child.handle();
    // SAFETY: 插入成功后由父菜单销毁子菜单，失败时仍归 child。自建子菜单不转发给扩展。
    unsafe {
        InsertMenuW(parent, 0, MF_BYPOSITION | MF_POPUP, handle.0 as usize, PCWSTR(title.as_ptr()))
            .map_err(com::map_error)?;
    }
    std::mem::forget(child);
    OWN_MENUS.with(|slot| slot.borrow_mut().push(handle.0 as isize));
    Ok(())
}

fn radio_item(menu: HMENU, label: &str, id: u32, selected: bool) {
    append(menu, label, id, selected, true);
    if selected {
        // SAFETY: id 属于刚加入的项。仅将当前项换成单选圆点，排序键和方向各保留一个。
        let _ = unsafe { CheckMenuRadioItem(menu, id, id, id, MF_BYCOMMAND.0) };
    }
}

fn add_view_commands(handle: HMENU, state: &BackgroundMenuState) -> PortResult<()> {
    // Shell 的原始子菜单和 owner-draw 位图留在原位，视图命令倒序插到它们前面。
    let refresh = wide(&format!("{}(&E)", tr("刷新")));
    // SAFETY: handle 由调用方持有，系统在插入时复制文字。
    unsafe {
        if GetMenuItemCount(Some(handle)) > 0 {
            InsertMenuW(handle, 0, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null())
                .map_err(com::map_error)?;
        }
        InsertMenuW(handle, 0, MF_BYPOSITION | MF_STRING, OWN_REFRESH as usize, PCWSTR(refresh.as_ptr()))
            .map_err(com::map_error)?;
    }
    let group = MenuGuard::new()?;
    let sort = MenuGuard::new()?;
    radio_item(group.handle(), tr("(无)"), OWN_GROUP_NONE, state.group_by.is_none());
    for (offset, &key) in SortKey::NETWORK_KEYS.iter().enumerate() {
        radio_item(group.handle(), key.label(), OWN_GROUP_FIRST + offset as u32, state.group_by == Some(key));
        radio_item(sort.handle(), key.label(), OWN_SORT_FIRST + offset as u32, state.sort.key == key);
    }
    append_separator(sort.handle());
    radio_item(sort.handle(), tr("递增"), OWN_SORT_ASC, state.sort.direction == SortDirection::Ascending);
    radio_item(sort.handle(), tr("递减"), OWN_SORT_DESC, state.sort.direction == SortDirection::Descending);
    prepend_submenu(handle, &format!("{}(&P)", tr("分组依据")), group)?;
    prepend_submenu(handle, &format!("{}(&O)", tr("排序方式")), sort)?;

    let view = MenuGuard::new()?;
    for (index, mode) in ViewMode::available_for(state.family).iter().enumerate() {
        radio_item(view.handle(), mode.label(), OWN_VIEW_FIRST + index as u32, *mode == state.view);
    }
    prepend_submenu(handle, &format!("{}(&V)", tr("查看")), view)?;
    append_separator(handle);
    if let Some(undo) = &state.undo {
        append(handle, &format!("{} {}(&U)\tCtrl+Z", tr("撤销"), undo_short_label(undo)), OWN_UNDO, false, true);
        append_separator(handle);
    }
    append(handle, &format!("{}(&R)", tr("属性")), NETWORK_PROPERTIES, false, true);
    Ok(())
}

fn view_choice(id: u32, state: &BackgroundMenuState) -> BackgroundMenuChoice {
    use BackgroundMenuChoice::*;
    match id {
        OWN_REFRESH => Refresh,
        OWN_UNDO if state.undo.is_some() => Undo,
        NETWORK_PROPERTIES => Properties,
        OWN_SORT_ASC => SortDirection(cabin_core::sort::SortDirection::Ascending),
        OWN_SORT_DESC => SortDirection(cabin_core::sort::SortDirection::Descending),
        OWN_GROUP_NONE => Group(None),
        _ => {
            // 网络菜单的第二个键是类型，不能按普通文件夹的「修改日期」解码。
            let key = |base| id.checked_sub(base).and_then(|i| SortKey::NETWORK_KEYS.get(i as usize)).copied();
            if let Some(key) = key(OWN_SORT_FIRST) {
                Sort(key)
            } else if let Some(key) = key(OWN_GROUP_FIRST) {
                Group(Some(key))
            } else {
                id.checked_sub(OWN_VIEW_FIRST)
                    .and_then(|i| ViewMode::available_for(state.family).get(i as usize).copied())
                    .map(View).unwrap_or(Cancelled)
            }
        }
    }
}

/// 在主窗口线程打开「网络」根的经典背景菜单。即使系统没提供扩展，刷新与属性仍然可用。
pub fn network_background_menu(
    owner: isize, state: &BackgroundMenuState, position: (i32, i32),
    filter: &ClassicMenuFilter, extended: bool,
) -> PortResult<BackgroundMenuChoice> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let native = match Background::query(owner, extended) {
        Ok(menu) => menu,
        Err(error) => {
            tracing::debug!(%error, "网络文件夹没有可用的背景扩展");
            Background { popup: MenuGuard::new()?, provider: None }
        }
    };
    let point = POINT { x: position.0, y: position.1 };
    let menu = native.provider.as_ref().map(|(menu, _)| menu);
    let handle = native.popup.handle();
    let result = (|| {
        add_view_commands(handle, state)?;
        if !filter_classic_menu(handle, filter, SHELL_FIRST, menu) {
            return Ok(0);
        }
        run_menu(native.popup, menu, owner, point)
    })();
    OWN_MENUS.with(|slot| slot.borrow_mut().clear());
    let id = result?;
    match menu {
        Some(menu) if (SHELL_FIRST..=CMD_LAST).contains(&id) => invoke_extension(menu, owner, id, point),
        _ => Ok(view_choice(id, state)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::view_mode::ThemeFamily;
    use windows::Win32::UI::WindowsAndMessaging::{MFT_RADIOCHECK, MIIM_FTYPE};

    fn state(family: ThemeFamily) -> BackgroundMenuState {
        BackgroundMenuState {
            view: ViewMode::Tiles,
            family,
            sort: cabin_core::sort::SortSpec::default(),
            group_by: Some(SortKey::Type),
            in_recycle_bin: false,
            can_paste: true,
            can_paste_shortcut: true,
            undo: None,
        }
    }

    #[test]
    fn network_background_classic_uses_network_keys_and_keeps_provider_commands() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let state = state(family);
            let popup = MenuGuard::new().expect("创建菜单");
            let handle = popup.handle();
            append(handle, "刷新(&E)", SHELL_FIRST, false, true);
            append(handle, "Paste shortcut", SHELL_FIRST + 1, false, true);
            append(handle, "设备扩展", SHELL_FIRST + 2, false, true);
            append(handle, "属性(&R)", SHELL_FIRST + 3, false, true);
            filter_classic_menu(handle, &ClassicMenuFilter::network_background_exclusions(), SHELL_FIRST, None);
            add_view_commands(handle, &state).expect("添加视图命令");
            // SAFETY: 只检查本测试持有的菜单，不显示也不执行任何命令。
            unsafe {
                assert_eq!(GetMenuItemCount(Some(handle)), 8);
                let view = GetSubMenu(handle, 0);
                let sort = GetSubMenu(handle, 1);
                let group = GetSubMenu(handle, 2);
                for (index, mode) in ViewMode::available_for(family).into_iter().enumerate() {
                    let id = GetMenuItemID(view, index as i32);
                    assert_eq!(view_choice(id, &state), BackgroundMenuChoice::View(mode));
                }
                assert_eq!(GetMenuItemCount(Some(sort)), 5);
                assert_eq!(GetMenuItemCount(Some(group)), 3);
                assert_eq!(view_choice(GetMenuItemID(sort, 1), &state), BackgroundMenuChoice::Sort(SortKey::Type));
                assert_eq!(view_choice(GetMenuItemID(group, 0), &state), BackgroundMenuChoice::Group(None));
                assert_eq!(view_choice(GetMenuItemID(group, 2), &state), BackgroundMenuChoice::Group(Some(SortKey::Type)));
                assert_ne!(GetMenuState(group, 2, MF_BYPOSITION) & MF_CHECKED.0, 0);
                let mut info = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_FTYPE,
                    ..Default::default()
                };
                GetMenuItemInfoW(group, 2, true, &mut info).expect("读取分组标记");
                assert!(info.fType.contains(MFT_RADIOCHECK));
                assert_eq!(view_choice(GetMenuItemID(handle, 3), &state), BackgroundMenuChoice::Refresh);
                assert_eq!(GetMenuItemID(handle, 5), SHELL_FIRST + 2);
                assert_eq!(view_choice(GetMenuItemID(handle, 7), &state), BackgroundMenuChoice::Properties);
            }
            OWN_MENUS.with(|slot| slot.borrow_mut().clear());
        }
    }

    #[test]
    fn network_background_no_provider_keeps_refresh_and_guards_undo() {
        let mut state = state(ThemeFamily::Win10);
        for id in [0, OWN_UNDO, OWN_PASTE, OWN_PASTE_SHORTCUT, OWN_SORT_FIRST + 2, OWN_OPEN_TERMINAL] {
            assert_eq!(view_choice(id, &state), BackgroundMenuChoice::Cancelled);
        }
        state.undo = Some("移动 1 个项目".into());
        let popup = MenuGuard::new().expect("创建菜单");
        let handle = popup.handle();
        add_view_commands(handle, &state).expect("无扩展时也提供宿主菜单");
        // SAFETY: 只读取测试菜单的命令号。
        unsafe {
            assert_eq!(view_choice(GetMenuItemID(handle, 3), &state), BackgroundMenuChoice::Refresh);
            assert_eq!(view_choice(GetMenuItemID(handle, 5), &state), BackgroundMenuChoice::Undo);
            assert_eq!(view_choice(GetMenuItemID(handle, 7), &state), BackgroundMenuChoice::Properties);
        }
        OWN_MENUS.with(|slot| slot.borrow_mut().clear());
    }
}

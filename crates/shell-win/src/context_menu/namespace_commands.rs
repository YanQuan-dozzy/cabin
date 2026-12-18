//! 由虚拟项目所属的 Shell 提供程序打开属性或选择关联程序。

use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemInfoW, MENUITEMINFOW, MIIM_ID, MIIM_STATE, MIIM_SUBMENU, MFS_DISABLED};

use super::*;

/// 虚拟项目可请求的原生菜单命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamespaceCommand {
    Properties,
    OpenWith,
}

impl NamespaceCommand {
    fn accepts(self, verb: &str) -> bool {
        let verbs: &[&str] = match self {
            Self::Properties => &["properties", "Windows.Properties"],
            Self::OpenWith => &["openas", "openwith", "Windows.OpenWith"],
        };
        verbs.iter().any(|known| verb.eq_ignore_ascii_case(known))
    }
}

/// 从完整的虚拟选区查询规范命令，并在 owner 所在的 UI 线程调用。
///
/// `Ok(false)` 表示提供程序没公布该命令。已发出的命令失败时不改用其他项或处理器重试。
pub fn invoke_namespace_command(owner: isize, items: &[EntryId], command: NamespaceCommand) -> PortResult<bool> {
    if !eligible_selection(items, command) {
        return Ok(false);
    }
    if owner == 0 {
        return Err(PortError::Unsupported("窗口尚未就绪"));
    }
    let owner = HWND(owner as *mut core::ffi::c_void);
    let mut target = match item_menu_target(items) {
        Ok(target) => target,
        Err(error) if error == DIFFERENT_MENU_PARENTS => {
            return mixed::invoke_namespace_command(items, owner, command);
        }
        Err(error) => return Err(error),
    };
    let children: Vec<_> = target.relatives.iter().map(|pidl| pidl.cast_const()).collect();
    // SAFETY: 与经典菜单共用同一父目录和相对 PIDL，使用当前 UI STA 的 owner。
    let menu = unsafe { target.folder.GetUIObjectOf::<IContextMenu>(owner, &children, None) };
    if let Ok(menu) = menu {
        if invoke_published_command(&menu, owner, items.len(), command)? {
            return Ok(true);
        }
    }
    // 有的命名空间通过默认菜单注册属性页，只有该菜单会公布相同规范谓词。
    match create_item_menu(owner, &mut target, &[]) {
        Ok(menu) => {
            if invoke_published_command(&menu, owner, items.len(), command)? {
                return Ok(true);
            }
        }
        Err(error) => {
            tracing::debug!(%error, "命名空间未提供条目菜单");
        }
    }

    // 某些提供程序要由真实视图为它设置 site。只有回读选区与原项目完全一致，才取视图菜单。
    let relatives: Vec<_> = target.relatives.iter().map(|pidl| pidl.cast_const()).collect();
    let hosted = match crate::native_paste::selected_item_menu(&target.folder_pidl, &relatives) {
        Ok(menu) => menu,
        Err(error) => {
            tracing::debug!(%error, "命名空间视图未能提供完整选区菜单");
            return Ok(false);
        }
    };
    invoke_published_command(&hosted.menu, owner, items.len(), command)
}

fn eligible_selection(items: &[EntryId], command: NamespaceCommand) -> bool {
    items.iter().any(|id| matches!(id, EntryId::Pidl(_)))
        && (command == NamespaceCommand::Properties || items.len() == 1)
}

pub(super) fn invoke_published_command(
    menu: &IContextMenu,
    owner: HWND,
    count: usize,
    command: NamespaceCommand,
) -> PortResult<bool> {
    let Some((popup, offset, submenu)) = published_command(menu, count, command)? else {
        return Ok(false);
    };
    let (x, y) = cursor_screen_position()?;
    let point = POINT { x, y };
    let offset = if submenu.is_invalid() {
        offset
    } else {
        // 直接显示提供程序公示的「打开方式」子菜单，原生扩展按需填充自己的应用候选。
        let picked = run_menu_at(popup, submenu, Some(menu), owner, point)?;
        if !(CMD_FIRST..=CMD_LAST).contains(&picked) {
            return Ok(true);
        }
        (picked - CMD_FIRST) as usize
    };
    match invoke(menu, owner, offset, point) {
        Err(PortError::Shell { hr, .. }) if hr == HRESULT::from_win32(ERROR_CANCELLED.0).0 => Ok(true),
        result => result.map(|()| true),
    }
}

fn published_command(
    menu: &IContextMenu,
    count: usize,
    command: NamespaceCommand,
) -> PortResult<Option<(MenuGuard, usize, HMENU)>> {
    let popup = MenuGuard::new()?;
    let handle = popup.handle();
    // SAFETY: handle 是当前 STA 的空菜单。保留真实子菜单，以支持懒加载的应用列表。
    let result = unsafe { menu.QueryContextMenu(handle, 0, CMD_FIRST, CMD_LAST, query_flags(count, false)) };
    if let Err(error) = com::check(result, "查询命名空间的属性或打开方式") {
        tracing::debug!(%error, "命名空间无法查询命令");
        return Ok(None);
    }
    let consumed = u32::from(result.0 as u16);
    // SAFETY: handle 由 popup 持有，并在结果使用完前保留。
    let visible = unsafe { GetMenuItemCount(Some(handle)) };
    for position in 0..visible {
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID | MIIM_STATE | MIIM_SUBMENU,
            ..Default::default()
        };
        // SAFETY: info 配好了结构体大小；按位置查询仍存活的菜单，不接管子菜单所有权。
        if unsafe { GetMenuItemInfoW(handle, position as u32, true, &mut info) }.is_err()
            || info.fState.0 & MFS_DISABLED.0 != 0
            || !(CMD_FIRST..=CMD_LAST).contains(&info.wID)
            || info.wID - CMD_FIRST >= consumed
            || (!info.hSubMenu.is_invalid() && command != NamespaceCommand::OpenWith)
        {
            continue;
        }
        let offset = (info.wID - CMD_FIRST) as usize;
        if command_verb(menu, offset).or_else(|| command_verb_ascii(menu, offset))
            .is_some_and(|verb| command.accepts(&verb))
        {
            return Ok(Some((popup, offset, info.hSubMenu)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::id::Pidl;

    #[test]
    fn virtual_commands_require_selection_and_open_with_is_single_item() {
        let path = EntryId::from_path(std::path::Path::new(r"C:\sample.txt"));
        let item = EntryId::from_pidl(Pidl::from_bytes([0u8, 0].as_slice()));
        assert!(!eligible_selection(std::slice::from_ref(&path), NamespaceCommand::Properties));
        assert!(eligible_selection(std::slice::from_ref(&item), NamespaceCommand::OpenWith));
        assert!(!eligible_selection(&[path.clone(), item.clone()], NamespaceCommand::OpenWith));
        assert!(eligible_selection(&[path, item], NamespaceCommand::Properties));
    }

    #[test]
    fn namespace_commands_match_only_the_published_canonical_verbs() {
        assert!(NamespaceCommand::OpenWith.accepts("openas"));
        assert!(NamespaceCommand::OpenWith.accepts("Windows.OpenWith"));
        assert!(!NamespaceCommand::OpenWith.accepts("open"));
        assert!(NamespaceCommand::Properties.accepts("Windows.Properties"));
        assert!(!NamespaceCommand::Properties.accepts("propertiesExtension"));
    }

    #[test]
    fn hosted_zip_view_builds_menu_for_both_selected_children_without_invoking() {
        use cabin_core::ports::{CancelToken, ShellPort};
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};

        let _guard = MENU_TEST_LOCK.lock().unwrap();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("cabin-namespace-menu-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let names = ["一.txt", "二.txt"];
        for name in names {
            std::fs::write(root.join(name), b"content").unwrap();
        }
        let archive = root.join("sample.zip");
        crate::compress_zip(&archive, &root, &names.map(std::ffi::OsString::from)).unwrap();
        let host = crate::ShellHost::spawn().unwrap();
        let result = if let Some(folder) = host.resolve_archive_folder(&EntryId::from(archive.as_path())).unwrap() {
            let items = host.enum_folder(&folder, &CancelToken::new()).unwrap();
            let items: Vec<_> = items.into_iter().filter(|entry| names.contains(&entry.name()))
                .map(|entry| entry.id).collect();
            assert_eq!(items.len(), 2);
            std::thread::spawn(move || {
                // SAFETY: 模拟经典菜单自己的 STA，只构建隐藏视图和菜单，无模态调用。
                unsafe { OleInitialize(None) }.unwrap();
                let result = (|| {
                    let target = item_menu_target(&items)?;
                    let relatives: Vec<_> = target.relatives.iter().map(|pidl| pidl.cast_const()).collect();
                    crate::native_paste::selected_item_menu(&target.folder_pidl, &relatives).map(|_| ())
                })();
                // SAFETY: 本线程的视图和菜单均已销毁，和 OleInitialize 配对。
                unsafe { OleUninitialize() };
                result
            }).join().unwrap()
        } else {
            // 第三方默认 ZIP 关联不会交给 Cabin 的系统视图。
            Ok(())
        };
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(result, Ok(()));
    }
}

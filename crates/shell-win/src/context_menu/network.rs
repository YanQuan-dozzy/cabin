//! 「网络」设备要保留发现时的 PIDL。把它解析成 UNC 再查菜单会得到文件夹命令。
use super::*;
use cabin_core::i18n::tr;
use cabin_core::menu::{ClassicMenuFilter, ShellEntryKind, strip_mnemonics, visibility_key};
use windows::Win32::UI::WindowsAndMessaging::{DeleteMenu, SetMenuDefaultItem};

mod navigation;
pub use navigation::{NetworkNavAction, network_navigation_menu};

/// 单台计算机上由 Cabin 执行的命令。其他设备的行为全部由所属提供程序决定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkAction {
    Open,
    NewTab,
    NewWindow,
    TogglePin,
    RemoteDesktop,
}

/// 经典菜单沿用资源管理器的四个入口。新标签页只在 Win11 精简菜单里提供。
const CLASSIC: [NetworkAction; 4] = [
    NetworkAction::Open, NetworkAction::NewWindow,
    NetworkAction::TogglePin, NetworkAction::RemoteDesktop,
];
const FIRST_HOST: u32 = CMD_LAST + 1;

impl NetworkAction {
    /// 两种菜单共用同一份文案，固定状态来自当前窗口的快速访问。
    pub fn label(self, pinned: bool) -> &'static str {
        tr(match self {
            Self::Open => "打开",
            Self::NewTab => "在新标签页中打开",
            Self::NewWindow => "在新窗口中打开",
            Self::TogglePin if pinned => "从快速访问取消固定",
            Self::TogglePin => "固定到快速访问",
            Self::RemoteDesktop => "使用“远程桌面连接”进行连接",
        })
    }
}

/// 部分网络提供程序只给菜单文字。仅匹配完整命令，避免吞掉另一个程序的「打开…」。
fn host_command(verb: &str, text: &str) -> bool {
    let verb = verb.to_ascii_lowercase();
    matches!(verb.strip_prefix("windows.").unwrap_or(&verb),
        "open" | "opennewwindow" | "opennewtab" | "pintohome" | "unpinfromhome" | "remotecomputer"
    ) || matches!(visibility_key(&strip_mnemonics(text)).as_str(),
        "打开" | "在新标签页中打开" | "在新窗口中打开" | "固定到快速访问" | "从快速访问取消固定"
        | "固定到“快速访问”" | "从“快速访问”取消固定" | "使用“远程桌面连接”进行连接"
        | "open" | "open in new tab" | "open in new window" | "pin to quick access"
        | "unpin from quick access" | "connect with remote desktop connection"
    )
}

fn compact_command(verb: &str, text: &str) -> bool {
    let verb = verb.to_ascii_lowercase();
    matches!(verb.strip_prefix("windows.").unwrap_or(&verb),
        "pintostartscreen" | "unpinfromstartscreen" | "link" | "createshortcut"
    ) || matches!(visibility_key(&strip_mnemonics(text)).as_str(),
        "固定到“开始”屏幕" | "固定到“开始”菜单" | "固定到“开始”" | "从“开始”屏幕取消固定"
        | "从“开始”菜单取消固定" | "创建快捷方式" | "pin to start" | "unpin from start" | "create shortcut"
    )
}

struct NetworkMenu {
    popup: MenuGuard,
    menu: IContextMenu,
    // 相对 PIDL 引用这些缓冲区，必须活到调用结束。
    _target: ItemMenuTarget,
}

impl NetworkMenu {
    fn query(items: &[EntryId], owner: HWND, extended: bool) -> PortResult<Self> {
        let mut target = item_menu_target(items)?;
        let children: Vec<_> = target.relatives.iter().map(|pidl| pidl.cast_const()).collect();
        // SAFETY: 已校验同一父目录，所有子项均由 target 持有。
        let menu = unsafe { target.folder.GetUIObjectOf::<IContextMenu>(owner, &children, None) }
            .or_else(|_| create_item_menu(owner, &mut target, &[]))?;
        let popup = MenuGuard::new()?;
        // 网络发现视图没有就地重命名能力。快照、回放和弹窗共用相同的命令编号空间。
        let flags = query_flags(items.len(), extended) & !CMF_CANRENAME;
        // SAFETY: popup 持有有效的空菜单，宿主命令号在分配区间以外。
        let hr = unsafe { menu.QueryContextMenu(popup.handle(), 0, CMD_FIRST, CMD_LAST, flags) };
        com::check(hr, "QueryContextMenu(network)")?;
        if items == [EntryId::Network] {
            filter_classic_menu(popup.handle(), &ClassicMenuFilter::network_navigation_exclusions(), CMD_FIRST, Some(&menu));
        }
        Ok(Self { popup, menu, _target: target })
    }

    fn verb(&self, id: u32) -> String {
        if !(CMD_FIRST..=CMD_LAST).contains(&id) {
            return String::new();
        }
        let offset = (id - CMD_FIRST) as usize;
        command_verb(&self.menu, offset).or_else(|| command_verb_ascii(&self.menu, offset))
            .unwrap_or_default()
    }

    fn entries(&self, item: &EntryId, one_step: bool) -> Vec<ShellEntry> {
        // SAFETY: popup 和 menu 在遍历期间均有效。
        let mut entries = unsafe { walk_menu(self.popup.handle(), &self.menu, CMD_FIRST) };
        entries.retain(|entry| match entry.kind {
            ShellEntryKind::Item => {
                let verb = self.verb(entry.id);
                if *item == EntryId::Network {
                    return one_step || compact_command(&verb, &entry.text);
                }
                !host_command(&verb, &entry.text) && (one_step || compact_command(&verb, &entry.text))
            }
            ShellEntryKind::Submenu(_) => one_step,
            ShellEntryKind::Separator => true,
        });
        entries
    }
}

// 只修改本次弹出的菜单。即使网络提供程序暂时不可用，仍可使用四个本地入口。
fn add_computer_commands(
    handle: HMENU, pinned: bool, filter: &ClassicMenuFilter, verb: impl Fn(u32) -> String,
) -> PortResult<()> {
    // 只替换由 Cabin 接管的顶层命令。扩展、子菜单、位图和系统项都留在原 HMENU。
    // SAFETY: 按倒序移除，后续位置不受影响。子菜单没有叶子命令号。
    let count = unsafe { GetMenuItemCount(Some(handle)) };
    for pos in (0..count).rev() {
        // SAFETY: pos 在当前有效范围内。
        let id = unsafe { GetMenuItemID(handle, pos) };
        if (CMD_FIRST..=CMD_LAST).contains(&id)
            && host_command(&verb(id), &menu_string(handle, pos))
        {
            // SAFETY: pos 指向上面已核对的叶子项。
            unsafe { DeleteMenu(handle, pos as u32, MF_BYPOSITION) }.map_err(com::map_error)?;
        }
    }
    filter::cleanup_separators(handle);
    for (index, action) in CLASSIC.into_iter().enumerate().rev() {
        let label = action.label(pinned);
        if filter.hides_label(label) {
            continue;
        }
        let label = match action {
            NetworkAction::Open => format!("{label}(&O)"),
            NetworkAction::NewWindow => format!("{label}(&E)"),
            _ => label.to_owned(),
        };
        let id = FIRST_HOST + index as u32;
        let label = wide(&label);
        // SAFETY: 系统复制字符串。倒序插到开头使默认的「打开」排在第一项。
        unsafe {
            InsertMenuW(handle, 0, MF_BYPOSITION | MF_STRING, id as usize, PCWSTR(label.as_ptr()))
                .map_err(com::map_error)?;
            if action == NetworkAction::Open {
                let _ = SetMenuDefaultItem(handle, id, 0);
            }
        }
    }
    Ok(())
}

fn computer_choice(id: u32) -> Option<NetworkAction> {
    CLASSIC.get(id.checked_sub(FIRST_HOST)? as usize).copied()
}

/// 在主窗口线程弹出原生设备菜单。仅单选计算机时传入快速访问固定状态。
pub fn network_context_menu(
    items: &[EntryId], owner: isize, position: (i32, i32), extended: bool,
    filter: &ClassicMenuFilter, computer_pinned: Option<bool>,
) -> PortResult<Option<NetworkAction>> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let point = POINT { x: position.0, y: position.1 };
    let computer_pinned = computer_pinned.filter(|_| items.len() == 1);
    let native = match NetworkMenu::query(items, owner, extended) {
        Ok(menu) => menu,
        Err(error) => {
            let Some(pinned) = computer_pinned else { return Err(error) };
            tracing::debug!(%error, "网络设备菜单不可用，保留宿主命令");
            let popup = MenuGuard::new()?;
            add_computer_commands(popup.handle(), pinned, filter, |_| String::new())?;
            return run_menu(popup, None, owner, point).map(computer_choice);
        }
    };
    let handle = native.popup.handle();
    filter_classic_menu(handle, filter, CMD_FIRST, Some(&native.menu));
    if let Some(pinned) = computer_pinned {
        add_computer_commands(handle, pinned, filter, |id| native.verb(id))?;
    }
    // SAFETY: handle 由 native.popup 持有。
    if unsafe { GetMenuItemCount(Some(handle)) } <= 0 {
        return Err(PortError::Unsupported("Shell 没有为该位置返回任何菜单项"));
    }
    let id = run_menu(native.popup, Some(&native.menu), owner, point)?;
    if id >= FIRST_HOST {
        return Ok(computer_choice(id).filter(|_| computer_pinned.is_some()));
    }
    if id >= CMD_FIRST {
        invoke_native(&native.menu, owner, id, point)?;
    }
    Ok(None)
}

pub(crate) fn network_menu_entries(item: &EntryId, owner: isize, one_step: bool) -> PortResult<Vec<ShellEntry>> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    Ok(NetworkMenu::query(std::slice::from_ref(item), owner, false)?.entries(item, one_step))
}

pub(super) fn enabled_entry(entries: &[ShellEntry], id: u32, label: &str) -> bool {
    entries.iter().any(|entry| entry.enabled && match &entry.kind {
        ShellEntryKind::Item => entry.id == id && entry.text == label,
        ShellEntryKind::Submenu(children) => enabled_entry(children, id, label),
        ShellEntryKind::Separator => false,
    })
}

/// 执行精简菜单里的设备命令。扩展可能随选区变化而重排，回放前重新核对菜单。
pub fn invoke_network_entry(
    item: &EntryId, owner: isize, position: (i32, i32), id: u32, label: &str,
) -> PortResult<()> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let native = NetworkMenu::query(std::slice::from_ref(item), owner, false)?;
    if !(CMD_FIRST..=CMD_LAST).contains(&id)
        || !enabled_entry(&ShellEntry::sanitize(native.entries(item, true)), id, label)
    {
        return Err(PortError::Unsupported("菜单项已失效"));
    }
    invoke_native(&native.menu, owner, id, POINT { x: position.0, y: position.1 })
}

fn invoke_native(menu: &IContextMenu, owner: HWND, id: u32, point: POINT) -> PortResult<()> {
    match invoke(menu, owner, (id - CMD_FIRST) as usize, point) {
        Err(PortError::Shell { hr, .. }) if hr == HRESULT::from_win32(ERROR_CANCELLED.0).0 => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::GetMenuDefaultItem;

    #[test]
    fn network_classic_preserves_extension_ids_and_the_shortcut_separator() {
        let popup = MenuGuard::new().expect("创建测试菜单");
        let handle = popup.handle();
        append(handle, "打开(&O)", 1, false, true);
        append(handle, "在新窗口中打开(&E)", 2, false, true);
        append(handle, "固定到快速访问", 3, false, true);
        append(handle, "远程连接", 4, false, true);
        append(handle, "比较(&C)", 5, false, true);
        append(handle, "选择左边文件夹进行比较(&L)", 6, false, true);
        append(handle, "固定到“开始”屏幕(&P)", 7, false, true);
        append_separator(handle);
        append(handle, "创建快捷方式(&S)", 8, false, true);
        add_computer_commands(handle, true, &ClassicMenuFilter::default(), |id| {
            if id == 4 { "remotecomputer".into() } else { String::new() }
        }).expect("组合菜单");
        // SAFETY: 测试仅检查本地 HMENU 的默认项、命令号和分隔线，不弹窗。
        unsafe {
            assert_eq!(GetMenuItemCount(Some(handle)), 9);
            assert_eq!(GetMenuDefaultItem(handle, 0, Default::default()), FIRST_HOST);
            for (pos, action) in CLASSIC.iter().enumerate() {
                assert_eq!(computer_choice(GetMenuItemID(handle, pos as i32)), Some(*action));
                assert_eq!(strip_mnemonics(&menu_string(handle, pos as i32)), action.label(true));
            }
            assert_eq!(GetMenuItemID(handle, 4), 5);
            assert_eq!(GetMenuItemID(handle, 5), 6);
            assert_eq!(GetMenuItemID(handle, 6), 7);
            assert_ne!(GetMenuState(handle, 7, MF_BYPOSITION) & MF_SEPARATOR.0, 0);
            assert_eq!(GetMenuItemID(handle, 8), 8);
        }
        assert_eq!(computer_choice(0), None);
        assert_eq!(computer_choice(8), None);
    }

    #[test]
    fn network_classic_hosts_only_the_computer_actions() {
        use NetworkAction::*;
        assert_eq!(CLASSIC, [Open, NewWindow, TogglePin, RemoteDesktop]);
        assert!(host_command("Windows.OpenNewWindow", ""));
        assert!(host_command("", "打开(&O)"));
        assert!(host_command("pintohome", ""));
        assert!(host_command("", "Connect with Remote Desktop Connection"));
        assert!(!host_command("compare", "和某个文件夹比较(&C)"));
        assert!(!host_command("link", "创建快捷方式(&S)"));
    }

    #[test]
    fn network_compact_only_promotes_published_windows_commands() {
        assert!(compact_command("Windows.PinToStartScreen", ""));
        assert!(compact_command("", "固定到“开始”屏幕(&P)"));
        assert!(compact_command("", "Create &shortcut"));
        assert!(compact_command("link", ""));
        assert!(!compact_command("compare", "选择左边文件夹进行比较(&L)"));
    }

    #[test]
    fn network_replay_rejects_reassigned_ids_and_disabled_submenus() {
        let mut tree = vec![ShellEntry::submenu("工具", vec![
            ShellEntry::item(9, "比较"), ShellEntry::item_with_state(10, "禁用", false),
        ])];
        assert!(enabled_entry(&tree, 9, "比较"));
        assert!(!enabled_entry(&tree, 9, "另一个命令"));
        assert!(!enabled_entry(&tree, 10, "禁用"));
        tree[0].enabled = false;
        assert!(!enabled_entry(&tree, 9, "比较"));
    }
}

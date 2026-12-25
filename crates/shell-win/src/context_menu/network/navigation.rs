//! 导航树里的「网络」节点。它的父级是桌面，命令目标始终是网络根。
use super::*;

/// 两种菜单共用的导航命令，展开与折叠分别记录目标状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkNavAction {
    Expand,
    Collapse,
    NewTab,
    NewWindow,
    MapDrive,
    DisconnectDrive,
    Properties,
}

impl NetworkNavAction {
    /// 网络根的可用动作。Win10 没有标签条。
    pub fn commands(expanded: bool, tabs: bool) -> Vec<Self> {
        let mut commands = vec![if expanded { Self::Collapse } else { Self::Expand }];
        if tabs {
            commands.push(Self::NewTab);
        }
        commands.extend([Self::NewWindow, Self::MapDrive, Self::DisconnectDrive, Self::Properties]);
        commands
    }

    /// 不含经典菜单助记符的命令名称。
    pub fn label(self) -> &'static str {
        tr(match self {
            Self::Expand => "展开",
            Self::Collapse => "折叠",
            Self::NewTab => "在新标签页中打开",
            Self::NewWindow => "在新窗口中打开",
            Self::MapDrive => "映射网络驱动器…",
            Self::DisconnectDrive => "断开网络驱动器的连接…",
            Self::Properties => "属性",
        })
    }

    fn classic_label(self) -> String {
        let key = match self {
            Self::Expand | Self::Collapse => 'X',
            Self::NewTab => 'T',
            Self::NewWindow => 'E',
            Self::MapDrive => 'N',
            Self::DisconnectDrive => 'C',
            Self::Properties => 'R',
        };
        let label = self.label();
        let suffix = if label.ends_with('…') { "..." } else { "" };
        format!("{}(&{key}){suffix}", label.trim_end_matches('…'))
    }
}

fn add_commands(handle: HMENU, commands: &[NetworkNavAction], filter: &ClassicMenuFilter) -> PortResult<()> {
    // 保留系统项原有的命令编号、图标与子菜单。导航动作放到前面，驱动器和属性排在后面。
    let front = commands.iter().take_while(|action| matches!(action,
        NetworkNavAction::Expand | NetworkNavAction::Collapse | NetworkNavAction::NewTab | NetworkNavAction::NewWindow
    )).count();
    for (offset, &action) in commands.iter().enumerate().take(front).rev() {
        if filter.hides_label(action.label()) {
            continue;
        }
        let id = FIRST_HOST + offset as u32;
        let label = wide(&action.classic_label());
        // SAFETY: 菜单由调用者持有，插入时系统复制字符串。
        unsafe {
            InsertMenuW(handle, 0, MF_BYPOSITION | MF_STRING, id as usize, PCWSTR(label.as_ptr()))
                .map_err(com::map_error)?;
            if matches!(action, NetworkNavAction::Expand | NetworkNavAction::Collapse) {
                let _ = SetMenuDefaultItem(handle, id, 0);
            }
        }
    }
    for (offset, &action) in commands.iter().enumerate().skip(front) {
        if !filter.hides_label(action.label()) {
            if action == NetworkNavAction::Properties {
                append_separator(handle);
            }
            append(handle, &action.classic_label(), FIRST_HOST + offset as u32, false, true);
        }
    }
    filter::cleanup_separators(handle);
    Ok(())
}

/// 用主窗口显示网络节点本身的经典菜单。提供程序不可用时仍能展开网络、开窗口和管理映射。
pub fn network_navigation_menu(
    owner: isize, position: (i32, i32), extended: bool, expanded: bool, tabs: bool,
    filter: &ClassicMenuFilter,
) -> PortResult<Option<NetworkNavAction>> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let point = POINT { x: position.0, y: position.1 };
    let commands = NetworkNavAction::commands(expanded, tabs);
    let (popup, provider) = match NetworkMenu::query(&[EntryId::Network], owner, extended) {
        Ok(native) => (native.popup, Some((native.menu, native._target))),
        Err(error) => {
            tracing::debug!(%error, "网络导航扩展不可用，保留宿主命令");
            (MenuGuard::new()?, None)
        }
    };
    let menu = provider.as_ref().map(|(menu, _)| menu);
    filter_classic_menu(popup.handle(), filter, CMD_FIRST, menu);
    add_commands(popup.handle(), &commands, filter)?;
    let id = run_menu(popup, menu, owner, point)?;
    if let Some(index) = id.checked_sub(FIRST_HOST) {
        return Ok(commands.get(index as usize).copied());
    }
    if let Some(menu) = menu.filter(|_| id >= CMD_FIRST) {
        invoke_native(menu, owner, id, point)?;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::menu::MenuSurface;
    use cabin_core::settings::MenuItemId;
    use windows::Win32::UI::WindowsAndMessaging::GetMenuDefaultItem;

    #[test]
    fn network_navigation_keeps_start_and_extensions_and_never_targets_content_files() {
        use NetworkNavAction::*;
        let popup = MenuGuard::new().expect("创建本地菜单");
        let handle = popup.handle();
        for (index, label) in ["打开(&O)", "在新窗口中打开(&E)", "固定到“开始”屏幕(&P)",
            "映射网络驱动器(&N)...", "扩展", "删除(&D)", "Properties"].into_iter().enumerate()
        {
            append(handle, label, CMD_FIRST + index as u32, false, true);
        }
        filter_classic_menu(handle, &ClassicMenuFilter::network_navigation_exclusions(), CMD_FIRST, None);
        let mut settings = cabin_core::Settings::default();
        settings.set_menu_item_hidden(MenuItemId::OpenInNewWindow, true);
        let commands = NetworkNavAction::commands(true, false);
        assert_eq!(commands, [Collapse, NewWindow, MapDrive, DisconnectDrive, Properties]);
        add_commands(handle, &commands, &ClassicMenuFilter::from_settings(&settings, MenuSurface::Item))
            .expect("组合网络菜单");
        // SAFETY: 只读取测试创建的菜单，未弹窗或调用映射命令。
        unsafe {
            assert_eq!(GetMenuItemCount(Some(handle)), 7);
            assert_eq!(GetMenuDefaultItem(handle, 0, Default::default()), FIRST_HOST);
            assert_eq!(GetMenuItemID(handle, 1), CMD_FIRST + 2);
            assert_eq!(GetMenuItemID(handle, 2), CMD_FIRST + 4);
            assert_eq!(GetMenuItemID(handle, 3), FIRST_HOST + 2);
            assert_eq!(GetMenuItemID(handle, 4), FIRST_HOST + 3);
            assert_eq!(GetMenuItemID(handle, 6), FIRST_HOST + 4);
        }
    }
}

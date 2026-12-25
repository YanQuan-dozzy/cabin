use super::*;

/// 记录当前光标的屏幕像素坐标，供稍后弹出的菜单定位。
pub fn cursor_screen_position() -> PortResult<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: point 是本函数的局部变量。
    unsafe { GetCursorPos(&mut point) }.map_err(com::map_error)?;
    Ok((point.x, point.y))
}
/// 在指定的屏幕像素坐标弹出条目右键菜单。`owner` 是主窗口句柄。
///
/// `extended` 记录按住 Shift 右击的手势，菜单稍后弹出时仍会向 Shell 请求扩展命令。
///
/// **必须在 UI 线程上调用**（owner 得属于调用线程、且是前台窗口）。菜单是模态的，
/// 会阻塞到用户选完或取消。返回值把「删除 / 重命名 / 属性」交回调用方自己执行
/// （见 `ContextMenuOutcome` 的注释），其余命令在本函数里 `InvokeCommand` 完返回 `Invoked`。
pub fn context_menu(
    items: &[EntryId],
    owner: isize,
    position: (i32, i32),
    extended: bool,
    filter: &cabin_core::menu::ClassicMenuFilter,
) -> PortResult<ContextMenuOutcome> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    match item_menu_target(items) {
        Ok(mut target) => {
            let menu = create_item_menu(owner, &mut target, &[])?;
            popup_item_menu(&menu, owner, position, items.len(), extended, filter)
        }
        Err(error) if error == DIFFERENT_MENU_PARENTS => mixed::popup(items, owner, position, extended, filter),
        Err(error) => Err(error),
    }
}

/// 枚举条目右键菜单里的系统项（不弹出），供一步模式内联进自绘菜单。
///
/// 多父目录（`DIFFERENT_MENU_PARENTS`）或 Shell 一项都没给出时返回错误，
/// 调用方退回原来的两步（「显示更多选项」）。
pub fn item_menu_entries(
    items: &[EntryId],
    owner: isize,
    extended: bool,
) -> PortResult<Vec<ShellEntry>> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let mut target = item_menu_target(items)?;
    let menu = create_item_menu(owner, &mut target, &[])?;
    collect_entries(&menu, items.len(), extended, CMD_FIRST)
}

/// 枚举文件夹背景菜单里的系统项（不弹出）。
pub fn background_menu_entries(folder: &EntryId, owner: isize) -> PortResult<Vec<ShellEntry>> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    if *folder == EntryId::Network {
        return network_background::entries(owner);
    }
    let (menu, _folder) = background_shell_menu(folder, owner)?;
    collect_entries(&menu, 0, false, SHELL_FIRST)
}

/// 按 id 回放一步模式里的一项（条目菜单）。
///
/// 菜单要重建一次：`InvokeCommand` 必须作用在还活着的 `IContextMenu` 上，
/// 而自绘菜单弹出期间我们不持有 COM 对象。命令号由 `QueryContextMenu` 稳定分配，
/// 同一份选区重建出来的 id 与枚举时一致——但只有用**同一组标志**重新 Query 才成立：
/// `CMF_EXTENDEDVERBS` 会让扩展多插条目，命令号按实际插入顺序连续分配。
pub fn invoke_item_entry(
    items: &[EntryId],
    owner: isize,
    position: (i32, i32),
    id: u32,
    extended: bool,
) -> PortResult<ContextMenuOutcome> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let mut target = item_menu_target(items)?;
    let menu = create_item_menu(owner, &mut target, &[])?;
    let verb = cabin_core::menu::command_index(id, CMD_FIRST)
        .ok_or(PortError::Unsupported("菜单项已失效"))?;
    // 回放侧必须与枚举侧同一个编号空间：用同一组 `query_flags` 重新 Query 一遍，
    // 再核对 id 确实落在这张菜单实际分配的命令范围内。否则 `extended` 一旦启用，
    // 旧偏移会落进另一个处理器的区间，执行成另一条命令。
    let popup = MenuGuard::new()?;
    // SAFETY: popup 由本函数持有，命令号范围由本模块分配。
    let queried = unsafe {
        menu.QueryContextMenu(
            popup.handle(),
            0,
            CMD_FIRST,
            CMD_LAST,
            query_flags(items.len(), extended),
        )
    };
    com::check(queried, "QueryContextMenu(invoke)")?;
    // 与 `query_specialized_menu` 相同：HRESULT 低 16 位是已分配的命令数。
    let consumed = u32::from(queried.0 as u16);
    if verb as u32 >= consumed {
        return Err(PortError::Unsupported("菜单项已失效"));
    }
    let point = POINT { x: position.0, y: position.1 };
    if let Some(outcome) = command_verb(&menu, verb)
        .or_else(|| command_verb_ascii(&menu, verb))
        .and_then(|verb| ContextMenuOutcome::from_verb(&verb))
    {
        return Ok(outcome);
    }
    invoke(&menu, owner, verb, point)?;
    Ok(ContextMenuOutcome::Invoked)
}

/// 按 id 回放一步模式里的一项（背景菜单）。
pub fn invoke_background_entry(
    folder: &EntryId,
    owner: isize,
    position: (i32, i32),
    id: u32,
) -> PortResult<BackgroundMenuChoice> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let (menu, _folder) = background_shell_menu(folder, owner)?;
    let verb = cabin_core::menu::command_index(id, SHELL_FIRST)
        .ok_or(PortError::Unsupported("菜单项已失效"))?;
    let point = POINT { x: position.0, y: position.1 };
    if let Some(ContextMenuOutcome::Properties) =
        command_verb(&menu, verb).and_then(|verb| ContextMenuOutcome::from_verb(&verb))
    {
        return Ok(BackgroundMenuChoice::Properties);
    }
    invoke(&menu, owner, verb, point)?;
    Ok(BackgroundMenuChoice::Shell)
}
/// 从主窗口执行 Windows 自带的「全部提取」菜单命令。
///
/// 和经典菜单的 `InvokeCommand` 一样，必须在 owner 所在线程执行，以便系统向导归属该窗口。
pub fn show_archive_extract_dialog(owner: isize, item: &EntryId) -> PortResult<()> {
    if owner == 0 {
        return Err(PortError::Unsupported("窗口尚未就绪"));
    }
    let owner = HWND(owner as *mut core::ffi::c_void);
    let extraction = archive_extract_command(owner, item)?;
    let mut point = POINT::default();
    // SAFETY: point 是当前栈上的有效输出缓冲，向导不依赖光标位置。
    let _ = unsafe { GetCursorPos(&mut point) };
    match invoke(&extraction.menu, owner, extraction.command, point) {
        Err(PortError::Shell { hr, .. }) if hr == HRESULT::from_win32(ERROR_CANCELLED.0).0 => Ok(()),
        result => result,
    }
}
/// 弹文件夹空白处的背景菜单。**必须在 UI 线程上调用**（理由见模块头注释）。
/// `position` 是触发时的屏幕像素坐标。
///
/// 菜单前半截由我们自己建（原生是视图提供的），后半截来自
/// `IShellFolder::CreateViewObject::<IContextMenu>`——**不能**用
/// `SHCreateDefaultContextMenu` + `cidl = 0`：那条路在外部宿主里返回的是空菜单
/// （实测 0 项，见 `background_menu_lists_standard_items`）。
pub fn background_menu(
    folder: &EntryId,
    owner: isize,
    state: &BackgroundMenuState,
    position: (i32, i32),
    filter: &cabin_core::menu::ClassicMenuFilter,
) -> PortResult<BackgroundMenuChoice> {
    let owner = HWND(owner as *mut core::ffi::c_void);
    let (x, y) = position;
    let point = POINT { x, y };
    let folder_bytes = com::pidl_bytes(folder)?;
    let _folder_buffer = pidl::OwnedPidl::new(&folder_bytes)?;
    let shell_folder: IShellFolder = com::folder_from_pidl(&folder_bytes)?;
    // 背景菜单就是文件夹自己的 `IContextMenu`（含第三方 `Directory\Background\shell` 项）。
    // SAFETY: 标准 COM 调用，owner 是主窗口，扩展拿它当对话框父窗。
    let shell_menu: IContextMenu = unsafe { shell_folder.CreateViewObject(owner) }
        .map_err(com::map_error)?;

    // 同样交给守卫：QueryContextMenu 失败时也要销毁菜单。
    let hmenu = MenuGuard::new()?;
    let handle = hmenu.handle();
    OWN_MENUS.with(|slot| slot.borrow_mut().clear());
    build_own_part(handle, state);
    // SAFETY: handle 有效；自己那部分已经占住前面若干项，Shell 从这里往后插。
    let own_items = unsafe { GetMenuItemCount(Some(handle)) }.max(0) as u32;
    // SAFETY: 标准 QueryContextMenu 调用；handle 有效，Shell 从 `own_items` 往后插。
    let hr = unsafe {
        shell_menu.QueryContextMenu(
            handle,
            own_items,
            SHELL_FIRST,
            CMD_LAST,
            CMF_NORMAL | CMF_EXPLORE,
        )
    };
    com::check(hr, "QueryContextMenu(background)")?;
    let shell_terminal = if state.family.is_win11() && folder.as_path().is_some() {
        let command = shell_terminal_command(handle, &shell_menu, own_items);
        if command.is_none() {
            // SAFETY: 插入位置紧接宿主分隔线，宽字面量在调用时有效，由 Win32 复制。
            unsafe {
                let _ = InsertMenuW(
                    handle,
                    own_items,
                    MF_BYPOSITION | MF_STRING,
                    OWN_OPEN_TERMINAL as usize,
                    windows::core::w!("在终端中打开(&T)"),
                );
            }
        }
        command
    } else {
        None
    };

    // 与经典条目菜单同一入口：Win10 样式下整条走系统菜单，自定义菜单必须能在菜单里找到。
    let has_entries = filter_classic_menu(handle, filter, SHELL_FIRST, Some(&shell_menu));
    if has_entries {
        append_separator(handle);
    }
    append(handle, "自定义菜单…", OWN_CUSTOMIZE_MENU, false, true);
    let command = run_menu(hmenu, Some(&shell_menu), owner, point)?;
    OWN_MENUS.with(|slot| slot.borrow_mut().clear());

    Ok(match command {
        0 => BackgroundMenuChoice::Cancelled,
        OWN_CUSTOMIZE_MENU => BackgroundMenuChoice::CustomizeMenu,
        OWN_REFRESH => BackgroundMenuChoice::Refresh,
        OWN_PASTE => BackgroundMenuChoice::Paste,
        OWN_PASTE_SHORTCUT => BackgroundMenuChoice::PasteShortcut,
        OWN_UNDO => BackgroundMenuChoice::Undo,
        OWN_OPEN_TERMINAL => BackgroundMenuChoice::OpenTerminal,
        // 原生终端扩展可能从 Explorer 的 IFolderView 查工作目录。外部宿主自己提供路径。
        command if shell_terminal == Some(command) => BackgroundMenuChoice::OpenTerminal,
        OWN_SORT_ASC => BackgroundMenuChoice::SortDirection(SortDirection::Ascending),
        OWN_SORT_DESC => BackgroundMenuChoice::SortDirection(SortDirection::Descending),
        OWN_GROUP_NONE => BackgroundMenuChoice::Group(None),
        command if command < SHELL_FIRST => {
            own_choice(command, state.family, state.in_recycle_bin)
        }
        command => {
            let idcmd = (command - SHELL_FIRST) as usize;
            // 「属性」不能交给 Shell：它会开模态属性表，把整条线程挂住。
            if let Some(ContextMenuOutcome::Properties) =
                command_verb(&shell_menu, idcmd).and_then(|verb| ContextMenuOutcome::from_verb(&verb))
            {
                BackgroundMenuChoice::Properties
            } else {
                invoke(&shell_menu, owner, idcmd, point)?;
                BackgroundMenuChoice::Shell
            }
        }
    })
}

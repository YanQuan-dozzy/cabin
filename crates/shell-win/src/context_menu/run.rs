use super::*;

/// 模态显示一张已经建好的菜单，返回命令号（`0` = 取消）。
///
/// 调用方必须在菜单 owner 所在的线程上（UI 线程）。这里只负责：挂菜单消息子类 →
/// 确认前台 → `TrackPopupMenuEx` → 销毁菜单、摘子类。
pub(crate) fn run_menu(hmenu: MenuGuard, menu: Option<&IContextMenu>, owner: HWND, point: POINT) -> PortResult<u32> {
    let handle = hmenu.handle();
    run_menu_at(hmenu, handle, menu, owner, point)
}

pub(crate) fn run_menu_at(hmenu: MenuGuard, handle: HMENU, menu: Option<&IContextMenu>, owner: HWND, point: POINT) -> PortResult<u32> {
    // 菜单弹出期间 `WM_INITMENUPOPUP` / `WM_DRAWITEM` / `WM_MEASUREITEM` 会从窗口过程回来，
    // 那条路径没有上下文参数，只能靠线程局部状态找回对象。
    let active_menu = menu.map(ActiveMenu::install);
    let subclass = menu.map(|_| MenuSubclass::install(owner));

    // owner 是本线程的主窗口；同线程要前台不会给别的线程发同步消息，菜单也能正常按
    // 「点了外面」关闭。跨线程切换前台会触发第三方输入法死锁，见模块头注释。
    // SAFETY: owner 属于调用线程，调用时仍存活。
    unsafe {
        let _ = SetForegroundWindow(owner);
        // 先清掉上一次调用残留的错误码，才能用「返回 0 + 有错误」判断失败。
        SetLastError(ERROR_SUCCESS);
    }

    // SAFETY: handle 有效且由调用方的 `MenuGuard` 持有；`TPM_RETURNCMD` 让返回值就是命令号。
    let command = unsafe {
        TrackPopupMenuEx(
            handle,
            TPM_RETURNCMD.0 | TPM_LEFTALIGN.0 | TPM_TOPALIGN.0 | TPM_RIGHTBUTTON.0,
            point.x,
            point.y,
            owner,
            None,
        )
    }
    .0 as u32;

    // 取消与失败都返回 0，唯一的区分是**紧跟调用之后**的 last error。
    // 必须先取走错误码再销毁菜单 / 摘子类：USER32 成功路径写 last error 只是实现细节，
    // `DestroyMenu` / `RemoveWindowSubclass` 完全可能把它覆盖掉。
    // SAFETY: 单纯的线程局部错误码读取，没有前置条件。
    let error = unsafe { GetLastError() };

    // 菜单已经关掉：先销毁句柄（`MenuGuard::drop`），再摘子类，最后清当前接口。
    // 这个顺序反过来会留下一小段"子类还挂着、接口已经没了"的窗口，期间若有残留的
    // 绘图消息，`forward_menu_message` 只能按未处理返回。
    drop(hmenu);
    drop(subclass);
    drop(active_menu);

    if let Some(failure) = menu_failed(command, error) {
        return Err(failure);
    }
    Ok(command)
}

/// 把 `TrackPopupMenuEx` 的返回值和紧随其后的 last-error 判成结论。
///
/// 返回 0 时既可能是「用户取消」（错误码保持 `ERROR_SUCCESS`），也可能是「菜单没
/// 能进入模态」。返回了命令号就一定是成功，不再看错误码。抽成纯函数便于单测；
/// USER32 是否真的在成功路径写 last error 只能在实机确认。
pub(crate) fn menu_failed(command: u32, error: WIN32_ERROR) -> Option<PortError> {
    if command >= CMD_FIRST || error == ERROR_SUCCESS {
        return None;
    }
    Some(PortError::shell(
        error.0 as i32,
        format!("TrackPopupMenuEx 失败：{error:?}"),
    ))
}

/// 取某一项菜单命令的规范谓词（`GCS_VERBW`，例如 `delete` / `rename` / `open`）。
///
/// 取不到就返回 `None`：第三方扩展可能只给了本地化标题、没有规范谓词，
/// 那种命令照旧交给 `InvokeCommand` 执行。
pub(crate) fn command_verb(menu: &IContextMenu, idcmd: usize) -> Option<String> {
    // 系统常用谓词都很短，64 个 UTF-16 单元足够。
    let mut buffer = [0u16; 64];
    // SAFETY: buffer 是本函数的局部数组；`GCS_VERBW` 让 Shell 按 UTF-16 写入，
    // `cchmax` 是容量（不是字节数）。
    unsafe {
        menu.GetCommandString(
            idcmd,
            GCS_VERBW,
            None,
            PSTR(buffer.as_mut_ptr().cast::<u8>()),
            buffer.len() as u32,
        )
    }
    .ok()?;
    let len = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
    (len > 0).then(|| String::from_utf16_lossy(&buffer[..len]))
}

/// 从菜单提供者刚返回的命令里，执行一个规范谓词匹配且已启用的命令。
///
/// 此处只查询隐藏菜单，不进入 `TrackPopupMenuEx` 的消息循环。调用方负责提供
/// 明确允许的谓词；命令号和本地化标题都不能用来推测某个操作的含义。
pub(crate) fn invoke_known_command(
    menu: &IContextMenu,
    owner: HWND,
    accepts: impl Fn(&str) -> bool,
) -> PortResult<bool> {
    let Some((_popup, offset)) = query_known_command(menu, accepts)? else {
        return Ok(false);
    };
    let invoke = CMINVOKECOMMANDINFO {
        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        hwnd: owner,
        lpVerb: PCSTR(offset as *const u8),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: offset 来自同一菜单刚返回的有效命令号，invoke 在本次调用期间存活。
    unsafe { menu.InvokeCommand(&invoke) }.map_err(com::map_error)?;
    Ok(true)
}

pub(crate) fn query_known_command(
    menu: &IContextMenu,
    accepts: impl Fn(&str) -> bool,
) -> PortResult<Option<(MenuGuard, usize)>> {    let popup = MenuGuard::new()?;
    let handle = popup.handle();
    // SAFETY: 句柄由 popup 持有，命令号范围与菜单提供者约定。
    let result = unsafe {
        menu.QueryContextMenu(handle, 0, CMD_FIRST, CMD_LAST, CMF_NORMAL | CMF_EXPLORE)
    };
    com::check(result, "QueryContextMenu")?;
    let consumed = u32::from(result.0 as u16);
    // SAFETY: 仍在 popup 的生命周期内；最多查询 256 个一级命令。
    let count = unsafe { GetMenuItemCount(Some(handle)) }.min(256);
    for position in 0..count {
        // SAFETY: position 是刚查询的有效菜单项位置。
        let (id, state) = unsafe {
            (GetMenuItemID(handle, position), GetMenuState(handle, position as u32, MF_BYPOSITION))
        };
        if !(CMD_FIRST..=CMD_LAST).contains(&id)
            || id - CMD_FIRST >= consumed
            || state & (MF_DISABLED.0 | MF_GRAYED.0 | MF_SEPARATOR.0 | MF_POPUP.0) != 0
        {
            continue;
        }
        let offset = (id - CMD_FIRST) as usize;
        if !command_verb(menu, offset)
            .or_else(|| command_verb_ascii(menu, offset))
            .is_some_and(|verb| accepts(&verb))
        {
            continue;
        }
        return Ok(Some((popup, offset)));
    }
    Ok(None)
}

/// 功能区「打印」使用 Shell 为整个选区提供的规范命令。只构造隐藏菜单，不在 Shell STA 弹菜单。
pub(crate) fn print_selection(items: &[EntryId], execute: bool) -> PortResult<bool> {
    if items.is_empty() || items.iter().any(|item| item.as_path().is_none()) {
        return Ok(false);
    }
    invoke_selection_verb(items, "print", execute)
}

/// 用 Shell 为整个选区注册的规范谓词执行一条命令。
///
/// 与 [`print_selection`] 同一条路：只建隐藏菜单、按谓词找命令，不进入
/// `TrackPopupMenuEx`。音乐 / 视频工具用它执行文件关联注册的 `play` 与 `enqueue`，
/// 多选时一次把整组交给处理器——逐个 `ShellExecute` 会起多个播放器实例，
/// 也就丢掉了「全部播放」的语义。
pub(crate) fn invoke_selection_verb(
    items: &[EntryId],
    verb: &str,
    execute: bool,
) -> PortResult<bool> {
    if items.is_empty() {
        return Ok(false);
    }
    let target = item_menu_target(items)?;
    let relatives: Vec<_> = target.relatives.iter().map(|item| item.cast_const()).collect();
    let owner = HWND::default();
    // SAFETY: 此处在 Shell STA，PIDL 由 target 持有，且所有子项已核对为同一父目录。
    let menu: IContextMenu = unsafe { target.folder.GetUIObjectOf(owner, &relatives, None) }
        .map_err(com::map_error)?;
    let Some((_popup, command)) =
        query_known_command(&menu, |registered| registered.eq_ignore_ascii_case(verb))?
    else {
        return Ok(false);
    };
    if execute {
        // 照片等处理程序可以把整组选区放进一个系统对话框，按文件挨个启动会丢失该行为。
        match invoke(&menu, owner, command, POINT::default()) {
            Err(PortError::Shell { hr, .. }) if hr == HRESULT::from_win32(ERROR_CANCELLED.0).0 => (),
            result => result?,
        }
    }
    Ok(true)
}

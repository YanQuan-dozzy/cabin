use super::*;

/// 主窗口上的菜单消息子类。和 `caption.rs` 的子类 id 分开，两者可以同时挂。
pub(crate) const MENU_SUBCLASS_ID: usize = 0x0CAB_2E02;

/// 显示期间挂在菜单 owner（主窗口）上的子类过程：把自定义绘制 / 子菜单填充转给当前菜单。
///
/// Shell 扩展靠这三条消息画图标、填子菜单；不转发就会出现「扩展项空白、子菜单是空的」。
unsafe extern "system" fn menu_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _refdata: usize,
) -> LRESULT {
    match msg {
        WM_MEASUREITEM | WM_DRAWITEM => {
            let handled = forward_menu_message(msg, wparam, lparam);
            if handled.0 != 0 {
                return handled;
            }
        }
        // 子菜单的填充不改变「是否已处理」，扩展想填就填，返回值保持 0。
        WM_INITMENUPOPUP => {
            // 自己的子菜单不需要 Shell 填（内容已经建好），别交给扩展。
            if !is_own_menu(wparam.0 as isize) {
                forward_menu_message(msg, wparam, lparam);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: 交回挂子类之前的窗口过程（Reactor）。
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// 把菜单消息转给当前弹着的 `IContextMenu`。返回「扩展是否已处理」（`TRUE` / `FALSE`）。
pub(crate) fn forward_menu_message(msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let handled = ACTIVE_MENU.with(|slot| {
        let slot = slot.borrow();
        let Some(menu) = slot.as_ref() else {
            return false;
        };
        // SAFETY: 当前菜单只在这条 STA 线程上创建与使用；两个接口都是同一对象的 QI，
        // 调用期间 `menu` 的引用由 `slot` 持有。
        unsafe {
            if let Ok(menu3) = menu.cast::<IContextMenu3>() {
                let mut result = LRESULT(0);
                if menu3
                    .HandleMenuMsg2(msg, wparam, lparam, Some(&mut result))
                    .is_ok()
                {
                    // 测量只有扩展真的填了尺寸才算处理（`S_FALSE` 时 result 仍是 0，
                    // 交回系统按默认尺寸）；绘制则是扩展认了这条消息就由它负责。
                    return msg != WM_MEASUREITEM || result.0 != 0;
                }
            }
            if let Ok(menu2) = menu.cast::<IContextMenu2>() {
                // `HandleMenuMsg` 拿不到结果值，测量一律交回系统，绘制按返回值判断。
                return msg != WM_MEASUREITEM && menu2.HandleMenuMsg(msg, wparam, lparam).is_ok();
            }
        }
        false
    });
    LRESULT(i32::from(handled) as isize)
}

// 菜单弹出期间「当前这一份 `IContextMenu`」。
//
// 菜单消息是从窗口过程回来的，那条路径上没有上下文参数，只能靠线程局部状态找回对象。
// 只用一条 STA 线程、一次只弹一个菜单，所以不需要加锁。
thread_local! {
    static ACTIVE_MENU: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

/// 退出作用域时清掉 `ACTIVE_MENU`，避免窗口过程拿着一个已经释放的接口。
pub(crate) struct ActiveMenu;

impl ActiveMenu {
    pub(crate) fn install(menu: &IContextMenu) -> Self {
        ACTIVE_MENU.with(|slot| *slot.borrow_mut() = Some(menu.clone()));
        Self
    }
}

impl Drop for ActiveMenu {
    fn drop(&mut self) {
        ACTIVE_MENU.with(|slot| *slot.borrow_mut() = None);
    }
}

/// 菜单显示期间挂在 owner 窗口上的子类，退出作用域时摘掉。
///
/// 挂失败只影响扩展的自绘 / 动态子菜单（系统按默认方式画），菜单本身照常可用，
/// 所以记一条日志就够了，不要把整张菜单判成失败。
pub(crate) struct MenuSubclass(HWND);

impl MenuSubclass {
    pub(crate) fn install(owner: HWND) -> Self {
        // SAFETY: owner 属于本线程；子类 id 与 `caption.rs` 的不冲突。
        unsafe {
            if !SetWindowSubclass(owner, Some(menu_proc), MENU_SUBCLASS_ID, 0).as_bool() {
                tracing::debug!("挂菜单消息子类失败，扩展项可能画不出来");
            }
        }
        Self(owner)
    }
}

impl Drop for MenuSubclass {
    fn drop(&mut self) {
        // SAFETY: 与 `install` 的参数完全一致。
        unsafe {
            let _ = RemoveWindowSubclass(self.0, Some(menu_proc), MENU_SUBCLASS_ID);
        }
    }
}

/// 菜单项命令号的起点。`QueryContextMenu` 从这里开始编号，`InvokeCommand` 要减回去。
pub(crate) const CMD_FIRST: u32 = 1;
/// 命令号上限。传给 `QueryContextMenu`，Shell 会按这个范围编号。
pub(crate) const CMD_LAST: u32 = 0x7FFF;
/// 经典菜单末尾的宿主命令（「自定义菜单…」）。刻意放在 Shell 编号范围之外，
/// 这样 `TrackPopupMenuEx` 返回后能直接认出来，不会与 Shell 扩展撞号。
pub(crate) const OWN_CUSTOMIZE_MENU: u32 = 0x8000;

/// 条目菜单的 `QueryContextMenu` 标志位。
///
/// `CMF_CANRENAME` 是「重命名」项出现的前提：不传这个标志，默认菜单只给
/// 打开 / 剪切 / 复制 / 删除 / 属性，重命名一项根本不会生成（它是给能就地改名的
/// 视图用的命令）。自己是否接受改名由 Shell 按 `SFGAO_CANRENAME` 决定，
/// 比如驱动器、特殊目录不会出现该项。
///
/// 只在单选时给出：多选时 Shell 仍会补出这一项，但宿主的就地改名一次只改焦点项，
/// 和原生（多选不提供重命名）不一致。
pub(crate) fn query_flags(item_count: usize, extended: bool) -> u32 {
    let mut flags = CMF_NORMAL | CMF_EXPLORE;
    if item_count == 1 {
        flags |= CMF_CANRENAME;
    }
    if extended {
        flags |= CMF_EXTENDEDVERBS;
    }
    flags
}

/// `CreatePopupMenu` 的 RAII。
///
/// 菜单建出来之后，`QueryContextMenu` / `GetCursorPos` 这些调用**都可能失败**，而失败
/// 路径上随手 `?` 就会漏掉销毁。USER 对象有进程配额，漏到上限的表现是"菜单彻底弹不出来"，
/// 而且不会有任何错误码——比一次明显的失败难查得多。
pub(crate) struct MenuGuard(Option<HMENU>);

impl MenuGuard {
    pub(crate) fn new() -> PortResult<Self> {
        // SAFETY: 建出来的句柄由本类型的 `Drop` 配对销毁。
        let menu = unsafe { CreatePopupMenu() }.map_err(com::map_error)?;
        Ok(Self(Some(menu)))
    }

    /// 显示之前的句柄。交给 `run_menu` 之后不该再叫这个。
    ///
    /// 不变式被破坏时返回空句柄而不是 panic：Win32 会拿它报错，比让窗口消失好。
    pub(crate) fn handle(&self) -> HMENU {
        self.0.unwrap_or_default()
    }
}

impl Drop for MenuGuard {
    fn drop(&mut self) {
        if let Some(menu) = self.0.take() {
            // SAFETY: 句柄来自 `CreatePopupMenu`，只在这里销毁一次（子菜单随父菜单销毁）。
            unsafe {
                let _ = DestroyMenu(menu);
            }
        }
    }
}


pub(crate) struct ItemMenuTarget {
    pub(crate) folder: IShellFolder,
    pub(crate) folder_pidl: pidl::OwnedPidl,
    // `apidl` 指向这里的相对 PIDL，缓冲区必须活到 `InvokeCommand` 结束。
    pub(crate) _items: Vec<pidl::OwnedPidl>,
    pub(crate) relatives: Vec<*mut ITEMIDLIST>,
}

pub(crate) fn parent_pidl(prefix: &[u8]) -> PortResult<pidl::OwnedPidl> {
    let mut bytes = Vec::with_capacity(prefix.len() + 2);
    bytes.extend_from_slice(prefix);
    bytes.extend_from_slice(&[0, 0]);
    pidl::OwnedPidl::new(&bytes)
}

pub(crate) fn is_same_menu_parent(expected: &[u8], actual: &[u8]) -> PortResult<bool> {
    if expected == actual {
        return Ok(true);
    }
    let expected = parent_pidl(expected)?;
    let actual = parent_pidl(actual)?;
    // SAFETY: 当前线程是已初始化的 UI STA；两个绝对 PIDL 相对于桌面，且都在调用期间存活。
    let result = unsafe {
        let desktop = SHGetDesktopFolder().map_err(com::map_error)?;
        desktop.CompareIDs(
            LPARAM(SHCIDS_CANONICALONLY as isize),
            expected.as_ptr(),
            actual.as_ptr(),
        )
    };
    com::check(result, "CompareIDs")?;
    // CompareIDs 在成功的 HRESULT 中用低 16 位表示排序结果，0 才是同一项。
    Ok(result.0 as u16 == 0)
}

pub(crate) fn item_menu_target(items: &[EntryId]) -> PortResult<ItemMenuTarget> {
    let mut common_parent: Option<(Vec<u8>, IShellFolder)> = None;
    let mut buffers = Vec::with_capacity(items.len());
    let mut relatives = Vec::with_capacity(items.len());
    for item in items {
        let bytes = com::pidl_bytes(item)?;
        let buffer = pidl::OwnedPidl::new(&bytes)?;
        let mut last: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: buffer 在本函数作用域内存活；`last` 指向 buffer 内部，生命周期跟随它。
        let folder = unsafe {
            SHBindToParent::<IShellFolder>(buffer.as_ptr(), Some(&mut last)).map_err(|error| {
                PortError::shell(error.code().0, format!("SHBindToParent: {error}"))
            })?
        };
        let Some(last_offset) = last.addr().checked_sub(buffer.as_ptr().addr()) else {
            return Err(PortError::NotFound);
        };
        if last_offset >= bytes.len().saturating_sub(2) {
            // 桌面根没有作为「父文件夹中的选中项」的相对 PIDL。
            return Err(PortError::NotFound);
        }
        // Shell 按父 PIDL 解释每个子项。搜索结果的真实父目录可能与标签位置不同，
        // 混用不同父目录的子 PIDL 会把命令作用到同名的其他文件上。Shell 可能在同一
        // 目录的 PIDL 中写入不同元数据，字节不同时要比较命名空间身份。
        let parent_prefix = &bytes[..last_offset];
        match &common_parent {
            Some((expected, _)) => {
                if !is_same_menu_parent(expected, parent_prefix)? {
                    return Err(DIFFERENT_MENU_PARENTS);
                }
            }
            None => common_parent = Some((parent_prefix.to_vec(), folder)),
        }
        relatives.push(last);
        buffers.push(buffer);
    }
    let (folder_prefix, folder) = common_parent.ok_or(PortError::NotFound)?;
    Ok(ItemMenuTarget {
        folder,
        folder_pidl: parent_pidl(&folder_prefix)?,
        _items: buffers,
        relatives,
    })
}

pub(crate) const DIFFERENT_MENU_PARENTS: PortError = PortError::Unsupported("经典菜单需要选中同一文件夹中的项目");

/// 从真实父目录或桌面命名空间构造完整的 Shell 选区数据。
///
/// 剪贴板调用方必须在 Shell STA 上获取和使用该接口。
pub(crate) fn selection_data_object(items: &[EntryId], owner: HWND) -> PortResult<IDataObject> {
    match item_menu_target(items) {
        Ok(target) => {
            let items: Vec<_> = target.relatives.iter().map(|id| id.cast_const()).collect();
            // SAFETY: 所有相对 PIDL 都属于同一个父目录，且缓冲区在调用期间有效。
            unsafe { target.folder.GetUIObjectOf(owner, &items, None) }.map_err(com::map_error)
        }
        Err(error) if error == DIFFERENT_MENU_PARENTS => mixed::selection_data_object(items, owner),
        Err(error) => Err(error),
    }
}

/// 从同一父文件夹的相对 PIDL 构造完整选区，交给要求 ShellItemArray 的系统命令。
pub(crate) fn item_selection_array(items: &[EntryId]) -> PortResult<IShellItemArray> {
    let target = item_menu_target(items)?;
    let relatives: Vec<_> = target.relatives.iter().map(|pidl| pidl.cast_const()).collect();
    // SAFETY: 所有相对 PIDL 都属于 target.folder，且父子 PIDL 缓冲区在调用期间有效。
    unsafe {
        SHCreateShellItemArray(
            Some(target.folder_pidl.as_ptr()),
            &target.folder,
            Some(&relatives),
        )
    }
    .map_err(com::map_error)
}

/// 文件夹自己的 `IContextMenu`。返回的 PIDL 缓冲要活到菜单用完。
pub(crate) fn background_shell_menu(
    folder: &EntryId,
    owner: HWND,
) -> PortResult<(IContextMenu, pidl::OwnedPidl)> {
    let folder_bytes = com::pidl_bytes(folder)?;
    let buffer = pidl::OwnedPidl::new(&folder_bytes)?;
    let shell_folder: IShellFolder = com::folder_from_pidl(&folder_bytes)?;
    // SAFETY: 标准 COM 调用，owner 是主窗口，扩展拿它当对话框父窗。
    let menu: IContextMenu = unsafe { shell_folder.CreateViewObject(owner) }.map_err(com::map_error)?;
    Ok((menu, buffer))
}

/// 建菜单、`QueryContextMenu`、再走一遍读成快照。
pub(crate) fn collect_entries(
    menu: &IContextMenu,
    item_count: usize,
    extended: bool,
    first: u32,
) -> PortResult<Vec<ShellEntry>> {
    let hmenu = MenuGuard::new()?;
    let handle = hmenu.handle();
    // SAFETY: handle 由 guard 持有，命令号范围由本模块分配。
    let hr = unsafe {
        menu.QueryContextMenu(handle, 0, first, CMD_LAST, query_flags(item_count, extended))
    };
    com::check(hr, "QueryContextMenu(entries)")?;
    // SAFETY: handle 与它的子菜单在 guard 存活期间有效。
    Ok(unsafe { walk_menu(handle, menu, first) })
}

/// 递归走一遍菜单：文案优先取菜单自带字符串，owner-draw 项退回 `GetCommandString`。
///
/// 取不到文案的项照样返回（空字符串），由 `ShellEntry::sanitize` 统一丢掉——
/// 判断「该不该画」集中在一处，UI 侧不用重复这套规则。
pub(crate) unsafe fn walk_menu(handle: HMENU, menu: &IContextMenu, first: u32) -> Vec<ShellEntry> {
    // SAFETY: handle 由调用方的 `MenuGuard` 持有，子菜单在 guard 存活期间有效。
    let count = unsafe { GetMenuItemCount(Some(handle)) }.max(0);
    let mut entries = Vec::with_capacity(count as usize);
    for index in 0..count {
        // SAFETY: index 来自上面的项数，handle 有效。
        let state = unsafe { GetMenuState(handle, index as u32, MF_BYPOSITION) };
        if state & MF_SEPARATOR.0 != 0 {
            entries.push(ShellEntry::separator());
            continue;
        }
        let enabled = state & (MF_DISABLED.0 | MF_GRAYED.0) == 0;
        let mut text = menu_string(handle, index);
        // SAFETY: index 来自上面的项数，handle 有效；只读菜单位图，立刻拷出像素。
        let icon = unsafe { menu_item_bitmap(handle, index) };
        // SAFETY: 同上，子菜单归 handle 所有。
        let submenu = unsafe { GetSubMenu(handle, index) };
        if !submenu.is_invalid() {
            // SAFETY: 子菜单同样活到 guard 释放。
            let children = unsafe { walk_menu(submenu, menu, first) };
            entries.push(ShellEntry {
                enabled,
                icon,
                ..ShellEntry::submenu(text, children)
            });
            continue;
        }
        // SAFETY: 非子菜单项的命令号，按位置取。
        let id = unsafe { GetMenuItemID(handle, index) };
        if text.trim().is_empty() {
            let verb = id.wrapping_sub(first) as usize;
            if let Some(command) = command_verb(menu, verb).or_else(|| command_verb_ascii(menu, verb)) {
                text = command;
            }
        }
        let mut entry = ShellEntry::item_with_state(id, text, enabled);
        entry.icon = icon;
        entries.push(entry);
    }
    entries
}

/// 取扩展挂在菜单项上的位图（`MIIM_BITMAP`，或旧接口 `SetMenuItemBitmaps` 的勾选位图）。
///
/// owner-draw 扩展在 `WM_DRAWITEM` 里现画，HMENU 上没有位图可读——那类仍留空。
/// `HBMMENU_*` 这类负句柄是 Shell 的图标哨兵，不是可读的 HBITMAP，要跳过。
pub(crate) unsafe fn menu_item_bitmap(handle: HMENU, index: i32) -> Option<IconBitmap> {
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP | MIIM_CHECKMARKS,
        ..Default::default()
    };
    // SAFETY: cbSize 已填；handle 与 index 来自 `walk_menu` 当前菜单，查询只读句柄。
    unsafe { GetMenuItemInfoW(handle, index as u32, true, &mut info) }.ok()?;
    let bitmap = [info.hbmpItem, info.hbmpUnchecked, info.hbmpChecked]
        .into_iter()
        .find(|bitmap| !bitmap.is_invalid() && (bitmap.0 as isize) > 0xFFFF)?;
    // SAFETY: 位图属于仍存活的菜单（或扩展在其生命周期内有效）；这里只读像素。
    crate::icon::bitmap_from_hbitmap(bitmap).ok()
}

/// 取菜单项自带的字符串。owner-draw 项通常为空，由调用方退回 `GetCommandString`。
pub(crate) fn menu_string(handle: HMENU, index: i32) -> String {
    let mut buffer = [0u16; 512];
    // SAFETY: buffer 是本函数的局部数组，长度按元素计。
    let len = unsafe { GetMenuStringW(handle, index as u32, Some(&mut buffer), MF_BYPOSITION) };
    if len <= 0 {
        return String::new();
    }
    let len = (len as usize).min(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

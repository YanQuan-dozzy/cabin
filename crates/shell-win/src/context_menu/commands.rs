use super::*;


pub(crate) fn create_item_menu(
    owner: HWND,
    target: &mut ItemMenuTarget,
    class_keys: &[HKEY],
) -> PortResult<IContextMenu> {
    let menu_request = DEFCONTEXTMENU {
        hwnd: owner,
        pcmcb: ManuallyDrop::new(None),
        pidlFolder: target.folder_pidl.as_ptr() as *mut ITEMIDLIST,
        // C 结构不会释放该接口，创建菜单后由 Rust 取回所有权。
        psf: ManuallyDrop::new(Some(target.folder.clone())),
        cidl: target.relatives.len() as u32,
        apidl: target.relatives.as_mut_ptr(),
        punkAssociationInfo: ManuallyDrop::new(None),
        cKeys: class_keys.len() as u32,
        aKeys: if class_keys.is_empty() {
            std::ptr::null()
        } else {
            class_keys.as_ptr()
        },
    };

    // SAFETY: target 与注册表键由调用方持有，指针在菜单使用期间有效。
    let menu = unsafe { SHCreateDefaultContextMenu::<IContextMenu>(&menu_request) };
    let _folder = ManuallyDrop::into_inner(menu_request.psf);
    menu.map_err(com::map_error)
}

/// 在 Shell STA 上查询后的 CommandStore 命令，执行期间保留菜单和 PIDL。
pub(crate) struct CommandStoreMenu<'a> {
    pub(crate) menu: IContextMenu,
    pub(crate) _popup: MenuGuard,
    pub(crate) _target: ItemMenuTarget,
    pub(crate) _key: &'a HKEY,
    pub(crate) command: usize,
}

impl CommandStoreMenu<'_> {
    pub(crate) fn invoke(&self, owner: HWND) -> PortResult<()> {
        invoke(&self.menu, owner, self.command, POINT::default())
    }
}

/// 不显示菜单，只接受 CommandStore 中已启用的指定命令。
pub(crate) fn query_command_store<'a>(
    items: &[EntryId],
    key: &'a HKEY,
    names: &[&str],
    operation: &str,
) -> PortResult<Option<CommandStoreMenu<'a>>> {
    let mut target = item_menu_target(items)?;
    let menu = create_item_menu(HWND::default(), &mut target, std::slice::from_ref(key))?;
    let (popup, consumed) = query_specialized_menu(&menu, operation)?;
    let command = enabled_menu_commands(popup.handle(), consumed)
        .find(|command| {
            command_verb(&menu, *command)
                .or_else(|| command_verb_ascii(&menu, *command))
                .is_some_and(|registered| names.iter().any(|name| registered.eq_ignore_ascii_case(name)))
        });
    Ok(command.map(|command| CommandStoreMenu {
        menu,
        _popup: popup,
        _target: target,
        _key: key,
        command,
    }))
}

/// 显示父文件夹为选中项提供的系统菜单，并把需要宿主管理的命令交回调用者。
///
/// 必须在 owner 所在的 UI 线程调用；Home 收藏也走同一条菜单消息转发路径。
pub(crate) fn popup_item_menu(
    menu: &IContextMenu,
    owner: HWND,
    position: (i32, i32),
    item_count: usize,
    extended: bool,
    filter: &cabin_core::menu::ClassicMenuFilter,
) -> PortResult<ContextMenuOutcome> {
    // 建出来就交给守卫：下面任何一步失败都不会漏掉这张菜单。
    let hmenu = MenuGuard::new()?;
    let handle = hmenu.handle();

    let flags = query_flags(item_count, extended);
    // SAFETY: handle 由当前线程创建并由 hmenu 持有，命令号范围由本模块分配。
    let hr = unsafe { menu.QueryContextMenu(handle, 0, CMD_FIRST, CMD_LAST, flags) };
    com::check(hr, "QueryContextMenu")?;

    // SAFETY: handle 是本函数刚建的菜单句柄。
    let item_count = unsafe { GetMenuItemCount(Some(handle)) };
    if item_count <= 0 {
        // Shell 一项都没给出（扩展全部加载失败 / 位置不支持）：弹一个空菜单等于什么都没发生，
        // 还不如把原因报回去，让状态栏给出可见提示。
        return Err(PortError::Unsupported("Shell 没有为该位置返回任何菜单项"));
    }
    // 自定义菜单里隐藏的内置项 / 第三方扩展同样作用在经典菜单上。
    let has_entries = filter_classic_menu(handle, filter, CMD_FIRST, Some(menu));

    // Win10 样式（以及 Win11 的「显示更多选项」）弹的是这张经典菜单；
    // 入口必须留在菜单自身，否则选了 Win10 样式后再也找不到切回 Win11 的地方。
    if has_entries {
        append_separator(handle);
    }
    append(handle, "自定义菜单…", OWN_CUSTOMIZE_MENU, false, true);

    // `InvokeCommand` 的 `ptInvoke` 与弹出菜单使用同一个位置。
    let (x, y) = position;
    let point = POINT { x, y };

    let command = run_menu(hmenu, Some(menu), owner, point)?;

    if command == OWN_CUSTOMIZE_MENU {
        return Ok(ContextMenuOutcome::CustomizeMenu);
    }
    if command < CMD_FIRST {
        return Ok(ContextMenuOutcome::Cancelled);
    }

    // 菜单项是 ANSI 命令号（MAKEINTRESOURCEA）：`lpVerb` 的低位就是编号。
    let verb = (command - CMD_FIRST) as usize;

    // 「删除 / 重命名 / 属性」不能交给 Shell：`SHCreateDefaultContextMenu` 要靠宿主实现
    // `IFolderView` 才落得下去，我们不是 Shell 视图。重命名会静默失败；删除与属性会在
    // 这条 STA 线程上开模态框，而它从不泵消息，对话框一弹整条 Shell 线程就卡住——
    // 表现正是「右键菜单点删除/重命名没反应，界面还卡」。
    // 这里只取语义，交给 UI 层用我们自己的实现（回收站删除 / 就地重命名 / 属性表）。
    if let Some(outcome) = command_verb(menu, verb)
        .or_else(|| command_verb_ascii(menu, verb))
        .and_then(|verb| ContextMenuOutcome::from_verb(&verb))
    {
        return Ok(outcome);
    }
    invoke(menu, owner, verb, point)?;
    Ok(ContextMenuOutcome::Invoked)
}

pub(crate) const NO_ARCHIVE_EXTRACT: PortError = PortError::Unsupported("系统提取命令不可用");
pub(crate) const ZIP_FOLDER_MENU: GUID = GUID::from_u128(0xb8cdcb65_b1bf_4b42_9428_1dfdb7ee92af);
// Windows 11 zipfldr.dll 的 Compressed Archive Folder Context Menu。
pub(crate) const ARCHIVE_FOLDER_MENU: GUID = GUID::from_u128(0xee07cef5_3441_4cfb_870a_4002c724783a);
pub(crate) const ARCHIVE_FOLDER_MENU_REG: &str = "{EE07CEF5-3441-4CFB-870A-4002C724783A}";

/// 查询是否能调用系统提取向导。只构造隐藏菜单，不弹窗、不读取本地化菜单名。
pub(crate) fn can_extract_archive(item: &EntryId) -> PortResult<bool> {
    match archive_extract_command(HWND::default(), item) {
        Ok(_) => Ok(true),
        Err(PortError::Unsupported(_) | PortError::NotFound) => Ok(false),
        Err(PortError::Shell { hr, .. }) if hr == REGDB_E_CLASSNOTREG.0 => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) struct ArchiveExtractMenu {
    pub(crate) menu: IContextMenu,
    pub(crate) _popup: MenuGuard,
    pub(crate) _target: ItemMenuTarget,
    pub(crate) command: usize,
}

pub(crate) fn archive_extract_command(owner: HWND, item: &EntryId) -> PortResult<ArchiveExtractMenu> {
    let path = item.as_path()
        .filter(|path| is_archive_path(path))
        .ok_or(PortError::Unsupported("请选择一个文件系统中的压缩文件"))?;
    let class = archive_extract_class(path).ok_or(NO_ARCHIVE_EXTRACT)?;
    if crate::preview_handler::is_blocked_handler(class) {
        return Err(NO_ARCHIVE_EXTRACT);
    }
    let target = item_menu_target(std::slice::from_ref(item))?;
    let relatives = [target.relatives[0].cast_const()];
    let required = SFGAO_FILESYSTEM.0 | SFGAO_STREAM.0;
    let mut attributes = required | SFGAO_VALIDATE.0;
    // SAFETY: 目标对象和父子 PIDL 在调用期间存活。本线程与原生菜单的 owner 相同。
    unsafe { target.folder.GetAttributesOf(&relatives, &mut attributes) }.map_err(com::map_error)?;
    if attributes & required != required {
        return Err(PortError::Unsupported("请选择一个文件系统中的压缩文件"));
    }

    // 两个系统专用处理器只负责提取。仅在返回一个可执行命令时调用，避开通用菜单和第三方同名项。
    let menu = specialized_item_menu(owner, &target, &relatives, class)?;
    let (popup, consumed) = query_specialized_menu(&menu, "查询系统提取命令")?;
    let mut commands = enabled_menu_commands(popup.handle(), consumed);
    match (commands.next(), commands.next()) {
        (Some(command), None) => Ok(ArchiveExtractMenu { menu, _popup: popup, _target: target, command }),
        _ => Err(NO_ARCHIVE_EXTRACT),
    }
}

pub(crate) fn archive_extract_class(path: &std::path::Path) -> Option<&'static GUID> {
    // 扩展名统一小写只是规范化写法：注册表键名本身大小写不敏感，这一句不改变查到的
    // 结果；保留它是为了让拼出来的子键与系统登记的写法一致，日志里也好对照。
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext == "zip" {
        // Win10 通过 CompressedFolder 注册此菜单，Win11 还可能将它列在 .zip 的系统关联下。
        return Some(&ZIP_FOLDER_MENU);
    }

    // 用真实的 Windows 关联确认此机器与此扩展名都支持新处理器。不依赖当前默认压缩工具。
    let branch = HSTRING::from(format!(
        r"SystemFileAssociations\.{ext}\shellex\ContextMenuHandlers\{ARCHIVE_FOLDER_MENU_REG}"
    ));
    let mut handler = HKEY::default();
    // SAFETY: branch 以 NUL 结尾，成功后关闭只读注册表句柄。
    let status = unsafe {
        RegOpenKeyExW(HKEY_CLASSES_ROOT, PCWSTR(branch.as_ptr()), None, KEY_READ, &mut handler)
    };
    if status != ERROR_SUCCESS {
        // 记下实际查的扩展名与返回码：本机确实没有这个处理器时，这是唯一的线索。
        // 键名大小写不敏感，不会再因为扩展名写法不同而换分支。
        tracing::debug!(
            extension = %ext,
            handler = ARCHIVE_FOLDER_MENU_REG,
            status = status.0,
            "系统提取处理器未注册，此扩展名退回通用「全部提取」"
        );
        return None;
    }
    // SAFETY: handler 由上面成功打开的注册表键得到，这里配对关闭。
    let _ = unsafe { RegCloseKey(handler) };
    zipfldr_server_registered(w!(r"CLSID\{EE07CEF5-3441-4CFB-870A-4002C724783A}\InprocServer32"))
        .then_some(&ARCHIVE_FOLDER_MENU)
}

/// 检查合并注册里最终解析的 COM DLL 是否为系统压缩处理器。
pub(crate) fn zipfldr_server_registered(key: PCWSTR) -> bool {
    let mut server = [0u16; 512];
    let mut length = std::mem::size_of_val(&server) as u32;
    let mut system_directory = [0u16; 512];
    // SAFETY: 查询有效系统键。两个输出缓冲区在各自调用期间有效。
    let directory_length = unsafe {
        if RegGetValueW(
            HKEY_CLASSES_ROOT,
            key,
            PCWSTR::null(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(server.as_mut_ptr().cast()),
            Some(&mut length),
        ) != ERROR_SUCCESS {
            return false;
        }
        GetSystemDirectoryW(Some(&mut system_directory)) as usize
    };
    if directory_length == 0 || directory_length >= system_directory.len() {
        return false;
    }
    let directory = String::from_utf16_lossy(&system_directory[..directory_length]);
    let length = server.iter().position(|&unit| unit == 0).unwrap_or(server.len());
    let server = String::from_utf16_lossy(&server[..length]);
    server.eq_ignore_ascii_case(&format!(r"{directory}\zipfldr.dll"))
}

pub(crate) fn specialized_item_menu(
    owner: HWND,
    target: &ItemMenuTarget,
    relatives: &[*const ITEMIDLIST],
    class: &GUID,
) -> PortResult<IContextMenu> {
    // SAFETY: data 由父目录为这些项生成，初始化后由处理器持有；PIDL 在初始化期间有效。
    unsafe {
        let data = target
            .folder
            .GetUIObjectOf::<IDataObject>(owner, relatives, None)
            .map_err(com::map_error)?;
        let menu: IContextMenu = CoCreateInstance(class, None, CLSCTX_INPROC_SERVER)
            .map_err(com::map_error)?;
        menu.cast::<IShellExtInit>()
            .and_then(|handler| handler.Initialize(Some(target.folder_pidl.as_ptr()), &data, None))
            .map_err(com::map_error)?;
        Ok(menu)
    }
}

pub(crate) fn query_specialized_menu(menu: &IContextMenu, operation: &str) -> PortResult<(MenuGuard, u32)> {
    let popup = MenuGuard::new()?;
    // SAFETY: 句柄由 popup 持有，未显示窗口；仅查询指定系统处理器占用的命令范围。
    let result = unsafe { menu.QueryContextMenu(popup.handle(), 0, CMD_FIRST, CMD_LAST, CMF_NORMAL) };
    com::check(result, operation)?;
    Ok((popup, u32::from(result.0 as u16)))
}

pub(crate) fn enabled_menu_commands(handle: HMENU, consumed: u32) -> impl Iterator<Item = usize> {
    // SAFETY: handle 仍由 popup 持有。分隔线和无法调用的条目不计入候选命令。
    let count = unsafe { GetMenuItemCount(Some(handle)) };
    (0..count).filter_map(move |position| {
        // SAFETY: position 是刚查询的有效菜单项位置。
        let (id, state) = unsafe {
            (GetMenuItemID(handle, position), GetMenuState(handle, position as u32, MF_BYPOSITION))
        };
        ((CMD_FIRST..=CMD_LAST).contains(&id)
            && id - CMD_FIRST < consumed
            && state & (MF_DISABLED.0 | MF_GRAYED.0 | MF_SEPARATOR.0) == 0)
            .then(|| (id - CMD_FIRST) as usize)
    })
}

/// 图片工具只加载 Windows 自带的 ShellImagePreview 处理器，避免枚举第三方菜单扩展。
pub(crate) struct PictureMenu {
    pub(crate) menu: IContextMenu,
    pub(crate) _popup: MenuGuard,
    pub(crate) _target: ItemMenuTarget,
    pub(crate) left: Option<usize>,
    pub(crate) right: Option<usize>,
}

impl PictureMenu {
    pub(crate) fn query(item: &EntryId) -> PortResult<Self> {
        const SHELL_IMAGE_PREVIEW: GUID = GUID::from_u128(0xffe2a43c_56b9_4bf5_9a79_cc6d4285608a);
        let target = item_menu_target(std::slice::from_ref(item))?;
        let relatives = [target.relatives[0].cast_const()];
        // 功能区直接执行命令，不显示经典菜单，因此留在 Shell STA 且无需 UI owner。
        let menu = specialized_item_menu(HWND::default(), &target, &relatives, &SHELL_IMAGE_PREVIEW)?;
        let (popup, consumed) = query_specialized_menu(&menu, "查询系统图片旋转命令")?;
        let mut left = None;
        let mut right = None;
        for command in enabled_menu_commands(popup.handle(), consumed) {
            match command_verb(&menu, command)
                .or_else(|| command_verb_ascii(&menu, command))
                .as_deref()
            {
                Some(verb) if verb.eq_ignore_ascii_case("rotate270") => left = Some(command),
                Some(verb) if verb.eq_ignore_ascii_case("rotate90") => right = Some(command),
                _ => {}
            }
        }
        Ok(Self { menu, _popup: popup, _target: target, left, right })
    }

    pub(crate) fn invoke(&self, command: usize) -> PortResult<()> {
        invoke(&self.menu, HWND::default(), command, POINT::default())
    }
}

pub(crate) fn command_verb_ascii(menu: &IContextMenu, command: usize) -> Option<String> {
    let mut buffer = [0u8; 64];
    // SAFETY: 受支持的规范谓词是 ASCII，ANSI 缓冲区的容量按字节传递。
    unsafe {
        menu.GetCommandString(
            command,
            GCS_VERBA,
            None,
            PSTR(buffer.as_mut_ptr()),
            buffer.len() as u32,
        )
    }
    .ok()?;
    let len = buffer.iter().position(|unit| *unit == 0)?;
    (len > 0 && buffer[..len].is_ascii()).then(|| String::from_utf8_lossy(&buffer[..len]).into_owned())
}

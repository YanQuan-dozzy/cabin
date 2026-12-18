//! 跨目录搜索结果的经典菜单。桌面命名空间接收完整 PIDL，宿主提供通用批量命令。

use cabin_core::clipboard::ClipMode;
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::SystemServices::{
    SFGAO_CANCOPY, SFGAO_CANDELETE, SFGAO_CANMOVE, SFGAO_FLAGS, SFGAO_HASPROPSHEET,
};
use windows::Win32::UI::Shell::{
    CFSTR_SHELLIDLIST, SHCreateShellItemArrayFromDataObject, SHCreateShellItemArrayFromIDLists,
    SIATTRIBFLAGS_AND, SICHINT_CANONICAL,
};
use windows::Win32::UI::WindowsAndMessaging::{DeleteMenu, SetMenuDefaultItem};

use super::*;

const FIRST_HOST_COMMAND: u32 = CMD_LAST + 1;
const HOST_COMMANDS: [(&str, ContextMenuOutcome); 7] = [
    ("打开(&O)", ContextMenuOutcome::OpenSelection),
    ("剪切(&T)", ContextMenuOutcome::Clipboard(ClipMode::Cut)),
    ("复制(&C)", ContextMenuOutcome::Clipboard(ClipMode::Copy)),
    ("复制文件地址(&A)", ContextMenuOutcome::CopyPaths),
    ("删除(&D)", ContextMenuOutcome::Delete),
    ("属性(&R)", ContextMenuOutcome::Properties),
    ("自定义菜单…", ContextMenuOutcome::CustomizeMenu),
];

fn buffers(items: &[EntryId]) -> PortResult<Vec<pidl::OwnedPidl>> {
    items.iter().map(|id| com::pidl_bytes(id).and_then(|bytes| pidl::OwnedPidl::new(&bytes))).collect()
}

pub(super) fn selection_data_object(items: &[EntryId], owner: HWND) -> PortResult<IDataObject> {
    let buffers = buffers(items)?;
    let pointers: Vec<_> = buffers.iter().map(pidl::OwnedPidl::as_ptr).collect();
    let expected = selection_array(&pointers)?;
    let desktop = desktop_folder()?;
    verified_desktop_data(&desktop, owner, &pointers, &expected)
}

pub(super) fn invoke_namespace_command(
    items: &[EntryId], owner: HWND, command: NamespaceCommand,
) -> PortResult<bool> {
    let buffers = buffers(items)?;
    let pointers: Vec<_> = buffers.iter().map(pidl::OwnedPidl::as_ptr).collect();
    let expected = selection_array(&pointers)?;
    let desktop = desktop_folder()?;
    let _verified = match verified_desktop_data(&desktop, owner, &pointers, &expected) {
        Ok(data) => data,
        Err(error) => {
            tracing::debug!(%error, "无法为跨目录属性确认完整选区");
            return Ok(false);
        }
    };
    // SAFETY: 与跨目录经典菜单相同，桌面接收已核对的完整 PIDL，缓冲区在执行期间有效。
    let menu = unsafe { desktop.GetUIObjectOf::<IContextMenu>(owner, &pointers, None) };
    if let Ok(menu) = menu {
        if super::namespace_commands::invoke_published_command(&menu, owner, items.len(), command)? {
            return Ok(true);
        }
    }
    let mut target = desktop_menu_target(&desktop, &pointers)?;
    let Ok(menu) = create_item_menu(owner, &mut target, &[]) else { return Ok(false) };
    super::namespace_commands::invoke_published_command(&menu, owner, items.len(), command)
}

fn desktop_folder() -> PortResult<IShellFolder> {
    // SAFETY: 经典菜单在已初始化的 UI STA 上运行，剪贴板调用方使用 Shell STA。
    unsafe { SHGetDesktopFolder() }.map_err(com::map_error)
}

fn selection_array(pointers: &[*const ITEMIDLIST]) -> PortResult<IShellItemArray> {
    // SAFETY: 所有绝对 PIDL 由外层缓冲区持有，Windows 在调用中构造对应的选区。
    unsafe { SHCreateShellItemArrayFromIDLists(pointers) }.map_err(com::map_error)
}

fn verified_desktop_data(
    desktop: &IShellFolder,
    owner: HWND,
    pointers: &[*const ITEMIDLIST],
    expected: &IShellItemArray,
) -> PortResult<IDataObject> {
    const INCOMPLETE: PortError = PortError::Unsupported("桌面对象未保留完整的搜索选区");
    // SAFETY: 桌面是命名空间根。完整 PIDL 相对于桌面，所有内存在调用期间有效。
    let data: IDataObject = unsafe { desktop.GetUIObjectOf(owner, pointers, None) }.map_err(com::map_error)?;
    // SAFETY: 查询格式只注册固定名字，不读取或更改系统剪贴板内容。
    let clipboard_format = unsafe { RegisterClipboardFormatW(CFSTR_SHELLIDLIST) };
    if clipboard_format == 0 {
        return Err(INCOMPLETE);
    }
    let format = FORMATETC {
        cfFormat: clipboard_format as u16,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    // SAFETY: 只查询 IDataObject 的格式。两个对象在当前 STA 上使用，参数在调用期间有效。
    let provided = unsafe { data.QueryGetData(&format) };
    com::check(provided, "查询混合选区的 Shell IDList 格式")?;
    if provided != HRESULT(0) {
        return Err(INCOMPLETE);
    }
    // SAFETY: data 由当前 STA 构造并保留到数组销毁之后。
    let actual: IShellItemArray = unsafe { SHCreateShellItemArrayFromDataObject(&data) }.map_err(com::map_error)?;
    if !same_selection(expected, &actual)? {
        return Err(INCOMPLETE);
    }
    Ok(data)
}

fn same_selection(expected: &IShellItemArray, actual: &IShellItemArray) -> PortResult<bool> {
    // SAFETY: 两个数组均由当前 STA 构造且在调用期间有效。
    unsafe {
        let count = expected.GetCount().map_err(com::map_error)?;
        if actual.GetCount().map_err(com::map_error)? != count {
            return Ok(false);
        }
        for index in 0..count {
            let requested = expected.GetItemAt(index).map_err(com::map_error)?;
            let returned = actual.GetItemAt(index).map_err(com::map_error)?;
            if requested.Compare(&returned, SICHINT_CANONICAL.0 as u32).map_err(com::map_error)? != 0 {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(super) fn popup(
    items: &[EntryId],
    owner: HWND,
    (x, y): (i32, i32),
    extended: bool,
    filter: &cabin_core::menu::ClassicMenuFilter,
) -> PortResult<ContextMenuOutcome> {
    let buffers = buffers(items)?;
    let pointers: Vec<_> = buffers.iter().map(pidl::OwnedPidl::as_ptr).collect();
    let expected = selection_array(&pointers)?;
    let shell_data = desktop_folder().and_then(|desktop| {
        verified_desktop_data(&desktop, owner, &pointers, &expected).map(|data| (desktop, data))
    });
    let native = shell_data.as_ref().ok().and_then(|(desktop, _)| {
        native_extensions(desktop, &pointers, owner, extended, filter).ok()
    });
    let all_paths = items.iter().all(|id| id.as_path().is_some());
    // SAFETY: 查询完整选区共有的操作能力，只在菜单所属的 STA 上使用数组。
    let flags = unsafe {
        expected.GetAttributes(SIATTRIBFLAGS_AND, SFGAO_CANCOPY | SFGAO_CANMOVE | SFGAO_CANDELETE | SFGAO_HASPROPSHEET)
    }.ok();
    let capabilities = Capabilities { all_paths, flags, has_shell_data: shell_data.is_ok() };
    let has_extensions = native.is_some();
    let (popup, menu, _target) = match native {
        Some(NativeExtensions { popup, menu, target }) => (popup, Some(menu), target),
        None => (MenuGuard::new()?, None, None),
    };
    insert_host_commands(popup.handle(), &capabilities, has_extensions, filter)?;
    let point = POINT { x, y };
    let command = run_menu(popup, menu.as_ref(), owner, point)?;
    if let Some(outcome) = command.checked_sub(FIRST_HOST_COMMAND)
        .and_then(|index| HOST_COMMANDS.get(index as usize)).map(|(_, outcome)| *outcome)
    {
        return Ok(capabilities.checked(outcome));
    }
    let Some(menu) = menu.filter(|_| (CMD_FIRST..=CMD_LAST).contains(&command)) else {
        return Ok(ContextMenuOutcome::Cancelled);
    };
    let offset = (command - CMD_FIRST) as usize;
    if let Some(outcome) = command_verb(&menu, offset).or_else(|| command_verb_ascii(&menu, offset))
        .as_deref().and_then(host_outcome)
    {
        // 子菜单可能是在打开时由 Shell 延迟填充的。规范谓词仍沿宿主的全选区通路。
        return Ok(capabilities.checked(outcome));
    }
    invoke(&menu, owner, offset, point)?;
    Ok(ContextMenuOutcome::Invoked)
}

fn host_outcome(verb: &str) -> Option<ContextMenuOutcome> {
    Some(match verb.to_ascii_lowercase().as_str() {
        "open" => ContextMenuOutcome::OpenSelection,
        "cut" => ContextMenuOutcome::Clipboard(ClipMode::Cut),
        "copy" => ContextMenuOutcome::Clipboard(ClipMode::Copy),
        "copyaspath" | "windows.copyaspath" => ContextMenuOutcome::CopyPaths,
        "delete" => ContextMenuOutcome::Delete,
        "properties" | "windows.properties" => ContextMenuOutcome::Properties,
        "rename" => ContextMenuOutcome::Rename,
        _ => return None,
    })
}

struct Capabilities {
    all_paths: bool,
    flags: Option<SFGAO_FLAGS>,
    has_shell_data: bool,
}

impl Capabilities {
    fn allows(&self, outcome: ContextMenuOutcome) -> bool {
        let supports = |flag| self.flags.map_or(self.all_paths, |flags| flags.contains(flag));
        match outcome {
            ContextMenuOutcome::OpenSelection => self.all_paths || self.has_shell_data,
            ContextMenuOutcome::CopyPaths => self.all_paths,
            ContextMenuOutcome::Clipboard(mode) => {
                (self.all_paths || self.has_shell_data) && supports(match mode {
                    ClipMode::Copy => SFGAO_CANCOPY,
                    ClipMode::Cut => SFGAO_CANMOVE,
                })
            }
            ContextMenuOutcome::Delete => supports(SFGAO_CANDELETE),
            ContextMenuOutcome::Properties => self.all_paths || self.has_shell_data || supports(SFGAO_HASPROPSHEET),
            // 自定义菜单是宿主自己的入口，不依赖 Shell 能力，任何选区都可点。
            ContextMenuOutcome::CustomizeMenu => true,
            _ => false,
        }
    }

    fn checked(&self, outcome: ContextMenuOutcome) -> ContextMenuOutcome {
        if self.allows(outcome) { outcome } else { ContextMenuOutcome::Cancelled }
    }
}

fn insert_host_commands(
    handle: HMENU,
    capabilities: &Capabilities,
    native: bool,
    filter: &cabin_core::menu::ClassicMenuFilter,
) -> PortResult<()> {
    let mut position = 0u32;
    let mut default_command = None;
    for (index, (label, outcome)) in HOST_COMMANDS.into_iter().enumerate() {
        if filter.hides_label(label) {
            continue;
        }
        let id = FIRST_HOST_COMMAND + index as u32;
        let mut flags = MF_BYPOSITION | MF_STRING;
        if !capabilities.allows(outcome) {
            flags |= MF_GRAYED;
        }
        let label = wide(label);
        // SAFETY: 插入位置以菜单位次计，字符串在调用中由系统复制。
        unsafe { InsertMenuW(handle, position, flags, id as usize, PCWSTR(label.as_ptr())) }
            .map_err(com::map_error)?;
        if matches!(outcome, ContextMenuOutcome::OpenSelection) {
            default_command = Some(id);
        }
        position += 1;
    }
    // SAFETY: 以下只设置有效菜单句柄中的默认项，以及宿主与原生命令之间的分隔符。
    unsafe {
        if let Some(id) = default_command.filter(|_| capabilities.allows(ContextMenuOutcome::OpenSelection)) {
            let _ = SetMenuDefaultItem(handle, id, 0);
        }
        if native {
            InsertMenuW(handle, position, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null())
                .map_err(com::map_error)?;
        }
    }
    Ok(())
}

struct NativeExtensions {
    popup: MenuGuard,
    menu: IContextMenu,
    target: Option<ItemMenuTarget>,
}

fn native_extensions(
    desktop: &IShellFolder,
    pointers: &[*const ITEMIDLIST],
    owner: HWND,
    extended: bool,
    filter: &cabin_core::menu::ClassicMenuFilter,
) -> PortResult<NativeExtensions> {
    // SAFETY: 完整 PIDL 已按桌面命名空间核对，内存由调用者持有，菜单与 owner 同线程。
    let menu: PortResult<IContextMenu> = unsafe { desktop.GetUIObjectOf(owner, pointers, None) }.map_err(com::map_error);
    menu.and_then(|menu| {
        let popup = extension_rows(&menu, pointers.len(), extended, filter)?;
        Ok(NativeExtensions { popup, menu, target: None })
    }).or_else(|_| {
        // 一些系统只在默认菜单构造器里给桌面选区附加处理器。这里仍使用完整标识。
        let mut target = desktop_menu_target(desktop, pointers)?;
        let menu = create_item_menu(owner, &mut target, &[])?;
        let popup = extension_rows(&menu, pointers.len(), extended, filter)?;
        Ok(NativeExtensions { popup, menu, target: Some(target) })
    })
}

fn desktop_menu_target(desktop: &IShellFolder, pointers: &[*const ITEMIDLIST]) -> PortResult<ItemMenuTarget> {
    Ok(ItemMenuTarget {
        folder: desktop.clone(),
        folder_pidl: pidl::OwnedPidl::new(&[0, 0])?,
        _items: Vec::new(),
        relatives: pointers.iter().map(|pidl| pidl.cast_mut()).collect(),
    })
}

fn extension_rows(
    menu: &IContextMenu,
    count: usize,
    extended: bool,
    filter: &cabin_core::menu::ClassicMenuFilter,
) -> PortResult<MenuGuard> {
    let popup = MenuGuard::new()?;
    let handle = popup.handle();
    // SAFETY: handle 是空的系统弹出菜单，Shell 命令号限制在宿主专用范围之前。
    let result = unsafe { menu.QueryContextMenu(handle, 0, CMD_FIRST, CMD_LAST, query_flags(count, extended)) };
    com::check(result, "查询跨目录 Shell 菜单")?;
    // SAFETY: handle 由 popup 持有。在逆序删除重复项时，前面的索引不变。
    unsafe {
        let mut next_is_separator = true;
        for index in (0..GetMenuItemCount(Some(handle))).rev() {
            let id = GetMenuItemID(handle, index);
            let is_separator = GetMenuState(handle, index as u32, MF_BYPOSITION) & MF_SEPARATOR.0 != 0;
            let is_host_command = (CMD_FIRST..=CMD_LAST).contains(&id)
                && command_verb(menu, (id - CMD_FIRST) as usize)
                    .or_else(|| command_verb_ascii(menu, (id - CMD_FIRST) as usize))
                    .as_deref().and_then(host_outcome).is_some();
            if is_host_command || (is_separator && next_is_separator) {
                DeleteMenu(handle, index as u32, MF_BYPOSITION).map_err(com::map_error)?;
            } else {
                next_is_separator = is_separator;
            }
        }
        if GetMenuItemCount(Some(handle)) > 0 && GetMenuState(handle, 0, MF_BYPOSITION) & MF_SEPARATOR.0 != 0 {
            DeleteMenu(handle, 0, MF_BYPOSITION).map_err(com::map_error)?;
        }
    }
    if !filter_classic_menu(handle, filter, CMD_FIRST, Some(menu)) {
        return Err(PortError::Unsupported("没有可用的跨目录 Shell 扩展命令"));
    }
    Ok(popup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

    #[test]
    fn desktop_selection_identity_includes_each_parent_even_for_equal_names() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("cabin-mixed-menu-{}-{stamp}", std::process::id()));
        let paths = ["one", "two", "other"].map(|name| root.join(name).join("same.txt"));
        for path in &paths {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"content").unwrap();
        }
        let ids = paths.map(EntryId::from_path);
        let result = std::thread::spawn(move || {
            // SAFETY: 该线程只在自己的 COM apartment 中检查数据对象，不显示或执行菜单。
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().unwrap();
            let result = (|| {
                let buffers = buffers(&ids)?;
                let pointers: Vec<_> = buffers.iter().map(pidl::OwnedPidl::as_ptr).collect();
                let expected = selection_array(&pointers[..2])?;
                let substituted = selection_array(&[pointers[0], pointers[2]])?;
                let partial = selection_array(&pointers[..1])?;
                Ok::<_, PortError>((
                    same_selection(&expected, &expected)?,
                    same_selection(&expected, &substituted)?,
                    same_selection(&expected, &partial)?,
                ))
            })();
            // SAFETY: 数组与 PIDL 都已销毁，和本线程的 CoInitializeEx 配对。
            unsafe { CoUninitialize() };
            result
        }).join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(result, Ok((true, false, false)));
    }
}

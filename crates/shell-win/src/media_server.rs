//! 「此电脑」的系统媒体服务器命令。

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::Storage::EnhancedStorage::PKEY_Devices_CategoryIds;
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PropVariantGetElementCount, PropVariantGetStringElem,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    ECS_DISABLED, ECS_HIDDEN, IExplorerCommand, IShellItem, IShellItem2, IShellItemArray,
};
use windows::core::{GUID, HRESULT, Interface, PCWSTR, w};

use crate::command_store::CommandStore;
use crate::{com, context_menu};

const ADD_KEY: PCWSTR = w!(r"shell\Windows.AddMediaServer");
const ADD_HANDLER: &str = "{d7bfd8f3-678c-4827-b84b-0e5fc6d15be3}";
const REMOVE_KEY: PCWSTR = w!(r"shell\Windows.RemoveMediaServer");
const REMOVE_HANDLER: &str = "{ca47b0ae-6f7b-4aeb-8d57-24b3f2aa3d44}";
const REMOVE_DEVICE_HANDLER: &str = "{361778ec-d741-4ce1-90f9-743435f56e13}";

pub(super) enum Target {
    Connect,
    Disconnect(EntryId),
}

impl Target {
    fn registered(&self) -> Option<CommandStore> {
        let store = CommandStore::open()?;
        let handler = w!("ExplorerCommandHandler");
        let matches = match self {
            Self::Connect => store.matches_value(ADD_KEY, handler, ADD_HANDLER),
            Self::Disconnect(_) => {
                store.matches_value(REMOVE_KEY, handler, REMOVE_HANDLER)
                    && store.matches_value(REMOVE_KEY, w!("RemoveDeviceHandler"), REMOVE_DEVICE_HANDLER)
            }
        };
        matches.then_some(store)
    }
}

pub(super) fn command(target: &Target, owner: Option<isize>) -> PortResult<bool> {
    match target {
        Target::Connect if owner.is_none() => return connect_available(),
        Target::Disconnect(id) if !matches!(id, EntryId::Pidl(_)) || !is_media_server(&com::item(id)?) => {
            return Ok(false);
        }
        _ => {}
    }
    menu_command(target, owner)
}

/// 复用「此电脑」已有的 Shell 项，只对真正的媒体服务器查询原生命令状态。
pub(super) fn can_disconnect(item: &IShellItem, id: &EntryId) -> bool {
    matches!(id, EntryId::Pidl(_))
        && is_media_server(item)
        && menu_command(&Target::Disconnect(id.clone()), None).unwrap_or(false)
}

fn connect_available() -> PortResult<bool> {
    if Target::Connect.registered().is_none() {
        return Ok(false);
    }
    let clsid = GUID::try_from(ADD_HANDLER.trim_matches(['{', '}']))
        .map_err(|_| PortError::Unsupported("系统媒体服务器命令标识无效"))?;
    // SAFETY: 已核对系统注册。此命令与选区无关，直接读状态可以避免枚举整个 CommandStore。
    unsafe {
        let command: IExplorerCommand =
            CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER).map_err(com::map_error)?;
        let state = command.GetState(None::<&IShellItemArray>, false).map_err(com::map_error)?;
        Ok(state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 == 0)
    }
}

fn is_media_server(item: &IShellItem) -> bool {
    let Ok(item) = item.cast::<IShellItem2>() else {
        return false;
    };
    // 与 Windows 10 的断开命令使用同一设备类别。Shell 处理器可以返回单个字符串或字符串数组。
    // SAFETY: item 仍在 Shell STA。取出的元素与 PROPVARIANT 分别按各自所有权释放。
    unsafe {
        let Ok(mut categories) = item.GetProperty(&PKEY_Devices_CategoryIds) else {
            return false;
        };
        let matched = (0..PropVariantGetElementCount(&categories)).any(|index| {
            let Ok(category) = PropVariantGetStringElem(&categories, index) else {
                return false;
            };
            let matched = category.to_string().is_ok_and(|value| value.eq_ignore_ascii_case("Multimedia.DMS"));
            CoTaskMemFree(Some(category.0.cast()));
            matched
        });
        let _ = PropVariantClear(&mut categories);
        matched
    }
}

fn menu_command(target: &Target, owner: Option<isize>) -> PortResult<bool> {
    let Some(store) = target.registered() else {
        return Ok(false);
    };
    let (item, name) = match target {
        Target::Connect => (com::resolve("shell:MyComputerFolder")?, "Windows.AddMediaServer"),
        Target::Disconnect(item) => (item.clone(), "Windows.RemoveMediaServer"),
    };
    // 用 Shell 构造命令选择集，断开命令还需要它从注册表加载 RemoveDeviceHandler。
    let Some(command) = context_menu::query_command_store(
        &[item],
        store.key(),
        &[name],
        "查询系统媒体服务器命令",
    )? else {
        return Ok(false);
    };
    if let Some(owner) = owner {
        match command.invoke(HWND(owner as *mut core::ffi::c_void)) {
            Err(PortError::Shell { hr, .. }) if hr == HRESULT::from_win32(ERROR_CANCELLED.0).0 => {}
            result => result?,
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use cabin_core::ports::ShellPort;

    use super::*;
    use crate::{Job, ShellHost};

    #[test]
    fn registered_media_server_commands_respect_the_this_pc_selection() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let host = ShellHost::spawn().expect("启动 Shell STA");
        if Target::Connect.registered().is_some() {
            assert!(host.can_connect_media_server().expect("查询系统媒体服务器命令"));
        }

        let this_pc = host.resolve("shell:MyComputerFolder").expect("解析此电脑");
        assert!(
            !host.call(|reply| Job::MediaServer {
                target: Target::Disconnect(this_pc),
                owner: None,
                reply,
            })
            .expect("查询断开媒体服务器命令"),
            "此电脑根没有选中媒体服务器"
        );
    }
}

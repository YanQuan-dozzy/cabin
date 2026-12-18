//! Windows 11「压缩到 → 其他选项」的独立系统向导。

use cabin_core::id::EntryId;
use cabin_core::ports::PortResult;
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, ERROR_CANCELLED, E_ABORT, E_FAIL, E_NOTIMPL, HWND, REGDB_E_CLASSNOTREG,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::{IObjectWithSite, IOleWindow, IOleWindow_Impl};
use windows::Win32::System::SystemServices::SFGAO_FILESYSTEM;
use windows::Win32::UI::Shell::{ECS_DISABLED, ECS_HIDDEN, IExplorerCommand, SIATTRIBFLAGS_AND};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{BOOL, GUID, HRESULT, Interface, implement, w};

use crate::{com, context_menu, preview_handler};

// zipfldr.dll 26100.1 的 CreateArchiveWizardCommand。直接激活该命令不需要 Explorer 文件夹视图。
const WIZARD: GUID = GUID::from_u128(0x812ee37b_5065_4c14_b0d1_a2266454b0c1);

/// 当前设备是否注册了 Windows 自带的「创建存档」向导。该检查不加载 COM 处理器。
pub fn archive_wizard_registered() -> bool {
    context_menu::zipfldr_server_registered(w!(
        r"CLSID\{812EE37B-5065-4C14-B0D1-A2266454B0C1}\InprocServer32"
    )) && !preview_handler::is_blocked_handler(&WIZARD)
}

#[implement(IOleWindow)]
struct ArchiveWizardSite {
    owner: isize,
}

impl IOleWindow_Impl for ArchiveWizardSite_Impl {
    fn GetWindow(&self) -> windows::core::Result<HWND> {
        let owner = HWND(self.owner as *mut core::ffi::c_void);
        // SAFETY: 只查询调用者提供的窗口是否仍有效。异步向导打开前窗口可能已关闭。
        if unsafe { IsWindow(Some(owner)) }.as_bool() {
            Ok(owner)
        } else {
            Err(E_FAIL.into())
        }
    }

    fn ContextSensitiveHelp(&self, _enter_mode: BOOL) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

pub(super) fn invoke(items: &[EntryId], owner: isize) -> PortResult<bool> {
    if owner == 0
        || items.is_empty()
        || items.iter().any(|item| item.as_path().is_none())
        || !archive_wizard_registered()
    {
        return Ok(false);
    }

    // Windows 向导的 GetState 可能始终返回启用。先用共同父文件夹构造并核对真实文件系统选区。
    let selection = context_menu::item_selection_array(items)?;
    // SAFETY: 选区在当前 Shell STA 构造并持有，按交集查询每个项目是否属于文件系统。
    let attributes = unsafe { selection.GetAttributes(SIATTRIBFLAGS_AND, SFGAO_FILESYSTEM) }
        .map_err(com::map_error)?;
    if !attributes.contains(SFGAO_FILESYSTEM) {
        return Ok(false);
    }

    // SAFETY: 注册项已核对为系统 zipfldr.dll，处理器留在当前 Shell STA。
    let command: IExplorerCommand =
        match unsafe { CoCreateInstance(&WIZARD, None, CLSCTX_INPROC_SERVER) } {
            Ok(command) => command,
            Err(error)
                if error.code() == REGDB_E_CLASSNOTREG
                    || error.code() == CLASS_E_CLASSNOTAVAILABLE =>
            {
                return Ok(false);
            }
            Err(error) => return Err(com::map_error(error)),
        };
    // SAFETY: command 持有系统处理器引用，且只在当前 STA 使用。
    if unsafe { command.GetCanonicalName() }.map_err(com::map_error)? != WIZARD {
        return Ok(false);
    }
    // SAFETY: 查询使用当前的真实选区，不显示界面。
    let state = unsafe { command.GetState(&selection, true) }.map_err(com::map_error)?;
    if state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 != 0 {
        return Ok(false);
    }

    // 站点只提供窗口。系统向导可独立运行，INewMenuClient 仅用于返回 Explorer 后定位生成的项。
    let site = command.cast::<IObjectWithSite>().map_err(com::map_error)?;
    let window: IOleWindow = ArchiveWizardSite { owner }.into();
    // SAFETY: SetSite 以 COM 引用计数保存站点，Invoke 期间选区和处理器均存活。
    unsafe { site.SetSite(&window) }.map_err(com::map_error)?;
    // SAFETY: 站点已设置，处理器和选区仍由当前 STA 持有。
    match unsafe { command.Invoke(&selection, None) } {
        Ok(()) => Ok(true),
        Err(error)
            if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) || error.code() == E_ABORT =>
        {
            Ok(true)
        }
        Err(error) => Err(com::map_error(error)),
    }
}

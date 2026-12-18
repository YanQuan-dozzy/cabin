//! Windows「共享对象」组的原生命令，由 CommandStore 为文件或文件夹初始化处理器。

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, E_NOTIMPL, HWND,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::{IObjectWithSite, IOleWindow, IOleWindow_Impl};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::Win32::UI::Shell::{ECS_DISABLED, ECS_HIDDEN, IExplorerCommand, IShellItemArray};
use windows::core::{BOOL, GUID, HRESULT, Interface, PCWSTR, implement, w};

use crate::com;
use crate::command_store::CommandStore;
use crate::context_menu::{CommandStoreMenu, item_selection_array, query_command_store};
use crate::is_local_file_path;

/// 资源管理器「共享对象」组里的网络访问和高级安全命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharingPermissionCommand {
    SpecificPeople,
    RemoveAccess,
    AdvancedSecurity,
}

struct Registration {
    key: PCWSTR,
    clsid: &'static str,
    verb: &'static str,
}

enum PreparedPermission<'a> {
    Menu(CommandStoreMenu<'a>),
    ExplorerCommand(IExplorerCommand, IShellItemArray),
}

impl PreparedPermission<'_> {
    fn invoke(&self, owner: HWND) -> PortResult<()> {
        match self {
            Self::Menu(menu) => menu.invoke(owner),
            Self::ExplorerCommand(command, selection) => {
                // SAFETY: command 与 selection 都由当前 Shell STA 创建，系统接收完整选区。
                unsafe { command.Invoke(selection, None) }.map_err(com::map_error)
            }
        }
    }
}

#[implement(IOleWindow)]
struct SharingCommandSite {
    owner: HWND,
}

impl IOleWindow_Impl for SharingCommandSite_Impl {
    fn GetWindow(&self) -> windows::core::Result<HWND> {
        Ok(self.owner)
    }

    fn ContextSensitiveHelp(&self, _enter_mode: BOOL) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl SharingPermissionCommand {
    const ALL: [Self; 3] = [Self::SpecificPeople, Self::RemoveAccess, Self::AdvancedSecurity];

    fn registration(self) -> Registration {
        // Win10 19045 的 CommandStore 中，这三项由 ntshrui.dll 分别注册。
        match self {
            Self::SpecificPeople => Registration {
                key: w!("shell\\Windows.ShareSpecificUsers"),
                clsid: "{1A0391BF-9564-4294-B0A4-06C298929EF9}",
                verb: "Windows.ShareSpecificUsers",
            },
            Self::RemoveAccess => Registration {
                key: w!("shell\\Windows.SharePrivate"),
                clsid: "{C139C040-532D-451B-80CA-44D1F0839D2A}",
                verb: "Windows.SharePrivate",
            },
            Self::AdvancedSecurity => Registration {
                key: w!("shell\\Windows.RibbonPermissionsDialog"),
                clsid: "{E2765AC3-564C-40F9-AC12-CD393FBAAB0F}",
                verb: "Windows.RibbonPermissionsDialog",
            },
        }
    }

    /// 「特定人员」可一次处理同一目录下的多个文件。
    pub fn allows_multiple_files(self) -> bool {
        matches!(self, Self::SpecificPeople)
    }
}

/// Windows 为本地文件或文件夹选区启用的共享权限命令。
#[derive(Clone, Copy, Debug, Default)]
pub struct SharingPermissionCapabilities {
    enabled: [bool; SharingPermissionCommand::ALL.len()],
}

impl SharingPermissionCapabilities {
    /// 当前选择能否打开指定的系统界面。
    pub fn enabled(self, command: SharingPermissionCommand) -> bool {
        self.enabled[command as usize]
    }
}

pub(super) fn capabilities(items: &[EntryId]) -> SharingPermissionCapabilities {
    let mut result = SharingPermissionCapabilities::default();
    if !local_selection(items) {
        return result;
    }
    let Some(store) = CommandStore::open() else { return result };
    for command in SharingPermissionCommand::ALL {
        result.enabled[command as usize] = match query(items, &store, command, None) {
            Ok(candidate) => candidate.is_some(),
            Err(error) => {
                tracing::debug!(?command, %error, "无法读取系统共享权限命令状态");
                false
            }
        };
    }
    result
}

pub(super) fn invoke(
    owner: isize,
    items: &[EntryId],
    command: SharingPermissionCommand,
) -> PortResult<bool> {
    if owner == 0 || !local_selection(items) {
        return Ok(false);
    }
    let Some(store) = CommandStore::open() else { return Ok(false) };
    let owner = HWND(owner as *mut _);
    let Some(command) = query(items, &store, command, Some(owner))? else { return Ok(false) };
    // Windows 管理网络访问向导、停止共享确认和高级安全对话框。调用方只递交用户选择的项目。
    match command.invoke(owner) {
        Err(PortError::Shell { hr, .. }) if hr == HRESULT::from_win32(ERROR_CANCELLED.0).0 => {}
        result => result?,
    }
    Ok(true)
}

fn local_selection(items: &[EntryId]) -> bool {
    let multiple = items.len() > 1;
    !items.is_empty()
        && items.iter().all(|item| {
            item.as_path().is_some_and(|path| {
                is_local_file_path(path) && path.metadata().is_ok_and(|metadata| {
                    metadata.is_file() || (!multiple && metadata.is_dir())
                })
            })
        })
}

fn query<'a>(
    items: &[EntryId],
    store: &'a CommandStore,
    command: SharingPermissionCommand,
    owner: Option<HWND>,
) -> PortResult<Option<PreparedPermission<'a>>> {
    if items.len() > 1 && !command.allows_multiple_files() {
        return Ok(None);
    }
    let registration = command.registration();
    if !store.matches_value(registration.key, w!("ExplorerCommandHandler"), registration.clsid) {
        return Ok(None);
    }
    if command == SharingPermissionCommand::SpecificPeople {
        return specific_people(items, registration.clsid, owner);
    }
    query_command_store(
        items,
        store.key(),
        &[registration.verb, registration.clsid],
        "查询系统共享权限命令",
    )
    .map(|menu| menu.map(PreparedPermission::Menu))
}

fn specific_people(
    items: &[EntryId],
    clsid: &str,
    owner: Option<HWND>,
) -> PortResult<Option<PreparedPermission<'static>>> {
    if !sharing_wizard_enabled() {
        return Ok(None);
    }
    // ShareSpecificUsers 注册为 ImpliedSelectionModel=1。默认条目菜单会过滤它，
    // 功能区是把完整选区直接交给同一个系统处理器。
    let selection = item_selection_array(items)?;
    let clsid = GUID::try_from(clsid.trim_matches(['{', '}']))
        .map_err(|_| PortError::Unsupported("系统共享命令标识无效"))?;
    // SAFETY: CLSID 已与系统 CommandStore 注册核对，处理器在当前 Shell STA 内使用。
    let command: IExplorerCommand = unsafe { CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER) }
        .map_err(com::map_error)?;
    // SAFETY: command 是活跃的系统处理器，只读取它的规范命令 GUID。
    if unsafe { command.GetCanonicalName() }.map_err(com::map_error)? != clsid {
        return Ok(None);
    }
    let site = command.cast::<IObjectWithSite>().map_err(com::map_error)?;
    if let Some(owner) = owner {
        let window: IOleWindow = SharingCommandSite { owner }.into();
        // SAFETY: 系统处理器按 COM 引用计数保存站点，站点只向系统提供 owner。
        unsafe { site.SetSite(&window) }.map_err(com::map_error)?;
    }
    // SAFETY: selection 和 command 均属于当前 Shell STA。此处按真实选区查询状态，不显示界面。
    let enabled = match unsafe { command.GetState(&selection, true) } {
        Ok(state) => state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 == 0,
        // 19045 的这个确切处理器未实现 GetState。由共享向导选项与完整的本地同目录选区判断入口，
        // 向导自身仍决定是否能共享，并在更改之前要求用户确认。
        Err(error) if error.code() == E_NOTIMPL => true,
        Err(error) => return Err(com::map_error(error)),
    };
    Ok(enabled.then_some(PreparedPermission::ExplorerCommand(command, selection)))
}

fn sharing_wizard_enabled() -> bool {
    let preference = registry_dword(
        HKEY_CURRENT_USER,
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
        w!("SharingWizardOn"),
    );
    match preference {
        Ok(Some(value)) => value != 0,
        Ok(None) => matches!(
            registry_dword(
                HKEY_LOCAL_MACHINE,
                w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced\\Folder\\SharingWizardOn"),
                w!("DefaultValue"),
            ),
            Ok(Some(1..))
        ),
        Err(()) => false,
    }
}

fn registry_dword(root: HKEY, key: PCWSTR, name: PCWSTR) -> Result<Option<u32>, ()> {
    let mut value = 0u32;
    let mut size = core::mem::size_of::<u32>() as u32;
    // SAFETY: 键名以 NUL 结尾，value 和 size 是有效出参，size 按字节传递。
    let status = unsafe {
        RegGetValueW(
            root, key, name, RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    match status {
        ERROR_SUCCESS if size == core::mem::size_of::<u32>() as u32 => Ok(Some(value)),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::ShellHost;

    #[test]
    fn virtual_items_do_not_reach_the_sharing_permissions_provider() {
        let items = [EntryId::Home];
        for command in SharingPermissionCommand::ALL {
            assert!(!capabilities(&items).enabled(command));
            assert_eq!(invoke(1, &items, command), Ok(false));
        }
    }

    #[test]
    fn registered_advanced_security_provider_is_available_for_a_file_and_folder() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let command = SharingPermissionCommand::AdvancedSecurity;
        if !registered(command) {
            return;
        }
        let fixture = fixture();
        let file = fixture.join("02-命名边界/file1.txt");
        let folder = fixture.join("02-命名边界");
        assert!(file.is_file() && folder.is_dir(), "缺少高级安全测试项");
        let shell = ShellHost::spawn().expect("启动 Shell STA");
        for path in [file, folder] {
            let state = shell
                .sharing_permission_capabilities(vec![EntryId::from(path)])
                .expect("读取系统高级安全命令状态");
            assert!(state.enabled(command));
        }
    }

    #[test]
    fn registered_specific_people_provider_enables_two_files_from_the_same_folder() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let command = SharingPermissionCommand::SpecificPeople;
        if !registered(command) {
            return;
        }
        let fixture = fixture();
        let first = fixture.join("02-命名边界/file1.txt");
        let second = fixture.join("02-命名边界/file2.txt");
        let other_parent = fixture.join("03-图标矩阵/sample.txt");
        assert!(first.is_file() && second.is_file() && other_parent.is_file(), "缺少共享测试项");
        let shell = ShellHost::spawn().expect("启动 Shell STA");
        let first = EntryId::from(first);
        let state = shell
            .sharing_permission_capabilities(vec![first.clone(), EntryId::from(second)])
            .expect("读取同目录文件的系统共享命令状态");
        assert!(state.enabled(command));
        assert!(!state.enabled(SharingPermissionCommand::RemoveAccess));
        assert!(!state.enabled(SharingPermissionCommand::AdvancedSecurity));

        let mixed = shell
            .sharing_permission_capabilities(vec![first, EntryId::from(other_parent)])
            .expect("读取来自不同目录的系统共享命令状态");
        assert!(!mixed.enabled(command));
    }

    fn registered(command: SharingPermissionCommand) -> bool {
        let registration = command.registration();
        CommandStore::open().is_some_and(|store| {
            store.matches_value(registration.key, w!("ExplorerCommandHandler"), registration.clsid)
        })
    }

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("工作区目录")
            .join("fixtures/FT-Fixture")
    }
}

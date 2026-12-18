//! 交给 Windows 文件资源管理器使用的光盘刻录委托处理选中项。

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::core::{HRESULT, PCWSTR, w};

use crate::command_store::CommandStore;
use crate::context_menu::query_command_store;

const KEY: PCWSTR = w!("shell\\Windows.burn");
const COMMAND_KEY: PCWSTR = w!("shell\\Windows.burn\\command");
const DELEGATE: &str = "{b91a4db4-3630-11dc-9eaa-00161718cf63}";
const STATE_HANDLER: &str = "{3756e7f5-e514-4776-a32b-eb24bc1efe7a}";
const NAMES: &[&str] = &[
    "Windows.burn",
    "burn",
    "{c501e86c-b7e3-4667-95c5-73872080c0a8}",
];

fn registered_store() -> Option<CommandStore> {
    let store = CommandStore::open_registered(COMMAND_KEY, DELEGATE)?;
    store.matches_value(KEY, w!("CommandStateHandler"), STATE_HANDLER).then_some(store)
}

/// Shell 使用同一刻录状态处理程序判断选中项、刻录设备和系统策略。
pub(super) fn selected(items: &[EntryId], owner: Option<isize>) -> PortResult<bool> {
    if items.is_empty() || items.iter().any(|item| item.as_path().is_none()) || !has_optical_drive() {
        return Ok(false);
    }
    let Some(store) = registered_store() else { return Ok(false) };
    let Some(command) = query_command_store(items, store.key(), NAMES, "查询系统刻录命令")? else {
        return Ok(false);
    };
    if let Some(owner) = owner {
        let hwnd = HWND(owner as *mut core::ffi::c_void);
        match command.invoke(hwnd) {
            Err(PortError::Shell { hr, .. }) if hr == HRESULT::from_win32(ERROR_CANCELLED.0).0 => {}
            result => result?,
        }
    }
    Ok(true)
}

fn has_optical_drive() -> bool {
    const DRIVE_CDROM: u32 = 5;
    // SAFETY: 读取盘符和盘根类型。没有光驱时不加载整组 CommandStore 处理程序。
    let drives = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z').any(|letter| {
        let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
        drives & (1 << (letter - b'A')) != 0
            // SAFETY: root 以 NUL 结尾且在本闭包内存活，GetDriveTypeW 只读这个盘根。
            && unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_CDROM }
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::ShellHost;

    #[test]
    fn registered_burn_provider_checks_native_state_for_a_file_and_folder() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        if registered_store().is_none() {
            return;
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("工作区目录");
        let fixture = root.join("fixtures/FT-Fixture/01-常规");
        let file = fixture.join("会议纪要.txt");
        let folder = fixture.join("子文件夹");
        assert!(file.is_file() && folder.is_dir(), "缺少刻录测试项");

        let shell = ShellHost::spawn().expect("启动 Shell STA");
        let enabled = shell
            .can_burn_disc(vec![EntryId::from_path(file), EntryId::from_path(folder)])
            .expect("查询当前选中项的系统刻录状态");
        if !has_optical_drive() {
            assert!(!enabled, "没有光盘驱动器时系统刻录命令应禁用");
        }
    }

}

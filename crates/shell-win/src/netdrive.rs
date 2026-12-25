//! 映射 / 断开网络驱动器。
//!
//! 走 `WNetAddConnection2W`：与资源管理器的「映射网络驱动器」是同一条通路，
//! 映射关系写进用户配置文件（勾了「登录时重新连接」时），在系统里全局可见。
//!
//! 这里只做执行，表单校验在 `cabin_core::netdrive`（纯逻辑、可单测）。
//! 必须在 UI 线程调用：`WNet*` 会同步访问网络，UI 层把它放到后台线程跑，
//! 与 `ShellExecuteW` 一样的处理方式。

use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;

use cabin_core::netdrive::{MapRequest, drive_label};
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{ERROR_ALREADY_ASSIGNED, ERROR_CANCELLED, ERROR_MORE_DATA, NO_ERROR};
use windows::Win32::NetworkManagement::WNet::{
    CONNECT_UPDATE_PROFILE, NETRESOURCEW, NET_CONNECT_FLAGS, RESOURCETYPE_DISK,
    WNetAddConnection2W, WNetCancelConnection2W, WNetDisconnectDialog, WNetGetConnectionW,
};
use windows::Win32::Storage::FileSystem::GetLogicalDrives;
use windows::core::{PCWSTR, PWSTR};

/// 导航窗格的「断开网络驱动器的连接」由系统对话框选择目标，不借用文件区选中的盘符。
pub fn disconnect_drive_dialog(owner: isize) -> PortResult<()> {
    let hwnd = windows::Win32::Foundation::HWND(owner as *mut core::ffi::c_void);
    // SAFETY: 在窗口线程上以当前窗口为父窗。对话框自行处理用户的选择和取消。
    let status = unsafe { WNetDisconnectDialog(Some(hwnd), RESOURCETYPE_DISK.0) };
    match status {
        NO_ERROR | ERROR_CANCELLED => Ok(()),
        code if code.0 == u32::MAX => Ok(()),
        code => Err(PortError::Io(std::io::Error::from_raw_os_error(code.0 as i32).to_string())),
    }
}

/// 已占用的盘符位图（A: = bit 0）。
fn used_drives() -> u32 {
    // SAFETY: 无参数、无副作用；失败返回 0 只意味着"一个盘符都拿不到"，退化成空表。
    unsafe { GetLogicalDrives() }
}

/// 空闲盘符，从 `Z:` 往回找（原生也是从后面挑，别占用户的 `D:` / `E:`）。
///
/// 跳过 `A:` / `B:`：软驱保留位，系统允许但不是正常可用的映射目标。
pub fn free_drive_letters() -> Vec<char> {
    let used = used_drives();
    ('D'..='Z')
        .rev()
        .filter(|letter| used & (1 << (u32::from(*letter) - u32::from('A'))) == 0)
        .collect()
}

/// 把一个盘符映射到网络位置。`drive` 为 `None` 时自动挑一个空闲盘符。
pub fn map_drive(request: &MapRequest) -> PortResult<char> {
    let drive = match request.drive {
        Some(drive) => drive.to_ascii_uppercase(),
        None => free_drive_letters()
            .into_iter()
            .next()
            .ok_or(PortError::Unsupported("没有空闲的盘符"))?,
    };
    let local = wide(&drive_label(drive));
    let remote = wide(&request.remote);
    let user = request.user.as_deref().map(wide);
    let password = request.password.as_deref().map(wide);

    let resource = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpLocalName: PWSTR(local.as_ptr() as *mut u16),
        lpRemoteName: PWSTR(remote.as_ptr() as *mut u16),
        ..Default::default()
    };
    let flags = if request.persistent {
        CONNECT_UPDATE_PROFILE
    } else {
        NET_CONNECT_FLAGS(0)
    };

    // SAFETY: 字符串缓冲在整个调用期间存活；NETRESOURCEW 的指针指向它们。
    let status = unsafe {
        WNetAddConnection2W(
            &resource,
            password
                .as_deref()
                .map(|text| PCWSTR(text.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            user.as_deref()
                .map(|text| PCWSTR(text.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            flags,
        )
    };
    match status {
        NO_ERROR => Ok(drive),
        ERROR_ALREADY_ASSIGNED => Err(PortError::Unsupported("这个盘符已经被占用")),
        ERROR_CANCELLED => Err(PortError::Unsupported("网络连接被取消")),
        other => Err(PortError::Io(format!(
            "映射失败（{}）：{}",
            other.0,
            describe(other.0)
        ))),
    }
}

/// 断开一个映射的盘符。
pub fn disconnect_drive(drive: char, force: bool) -> PortResult<()> {
    let name = wide(&drive_label(drive));
    // SAFETY: 缓冲在调用期间存活。
    let status = unsafe { WNetCancelConnection2W(PCWSTR(name.as_ptr()), NET_CONNECT_FLAGS(0), force) };
    match status {
        NO_ERROR => Ok(()),
        // 1201 = 有打开的文件 / 程序在用这条连接。用类型化的错误交给 UI，
        // 让它能问一句「仍要强制断开吗」——原生也是这么做的。
        other if other.0 == 1201 => Err(PortError::InUse),
        other => Err(PortError::Io(format!(
            "断开失败（{}）：{}",
            other.0,
            describe(other.0)
        ))),
    }
}

/// 盘符当前映射到哪里；没映射返回 `None`。
pub fn mapped_target(drive: char) -> Option<String> {
    let name = wide(&drive_label(drive));
    // 先问长度：`WNetGetConnectionW` 在缓冲不够时返回 `ERROR_MORE_DATA` 并写长度。
    let mut needed: u32 = 0;
    // SAFETY: 传空缓冲只取长度，函数不会写越界。
    let status = unsafe { WNetGetConnectionW(PCWSTR(name.as_ptr()), None, &mut needed) };
    if status != ERROR_MORE_DATA && status != NO_ERROR {
        return None;
    }
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u16; needed as usize];
    let mut size = needed;
    // SAFETY: 缓冲长度与 `size` 一致。
    let status = unsafe { WNetGetConnectionW(
        PCWSTR(name.as_ptr()),
        Some(PWSTR(buffer.as_mut_ptr())),
        &mut size,
    ) };
    if status != NO_ERROR {
        return None;
    }
    let len = buffer.iter().position(|unit| *unit == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// 已映射的盘符及其目标（`Z:` → `\\server\share`）。
///
/// 只扫真正存在的盘符：`WNetGetConnectionW` 对本地盘返回错误，正好用来过滤。
pub fn mapped_drives() -> Vec<(char, String)> {
    let used = used_drives();
    ('C'..='Z')
        .filter(|letter| used & (1 << (u32::from(*letter) - u32::from('A'))) != 0)
        .filter_map(|letter| mapped_target(letter).map(|target| (letter, target)))
        .collect()
}

/// 系统错误码 → 一句人话。只覆盖映射时最常见的几个，其余带号码交给用户查。
fn describe(status: u32) -> &'static str {
    match status {
        // 53 / 67 / 1219 / 1326 是最常见的四类：找不到网络、共享名错、凭据冲突、口令错。
        53 => "找不到网络路径",
        67 => "找不到网络名（共享不存在）",
        86 => "用户名或密码不正确",
        1219 => "同一个服务器已经用另一组凭据连接过，先断开再试",
        1326 => "用户名或密码不正确",
        1311 => "没有登录服务器",
        2250 => "网络连接不存在",
        1201 => "连接正在使用（有打开的文件或程序）",
        _ => "系统错误",
    }
}

fn wide(text: &str) -> Vec<u16> {
    OsString::from(text).encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_letters_skip_reserved_and_used_drives() {
        let free = free_drive_letters();
        // A / B 是软驱保留位，不参与映射。
        assert!(!free.contains(&'A') && !free.contains(&'B'));
        // 系统盘一定存在，不会出现在空闲表里。
        let used = used_drives();
        for letter in &free {
            let bit = 1 << (u32::from(*letter) - u32::from('A'));
            assert_eq!(used & bit, 0, "{letter}: 不该被算作空闲");
        }
        // 从 Z 往回排：表里第一个一定不小于最后一个。
        if let (Some(first), Some(last)) = (free.first(), free.last()) {
            assert!(first >= last);
        }
    }

    #[test]
    fn mapped_drives_only_reports_existing_letters() {
        // 只做形状检查：真机上返回本地盘的映射为空表，但每一项都必须是
        // 「存在的盘符 + 非空目标」，不能把没挂载的字母也报上来。
        let used = used_drives();
        for (letter, target) in mapped_drives() {
            assert!(('C'..='Z').contains(&letter), "{letter}: 越界");
            let bit = 1 << (u32::from(letter) - u32::from('A'));
            assert_ne!(used & bit, 0, "{letter}: 盘符不存在却出现在映射表里");
            assert!(!target.trim().is_empty(), "{letter}: 目标为空");
        }
    }

    #[test]
    fn error_codes_have_readable_text() {
        assert_eq!(describe(1326), "用户名或密码不正确");
        assert_eq!(describe(53), "找不到网络路径");
        assert_eq!(describe(9999), "系统错误");
    }

    #[test]
    fn wide_strings_are_nul_terminated() {
        let units = wide("Z:");
        assert_eq!(units.last(), Some(&0));
        assert_eq!(units.len(), 3);
    }
}

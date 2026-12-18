//! Windows「传真收件人」的系统入口。

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{ERROR_CANCELLED, FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{BOOL, PCWSTR, s, w};

const SEND_TO_FAX_RECIPIENT_ATTACHMENT: i32 = 0;

struct FaxLibrary(HMODULE);

impl FaxLibrary {
    fn open() -> Option<Self> {
        // SAFETY: 传真是 Windows 可选组件，只从系统目录动态加载；返回的模块句柄由 Self 持有并负责释放。
        unsafe { LoadLibraryExW(w!("fxsutility.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .ok().map(Self)
    }

    fn available(&self) -> bool {
        // SAFETY: 模块由 self 持有，导出的 CanSendToFaxRecipient 签名为 BOOL(void)。
        unsafe {
            let Some(function) = GetProcAddress(self.0, s!("CanSendToFaxRecipient")) else {
                return false;
            };
            let check: unsafe extern "system" fn() -> BOOL = std::mem::transmute(function);
            check().as_bool()
        }
    }
}

impl Drop for FaxLibrary {
    fn drop(&mut self) {
        // SAFETY: 仅释放 load 成功取得的模块引用一次。
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

pub(crate) fn available() -> bool {
    FaxLibrary::open().is_some_and(|library| library.available())
}

pub(crate) fn compose(path: &Path) -> PortResult<()> {
    let fax = FaxLibrary::open().filter(FaxLibrary::available)
        .ok_or(PortError::Unsupported("Windows 传真服务或账号不可用"))?;
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: 使用 SDK 的 SendToFaxRecipient 签名。传真模块和路径缓冲在调用期间有效。
    let status = unsafe {
        let function = GetProcAddress(fax.0, s!("SendToFaxRecipient"))
            .ok_or(PortError::Unsupported("Windows 传真收件人入口"))?;
        let start: unsafe extern "system" fn(i32, PCWSTR) -> u32 = std::mem::transmute(function);
        start(SEND_TO_FAX_RECIPIENT_ATTACHMENT, PCWSTR(wide.as_ptr()))
    };
    if status == 0 || status == ERROR_CANCELLED.0 {
        Ok(())
    } else {
        Err(PortError::Io(std::io::Error::from_raw_os_error(status as i32).to_string()))
    }
}

//! Explorer CommandStore 的只读注册与 Shell 菜单路由。

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW, RegOpenKeyExW,
};
use windows::core::{PCWSTR, w};

const STORE: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\CommandStore");

pub(super) struct CommandStore(HKEY);

impl CommandStore {
    pub(super) fn open() -> Option<Self> {
        let mut key = HKEY::default();
        // SAFETY: STORE 带 NUL，成功后由 CommandStore 负责关闭注册表句柄。
        let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, STORE, None, KEY_READ, &mut key) };
        if status != ERROR_SUCCESS {
            return None;
        }
        Some(Self(key))
    }

    pub(super) fn open_registered(command: PCWSTR, delegate: &str) -> Option<Self> {
        let store = Self::open()?;
        store.matches_value(command, w!("DelegateExecute"), delegate).then_some(store)
    }

    pub(super) fn matches_value(&self, key: PCWSTR, name: PCWSTR, expected: &str) -> bool {
        // 这里核对的是系统的 COM GUID，接收缓冲区只需容纳 GUID 和 NUL。
        let mut value = [0u16; 39];
        let mut bytes = std::mem::size_of_val(&value) as u32;
        // SAFETY: 注册表句柄在调用期间有效，键和值名都带 NUL，目标容量按字节传递。
        let status = unsafe {
            RegGetValueW(
                self.0,
                key,
                name,
                RRF_RT_REG_SZ,
                None,
                Some(value.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        let length = value.iter().position(|unit| *unit == 0).unwrap_or(value.len());
        status == ERROR_SUCCESS && String::from_utf16_lossy(&value[..length]).eq_ignore_ascii_case(expected)
    }

    pub(super) fn key(&self) -> &HKEY {
        &self.0
    }
}

impl Drop for CommandStore {
    fn drop(&mut self) {
        // SAFETY: 句柄来自 RegOpenKeyExW，仅在这里关闭一次。
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

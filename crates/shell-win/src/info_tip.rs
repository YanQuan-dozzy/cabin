use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{IQueryInfo, IShellFolder, QITIPF_DEFAULT, SHBindToParent};

use crate::{com, pidl};

pub(super) fn query(item: &EntryId) -> PortResult<Option<String>> {
    let bytes = com::pidl_bytes(item)?;
    let pidl = pidl::OwnedPidl::new(&bytes)?;
    let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: 绝对 PIDL 按要求对齐，并存活到相对 PIDL 的使用结束。调用发生在 Shell STA。
    let parent: IShellFolder = unsafe { SHBindToParent(pidl.as_ptr(), Some(&mut child)) }
        .map_err(com::map_error)?;
    if child.is_null() {
        return Ok(None);
    }
    // SAFETY: child 指向 parent 下的一个有效项。无交互查询可以省略 owner。
    let tip: IQueryInfo = unsafe { parent.GetUIObjectOf(HWND::default(), &[child], None) }
        .map_err(com::map_error)?;
    // SAFETY: tip 在 Shell STA 内有效。默认标志允许 Shell 返回多行信息。
    let raw = unsafe { tip.GetInfoTip(QITIPF_DEFAULT) }.map_err(com::map_error)?;
    if raw.is_null() {
        return Ok(None);
    }
    // SAFETY: 返回值是由 COM 任务分配器分配的 NUL 结尾字符串，复制后立即释放。
    let text = unsafe {
        let text = raw.to_string().map_err(|error| PortError::Io(error.to_string()));
        CoTaskMemFree(Some(raw.0.cast()));
        text?
    };
    let text = text.trim();
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

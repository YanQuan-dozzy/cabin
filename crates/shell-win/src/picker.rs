//! 选择目标文件夹：系统 `IFileOpenDialog` 的文件夹选择模式。
//!
//! **在独立线程上调用**：对话框是模态的，需要自己的消息泵；Shell STA 线程从不泵消息，
//! UI 线程又跑着 Reactor 的事件循环，嵌套消息泵会让回调重入。
//! 这里在自己的 STA 线程里 `CoInitializeEx` + `Show(None)`，结果同步返回给调用方。

use std::path::PathBuf;

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    IShellItem, SIGDN_FILESYSPATH,
};
use windows::core::HSTRING;

/// 用户取消时 `IModalWindow::Show` 返回的 HRESULT（`HRESULT_FROM_WIN32(ERROR_CANCELLED)`）。
const CANCELLED_HRESULT: u32 = 0x8007_04C7;

/// 弹出原生文件夹选择器。返回 `Ok(None)` 表示用户取消。
pub fn pick_folder() -> PortResult<Option<PathBuf>> {
    pick_folder_titled("选择目标文件夹")
}

/// 同上，但能改标题（「映射网络驱动器 → 浏览…」用）。
///
/// 网络共享也能选：`IFileOpenDialog` 的文件系统模式下，对话框的「网络」节点
/// 点进去就是 `\\server\share`，`SIGDN_FILESYSPATH` 会给出 UNC 路径。
pub fn pick_folder_titled(title: &str) -> PortResult<Option<PathBuf>> {
    let _apartment = ComApartment::init()?;

    // SAFETY: 本线程刚初始化 STA；对象不跨线程传递。
    let dialog: IFileOpenDialog = unsafe {
        CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
    }
    .map_err(map_error)?;

    // SAFETY: dialog 有效；选项值来自 windows-rs 常量。
    unsafe {
        let options = dialog.GetOptions().map_err(map_error)?;
        let options =
            FILEOPENDIALOGOPTIONS(options.0 | FOS_PICKFOLDERS.0 | FOS_FORCEFILESYSTEM.0);
        dialog.SetOptions(options).map_err(map_error)?;
        dialog
            .SetTitle(&HSTRING::from(title))
            .map_err(map_error)?;
    }

    // SAFETY: 无 owner 的模态对话框会自己泵消息，直到用户关闭。
    if let Err(error) = unsafe { dialog.Show(None) } {
        if error.code().0 as u32 == CANCELLED_HRESULT {
            return Ok(None);
        }
        return Err(map_error(error));
    }

    // SAFETY: Show 成功返回后 GetResult 必然可用；返回值由 COM 持有。
    let item: IShellItem = unsafe { dialog.GetResult() }.map_err(map_error)?;
    // SAFETY: 返回的 PWSTR 由 COM 任务分配器持有，拷成 String 后立刻释放。
    let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.map_err(map_error)?;
    // SAFETY: 指针可读到结尾 0（PWSTR 约定）。
    let text = unsafe { raw.to_string() }.ok();
    // SAFETY: 与 GetDisplayName 的分配约定配对，只释放一次。
    unsafe { CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void)) };
    match text {
        Some(text) if !text.is_empty() => Ok(Some(PathBuf::from(text))),
        _ => Err(PortError::Unsupported("选择的位置不是文件系统路径")),
    }
}

/// 在线程结束时配对 `CoUninitialize`。
pub(crate) struct ComApartment;

impl ComApartment {
    pub(crate) fn init() -> PortResult<Self> {
        // SAFETY: 只在调用线程初始化；`S_FALSE` 表示已初始化，同样可以配对 Uninitialize。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(map_error)?;
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: 与 init 中的 CoInitializeEx 成对。
        unsafe { CoUninitialize() };
    }
}

fn map_error(error: windows::core::Error) -> PortError {
    PortError::Io(error.to_string())
}

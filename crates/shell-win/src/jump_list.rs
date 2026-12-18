//! 任务栏「最近」由 Windows 管理，沿用 Cabin 窗口的进程身份和系统隐私策略。

use std::path::Path;

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    ApplicationDestinations, IApplicationDestinations, SHAddToRecentDocs, SHARD_LINK,
};
use windows::core::{HSTRING, Interface, w};

use crate::{com, details_metadata, shortcut};

/// Windows 的命令行拆分会把结尾反斜杠与双引号配对。盘根尤其容易丢失末尾的斜杠。
fn folder_argument(folder: &Path) -> Option<String> {
    let text = folder.to_str()?;
    if !folder.is_absolute() || text.contains(['"', '\0']) {
        return None;
    }
    let tail = &text[text.trim_end_matches('\\').len()..];
    Some(format!("\"{text}{tail}\""))
}

pub(crate) fn visit(folder: &Path) -> PortResult<()> {
    let Some(argument) = folder_argument(folder) else { return Ok(()) };
    let executable = std::env::current_exe().map_err(|e| PortError::Io(e.to_string()))?;
    let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy();
    let link = shortcut::new_shell_link()?;
    // SAFETY: 唯一 Shell STA 创建并填充内存链接。目标始终是当前程序，不经命令解释器。
    unsafe {
        link.SetPath(&HSTRING::from(executable.as_os_str())).map_err(com::map_error)?;
        link.SetArguments(&HSTRING::from(argument)).map_err(com::map_error)?;
        link.SetDescription(&HSTRING::from(folder.as_os_str())).map_err(com::map_error)?;
        link.SetIconLocation(w!("shell32.dll"), 3).map_err(com::map_error)?;
    }
    let store = link.cast().map_err(com::map_error)?;
    details_metadata::set_link_title(&store, name.into_owned())?;
    // SAFETY: SHARD_LINK 要求 IShellLink 接口本身，不能传接口变量的地址。
    // 该对象在同步调用结束后才释放。Windows 决定是否记录以及显示哪些条目。
    unsafe { SHAddToRecentDocs(SHARD_LINK.0 as u32, Some(link.as_raw().cast_const())) };
    Ok(())
}

pub(crate) fn clear() -> PortResult<()> {
    // SAFETY: 在当前进程的默认 AppID 下只移除本应用的使用记录。绝不传空参数给
    // SHAddToRecentDocs，那会清除整个用户的最近文档。
    unsafe {
        let list: IApplicationDestinations =
            CoCreateInstance(&ApplicationDestinations, None, CLSCTX_INPROC_SERVER).map_err(com::map_error)?;
        list.RemoveAllDestinations().map_err(com::map_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_is_one_absolute_argument_including_drive_root() {
        for (path, expected) in [
            (r"C:\", "\"C:\\\\\""),
            (r"D:\资料 & 2026", "\"D:\\资料 & 2026\""),
            (r"\\server\share\team", "\"\\\\server\\share\\team\""),
        ] {
            assert_eq!(folder_argument(Path::new(path)).as_deref(), Some(expected));
        }
        for invalid in ["relative", "--new-window", "C:\\bad\" --new-window", "C:\\a\0b"] {
            assert!(folder_argument(Path::new(invalid)).is_none());
        }
    }
}

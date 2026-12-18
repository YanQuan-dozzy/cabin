//! 读取资源管理器选择的启动位置。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use cabin_core::id::EntryId;
use windows::core::{w, GUID};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY,
};

use crate::{Job, ShellHost};

const START_FOLDER_LOOKUP_MS: u64 = 1_000;

/// 按当前用户的 Explorer 设置返回启动位置。设置缺失或目标不可用时打开主页。
pub fn explorer_start_location() -> EntryId {
    launch_location(read_launch_to(), available_downloads)
}

fn available_downloads() -> Option<PathBuf> {
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    // 已知文件夹可能被重定向到慢盘或网络。STA 只解析配置，实际探测在独立线程。
    let _probe = std::thread::Builder::new()
        .name("cabin-start-folder".to_string())
        .spawn(move || {
            let path = ShellHost::spawn().ok().and_then(|shell| {
                shell
                    .call_with_timeout(START_FOLDER_LOOKUP_MS, |reply| Job::DownloadsStartPath {
                        reply,
                    })
                    .ok()
                    .flatten()
            });
            let _ = send.send(path.filter(|path| path.is_dir()));
        })
        .ok()?;
    receive
        .recv_timeout(std::time::Duration::from_millis(START_FOLDER_LOOKUP_MS))
        .ok()
        .flatten()
}

fn read_launch_to() -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: 两个注册表名称以 NUL 结尾，数据与大小分别指向各自有效的缓冲区。
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
            w!("LaunchTo"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (result == ERROR_SUCCESS && size == size_of::<u32>() as u32).then_some(value)
}

fn launch_location(
    preference: Option<u32>,
    downloads: impl FnOnce() -> Option<PathBuf>,
) -> EntryId {
    match preference {
        Some(1) => EntryId::ThisPc,
        Some(3) => downloads().map(EntryId::from).unwrap_or(EntryId::Home),
        // 2 是主页。4 在不同系统版本上可能指向 OneDrive 或已关联的移动设备。
        _ => EntryId::Home,
    }
}

pub(crate) fn downloads_start_path() -> Option<PathBuf> {
    known_folder_path(&FOLDERID_Downloads).filter(|path| path.is_absolute())
}

/// 「图片」已知文件夹。图库的递归根目录；被 OneDrive 重定向时返回重定向后的路径。
pub(crate) fn pictures_folder() -> Option<PathBuf> {
    known_folder_path(&FOLDERID_Pictures).filter(|path| path.is_absolute())
}

/// 在 Shell STA 读取当前已知文件夹路径。调用方按需检查目标是否存在。
pub(crate) fn known_folder_path(id: &GUID) -> Option<PathBuf> {
    // SAFETY: 此函数在已初始化 COM 的 Shell STA 上调用，id 在调用期间有效。
    let raw = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None) }.ok()?;
    if raw.is_null() {
        return None;
    }
    // SAFETY: Shell 返回的字符串以 NUL 结尾，由 COM 任务分配器分配。拷贝后释放。
    let path = unsafe { OsString::from_wide(raw.as_wide()) };
    // SAFETY: raw 由 SHGetKnownFolderPath 的 COM 任务分配器分配，这里配对释放一次。
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    Some(PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_to_reads_desktop_targets_and_falls_back_to_home() {
        let no_downloads = || panic!("只在配置为下载时读取已知文件夹");
        assert_eq!(launch_location(Some(1), no_downloads), EntryId::ThisPc);
        for preference in [None, Some(2), Some(4), Some(u32::MAX)] {
            assert_eq!(launch_location(preference, no_downloads), EntryId::Home);
        }
    }

    #[test]
    fn launch_to_downloads_uses_the_resolved_path_or_home() {
        let redirected = PathBuf::from(r"D:\Downloads");
        assert_eq!(
            launch_location(Some(3), || Some(redirected.clone())),
            EntryId::from(redirected)
        );
        assert_eq!(launch_location(Some(3), || None), EntryId::Home);
    }
}

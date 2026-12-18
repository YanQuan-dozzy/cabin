//! 桌面命名空间的只读枚举：「显示所有文件夹」把导航窗格镜像成桌面。
//!
//! 原生打开「查看 → 导航窗格 → 显示所有文件夹」后，导航树里冒出来的是**桌面上的东西**：
//! 用户文件夹、库、控制面板、回收站、网络位置、第三方同步客户端挂的根，以及用户自己放在
//! 桌面上的目录。这份清单随机器而变（装了 OneDrive 就多一项，改了库就跟着变），照抄固定
//! 列表在任何一台机器上都对不上，所以直接枚举 `shell:Desktop` 的子项。
//!
//! 两个必须记住的细节：
//!
//! 1. 桌面上的「库」「用户文件夹」是**隐藏项**，枚举要带 `SHCONTF_INCLUDEHIDDEN`，
//!    否则镜像出来只剩控制面板和回收站，看起来像坏了；
//! 2. 只取目录（`SHCONTF_FOLDERS`）：桌面上真实存在的 `.lnk`、文档不是导航节点，
//!    原生的「显示所有文件夹」也不会把它们列进导航窗格。

use std::ffi::c_void;
use std::path::PathBuf;

use cabin_core::id::{EntryId, Pidl};
use cabin_core::ports::{DesktopPlace, PortError, PortResult};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFObject, IEnumIDList, IShellFolder, IShellItem2, SHCreateItemWithParent, SHCONTF_FOLDERS,
    SHCONTF_INCLUDEHIDDEN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
};
use windows::core::Interface;

use crate::{com, pidl};

pub(crate) fn read() -> PortResult<Vec<DesktopPlace>> {
    let id = com::resolve("shell:Desktop")?;
    let item = com::item(&id)?;
    let parent_bytes = com::pidl_bytes(&id)?;
    let parent = pidl::OwnedPidl::new(&parent_bytes)?;
    // SAFETY: `item` 在 STA 线程上有效；`BHID_SFObject` 返回的 IShellFolder 由 COM 管理引用计数。
    let folder: IShellFolder =
        unsafe { item.BindToHandler(None::<&IBindCtx>, &BHID_SFObject) }.map_err(com::map_error)?;

    let mut enumer: Option<IEnumIDList> = None;
    let flags = (SHCONTF_FOLDERS.0 | SHCONTF_INCLUDEHIDDEN.0) as u32;
    // SAFETY: 标准 EnumObjects 调用；`enumer` 出参由我们持有。
    let hr = unsafe { folder.EnumObjects(HWND::default(), flags, &mut enumer) };
    com::check(hr, "EnumObjects")?;
    let enumer = enumer.ok_or(PortError::NotFound)?;

    let mut items = Vec::new();
    loop {
        let mut raw: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: 一次取一项；raw 由 COM 分配，下面释放。
        let hr = unsafe { enumer.Next(std::slice::from_mut(&mut raw), None) };
        // S_OK = 0；S_FALSE / 失败都表示没有更多项。
        if hr.0 != 0 || raw.is_null() {
            break;
        }
        // SAFETY: raw 是本轮枚举返回的相对 PIDL，读取时父项与相对 PIDL 都仍有效。
        let place = unsafe { read_place(&folder, &parent, &parent_bytes, raw) };
        // SAFETY: raw 由 IEnumIDList 分配，必须用 CoTaskMemFree 释放。
        unsafe { CoTaskMemFree(Some(raw as *const c_void)) };
        if let Some(place) = place {
            items.push(place);
        }
    }
    Ok(items)
}

/// # Safety
/// `relative` 必须是 `folder` 返回的相对 PIDL，`parent` 及 `parent_bytes` 为同一父项。
unsafe fn read_place(
    folder: &IShellFolder,
    parent: &pidl::OwnedPidl,
    parent_bytes: &[u8],
    relative: *const ITEMIDLIST,
) -> Option<DesktopPlace> {
    // SAFETY: 父 IShellFolder 和两段 PIDL 由调用方保证对应且有效。
    let child =
        unsafe { SHCreateItemWithParent(Some(parent.as_ptr()), Some(folder), relative) }.ok()?;
    let path = com::display_name(&child, SIGDN_FILESYSPATH)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    // 解析名兼作两件事：命名空间项的导航目标，以及与固定行去重的身份。
    // 用户文件夹这类真实目录的解析名就是路径，不当命名空间用。
    let namespace = com::display_name(&child, SIGDN_DESKTOPABSOLUTEPARSING)
        .filter(|name| name.trim_start_matches("shell:").starts_with("::"));
    let name = com::display_name(&child, SIGDN_NORMALDISPLAY)
        .or_else(|| {
            path.as_deref().map(|path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            })
        })
        .or_else(|| namespace.clone())?;

    // SAFETY: relative 在本函数返回前仍由枚举调用方持有。
    let bytes = unsafe { pidl::to_bytes(relative) };
    let pidl_location = (bytes.len() > 2)
        .then(|| EntryId::from_pidl(Pidl::from_bytes(pidl::combine(parent_bytes, &bytes))));
    // 本地目录用路径身份：它才走得了目录监听、首屏快照与列设置。
    let location = match (path.clone(), pidl_location) {
        (Some(path), _) => EntryId::from(path),
        (None, Some(id)) => id,
        (None, None) => return None,
    };
    // 同步根与存储提供方属性决定「显示所有文件夹」镜像里要不要画这一项。
    let cloud = child.cast::<IShellItem2>().ok()
        .map(|item| crate::cloud::traits(&item, path.as_deref()))
        .unwrap_or_default();
    Some(DesktopPlace {
        name,
        path,
        namespace,
        location,
        cloud,
    })
}

#[cfg(test)]
mod tests {
    /// 真机枚举一次：允许为空（精简系统镜像、纯离线账户），但每一项必须能导航。
    #[test]
    fn reads_the_desktop_namespace_without_empty_entries() {
        let host = crate::ShellHost::spawn().expect("Shell 线程应能启动");
        let places = host
            .desktop_places()
            .unwrap_or_else(|error| panic!("桌面命名空间应能枚举：{error:?}"));
        for place in &places {
            assert!(!place.name.trim().is_empty(), "名字不该为空");
            assert!(
                place.path.is_some() || place.namespace.is_some(),
                "每一项都要有路径或解析名：{place:?}"
            );
            if let Some(path) = &place.path {
                assert!(path.is_absolute(), "路径应当是绝对路径：{path:?}");
            }
        }
        // 控制面板、回收站、用户文件夹都是桌面上的常驻项，正常系统里不该一个都没有。
        if places.is_empty() {
            println!("跳过：本机桌面命名空间为空");
        }
    }
}

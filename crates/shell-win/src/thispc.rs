//! 「此电脑」命名空间的只读枚举。
//!
//! 为什么不自己拼「已知文件夹 + 盘符」：原生此电脑的内容由 Shell 命名空间决定——哪些已知
//! 文件夹存在、是否被用户从「此电脑」里移除、显示成什么名字、排在什么位置，都随机器而变。
//! 例如 Win10 22H2 默认有「3D 对象」和用户文件夹分组，Win11 24H2 默认只有「设备和驱动器」。
//! 照抄一个固定列表在任何一台机器上都可能和原生对不上。

use std::ffi::c_void;
use std::path::{Component, Path, PathBuf, Prefix};

use cabin_core::id::{EntryId, Pidl};
use cabin_core::ports::{PortError, PortResult, ThisPcKind, ThisPcPlace};
use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::EnhancedStorage::PKEY_Comment;
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFObject, IEnumIDList, IShellFolder, IShellItem2, SHCreateItemWithParent, SHGetDataFromIDListW,
    SHCONTF_FOLDERS, SHCONTF_NONFOLDERS, SHDESCRIPTIONID, SHDID_COMPUTER_SHAREDDOCS,
    SHDID_FS_DIRECTORY, SHGDFIL_DESCRIPTIONID, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH,
    SIGDN_NORMALDISPLAY,
};

use crate::{com, media_server, pidl};

pub(crate) fn read() -> PortResult<Vec<ThisPcPlace>> {
    let id = com::resolve("shell:MyComputerFolder")?;
    let item = com::item(&id)?;
    let parent_bytes = com::pidl_bytes(&id)?;
    let parent = pidl::OwnedPidl::new(&parent_bytes)?;
    // SAFETY: `item` 在 STA 线程上有效；`BHID_SFObject` 返回的 IShellFolder 由 COM 管理引用计数。
    let folder: IShellFolder =
        unsafe { item.BindToHandler(None::<&IBindCtx>, &BHID_SFObject) }.map_err(com::map_error)?;

    let mut enumer: Option<IEnumIDList> = None;
    // 某些第三方命名空间入口只提供打开命令，枚举时也要保留这些非文件夹项。
    let flags = (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0) as u32;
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

        // SAFETY: raw 是本轮枚举返回的相对 PIDL，读取信息时父项和相对 PIDL 都仍有效。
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
) -> Option<ThisPcPlace> {
    // SAFETY: 父 IShellFolder 和两段 PIDL 由调用方保证对应且有效。
    let child =
        unsafe { SHCreateItemWithParent(Some(parent.as_ptr()), Some(folder), relative) }.ok()?;
    let path = com::display_name(&child, SIGDN_FILESYSPATH)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let name = com::display_name(&child, SIGDN_NORMALDISPLAY)
        .or_else(|| {
            path.as_deref().map(|path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            })
        })
        .or_else(|| com::display_name(&child, SIGDN_DESKTOPABSOLUTEPARSING))?;

    // Explorer 按命名空间注册的 DescriptionID 分组。云盘可同时暴露文件系统路径，
    // 所以只能用路径判断它是不是盘符根，不能用路径判断它是不是普通文件夹。
    let mut description = SHDESCRIPTIONID::default();
    // SAFETY: relative 属于 folder，输出缓冲区正好能容纳 SHDESCRIPTIONID。
    let has_description = unsafe {
        SHGetDataFromIDListW(
            folder,
            relative,
            SHGDFIL_DESCRIPTIONID,
            std::ptr::from_mut(&mut description).cast(),
            std::mem::size_of::<SHDESCRIPTIONID>() as i32,
        )
    }
    .is_ok();
    let description = (has_description && description.dwDescriptionId != 0)
        .then_some(description.dwDescriptionId);
    let drive = path.as_deref().and_then(drive_letter);
    let kind = place_kind(description, path.is_some(), drive.is_some());
    // SAFETY: relative 在本函数返回前仍由枚举调用方持有。
    let bytes = unsafe { pidl::to_bytes(relative) };
    let namespace = (bytes.len() > 2)
        .then(|| EntryId::from_pidl(Pidl::from_bytes(pidl::combine(parent_bytes, &bytes))));
    // 云存储属性来自系统：同步根（CfAPI）或存储提供方命名空间，不按名字判断。
    // 要在 `path` 被移进 `location` 之前算。
    let cloud = child.cast::<IShellItem2>().ok()
        .map(|item| crate::cloud::traits(&item, path.as_deref()))
        .unwrap_or_default();
    let location = if let Some(drive) = drive {
        // 本地卷容量快路径用普通盘符路径，即使 Shell 返回了 verbatim 形式也能匹配。
        EntryId::from(PathBuf::from(format!(
            "{}:\\",
            char::from(drive.to_ascii_uppercase()),
        )))
    } else if let Some(path) = path {
        EntryId::from(path)
    } else {
        namespace.clone()?
    };
    let icon_location = namespace.unwrap_or_else(|| location.clone());
    let can_disconnect_media = kind == ThisPcKind::Device
        && drive.is_none()
        && media_server::can_disconnect(&child, &icon_location);
    // 设备说明由扩展自己提供。不要从显示名拼「双击运行」，MTP 和同步目录也属于这一组。
    let tile_description = if kind == ThisPcKind::Device && drive.is_none() {
        child.cast::<IShellItem2>().ok()
            .and_then(|item| crate::props::string_prop(&item, &PKEY_Comment))
            .and_then(|text| device_description(&name, &text))
    } else {
        None
    };
    Some(ThisPcPlace {
        name,
        location,
        icon_location,
        kind,
        tile_description,
        can_disconnect_media,
        cloud,
    })
}

fn device_description(name: &str, text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && *line != name)
        .map(str::to_owned)
}

fn drive_letter(path: &Path) -> Option<u8> {
    let mut components = path.components();
    match (components.next(), components.next(), components.next()) {
        (Some(Component::Prefix(prefix)), Some(Component::RootDir), None) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter),
            _ => None,
        },
        _ => None,
    }
}

fn place_kind(description: Option<u32>, has_path: bool, drive_root: bool) -> ThisPcKind {
    let folder = match description {
        Some(id) => id == SHDID_FS_DIRECTORY.0 as u32 || id == SHDID_COMPUTER_SHAREDDOCS.0 as u32,
        None => has_path,
    };
    if folder && !drive_root {
        ThisPcKind::Folder
    } else {
        ThisPcKind::Device
    }
}

#[cfg(test)]
mod tests {
    use cabin_core::ports::ShellPort;
    use windows::Win32::UI::Shell::{SHDID_COMPUTER_OTHER, SHDID_MOBILE_DEVICE};

    use super::*;

    #[test]
    fn device_description_uses_one_non_duplicate_line() {
        assert_eq!(device_description("云盘", " 云盘 \r\n  "), None);
        assert_eq!(device_description("云盘", "云盘\r\n 双击运行云盘 \n更多").as_deref(), Some("双击运行云盘"));
    }

    #[test]
    fn this_pc_kind_uses_shell_description_before_path_fallback() {
        assert_eq!(
            place_kind(Some(SHDID_COMPUTER_OTHER.0 as u32), true, false),
            ThisPcKind::Device,
        );
        assert_eq!(
            place_kind(Some(SHDID_MOBILE_DEVICE.0 as u32), false, false),
            ThisPcKind::Device,
        );
        assert_eq!(
            place_kind(Some(SHDID_COMPUTER_SHAREDDOCS.0 as u32), true, false),
            ThisPcKind::Folder,
        );
        assert_eq!(place_kind(None, true, false), ThisPcKind::Folder);
        assert_eq!(place_kind(None, false, false), ThisPcKind::Device);
        assert_eq!(place_kind(None, true, true), ThisPcKind::Device);
    }

    #[test]
    fn reads_the_this_pc_namespace() {
        let host = crate::ShellHost::spawn().expect("Shell 线程应能启动");
        let items = host
            .this_pc()
            .unwrap_or_else(|error| panic!("此电脑应能枚举：{error:?}"));

        for item in &items {
            assert!(!item.name.is_empty(), "名字不该为空");
            match &item.location {
                EntryId::Path(path) => assert!(path.is_absolute(), "路径应当是绝对路径：{path:?}"),
                EntryId::Pidl(pidl) => {
                    assert!(pidl.as_bytes().len() > 2 && pidl.as_bytes().ends_with(&[0, 0]));
                }
                other => panic!("此电脑子项应当有 Shell 位置：{other:?}"),
            }
        }
        // 空列表是允许的（极端精简的系统镜像），但名字与位置的约束必须成立。
        if items.is_empty() {
            println!("跳过：本机此电脑命名空间为空");
        }
    }
}

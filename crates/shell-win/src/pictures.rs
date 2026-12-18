//! 图片工具使用当前系统的编辑关联与内置图片旋转处理器。

use std::fs::Metadata;

use cabin_core::folder_kind::is_picture_name;
use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{ERROR_SUCCESS, S_FALSE};
use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_COMMAND, AssocQueryStringW};
use windows::core::{PCWSTR, w};

use crate::context_menu::PictureMenu;
use crate::is_local_file_path;

/// 当前文件支持的图片工具命令。
#[derive(Clone, Copy, Debug, Default)]
pub struct PictureCapabilities {
    pub rotate_left: bool,
    pub rotate_right: bool,
    pub edit: bool,
}

/// 图片工具的旋转方向。
#[derive(Clone, Copy, Debug)]
pub enum PictureRotation {
    Left,
    Right,
}

/// 在 Shell STA 上查询文件关联和系统处理器为该图片提供的命令状态。
pub(super) fn capabilities(id: &EntryId) -> PictureCapabilities {
    let Some((extension, metadata)) = local_picture(id) else {
        return PictureCapabilities::default();
    };
    let edit = has_edit_verb(&extension);
    let rotation = if !metadata.permissions().readonly() && has_rotation_handler(&extension) {
        PictureMenu::query(id).ok()
    } else {
        None
    };
    PictureCapabilities {
        rotate_left: rotation.as_ref().is_some_and(|menu| menu.left.is_some()),
        rotate_right: rotation.as_ref().is_some_and(|menu| menu.right.is_some()),
        edit,
    }
}

/// 每次执行前重新查询，以适应文件属性或处理器注册在选中之后发生的变化。
pub(super) fn rotate(id: &EntryId, direction: PictureRotation) -> PortResult<()> {
    const UNAVAILABLE: PortError = PortError::Unsupported("系统旋转命令不支持此图片");
    let (extension, metadata) = local_picture(id).ok_or(UNAVAILABLE)?;
    if metadata.permissions().readonly() || !has_rotation_handler(&extension) {
        return Err(UNAVAILABLE);
    }
    let menu = PictureMenu::query(id)?;
    let command = match direction {
        PictureRotation::Left => menu.left,
        PictureRotation::Right => menu.right,
    };
    menu.invoke(command.ok_or(UNAVAILABLE)?)
}

fn local_picture(id: &EntryId) -> Option<(String, Metadata)> {
    let path = id.as_path()?;
    if !is_picture_name(&path.file_name()?.to_string_lossy()) || !is_local_file_path(path) {
        return None;
    }
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some((format!(".{}", path.extension()?.to_str()?), metadata))
}

fn has_edit_verb(extension: &str) -> bool {
    let extension: Vec<_> = extension.encode_utf16().chain(Some(0)).collect();
    let mut length = 0;
    // SAFETY: 参数为带 NUL 的字符串。只查询命令长度时，S_FALSE 表示找到了关联。
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_COMMAND,
            PCWSTR(extension.as_ptr()),
            w!("edit"),
            None,
            &mut length,
        )
    };
    result == S_FALSE && length > 1
}

fn has_rotation_handler(extension: &str) -> bool {
    const ID: &str = "{FFE2A43C-56B9-4BF5-9A79-CC6D4285608A}";
    // 系统只给部分图片格式注册旋转命令，按参考项目核对内置处理器的 CLSID。
    let key = format!("SystemFileAssociations\\{extension}\\shellex\\ContextMenuHandlers\\ShellImagePreview");
    let key: Vec<_> = key.encode_utf16().chain(Some(0)).collect();
    let mut value = [0u16; ID.len() + 1];
    let mut bytes = std::mem::size_of_val(&value) as u32;
    // SAFETY: key 是带 NUL 的 UTF-16 子键，目标缓冲按字节传递实际容量。
    let result = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            PCWSTR(key.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    result == ERROR_SUCCESS && String::from_utf16_lossy(&value[..ID.len()]).eq_ignore_ascii_case(ID)
}

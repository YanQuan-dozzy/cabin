//! 文件属性位：目前只有「隐藏所选项目」用到。
//!
//! 为什么不用 `IFileOperation`：它没有"改属性"的动作。Shell 里改属性就是
//! `GetFileAttributesW` + `SetFileAttributesW` 两步，重点是**只改目标那一位**——
//! `SetFileAttributesW` 会把传入的完整集合当成新属性，直接写 `FILE_ATTRIBUTE_HIDDEN`
//! 会把目录变成文件、把只读 / 系统 / 存档位全抹掉。

use std::path::Path;

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use cabin_core::undo::AttributeChange;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_FLAGS_AND_ATTRIBUTES, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
    SetFileAttributesW,
};
use windows::core::HSTRING;

/// 把 `items` 的隐藏位设为 `hidden`，返回成功的数量。
///
/// 只处理本地路径：虚拟位置（MTP / 压缩包）没有文件系统属性。
pub(crate) fn set_hidden(items: &[EntryId], hidden: bool) -> PortResult<usize> {
    let (set, clear) = if hidden {
        (FILE_ATTRIBUTE_HIDDEN.0, 0)
    } else {
        (0, FILE_ATTRIBUTE_HIDDEN.0)
    };
    set_bits(items, set, clear)
}

/// 按位设置 / 清除属性，返回成功的数量。
///
/// 批量规则里的「属性」动作走这里：`set` 与 `clear` 可以同时给出（例如「设为只读、
/// 清除隐藏」），但每个文件仍然只写一次，不会把别的位顺手抹掉。
pub(crate) fn set_bits(items: &[EntryId], set: u32, clear: u32) -> PortResult<usize> {
    let mut changed = 0usize;
    let mut last_error = None;
    for item in items {
        let Some(path) = item.as_path() else {
            continue;
        };
        match set_one(path, set, clear) {
            Ok(()) => changed += 1,
            Err(error) => last_error = Some(error),
        }
    }
    if changed == 0 {
        return Err(last_error.unwrap_or(PortError::Unsupported("虚拟位置没有文件属性")));
    }
    Ok(changed)
}

/// 撤销 / 重做一批属性修改。`redo` 为真时写回 after 状态，否则恢复 before 状态。
pub(crate) fn apply_changes(changes: &[AttributeChange], redo: bool) -> PortResult<()> {
    let mut last_error = None;
    for change in changes {
        let (set, clear) = change.masks(redo);
        if set == 0 && clear == 0 {
            continue;
        }
        if let Err(error) = set_one(&change.path, set, clear) {
            last_error = Some(error);
        }
    }
    match last_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn set_one(path: &Path, set: u32, clear: u32) -> PortResult<()> {
    let text = HSTRING::from(path.to_string_lossy().as_ref());
    // SAFETY: text 在调用期间存活；只读属性。
    let current = unsafe { GetFileAttributesW(&text) };
    if current == INVALID_FILE_ATTRIBUTES {
        return Err(PortError::NotFound);
    }
    let updated = (current | set) & !clear;
    if updated == current {
        return Ok(());
    }
    // SAFETY: 同一个路径、完整的属性集合（只改了请求的位）。
    unsafe { SetFileAttributesW(&text, FILE_FLAGS_AND_ATTRIBUTES(updated)) }
        .map_err(|error| PortError::Io(format!("设置文件属性失败：{error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn toggles_only_the_hidden_bit() {
        let dir = std::env::temp_dir().join(format!("cabin-attrs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        let file = dir.join("target.txt");
        std::fs::write(&file, b"x").expect("写文件");
        // 先给一个只读位，验证它不会被顺手抹掉。
        let mut perms = std::fs::metadata(&file).expect("读元数据").permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&file, perms).expect("设只读");

        let id = EntryId::from_path(Arc::from(file.as_path()));
        set_hidden(std::slice::from_ref(&id), true).expect("设为隐藏应成功");
        let attrs = read(&file);
        assert!(attrs & FILE_ATTRIBUTE_HIDDEN.0 != 0, "隐藏位没设上");
        assert!(
            attrs & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY.0 != 0,
            "不能顺手抹掉只读位"
        );

        set_hidden(&[id], false).expect("取消隐藏应成功");
        assert_eq!(read(&file) & FILE_ATTRIBUTE_HIDDEN.0, 0);

        // 清掉只读位才能删除。
        let mut perms = std::fs::metadata(&file).expect("读元数据").permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&file, perms).ok();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_reports_not_found() {
        let id = EntryId::from_path(Arc::from(Path::new(r"C:\no-such-cabin-file-7c1f")));
        let error = set_hidden(&[id], true).unwrap_err();
        assert!(matches!(error, PortError::NotFound), "{error:?}");
    }

    fn read(path: &Path) -> u32 {
        let text = HSTRING::from(path.to_string_lossy().as_ref());
        // SAFETY: 只读属性，路径存活。
        unsafe { GetFileAttributesW(&text) }
    }
}

//! 回收站：还原与清空。
//!
//! 还原时使用 `System.Recycle.DeletedFrom` 记录的原目录，名称由命名空间项提供。
//! 目标位置已被占用时由 `IFileOperation` 走标准的冲突处理（保留两者 / 覆盖）。
//!
//! 清空用 `SHEmptyRecycleBinW`：它负责每卷的 `$Recycle.Bin`，比自己删目录安全得多
//! （权限、其他用户 SID 目录、跨卷都要处理）。
//!
//! 都只能在 Shell STA 线程上调用。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use cabin_core::id::EntryId;
use cabin_core::ports::{CancelToken, PortError, PortResult};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, IFileOperationProgressSink, IShellItem, IShellItem2, SHERB_NOCONFIRMATION,
    SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW,
};
use windows::core::{Interface, PCWSTR};

use crate::{com, fileop};

/// `System.Recycle.DeletedFrom` 的规范名：回收站项的原位置。
const DELETED_FROM: &str = "System.Recycle.DeletedFrom";

/// 把选中的回收站项移回原位置，返回成功还原的数量。
pub(crate) fn restore(owner: isize, items: &[EntryId]) -> PortResult<usize> {
    if items.is_empty() {
        return Err(PortError::NotFound);
    }
    let operation = fileop::create_operation_inner(owner, FILEOPERATION_FLAGS::default())?;

    let key = deleted_from_key()?;
    let mut queued = 0usize;
    for item in items {
        let source: IShellItem = com::item(item)?;
        let item2: IShellItem2 = source.cast().map_err(com::map_error)?;
        let Some(origin) = deleted_from(&item2, &key) else {
            // 没有原位置属性（不是回收站项，或属性被清掉）——跳过而不是整批失败。
            continue;
        };
        // DeletedFrom 是「原位置」目录，盘根也有效。再取 parent 会多退一级。
        let destination: IShellItem = com::item(&EntryId::from_path(origin.as_path()))?;
        // SAFETY: 两项都在 STA 线程上有效；新名字传 null，冲突交给 Shell。
        unsafe {
            operation
                .MoveItem(
                    &source,
                    &destination,
                    PCWSTR::null(),
                    None::<&IFileOperationProgressSink>,
                )
                .map_err(com::map_error)?;
        }
        queued += 1;
    }

    if queued == 0 {
        return Err(PortError::Unsupported("这些项目没有记录原位置"));
    }
    fileop::finish_operation(&operation)?;
    Ok(queued)
}

/// 回收站命名空间。**不要**直接扫 `$Recycle.Bin` 目录：那样拿到的是 `$R` 临时名，
/// 即使读到属性，`MoveItem` 回原目录时名字仍可能变成 `$RXXXXXX.txt`。走命名空间项
/// 才带原始显示名，`MoveItem` 与资源管理器的「还原」是同一语义。
const RECYCLE_NAMESPACE: &str = "shell:RecycleBinFolder";

/// 撤销「删除到回收站」：按原路径把项找回来，返回还原数量。
///
/// 为什么按 `System.Recycle.DeletedFrom` 匹配，而不是让 UI 记住回收站项：
/// 项 id 在删除前不可知，同名文件还可以被删多次。这里枚举回收站命名空间，
/// 读属性后与原路径一对一匹配；同一路径有多个历史版本时取删除时间最新的那个
/// （撤销栈只存在于本次会话，最近一次删除就是刚发生的那一次）。
pub(crate) fn restore_deleted(owner: isize, items: &[EntryId]) -> PortResult<usize> {
    let wanted: Vec<PathBuf> = items
        .iter()
        .filter_map(|item| item.as_path().map(Path::to_path_buf))
        .collect();
    if wanted.is_empty() {
        return Err(PortError::NotFound);
    }
    let bin = com::resolve(RECYCLE_NAMESPACE)?;
    let entries = com::enumerate(&bin, &CancelToken::new())?;
    let key = deleted_from_key()?;
    let date_key = deleted_date_key()?;
    let candidates: Vec<Candidate> = entries
        .iter()
        .filter_map(|entry| {
            let item: IShellItem = com::item(&entry.id).ok()?;
            let item2: IShellItem2 = item.cast().ok()?;
            // 撤销栈记完整路径，DeletedFrom 只含目录，需拼回这一项的名称再比较。
            let origin = deleted_from(&item2, &key)?.join(entry.name());
            Some(Candidate {
                id: entry.id.clone(),
                origin,
                deleted: deletion_time(&item2, &date_key),
            })
        })
        .collect();

    let matches = match_origins(&wanted, &candidates);
    if matches.is_empty() {
        return Err(PortError::Unsupported("回收站里找不到这些项目"));
    }

    let operation = fileop::create_operation_inner(owner, FILEOPERATION_FLAGS::default())?;

    let mut queued = 0usize;
    for (_, candidate) in &matches {
        let candidate = &candidates[*candidate];
        let Some(parent) = candidate.origin.parent() else {
            continue;
        };
        let source = com::item(&candidate.id)?;
        let destination = com::item(&EntryId::from_path(Arc::from(parent)))?;
        // SAFETY: 两项都在 STA 线程上有效；新名字传 null（沿用原名）。
        unsafe {
            operation
                .MoveItem(
                    &source,
                    &destination,
                    PCWSTR::null(),
                    None::<&IFileOperationProgressSink>,
                )
                .map_err(com::map_error)?;
        }
        queued += 1;
    }

    if queued == 0 {
        return Err(PortError::Unsupported("回收站里找不到这些项目"));
    }
    fileop::finish_operation(&operation)?;
    Ok(queued)
}

/// 回收站里一个可还原的项。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    /// 回收站命名空间里的项 id（不是 `$R` 路径）。
    id: EntryId,
    /// 原目录与项名组成的完整路径。
    origin: PathBuf,
    /// 删除时间（`System.Recycle.DateDeleted`）。同一原路径被删过多次时挑最近一次。
    deleted: Option<SystemTime>,
}

/// 原路径与候选的一对一匹配：`(wanted 下标, candidate 下标)`。
///
/// 同一原路径可能对应多个历史版本，按删除时间取最新；每个候选只能用一次，
/// 否则一次撤销会把同一个回收站项移两次（第二次必然失败）。
fn match_origins(wanted: &[PathBuf], candidates: &[Candidate]) -> Vec<(usize, usize)> {
    let mut used = vec![false; candidates.len()];
    let mut matches = Vec::new();
    for (wanted_index, path) in wanted.iter().enumerate() {
        let best = candidates
            .iter()
            .enumerate()
            .filter(|(index, candidate)| !used[*index] && same_path(&candidate.origin, path))
            .max_by_key(|(_, candidate)| candidate.deleted)
            .map(|(index, _)| index);
        if let Some(index) = best {
            used[index] = true;
            matches.push((wanted_index, index));
        }
    }
    matches
}

/// Windows 路径比较：忽略大小写（`DeletedFrom` 的盘符大小写与用户输入未必一致）。
fn same_path(left: &Path, right: &Path) -> bool {
    left.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
}

/// `System.Recycle.DateDeleted` 的属性键。
fn deleted_date_key() -> PortResult<PROPERTYKEY> {
    let name = wide("System.Recycle.DateDeleted");
    let mut key = PROPERTYKEY::default();
    // SAFETY: name 在调用期间存活；key 是出参。
    unsafe { PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut key) }.map_err(com::map_error)?;
    Ok(key)
}

fn deletion_time(item: &IShellItem2, key: &PROPERTYKEY) -> Option<SystemTime> {
    // SAFETY: item 有效；key 由 `deleted_date_key` 解析得到。
    let raw = unsafe { item.GetFileTime(key) }.ok()?;
    filetime_to_system_time(raw)
}

/// FILETIME（1601 起的 100ns 计数）→ `SystemTime`。
///
/// 单纯用于"哪个更近"的比较；系统时间被调到 1601 之前时返回 `None`，让这一项排最后。
fn filetime_to_system_time(raw: windows::Win32::Foundation::FILETIME) -> Option<SystemTime> {
    /// 1601-01-01 到 1970-01-01 的 100ns 计数。
    const EPOCH_DIFF: u64 = 116_444_736_000_000_000;
    let ticks = (u64::from(raw.dwHighDateTime) << 32) | u64::from(raw.dwLowDateTime);
    let since_epoch = ticks.checked_sub(EPOCH_DIFF)?;
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(since_epoch.checked_mul(100)?))
}

/// 清空回收站。确认框由 UI 自绘，所以这里不弹系统确认。
pub(crate) fn empty() -> PortResult<()> {
    let flags = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
    // SAFETY: 三个参数都允许为空；清空是系统调用，不需要 COM。
    unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), flags) }
        .map_err(|error| PortError::shell(error.code().0, format!("清空回收站：{error}")))
}

fn deleted_from_key() -> PortResult<PROPERTYKEY> {
    let name = wide(DELETED_FROM);
    let mut key = PROPERTYKEY::default();
    // SAFETY: name 在调用期间存活；key 是出参。
    unsafe { PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut key) }.map_err(com::map_error)?;
    Ok(key)
}

fn deleted_from(item: &IShellItem2, key: &PROPERTYKEY) -> Option<PathBuf> {
    // SAFETY: item 有效；返回的字符串由任务分配器持有，下面成对释放。
    let raw = unsafe { item.GetString(key) }.ok()?;
    // SAFETY: GetString 保证可读到结尾 0。
    let text = unsafe { raw.to_string() }.ok();
    // SAFETY: 与 GetString 的分配约定配对，只释放一次。
    unsafe { CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void)) };
    text.filter(|path| !path.is_empty()).map(PathBuf::from)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleted_from_key_resolves_on_this_system() {
        // `PSGetPropertyKeyFromName` 走 COM 的任务分配器，测试线程要先初始化。
        let _apartment = crate::picker::ComApartment::init().expect("COM 应能初始化");
        // 属性名写错会在这里立刻暴露；它不需要真的有一个回收站项。
        let key = deleted_from_key().expect("System.Recycle.DeletedFrom 应能解析");
        assert_ne!(key.pid, 0);
    }

    /// 清空回收站**不写测试**：它会真的删掉用户回收站里的东西。
    /// `empty()` 的调用链在人工验收里点一次即可，不用自动化去冒这个风险。
    #[test]
    fn restore_needs_at_least_one_item() {
        let error = restore(0, &[]).unwrap_err();
        assert!(matches!(error, PortError::NotFound));
    }

    fn candidate(name: &str, origin: &str, modified: u64) -> Candidate {
        Candidate {
            id: EntryId::from_path(Arc::from(Path::new(name))),
            origin: PathBuf::from(origin),
            deleted: Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(modified)),
        }
    }

    #[test]
    fn matches_original_paths_ignoring_case() {
        let wanted = vec![PathBuf::from("C:/Users/me/a.txt")];
        let candidates = vec![candidate(
            "C:/$Recycle.Bin/S-1/$RAAA.txt",
            "c:/users/ME/A.TXT",
            10,
        )];
        assert_eq!(match_origins(&wanted, &candidates), vec![(0, 0)]);
    }

    #[test]
    fn newest_version_wins_and_candidates_are_not_reused() {
        let wanted = vec![PathBuf::from("C:/a/same.txt")];
        let candidates = vec![
            candidate("C:/$Recycle.Bin/S-1/$R111.txt", "C:/a/same.txt", 10),
            candidate("C:/$Recycle.Bin/S-1/$R222.txt", "C:/a/same.txt", 30),
        ];
        assert_eq!(match_origins(&wanted, &candidates), vec![(0, 1)]);

        // 同一路径被删过两次：两条撤销记录各拿一个不同的候选，不会重复移同一个 `$R`。
        let wanted = vec![PathBuf::from("C:/a/same.txt"), PathBuf::from("C:/a/same.txt")];
        assert_eq!(match_origins(&wanted, &candidates), vec![(0, 1), (1, 0)]);
    }

    #[test]
    fn unmatched_paths_are_simply_absent() {
        let wanted = vec![PathBuf::from("C:/a/gone.txt")];
        let candidates = vec![candidate(
            "C:/$Recycle.Bin/S-1/$R111.txt",
            "C:/a/other.txt",
            10,
        )];
        assert!(match_origins(&wanted, &candidates).is_empty());
    }

    #[test]
    fn filetime_converts_to_system_time() {
        // 1970-01-01 恰好等于 epoch 差值。
        let ticks: u64 = 116_444_736_000_000_000;
        assert_eq!(
            filetime_to_system_time(windows::Win32::Foundation::FILETIME {
                dwLowDateTime: ticks as u32,
                dwHighDateTime: (ticks >> 32) as u32,
            }),
            Some(std::time::UNIX_EPOCH)
        );
        // 0（未设置）与 1601 之前的计数都视为"不知道"。
        assert_eq!(
            filetime_to_system_time(windows::Win32::Foundation::FILETIME::default()),
            None
        );
    }

    #[test]
    fn recycle_namespace_resolves() {
        let _apartment = crate::picker::ComApartment::init().expect("COM 应能初始化");
        let bin = crate::com::resolve(RECYCLE_NAMESPACE).expect("回收站命名空间应能解析");
        // 专属变体让 core 能判出 `FolderKind::RecycleBin`；平台层再用已知文件夹 PIDL 枚举。
        assert_eq!(bin, EntryId::RecycleBin);
    }
}

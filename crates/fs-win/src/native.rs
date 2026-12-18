//! 批量目录枚举（`GetFileInformationByHandleEx` / `FileIdBothDirectoryInfo`）。
//!
//! 移植自 ZSDesk（MIT）`crates/zsdesk-app/src/fast_search/native_scan.rs`，
//! Copyright (c) 2026 ZSDesk contributors，许可证见 `crates/fs-win/THIRD-PARTY-NOTICES.md`。
//!
//! 相对 `std::fs::read_dir` 的差别：一次系统调用拿回**文件引用号**、大小、修改时间与属性。
//! USN 索引必须用文件引用号做身份（rename 不变），`ReadDir` 拿不到；另外批量缓冲
//! 比逐项 `FindNextFile` 少一轮调用。这不是 UI 目录枚举的替代品——`crate::enumerate_dir`
//! 仍然负责 `Entry` 模型与 Shell 语义，这里只服务索引。

use std::ffi::OsString;
use std::mem::offset_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx, BY_HANDLE_FILE_INFORMATION,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};

use crate::usn::Result;

pub const REPARSE: u32 = 0x400;

/// 一条目录项。`id` 来自 NTFS 文件引用号；`modified` / `created` 是原始 `FILETIME`，
/// 不是 `SystemTime`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: u64,
    pub name: OsString,
    pub attributes: u32,
    pub size: u64,
    pub modified: u64,
    /// 创建时间。`FileIdBothDirectoryInfo` 顺带返回，零额外调用。
    pub created: u64,
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 句柄由本结构独占，Drop 只执行一次。
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open(path: &std::path::Path, access: u32) -> Result<Handle> {
    let text: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `text` 是以 NUL 结尾的 UTF-16 路径，存活到调用返回。
    let handle = unsafe {
        CreateFileW(
            PCWSTR(text.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(|error| format!("无法打开 {}：{error}", path.display()))?;
    Ok(Handle(handle))
}

/// `(卷序列号, 文件引用号, 文件属性)`。索引用它校验卷身份没有变。
pub fn identity(path: &std::path::Path) -> Result<(u32, u64, u32)> {
    let handle = open(path, FILE_READ_ATTRIBUTES.0)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: 句柄有效，`info` 是本栈帧内的可写结构。
    unsafe { GetFileInformationByHandle(handle.0, &mut info) }
        .map_err(|error| format!("无法读取 {} 的文件身份：{error}", path.display()))?;
    Ok((
        info.dwVolumeSerialNumber,
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        info.dwFileAttributes,
    ))
}

/// 路径所在的整卷根目录（`C:\`）。相对路径、UNC、虚拟位置返回 `None`。
pub fn volume_root(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut components = path.components();
    let prefix = components.next()?;
    let std::path::Component::Prefix(prefix) = prefix else {
        return None;
    };
    match prefix.kind() {
        std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) => {
            Some(std::path::PathBuf::from(format!("{}:\\", letter as char)))
        }
        _ => None,
    }
}

/// 枚举一个目录的**直接子项**。回调返回错误立即中止；取消令牌按页检查。
///
/// 不跟随目录链接：卷内出现指向祖先的 junction 时，递归会无限展开。
pub fn directory(
    path: &std::path::Path,
    cancel: &impl Fn() -> bool,
    mut entry: impl FnMut(Entry) -> Result<()>,
) -> Result<()> {
    let handle = open(path, FILE_LIST_DIRECTORY.0)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: 句柄有效，`info` 是本栈帧内的可写结构。
    unsafe { GetFileInformationByHandle(handle.0, &mut info) }
        .map_err(|error| format!("无法读取目录身份：{error}"))?;
    ensure!(info.dwFileAttributes & REPARSE == 0, "不递归跟随目录链接");

    // 用 u64 承载缓冲，保证 FILE_ID_BOTH_DIR_INFO 要求的 8 字节对齐。
    let mut buffer = vec![0u64; 8192];
    let mut first = true;
    loop {
        ensure!(!cancel(), "索引已取消");
        // SAFETY: 缓冲按 u64 对齐，长度按字节传入；返回值由系统写入该缓冲。
        let result = unsafe {
            GetFileInformationByHandleEx(
                handle.0,
                if first {
                    FileIdBothDirectoryRestartInfo
                } else {
                    FileIdBothDirectoryInfo
                },
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
            )
        };
        if let Err(error) = result {
            // ERROR_NO_MORE_FILES：正常结束。
            if crate::usn::hresult(&error) == Some(0x8007_0012) {
                return Ok(());
            }
            // 文件系统不支持批量信息类（FAT/exFAT、部分网络重定向器）：退回逐项枚举。
            if first
                && matches!(
                    crate::usn::hresult(&error),
                    Some(0x8007_0001 | 0x8007_0032 | 0x8007_0057)
                )
            {
                return portable_directory(path, cancel, entry);
            }
            return Err(format!("无法枚举目录记录：{error}").into());
        }
        first = false;

        // SAFETY: 系统已按 FILE_ID_BOTH_DIR_INFO 链填满缓冲；下面按 `NextEntryOffset` 步进。
        let bytes = unsafe {
            std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len() * 8)
        };
        let mut at = 0usize;
        loop {
            ensure!(!cancel(), "索引已取消");
            let fixed = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
            ensure!(at + fixed <= bytes.len(), "目录记录头越界");
            let read32 = |offset: usize| {
                u32::from_le_bytes(
                    bytes[at + offset..at + offset + 4]
                        .try_into()
                        .expect("长度已校验"),
                )
            };
            let read64 = |offset: usize| {
                u64::from_le_bytes(
                    bytes[at + offset..at + offset + 8]
                        .try_into()
                        .expect("长度已校验"),
                )
            };
            let next = read32(0) as usize;
            let length = read32(offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength)) as usize;
            let end = if next == 0 {
                bytes.len()
            } else {
                ensure!(
                    next >= fixed && next.is_multiple_of(8) && at + next <= bytes.len(),
                    "目录记录偏移无效"
                );
                at + next
            };
            ensure!(
                length > 0
                    && length <= 510
                    && length.is_multiple_of(2)
                    && at + fixed + length <= end,
                "目录名称边界无效"
            );
            let units: Vec<u16> = bytes[at + fixed..at + fixed + length]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|value| u16::from_le_bytes(*value))
                .collect();
            ensure!(
                !units.iter().any(|unit| matches!(*unit, 0 | 47 | 92)),
                "目录名称无效"
            );
            let name = OsString::from_wide(&units);
            if name != "." && name != ".." {
                entry(Entry {
                    id: read64(offset_of!(FILE_ID_BOTH_DIR_INFO, FileId)),
                    name,
                    attributes: read32(offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes)),
                    size: read64(offset_of!(FILE_ID_BOTH_DIR_INFO, EndOfFile)),
                    modified: read64(offset_of!(FILE_ID_BOTH_DIR_INFO, LastWriteTime)),
                    created: read64(offset_of!(FILE_ID_BOTH_DIR_INFO, CreationTime)),
                })?;
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

/// 老文件系统 / 网络重定向器的兜底：`std::fs` 逐项读，再补文件身份。
fn portable_directory(
    path: &std::path::Path,
    cancel: &impl Fn() -> bool,
    mut entry: impl FnMut(Entry) -> Result<()>,
) -> Result<()> {
    for child in std::fs::read_dir(path)? {
        ensure!(!cancel(), "索引已取消");
        let child = child?;
        let metadata = child.metadata()?;
        let (_, id, attributes) = identity(&child.path())?;
        // `last_write_time` 是 Windows 扩展方法；这里与批量路径一样保留原始 FILETIME。
        use std::os::windows::fs::MetadataExt;
        entry(Entry {
            id,
            name: child.file_name(),
            attributes,
            size: metadata.file_size(),
            modified: metadata.last_write_time(),
            created: metadata.creation_time(),
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_root_only_accepts_drive_letter_paths() {
        assert_eq!(
            volume_root(std::path::Path::new(r"C:\Users\someone")),
            Some(std::path::PathBuf::from(r"C:\"))
        );
        assert_eq!(volume_root(std::path::Path::new(r"relative\path")), None);
        assert_eq!(volume_root(std::path::Path::new(r"\\server\share")), None);
    }

    #[test]
    fn identity_reads_a_real_directory() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let (serial, id, attributes) = identity(root).expect("读目录身份");
        assert_ne!(serial, 0, "卷序列号不应为 0");
        assert_ne!(id, 0, "文件引用号不应为 0");
        assert_ne!(attributes & 0x10, 0, "目录属性应包含 FILE_ATTRIBUTE_DIRECTORY");
    }

    #[test]
    fn batched_directory_lists_children_with_identity_and_size() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut entries = Vec::new();
        directory(root, &|| false, |entry| {
            entries.push(entry);
            Ok(())
        })
        .expect("枚举 crate 目录");

        let cargo = entries
            .iter()
            .find(|entry| entry.name == "Cargo.toml")
            .expect("应看到 Cargo.toml");
        assert!(cargo.size > 0);
        assert!(cargo.modified > 0);
        assert!(cargo.created > 0);
        assert_ne!(cargo.id, 0);
        assert!(entries.iter().all(|entry| entry.name != "." && entry.name != ".."));
    }

    #[test]
    fn cancelled_directory_stops_before_listing() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let error = directory(root, &|| true, |_| Ok(())).unwrap_err();
        assert!(error.to_string().contains("取消"));
    }
}

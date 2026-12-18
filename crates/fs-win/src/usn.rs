//! NTFS USN / MFT 的只读传输层。
//!
//! 移植自 ZSDesk（MIT）`crates/zsdesk-app/src/fast_search/ntfs.rs`，
//! Copyright (c) 2026 ZSDesk contributors，许可证全文见 `crates/fs-win/THIRD-PARTY-NOTICES.md`。
//!
//! 相对上游的改动：
//! - 错误从 `anyhow` 换成标准库 `Box<dyn Error + Send + Sync>`（本项目不引 anyhow）；
//! - 记录解析与 IO 分开，记录解析可以纯字节单测；
//! - 补中文文档与 `SAFETY` 注释，变量按项目风格展开。
//!
//! 这里是**只读**实现：不创建、不扩大 USN 日志，也不改任何权限。普通权限只能走
//! [`Volume::open_changes`]（卷根目录句柄 + `FSCTL_READ_UNPRIVILEGED_USN_JOURNAL`）；
//! 首次 MFT 全量枚举 [`Volume::open`] 需要管理员/卷句柄 `GENERIC_READ`，
//! 调用方必须先判断权限再决定是否建索引。

use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cabin_core::ports::CancelToken;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GENERIC_READ, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, GetVolumeInformationW, BY_HANDLE_FILE_INFORMATION,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Ioctl::{
    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
    FSCTL_READ_USN_JOURNAL, MFT_ENUM_DATA_V0, READ_USN_JOURNAL_DATA_V0,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

/// 一页 USN/MFT 记录最多这么大；超过说明驱动或对齐出了问题，直接失败。
const BUFFER_BYTES: usize = 256 * 1024;
/// 单次 FSCTL 的等待上限。坏驱动可以拖慢索引线程，但不能拖住 UI。
const IO_TIMEOUT: Duration = Duration::from_secs(4);
/// 取消挂起 IO 之后等内核收尾的轮询间隔。
const CANCEL_POLL: Duration = Duration::from_millis(40);

pub const DIRECTORY: u32 = 0x10;
pub const HIDDEN: u32 = 0x2;
pub const SYSTEM: u32 = 0x4;
pub const REPARSE: u32 = 0x400;

/// `ERROR_IO_PENDING`
const ERROR_IO_PENDING: u32 = 0x8007_03E5;
/// `ERROR_IO_INCOMPLETE`
const ERROR_IO_INCOMPLETE: u32 = 0x8007_03E4;
/// `ERROR_MORE_DATA`
const ERROR_MORE_DATA: u32 = 0x8007_00EA;
/// `ERROR_HANDLE_EOF`
const ERROR_HANDLE_EOF: u32 = 0x8007_0026;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// 取 windows-rs 错误的 HRESULT；非 Win32 错误返回 `None`。
pub(crate) fn hresult(error: &(dyn std::error::Error + 'static)) -> Option<u32> {
    error
        .downcast_ref::<windows::core::Error>()
        .map(|error| error.code().0 as u32)
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 句柄由本结构独占，Drop 只执行一次。
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// 当前 USN 日志的身份与范围。日志被重建（id 变化）或游标被截断时，
/// 已有索引必须重建，否则会把旧身份套到新文件上。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Journal {
    pub id: u64,
    pub first: i64,
    pub next: i64,
    pub lowest_valid: i64,
}

impl Journal {
    /// 游标是否仍落在同一份日志的保留范围内。
    pub fn contains(&self, id: u64, cursor: i64) -> bool {
        self.id == id && cursor >= self.first.max(self.lowest_valid) && cursor <= self.next
    }
}

/// 一条 MFT/USN 记录。`id` 是 NTFS 文件引用号（含序列号），rename 不变。
#[derive(Clone, Debug)]
pub struct Record {
    pub id: u64,
    pub parent: u64,
    pub usn: i64,
    pub reason: u32,
    pub attributes: u32,
    pub name: OsString,
}

/// 一页记录；`next` 是下一页的游标。
#[derive(Debug)]
pub struct Page {
    pub next: u64,
    pub records: Vec<Record>,
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().expect("长度已校验"))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("长度已校验"))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("长度已校验"))
}

/// 解析 `FSCTL_ENUM_USN_DATA` 返回的一页。
///
/// 只接受 NTFS V2 记录；未知版本宁可整体失败（回退目录扫描），
/// 也不做"猜字段"的截断，否则文件身份会错位。
pub fn parse_page(bytes: &[u8]) -> Result<Page> {
    parse_records(bytes, false)
}

fn parse_records(bytes: &[u8], nameless: bool) -> Result<Page> {
    ensure!(bytes.len() >= 8 && bytes.len() <= BUFFER_BYTES, "NTFS 返回缓冲区长度无效");
    let mut records = Vec::new();
    let mut offset = 8;
    while offset < bytes.len() {
        ensure!(bytes.len() - offset >= 60, "NTFS 记录头不完整");
        let record = &bytes[offset..];
        let length = u32_at(record, 0) as usize;
        ensure!(
            length >= 60 && length <= record.len() && length.is_multiple_of(8),
            "NTFS 记录长度无效"
        );
        ensure!(u16_at(record, 4) == 2, "此 NTFS 记录版本不受支持，使用目录补全");
        let name_bytes = u16_at(record, 56) as usize;
        let name_offset = u16_at(record, 58) as usize;
        ensure!(
            (nameless && name_bytes == 0)
                || (name_bytes > 0
                    && name_bytes <= 510
                    && name_bytes.is_multiple_of(2)
                    && name_offset >= 60
                    && name_offset.is_multiple_of(2)
                    && name_offset <= length
                    && name_bytes <= length - name_offset),
            "NTFS 名称边界无效"
        );
        let name = if name_bytes == 0 {
            &[][..]
        } else {
            &record[name_offset..name_offset + name_bytes]
        };
        let units: Vec<u16> = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|value| u16::from_le_bytes(*value))
            .collect();
        ensure!(
            !units.iter().any(|unit| matches!(*unit, 0 | 47 | 92)),
            "NTFS 名称包含路径分隔符"
        );
        let usn = u64_at(record, 24) as i64;
        ensure!(usn >= 0, "NTFS USN 无效");
        records.push(Record {
            id: u64_at(record, 8),
            parent: u64_at(record, 16),
            usn,
            reason: u32_at(record, 40),
            attributes: u32_at(record, 52),
            name: OsString::from_wide(&units),
        });
        offset += length;
    }
    Ok(Page {
        next: u64_at(bytes, 0),
        records,
    })
}

/// 一块 NTFS 卷上的 USN/MFT 读取器。
pub struct Volume {
    pub root: PathBuf,
    pub serial: u32,
    pub root_id: u64,
    handle: Handle,
    event: Handle,
    buffer: Vec<u8>,
    unprivileged: bool,
    /// 有一次挂起的 IO 在 `CancelIoEx` 之后仍没完成：内核可能还会写已泄漏的缓冲区。
    /// 置位后这个读取器不再发任何 FSCTL，调用方按坏卷处理。
    poisoned: bool,
}

impl std::fmt::Debug for Volume {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Volume")
            .field("root", &self.root)
            .field("serial", &self.serial)
            .field("root_id", &self.root_id)
            .field("unprivileged", &self.unprivileged)
            .field("poisoned", &self.poisoned)
            .finish()
    }
}

impl Volume {
    /// 以管理员 / 卷句柄方式打开整卷，用于首次 MFT 全量枚举。
    pub fn open(root: &Path) -> Result<Self> {
        Self::open_mode(root, false)
    }

    /// 以普通权限打开卷根目录，用于增量读 USN 变更。
    pub fn open_changes(root: &Path) -> Result<Self> {
        Self::open_mode(root, true)
    }

    fn open_mode(root: &Path, unprivileged: bool) -> Result<Self> {
        let text: Vec<u16> = root.as_os_str().encode_wide().collect();
        ensure!(
            text.len() == 3
                && text[1] == b':' as u16
                && text[2] == b'\\' as u16
                && text[0] < 128
                && (text[0] as u8).is_ascii_alphabetic(),
            "仅整卷本地盘符可使用 NTFS 元数据"
        );
        let path: Vec<u16> = text.iter().copied().chain(Some(0)).collect();

        let mut fs_name = [0u16; 32];
        let mut serial = 0;
        // SAFETY: `path` 是以 NUL 结尾的 UTF-16 缓冲；其余输出缓冲均在本栈帧内。
        unsafe {
            GetVolumeInformationW(
                PCWSTR(path.as_ptr()),
                None,
                Some(&mut serial),
                None,
                None,
                Some(&mut fs_name),
            )
        }
        .map_err(|error| format!("无法读取卷类型：{error}"))?;
        let fs_name = String::from_utf16_lossy(
            &fs_name[..fs_name
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(fs_name.len())],
        );
        ensure!(fs_name == "NTFS", "非 NTFS 卷使用目录扫描");

        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        // SAFETY: 同上，`path` 是有效 NUL 结尾路径；`None` 表示默认安全属性。
        let root_handle = Handle(
            unsafe {
                CreateFileW(
                    PCWSTR(path.as_ptr()),
                    FILE_READ_ATTRIBUTES.0,
                    share,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                    None,
                )
            }
            .map_err(|error| format!("无法读取卷根目录标识：{error}"))?,
        );
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `root_handle` 是刚打开的有效句柄，`info` 是本栈帧内的可写结构。
        unsafe { GetFileInformationByHandle(root_handle.0, &mut info) }
            .map_err(|error| format!("无法读取卷根目录信息：{error}"))?;
        ensure!(
            info.dwVolumeSerialNumber == serial && info.dwFileAttributes & REPARSE == 0,
            "卷根目录标识已变化"
        );

        let device: Vec<u16> = format!("\\\\.\\{}:", char::from_u32(text[0] as u32).expect("ASCII"))
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: 两种路径都以 NUL 结尾；非提权分支打开的是目录本身，必须带
        // FILE_FLAG_BACKUP_SEMANTICS，否则 CreateFileW 会拒绝目录。
        let handle = Handle(unsafe {
            CreateFileW(
                PCWSTR(if unprivileged {
                    path.as_ptr()
                } else {
                    device.as_ptr()
                }),
                if unprivileged {
                    FILE_READ_ATTRIBUTES.0
                } else {
                    GENERIC_READ.0
                },
                share,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED
                    | if unprivileged {
                        FILE_FLAG_BACKUP_SEMANTICS
                    } else {
                        Default::default()
                    },
                None,
            )
        }
        .map_err(|error| format!("无法只读打开 NTFS 卷；未请求提升权限：{error}"))?);
        // SAFETY: 创建自动重置事件；`None` 表示默认安全属性与未命名。
        let event = Handle(unsafe { CreateEventW(None, true, false, None) }
            .map_err(|error| format!("无法创建 IO 事件：{error}"))?);

        Ok(Self {
            root: root.to_path_buf(),
            serial,
            root_id: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            handle,
            event,
            buffer: vec![0; BUFFER_BYTES],
            unprivileged,
            poisoned: false,
        })
    }

    fn ioctl<T>(&mut self, code: u32, input: Option<&T>, cancel: &CancelToken) -> Result<usize> {
        ensure!(!self.poisoned, "卷读取器已停用：上一次挂起 IO 在取消后仍未收尾");
        cancel.check()?;
        // SAFETY: 事件句柄在 `self` 存活期间有效。
        unsafe { ResetEvent(self.event.0) }?;
        let mut overlapped = OVERLAPPED {
            hEvent: self.event.0,
            ..Default::default()
        };
        let mut returned = 0u32;
        // SAFETY: 输入、输出缓冲都在 `self`/本栈帧内存活到调用返回；OVERLAPPED 同理。
        let result = unsafe {
            DeviceIoControl(
                self.handle.0,
                code,
                input.map(|pointer| (pointer as *const T).cast()),
                input.map_or(0, |_| size_of::<T>() as u32),
                Some(self.buffer.as_mut_ptr().cast()),
                self.buffer.len() as u32,
                None,
                Some(&mut overlapped),
            )
        };
        let pending = match result {
            Ok(()) => false,
            Err(error) if hresult(&error) == Some(ERROR_IO_PENDING) => true,
            Err(error) if hresult(&error) == Some(ERROR_MORE_DATA) => false,
            Err(error) => return Err(error.into()),
        };
        if pending {
            let started = Instant::now();
            loop {
                // SAFETY: 事件句柄有效；40ms 只是轮询节奏，不持有其它锁。
                let waited = unsafe { WaitForSingleObject(self.event.0, 40) };
                if waited == WAIT_OBJECT_0 {
                    break;
                }
                if waited != WAIT_TIMEOUT
                    || cancel.is_cancelled()
                    || started.elapsed() >= IO_TIMEOUT
                {
                    // 先把完成状态收干净再返回，避免栈上的 OVERLAPPED 先失效：
                    // 坏驱动可以延迟这一条索引线程，但绝不能拖住 UI。
                    // SAFETY: 句柄与 OVERLAPPED 仍在本栈帧内。
                    let _ = unsafe { CancelIoEx(self.handle.0, Some(&overlapped)) };
                    // 取消是异步的。旧写法用 `GetOverlappedResult(..., true)` 无限期
                    // 等它完成：驱动 / 重定向器不响应时索引线程永远卡在这里，
                    // `BuildingGuard` 不放，宿主永久停在「正在建索引」。这里改成一个
                    // 有限的收尾窗口，到点就认坏卷。
                    let grace_started = Instant::now();
                    let mut returned_now = 0u32;
                    let settled = loop {
                        // SAFETY: 句柄与 OVERLAPPED 仍在本栈帧内；非阻塞查询。
                        match unsafe {
                            GetOverlappedResult(
                                self.handle.0,
                                &overlapped,
                                &mut returned_now,
                                false,
                            )
                        } {
                            Ok(()) => break true,
                            Err(error) if hresult(&error) == Some(ERROR_IO_INCOMPLETE) => {
                                if grace_started.elapsed() >= IO_TIMEOUT {
                                    break false;
                                }
                                std::thread::sleep(CANCEL_POLL);
                            }
                            // ERROR_OPERATION_ABORTED 等：IRP 已收尾，不会再写内存。
                            Err(_) => break true,
                        }
                    };
                    if !settled {
                        // 这次 IO 可能永远不回来。输出缓冲区与 OVERLAPPED 绝不能释放，
                        // 否则内核恢复后就是写已释放内存（与 watch.rs 同一取舍）。
                        // 停用读取器，让 `warm` 的后续调用失败并走 `mark_unusable`。
                        self.poisoned = true;
                        let buffer = std::mem::take(&mut self.buffer);
                        std::mem::forget(buffer);
                        let _ = Box::into_raw(Box::new(overlapped));
                        cancel.check()?;
                        return Err("NTFS 读取在取消后仍未收尾；该卷本轮停用".into());
                    }
                    cancel.check()?;
                    return Err("NTFS 读取已取消或超时，保留目录扫描回退".into());
                }
            }
        }
        let completed = {
            // SAFETY: 句柄与 OVERLAPPED 在调用期间有效，`returned` 为可写 u32。
            unsafe { GetOverlappedResult(self.handle.0, &overlapped, &mut returned, false) }
        };
        if let Err(error) = completed {
            if hresult(&error) != Some(ERROR_MORE_DATA) || returned == 0 {
                return Err(error.into());
            }
        }
        cancel.check()?;
        ensure!(
            returned as usize <= self.buffer.len(),
            "NTFS 返回长度超出缓冲区"
        );
        Ok(returned as usize)
    }

    /// 查询当前 USN 日志。只会 `QUERY`，不会创建或扩大日志。
    pub fn journal(&mut self, cancel: &CancelToken) -> Result<Journal> {
        let length = self
            .ioctl::<u8>(FSCTL_QUERY_USN_JOURNAL, None, cancel)
            .map_err(|error| format!("USN 日志不可读取；不会创建或扩大日志：{error}"))?;
        ensure!(length >= 56, "USN 日志信息不完整");
        let journal = Journal {
            id: u64_at(&self.buffer, 0),
            first: u64_at(&self.buffer, 8) as i64,
            next: u64_at(&self.buffer, 16) as i64,
            lowest_valid: u64_at(&self.buffer, 24) as i64,
        };
        ensure!(
            journal.first >= 0
                && journal.lowest_valid >= 0
                && journal.next >= journal.first.max(journal.lowest_valid),
            "USN 日志范围无效"
        );
        Ok(journal)
    }

    /// 从 MFT 枚举一页记录。`cursor` 从 0 开始，用返回页的 `next` 继续。
    pub fn enumerate(&mut self, cursor: u64, cancel: &CancelToken) -> Result<Option<Page>> {
        ensure!(!self.unprivileged, "普通权限句柄不用于 MFT 首建");
        let input = MFT_ENUM_DATA_V0 {
            StartFileReferenceNumber: cursor,
            LowUsn: 0,
            HighUsn: i64::MAX,
        };
        let length = match self.ioctl(FSCTL_ENUM_USN_DATA, Some(&input), cancel) {
            Ok(length) => length,
            Err(error) if hresult(&*error) == Some(ERROR_HANDLE_EOF) => return Ok(None),
            Err(error) => return Err(format!("NTFS 元数据枚举失败：{error}").into()),
        };
        let page = parse_page(&self.buffer[..length])?;
        ensure!(page.next > cursor, "NTFS 枚举游标未向前移动");
        Ok(Some(page))
    }

    /// 从 `cursor` 往后读 USN 变更。普通权限读到的记录可能不带名字（`nameless`）。
    pub fn changes(&mut self, cursor: i64, journal_id: u64, cancel: &CancelToken) -> Result<Page> {
        let input = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: cursor,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: journal_id,
        };
        let code = if self.unprivileged {
            FSCTL_READ_UNPRIVILEGED_USN_JOURNAL
        } else {
            FSCTL_READ_USN_JOURNAL
        };
        let length = self
            .ioctl(code, Some(&input), cancel)
            .map_err(|error| format!("USN 增量读取失败：{error}"))?;
        let page = parse_records(&self.buffer[..length], self.unprivileged)?;
        ensure!(
            page.next <= i64::MAX as u64 && page.next as i64 >= cursor,
            "USN 游标无效"
        );
        ensure!(
            page.records
                .iter()
                .all(|record| record.usn >= cursor && record.usn < page.next as i64),
            "USN 记录超出提交范围"
        );
        ensure!(
            page.records
                .windows(2)
                .all(|pair| pair[0].usn <= pair[1].usn),
            "USN 记录次序无效"
        );
        Ok(page)
    }

    /// 把文件引用号解析回当前路径。已删除/已回收的身份返回 `Ok(None)`。
    pub fn path_for_id(&self, id: u64) -> Result<Option<PathBuf>> {
        use windows::Win32::Storage::FileSystem::{
            FileIdType, GetFinalPathNameByHandleW, OpenFileById, FILE_ID_DESCRIPTOR,
            FILE_ID_DESCRIPTOR_0, GETFINALPATHNAMEBYHANDLE_FLAGS,
        };

        let descriptor = FILE_ID_DESCRIPTOR {
            dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: FileIdType,
            Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as i64 },
        };
        // SAFETY: 描述符与句柄提示都在调用期间有效；打开的是只读属性句柄。
        let handle = match unsafe {
            OpenFileById(
                self.handle.0,
                &descriptor,
                FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            )
        } {
            Ok(handle) => Handle(handle),
            // NTFS 对已删除/已回收的身份返回 ERROR_INVALID_PARAMETER，而不是"找不到"。
            Err(error)
                if matches!(
                    hresult(&error),
                    Some(0x8007_0002 | 0x8007_0003 | 0x8007_0490 | 0x8007_0057)
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };

        let mut text = vec![0u16; 32768];
        // SAFETY: `text` 是本栈帧内的可写缓冲，长度按元素个数传入。
        let length = unsafe {
            GetFinalPathNameByHandleW(handle.0, &mut text, GETFINALPATHNAMEBYHANDLE_FLAGS(0))
        } as usize;
        ensure!(length > 0 && length < text.len(), "无法解析变更文件的当前路径");
        let value = PathBuf::from(OsString::from_wide(&text[..length]));
        Ok(Some(strip_extended_prefix(&value)))
    }
}

/// 去掉 `GetFinalPathNameByHandleW` 的 `\\?\` / `\\?\UNC\` 前缀，
/// 让 USN 路径与 Shell/`std::fs` 给出的路径可比。
fn strip_extended_prefix(path: &Path) -> PathBuf {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    let prefix: Vec<u16> = "\\\\?\\".encode_utf16().collect();
    if !units.starts_with(&prefix) {
        return path.to_path_buf();
    }
    let rest = OsString::from_wide(&units[prefix.len()..]);
    let text = rest.to_string_lossy();
    if let Some(unc) = text.strip_prefix("UNC\\") {
        return PathBuf::from(format!("\\\\{unc}"));
    }
    PathBuf::from(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &[u16]) -> Vec<u8> {
        let length = (60 + name.len() * 2 + 7) & !7;
        let mut bytes = vec![0; 8 + length];
        bytes[..8].copy_from_slice(&99u64.to_le_bytes());
        bytes[8..12].copy_from_slice(&(length as u32).to_le_bytes());
        bytes[12..14].copy_from_slice(&2u16.to_le_bytes());
        bytes[16..24].copy_from_slice(&0xFFFE_0000_0000_0010u64.to_le_bytes());
        bytes[24..32].copy_from_slice(&5u64.to_le_bytes());
        bytes[64..66].copy_from_slice(&((name.len() * 2) as u16).to_le_bytes());
        bytes[66..68].copy_from_slice(&60u16.to_le_bytes());
        for (index, value) in name.iter().enumerate() {
            bytes[68 + index * 2..70 + index * 2].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn retains_full_sequence_id_and_lossless_names() {
        let units = [0x4E2D, 0x6587, 0xD800];
        let parsed = parse_page(&record(&units)).expect("合法记录");
        assert_eq!(parsed.records[0].id, 0xFFFE_0000_0000_0010);
        assert_eq!(parsed.records[0].name, OsString::from_wide(&units));
    }

    #[test]
    fn malformed_records_and_unknown_versions_fail_closed() {
        let valid = record(&[b'a' as u16]);
        for length in 0..valid.len() {
            assert!(
                parse_page(&valid[..length]).is_err() || length == 8,
                "截断到 {length} 字节不应被当成有效记录"
            );
        }
        let mut bad = valid.clone();
        bad[12..14].copy_from_slice(&3u16.to_le_bytes());
        assert!(parse_page(&bad).is_err());

        let mut bad = valid;
        bad[66..68].copy_from_slice(&65534u16.to_le_bytes());
        assert!(parse_page(&bad).is_err());
        assert!(parse_page(&record(&[b'\\' as u16])).is_err());
    }

    #[test]
    fn journal_checkpoint_requires_same_identity_and_retained_range() {
        let journal = Journal {
            id: 7,
            first: 50,
            next: 100,
            lowest_valid: 60,
        };
        assert!(journal.contains(7, 60));
        assert!(journal.contains(7, 100));
        assert!(!journal.contains(8, 80));
        assert!(!journal.contains(7, 59));
        assert!(!journal.contains(7, 101));
    }

    #[test]
    fn deleted_file_ids_resolve_to_none() {
        let dir = std::env::temp_dir().join(format!("cabin-stale-id-{}", std::process::id()));
        let _ = std::fs::remove_dir(&dir);
        std::fs::create_dir(&dir).expect("建临时目录");
        let identity = crate::native::identity(&dir).expect("读目录身份");
        let reader = crate::native::volume_root(&dir)
            .and_then(|root| Volume::open_changes(&root).ok());
        let alive = reader
            .as_ref()
            .map(|reader| reader.path_for_id(identity.1));
        std::fs::remove_dir(&dir).expect("删临时目录");
        // 不是 NTFS 盘符卷时拿不到文件身份，跳过。
        let Some(reader) = reader else { return };
        let alive = alive.expect("解析存活身份").expect("存活身份应有路径");
        assert!(alive.is_some());
        assert!(
            reader.path_for_id(identity.1).expect("解析已删除身份").is_none(),
            "已删除的身份必须读成不存在，而不是读取失败"
        );
    }

    #[test]
    fn ordinary_usn_records_may_omit_names_but_mft_records_may_not() {
        let mut bytes = record(&[b'x' as u16]);
        bytes[64..66].copy_from_slice(&0u16.to_le_bytes());
        bytes[66..68].copy_from_slice(&0u16.to_le_bytes());
        assert!(parse_page(&bytes).is_err());
        let page = parse_records(&bytes, true).expect("普通权限允许无名记录");
        assert!(page.records[0].name.is_empty());
        bytes[12..14].copy_from_slice(&3u16.to_le_bytes());
        assert!(parse_records(&bytes, true).is_err());
    }

    #[test]
    fn extended_prefix_is_stripped_for_shell_comparison() {
        assert_eq!(
            strip_extended_prefix(Path::new(r"\\?\C:\Windows")),
            PathBuf::from(r"C:\Windows")
        );
        assert_eq!(
            strip_extended_prefix(Path::new(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\server\share")
        );
        assert_eq!(
            strip_extended_prefix(Path::new(r"C:\Windows")),
            PathBuf::from(r"C:\Windows")
        );
    }
}

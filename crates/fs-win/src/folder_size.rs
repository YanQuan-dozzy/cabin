//! 文件夹总大小：可取消的递归求和。
//!
//! 移植自 ZSDesk 的 `folder_size_data.rs`（MIT，见 `THIRD-PARTY-NOTICES.md`），
//! 保留了三处**不能省**的细节，它们都是踩过坑才有的：
//!
//! 1. **不跟名称代理重解析点**（junction / 符号链接）：`C:\Users\All Users` 这类链接
//!    指回同一棵树，跟进去就是死循环。判断依据是重解析标签的 `0x2000_0000` 位，
//!    云同步目录（OneDrive 占位）没有这一位，可以正常枚举。
//! 2. **目录身份校验**：扫描过程中目录可能被替换（改名后重建同名目录）。压栈时记下
//!    `(卷序列号, 文件索引)`，出栈时再读一次，不一致就报错——否则会把两个目录的内容
//!    加在一起，得到一个既不是 A 也不是 B 的数字。
//! 3. **显式栈 + 层级上限**：递归会吃线程栈；层级上限挡住异常深的目录链。
//!
//! 上游的"最多两路并发扫描"没有搬：这里只有详细信息窗格一个调用方，切换选择时
//! 上一轮会被取消，不需要再排一层许可。并发上限留在调用方（UI）那边更直观。

use std::fmt;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use cabin_core::ports::CancelToken;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FileAttributeTagInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};

/// 每读多少项检查一次取消。与遍历搜索同一个量级。
const CANCEL_CHECK_INTERVAL: u64 = 128;
/// 目录层级上限。正常路径不会到 1024 层，到不了就是有环。
const MAX_DEPTH: usize = 1024;

/// 一次求和的结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderSize {
    /// 所有普通文件的字节数之和（不含目录自身占用的簇）。
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    /// 因为没有跟随而跳过的链接数（junction / 符号链接）。
    pub skipped_links: u64,
}

/// 求和的失败原因。取消不算错误，但调用方要能区分"没算完"与"算错了"。
#[derive(Debug)]
pub enum SizeError {
    Cancelled,
    /// 读某个目录 / 项失败。带上路径，状态栏能说清是哪一层。
    Io(PathBuf, std::io::Error),
    /// 目录在扫描期间被替换。
    Replaced(PathBuf),
    TooDeep(PathBuf),
    Overflow,
}

impl fmt::Display for SizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("已取消"),
            Self::Io(path, error) => write!(f, "无法读取 {}：{error}", path.display()),
            Self::Replaced(path) => write!(f, "{} 在计算期间被替换", path.display()),
            Self::TooDeep(path) => write!(f, "目录层级过深：{}", path.display()),
            Self::Overflow => f.write_str("总大小超出 64 位范围"),
        }
    }
}

impl std::error::Error for SizeError {}

/// 目录身份：`(卷序列号, 文件索引)`。同一路径上的目录被替换后这两个值会变。
type Identity = (u32, u64);

struct Directory {
    path: PathBuf,
    entries: std::fs::ReadDir,
    identity: Identity,
}

impl Directory {
    fn open(path: PathBuf) -> Result<Self, SizeError> {
        let identity =
            identity(&path).map_err(|error| SizeError::Io(path.clone(), error))?;
        let entries = std::fs::read_dir(&path)
            .map_err(|error| SizeError::Io(path.clone(), error))?;
        Ok(Self {
            path,
            entries,
            identity,
        })
    }
}

/// 计算 `root` 下所有文件的总大小。
///
/// 不跟随名称代理重解析点；`cancel` 被置位时返回 [`SizeError::Cancelled`]，
/// 调用方拿到的是明确状态而不是半个数字。
pub fn folder_size(root: &Path, cancel: &CancelToken) -> Result<FolderSize, SizeError> {
    let mut stack = vec![Directory::open(root.to_path_buf())?];
    let mut total = FolderSize::default();
    let mut visited: u64 = 0;

    loop {
        if cancel.is_cancelled() {
            return Err(SizeError::Cancelled);
        }
        let Some(directory) = stack.last_mut() else {
            return Ok(total);
        };

        let Some(entry) = directory.entries.next() else {
            // 枚举结束：确认这仍是压栈时那个目录，再出栈。
            let path = directory.path.clone();
            let expected = directory.identity;
            if identity(&path).map_err(|error| SizeError::Io(path.clone(), error))? != expected {
                return Err(SizeError::Replaced(path));
            }
            stack.pop();
            continue;
        };

        let entry = entry.map_err(|error| SizeError::Io(directory.path.clone(), error))?;
        visited += 1;
        if visited.is_multiple_of(CANCEL_CHECK_INTERVAL) && cancel.is_cancelled() {
            return Err(SizeError::Cancelled);
        }

        let path = entry.path();
        // `DirEntry::metadata` 不跟随链接，正好是我们想要的"看链接本身"。
        let metadata = entry
            .metadata()
            .map_err(|error| SizeError::Io(path.clone(), error))?;
        let attributes = metadata.file_attributes();

        if attributes & 0x10 != 0 {
            // 目录：名称代理重解析点（junction / 符号链接）不跟。
            if name_surrogate(&path, attributes)
                .map_err(|error| SizeError::Io(path.clone(), error))?
            {
                total.skipped_links += 1;
                continue;
            }
            if stack.len() >= MAX_DEPTH {
                return Err(SizeError::TooDeep(path));
            }
            total.folders += 1;
            stack.push(Directory::open(path)?);
        } else if metadata.is_file() {
            total.bytes = total
                .bytes
                .checked_add(metadata.len())
                .ok_or(SizeError::Overflow)?;
            total.files += 1;
        }
    }
}

/// 文件名是不是"名称代理"重解析点。
///
/// 名称代理（`IO_REPARSE_TAG_MOUNT_POINT` / `SYMLINK`）会指向另一棵树；
/// 云同步的占位文件与目录（`IO_REPARSE_TAG_CLOUD*`）不是名称代理，可以继续枚举。
fn name_surrogate(path: &Path, attributes: u32) -> std::io::Result<bool> {
    if attributes & 0x400 == 0 {
        return Ok(false);
    }
    let file = open_for_attributes(path)?;
    let info = attribute_tag(&file)?;
    // 0x2000_0000 = IO_REPARSE_TAG_NAME_SURROGATE 的公共标志位。
    Ok(info.ReparseTag & 0x2000_0000 != 0)
}

fn identity(path: &Path) -> std::io::Result<Identity> {
    let file = open_for_attributes(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` 是打开的只读属性句柄，`info` 是栈上出参，大小固定。
    unsafe { GetFileInformationByHandle(file.0, &mut info as *mut BY_HANDLE_FILE_INFORMATION) }
        .map_err(std::io::Error::other)?;
    Ok((
        info.dwVolumeSerialNumber,
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

/// 只读属性句柄。`FILE_FLAG_OPEN_REPARSE_POINT` 保证读到的是链接本身而不是目标。
/// 云占位符与目录计数均需检查重解析标签，不能跟随目录链接。
pub(crate) fn attribute_tag(file: &FileHandle) -> std::io::Result<FILE_ATTRIBUTE_TAG_INFO> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: `file` 是打开的只读属性句柄；缓冲区大小取自类型自身，出参在栈上。
    unsafe {
        GetFileInformationByHandleEx(
            file.0,
            FileAttributeTagInfo,
            (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    }
    .map_err(std::io::Error::other)?;
    Ok(info)
}

pub(crate) fn open_for_attributes(path: &Path) -> std::io::Result<FileHandle> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: 名字是带 NUL 结尾的 UTF-16；只请求属性权限，句柄交由 `FileHandle` 关闭。
    let handle = unsafe {
        CreateFileW(
            windows::core::PCWSTR(wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(std::io::Error::other)?;
    Ok(FileHandle(handle))
}

pub(crate) struct FileHandle(pub(crate) HANDLE);

impl Drop for FileHandle {
    fn drop(&mut self) {
        // SAFETY: 句柄由 `open_for_attributes` 创建，只在这里关闭一次。
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// 给状态栏 / 详细信息窗格用的一行文字。保留一位小数，与原生"属性"对话框的量级一致。
pub fn format_size(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("GB", 1024 * 1024 * 1024),
        ("MB", 1024 * 1024),
        ("KB", 1024),
        ("字节", 1),
    ];
    for (unit, scale) in UNITS {
        if bytes >= scale {
            let value = bytes as f64 / scale as f64;
            return if scale == 1 {
                format!("{bytes} {unit}")
            } else {
                format!("{value:.1} {unit}")
            };
        }
    }
    "0 字节".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "cabin-folder-size-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&path).expect("创建测试目录");
        path
    }

    #[test]
    fn sums_files_at_every_depth() {
        let root = scratch("sum");
        fs::write(root.join("a.bin"), vec![0u8; 100]).expect("写文件");
        fs::create_dir_all(root.join("sub/deeper")).expect("建子目录");
        fs::write(root.join("sub/b.bin"), vec![0u8; 200]).expect("写文件");
        fs::write(root.join("sub/deeper/c.bin"), vec![0u8; 300]).expect("写文件");

        let size = folder_size(&root, &CancelToken::new()).expect("应当能算完");
        assert_eq!(size.bytes, 600);
        assert_eq!(size.files, 3);
        assert_eq!(size.folders, 2, "只数直接子目录下的文件夹，不含根");
        assert_eq!(size.skipped_links, 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_folder_is_zero() {
        let root = scratch("empty");
        let size = folder_size(&root, &CancelToken::new()).expect("应当能算完");
        assert_eq!(size, FolderSize::default());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancellation_stops_before_reading_everything() {
        let root = scratch("cancel");
        fs::write(root.join("a.bin"), vec![0u8; 10]).expect("写文件");
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            folder_size(&root, &cancel),
            Err(SizeError::Cancelled)
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn formatted_sizes_keep_one_decimal() {
        assert_eq!(format_size(0), "0 字节");
        assert_eq!(format_size(999), "999 字节");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.0 MB");
    }
}

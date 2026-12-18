//! Windows 最近文件。只读用户 Recent 目录的快捷方式，COM 调用均在 Shell STA 线程。

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::SystemTime;

use cabin_core::folder_view::normalize;
use cabin_core::ports::{SystemRecentFile, SystemRecentFiles};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, FILE_ATTRIBUTE_DIRECTORY, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
};
use windows::Win32::UI::Shell::{FOLDERID_Recent, IShellLinkW, ShellLink, SLGP_RAWPATH};

const MAX_FILES: usize = 32;
// 重复、失效链接和文件夹会占用部分名额。只保留较新的候选，避免把大型目录堆进内存。
const MAX_LINKS: usize = 256;
const DRIVE_REMOTE: u32 = 4;

/// 读取 Explorer 的最近文件显示选项和最近文档组策略，无需初始化 COM。
///
/// 未配置的选项默认为开启。注册表因权限、类型或其他错误无法确认时隐藏最近文件。
pub fn explorer_shows_recent_files() -> bool {
    let explorer = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer");
    let advanced = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
    let policy = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\Explorer");
    let preference = registry_dword(HKEY_CURRENT_USER, explorer, w!("ShowRecent"));
    let track_docs = registry_dword(HKEY_CURRENT_USER, advanced, w!("Start_TrackDocs"));
    let user_policy = registry_dword(HKEY_CURRENT_USER, policy, w!("NoRecentDocsHistory"));
    let machine_policy = registry_dword(HKEY_LOCAL_MACHINE, policy, w!("NoRecentDocsHistory"));

    show_recent(preference, track_docs, user_policy, machine_policy)
}

fn show_recent(
    preference: Result<Option<u32>, ()>,
    track_docs: Result<Option<u32>, ()>,
    user_policy: Result<Option<u32>, ()>,
    machine_policy: Result<Option<u32>, ()>,
) -> bool {
    matches!(preference, Ok(None) | Ok(Some(1..)))
        && matches!(track_docs, Ok(None) | Ok(Some(1..)))
        && matches!(user_policy, Ok(None | Some(0)))
        && matches!(machine_policy, Ok(None | Some(0)))
}

pub(crate) fn registry_dword(hive: HKEY, key: PCWSTR, name: PCWSTR) -> Result<Option<u32>, ()> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: 字符串为 NUL 结尾，value 指向可写的 DWORD 缓冲，size 与实际长度一致。
    let status = unsafe {
        RegGetValueW(
            hive,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    match status {
        ERROR_SUCCESS if size == size_of::<u32>() as u32 => Ok(Some(value)),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        _ => Err(()),
    }
}

pub(crate) fn read() -> SystemRecentFiles {
    let mut snapshot = SystemRecentFiles {
        show_recent: explorer_shows_recent_files(),
        files: Vec::new(),
    };
    if !snapshot.show_recent {
        return snapshot;
    }
    let Some(dir) = crate::startup::known_folder_path(&FOLDERID_Recent) else {
        return snapshot;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return snapshot;
    };

    let mut links: BinaryHeap<Reverse<(SystemTime, PathBuf)>> = BinaryHeap::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"))
        {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(used) = metadata.modified() else {
            continue;
        };
        // Windows 更新最近快捷方式的时间反映使用顺序；目标文件的修改日期是另一回事。
        links.push(Reverse((used, path)));
        if links.len() > MAX_LINKS {
            links.pop();
        }
    }

    let mut seen = HashSet::new();
    let mut local_drives = [None; 26];
    let mut buffer = vec![0u16; 32_768];
    for Reverse((used, link)) in links.into_sorted_vec() {
        let Some((path, drive)) = read_link(&link, &mut buffer) else {
            continue;
        };
        let local =
            local_drives[usize::from(drive - b'A')].get_or_insert_with(|| !remote_drive(drive));
        if !*local {
            continue;
        }
        let text = path.to_string_lossy();
        let identity = normalize(text.strip_prefix(r"\\?\").unwrap_or(&text));
        if seen.insert(identity) {
            snapshot.files.push(SystemRecentFile { path, used });
        }
        if snapshot.files.len() == MAX_FILES {
            break;
        }
    }
    snapshot
}

fn read_link(link_path: &Path, buffer: &mut [u16]) -> Option<(PathBuf, u8)> {
    // SAFETY: 调用方在已初始化 COM 的 Shell STA 上处理请求，对象不会跨线程。
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let file: IPersistFile = link.cast().ok()?;
    let source = HSTRING::from(link_path.as_os_str());
    // SAFETY: source 在调用期间存活，快捷方式以只读方式载入。
    unsafe { file.Load(&source, STGM_READ) }.ok()?;

    buffer.fill(0);
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: 缓冲及 data 都可写且在调用期间存活。读取快捷方式保存的信息，避免 Resolve 搜索目标。
    unsafe { link.GetPath(buffer, &raw mut data, SLGP_RAWPATH.0 as u32) }.ok()?;
    if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return None;
    }

    let end = buffer.iter().position(|&unit| unit == 0)?;
    let path = expand_target(&buffer[..end])?;
    let drive = local_file_drive(&path)?;
    Some((path, drive))
}

fn expand_target(text: &[u16]) -> Option<PathBuf> {
    // SLGP_RAWPATH 可能返回以环境变量开头的路径。只展开开头的变量，
    // 避免把路径中真实的百分号目录名误当作变量。
    if let Some(rest) = text.strip_prefix(&[u16::from(b'%')]) {
        let end = rest.iter().position(|&unit| unit == u16::from(b'%'))?;
        let var = OsString::from_wide(&rest[..end]);
        let mut expanded = std::env::var_os(var)?;
        expanded.push(OsString::from_wide(&rest[end + 1..]));
        return Some(PathBuf::from(expanded));
    }
    Some(PathBuf::from(OsString::from_wide(text)))
}

/// 判断路径是否指向本地盘符下的项目。保留尚未接上的可移动盘，不查询目标是否存在或是文件夹。
pub fn is_local_file_path(path: &Path) -> bool {
    local_file_drive(path).is_some_and(|drive| !remote_drive(drive))
}

fn local_file_drive(path: &Path) -> Option<u8> {
    if !path.is_absolute() || path.file_name().is_none() {
        return None;
    }
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => Some(drive.to_ascii_uppercase()),
        _ => None,
    }
}

fn remote_drive(drive: u8) -> bool {
    let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: root 是盘根的 NUL 结尾 UTF-16 字符串。查询盘符类型不打开快捷方式的目标文件。
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn honors_recent_preference_and_both_policy_hives() {
        assert!(show_recent(Ok(None), Ok(None), Ok(None), Ok(None)));
        assert!(show_recent(Ok(Some(1)), Ok(None), Ok(Some(0)), Ok(None)));
        assert!(!show_recent(Ok(Some(0)), Ok(None), Ok(None), Ok(None)));
        assert!(!show_recent(Ok(Some(1)), Ok(Some(0)), Ok(None), Ok(None)));
        assert!(!show_recent(Ok(None), Ok(None), Ok(Some(1)), Ok(None)));
        assert!(!show_recent(Ok(None), Ok(None), Ok(None), Ok(Some(1))));
        assert!(!show_recent(Ok(None), Ok(None), Err(()), Ok(None)));
    }

    #[test]
    fn accepts_rooted_local_file_paths_only() {
        assert_eq!(local_file_drive(Path::new(r"C:\项目\文档.txt")), Some(b'C'));
        assert_eq!(
            local_file_drive(Path::new(r"\\?\D:\项目\文档.txt")),
            Some(b'D')
        );
        assert_eq!(local_file_drive(Path::new(r"C:文档.txt")), None);
        assert_eq!(local_file_drive(Path::new(r"C:\")), None);
        assert_eq!(local_file_drive(Path::new(r"\\服务器\共享\文档.txt")), None);
        assert_eq!(local_file_drive(Path::new(r"\\.\COM1")), None);
    }
}

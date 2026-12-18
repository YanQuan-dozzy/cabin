//! 云文件可用性。只看重解析点自身的属性，不打开文件内容。
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, Prefix};

use cabin_core::cloud::{CloudTraits, VolumeMount};
use cabin_core::entry::{CloudAction, CloudState, Entry, FileAttrs};
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::CloudFilters::*;
use windows::Win32::Storage::FileSystem::{
    BusTypeFileBackedVirtual, BusTypeVirtual, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_PINNED, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
    OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
    PropertyStandardQuery, StorageDeviceProperty,
};
use windows::core::PCWSTR;

use crate::folder_size::{FileHandle, attribute_tag, open_for_attributes};

// windows-rs 0.62 没导出 `DRIVE_*`（与 `drives.rs` 同样的取舍），数值取自 winbase.h。
const DRIVE_FIXED: u32 = 3;

// FileIdentity 是变长尾部，使用带头部对齐的连续缓冲区。
#[repr(C)]
struct StandardInfoBuffer {
    info: CF_PLACEHOLDER_STANDARD_INFO,
    tail: [u8; CF_PLACEHOLDER_MAX_FILE_IDENTITY_LENGTH as usize],
}

fn on_disk_bytes(file: &FileHandle) -> Option<i64> {
    let mut buffer = StandardInfoBuffer {
        info: CF_PLACEHOLDER_STANDARD_INFO::default(),
        tail: [0; CF_PLACEHOLDER_MAX_FILE_IDENTITY_LENGTH as usize],
    };
    // SAFETY: 属性句柄有效，缓冲区含完整标准信息及最大长度的文件身份。
    unsafe {
        CfGetPlaceholderInfo(
            file.0,
            CF_PLACEHOLDER_INFO_STANDARD,
            (&mut buffer as *mut StandardInfoBuffer).cast(),
            std::mem::size_of_val(&buffer) as u32,
            None,
        )
    }.ok()?;
    Some(buffer.info.OnDiskDataSize)
}

fn classify(state: CF_PLACEHOLDER_STATE, pinned: bool, on_disk: Option<i64>) -> Option<CloudState> {
    // INVALID 的所有位都是 1，必须在判断单个位之前排除。
    if state == CF_PLACEHOLDER_STATE_INVALID
        || !state.contains(CF_PLACEHOLDER_STATE_PLACEHOLDER)
        || state.contains(CF_PLACEHOLDER_STATE_SYNC_ROOT)
    {
        return None;
    }
    let partial = state.contains(CF_PLACEHOLDER_STATE_PARTIALLY_ON_DISK);
    Some(if partial || state.contains(CF_PLACEHOLDER_STATE_PARTIAL) {
        if pinned {
            CloudState::PinPending
        } else {
            // PARTIAL 也可能只是在等待提供程序验证。仅在落盘数据为零时判定仅联机。
            match on_disk {
                Some(0) => CloudState::OnlineOnly,
                Some(bytes) if bytes > 0 && partial => CloudState::Partial,
                _ => CloudState::NotReady,
            }
        }
    } else if pinned {
        CloudState::Pinned
    } else {
        CloudState::Local
    })
}

fn inspect(file: &FileHandle) -> std::io::Result<Option<CloudState>> {
    let info = attribute_tag(file)?;
    // 目录的部分填充只描述子项枚举情况，不能推断目录内各文件的驻留状态。
    if info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return Ok(None);
    }
    // SAFETY: 两个值均来自同一次句柄查询，没有指针或借用。
    let state = unsafe { CfGetPlaceholderStateFromAttributeTag(info.FileAttributes, info.ReparseTag) };
    let pinned = info.FileAttributes & FILE_ATTRIBUTE_PINNED.0 != 0;
    let on_disk = if state != CF_PLACEHOLDER_STATE_INVALID && !pinned
        && state.contains(CF_PLACEHOLDER_STATE_PLACEHOLDER | CF_PLACEHOLDER_STATE_PARTIAL)
        && !state.contains(CF_PLACEHOLDER_STATE_SYNC_ROOT)
    {
        on_disk_bytes(file)
    } else {
        None
    };
    Ok(classify(state, pinned, on_disk))
}

/// 后台枚举与监听增量共用。普通文件、目录和 UNC 不增加句柄查询。
pub fn annotate(entry: &mut Entry) {
    if entry.attrs.contains(FileAttrs::REPARSE_POINT) && !entry.attrs.contains(FileAttrs::DIRECTORY) {
        entry.cloud = entry.id.as_path()
            .filter(|path| crate::volume_root(path).is_some())
            .and_then(|path| open_for_attributes(path).ok())
            .and_then(|file| inspect(&file).ok().flatten());
    }
}

/// 路径是否落在 CfAPI 注册的同步根内（OneDrive、第三方同步盘）。
///
/// 只问系统：`CfGetSyncRootInfoByPath` 对同步根内的任意路径返回同步根信息，对普通目录、
/// 网络盘返回错误。不要按目录名猜——`C:\OneDrive备份` 这种普通目录会被误藏。
///
/// 只在本地固定卷上问：UNC 与映射网络盘断线时，这条查询可能等 SMB 超时；它只用于
/// 「是否隐藏入口」，不值得为网络位置冒险（网络盘本来也不是云存储）。
pub fn is_sync_root_location(path: &Path) -> bool {
    let Some(letter) = drive_letter(path) else {
        return false;
    };
    if !is_local_fixed_volume(letter) {
        return false;
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut info = CF_SYNC_ROOT_BASIC_INFO::default();
    // SAFETY: wide 以 NUL 结尾且活到调用结束；info 是 BASIC 类的完整输出缓冲区。
    unsafe {
        CfGetSyncRootInfoByPath(
            PCWSTR(wide.as_ptr()),
            CF_SYNC_ROOT_INFO_BASIC,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<CF_SYNC_ROOT_BASIC_INFO>() as u32,
            None,
        )
    }
    .is_ok()
}

/// 路径的云存储属性：同步根 + 盘符根上的挂载类型。
///
/// 挂载类型只对 `X:\` 这种卷根查询设备；普通子目录谈不上卷挂载，否则每次枚举都要为
/// 每个路径发一次 IOCTL。
pub fn path_cloud_traits(path: &Path) -> CloudTraits {
    let mount = if is_drive_root(path) {
        drive_letter(path)
            .map(volume_mount)
            .unwrap_or(VolumeMount::Physical)
    } else {
        // 不在卷根：不是“盘符挂载”问题，挂载类型按非云盘处理。
        VolumeMount::Physical
    };
    CloudTraits::from_facts(is_sync_root_location(path), false, mount)
}

/// 路径所在的盘符。UNC 与设备路径返回 `None`。
fn drive_letter(path: &Path) -> Option<char> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(char::from(letter)),
        _ => None,
    }
}

/// 是否是卷根（`X:\`）。子目录、UNC 与 `\\?\` 设备路径返回 `false`。
fn is_drive_root(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Prefix(_)))
        && matches!(components.next(), Some(Component::RootDir))
        && components.next().is_none()
}

/// 盘符是不是本地固定卷。映射网络盘、U 盘、光驱一律排除，避免把网络共享或移动盘
/// 当成挂载盘。
fn is_local_fixed_volume(letter: char) -> bool {
    let root: Vec<u16> = format!("{letter}:\\")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: root 是 NUL 结尾的卷根路径。
    let drive_type = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    drive_type == DRIVE_FIXED
}

/// 卷的挂载类型。只有本地固定卷才查存储总线；网络盘、移动盘与光驱不查，也不算云盘。
fn volume_mount(letter: char) -> VolumeMount {
    if !is_local_fixed_volume(letter) {
        return VolumeMount::Physical;
    }
    match storage_bus_type(letter) {
        Some(bus) if bus == BusTypeVirtual.0 => VolumeMount::Virtual,
        Some(bus) if bus == BusTypeFileBackedVirtual.0 => VolumeMount::FileBackedVirtual,
        // 物理盘（ATA / NVMe / USB / SD …）与其它总线。
        Some(_) | None => VolumeMount::Physical,
    }
}

/// 卷所在的存储总线类型（`STORAGE_BUS_TYPE`）。
///
/// `IOCTL_STORAGE_QUERY_PROPERTY` 只对真实存储设备有效：SMB 映射盘与断线卷打不开
/// 设备句柄，返回 `None`，因此网络共享不会被当成云盘。
fn storage_bus_type(letter: char) -> Option<i32> {
    let device: Vec<u16> = format!("\\\\.\\{letter}:")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: device 是 NUL 结尾的设备路径。
    let handle = unsafe {
        CreateFileW(
            PCWSTR(device.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    // u64 数组保证对齐：输出缓冲要按 `STORAGE_DEVICE_DESCRIPTOR` 读取。
    let mut buffer = [0u64; 64];
    let mut returned = 0u32;
    // SAFETY: 输入 / 输出缓冲都在本栈帧存活到调用返回；句柄在下面关闭。
    unsafe {
        let _ = DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&query as *const STORAGE_PROPERTY_QUERY).cast()),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(buffer.as_mut_ptr().cast()),
            std::mem::size_of_val(&buffer) as u32,
            Some(&mut returned),
            None,
        );
    }
    // SAFETY: 句柄由上面的 CreateFileW 取得，且只在本次调用内使用。
    unsafe {
        let _ = CloseHandle(handle);
    }
    // 不只看返回值：字符串比缓冲长时 DeviceIoControl 返回 ERROR_MORE_DATA，但描述符
    // 已经写入；以实际写回的长度为准，写不回来就当未知，不隐藏。
    if (returned as usize) < std::mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
        return None;
    }
    // SAFETY: 缓冲以 `STORAGE_DEVICE_DESCRIPTOR` 开头且按 8 字节对齐，返回长度已校验。
    let descriptor = unsafe { &*(buffer.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
    Some(descriptor.BusType.0)
}

/// 同一属性句柄上复核身份并提交意图，内容下载和回收由同步提供程序处理。
pub fn request(path: &Path, action: CloudAction) -> PortResult<()> {
    if crate::volume_root(path).is_none() {
        return Err(PortError::Unsupported("仅支持本地同步文件"));
    }
    let file = open_for_attributes(path).map_err(|e| PortError::Io(e.to_string()))?;
    let state = inspect(&file).map_err(|e| PortError::Io(e.to_string()))?;
    if !state.is_some_and(|state| state.can_request(action)) {
        return Err(PortError::Unsupported("文件状态已变化或不支持此操作，请刷新"));
    }
    let pin = match action {
        CloudAction::Keep => CF_PIN_STATE_PINNED,
        CloudAction::Free => CF_PIN_STATE_UNPINNED,
    };
    // SAFETY: 同步调用，句柄持有到调用结束。禁止递归处理目录。
    unsafe { CfSetPinState(file.0, pin, CF_SET_PIN_FLAG_NONE, None) }
        .map_err(|e| PortError::shell(e.code().0, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_executable_is_not_a_cloud_placeholder() {
        let path = std::env::current_exe().expect("测试进程路径");
        let handle = open_for_attributes(&path).expect("打开测试文件属性");
        assert_eq!(inspect(&handle).expect("读取属性标签"), None);
    }

    #[test]
    fn verification_and_unknown_residency_are_not_online_only() {
        let pending = CF_PLACEHOLDER_STATE_PLACEHOLDER | CF_PLACEHOLDER_STATE_PARTIAL;
        assert_eq!(classify(pending, false, Some(2048)), Some(CloudState::NotReady));
        assert_eq!(classify(pending, false, None), Some(CloudState::NotReady));
        let missing = pending | CF_PLACEHOLDER_STATE_PARTIALLY_ON_DISK;
        assert_eq!(classify(missing, false, Some(0)), Some(CloudState::OnlineOnly));
    }

    #[test]
    fn states_require_a_file_placeholder_and_distinguish_pin_intent() {
        let file = CF_PLACEHOLDER_STATE_PLACEHOLDER;
        let partial = file | CF_PLACEHOLDER_STATE_PARTIAL;
        for state in [CF_PLACEHOLDER_STATE_INVALID, CF_PLACEHOLDER_STATE_NO_STATES,
                      file | CF_PLACEHOLDER_STATE_SYNC_ROOT] {
            assert_eq!(classify(state, true, None), None);
        }
        assert_eq!(classify(file, false, None), Some(CloudState::Local));
        assert_eq!(classify(file, true, None), Some(CloudState::Pinned));
        assert_eq!(classify(partial, false, Some(0)), Some(CloudState::OnlineOnly));
        assert_eq!(classify(partial, true, None), Some(CloudState::PinPending));
        assert_eq!(classify(partial | CF_PLACEHOLDER_STATE_PARTIALLY_ON_DISK, false, Some(1024)),
                   Some(CloudState::Partial));
        assert!(!CloudState::PinPending.can_request(CloudAction::Keep));
        assert!(!CloudState::OnlineOnly.can_request(CloudAction::Free));
    }
}

//! 盘符枚举：导航窗格「此电脑」树与后续的容量条都用它。
//!
//! 只做本地枚举，不解析网络位置：`GetVolumeInformationW` 在断开的网络盘上可能阻塞，
//! 所以这里只对 `GetLogicalDrives` 返回的盘符做一次轻量查询，由调用方缓存结果。

use std::path::{Path, PathBuf};

use cabin_core::cloud::CloudTraits;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};

// windows-rs 0.62 没有导出 `DRIVE_*` 常量（只有 `GetDriveTypeW`），
// 数值取自 Win32 `winbase.h`，不会随版本变化。
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;
const DRIVE_RAMDISK: u32 = 6;

/// 一个盘符的容量。`free` 是**当前用户可用**的字节数，`total` 是卷总容量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriveSpace {
    pub free: u64,
    pub total: u64,
}

/// 一个盘符。`label` 是卷标，空串表示没有卷标（此时用 `display_name` 生成默认名）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub path: PathBuf,
    pub label: String,
    /// 文件系统名，例如 NTFS。网络盘与读不到卷信息的盘符为 `None`。
    pub filesystem: Option<String>,
    /// 可用 / 总容量。网络盘不查（断线时 `GetDiskFreeSpaceExW` 会卡），未知时为 `None`。
    pub space: Option<DriveSpace>,
    /// 云存储属性。云盘客户端用盘符挂载同步根时，开启隐藏后这个盘符不再列出。
    pub cloud: CloudTraits,
    drive_type: u32,
}

/// 盘符根是不是映射网络盘（`DRIVE_REMOTE`）。
///
/// 只调 `GetDriveTypeW`：对盘符根不会像 `GetVolumeInformationW` 那样在断线的 SMB 上
/// 卡到超时。卷索引的准入判断（`ui/explorer/update/search.rs`）用同一份判据，
/// 免得 UI 里再抄一遍 `GetDriveTypeW` 与 `DRIVE_*` 数值。
pub fn is_remote_root(root: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let units: Vec<u16> = root.as_os_str().encode_wide().collect();
    if units.len() < 2 {
        return false;
    }
    // 统一成 `X:\`：盘符后必须带反斜杠，`C:` 与 `C:/` 都要归一。
    let text = [units[0], units[1], b'\\' as u16, 0];
    // SAFETY: 以 NUL 结尾的 UTF-16 缓冲在本次调用期间有效。
    unsafe { GetDriveTypeW(PCWSTR(text.as_ptr())) == DRIVE_REMOTE }
}

impl DriveInfo {
    /// 全盘搜索的范围：固定盘、可移动盘、有盘片的光驱，以及后面对可达性单独探测的
    /// 映射网络盘（见 [`remote_search_roots`]）。
    ///
    /// 光驱在这里看卷信息是否读得出来：读到了说明盘片就位，读不到（空驱）就不进范围，
    /// 否则每轮搜索都先撞一次「设备未就绪」。网络盘不在这里判断——`GetVolumeInformationW`
    /// 在断线映射上会卡几秒，只能放到后台线程按需探测。
    pub fn is_search_scope(&self) -> bool {
        match self.drive_type {
            DRIVE_FIXED | DRIVE_REMOVABLE => true,
            DRIVE_CDROM => self.filesystem.is_some(),
            _ => false,
        }
    }

    /// 固定盘与可移动盘支持尝试修改卷标，权限与介质状态由系统调用判定。
    pub fn can_rename_volume(&self) -> bool {
        matches!(self.drive_type, DRIVE_FIXED | DRIVE_REMOVABLE)
    }

    /// 允许打开系统格式化对话框的范围（Files 的 `FormatDriveAction`）：
    /// 固定盘与可移动盘，且不是正在运行系统的那块盘。
    ///
    /// 与 [`Self::can_rename_volume`] 的区别只在系统盘：改卷标允许改系统盘，
    /// 格式化系统盘会把 Windows 整个抹掉，入口直接不给。
    pub fn can_format(&self) -> bool {
        matches!(self.drive_type, DRIVE_FIXED | DRIVE_REMOVABLE)
            && system_drive_letter() != Some(drive_letter(&self.path))
    }

    /// 「发送到 → 驱动器」的范围：固定盘与可移动盘。
    ///
    /// 不能复用 [`Self::is_search_scope`]：全盘搜索把插了盘片的光驱也算进来（只读也能搜），
    /// 而「发送到」要往里**写**，光驱必然失败；映射网络盘在断线时复制会长时间卡住，
    /// 原生 SendTo 也不列它。两条范围不同，各自留一个判据，免得以后改一边带歪另一边。
    pub fn can_send_to(&self) -> bool {
        matches!(self.drive_type, DRIVE_FIXED | DRIVE_REMOVABLE)
    }

    /// 用于详情副标题和无卷标时的名称。
    pub fn kind_label(&self) -> Option<&'static str> {
        match self.drive_type {
            DRIVE_FIXED => Some("本地磁盘"),
            DRIVE_REMOVABLE => Some("可移动磁盘"),
            DRIVE_REMOTE => Some("网络驱动器"),
            DRIVE_CDROM => Some("CD 驱动器"),
            DRIVE_RAMDISK => Some("RAM 磁盘"),
            _ => None,
        }
    }

    /// 导航窗格里显示的文案，与 Explorer 一致：`新加卷 (D:)` / `本地磁盘 (C:)`。
    pub fn display_name(&self) -> String {
        let letter = drive_letter(&self.path);
        if !self.label.is_empty() {
            return format!("{} ({letter}:)", self.label);
        }
        if let Some(fallback) = self.kind_label() {
            format!("{fallback} ({letter}:)")
        } else {
            format!("{letter}:")
        }
    }
}

/// 当前的盘符位图（bit 0 = `A:`）。
///
/// 只有一次 `GetLogicalDrives` 系统调用，不进 COM、不查卷标——用作"盘符集合变了吗"
/// 的轮询判据。UI 每两秒比一次位图，只有变了才去 `drives()` 重新取卷标与容量。
pub fn drive_mask() -> u32 {
    // SAFETY: GetLogicalDrives 无参数、无副作用；失败时返回 0。
    unsafe { GetLogicalDrives() }
}

/// 枚举当前可见盘符。顺序按盘符字母，与 Explorer 的「设备和驱动器」一致。
pub fn drives() -> Vec<DriveInfo> {
    // SAFETY: GetLogicalDrives 无参数、无副作用；失败时返回 0。
    let mask = unsafe { GetLogicalDrives() };
    let mut result = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = char::from(b'A' + index as u8);
        let root = [letter as u16, ':' as u16, '\\' as u16, 0];
        // SAFETY: root 是以 NUL 结尾的 UTF-16 缓冲区，调用期间有效。
        let drive_type = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        // 网络盘在断开时 `GetVolumeInformationW` 可能卡几秒（SMB 超时），
        // 启动路径上不能冒这个险：远程盘直接用类型名。
        let (label, filesystem) = if drive_type == DRIVE_REMOTE {
            (String::new(), None)
        } else {
            volume_metadata(&root)
        };
        // 与卷标同理：网络盘断线时容量查询会阻塞，直接留空。
        let space = if drive_type == DRIVE_REMOTE {
            None
        } else {
            drive_space(&root)
        };
        let path = PathBuf::from(format!("{letter}:\\"));
        // 云盘可以就是一个盘符：本地卷问同步根与存储总线，网络盘 / 光驱不查
        //（CfAPI 与 IOCTL 在断线共享、介质缺失时都可能等超时）。
        let cloud = if drive_type == DRIVE_REMOTE || drive_type == DRIVE_CDROM {
            CloudTraits::LOCAL
        } else {
            crate::cloud::path_cloud_traits(&path)
        };
        result.push(DriveInfo {
            path,
            label,
            filesystem,
            space,
            cloud,
            drive_type,
        });
    }
    result
}

/// 能在本轮搜索里用的映射网络盘：原生「所有磁盘」也覆盖可索引的网络位置。
///
/// 断线的映射盘上 `read_dir` 会卡到 SMB 超时，而这条系统调用不可中断；所以先并行
/// 试列一次根目录，超过预算的根直接跳过（探测线程自己会结束，不拖住搜索）。
/// 只该在后台线程调用——这里会真的访问网络。
pub fn remote_search_roots() -> Vec<PathBuf> {
    let remotes: Vec<PathBuf> = drives()
        .into_iter()
        .filter(|drive| drive.drive_type == DRIVE_REMOTE)
        .map(|drive| drive.path)
        .collect();
    probe_reachable(remotes, REMOTE_PROBE_BUDGET)
}

/// 单个网络根的探测预算。整批共用：映射盘通常只有一两块，串行等待最多几百毫秒，
/// 比让搜索先卡在一个断线共享上强。
const REMOTE_PROBE_BUDGET: std::time::Duration = std::time::Duration::from_millis(400);

/// 返回 `roots` 里能在 `budget` 内列出根目录的那些，保持传入顺序。
fn probe_reachable(roots: Vec<PathBuf>, budget: std::time::Duration) -> Vec<PathBuf> {
    if roots.is_empty() {
        return roots;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    for root in &roots {
        let root = root.clone();
        let sender = sender.clone();
        // 不 join：超时的线程要能被丢下，否则又回到"等 SMB 超时"。
        let _ = std::thread::Builder::new()
            .name("cabin-remote-probe".to_string())
            .spawn(move || {
                let ok = std::fs::read_dir(&root).is_ok();
                let _ = sender.send((root, ok));
            });
    }
    drop(sender);
    let deadline = std::time::Instant::now() + budget;
    let mut reachable = std::collections::HashSet::new();
    while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
        match receiver.recv_timeout(remaining) {
            Ok((root, true)) => {
                reachable.insert(root);
            }
            Ok((_, false)) => {}
            Err(_) => break,
        }
    }
    roots
        .into_iter()
        .filter(|root| reachable.contains(root))
        .collect()
}

fn volume_metadata(root: &[u16]) -> (String, Option<String>) {
    // Win32 规定卷标和文件系统名缓冲区最多需要 MAX_PATH + 1 个单元。
    let mut label = [0u16; 261];
    let mut filesystem = [0u16; 261];
    // SAFETY: 根路径以 NUL 结尾，两个输出缓冲区在调用期间有效。
    let Ok(()) = (unsafe {
        GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            Some(&mut label),
            None,
            None,
            None,
            Some(&mut filesystem),
        )
    }) else {
        return (String::new(), None);
    };
    let text = |buffer: &[u16]| {
        let end = buffer.iter().position(|unit| *unit == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    };
    let filesystem = text(&filesystem);
    (text(&label), (!filesystem.is_empty()).then_some(filesystem))
}

/// 路径所在的卷是不是 NTFS。
///
/// 只给索引宿主用：MFT 枚举与 USN 日志都是 NTFS 专有功能，在 exFAT / FAT32 上
/// `UsnVolume::open` 必然失败，而这条失败路径要先建句柄再试 FSCTL（几百毫秒到几秒，
/// 取决于卷大小与杀软过滤驱动）。先问一句文件系统名，能省掉这次白试。
///
/// 读不到信息（路径不存在 / 权限 / 网络盘超时）一律返回 `false`：回退到扫描索引
/// 本来就是安全的那条路，不需要区分"不是 NTFS"和"问不出来"。
pub fn is_ntfs(path: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;

    let root: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut name = [0u16; 16];
    // SAFETY: root 是以 NUL 结尾的 UTF-16 缓冲区；name 是定长输出缓冲区。
    let ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            None,
            None,
            None,
            None,
            Some(&mut name),
        )
    };
    ok.is_ok() && filesystem_is_ntfs(&name)
}

/// 文件系统名是否为 `NTFS`。单独拆出来是因为它不碰 Win32，能直接单测。
fn filesystem_is_ntfs(name: &[u16]) -> bool {
    const NTFS: [u16; 4] = [b'n' as u16, b't' as u16, b'f' as u16, b's' as u16];
    let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
    // 卷名是 ASCII（NTFS / exFAT / FAT32 / ReFS），逐单元比较即可，不必走 UTF-16 解码。
    // `[u16]` 没有 `eq_ignore_ascii_case`（那是 `[u8]` 的方法）；卷名又保证是 ASCII，
    // 所以直接置小写位来折叠——非字母字符本来就不会出现在这几种名字里。
    name[..end].len() == NTFS.len()
        && name[..end]
            .iter()
            .zip(NTFS)
            .all(|(actual, expected)| *actual | 0x20 == expected)
}

/// 查询盘符的可用 / 总容量。空卷或刚拔出的盘返回 `None`。
fn drive_space(root: &[u16]) -> Option<DriveSpace> {
    let mut free = 0u64;
    let mut total = 0u64;
    // SAFETY: root 以 NUL 结尾；两个输出指针指向本站栈上的有效 u64。
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(root.as_ptr()),
            Some(&mut free as *mut u64),
            Some(&mut total as *mut u64),
            None,
        )
    }
    .ok()?;
    (total > 0).then_some(DriveSpace { free, total })
}

/// 当前系统盘（通常是 `C:`）。读环境变量 `SystemDrive`，缺失时退回 `C`。
fn system_drive_letter() -> Option<char> {
    std::env::var("SystemDrive")
        .ok()
        .and_then(|value| value.chars().next())
        .map(|letter| letter.to_ascii_uppercase())
        .or(Some('C'))
}

/// `C:\` → `C`。只用于显示，不校验路径。
fn drive_letter(path: &std::path::Path) -> char {
    path.to_string_lossy()
        .chars()
        .next()
        .unwrap_or('?')
        .to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(letter: char, label: &str, drive_type: u32) -> DriveInfo {
        DriveInfo {
            path: PathBuf::from(format!("{letter}:\\")),
            label: label.to_string(),
            filesystem: None,
            space: None,
            cloud: CloudTraits::LOCAL,
            drive_type,
        }
    }

    #[test]
    fn labeled_drive_uses_volume_label() {
        assert_eq!(drive('D', "新加卷", DRIVE_FIXED).display_name(), "新加卷 (D:)");
    }

    #[test]
    fn unlabeled_fixed_drive_falls_back_to_local_disk() {
        assert_eq!(drive('C', "", DRIVE_FIXED).display_name(), "本地磁盘 (C:)");
        assert_eq!(
            drive('E', "", DRIVE_REMOVABLE).display_name(),
            "可移动磁盘 (E:)"
        );
    }

    #[test]
    fn enumeration_returns_real_drive_paths() {
        for info in drives() {
            let name = info.path.to_string_lossy();
            assert!(name.len() == 3 && name.ends_with(":\\"), "{name}");
            assert!(!info.display_name().is_empty());
        }
    }

    #[test]
    fn search_scope_covers_media_and_skips_empty_optical_drives() {
        let mut optical = drive('F', "", DRIVE_CDROM);
        assert!(!optical.is_search_scope(), "空光驱不进全盘搜索");
        optical.filesystem = Some("CDFS".to_string());
        assert!(optical.is_search_scope(), "有盘片的光驱可以搜");
        // 网络盘交给 `remote_search_roots` 的可达性探测，不看卷信息。
        assert!(!drive('Z', "", DRIVE_REMOTE).is_search_scope());
        assert!(drive('C', "", DRIVE_FIXED).is_search_scope());
        assert!(drive('E', "", DRIVE_REMOVABLE).is_search_scope());
    }

    #[test]
    fn send_to_scope_leaves_out_optical_and_network_drives() {
        let mut optical = drive('F', "", DRIVE_CDROM);
        assert!(!optical.can_send_to(), "光驱只读，不能作为发送目标");
        optical.filesystem = Some("CDFS".to_string());
        // 有盘片的光驱能搜（`is_search_scope` 为真），但「发送到」仍要往里写，排除。
        assert!(optical.is_search_scope());
        assert!(!optical.can_send_to());
        assert!(!drive('Z', "", DRIVE_REMOTE).can_send_to(), "网络盘断线时复制会卡住");
        assert!(drive('C', "", DRIVE_FIXED).can_send_to());
        assert!(drive('E', "", DRIVE_REMOVABLE).can_send_to());
    }

    #[test]
    fn remote_probe_keeps_only_listable_roots() {
        let existing = std::env::temp_dir();
        let missing = existing.join("cabin-no-such-probe-root-31c2");
        let kept = probe_reachable(
            vec![existing.clone(), missing],
            std::time::Duration::from_secs(2),
        );
        assert_eq!(kept, vec![existing]);
    }

    /// 卷类型名判定：只有 NTFS 五种拼写算真，其它文件系统一律 false。
    #[test]
    fn filesystem_name_detection_is_exact() {
        let wide = |text: &str| -> Vec<u16> {
            text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>()
        };
        assert!(filesystem_is_ntfs(&wide("NTFS")));
        assert!(filesystem_is_ntfs(&wide("ntfs")), "卷名大小写不固定");
        assert!(!filesystem_is_ntfs(&wide("exFAT")));
        assert!(!filesystem_is_ntfs(&wide("FAT32")));
        assert!(!filesystem_is_ntfs(&wide("ReFS")));
        assert!(!filesystem_is_ntfs(&wide("")));
        assert!(!filesystem_is_ntfs(&[]));
        assert!(!filesystem_is_ntfs(&wide("NTFSX")), "前缀相同但更长不算");
    }

    /// 真实调用：临时目录所在的卷要么是 NTFS，要么（在不常见的机器上）不是，
    /// 但同一个路径连问两次必须给同一个答案——这条挡的是"拿错缓冲区"。
    #[test]
    fn is_ntfs_is_stable_for_a_real_path() {
        let temp = std::env::temp_dir();
        assert_eq!(is_ntfs(&temp), is_ntfs(&temp));
        // 不存在的路径问不出信息，按"不是 NTFS"处理。
        assert!(!is_ntfs(std::path::Path::new(r"\\?\C:\__cabin_no_such_dir__")));
    }

    #[test]
    fn format_scope_excludes_system_and_non_disk_drives() {
        assert!(!drive('E', "", DRIVE_REMOTE).can_format());
        assert!(!drive('E', "", DRIVE_CDROM).can_format());
        assert!(!drive('E', "", DRIVE_RAMDISK).can_format());
        // 系统盘不能格式化；用环境变量推出的盘符来断言，避免测试机系统盘不在 C。
        let system = system_drive_letter().unwrap_or('C');
        assert!(!drive(system, "", DRIVE_FIXED).can_format(), "系统盘不能格式化");
        let other = if system == 'D' { 'E' } else { 'D' };
        assert!(drive(other, "", DRIVE_FIXED).can_format(), "其它固定盘可以格式化");
        assert!(drive(other, "", DRIVE_REMOVABLE).can_format(), "可移动盘可以格式化");
    }
}

//! 「粘贴快捷方式」：为剪贴板项目在目标目录里各建一个 `.lnk`。
//!
//! 走 `IShellLinkW` + `IPersistFile`，与 Explorer 的「创建快捷方式」同一条通路：
//! 写出来的 `.lnk` 带工作目录与描述，第三方程序读它时行为和原生一致。
//!
//! 只能在 Shell STA 线程上调用（`IShellLinkW` 是 COM 对象，本 crate 的约定见 `lib.rs`）。

use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cabin_core::id::EntryId;
use cabin_core::naming::{split_extension, unique_new_name, validate};
use cabin_core::ports::{PortError, PortResult};
use cabin_core::undo::{ShortcutChange, ShortcutFileStamp};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_SHARING_VIOLATION, FILETIME, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FileDispositionInfo, GetFileInformationByHandle, MoveFileW, SetFileInformationByHandle,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ,
};
use windows::Win32::System::SystemServices::SFGAO_FOLDER;
use windows::Win32::UI::Shell::{
    GPFIDL_DEFAULT, IShellLinkW, SHGetPathFromIDListEx, SIGDN_NORMALDISPLAY, SLGP_RAWPATH, ShellLink,
};
use windows::core::{HRESULT, HSTRING, Interface};

use crate::{com, pidl};

/// 原生在名字里追加的后缀：`报告.docx` → `报告 - 快捷方式.lnk`。
const SUFFIX: &str = " - 快捷方式";

/// 一组快捷方式的实际完成结果。失败之前的链接仍可撤销。
#[derive(Debug, Default)]
pub struct ShortcutReport {
    pub completed: Vec<ShortcutChange>,
    pub error: Option<PortError>,
}

/// 读取快捷方式已保存的文件系统目标，保留原始 Unicode 路径。
pub(crate) fn read_file_target(path: &Path) -> PortResult<PathBuf> {
    require_shortcut_path(path)?;
    let link = new_shell_link()?;
    let file: IPersistFile = link.cast().map_err(com::map_error)?;
    // SAFETY: 使用只读加载且不调用 Resolve，Shell 无需搜索或更新快捷方式。
    unsafe { file.Load(&HSTRING::from(path.as_os_str()), STGM_READ) }.map_err(com::map_error)?;
    let mut buffer = vec![0u16; 32_768];
    // SAFETY: GetIDList 返回的 PIDL 归 COM 任务分配器所有。仅在它存活时读取。
    let stored_pidl = unsafe { link.GetIDList() }.map_err(com::map_error)?;
    let filesystem = if stored_pidl.is_null() {
        false
    } else {
        // SAFETY: stored_pidl is owned by this call, and the buffer is writable.
        unsafe {
            let filesystem = SHGetPathFromIDListEx(stored_pidl, &mut buffer, GPFIDL_DEFAULT);
            CoTaskMemFree(Some(stored_pidl.cast()));
            filesystem.as_bool()
        }
    };
    if !filesystem {
        // 老式链接可能只有 LinkInfo 路径，没有 Shell IDList。
        buffer.fill(0);
        // SAFETY: 可写缓冲区长度由绑定传入。RAWPATH 取原存路径，不解析链接。
        unsafe { link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) }
            .map_err(com::map_error)?;
    }
    let end = buffer.iter().position(|&unit| unit == 0).ok_or(PortError::NotFound)?;
    let target = PathBuf::from(OsString::from_wide(&buffer[..end]));
    if !target.is_absolute() {
        return Err(PortError::Unsupported("快捷方式目标没有绝对文件系统路径"));
    }
    // GetIDList/GetPath 可以返回已删除项目的原路径。只在目标仍存在时才导航。
    fs::metadata(&target).map_err(io_error)?;
    Ok(target)
}

/// 给 `items` 在 `dest` 目录里各建一个快捷方式，返回创建的路径。
pub(crate) fn create(items: &[EntryId], dest: &EntryId) -> PortResult<Vec<PathBuf>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let Some(dest_dir) = dest.as_path() else {
        return Err(PortError::Unsupported("虚拟位置里的快捷方式"));
    };
    let stage = ShortcutStage::create(dest_dir)?;
    let mut created = Vec::with_capacity(items.len());
    for item in items {
        let (link, stem) = link_target(item)?;
        stage.write(&link)?;
        created.push(stage.commit_new(&stem, dest_dir)?);
    }
    Ok(created)
}

pub(crate) fn create_with_history(items: &[EntryId], dest: &EntryId) -> PortResult<ShortcutReport> {
    let dest = dest.as_path().ok_or(PortError::Unsupported("虚拟位置里的快捷方式"))?;
    let stage = ShortcutStage::create(dest)?;
    Ok(run_batch(items, |item| {
        let (link, stem) = link_target(item)?;
        stage.write(&link)?;
        let staged = open_link(&stage.file)?;
        let before = stamp(&staged)?;
        let path = stage.commit_new(&stem, dest)?;
        let stamp = stamp(&staged).unwrap_or(before);
        Ok(ShortcutChange { target: item.clone(), path, stamp })
    }))
}

pub(crate) fn replay(changes: &[ShortcutChange], redo: bool) -> ShortcutReport {
    if redo {
        return run_batch(changes, |change| {
            require_shortcut_path(&change.path)?;
            let dest = change.path.parent().ok_or(PortError::NotFound)?;
            let stage = ShortcutStage::create(dest)?;
            let (link, _) = link_target(&change.target)?;
            stage.write(&link)?;
            let staged = open_link(&stage.file)?;
            let before = stamp(&staged)?;
            // 保留历史中的实际名称。用户占用了原名时 MoveFileW 直接失败。
            stage.commit_exact(&change.path)?;
            let stamp = stamp(&staged).unwrap_or(before);
            Ok(ShortcutChange { stamp, ..change.clone() })
        });
    }
    run_batch(changes, remove_created_link)
}

fn require_shortcut_path(path: &Path) -> PortResult<()> {
    if path.is_absolute() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk")) {
        Ok(())
    } else {
        Err(PortError::Unsupported("快捷方式需要绝对 .lnk 路径"))
    }
}

fn remove_created_link(change: &ShortcutChange) -> PortResult<ShortcutChange> {
    require_shortcut_path(&change.path)?;
    // 保持同一个句柄直到删除完成，期间禁写入及重新命名，不能按路径重新打开删除。
    let file = fs::File::options()
        .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&change.path)
        .map_err(io_error)?;
    if stamp(&file)? != change.stamp {
        return Err(PortError::Io("快捷方式已被替换或编辑".into()));
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: file 持有 DELETE 权限，传入有效的 FILE_DISPOSITION_INFO。关闭句柄后移除这一个链接。
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()), FileDispositionInfo,
            (&raw const disposition).cast(), std::mem::size_of_val(&disposition) as u32,
        )
    }.map_err(com::map_error)?;
    Ok(change.clone())
}

fn run_batch<T>(
    items: &[T],
    mut apply: impl FnMut(&T) -> PortResult<ShortcutChange>,
) -> ShortcutReport {
    let mut report = ShortcutReport::default();
    for item in items {
        match apply(item) {
            Ok(change) => report.completed.push(change),
            Err(error) => {
                report.error = Some(error);
                break;
            }
        }
    }
    report
}

fn io_error(error: std::io::Error) -> PortError {
    if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) {
        return PortError::InUse;
    }
    match error.kind() {
        std::io::ErrorKind::NotFound => PortError::NotFound,
        std::io::ErrorKind::PermissionDenied => PortError::AccessDenied,
        _ => PortError::Io(error.to_string()),
    }
}

fn open_link(path: &Path) -> PortResult<fs::File> {
    // 不跟随可能在撤销前替换了原文件的链接。
    fs::File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(io_error)
}

fn stamp(file: &fs::File) -> PortResult<ShortcutFileStamp> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file 持有活动句柄，info 是有效的输出缓冲区。
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(com::map_error)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).0 != 0 {
        return Err(PortError::Io("快捷方式已被替换".into()));
    }
    let time = |value: FILETIME| (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime);
    Ok(ShortcutFileStamp {
        volume: info.dwVolumeSerialNumber,
        file: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        created: time(info.ftCreationTime),
        modified: time(info.ftLastWriteTime),
    })
}

pub(crate) fn new_shell_link() -> PortResult<IShellLinkW> {
    // SAFETY: 在 STA 线程上创建；对象生命周期覆盖本函数。
    unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.map_err(com::map_error)
}

fn link_target(item: &EntryId) -> PortResult<(IShellLinkW, String)> {
    let link = new_shell_link()?;
    if let Some(path) = item.as_path() {
        let is_dir = fs::metadata(path).map_err(io_error)?.is_dir();
        // SAFETY: link 由当前 STA 创建，宽字符串在各自调用期间有效。
        unsafe { link.SetPath(&HSTRING::from(path.as_os_str())) }.map_err(com::map_error)?;
        if let Some(parent) = path.parent() {
            // SAFETY: 工作目录让后续的程序启动从确定的位置开始。
            unsafe { link.SetWorkingDirectory(&HSTRING::from(parent.as_os_str())) }.map_err(com::map_error)?;
        }
        let name = if is_dir { path.file_name() } else { path.file_stem() };
        let label = name.map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "项目".into());
        return Ok((link, label));
    }
    let shell_item = com::item(item)?;
    let title = com::display_name(&shell_item, SIGDN_NORMALDISPLAY).ok_or(PortError::NotFound)?;
    // SAFETY: 只查询 Shell 项目类型，目录的带点名称要完整保留。
    let attrs = unsafe { shell_item.GetAttributes(SFGAO_FOLDER) }.map_err(com::map_error)?;
    let label = if attrs.0 & SFGAO_FOLDER.0 != 0 { title } else { split_extension(&title).0.to_owned() };
    let target = pidl::OwnedPidl::new(&com::pidl_bytes(item)?)?;
    // SAFETY: SetIDList 复制当前绝对 PIDL，无需把虚拟解析名称误当成磁盘路径。
    unsafe { link.SetIDList(target.as_ptr()) }.map_err(com::map_error)?;
    Ok((link, label))
}

struct ShortcutStage {
    dir: PathBuf,
    file: PathBuf,
}

impl ShortcutStage {
    fn create(dest: &Path) -> PortResult<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = dest.join(format!(".cabin-link-{}-{serial}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self { file: dir.join("item.lnk"), dir }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(PortError::Io(error.to_string())),
            }
        }
    }

    fn write(&self, link: &IShellLinkW) -> PortResult<()> {
        let file: IPersistFile = link.cast().map_err(com::map_error)?;
        let temporary = HSTRING::from(self.file.as_os_str());
        // SAFETY: 在同一卷先保存完整链接，公开目标由 MoveFileW 无覆盖地提交。
        unsafe { file.Save(&temporary, true) }.map_err(com::map_error)
    }

    fn move_into(&self, path: &Path) -> windows::core::Result<()> {
        let temporary = HSTRING::from(self.file.as_os_str());
        let target = HSTRING::from(path.as_os_str());
        // SAFETY: 两个以 0 结尾的路径都在本次调用中有效。MoveFileW 保留原有项目。
        unsafe { MoveFileW(&temporary, &target) }
    }

    fn commit_exact(&self, path: &Path) -> PortResult<()> {
        self.move_into(path).map_err(com::map_error)
    }

    fn commit_new(&self, stem: &str, dest: &Path) -> PortResult<PathBuf> {
        let suggested = format!("{stem}{SUFFIX}");
        // 预留自动编号的空间，非法的 Shell 显示名退回通用名称。
        let base = if validate(&format!("{suggested} (9999).lnk")).is_ok() {
            suggested
        } else {
            format!("项目{SUFFIX}")
        };
        for _ in 0..32 {
            let name = unique_new_name(&base, ".lnk", |name| dest.join(name).symlink_metadata().is_ok());
            let path = dest.join(name);
            match self.move_into(&path) {
                Ok(()) => return Ok(path),
                Err(error) if [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS].into_iter()
                    .any(|code| error.code() == HRESULT::from_win32(code.0)) => {}
                Err(error) => return Err(com::map_error(error)),
            }
        }
        Err(PortError::Io("快捷方式名称持续冲突".into()))
    }
}

impl Drop for ShortcutStage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
        let _ = fs::remove_dir(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ShellHost;
    use std::sync::Arc;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-lnk-{}-{tag}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        // 8.3 短名开启的账户下 `temp_dir()` 可能给出 `RUNNER~1`，而 Shell 读回快捷方式
        // 目标是长名；用长名做期望值，两端才可比。`canonicalize` 的 `\\?\` 前缀只去掉。
        let resolved = std::fs::canonicalize(&dir).unwrap_or(dir);
        match resolved.to_string_lossy().strip_prefix(r"\\?\") {
            Some(stripped) => PathBuf::from(stripped),
            None => resolved,
        }
    }

    #[test]
    fn shortcut_icons_are_readable_at_list_and_grid_sizes() {
        let dir = scratch("icon");
        let target = dir.join("图标测试.txt");
        std::fs::write(&target, b"x").expect("写目标");
        let host = ShellHost::spawn().expect("启动 Shell");
        let links = host.create_shortcuts(&[EntryId::from(target)], &EntryId::from(dir.clone()))
            .expect("创建快捷方式");
        let id = EntryId::from(links[0].clone());
        for px in [16, 96] {
            let bitmap = host.icon_for(&id, px).expect("读取链接图标");
            assert!(bitmap.width > 0 && bitmap.height > 0);
            assert_eq!(bitmap.pixels.len(), bitmap.width as usize * bitmap.height as usize * 4);
        }
        std::fs::remove_dir_all(dir).expect("释放测试目录");
    }

    #[test]
    fn creates_a_shortcut_next_to_the_target() {
        let dir = scratch("one");
        let target = dir.join("目标.txt");
        std::fs::write(&target, b"x").expect("写文件");

        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let id = EntryId::from_path(Arc::from(target.as_path()));
        let dest = EntryId::from_path(Arc::from(dir.as_path()));
        let created = host
            .create_shortcuts(&[id], &dest)
            .unwrap_or_else(|error| panic!("创建快捷方式应成功：{error:?}"));

        assert_eq!(created.len(), 1);
        assert_eq!(
            created[0].file_name().unwrap().to_string_lossy(),
            "目标 - 快捷方式.lnk"
        );
        assert!(created[0].exists(), "快捷方式没有落盘");

        // 再建一次应当自动编号，而不是覆盖。
        let second = host
            .create_shortcuts(
                &[EntryId::from_path(Arc::from(target.as_path()))],
                &dest,
            )
            .expect("第二次创建也应成功");
        assert_eq!(
            second[0].file_name().unwrap().to_string_lossy(),
            "目标 - 快捷方式 (2).lnk"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reads_the_stored_target_and_reports_a_broken_shortcut() {
        let dir = scratch("read");
        let source = dir.join("会被删除的目标.txt");
        fs::write(&source, b"source").expect("写入目标文件");
        let host = ShellHost::spawn().expect("启动 Shell STA");
        let mut links = host.create_shortcuts(&[EntryId::from(source.as_path())], &EntryId::from(dir.as_path()))
            .expect("保存真实快捷方式");
        let link = links.pop().expect("创建了一个快捷方式");
        let contents = fs::read(&link).expect("读取保存的链接");
        assert_eq!(host.shortcut_file_target(link.clone()), Ok(source.clone()));
        fs::remove_file(&source).expect("删掉源文件");
        assert_eq!(host.shortcut_file_target(link.clone()), Err(PortError::NotFound));
        assert_eq!(fs::read(&link).expect("快捷方式还在"), contents);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn records_partial_shortcut_drops_and_never_overwrites_a_redo_conflict() {
        let dir = scratch("drop");
        let source = dir.join("源文件.txt");
        let dest = dir.join("target");
        fs::create_dir(&dest).expect("创建目标目录");
        fs::write(&source, b"source").expect("写入要拖动的文件");
        let host = ShellHost::spawn().expect("启动 Shell STA");
        let report = host.create_shortcuts_with_history(
            vec![EntryId::from(source.as_path()), EntryId::from(dir.join("找不到的文件.txt"))],
            EntryId::from(dest.as_path()),
        ).expect("拖放执行");
        assert_eq!(report.completed.len(), 1);
        assert_eq!(report.error, Some(PortError::NotFound));
        let link = report.completed[0].path.clone();
        assert_eq!(link.parent(), Some(dest.as_path()));
        assert_eq!(host.shortcut_file_target(link.clone()), Ok(source.clone()));
        assert_eq!(fs::read(&source).expect("源文件仍然存在"), b"source");

        // 用外部编辑模拟历史记录已经失效，不允许撤销误删这份文件。
        fs::remove_file(&link).expect("移除旧快捷方式");
        fs::write(&link, b"replacement").expect("其他进程占用该路径");
        let undo = host.replay_shortcuts(report.completed.clone(), false).expect("提交撤销");
        assert!(undo.completed.is_empty());
        assert_eq!(undo.error, Some(PortError::Io("快捷方式已被替换或编辑".into())));
        let redo = host.replay_shortcuts(report.completed.clone(), true).expect("提交重做");
        assert!(redo.completed.is_empty() && redo.error.is_some());
        assert_eq!(fs::read(&link).expect("同名替代文件仍然存在"), b"replacement");
        fs::remove_file(&link).expect("解除冲突");

        let replayed = host.replay_shortcuts(report.completed, true).expect("重做原路径");
        assert!(replayed.error.is_none());
        assert_eq!(replayed.completed[0].path, link);
        let writer = fs::File::options().write(true).open(&link).expect("以写入权限占用快捷方式");
        let busy = host.replay_shortcuts(replayed.completed.clone(), false).expect("提交撤销");
        assert_eq!(busy.error, Some(PortError::InUse));
        assert!(busy.completed.is_empty() && link.exists());
        drop(writer);
        let removed = host.replay_shortcuts(replayed.completed, false).expect("撤销实际重新生成的链接");
        assert!(removed.error.is_none());
        assert!(!link.exists());
        assert_eq!(fs::read(&source).expect("撤销只删除快捷方式"), b"source");
        fs::remove_dir_all(&dir).ok();
    }
}

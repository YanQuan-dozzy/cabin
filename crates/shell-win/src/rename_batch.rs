//! 批量改名共用一个系统文件操作，逐项记录 Shell 返回的实际名称。

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex};

use cabin_core::id::EntryId;
use cabin_core::naming::{self, RenameChange};
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::UI::Shell::{
    FOF_RENAMEONCOLLISION, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, implement};

use crate::{com, fileop, is_local_file_path};

/// 新的批量命名请求或历史中的明确映射。
#[derive(Debug)]
pub enum RenameBatchRequest {
    Numbered { stem: String, sources: Vec<(String, bool)> },
    Exact(Vec<RenameChange>),
}

/// 已确认实际改名的项目和第一个失败原因。
#[derive(Debug, Default)]
pub struct RenameBatchReport {
    pub completed: Vec<RenameChange>,
    pub error: Option<PortError>,
}

pub(crate) fn run(owner: isize, dir: &Path, request: RenameBatchRequest) -> PortResult<RenameBatchReport> {
    // 按子路径判定盘符，盘根本身没有 file_name。
    if !is_local_file_path(&dir.join("cabin")) {
        return Err(PortError::Unsupported("批量重命名需要本地文件夹"));
    }
    let changes = match request {
        RenameBatchRequest::Numbered { stem, sources } => {
            let existing = fs::read_dir(dir)
                .and_then(|entries| entries.map(|entry| Ok(entry?.file_name())).collect::<Result<Vec<_>, _>>())
                .map_err(io_error)?;
            naming::numbered_renames(&stem, &sources, existing.iter().filter_map(|name| name.to_str()))
                .map_err(|error| PortError::Io(error.to_string()))?
        }
        RenameBatchRequest::Exact(changes) => changes,
    };
    if changes.is_empty() {
        return Ok(RenameBatchReport::default());
    }
    for change in &changes {
        naming::validate(&change.from).and_then(|()| naming::validate(&change.to))
            .map_err(|error| PortError::Io(error.to_string()))?;
    }

    // 即使预检后发生并发创建，原生引擎也不能覆盖占位项。回调会给出实际写入的名字。
    let operation = fileop::create_operation(owner, FOF_RENAMEONCOLLISION)?;
    let mut pending = Vec::new();
    let mut report = RenameBatchReport::default();
    for change in changes {
        let source = dir.join(&change.from);
        if let Err(error) = check_paths(&source, &dir.join(&change.to)) {
            report.error.get_or_insert(error);
            continue;
        }
        let item = com::item(&EntryId::from(source.as_path()))?;
        let result = Arc::new(Mutex::new(None));
        let sink: IFileOperationProgressSink = RenameProgress(Arc::clone(&result)).into();
        // SAFETY: 文件操作与项目均来自此 Shell STA，接口与名称会由 RenameItem 留存。
        unsafe { operation.RenameItem(&item, &HSTRING::from(change.to.as_str()), &sink) }
            .map_err(com::map_error)?;
        pending.push((change, result));
    }
    if pending.is_empty() {
        return Ok(report);
    }
    let operation_error = fileop::finish_operation(&operation).err();
    for (change, result) in pending {
        match result.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take() {
            Some(Ok(actual)) if actual != change.from => {
                report.completed.push(RenameChange { from: change.from, to: actual });
            }
            Some(Ok(_)) => {
                report.error.get_or_insert_with(|| PortError::Io("Shell 保留了项目的原名称".into()));
            }
            Some(Err(error)) => { report.error.get_or_insert(error); }
            None => { report.error.get_or_insert_with(|| {
                operation_error.clone().unwrap_or_else(|| PortError::Io("Shell 未报告项目的重命名结果".into()))
            }); }
        }
    }
    report.error = operation_error.or(report.error);
    Ok(report)
}

fn check_paths(source: &Path, target: &Path) -> PortResult<()> {
    fs::symlink_metadata(source).map_err(io_error)?;
    match fs::symlink_metadata(target) {
        Ok(_) => Err(PortError::Io(format!("此名称已被占用：{}", target.display()))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

fn io_error(error: std::io::Error) -> PortError {
    match error.kind() {
        ErrorKind::NotFound => PortError::NotFound,
        ErrorKind::PermissionDenied => PortError::AccessDenied,
        _ => PortError::Io(error.to_string()),
    }
}

#[implement(IFileOperationProgressSink)]
struct RenameProgress(Arc<Mutex<Option<PortResult<String>>>>);

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for RenameProgress_Impl {
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, hr: HRESULT, created: Ref<IShellItem>) -> windows::core::Result<()> {
        let result = hr.ok().map_err(fileop::operation_error).and_then(|()| {
            let path = created.as_ref().and_then(|item| com::display_name(item, SIGDN_FILESYSPATH));
            path.as_deref().and_then(|path| Path::new(path).file_name())
                .and_then(|name| name.to_str()).map(str::to_owned)
                .ok_or_else(|| PortError::Io("Shell 未返回改名后的文件名".into()))
        });
        *self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(result);
        Ok(())
    }

    fn StartOperations(&self) -> windows::core::Result<()> { Ok(()) }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> { Ok(()) }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> { Ok(()) }
    fn ResetTimer(&self) -> windows::core::Result<()> { Ok(()) }
    fn PauseTimer(&self) -> windows::core::Result<()> { Ok(()) }
    fn ResumeTimer(&self) -> windows::core::Result<()> { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_successful_rename_without_replacing_occupied_target() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("cabin-rename-batch-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for (name, bytes) in [("first.txt", b"1"), ("second.txt", b"2"), ("occupied.txt", b"3")] {
            fs::write(dir.join(name), bytes).unwrap();
        }
        let first = RenameChange { from: "first.txt".into(), to: "renamed.txt".into() };
        let blocked = RenameChange { from: "second.txt".into(), to: "occupied.txt".into() };
        let host = crate::ShellHost::spawn().unwrap();
        let report = host.rename_batch(0, dir.clone(), RenameBatchRequest::Exact(vec![first.clone(), blocked])).unwrap();
        assert_eq!(report.completed, [first]);
        assert!(report.error.is_some());
        assert_eq!(fs::read(dir.join("renamed.txt")).unwrap(), b"1");
        assert_eq!(fs::read(dir.join("second.txt")).unwrap(), b"2");
        assert_eq!(fs::read(dir.join("occupied.txt")).unwrap(), b"3");
        fs::remove_dir_all(&dir).unwrap();
    }
}

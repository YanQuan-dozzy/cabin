//! 文件操作：`IFileOperation` 包装。
//!
//! 为什么必须走 `IFileOperation` 而不是 `std::fs::copy` / `remove_dir_all`：
//! 进度、UAC、撤销（`Ctrl+Z`）、"进回收站"、超大文件的分块与稀疏区，
//! 全都由 Shell 负责。自己实现等于把 Explorer 二十多年踩过的坑重踩一遍。
//!
//! ## 一个容易踩的点
//!
//! `IFileOperation` 是**先攒操作、后执行**：`CopyItems` 只是往队列里塞一条，真正的 I/O
//! 发生在 `PerformOperations`。所以任何一条入队失败都必须直接返回——否则会把"半套操作"
//! 执行掉（比如复制成功的部分已经落盘，而用户以为整批失败了）。

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cabin_core::id::EntryId;
use cabin_core::ports::{
    AbortHandle, FileOp, NewFileContents, PortError, PortResult, ProgressSink,
};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    COPYENGINE_E_CANCELLED, COPYENGINE_E_USER_CANCELLED, FILEOPERATION_FLAGS, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_RENAMEONCOLLISION, FOF_SILENT,
    FOFX_SHOWELEVATIONPROMPT, FOLDERID_CommonTemplates, FOLDERID_Templates, FileOperation,
    IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    IShellLibrary, LSF_FAILIFTHERE, SIGDN_FILESYSPATH, ShellLibrary,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, implement};

use crate::com::{self, map_error};

/// 执行一次文件操作，阻塞到 Shell 完成（或用户中止）。
///
/// 没有进度中心时（撤销、新建、重命名等短操作）沿用系统自带的进度与确认对话框。
pub(crate) fn perform(owner: isize, op: &FileOp) -> PortResult<()> {
    perform_inner(owner, op, None, AbortHandle::default(), false)
}

/// 带自绘进度中心的执行入口：Shell 不再弹自己的进度框，进度与取消都走 `sink`。
pub(crate) fn perform_with_progress(
    owner: isize,
    op: &FileOp,
    sink: Box<dyn ProgressSink>,
    abort: AbortHandle,
) -> PortResult<()> {
    perform_inner(owner, op, Some(sink), abort, false)
}

/// 与 [`perform_with_progress`] 相同，但调用方**已经创建**目标目录且它必定为空。
///
/// 只有「解压到本次新建的文件夹」走这条：目标里不可能有同名项，系统的名称冲突确认
/// 只会多出一个没人看得懂的弹窗。不要把它当成通用的「静默」开关——普通复制 / 移动
/// 的目标目录里可能有同名文件，必须保留系统确认（见 `use_shell_conflict_dialog`）。
pub(crate) fn perform_with_progress_trusting_new_destination(
    owner: isize,
    op: &FileOp,
    sink: Box<dyn ProgressSink>,
    abort: AbortHandle,
) -> PortResult<()> {
    perform_inner(owner, op, Some(sink), abort, true)
}

fn perform_inner(
    owner: isize,
    op: &FileOp,
    sink: Option<Box<dyn ProgressSink>>,
    abort: AbortHandle,
    trust_new_empty_dest: bool,
) -> PortResult<()> {
    // 回收站还原要在回收站命名空间里找项，自己建 `IFileOperation`（见 `recycle.rs`）；
    // 提前返回，避免为它多建一个用不上的操作对象。
    if let FileOp::RestoreDeleted { items } = op {
        return crate::recycle::restore_deleted(owner, items).map(|_| ());
    }
    if let FileOp::NewFile { parent, name, contents } = op {
        return create_file(owner, parent, name, contents);
    }
    if let FileOp::RenameMany { dir, changes } = op {
        let report = crate::rename_batch::run(
            owner, dir, crate::rename_batch::RenameBatchRequest::Exact(changes.clone()),
        )?;
        return report.error.map_or(Ok(()), Err);
    }
    if let FileOp::ReplayShortcuts { changes, redo } = op {
        return crate::shortcut::replay(changes, *redo).error.map_or(Ok(()), Err);
    }
    if let FileOp::SetAttributes { changes, redo } = op {
        return crate::attrs::apply_changes(changes, *redo);
    }

    match op {
        FileOp::Copy { dest, .. } | FileOp::Move { dest, .. } if dest.is_known_virtual() => {
            return Err(PortError::Unsupported("请使用目标 Shell 文件夹的粘贴命令"));
        }
        _ => {}
    }

    // 永久删除（Shift+Delete）：确认框由 UI 自绘，这里不再弹系统确认，也**不加**
    // `FOF_ALLOWUNDO`——加了就变回"进回收站"。
    // 删除进回收站：允许撤销（`Ctrl+Z` 能捞回来），且不弹确认框。
    //
    // `FOF_NOCONFIRMATION` 同时把"同名冲突"的默认答案定成**覆盖**（不加
    // `FOF_RENAMEONCOLLISION` 时）。覆盖是用户明确选过的结果，所以冲突预检必须在
    // UI 层先做：见 `FileOp::Copy` 的 `rename_on_collision`。
    let mut flags = match op {
        FileOp::Delete {
            permanent: false, ..
        } => FOF_ALLOWUNDO,
        _ => FILEOPERATION_FLAGS::default(),
    };
    if matches!(
        op,
        FileOp::Copy {
            rename_on_collision: true,
            ..
        } | FileOp::Move {
            rename_on_collision: true,
            ..
        }
    ) {
        flags |= FOF_RENAMEONCOLLISION;
    }
    let confirm_conflicts = match op {
        FileOp::Copy { items, dest, .. } | FileOp::Move { items, dest, .. } => {
            conflict_confirmation(items, dest, trust_new_empty_dest)
        }
        _ => false,
    };
    if !confirm_conflicts {
        flags |= FOF_NOCONFIRMATION;
    }
    // 自绘进度中心负责显示进度时，不要再让 Shell 弹一份进度框；需要系统确认冲突时
    // 仍保留系统对话框（`confirm_conflicts` 为真时不加 `FOF_SILENT`）。
    if sink.is_some() && !confirm_conflicts {
        flags |= FOF_SILENT;
    }
    let operation = create_operation_inner(owner, flags)?;
    // 记录"取消是否真的交给了 Shell"：只有回调返回过取消，`PerformOperations` 才可能
    // 因为它停下。光看 `AbortHandle` 会把"操作完成之后才按 Esc"也算成取消。
    let interrupted = Arc::new(AtomicBool::new(false));
    let bridge: Option<IFileOperationProgressSink> = sink.map(|sink| {
        ProgressBridge {
            sink: Mutex::new(sink),
            abort: abort.clone(),
            interrupted: Arc::clone(&interrupted),
        }
        .into()
    });
    let cookie = match &bridge {
        // SAFETY: 与 `PerformOperations` 在同一 Shell STA 上注册，接口活到 `Unadvise`。
        Some(bridge) => Some(unsafe { operation.Advise(bridge) }.map_err(map_error)?),
        None => None,
    };

    // SAFETY: 每个分支都在 STA 线程上、且在 `PerformOperations` 之前完成入队。
    unsafe {
        match op {
            FileOp::Copy { items, dest, .. } => {
                let target = com::item(dest)?;
                for item in items {
                    let source = com::item(item)?;
                    // 新名字传 null：沿用原名。同名时是否自动改名由
                    // `rename_on_collision`（上方的 `FOF_RENAMEONCOLLISION`）决定。
                    operation
                        .CopyItem(
                            &source,
                            &target,
                            PCWSTR::null(),
                            None::<&IFileOperationProgressSink>,
                        )
                        .map_err(map_error)?;
                }
            }
            FileOp::Move { items, dest, .. } => {
                let target = com::item(dest)?;
                for item in items {
                    let source = com::item(item)?;
                    operation
                        .MoveItem(
                            &source,
                            &target,
                            PCWSTR::null(),
                            None::<&IFileOperationProgressSink>,
                        )
                        .map_err(map_error)?;
                }
            }
            // 还原与文件创建在此之前已交给各自的操作。
            FileOp::RestoreDeleted { .. } | FileOp::NewFile { .. } | FileOp::RenameMany { .. }
            | FileOp::ReplayShortcuts { .. } | FileOp::SetAttributes { .. } => {}
            FileOp::Delete { items, .. } => {
                for item in items {
                    let source = com::item(item)?;
                    operation
                        .DeleteItem(&source, None::<&IFileOperationProgressSink>)
                        .map_err(map_error)?;
                }
            }
            FileOp::Rename { item, new_name } => {
                let target = com::item(item)?;
                let name = HSTRING::from(new_name.as_str());
                // pfopsitem 传 null：不需要逐项进度回调（系统进度条负责）。
                operation
                    .RenameItem(&target, &name, None::<&IFileOperationProgressSink>)
                    .map_err(map_error)?;
            }
            FileOp::NewFolder { parent, name } => {
                let target = com::item(parent)?;
                let name = HSTRING::from(name.as_str());
                // 模板名传 null：新建的是空文件夹，不基于模板。
                operation
                    .NewItem(
                        &target,
                        FILE_ATTRIBUTE_DIRECTORY.0,
                        &name,
                        PCWSTR::null(),
                        None::<&IFileOperationProgressSink>,
                    )
                    .map_err(map_error)?;
            }
        }
    }

    let result = finish_operation(&operation);
    if let Some(cookie) = cookie {
        // SAFETY: 与上面的 `Advise` 配对；操作已结束，不再有回调。
        unsafe {
            let _ = operation.Unadvise(cookie);
        }
    }
    // 结果优先，`AbortHandle` 只作旁证。旧写法无条件 `abort.is_cancelled()` 会把
    // 「整批复制真完成、用户随后才按 Esc」翻译成 `Err(Cancelled)`，解压路径据此
    // 删掉整份成果（见 extract.rs 的 settle_extract）。取消的判定权归结果本身：
    // 只有回调确实向 Shell 返回过取消（`interrupted`），或 Shell 自报中止
    // （`finish_operation` → `Err(Cancelled)`），才按取消上报。
    resolve_operation_result(result, interrupted.load(Ordering::Acquire))
}

/// 把 Shell 的最终结果与「回调是否真的返回过取消」合成对外结论。
///
/// 成功结果不能被晚到的取消标志覆盖；但一旦取消真的交给了 Shell，即便它返回
/// `S_OK` 且 `GetAnyOperationsAborted` 为假（CopyEngine 的行为并不统一），
/// 也不能把一次被中止的操作显示成成功。
fn resolve_operation_result(result: PortResult<()>, interrupted: bool) -> PortResult<()> {
    if interrupted { Err(PortError::Cancelled) } else { result }
}

fn create_file(owner: isize, parent: &EntryId, name: &str, contents: &NewFileContents) -> PortResult<()> {
    if matches!(contents, NewFileContents::Library) {
        return create_library(parent, name);
    }

    // 暂存注册表二进制模板，并让就地创建和模板复制沿用系统权限及提升提示。
    let staged;
    let resolved;
    let template = match contents {
        NewFileContents::Data(data) => {
            staged = NewFileData::stage(data)?;
            Some(staged.path.as_path())
        }
        NewFileContents::Template(path) => {
            resolved = resolve_new_template(path).ok_or(PortError::NotFound)?;
            Some(resolved.as_path())
        }
        NewFileContents::Empty => None,
        NewFileContents::Library => unreachable!("库已交给 Shell Library API"),
    };
    let target = com::item(parent)?;
    let name = HSTRING::from(name);
    // Shell 再核对重名，防止目录显示后由另一个进程建出的同名文件被覆盖。
    let operation = create_operation(owner, FOF_RENAMEONCOLLISION)?;
    // SAFETY: Shell 项与操作在同一个 STA 上，字符串在调用期间有效。
    unsafe {
        if let Some(template) = template {
            let source = com::item(&EntryId::from(template))?;
            operation.CopyItem(&source, &target, &name, None::<&IFileOperationProgressSink>)
                .map_err(map_error)?;
        } else {
            operation.NewItem(
                &target,
                FILE_ATTRIBUTE_NORMAL.0,
                &name,
                PCWSTR::null(),
                None::<&IFileOperationProgressSink>,
            ).map_err(map_error)?;
        }
    }
    finish_operation(&operation)
}

fn resolve_new_template(path: &Path) -> Option<PathBuf> {
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    // 相对 FileName 可能来自系统、用户或公共模板目录。只让 Shell 复制文件。
    let system = std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("ShellNew"));
    [system,
        crate::startup::known_folder_path(&FOLDERID_Templates),
        crate::startup::known_folder_path(&FOLDERID_CommonTemplates),
    ].into_iter().flatten().map(|folder| folder.join(path)).find(|file| file.is_file())
}

fn create_library(parent: &EntryId, name: &str) -> PortResult<()> {
    let parent = com::item(parent)?;
    let stem = name.strip_suffix(".library-ms").ok_or(PortError::Unsupported("库文件名称无效"))?;
    let name = HSTRING::from(stem);
    // SAFETY: 在 Shell STA 上创建。Save 自动添加扩展名，并在存在重名时拒绝覆盖。
    unsafe {
        let library: IShellLibrary = CoCreateInstance(&ShellLibrary, None, CLSCTX_INPROC_SERVER)
            .map_err(map_error)?;
        library.Save(&parent, &name, LSF_FAILIFTHERE).map_err(map_error)?;
    }
    Ok(())
}

struct NewFileData {
    directory: PathBuf,
    path: PathBuf,
}

impl NewFileData {
    fn stage(data: &[u8]) -> PortResult<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temp = std::env::temp_dir();
        for _ in 0..128 {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let directory = temp.join(format!("cabin-new-{}-{sequence}", std::process::id()));
            match std::fs::create_dir(&directory) {
                Ok(()) => {
                    let staged = Self { path: directory.join("template"), directory };
                    std::fs::File::options().write(true).create_new(true).open(&staged.path)
                        .and_then(|mut file| file.write_all(data))
                        .map_err(|error| PortError::Io(format!("无法写入新建模板：{error}")))?;
                    return Ok(staged);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(PortError::Io(format!("无法暂存新建模板：{error}"))),
            }
        }
        Err(PortError::Io("无法为新建模板分配暂存目录".to_string()))
    }
}

impl Drop for NewFileData {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.directory);
    }
}

/// 不能用普通文件名在目标目录预检时，由系统确认名称冲突。
pub fn use_shell_conflict_dialog(items: &[EntryId], dest: &EntryId) -> bool {
    dest.as_path().is_none() || items.iter().any(|item| {
        item.as_path().and_then(Path::file_name).and_then(std::ffi::OsStr::to_str).is_none()
    })
}

/// 这次操作要不要保留系统的名称冲突确认。
///
/// `trust_new_empty_dest` 只在调用方明确声明「目标目录是本次新建的空目录」时为真
/// （解压到新文件夹）。其余情况沿用 [`use_shell_conflict_dialog`]：虚拟源项或
/// 拿不到普通文件名的项无法预检，仍交给系统确认。
fn conflict_confirmation(items: &[EntryId], dest: &EntryId, trust_new_empty_dest: bool) -> bool {
    !trust_new_empty_dest && use_shell_conflict_dialog(items, dest)
}

/// 为当前窗口配置文件操作，普通操作与回收站还原共用系统权限及对话框行为。
pub(crate) fn create_operation(owner: isize, flags: FILEOPERATION_FLAGS) -> PortResult<IFileOperation> {
    create_operation_inner(owner, flags | FOF_NOCONFIRMATION)
}

/// 回收站直接还原没有预先处理同名冲突，必须保留系统的冲突询问。
pub(crate) fn create_operation_inner(owner: isize, flags: FILEOPERATION_FLAGS) -> PortResult<IFileOperation> {
    // SAFETY: CoCreateInstance 在 Shell STA 上调用（lib.rs 保证）。
    let operation: IFileOperation =
        unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL) }.map_err(map_error)?;
    // 需要提权时仍由系统显示提示。命名空间冲突必须由系统文件操作确认。
    let flags = flags | FOF_NOCONFIRMMKDIR | FOFX_SHOWELEVATIONPROMPT;
    // SAFETY: flags 是有效位组合；非零 owner 由发起操作的窗口提供。
    unsafe {
        operation.SetOperationFlags(flags).map_err(map_error)?;
        if owner != 0 {
            // 系统可将进度和对话框关联到发起操作的 Cabin 窗口。
            operation
                .SetOwnerWindow(HWND(owner as *mut core::ffi::c_void))
                .map_err(map_error)?;
        }
    }
    Ok(operation)
}

/// 提交所有已入队操作。在 Shell 没有真正完成整批时，不把可能的部分结果报为成功。
pub(crate) fn finish_operation(operation: &IFileOperation) -> PortResult<()> {
    // SAFETY: 入队已完成，operation 始终在同一个 Shell STA 上使用。
    let (result, aborted) = unsafe {
        let result = operation.PerformOperations();
        // Shell 被取消时也可能返回 S_OK，因此无论 HRESULT 如何都要查询中断状态。
        let aborted = operation.GetAnyOperationsAborted();
        (result, aborted)
    };
    result.map_err(operation_error)?;
    if aborted.map_err(map_error)?.as_bool() {
        return Err(PortError::Cancelled);
    }
    Ok(())
}

pub(crate) fn operation_error(error: windows::core::Error) -> PortError {
    match error.code() {
        COPYENGINE_E_CANCELLED | COPYENGINE_E_USER_CANCELLED => PortError::Cancelled,
        code if code == HRESULT::from_win32(ERROR_CANCELLED.0) => PortError::Cancelled,
        _ => map_error(error),
    }
}

/// 把 `IFileOperation` 的回调转给 UI 的 `ProgressSink`。
///
/// 取消不走 Shell 的进度框：UI 置位 `AbortHandle`，这里在下一个回调里返回
/// `COPYENGINE_E_USER_CANCELLED`，`PerformOperations` 会停下整批并标记已中止。
#[implement(IFileOperationProgressSink)]
struct ProgressBridge {
    sink: Mutex<Box<dyn ProgressSink>>,
    abort: AbortHandle,
    /// `check()` 真的把取消交回 Shell 时置位；只在这里写，读取方在 `perform_inner` 末尾。
    interrupted: Arc<AtomicBool>,
}

impl ProgressBridge {
    fn check(&self) -> windows::core::Result<()> {
        if self.abort.is_cancelled() {
            self.interrupted.store(true, Ordering::Release);
            Err(windows::core::Error::from_hresult(COPYENGINE_E_USER_CANCELLED))
        } else {
            Ok(())
        }
    }

    fn with_sink(&self, update: impl FnOnce(&mut dyn ProgressSink)) {
        if let Ok(mut sink) = self.sink.lock() {
            update(sink.as_mut());
        }
    }

    /// `on_item_done` 只用来显示当前项名字；拿不到文件系统路径的项（MTP 等）跳过。
    fn item_done(&self, item: Ref<IShellItem>) {
        let Some(item) = item.as_ref() else {
            return;
        };
        let Some(path) = com::display_name(item, SIGDN_FILESYSPATH) else {
            return;
        };
        let id = EntryId::from_path(Arc::from(Path::new(path.as_str())));
        self.with_sink(|sink| sink.on_item_done(&id));
    }
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for ProgressBridge_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        self.check()
    }
    fn PostRenameItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok() {
            self.item_done(item);
        }
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.check()
    }
    fn PostMoveItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok() {
            self.item_done(item);
        }
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.check()
    }
    fn PostCopyItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok() {
            self.item_done(item);
        }
        Ok(())
    }
    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        self.check()
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        hr: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if hr.is_ok() {
            self.item_done(item);
        }
        Ok(())
    }
    fn PreNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.check()
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, total: u32, done: u32) -> windows::core::Result<()> {
        self.check()?;
        self.with_sink(|sink| sink.on_progress(done as u64, total as u64));
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::id::EntryId;
    use cabin_core::ports::{ProgressSink, ShellPort};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::ShellHost;

    #[test]
    fn shell_new_uses_registered_bytes_and_saves_a_library() {
        let dir = scratch("new-templates");
        let parent = id(&dir);
        let host = ShellHost::spawn().expect("启动 Shell STA");
        // CompressedFolder 的默认模板是一条空 ZIP 的结束记录。
        let mut zip_data = vec![0; 22];
        zip_data[..4].copy_from_slice(b"PK\x05\x06");
        host.operate_with_owner(0, FileOp::NewFile {
            parent: parent.clone(),
            name: "新建压缩文件夹.zip".into(),
            contents: NewFileContents::Data(zip_data.clone()),
        }).expect("从二进制模板创建 ZIP");
        assert_eq!(std::fs::read(dir.join("新建压缩文件夹.zip")).unwrap(), zip_data);

        host.operate_with_owner(0, FileOp::NewFile {
            parent,
            name: "新建库.library-ms".into(),
            contents: NewFileContents::Library,
        }).expect("由 Shell 创建库");
        assert!(std::fs::metadata(dir.join("新建库.library-ms")).unwrap().len() > 0);
        std::fs::remove_dir_all(dir).ok();
    }

    /// 在系统临时目录下建一个唯一目录，测完由调用方清理。
    ///
    /// 刻意不放进仓库目录：这些测试会真的调 Shell 复制/改名/删除，写坏了不该污染工作区。
    fn scratch(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let unique = format!(
            "cabin-fileop-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).expect("应能创建临时目录");
        dir
    }

    fn id(path: &Path) -> EntryId {
        EntryId::from_path(std::sync::Arc::from(path))
    }

    /// 打开系统进度对话框就够了，测试不需要逐项进度。
    struct NullSink;

    impl ProgressSink for NullSink {
        fn on_progress(&mut self, _done: u64, _total: u64) {}
        fn on_item_done(&mut self, _item: &EntryId) {}
    }

    /// 记录 Shell 报告完成的项名（`Post*Item` 回调）。
    struct RecordSink {
        done: Arc<Mutex<Vec<String>>>,
    }

    impl ProgressSink for RecordSink {
        fn on_progress(&mut self, _done: u64, _total: u64) {}
        fn on_item_done(&mut self, item: &EntryId) {
            if let Some(name) = item
                .as_path()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
            {
                if let Ok(mut done) = self.done.lock() {
                    done.push(name.to_string());
                }
            }
        }
    }

    /// **必须**走 `ShellHost`：本 crate 的约定是所有 Shell 调用只发生在唯一那条 STA 线程上。
    /// 在测试线程上直接 `CoCreateInstance(FileOperation)` 会与别的测试并发抢 shell 状态，
    /// 表现为随机的 `E_FAIL` / `E_INVALIDARG`（踩过一次，别再犯）。
    fn operate(host: &ShellHost, op: FileOp) -> PortResult<()> {
        host.operate(op, Box::new(NullSink)).map(|_| ())
    }

    /// 解压到本次新建的空目录时不弹系统冲突确认；普通复制 / 移动仍然保留。
    #[test]
    fn a_newly_created_empty_target_never_asks_the_shell_to_confirm() {
        use cabin_core::id::Pidl;

        let virtual_item = EntryId::from_pidl(Pidl::from_bytes(vec![0u8; 32]));
        let real_item = id(Path::new("C:\\目录\\文件.txt"));
        let real_dest = id(Path::new("C:\\目标"));
        let virtual_dest = EntryId::from_pidl(Pidl::from_bytes(vec![1u8; 32]));

        // 虚拟源项无法按文件名预检：默认交给系统确认。
        assert!(conflict_confirmation(std::slice::from_ref(&virtual_item), &real_dest, false));
        // 本次新建的空目录里不可能有同名项：调用点显式声明后豁免。
        assert!(!conflict_confirmation(&[virtual_item], &real_dest, true));
        // 真实源项在本地目标上可以预检，不弹系统框。
        assert!(!conflict_confirmation(&[real_item], &real_dest, false));
        // 目标本身没有文件系统路径时仍要系统确认。
        assert!(conflict_confirmation(&[id(Path::new("C:\\目录\\文件.txt"))], &virtual_dest, false));
        assert!(!conflict_confirmation(&[id(Path::new("C:\\目录\\文件.txt"))], &virtual_dest, true));
    }

    /// 操作完整成功之后才到的取消不能把结果改写成 `Cancelled`
    /// （否则 extract.rs 会删掉整份已解压的目录）。
    #[test]
    fn a_late_cancel_never_overwrites_a_completed_operation() {
        assert!(resolve_operation_result(Ok(()), false).is_ok(), "成功结果必须保留");
        assert_eq!(
            resolve_operation_result(Ok(()), true).unwrap_err(),
            PortError::Cancelled,
            "取消真的交给了 Shell 时必须按取消上报"
        );
        assert_eq!(
            resolve_operation_result(Err(PortError::AccessDenied), true).unwrap_err(),
            PortError::Cancelled,
            "已中止的操作不把底层错误透给用户"
        );
        assert_eq!(
            resolve_operation_result(Err(PortError::NotFound), false).unwrap_err(),
            PortError::NotFound,
            "没有取消时普通错误照原样返回"
        );
    }

    #[test]
    fn distinguishes_shell_cancel_from_access_denied() {
        for code in [
            COPYENGINE_E_CANCELLED,
            COPYENGINE_E_USER_CANCELLED,
            HRESULT::from_win32(ERROR_CANCELLED.0),
        ] {
            assert_eq!(operation_error(code.into()), PortError::Cancelled);
        }
        assert_eq!(
            operation_error(windows::Win32::Foundation::E_ACCESSDENIED.into()),
            PortError::AccessDenied
        );
    }

    #[test]
    fn creates_renames_copies_and_moves_a_folder() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let root = scratch("crud");

        // 1. 新建文件夹
        operate(
            &host,
            FileOp::NewFolder {
                parent: id(&root),
                name: "alpha".to_string(),
            },
        )
        .expect("新建文件夹应成功");
        let alpha = root.join("alpha");
        assert!(alpha.is_dir(), "文件夹没建出来");

        // 2. 改名
        operate(
            &host,
            FileOp::Rename {
                item: id(&alpha),
                new_name: "beta".to_string(),
            },
        )
        .expect("改名应成功");
        let beta = root.join("beta");
        assert!(beta.is_dir(), "改名后找不到新名字");
        assert!(!alpha.exists(), "旧名字应当消失");

        // 3. 复制到另一个目录
        let target_dir = root.join("target");
        std::fs::create_dir(&target_dir).expect("应能创建目标目录");
        operate(
            &host,
            FileOp::Copy {
                items: vec![id(&beta)],
                dest: id(&target_dir),
                rename_on_collision: false,
            },
        )
        .expect("复制应成功");
        assert!(target_dir.join("beta").is_dir(), "副本没出现");

        // 4. 移动（把副本挪回根下；先清掉根下的 beta，否则 Shell 会把它改成 "beta (2)"）
        std::fs::remove_dir_all(&beta).expect("清掉原来的 beta");
        operate(
            &host,
            FileOp::Move {
                items: vec![id(&target_dir.join("beta"))],
                dest: id(&root),
                rename_on_collision: false,
            },
        )
        .expect("移动应成功");
        assert!(root.join("beta").is_dir(), "移动后没回到根下");
        assert!(!target_dir.join("beta").exists(), "源位置应当空了");

        // 5. 删除（进回收站，`FOF_ALLOWUNDO`）。临时目录里的空文件夹，不会脏用户环境。
        operate(
            &host,
            FileOp::Delete {
                items: vec![id(&root.join("beta"))],
                permanent: false,
            },
        )
        .expect("删除应成功");
        assert!(!root.join("beta").exists(), "删除后仍然存在");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn permanent_delete_removes_item_without_recycle_bin() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let root = scratch("purge");
        let victim = root.join("victim.txt");
        std::fs::write(&victim, b"bye").expect("应能写测试文件");

        operate(
            &host,
            FileOp::Delete {
                items: vec![id(&victim)],
                permanent: true,
            },
        )
        .expect("永久删除应成功");
        assert!(!victim.exists(), "永久删除后仍然存在");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn moving_missing_item_reports_error() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let root = scratch("missing");
        let ghost = root.join("no-such-file");
        let result = operate(
            &host,
            FileOp::Move {
                items: vec![id(&ghost)],
                dest: id(&root),
                rename_on_collision: false,
            },
        );
        assert!(result.is_err(), "移动不存在的项不该成功");
        std::fs::remove_dir_all(&root).ok();
    }

    /// 自绘进度中心依赖两个契约：每项完成都会回调 `on_item_done`；取消句柄置位后
    /// `PerformOperations` 停下且不留副本。
    #[test]
    fn progress_sink_receives_each_item_and_cancel_aborts() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let root = scratch("progress");
        let source = root.join("source");
        let target = root.join("target");
        std::fs::create_dir(&source).expect("应能创建源目录");
        std::fs::create_dir(&target).expect("应能创建目标目录");
        let names = ["one.txt", "two.txt", "three.txt"];
        let mut items = Vec::new();
        for name in names {
            let path = source.join(name);
            std::fs::write(&path, b"x").expect("应能写源文件");
            items.push(id(&path));
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        host.operate_with_progress(
            0,
            FileOp::Copy {
                items,
                dest: id(&target),
                rename_on_collision: false,
            },
            Box::new(RecordSink {
                done: Arc::clone(&seen),
            }),
            AbortHandle::default(),
        )
        .expect("带进度的复制应成功");
        // Shell 按自己的顺序处理，进度中心只关心"每项都报了"。
        let mut done = seen.lock().expect("记录锁").clone();
        done.sort();
        let mut expected: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        expected.sort();
        assert_eq!(done, expected);
        for name in names {
            assert!(target.join(name).is_file(), "副本 {name} 没出现");
        }

        // 取消：先置位再提交，Shell 在第一个 `PreCopyItem` 就停，一个字节都不该写。
        let late = root.join("late");
        std::fs::create_dir(&late).expect("应能创建目录");
        let victim = late.join("victim.txt");
        std::fs::write(&victim, b"x").expect("应能写源文件");
        let abort = AbortHandle::default();
        abort.cancel();
        let error = host
            .operate_with_progress(
                0,
                FileOp::Copy {
                    items: vec![id(&victim)],
                    dest: id(&target),
                    rename_on_collision: false,
                },
                Box::new(NullSink),
                abort,
            )
            .expect_err("取消后不该报告成功");
        assert_eq!(error, PortError::Cancelled);
        assert!(!target.join("victim.txt").exists(), "取消后不该留下副本");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn copy_replaces_existing_name_when_asked_to() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let root = scratch("replace");
        let source = root.join("source");
        let target = root.join("target");
        std::fs::create_dir(&source).expect("应能创建源目录");
        std::fs::create_dir(&target).expect("应能创建目标目录");
        std::fs::write(source.join("a.txt"), b"new").expect("应能写源文件");
        std::fs::write(target.join("a.txt"), b"old").expect("应能写旧文件");

        operate(
            &host,
            FileOp::Copy {
                items: vec![id(&source.join("a.txt"))],
                dest: id(&target),
                rename_on_collision: false,
            },
        )
        .expect("覆盖复制应成功");

        let content = std::fs::read(target.join("a.txt")).expect("应能读目标文件");
        assert_eq!(content, b"new", "选择覆盖后应原地替换");
        assert_eq!(
            std::fs::read_dir(&target).expect("应能读目标目录").count(),
            1,
            "覆盖不该留下第二个文件"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn copy_keeps_both_when_collision_rename_is_on() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let root = scratch("keepboth");
        let source = root.join("source");
        let target = root.join("target");
        std::fs::create_dir(&source).expect("应能创建源目录");
        std::fs::create_dir(&target).expect("应能创建目标目录");
        std::fs::write(source.join("a.txt"), b"new").expect("应能写源文件");
        std::fs::write(target.join("a.txt"), b"old").expect("应能写旧文件");

        operate(
            &host,
            FileOp::Copy {
                items: vec![id(&source.join("a.txt"))],
                dest: id(&target),
                rename_on_collision: true,
            },
        )
        .expect("保留两者的复制应成功");

        assert_eq!(
            std::fs::read(target.join("a.txt")).expect("应能读原文件"),
            b"old",
            "保留两者时不能动目标里的原文件"
        );
        let names: Vec<String> = std::fs::read_dir(&target)
            .expect("应能读目标目录")
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .collect();
        assert_eq!(names.len(), 2, "应同时留下原文件与副本：{names:?}");
        std::fs::remove_dir_all(&root).ok();
    }

}

//! 当前目录的变更监听。
//!
//! 只用 `ReadDirectoryChangesW` 的**异步**形式：`Drop` 时要能停掉监听，而同步调用会一直阻塞在
//! 内核里，唯一能打断它的 `CancelSynchronousIo` 需要线程句柄；改成 `OVERLAPPED` + 轮询完成状态
//! 后，停止只需要 `CancelIoEx`，也不会在用户切目录后留下一条卡死的线程。
//!
//! 不用事件对象是因为 `CreateEventW` 被 `Win32_Security` feature 门控，而 feature 是在整个
//! 依赖图里统一的——只为一次等待多开一个 feature 不划算。40ms 轮询一次完成状态的开销可以忽略。
//!
//! 防抖在**本模块**做：200ms 静默就合并成一批，连续不停的变化最多攒 1 秒也必须发出去，
//! 否则复制一个大目录时界面会一直不刷新。合并规则放在 [`Batch`]，纯逻辑可单测。
//!
//! 调用方最好在**枚举目录之前**创建监听：枚举与监听之间的变化没有别的途径能发现，
//! 代价只是可能多刷新一次。

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cabin_core::ports::{CancelToken, PortError, PortResult};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_IO_INCOMPLETE, ERROR_PATH_NOT_FOUND,
    HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED,
    FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::core::{HRESULT, PCWSTR};

/// 静默多久算"这一波结束"。
const DEBOUNCE: Duration = Duration::from_millis(200);
/// 连续变化时最晚多久必须刷新一次，避免大批量复制期间界面完全不动。
const MAX_BATCH: Duration = Duration::from_millis(1000);
/// 异步读完成状态的轮询间隔。够快，又不至于空转。
const POLL: Duration = Duration::from_millis(40);
/// 停止监听时，`CancelIoEx` 之后等内核把挂起的读收尾的上限。
///
/// 取消是异步的：驱动 / 重定向器可能过一会儿才让 IRP 完成。不能无限等（`stop()` 会
/// 把 UI 一起拖住），也不能到点就释放——内核仍可能往那块缓冲区写。
const CANCEL_GRACE: Duration = Duration::from_secs(2);
/// 等待内核收尾时的轮询间隔。
const CANCEL_POLL: Duration = Duration::from_millis(10);
/// 16 KB 大约能装 400 条通知；溢出时 Shell 会以 0 字节完成，按整目录刷新处理。
const BUFFER_BYTES: usize = 16 * 1024;

/// 一批合并后的目录变化。名称是**相对被监听目录**的（与 `FILE_NOTIFY_INFORMATION` 一致）。
///
/// 同一次操作里可能既有 `added` 又有 `removed`（例如覆盖保存），调用方只关心"要不要刷新"时
/// 用 [`DirChange::is_empty`] 判断即可。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirChange {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<String>,
    /// `(旧名, 新名)`。同一目录内的改名是一对 `RENAMED_OLD/NEW` 通知。
    pub renamed: Vec<(String, String)>,
    /// 内核缓冲溢出、监听句柄失效：无法推出增量，调用方应整目录重读。
    pub reload: bool,
    /// 监听线程已因不可恢复错误退出（文件系统不支持变更通知、目录被删除等）。
    ///
    /// 与缓冲溢出的 `reload` 区分开：调用方可以补一次整目录重读，但**不能**在重读后
    /// 立刻重装监听——`\\wsl.localhost\…` 这类 9p 路径上 `ReadDirectoryChangesW` 必定失败，
    /// 重装会变成「失败 → 重载 → 再失败」的死循环。
    pub lost: bool,
}

impl DirChange {
    pub fn is_empty(&self) -> bool {
        !self.reload
            && !self.lost
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.modified.is_empty()
            && self.renamed.is_empty()
    }

    fn reload_only() -> Self {
        Self {
            reload: true,
            ..Self::default()
        }
    }

    fn lost() -> Self {
        Self {
            reload: true,
            lost: true,
            ..Self::default()
        }
    }
}

/// 目录监听器。离开作用域即停止监听并回收线程。
///
/// 回调在监听线程上执行，**不要**在里面做重活——通常只是把变化转发到 UI 的消息队列。
#[derive(Debug)]
pub struct DirWatcher {
    cancel: CancelToken,
    thread: Option<JoinHandle<()>>,
}

impl DirWatcher {
    /// 开始监听 `dir`（不递归：列表只显示当前目录）。
    ///
    /// 目录句柄在这里同步打开，所以路径不存在 / 拒绝访问会直接以 `PortResult` 返回，
    /// 而不是悄悄变成一条永不触发的监听。
    pub fn start(
        dir: &Path,
        cancel: CancelToken,
        sink: impl Fn(DirChange) + Send + 'static,
    ) -> PortResult<Self> {
        let handle = open_dir(dir)?;
        let thread_cancel = cancel.clone();
        // 监听线程真正挂上异步读之后才返回：否则调用方紧接着的写入可能落在这段空隙里，
        // 内核不会补发（`start()` 返回成功却永远收不到那一条变化）。
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let thread = thread::Builder::new()
            .name("cabin-dir-watch".to_owned())
            .spawn(move || run(handle, thread_cancel, sink, Some(ready_tx)))
            .map_err(|error| PortError::Io(error.to_string()))?;
        match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => {}
            // 首次挂异步读就失败：直接以错误返回，由调用方退回手动刷新。
            // 不能先返回 `Ok` 再发一条 reload 通知，否则调用方重载时又会装一条同样失败的监听。
            Ok(Err(error)) => {
                let _ = thread.join();
                return Err(error);
            }
            Err(_) => {
                cancel.cancel();
                let _ = thread.join();
                return Err(PortError::Io("目录监听未能在 3 秒内就绪".to_string()));
            }
        }
        Ok(Self {
            cancel,
            thread: Some(thread),
        })
    }

    /// 监听线程在下一轮轮询（≤40ms）退出。提前停比等 `Drop` 更可控。
    pub fn stop(&mut self) {
        self.cancel.cancel();
        if let Some(thread) = self.thread.take() {
            // join 失败只可能是监听线程 panic；已经无法补救，忽略即可。
            let _ = thread.join();
        }
    }
}

impl Drop for DirWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 目录句柄的 RAII。监听线程可能是最后持有者，所以放在线程里关闭。
struct DirHandle(HANDLE);

// SAFETY: 句柄的所有权唯一（`DirHandle` 只被 move 进监听线程，构造后不再有别的引用），
// 而 Win32 句柄本身是进程级的、可从任意线程使用；`HANDLE` 没实现 `Send` 只是因为它是裸指针。
unsafe impl Send for DirHandle {}

impl Drop for DirHandle {
    fn drop(&mut self) {
        // SAFETY: 句柄由 `CreateFileW` 返回且只在这里关闭一次。
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open_dir(dir: &Path) -> PortResult<DirHandle> {
    let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    wide.push(0);

    // SAFETY: `wide` 以 0 结尾，调用期间存活；其余参数是常量。
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .map_err(map_open_error)?;

    Ok(DirHandle(handle))
}

fn map_open_error(error: windows::core::Error) -> PortError {
    // `Error` 把 Win32 错误码包成 HRESULT_FROM_WIN32(0x8007xxxx)，低 16 位才是原始错误码。
    let code = (error.code().0 as u32) & 0xFFFF;
    if code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0 {
        PortError::NotFound
    } else if code == ERROR_ACCESS_DENIED.0 {
        PortError::AccessDenied
    } else {
        PortError::Io(error.message())
    }
}

fn is_incomplete(error: &windows::core::Error) -> bool {
    error.code().0 == HRESULT::from_win32(ERROR_IO_INCOMPLETE.0).0
}

fn notify_filter() -> FILE_NOTIFY_CHANGE {
    FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_LAST_WRITE
        | FILE_NOTIFY_CHANGE_SIZE
}

fn run(
    handle: DirHandle,
    cancel: CancelToken,
    sink: impl Fn(DirChange),
    ready: Option<std::sync::mpsc::Sender<PortResult<()>>>,
) {
    let mut buffer = vec![0u8; BUFFER_BYTES];
    // OVERLAPPED 在挂起期间不能让内核看到它被移动，放在栈上并在整个循环里唯一。
    let mut overlapped = OVERLAPPED::default();
    let mut batch = Batch::default();
    let mut pending = false;
    let mut ready = ready;
    let mut first_event: Option<Instant> = None;
    let mut last_event = Instant::now();

    while !cancel.is_cancelled() {
        if !pending {
            // SAFETY: 缓冲区在本次调用与后续完成之间保持存活且地址不变；`overlapped` 同样。
            let issued = unsafe {
                ReadDirectoryChangesW(
                    handle.0,
                    buffer.as_mut_ptr().cast(),
                    BUFFER_BYTES as u32,
                    false,
                    notify_filter(),
                    None,
                    Some(&mut overlapped),
                    None,
                )
            };
            if let Err(error) = issued {
                // 首次失败把错误交回 `start`；运行中失败（目录被删除 / 权限被收回）才通知调用方，
                // 且带上 `lost` 让调用方不要在重读时无限重装监听。
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Err(PortError::Io(error.message())));
                } else {
                    sink(DirChange::lost());
                }
                break;
            }
            pending = true;
            // 第一次真正挂上异步读之后才通知 `start`：早于此的写入可能被内核直接错过。
            if let Some(ready) = ready.take() {
                let _ = ready.send(Ok(()));
            }
        }

        let mut transferred = 0u32;
        // SAFETY: 句柄与 OVERLAPPED 都由本函数持有；`bwait = false` 不会阻塞。
        match unsafe { GetOverlappedResult(handle.0, &overlapped, &mut transferred, false) } {
            Ok(()) => {
                pending = false;
                if transferred == 0 {
                    // 内核缓冲溢出：后续增量不可信。
                    batch.overflow();
                } else {
                    // SAFETY: 内核只写 `transferred` 字节，且结构里的偏移都落在这段范围内。
                    parse_notifications(&buffer[..transferred as usize], &mut batch);
                }
                let now = Instant::now();
                first_event.get_or_insert(now);
                last_event = now;
            }
            Err(error) if is_incomplete(&error) => thread::sleep(POLL),
            Err(_) => {
                sink(DirChange::lost());
                break;
            }
        }

        if let Some(started) = first_event {
            if last_event.elapsed() >= DEBOUNCE || started.elapsed() >= MAX_BATCH {
                let change = batch.take();
                first_event = None;
                if !change.is_empty() {
                    sink(change);
                }
            }
        }
    }

    if pending {
        // SAFETY: 句柄有效；取消的是本线程针对 `overlapped` 发起的那次读。
        unsafe {
            let _ = CancelIoEx(handle.0, Some(&overlapped));
        }
        // 取消是异步的：等内核把这次读收尾后再释放缓冲区，否则可能被写入已释放内存。
        // 完成状态是唯一的判据——固定次数重试耗尽并不等于内核不再写。
        let verdict = await_pending_read(
            || {
                let mut transferred = 0u32;
                // SAFETY: 句柄与 OVERLAPPED 仍在本栈帧内；仍是非阻塞查询。
                match unsafe { GetOverlappedResult(handle.0, &overlapped, &mut transferred, false) }
                {
                    Err(error) if is_incomplete(&error) => false,
                    // 成功、被取消（ERROR_OPERATION_ABORTED）或其它失败都表示 IRP 已收尾。
                    _ => true,
                }
            },
            || thread::sleep(CANCEL_POLL),
            CANCEL_GRACE,
        );
        if verdict == PendingRead::Abandoned {
            // 驱动 / 重定向器不接受取消：这次读可能永远不完成，内核随时可能写这块
            // 16 KB 缓冲区与 OVERLAPPED。离开作用域就会释放，只能故意泄漏——
            // 泄漏两块内存远好于让内核写已释放内存（同一取舍见 usn.rs 的坏卷处理）。
            std::mem::forget(buffer);
            let _ = Box::into_raw(Box::new(overlapped));
        }
    }

    // 退出前把已经攒下的变化交出去，避免"最后一秒的改动"丢失。
    let tail = batch.take();
    if !tail.is_empty() {
        sink(tail);
    }
}

/// `FILE_NOTIFY_INFORMATION` 的固定头是 12 字节；`FileName` 是跟在后面的变长尾巴。
const NOTIFY_HEADER_BYTES: usize = 12;

/// 停止监听时等待挂起读收尾的结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingRead {
    /// 内核已收尾（成功 / 被取消 / 失败都算），缓冲区可以安全释放。
    Settled,
    /// 到点仍未收尾：内核可能继续写，调用方必须泄漏缓冲区与 `OVERLAPPED`。
    Abandoned,
}

/// 等挂起的读收尾。
///
/// 完成判定与等待方式都由调用方注入，规则本身不依赖 Win32，便于单测：
/// `completed` 返回真表示内核已经不会再碰那块内存。
fn await_pending_read(
    mut completed: impl FnMut() -> bool,
    mut wait: impl FnMut(),
    grace: Duration,
) -> PendingRead {
    let started = Instant::now();
    loop {
        if completed() {
            return PendingRead::Settled;
        }
        if started.elapsed() >= grace {
            return PendingRead::Abandoned;
        }
        wait();
    }
}

fn parse_notifications(bytes: &[u8], batch: &mut Batch) {
    let mut offset = 0usize;
    while offset + NOTIFY_HEADER_BYTES <= bytes.len() {
        // SAFETY: 头部 12 字节已在 `bytes` 内；内核只保证 4 字节对齐，所以用 `read_unaligned`。
        let info = unsafe {
            (bytes.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION).read_unaligned()
        };
        let units = info.FileNameLength as usize / 2;
        let name_start = offset + NOTIFY_HEADER_BYTES;
        let name_end = name_start + units * 2;
        if name_end > bytes.len() {
            // 结构被截断：宁可整目录重读，也不要猜半个文件名。
            batch.overflow();
            return;
        }
        let name: String = String::from_utf16_lossy(
            &bytes[name_start..name_end]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect::<Vec<u16>>(),
        );

        if info.Action == FILE_ACTION_ADDED {
            batch.added(name);
        } else if info.Action == FILE_ACTION_REMOVED {
            batch.removed(name);
        } else if info.Action == FILE_ACTION_MODIFIED {
            batch.modified(name);
        } else if info.Action == FILE_ACTION_RENAMED_OLD_NAME {
            batch.rename_started(name);
        } else if info.Action == FILE_ACTION_RENAMED_NEW_NAME {
            batch.rename_finished(name);
        }

        if info.NextEntryOffset == 0 {
            return;
        }
        offset += info.NextEntryOffset as usize;
    }
}

/// 一批通知的合并规则。抽出来只为了能单测：真实监听会引入时序，规则本身不该依赖它。
#[derive(Debug, Default)]
struct Batch {
    change: DirChange,
    /// 已经收到 `RENAMED_OLD_NAME` 但还没等到 `RENAMED_NEW_NAME` 的名字。
    pending_old: Option<String>,
}

impl Batch {
    fn take(&mut self) -> DirChange {
        self.close_pending_rename();
        std::mem::take(&mut self.change)
    }

    fn overflow(&mut self) {
        // 溢出以后增量都不可信，直接退化成"整目录重读"，避免给调用方半份名单。
        self.pending_old = None;
        self.change = DirChange::reload_only();
    }

    fn added(&mut self, name: String) {
        self.close_pending_rename();
        if let Some(index) = self.change.removed.iter().position(|item| *item == name) {
            // 先删后建：对用户而言就是"这个文件变了"（覆盖保存、下载完成都可以这样）。
            self.change.removed.remove(index);
            push_unique(&mut self.change.modified, name);
            return;
        }
        push_unique(&mut self.change.added, name);
    }

    fn removed(&mut self, name: String) {
        self.close_pending_rename();
        self.change.modified.retain(|item| *item != name);
        if let Some(index) = self.change.added.iter().position(|item| *item == name) {
            // 创建后又在同一批里删掉：净效果为零。
            self.change.added.remove(index);
            return;
        }
        if self.change.removed.contains(&name) {
            return;
        }
        push_unique(&mut self.change.removed, name);
    }

    fn modified(&mut self, name: String) {
        self.close_pending_rename();
        // 已经在新增 / 删除名单里的项不需要再单列一项"修改"。
        if self.change.added.contains(&name)
            || self.change.removed.contains(&name)
            || self.change.renamed.iter().any(|(_, new)| *new == name)
        {
            return;
        }
        push_unique(&mut self.change.modified, name);
    }

    fn rename_started(&mut self, old: String) {
        self.close_pending_rename();
        self.pending_old = Some(old);
    }

    fn rename_finished(&mut self, new: String) {
        match self.pending_old.take() {
            Some(old) if old != new => {
                // 刚建出来又改名：对外等价于直接新增了新名字。
                if let Some(index) = self.change.added.iter().position(|item| *item == old) {
                    self.change.added.remove(index);
                    self.change.added.push(new);
                } else {
                    self.change.renamed.push((old, new));
                }
            }
            Some(_) => {}
            None => {
                // 没有配对的旧名（极少见）：当作新增处理，调用方至少会刷新这一项。
                push_unique(&mut self.change.modified, new);
            }
        }
    }

    /// 一批结束时仍没等到新名字的"旧名"只能是删除。
    fn close_pending_rename(&mut self) {
        if let Some(old) = self.pending_old.take() {
            self.removed(old);
        }
    }
}

fn push_unique(list: &mut Vec<String>, name: String) {
    if !list.contains(&name) {
        list.push(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    fn channel() -> (mpsc::Sender<DirChange>, mpsc::Receiver<DirChange>) {
        mpsc::channel()
    }

    fn sink(sender: mpsc::Sender<DirChange>) -> impl Fn(DirChange) + Send + 'static {
        move |change| {
            // 接收端被丢弃说明测试已经结束，忽略发送失败。
            let _ = sender.send(change);
        }
    }

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cabin-watch-{}-{}-{tag}",
            std::process::id(),
            unique
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 等一批包含指定字段的变化。真实文件系统的通知有延迟，给足超时。
    fn recv_until(
        rx: &mpsc::Receiver<DirChange>,
        mut predicate: impl FnMut(&DirChange) -> bool,
    ) -> DirChange {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let change = rx
                .recv_timeout(remaining)
                .expect("5 秒内没有收到目录变化");
            if predicate(&change) {
                return change;
            }
        }
    }

    #[test]
    fn added_then_removed_in_one_batch_cancels_out() {
        let mut batch = Batch::default();
        batch.added("a.txt".to_owned());
        batch.removed("a.txt".to_owned());
        assert!(batch.take().is_empty());
    }

    #[test]
    fn removed_then_added_becomes_modified() {
        let mut batch = Batch::default();
        batch.removed("a.txt".to_owned());
        batch.added("a.txt".to_owned());
        let change = batch.take();
        assert!(change.removed.is_empty());
        assert!(change.added.is_empty());
        assert_eq!(change.modified, vec!["a.txt"]);
    }

    #[test]
    fn rename_pair_becomes_one_entry() {
        let mut batch = Batch::default();
        batch.rename_started("old.txt".to_owned());
        batch.rename_finished("new.txt".to_owned());
        let change = batch.take();
        assert_eq!(change.renamed, vec![("old.txt".to_owned(), "new.txt".to_owned())]);
        assert!(change.added.is_empty());
        assert!(change.removed.is_empty());
    }

    #[test]
    fn rename_of_a_fresh_file_shows_up_as_added() {
        let mut batch = Batch::default();
        batch.added("draft.tmp".to_owned());
        batch.rename_started("draft.tmp".to_owned());
        batch.rename_finished("final.txt".to_owned());
        let change = batch.take();
        assert_eq!(change.added, vec!["final.txt"]);
        assert!(change.renamed.is_empty());
    }

    #[test]
    fn unfinished_rename_is_reported_as_removed() {
        let mut batch = Batch::default();
        batch.rename_started("gone.txt".to_owned());
        let change = batch.take();
        assert_eq!(change.removed, vec!["gone.txt"]);
    }

    #[test]
    fn overflow_discards_partial_increments() {
        let mut batch = Batch::default();
        batch.added("a.txt".to_owned());
        batch.overflow();
        let change = batch.take();
        assert!(change.reload);
        assert!(!change.lost, "缓冲溢出后监听仍在，调用方可以继续依赖后续通知");
        assert!(change.added.is_empty());
    }

    #[test]
    fn a_pending_read_is_waited_for_until_the_kernel_settles_it() {
        let mut polls = 0;
        let verdict = await_pending_read(
            || {
                polls += 1;
                polls >= 3
            },
            || {},
            Duration::from_secs(1),
        );
        assert_eq!(verdict, PendingRead::Settled, "完成后才能释放缓冲区");
        assert_eq!(polls, 3, "应当轮询到内核确认收尾为止");
    }

    #[test]
    fn a_read_that_never_settles_is_abandoned_instead_of_freed() {
        // 驱动不响应取消：到点必须放弃等待，并且由调用方泄漏缓冲区（不能释放）。
        let verdict = await_pending_read(|| false, || {}, Duration::ZERO);
        assert_eq!(verdict, PendingRead::Abandoned);
    }

    #[test]
    fn a_lost_watch_asks_for_one_reload_without_being_an_overflow() {
        let change = DirChange::lost();
        assert!(change.reload);
        assert!(change.lost);
        assert!(!change.is_empty());
    }

    #[test]
    fn duplicate_actions_are_deduplicated() {
        let mut batch = Batch::default();
        batch.modified("a.txt".to_owned());
        batch.modified("a.txt".to_owned());
        batch.removed("b.txt".to_owned());
        batch.removed("b.txt".to_owned());
        let change = batch.take();
        assert_eq!(change.modified, vec!["a.txt"]);
        assert_eq!(change.removed, vec!["b.txt"]);
    }

    /// 按真实内核布局拼一条 `FILE_NOTIFY_INFORMATION`：12 字节头 + UTF-16 名字。
    fn notification(action: u32, name: &str, next_offset: u32) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut bytes = Vec::with_capacity(NOTIFY_HEADER_BYTES + units.len() * 2);
        bytes.extend_from_slice(&next_offset.to_le_bytes());
        bytes.extend_from_slice(&action.to_le_bytes());
        bytes.extend_from_slice(&((units.len() * 2) as u32).to_le_bytes());
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn notifications_are_parsed_from_the_kernel_layout() {
        let first_len = NOTIFY_HEADER_BYTES + "a.txt".len() * 2;
        // 内核把条目的起始偏移按 4 字节对齐，这里照样补两个填充字节。
        let next = (first_len + 3) & !3;
        let mut raw = notification(FILE_ACTION_ADDED.0, "a.txt", next as u32);
        raw.resize(next, 0);
        raw.extend(notification(FILE_ACTION_REMOVED.0, "中文.txt", 0));

        let mut batch = Batch::default();
        parse_notifications(&raw, &mut batch);
        let change = batch.take();
        assert_eq!(change.added, vec!["a.txt"]);
        assert_eq!(change.removed, vec!["中文.txt"]);
    }

    #[test]
    fn watching_a_missing_directory_fails_fast() {
        let missing = std::env::temp_dir().join("cabin-watch-not-here-5f3a");
        let result = DirWatcher::start(&missing, CancelToken::new(), |_| {});
        assert_eq!(result.unwrap_err(), PortError::NotFound);
    }

    #[test]
    fn watcher_reports_a_new_file_and_a_deletion() {
        let dir = temp_dir("lifecycle");
        let (tx, rx) = channel();
        let watcher = DirWatcher::start(&dir, CancelToken::new(), sink(tx)).unwrap();

        fs::write(dir.join("hello.txt"), b"hi").unwrap();
        let created = recv_until(&rx, |change| {
            change.reload || change.added.iter().any(|name| name == "hello.txt")
        });
        assert!(
            created.reload || created.added.iter().any(|name| name == "hello.txt"),
            "创建文件后应当报告新增：{created:?}"
        );

        fs::remove_file(dir.join("hello.txt")).unwrap();
        let deleted = recv_until(&rx, |change| {
            change.reload || change.removed.iter().any(|name| name == "hello.txt")
        });
        assert!(
            deleted.reload || deleted.removed.iter().any(|name| name == "hello.txt"),
            "删除文件后应当报告移除：{deleted:?}"
        );

        drop(watcher);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn watch_change_can_be_reconciled_without_rescanning_the_directory() {
        // 端到端跑一遍 UI 的增量对账流水线：监听 → 拆名字 → 读单个项。
        // 这条链路里没有任何一步需要整目录枚举，这就是全部意义。
        use cabin_core::reconcile::split_change;

        let dir = temp_dir("reconcile");
        let (tx, rx) = channel();
        let watcher = DirWatcher::start(&dir, CancelToken::new(), sink(tx)).unwrap();

        fs::write(dir.join("新增.txt"), b"hello").unwrap();
        let change = recv_until(&rx, |change| {
            change.reload || change.added.iter().any(|name| name == "新增.txt")
        });
        assert!(!change.reload, "正常写入不该触发整目录重扫");

        let (removed, dirty) = split_change(
            &change.added,
            &change.removed,
            &change.modified,
            &change.renamed,
        );
        assert!(removed.is_empty(), "只有新增时不该有删除项");
        assert!(dirty.contains(&"新增.txt".to_string()), "新增的名字要重新读元数据");

        let entry = crate::entry_for(&dir, "新增.txt").expect("新增项应当读得到");
        assert_eq!(entry.name(), "新增.txt");
        assert_eq!(entry.size, 5);
        assert!(!entry.is_dir);
        assert!(
            entry.id.as_path().is_some_and(|path| path.ends_with("新增.txt")),
            "增量项的 id 必须能被后续操作（打开 / 重命名）直接使用"
        );

        drop(watcher);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stop_ends_the_watcher_thread() {
        let dir = temp_dir("stop");
        let (tx, rx) = channel();
        let mut watcher = DirWatcher::start(&dir, CancelToken::new(), sink(tx)).unwrap();
        watcher.stop();

        fs::write(dir.join("after-stop.txt"), b"x").unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(500)).is_err(),
            "停止后不应再收到变化"
        );

        fs::remove_dir_all(&dir).ok();
    }
}

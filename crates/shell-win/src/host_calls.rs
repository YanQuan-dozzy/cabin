use super::*;

impl ShellHost {
    /// 拿进程内唯一的 Shell 线程句柄，第一次调用时才真正起线程。
    ///
    /// 重复调用返回同一个句柄。启动失败的结果也会被记住——反复重试起线程没有意义，
    /// 失败了就该让上层走"虚拟位置不可用"的降级路径。
    pub fn spawn() -> PortResult<Self> {
        static HOST: OnceLock<Result<ShellHost, PortError>> = OnceLock::new();
        HOST.get_or_init(Self::start).clone()
    }

    pub(crate) fn start() -> PortResult<Self> {
        let (tx, rx) = unbounded::<Ticket>();
        let (ready_tx, ready_rx) = bounded::<PortResult<u32>>(1);
        let abandoned = Arc::new(Mutex::new(std::collections::HashSet::new()));
        let thread_abandoned = Arc::clone(&abandoned);

        std::thread::Builder::new()
            .name("cabin-shell-sta".to_string())
            .spawn(move || {
                // SAFETY: OLE 在初始化 COM STA 的同时启用剪贴板延迟渲染，覆盖整个消息循环。
                if let Err(error) = unsafe { OleInitialize(None) } {
                    let _ = ready_tx.send(Err(PortError::shell(
                        error.code().0,
                        "Shell 线程 OLE 初始化失败",
                    )));
                    return;
                }
                // SAFETY: 纯查询，没有前置条件。
                let thread = unsafe { GetCurrentThreadId() };
                let _ = ready_tx.send(Ok(thread));

                run_loop(rx, thread_abandoned);

                // SAFETY: 与本线程的 OleInitialize 配对。
                unsafe { OleUninitialize() };
            })
            .map_err(|error| PortError::Io(format!("无法创建 Shell 线程：{error}")))?;

        match ready_rx.recv_timeout(std::time::Duration::from_millis(STARTUP_TIMEOUT_MS)) {
            Ok(Ok(thread)) => Ok(Self { tx, thread, abandoned }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(PortError::Io("Shell 线程启动超时".to_string())),
        }
    }

    pub(crate) fn call<T>(&self, make: impl FnOnce(Reply<T>) -> Job) -> PortResult<T> {
        self.call_with_timeout(REPLY_TIMEOUT_MS, make)
    }

    pub(crate) fn call_with_timeout<T>(
        &self,
        timeout_ms: u64,
        make: impl FnOnce(Reply<T>) -> Job,
    ) -> PortResult<T> {
        let (reply_tx, reply_rx) = bounded(1);
        let generation = self.enqueue(make(reply_tx))?;
        match reply_rx.recv_timeout(std::time::Duration::from_millis(timeout_ms)) {
            Ok(result) => result,
            Err(_) => {
                // UI 已经拿到「失败」并且可能让用户重试；那条作业却还排在 STA 队列里，
                // 稍后照常执行。记下代次，STA 执行前会跳过副作用类任务。
                if let Ok(mut abandoned) = self.abandoned.lock() {
                    abandoned.insert(generation);
                }
                Err(PortError::Io(
                    "Shell 调用超时（可能是第三方扩展卡住）".to_string(),
                ))
            }
        }
    }

    /// 返回本次入队的代次：调用方超时后要把它记进作废集合。
    pub(crate) fn enqueue(&self, job: Job) -> PortResult<u64> {
        let generation = NEXT_JOB_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.tx
            .send(Ticket { generation, job })
            .map_err(|_| PortError::Io("Shell 线程已退出".to_string()))?;
        // 线程可能正睡在 `MsgWaitForMultipleObjectsEx` 上：投一条线程消息叫醒它。
        // 队列还没建好时这里会失败，但那时线程必然还没进入等待，它随后的 `try_recv`
        // 一定能拿到刚入队的任务，不会漏。
        // SAFETY: 只是投递，不等待。
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_CABIN_WAKE, WPARAM(0), LPARAM(0));
        }
        Ok(generation)
    }

    /// 系统内置文件夹是归档的当前关联时，返回可在 Cabin 内枚举的 Shell 项。
    pub fn resolve_archive_folder(&self, item: &EntryId) -> PortResult<Option<EntryId>> {
        let item = item.clone();
        self.call(|reply| Job::ResolveArchiveFolder { item, reply })
    }

    /// 枚举条目右键菜单里的系统项（一步模式内联用）。
    ///
    /// 放到 Shell STA 线程执行：`QueryContextMenu` 会加载第三方扩展，放在 UI 线程上
    /// 首次右键会直接把窗口卡住。调用方从后台线程等待结果，拿到后再更新自绘弹层。
    pub fn item_menu_entries(
        &self,
        items: Vec<EntryId>,
        owner: isize,
        extended: bool,
    ) -> PortResult<Vec<cabin_core::menu::ShellEntry>> {
        self.call(|reply| Job::ItemMenuEntries { items, owner, extended, reply })
    }

    /// 在 Shell STA 上读取网络计算机的系统命令，一步模式还返回本机扩展。
    pub fn network_menu_entries(
        &self,
        item: EntryId,
        owner: isize,
        one_step: bool,
    ) -> PortResult<Vec<cabin_core::menu::ShellEntry>> {
        self.call(|reply| Job::NetworkMenuEntries { item, owner, one_step, reply })
    }

    /// 枚举文件夹背景菜单里的系统项（一步模式内联用，同样在 Shell STA 上执行）。
    pub fn background_menu_entries(
        &self,
        folder: EntryId,
        owner: isize,
    ) -> PortResult<Vec<cabin_core::menu::ShellEntry>> {
        self.call(|reply| Job::BackgroundMenuEntries { folder, owner, reply })
    }

    /// 会话持久化：用 `IPersistIDList` 序列化虚拟位置。
    ///
    /// `None` 表示这个位置给不出可持久化的 PIDL；调用方退回 `EntryId` 自带的字节。
    pub fn persist_virtual_location(&self, id: &EntryId) -> PortResult<Option<Vec<u8>>> {
        let id = id.clone();
        self.call_with_timeout(PERSIST_TIMEOUT_MS, |reply| Job::PersistVirtualLocation {
            id,
            reply,
        })
    }

    /// 会话恢复：把持久化的 PIDL 还原成位置。
    ///
    /// 命名空间已经不可用（设备拔掉 / 压缩包删除 / Shell 扩展缺失）时返回 `None`，
    /// 让调用方静默回退到语义位置；超时按同样的"不可用"处理。
    pub fn restore_virtual_location(&self, bytes: Vec<u8>) -> PortResult<Option<EntryId>> {
        self.call_with_timeout(PERSIST_TIMEOUT_MS, |reply| Job::RestoreVirtualLocation {
            bytes,
            reply,
        })
    }

    /// 读取系统为文件或文件夹生成的悬停信息。已离开的项跳过排队中的查询。
    pub fn info_tip(&self, item: EntryId, cancel: CancelToken) -> PortResult<Option<String>> {
        cancel.check()?;
        self.call(|reply| Job::InfoTip { item, cancel, reply })
    }

    /// 查询 Windows Search 已索引的正文，返回可执行普通文件操作的路径。
    pub fn search_file_contents(
        &self,
        roots: Vec<std::path::PathBuf>,
        recursive: bool,
        phrase: String,
        cancel: CancelToken,
    ) -> PortResult<Vec<std::path::PathBuf>> {
        cancel.check()?;
        let stop = cancel.clone();
        let result = self.call(|reply| Job::SearchFileContents { roots, recursive, phrase, cancel, reply });
        if result.is_err() {
            stop.cancel();
        }
        result
    }

    /// 在调用方的后台线程合并短时间内到达的设备，首批无需等待 Windows 完成全部发现。
    pub fn network_devices(
        &self,
        cancel: &CancelToken,
        px: u32,
        mut emit: impl FnMut(Vec<(Entry, Option<IconBitmap>)>) -> bool,
    ) -> PortResult<()> {
        use crossbeam_channel::RecvTimeoutError;
        use std::time::Duration;

        let (reply, rx) = unbounded();
        self.enqueue(Job::NetworkDevices { cancel: cancel.clone(), px, reply })?;
        let mut batch = Vec::new();
        loop {
            cancel.check()?;
            let timeout = if batch.is_empty() { REPLY_TIMEOUT_MS } else { 40 };
            let finished = match rx.recv_timeout(Duration::from_millis(timeout)) {
                Ok(Ok(Some(item))) => {
                    batch.push(item);
                    if batch.len() < 64 {
                        continue;
                    }
                    false
                }
                Ok(Ok(None)) => true,
                Ok(Err(error)) => return Err(error),
                Err(RecvTimeoutError::Timeout) if !batch.is_empty() => false,
                Err(RecvTimeoutError::Timeout) => return Err(PortError::Io("网络发现超时".into())),
                Err(RecvTimeoutError::Disconnected) => return Err(PortError::Io("Shell 线程已退出".into())),
            };
            if !batch.is_empty() && !emit(std::mem::take(&mut batch)) {
                return Err(PortError::Cancelled);
            }
            if finished {
                return Ok(());
            }
        }
    }

    /// 只按 `EntryId` 取图标。
    ///
    /// 视图切换时要按新的像素边长重新取图，但手上只有 `EntryId`（`Entry` 不实现 `Clone`），
    /// 所以单独开一个入口，避免为了取图重新枚举整个目录。
    pub fn icon_for(&self, id: &EntryId, px: u32) -> PortResult<IconBitmap> {
        self.icon_with_overlay(id, px).map(|icon| icon.bitmap)
    }

    /// 取图标，并带上是哪一项的系统角标（没有角标时 `overlay = None`）。
    pub fn icon_with_overlay(&self, id: &EntryId, px: u32) -> PortResult<ShellIcon> {
        let id = id.clone();
        self.call(|reply| Job::Icon { id, px, reply })
    }

    /// 只问系统角标号，不取图。图标缓存按角标身份分桶，查缓存前需要它。
    pub fn icon_overlay(&self, id: &EntryId) -> PortResult<Option<u8>> {
        let id = id.clone();
        self.call(|reply| Job::IconOverlay { id, reply })
    }

    /// 在 Shell STA 查询扩展名关联的图标，无需创建示例文件。
    pub fn file_type_icon(&self, extension: &str, px: u32) -> PortResult<IconBitmap> {
        let extension = extension.to_string();
        self.call(|reply| Job::FileTypeIcon {
            extension,
            px,
            reply,
        })
    }

    /// 在 Shell STA 读取「新建」注册项指定的图标资源。
    pub fn registered_icon(&self, location: &str, px: u32) -> PortResult<IconBitmap> {
        let location = location.to_string();
        self.call(|reply| Job::RegisteredIcon {
            location,
            px,
            reply,
        })
    }

    /// 只按 `EntryId` 取缩略图（`Ok(None)` = 这个项没有缩略图）。
    pub fn thumbnail_for(&self, id: &EntryId, px: u32) -> PortResult<Option<IconBitmap>> {
        let id = id.clone();
        self.call(|reply| Job::Thumbnail { id, px, reply })
    }

    /// 给这些项在 `dest` 里各建一个 `.lnk`，返回创建的路径。
    pub fn create_shortcuts(
        &self,
        items: &[EntryId],
        dest: &EntryId,
    ) -> PortResult<Vec<std::path::PathBuf>> {
        let items = items.to_vec();
        let dest = dest.clone();
        self.call(|reply| Job::Shortcut {
            items,
            dest,
            reply,
        })
    }

    /// 以只读方式取得 .lnk 里保存的文件系统目标。
    pub fn shortcut_file_target(&self, path: std::path::PathBuf) -> PortResult<std::path::PathBuf> {
        self.call(|reply| Job::ShortcutTarget { path, reply })
    }

    /// 创建拖入的快捷方式，返回可写入本会话历史的实际落盘结果。
    pub fn create_shortcuts_with_history(
        &self,
        items: Vec<EntryId>,
        dest: EntryId,
    ) -> PortResult<ShortcutReport> {
        self.call(|reply| Job::ShortcutBatch { items, dest, reply })
    }

    /// 撤销或重做已跟踪的快捷方式，保留发生部分失败时的实际结果。
    pub fn replay_shortcuts(
        &self,
        changes: Vec<ShortcutChange>,
        redo: bool,
    ) -> PortResult<ShortcutReport> {
        self.call(|reply| Job::ShortcutReplay { changes, redo, reply })
    }

    /// 把回收站项移回原位置，返回成功还原的数量。
    pub fn restore_from_recycle(&self, items: &[EntryId]) -> PortResult<usize> {
        self.restore_from_recycle_with_owner(0, items)
    }

    /// 把回收站项移回原位置，系统对话框关联到发起还原的窗口。
    pub fn restore_from_recycle_with_owner(
        &self,
        owner: isize,
        items: &[EntryId],
    ) -> PortResult<usize> {
        let items = items.to_vec();
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::RecycleRestore {
            owner,
            items,
            reply,
        })
    }

    /// 清空回收站。**不可撤销**，确认由 UI 负责。
    pub fn empty_recycle_bin(&self) -> PortResult<()> {
        self.call(|reply| Job::RecycleEmpty { reply })
    }

    /// 设置 / 清除隐藏属性，返回成功的数量。
    pub fn set_hidden(&self, items: &[EntryId], hidden: bool) -> PortResult<usize> {
        let items = items.to_vec();
        self.call(|reply| Job::SetHidden {
            items,
            hidden,
            reply,
        })
    }

    /// 按位设置 / 清除属性，返回成功的数量。
    ///
    /// 批量规则逐项调用：单条失败只影响这一项，调用方才能逐项记录原因。
    pub fn set_attribute_bits(&self, items: &[EntryId], set: u32, clear: u32) -> PortResult<usize> {
        let items = items.to_vec();
        self.call(|reply| Job::SetAttrs {
            items,
            set,
            clear,
            reply,
        })
    }

    /// 多选属性（合计页）。模态，调用方要放在后台线程上。
    pub fn open_multi_properties(&self, items: &[EntryId]) -> PortResult<()> {
        sheet::open_multi(items)
    }

    /// 顺序投递即可，目录显示不等待 Shell 更新任务栏。
    pub fn record_jump_folder(&self, path: std::path::PathBuf) -> PortResult<()> {
        self.enqueue(Job::JumpListVisit(path)).map(|_| ())
    }

    /// 清除 Cabin 任务栏的非固定最近记录，保留系统和其它应用的历史。
    pub fn clear_jump_folders(&self) -> PortResult<()> {
        self.enqueue(Job::JumpListClear).map(|_| ())
    }

    /// 单选条目的本地与同步提供程序共享状态。
    pub fn selected_sharing(&self, id: EntryId) -> PortResult<cabin_core::entry::SharingInfo> {
        self.call(|reply| Job::SelectedSharing { id, reply })
    }

    /// 读取驱动器在 Shell 属性系统中可用的 BitLocker 状态。
    pub fn bitlocker_status(&self, id: &EntryId) -> PortResult<Option<&'static str>> {
        let id = id.clone();
        self.call(|reply| Job::BitLockerStatus { id, reply })
    }

    /// 读取本地文件的附加属性与可写字段。请求过期后不再打开属性处理程序。
    pub fn read_details_metadata(&self, path: std::path::PathBuf, cancel: CancelToken) -> PortResult<DetailsMetadata> {
        self.call(|reply| Job::ReadDetailsMetadata { path, cancel, reply })
    }

    /// 按先前读取的文件版本提交一项属性，再读取系统实际保存的值。
    pub fn write_details_metadata(
        &self,
        path: std::path::PathBuf,
        original: DetailsMetadata,
        change: DetailsMetadataChange,
    ) -> PortResult<DetailsMetadataSaved> {
        self.call(|reply| Job::WriteDetailsMetadata { path, original, change, reply })
    }

    /// 位置在 Shell 里的显示名（`SIGDN_NORMALDISPLAY`），虚拟标签的标题用它。
    pub fn display_name(&self, id: &EntryId) -> PortResult<String> {
        let id = id.clone();
        self.call(|reply| Job::DisplayName { id, reply })
    }

    /// 当前用户的「图片」已知文件夹。图库的递归根目录。
    pub fn pictures_folder(&self) -> PortResult<std::path::PathBuf> {
        self.call(|reply| Job::PicturesFolder { reply })
    }

    /// 位置的父位置（按 Shell 命名空间）。虚拟目录的「上一级」用它。
    pub fn parent(&self, id: &EntryId) -> PortResult<Option<EntryId>> {
        let id = id.clone();
        self.call(|reply| Job::Parent { id, reply })
    }

    /// 位置的解析路径（`SIGDN_DESKTOPABSOLUTEPARSING`）。地址栏编辑态草稿用它。
    pub fn parsing_name(&self, id: &EntryId) -> PortResult<String> {
        let id = id.clone();
        self.call(|reply| Job::ParsingName { id, reply })
    }

    /// 「复制路径」的文本：本地项用文件路径，虚拟项用解析路径，每行带引号。
    ///
    /// 必须在 Shell STA 上解析虚拟项的 PIDL，所以整批一次排队，而不是逐项往返。
    pub fn path_text(&self, ids: &[EntryId]) -> PortResult<Option<String>> {
        let ids = ids.to_vec();
        self.call(|reply| Job::PathText { ids, reply })
    }

    /// 详细信息列的标记 / 作者：整批一次排队，不在 UI 线程逐个往返。
    pub fn entry_property_texts(&self, ids: &[EntryId]) -> PortResult<Vec<EntryPropertyText>> {
        self.entry_property_batch(ids.iter().cloned().map(|id| (id, false)).collect())
    }

    /// 每项的布尔值指示是否仅允许快速属性。按需文件避免读取内容。
    pub fn entry_property_batch(&self, ids: Vec<(EntryId, bool)>) -> PortResult<Vec<EntryPropertyText>> {
        self.read_column_batch(ids, ColumnRead::General)
    }

    /// 按当前视图的属性范围整批读取，虚拟项目始终以 PIDL 定位。
    pub fn read_column_batch(
        &self,
        ids: Vec<(EntryId, bool)>,
        mode: ColumnRead,
    ) -> PortResult<Vec<EntryPropertyText>> {
        self.call(|reply| Job::EntryProperties { ids, mode, reply })
    }
}

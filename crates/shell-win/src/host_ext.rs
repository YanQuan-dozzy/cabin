use super::*;

impl ShellHost {
    /// 桌面命名空间的子项（「显示所有文件夹」镜像导航窗格时用）。
    pub fn desktop_places(&self) -> PortResult<Vec<DesktopPlace>> {
        self.call(|reply| Job::DesktopPlaces { reply })
    }

    /// 导航窗格「库」节点的子项：库的显示名 + 默认保存位置。
    pub fn library_places(&self) -> PortResult<Vec<LibraryPlace>> {
        self.call(|reply| Job::LibraryPlaces { reply })
    }

    /// 导航窗格要监听的 Shell 命名空间根（绝对 PIDL 字节 + 是否递归）。
    ///
    /// 解析名（`shell:Desktop` 等）只在 STA 线程上解析才稳定；UI 拿到字节后
    /// 在自己的窗口线程上注册 `SHChangeNotifyRegister`（窗口属于 UI 线程）。
    pub fn shell_watch_roots(&self) -> PortResult<Vec<(Vec<u8>, bool)>> {
        self.call(|reply| Job::ShellWatchRoots { reply })
    }

    /// 系统为该文件的扩展名推荐的关联处理程序（「打开方式」的子菜单）。
    ///
    /// 只对本地文件有意义；虚拟项返回空列表，调用方退回系统的「选择其他应用」。
    pub fn open_with_apps(&self, id: &EntryId) -> PortResult<Vec<OpenWithApp>> {
        let id = id.clone();
        self.call(|reply| Job::OpenWithApps { id, reply })
    }

    /// 用名字指定的处理程序打开该项；`Ok(false)` 表示系统已不再提供那个处理程序。
    pub fn open_with_app(&self, id: &EntryId, handler: &str) -> PortResult<bool> {
        let id = id.clone();
        let handler = handler.to_string();
        self.call(|reply| Job::OpenWithApp { id, handler, reply })
    }

    /// 查询单个图片当前可用的功能区命令。
    pub fn picture_capabilities(&self, id: &EntryId) -> PortResult<PictureCapabilities> {
        let id = id.clone();
        self.call(|reply| Job::PictureCapabilities { id, reply })
    }

    /// 通过系统处理器原地旋转图片。
    pub fn rotate_picture(&self, id: &EntryId, direction: PictureRotation) -> PortResult<()> {
        let id = id.clone();
        self.call(|reply| Job::RotatePicture { id, direction, reply })
    }

    /// 检查系统 CommandStore 是否提供资源管理器的幻灯片命令。
    pub fn picture_slideshow_available(&self) -> PortResult<bool> {
        self.call(|reply| Job::PictureSlideshowAvailable { reply })
    }

    /// 通过系统命令播放按视图顺序排列的图片。
    pub fn play_picture_slideshow(&self, items: Vec<EntryId>) -> PortResult<()> {
        self.call(|reply| Job::PlayPictureSlideshow { items, reply })
    }

    /// 查询文件关联为单个媒体文件注册的播放命令。
    pub fn media_capabilities(&self, id: &EntryId) -> PortResult<MediaCapabilities> {
        let id = id.clone();
        self.call(|reply| Job::MediaCapabilities { id, reply })
    }

    /// 用 Shell 的 `play` 谓词播放整个选区。
    pub fn play_media(&self, items: Vec<EntryId>) -> PortResult<()> {
        self.call(|reply| Job::PlayMedia { items, reply })
    }

    /// 把整个选区加入系统播放器的播放列表。
    pub fn enqueue_media(&self, items: Vec<EntryId>) -> PortResult<()> {
        self.call(|reply| Job::EnqueueMedia { items, reply })
    }

    /// 打开系统「兼容性疑难解答」，目标为选中的应用程序。
    pub fn troubleshoot_compatibility(&self, items: Vec<EntryId>, owner: isize) -> PortResult<()> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::TroubleshootCompatibility {
            items,
            owner: Some(owner),
            reply,
        })
    }

    /// 查询系统是否启用了「连接到媒体服务器」。
    pub fn can_connect_media_server(&self) -> PortResult<bool> {
        self.call(|reply| Job::MediaServer {
            target: media_server::Target::Connect,
            owner: None,
            reply,
        })
    }

    /// 打开系统的媒体服务器连接向导。
    pub fn connect_media_server(&self, owner: isize) -> PortResult<()> {
        self.run_media_server_command(media_server::Target::Connect, owner)
    }

    /// 由系统断开选中的媒体服务器。
    pub fn disconnect_media_server(&self, owner: isize, device: EntryId) -> PortResult<()> {
        self.run_media_server_command(media_server::Target::Disconnect(device), owner)
    }

    fn run_media_server_command(&self, target: media_server::Target, owner: isize) -> PortResult<()> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::MediaServer {
            target,
            owner: Some(owner),
            reply,
        })?
        .then_some(())
        .ok_or(PortError::Unsupported("系统未启用此媒体服务器命令"))
    }

    /// 查询这些文件和文件夹当前是否支持系统刻录到光盘命令。
    pub fn can_burn_disc(&self, items: Vec<EntryId>) -> PortResult<bool> {
        self.call(|reply| Job::BurnDisc { items, owner: None, reply })
    }

    /// 由 Windows 的刻录命令将这些项交给系统流程。
    pub fn burn_disc(&self, owner: isize, items: Vec<EntryId>) -> PortResult<bool> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::BurnDisc {
            items,
            owner: Some(owner),
            reply,
        })
    }

    /// 查询 Shell 是否为整个选区启用了「打印」。
    pub fn can_print_selection(&self, items: Vec<EntryId>) -> PortResult<bool> {
        self.call(|reply| Job::PrintSelection { items, execute: false, reply })
    }

    /// 查询 Windows 是否为单个压缩文件启用了系统「全部提取」。
    pub fn can_extract_archive(&self, item: &EntryId) -> PortResult<bool> {
        self.call(|reply| Job::CanExtractArchive { item: item.clone(), reply })
    }

    /// 用同一目录的真实文件系统选区执行 Windows 11 的「创建存档」向导。
    pub fn invoke_archive_wizard(&self, items: Vec<EntryId>, owner: isize) -> PortResult<bool> {
        self.call(|reply| Job::InvokeArchiveWizard { items, owner, reply })
    }

    /// 查询当前用户的系统邮件和传真处理程序。
    pub fn recipient_availability(&self) -> PortResult<RecipientAvailability> {
        self.call(|reply| Job::RecipientAvailability { reply })
    }

    /// 由 Windows 为选中的文件打开邮件或传真附件撰写界面。
    pub fn compose_recipient(&self, recipient: Recipient, items: Vec<EntryId>) -> PortResult<()> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::ComposeRecipient { recipient, items, reply })
    }

    /// 以系统数据对象交给 SendTo 的特殊文件目标。
    pub fn send_to_drop(&self, target: std::path::PathBuf, items: Vec<EntryId>) -> PortResult<()> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::SendToDrop { target, items, reply })
    }

    /// 重新确认系统命令后，把整个选区交给系统打印。命令不可用时返回 false。
    pub fn print_selection(&self, items: Vec<EntryId>) -> PortResult<bool> {
        self.call(|reply| Job::PrintSelection { items, execute: true, reply })
    }

    /// 查询原生「共享对象」组为当前一组文件或单个文件夹启用的命令。
    pub fn sharing_permission_capabilities(
        &self,
        items: Vec<EntryId>,
    ) -> PortResult<SharingPermissionCapabilities> {
        self.call(|reply| Job::SharingPermissionCapabilities { items, reply })
    }

    /// 重新核对命令和选中项，把交互与权限处理交给系统对话框。
    pub fn invoke_sharing_permission(
        &self,
        owner: isize,
        items: Vec<EntryId>,
        command: SharingPermissionCommand,
    ) -> PortResult<bool> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::InvokeSharingPermission {
            owner, items, command, reply,
        })
    }

    /// 执行文件操作，系统对话框关联到发起操作的窗口。无窗口的调用方传 0。
    pub fn operate_with_owner(&self, owner: isize, op: FileOp) -> PortResult<()> {
        // 系统进度和用户确认可能超过普通 Shell 请求的等待上限。
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::Operate {
            owner,
            op,
            reply,
        })
    }

    /// 执行文件操作，把进度回调交给自绘进度中心；`abort` 置位后 Shell 在下一个回调中止。
    pub fn operate_with_progress(
        &self,
        owner: isize,
        op: FileOp,
        sink: Box<dyn ProgressSink>,
        abort: AbortHandle,
    ) -> PortResult<()> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::OperateWithProgress {
            owner,
            op,
            sink,
            abort,
            trust_new_destination: false,
            reply,
        })
    }

    /// 目标目录是调用方刚建好的空目录（解压到新文件夹）时的执行入口。
    ///
    /// 独立成方法而不是加一个默认参数：只有调用点知道「这个目标里不可能有同名项」，
    /// 让这层判断显式出现在解压流程里，普通复制 / 移动不会误用静默模式。
    pub fn operate_with_progress_trusting_new_destination(
        &self,
        owner: isize,
        op: FileOp,
        sink: Box<dyn ProgressSink>,
        abort: AbortHandle,
    ) -> PortResult<()> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::OperateWithProgress {
            owner,
            op,
            sink,
            abort,
            trust_new_destination: true,
            reply,
        })
    }

    /// 批量改名并返回 Shell 实际完成的项目，即使中途取消也保留结果。
    pub fn rename_batch(
        &self,
        owner: isize,
        dir: std::path::PathBuf,
        request: RenameBatchRequest,
    ) -> PortResult<RenameBatchReport> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::RenameBatch { owner, dir, request, reply })
    }

    /// 把一段文本写进系统剪贴板（`CF_UNICODETEXT`），「复制路径」用。
    pub fn clipboard_text(&self, text: &str) -> PortResult<()> {
        let text = text.to_string();
        self.call(|reply| Job::ClipboardText { text, reply })
    }

    /// 读取一次文件剪贴板快照，同时记下系统序号以便安全结束剪切。
    pub fn clipboard_snapshot(&self) -> PortResult<Option<ClipboardSnapshot>> {
        self.call(|reply| Job::ClipboardGet { reply })
    }

    /// 仅当系统剪贴板仍为本次剪切读取的版本时清空。
    pub fn clear_clipboard_if_current(&self, sequence: u32) -> PortResult<bool> {
        self.call(|reply| Job::ClipboardClear { sequence: Some(sequence), reply })
    }

    /// 查询虚拟文件夹是否声明支持接收系统文件传输。
    pub fn clipboard_target(&self, id: &EntryId) -> PortResult<bool> {
        self.call(|reply| Job::ClipboardTarget { id: id.clone(), reply })
    }

    /// 在目标的原生文件夹视图中提交粘贴，保留其原生进度、冲突和剪切处理。
    pub fn paste_virtual(&self, owner: isize, dest: EntryId, sequence: u32) -> PortResult<()> {
        self.call_with_timeout(OPERATE_TIMEOUT_MS, |reply| Job::PasteVirtual {
            owner,
            dest,
            sequence,
            reply,
        })
    }
}

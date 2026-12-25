//! # cabin-shell-win
//!
//! **唯一的 STA Shell 线程** + `ShellPort` 的 COM 实现。
//!
//! ## 为什么必须是"一条线程"
//!
//! 第三方 Shell 扩展（右键菜单、属性页、缩略图处理器）大量假设调用方是 STA 且不可重入。
//! Explorer 自己就是一条 UI 线程做完这些事。分散到线程池上调用，轻则菜单弹不出来，
//! 重则整个进程被某个扩展的 bug 带走。
//!
//! 所以：UI 线程 → 请求队列 → 这条线程 → `oneshot` 回复。UI 只看到同步结果。
//!
//! 进程内只允许一条这样的线程（[`ShellHost::spawn`] 是单例）。早期版本把这条约束只写在
//! 注释里，结果是同一进程里并存 5–6 条 STA 线程后 shell32 的首次初始化互相踩：
//! `SHBindToParent` 随机返回 `E_FAIL`、`BindToObject` 随机返回 `E_INVALIDARG`（测试里
//! 表现为随机失败、单跑必过）。现在用 `OnceLock` 把它变成代码约束。
//!
//! **唯一例外**是拖放源（[`drag::start`]）：`SHDoDragDrop` 是一个接管鼠标的嵌套模态循环，
//! 不能跑在 UI 线程的派发回调里，所以由 [`drag::start_detached`] 在一次性 STA 线程上执行。
//! 它同样不碰本模块的枚举/文件操作缓存。
//!
//! ## 线程模型
//!
//! ```text
//! UI 线程                      shell-sta 线程
//!   resolve() ─┐                  ┌─ OleInitialize (STA)
//!              ├─ crossbeam ─────►│  循环：取任务 → 泵窗口消息 → 等下一个
//!   enum()   ──┘                  │    match job { … reply.send(…) }
//!              ◄──── oneshot ─────┘
//! ```

mod assoc;
mod archive;
mod archive_folder;
mod archive_wizard;
mod attrs;
mod burn_disc;
mod caption;
mod clipboard;
mod clipwatch;
mod cloud;
mod colmenu;
mod com;
mod content_search;
mod command_store;
mod context_menu;
mod customize;
mod details_metadata;
mod desktop;
mod device;
mod explorer_menu;
mod extract;
mod personalize;
mod shellnotify;
mod system_theme;
pub mod drag;
mod favorites;
mod fax;
mod fileop;
mod foldermenu;
mod historymenu;
mod thispcmenu;
mod icon;
mod libraries;
mod info_tip;
mod instance;
mod jump_list;
mod media;
mod media_server;
mod menu_icon;
mod navmenu;
mod native_paste;
mod netdrive;
mod netpath;
mod newitem;
pub mod office_preview;
mod open;
mod openwith;
pub mod pdf;
pub mod preview_window;
mod picker;
mod pictures;
mod pidl;
mod preview_handler;
mod props;
mod qatmenu;
mod quick;
mod recent;
mod recipient;
mod rename_batch;
mod recycle;
mod searchmenu;
mod sendto;
mod share;
mod sharing_permissions;
mod sheet;
mod slideshow;
mod shortcut;
mod startup;
mod thispc;
mod viewmenu;
mod window;
mod wsl;

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use cabin_core::clipboard::ClipboardContent;
use cabin_core::entry::Entry;
use cabin_core::id::EntryId;
use cabin_core::ports::{
    AbortHandle, CancelToken, DesktopPlace, FileFavoriteChange, FileFavorites, FileOp,
    HomeRecommendation, IconBitmap, LibraryPlace, NavPlace, OpenWithApp,
    PortError, PortResult, ProgressSink, PropertyItem, ShellIcon, ShellPort, SystemRecentFiles,
    ThisPcPlace, WslPlaces,
};
use cabin_core::undo::ShortcutChange;
use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded, unbounded};
use windows::Win32::Foundation::{LPARAM, WAIT_FAILED, WPARAM};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::{INFINITE, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, PostThreadMessageW, QS_ALLINPUT, TranslateMessage, WM_APP, WM_QUIT,
};

pub use assoc::is_known_extension;
pub use archive::{
    compress_archive_cancellable, compress_archive_reported, compress_zip, compress_zip_cancellable,
    CompressProgress,
};
pub use extract::{extract_archive_to_new_folder, extract_archives_to_new_folders};
pub use clipboard::ClipboardSnapshot;
pub use explorer_menu::{
    ExplorerMenuState, explorer_menu_state, install_explorer_menu, uninstall_explorer_menu,
};
pub use shortcut::ShortcutReport;
pub use caption::enable_client_hit_area;
pub use clipwatch::ClipboardWatcher;
pub use colmenu::{
    ColumnChoice, ColumnMenuChoice, ColumnMenuState, column_choice_menu, column_filter_menu,
    column_menu,
};
/// 系统右键菜单（菜单在 UI 线程上显示，见 `context_menu` 模块头）。
pub use context_menu::{
    NamespaceCommand, background_menu, background_menu_entries, context_menu,
    cursor_screen_position, invoke_background_entry, invoke_item_entry, invoke_namespace_command,
    item_menu_entries, show_archive_extract_dialog, NetworkAction, invoke_network_entry,
    network_context_menu, invoke_network_background_entry, network_background_menu,
    NetworkNavAction, network_navigation_menu,
};
pub use archive_wizard::archive_wizard_registered;
pub use favorites::{explorer_shows_home_recommendations, file_favorite_menu};
pub use fileop::use_shell_conflict_dialog;
pub use foldermenu::{TransferTarget, folder_menu};
pub use instance::{
    activate_window, forward_open_request, instance_requests, is_first_instance,
    process_is_running, start_instance_server,
};
pub use navmenu::{NavMenuChoice, RecentFileChoice, nav_menu, recent_file_menu};
pub use netdrive::{
    disconnect_drive, disconnect_drive_dialog, free_drive_letters, map_drive, mapped_drives, mapped_target,
};
pub use netpath::{UncLevel, network_servers, server_shares, unc_level, unc_server_root};
pub use newitem::{NewItemKind, NewItemType, new_item_menu, new_item_types};
pub use open::{
    add_network_device, network_printers, network_sharing_center, open_device_webpage, remote_desktop,
    launch_command, open_computer_management, open_display_settings, open_drive_properties,
    open_ease_of_access,
    open_folder_options, open_network_place_wizard, open_personalization,
    open_programs_and_features, open_in_terminal, open_format_drive_dialog, open_in_vscode,
    open_system_properties, open_terminal, open_terminal_as_admin, open_storage_sense,
    open_windows_help, open_windows_settings, open_windows_version, open_with_dialog,
    open_with_store_search, pin_to_start,
    run_as_admin, run_as_another_user, set_wallpaper, troubleshoot_compatibility,
    unpin_from_quick_access, unpin_from_start, vscode_path,
};
pub use openwith::{OpenWithChoice, open_with_menu};
pub use personalize::{
    FontInstallReport, install_certificate, install_fonts, install_inf_driver,
    set_lockscreen_wallpaper, set_slideshow_wallpaper,
};
pub use picker::{pick_folder, pick_folder_titled};
pub use media::MediaCapabilities;
pub use pictures::{PictureCapabilities, PictureRotation};
pub use preview_handler::ShellPreview;
pub use details_metadata::{DetailsMetadata, DetailsMetadataChange, DetailsMetadataSaved};
pub use props::{ColumnRead, EntryPropertyText};
pub use qatmenu::{
    PopupMenuEntry, QatMenuChoice, RibbonMenuChoice, RibbonMenuTarget, popup_menu, qat_menu,
    ribbon_context_menu, right_drop_menu,
};
pub use recent::{explorer_shows_recent_files, is_local_file_path};
pub use recipient::{Recipient, RecipientAvailability};
pub use rename_batch::{RenameBatchReport, RenameBatchRequest};
pub use searchmenu::{SearchMenuChoice, search_menu};
pub use sendto::{SendToEntry, invoke_send_to, send_to_entries, uses_shell_drop};
pub use share::{NativeShare, PreparedShare, prepare_share_files};
pub use sharing_permissions::{SharingPermissionCapabilities, SharingPermissionCommand};
pub use historymenu::{RecentChoice, recent_menu};
pub use thispcmenu::{
    ThisPcBackgroundChoice, ThisPcChoice, ThisPcRowChoice, this_pc_background_menu, this_pc_menu,
    this_pc_row_menu,
};
pub use viewmenu::{GroupMenuChoice, SortMenuChoice, group_menu, sort_menu, view_menu};
pub use startup::explorer_start_location;
pub use device::watch_volumes;
pub use shellnotify::watch_shell_namespace;
pub use system_theme::watch_system_theme;
pub use drag::{DropModifiers, drop_modifiers};
pub use window::{
    cursor_client_dip, double_click_time_ms, foreground_window, screen_client_dip,
    screen_client_pixels, tab_detach_placement, watch_window_activation, window_at_screen_point,
    window_placement,
};


mod host_calls;
mod host_ext;
mod host_port;
mod worker;

pub(crate) use worker::*;

/// 等待 Shell 线程就绪的上限。超过就认为 COM 初始化卡死（极少见，但必须有个上限）。
const STARTUP_TIMEOUT_MS: u64 = 5_000;
/// 单次请求的回复上限。Shell 扩展卡住时宁可报错，也不能把 UI 冻死。
const REPLY_TIMEOUT_MS: u64 = 60_000;
/// 会话里虚拟位置序列化 / 还原的等待上限。
///
/// 这两步跑在建窗之前（恢复）与导航保存路径上，MTP / 断线网络命名空间可能一进去就
/// 不返回；短超时让调用方立刻退回语义位置或原始 PIDL 字节，不拖住启动。
const PERSIST_TIMEOUT_MS: u64 = 600;
/// 文件操作的等待上限，比普通请求宽得多。
///
/// `PerformOperations` 的耗时由用户选中的数据量决定，几分钟到几小时都正常。共用
/// [`REPLY_TIMEOUT_MS`] 的后果不是"报个错"：超时只是放弃等待回复，`PerformOperations`
/// 仍在 STA 线程上继续跑，而 UI 已经拿到错误并提示"复制失败"——用户重试就是重复复制。
/// 真正的中断由 Shell 自己的进度对话框负责，这里只留一个兜底上限。
const OPERATE_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;
/// 叫醒 Shell 线程用的线程消息：任务入队后投一条，让它从 `MsgWaitForMultipleObjectsEx`
/// 立刻返回。线程消息没有窗口，`DispatchMessageW` 会直接丢弃，不会进任何窗口过程。
const WM_CABIN_WAKE: u32 = WM_APP + 1;

type Reply<T> = Sender<PortResult<T>>;

/// 作业代次：每次入队自增。超时返回时把它记进作废集合，STA 侧执行前核对。
static NEXT_JOB_GENERATION: AtomicU64 = AtomicU64::new(0);

/// 队列里的一条作业。代次与作业一起走，避免在 `Job` 的每个变体上重复一个字段。
struct Ticket {
    generation: u64,
    job: Job,
}

/// 超时作废的作业要不要跳过：只有会改用户文件系统 / 剪贴板的任务才跳。
///
/// 幂等查询即使晚到也只是白算一遍，回复通道已关闭，不影响任何状态。
fn skip_abandoned(was_abandoned: bool, changes_files: bool) -> bool {
    was_abandoned && changes_files
}

enum Job {
    InvokeArchiveWizard { items: Vec<EntryId>, owner: isize, reply: Reply<bool> },
    CanExtractArchive { item: EntryId, reply: Reply<bool> },
    /// 一步模式：在 Shell STA 上枚举条目右键菜单里的系统项（不弹出）。
    ItemMenuEntries {
        items: Vec<EntryId>,
        owner: isize,
        extended: bool,
        reply: Reply<Vec<cabin_core::menu::ShellEntry>>,
    },
    /// 网络设备的命令来自其父命名空间，不能用服务器路径重建。
    NetworkMenuEntries {
        item: EntryId,
        owner: isize,
        one_step: bool,
        reply: Reply<Vec<cabin_core::menu::ShellEntry>>,
    },
    /// 一步模式：在 Shell STA 上枚举文件夹背景菜单里的系统项（不弹出）。
    BackgroundMenuEntries {
        folder: EntryId,
        owner: isize,
        reply: Reply<Vec<cabin_core::menu::ShellEntry>>,
    },
    ResolveArchiveFolder { item: EntryId, reply: Reply<Option<EntryId>> },
    PreviewHandler(preview_handler::Job),
    SharingPermissionCapabilities {
        items: Vec<EntryId>,
        reply: Reply<SharingPermissionCapabilities>,
    },
    InvokeSharingPermission {
        owner: isize,
        items: Vec<EntryId>,
        command: SharingPermissionCommand,
        reply: Reply<bool>,
    },
    RecipientAvailability { reply: Reply<RecipientAvailability> },
    ComposeRecipient { recipient: Recipient, items: Vec<EntryId>, reply: Reply<()> },
    SendToDrop { target: std::path::PathBuf, items: Vec<EntryId>, reply: Reply<()> },
    #[cfg(test)]
    QuerySendToAttachments { items: Vec<EntryId>, reply: Reply<()> },
    PrintSelection {
        items: Vec<EntryId>,
        execute: bool,
        reply: Reply<bool>,
    },
    DownloadsStartPath {
        reply: Reply<Option<std::path::PathBuf>>,
    },
    /// 「图片」已知文件夹：图库在这里递归取照片与视频。
    PicturesFolder {
        reply: Reply<std::path::PathBuf>,
    },
    Resolve {
        target: String,
        reply: Reply<EntryId>,
    },
    Enumerate {
        id: EntryId,
        cancel: CancelToken,
        reply: Reply<Vec<Entry>>,
    },
    NetworkDevices {
        cancel: CancelToken,
        px: u32,
        reply: Reply<Option<(Entry, Option<IconBitmap>)>>,
    },
    SearchFileContents {
        roots: Vec<std::path::PathBuf>,
        recursive: bool,
        phrase: String,
        cancel: CancelToken,
        reply: Reply<Vec<std::path::PathBuf>>,
    },
    InfoTip { item: EntryId, cancel: CancelToken, reply: Reply<Option<String>> },
    Icon {
        id: EntryId,
        px: u32,
        reply: Reply<ShellIcon>,
    },
    /// 只问角标号（`SHGFI_OVERLAYINDEX`），不取图：图标缓存要按角标身份分桶，
    /// 查缓存之前就得知道这一项带不带角标。
    IconOverlay {
        id: EntryId,
        reply: Reply<Option<u8>>,
    },
    FileTypeIcon {
        extension: String,
        px: u32,
        reply: Reply<IconBitmap>,
    },
    RegisteredIcon {
        location: String,
        px: u32,
        reply: Reply<IconBitmap>,
    },
    Thumbnail {
        id: EntryId,
        px: u32,
        reply: Reply<Option<IconBitmap>>,
    },
    /// 打开虚拟位置里的项（MTP / 压缩包内）：必须在本 STA 线程上解析 PIDL。
    Open {
        id: EntryId,
        reply: Reply<()>,
    },
    /// 会话持久化：用 `IPersistIDList` 序列化虚拟位置。
    PersistVirtualLocation {
        id: EntryId,
        reply: Reply<Option<Vec<u8>>>,
    },
    /// 会话恢复：把持久化的 PIDL 还原成位置，命名空间不可用时回 `None`。
    RestoreVirtualLocation {
        bytes: Vec<u8>,
        reply: Reply<Option<EntryId>>,
    },
    PictureCapabilities {
        id: EntryId,
        reply: Reply<PictureCapabilities>,
    },
    RotatePicture {
        id: EntryId,
        direction: PictureRotation,
        reply: Reply<()>,
    },
    PictureSlideshowAvailable {
        reply: Reply<bool>,
    },
    PlayPictureSlideshow {
        items: Vec<EntryId>,
        reply: Reply<()>,
    },
    /// 音乐 / 视频工具：查询文件关联注册的播放谓词。
    MediaCapabilities {
        id: EntryId,
        reply: Reply<MediaCapabilities>,
    },
    /// 播放整个选区（Shell 的 `play` 谓词，缺省时退回默认打开第一项）。
    PlayMedia {
        items: Vec<EntryId>,
        reply: Reply<()>,
    },
    /// 把整个选区加入系统播放器的播放列表（Shell 的 `enqueue` 谓词）。
    EnqueueMedia {
        items: Vec<EntryId>,
        reply: Reply<()>,
    },
    /// 应用程序工具：打开系统「兼容性疑难解答」。
    TroubleshootCompatibility {
        items: Vec<EntryId>,
        owner: Option<isize>,
        reply: Reply<()>,
    },
    MediaServer {
        target: media_server::Target,
        owner: Option<isize>,
        reply: Reply<bool>,
    },
    BurnDisc {
        items: Vec<EntryId>,
        owner: Option<isize>,
        reply: Reply<bool>,
    },
    #[cfg(test)]
    CheckPictureSlideshow {
        items: Vec<EntryId>,
        reply: Reply<()>,
    },
    /// 位置的 Shell 显示名（虚拟标签的标题）。
    DisplayName {
        id: EntryId,
        reply: Reply<String>,
    },
    /// 位置的父位置（虚拟目录的「上一级」）。
    Parent {
        id: EntryId,
        reply: Reply<Option<EntryId>>,
    },
    /// 位置的解析路径（地址栏编辑态草稿）。
    ParsingName {
        id: EntryId,
        reply: Reply<String>,
    },
    /// 「复制路径」：本地项用文件路径，虚拟项用 Shell 解析路径，每行带引号。
    PathText {
        ids: Vec<EntryId>,
        reply: Reply<Option<String>>,
    },
    Operate {
        owner: isize,
        op: FileOp,
        reply: Reply<()>,
    },
    /// 带自绘进度中心的文件操作：进度回调与取消句柄一起送到 Shell STA。
    OperateWithProgress {
        owner: isize,
        op: FileOp,
        sink: Box<dyn ProgressSink>,
        abort: AbortHandle,
        /// 调用点已明确声明目标是本次新建的空目录（解压到新文件夹）：不再弹系统冲突确认。
        trust_new_destination: bool,
        reply: Reply<()>,
    },
    RenameBatch {
        owner: isize,
        dir: std::path::PathBuf,
        request: RenameBatchRequest,
        reply: Reply<RenameBatchReport>,
    },
    ClipboardGet {
        reply: Reply<Option<ClipboardSnapshot>>,
    },
    ClipboardSet {
        content: ClipboardContent,
        reply: Reply<()>,
    },
    ClipboardClear {
        sequence: Option<u32>,
        reply: Reply<bool>,
    },
    ClipboardTarget {
        id: EntryId,
        reply: Reply<bool>,
    },
    PasteVirtual {
        owner: isize,
        dest: EntryId,
        sequence: u32,
        reply: Reply<()>,
    },
    #[cfg(test)]
    TestVirtualPasteView {
        dest: EntryId,
        reply: Reply<()>,
    },
    #[cfg(test)]
    TestClipboardNamespace {
        content: ClipboardContent,
        reply: Reply<Vec<EntryId>>,
    },
    /// 写纯文本（「复制路径」）。
    ClipboardText {
        text: String,
        reply: Reply<()>,
    },
    Properties {
        id: EntryId,
        reply: Reply<Vec<PropertyItem>>,
    },
    /// 详细信息列：整批读取标记 / 作者。
    EntryProperties {
        ids: Vec<(EntryId, bool)>,
        mode: ColumnRead,
        reply: Reply<Vec<EntryPropertyText>>,
    },
    JumpListVisit(std::path::PathBuf),
    JumpListClear,
    SelectedSharing {
        id: EntryId,
        reply: Reply<cabin_core::entry::SharingInfo>,
    },
    BitLockerStatus {
        id: EntryId,
        reply: Reply<Option<&'static str>>,
    },
    ReadDetailsMetadata {
        path: std::path::PathBuf,
        cancel: CancelToken,
        reply: Reply<DetailsMetadata>,
    },
    WriteDetailsMetadata {
        path: std::path::PathBuf,
        original: DetailsMetadata,
        change: DetailsMetadataChange,
        reply: Reply<DetailsMetadataSaved>,
    },
    QuickAccess {
        reply: Reply<Vec<NavPlace>>,
    },
    FileFavorites {
        reply: Reply<FileFavorites>,
    },
    HomeRecommendations {
        reply: Reply<Vec<HomeRecommendation>>,
    },
    SetFileFavorite {
        owner: isize,
        path: std::path::PathBuf,
        favorite: bool,
        reply: Reply<FileFavoriteChange>,
    },
    RecentFiles {
        reply: Reply<SystemRecentFiles>,
    },
    ThisPc {
        reply: Reply<Vec<ThisPcPlace>>,
    },
    /// WSL 的「Linux」根与发行版（导航窗格那一个节点）。
    WslPlaces {
        reply: Reply<WslPlaces>,
    },
    /// 桌面命名空间的子项（「显示所有文件夹」镜像用）。
    DesktopPlaces {
        reply: Reply<Vec<DesktopPlace>>,
    },
    /// 导航窗格「库」节点的子项（名字 + 默认保存位置）。
    LibraryPlaces {
        reply: Reply<Vec<LibraryPlace>>,
    },
    /// 导航命名空间监听的根（桌面 / 快速访问 / 库）。解析名属于 Shell 线程。
    ShellWatchRoots {
        reply: Reply<Vec<(Vec<u8>, bool)>>,
    },
    /// 系统为该文件的扩展名推荐的关联处理程序（「打开方式」的应用列表）。
    OpenWithApps {
        id: EntryId,
        reply: Reply<Vec<OpenWithApp>>,
    },
    /// 用名字指定的关联处理程序打开该项。
    OpenWithApp {
        id: EntryId,
        handler: String,
        reply: Reply<bool>,
    },
    /// 给这些项在目标目录里各建一个 `.lnk`。
    Shortcut {
        items: Vec<EntryId>,
        dest: EntryId,
        reply: Reply<Vec<std::path::PathBuf>>,
    },
    ShortcutTarget {
        path: std::path::PathBuf,
        reply: Reply<std::path::PathBuf>,
    },
    ShortcutBatch {
        items: Vec<EntryId>,
        dest: EntryId,
        reply: Reply<ShortcutReport>,
    },
    ShortcutReplay {
        changes: Vec<ShortcutChange>,
        redo: bool,
        reply: Reply<ShortcutReport>,
    },
    /// 把回收站项移回原位置。
    RecycleRestore {
        owner: isize,
        items: Vec<EntryId>,
        reply: Reply<usize>,
    },
    /// 清空回收站（确认框由 UI 负责）。
    RecycleEmpty {
        reply: Reply<()>,
    },
    /// 改隐藏属性。
    SetHidden {
        items: Vec<EntryId>,
        hidden: bool,
        reply: Reply<usize>,
    },
    /// 按位设置 / 清除属性（批量规则的「属性」动作）。
    SetAttrs {
        items: Vec<EntryId>,
        set: u32,
        clear: u32,
        reply: Reply<usize>,
    },
}

impl Job {
    /// 这个作业会不会改动用户可见的状态（文件系统 / 回收站 / 剪贴板 / 快捷方式）。
    ///
    /// 只列副作用类任务：只有它们超时后丢弃才是安全的。查询类任务（枚举、图标、
    /// 属性读取）晚到执行也只是白算一遍，回复通道已经关闭，不必特殊处理。
    fn changes_files(&self) -> bool {
        matches!(
            self,
            Job::InvokeArchiveWizard { .. }
                | Job::InvokeSharingPermission { .. }
                | Job::ComposeRecipient { .. }
                | Job::SendToDrop { .. }
                | Job::PrintSelection { execute: true, .. }
                | Job::Open { .. }
                | Job::RotatePicture { .. }
                | Job::PlayPictureSlideshow { .. }
                | Job::PlayMedia { .. }
                | Job::EnqueueMedia { .. }
                | Job::TroubleshootCompatibility { .. }
                | Job::MediaServer { .. }
                | Job::BurnDisc { .. }
                | Job::Operate { .. }
                | Job::OperateWithProgress { .. }
                | Job::RenameBatch { .. }
                | Job::ClipboardSet { .. }
                | Job::ClipboardClear { .. }
                | Job::ClipboardText { .. }
                | Job::PasteVirtual { .. }
                | Job::JumpListVisit(..)
                | Job::JumpListClear
                | Job::WriteDetailsMetadata { .. }
                | Job::SetFileFavorite { .. }
                | Job::OpenWithApp { .. }
                | Job::Shortcut { .. }
                | Job::ShortcutBatch { .. }
                | Job::ShortcutReplay { .. }
                | Job::RecycleRestore { .. }
                | Job::RecycleEmpty { .. }
                | Job::SetHidden { .. }
                | Job::SetAttrs { .. }
        )
    }
}

/// Shell 线程句柄。**可克隆**（内部只是 channel 的发送端 + 线程 id）。
#[derive(Clone)]
pub struct ShellHost {
    tx: Sender<Ticket>,
    /// 唤醒用的线程 id：任务入队后给它投一条 `WM_CABIN_WAKE`。
    /// 线程空闲时等的是「任务或窗口消息」，没有这条消息就只能轮询。
    thread: u32,
    /// 已经超时返回、但可能还排在 STA 队列里的作业代次。
    /// 只增不减是安全的（代次永不复用），执行时顺手移除，集合规模受超时次数限制。
    abandoned: Arc<Mutex<std::collections::HashSet<u64>>>,
}

impl fmt::Debug for ShellHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShellHost").finish_non_exhaustive()
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Arc;

    /// 只有「超时作废」且「会改文件」的作业才跳过；查询类即使晚到也照常执行。
    #[test]
    fn abandoned_jobs_are_skipped_only_when_they_change_files() {
        assert!(skip_abandoned(true, true), "超时的文件操作必须丢弃");
        assert!(!skip_abandoned(true, false), "幂等查询晚到无害，可以继续");
        assert!(!skip_abandoned(false, true), "未超时的作业必须执行");
    }

    /// 分类本身也要守住：典型的副作用与典型查询各挑一个。
    #[test]
    fn side_effect_jobs_are_classified_as_such() {
        let (tx, _rx) = bounded(1);
        let delete = Job::Operate {
            owner: 0,
            op: FileOp::Delete {
                items: Vec::new(),
                permanent: true,
            },
            reply: tx,
        };
        assert!(delete.changes_files(), "文件删除是副作用");
        let (tx, _rx) = bounded(1);
        assert!(
            !Job::Enumerate {
                id: EntryId::from_path(Arc::from(Path::new("C:\\"))),
                cancel: CancelToken::new(),
                reply: tx
            }
            .changes_files(),
            "目录枚举是查询"
        );
    }

    fn entry(path: &str, parent: &str) -> Entry {
        let name = Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Entry::new(
            EntryId::from_path(Arc::from(Path::new(path))),
            name,
            Arc::new(EntryId::from_path(Arc::from(Path::new(parent)))),
            cabin_core::entry::FileAttrs::default(),
        )
    }

    /// 基础通路：枚举 `C:\` 盘根。
    #[test]
    fn enumerates_drive_root() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let id = host.resolve("C:\\").expect("C:\\ 应能解析");
        assert!(
            matches!(id, EntryId::Pidl(_)),
            "PIDL 优先：必须是 Pidl 变体"
        );

        let entries = host
            .enum_folder(&id, &CancelToken::new())
            .expect("枚举应成功");
        assert!(!entries.is_empty(), "C:\\ 不应为空");
        assert!(
            entries
                .iter()
                .any(|entry| entry.name().eq_ignore_ascii_case("Windows")),
            "C:\\ 下应当有 Windows 目录，实际取到 {} 项",
            entries.len()
        );
    }

    /// 虚拟命名空间通路：枚举回收站。
    #[test]
    fn enumerates_recycle_bin_namespace() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let id = host
            .resolve("shell:RecycleBinFolder")
            .expect("回收站应能解析为 PIDL");
        // 专属变体：core 的 FolderKind / 默认列 / 删除语义都依赖它，不能退回普通 PIDL。
        assert_eq!(id, EntryId::RecycleBin);
        // 解析名（GUID）也必须认出同一个位置，地址栏 / 历史回填会用到。
        let by_guid = host
            .resolve("::{645FF040-5081-101B-9F08-00AA002F954E}")
            .expect("GUID 写法应能解析");
        assert_eq!(by_guid, EntryId::RecycleBin);

        // 回收站可能是空的，能枚举就是通过
        let entries = host.enum_folder(&id, &CancelToken::new());
        assert!(entries.is_ok(), "回收站枚举不应失败：{entries:?}");
    }

    /// 虚拟项**没有**文件系统路径——这是 D2 的前提，必须证明。
    #[test]
    fn virtual_items_have_no_filesystem_path() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let id = host.resolve("shell:RecycleBinFolder").expect("解析失败");
        let entries = host
            .enum_folder(&id, &CancelToken::new())
            .expect("枚举失败");
        assert!(id.as_path().is_none());
        for entry in entries.iter().take(3) {
            assert!(
                matches!(entry.id, EntryId::Pidl(_)),
                "Shell 枚举出来的项应是 PIDL：{:?}",
                entry.name
            );
        }
    }

    /// 虚拟位置的标签标题来自 Shell 的显示名；枚举前先能拿到非空名字。
    #[test]
    fn virtual_location_has_a_display_name() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let id = host
            .resolve("shell:RecycleBinFolder")
            .expect("回收站应能解析");
        let name = host.display_name(&id).expect("显示名应能取到");
        assert!(!name.trim().is_empty(), "显示名不能是空白");
    }

    /// 虚拟位置的「上一级」走 Shell 父 PIDL：目录节点能取到父位置且父位置有显示名。
    #[test]
    fn virtual_parent_moves_up_the_namespace() {
        let _guard = context_menu::MENU_TEST_LOCK.lock().unwrap();
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let id = host.resolve("C:\\Windows").expect("Windows 应能解析");
        assert!(id.as_path().is_none(), "解析结果按 PIDL 优先");
        let parent = host
            .parent(&id)
            .expect("父位置查询不应失败")
            .expect("Windows 有父位置");
        let name = host.display_name(&parent).expect("父位置应有显示名");
        assert!(!name.trim().is_empty());
        // 连 PIDL 都没有的伪位置不能假装有父级。
        assert!(host.parent(&EntryId::ThisPc).is_err());
    }

    /// 地址栏编辑态需要解析路径：本地目录的 PIDL 也应给出可再次解析的路径文本。
    #[test]
    fn virtual_location_has_a_parsing_name() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let id = host.resolve("C:\\Windows").expect("Windows 应能解析");
        let text = host.parsing_name(&id).expect("解析路径应能取到");
        assert!(
            text.to_ascii_lowercase().contains("windows"),
            "解析路径应包含 Windows：{text}"
        );
    }

    /// 「复制路径」：本地项用文件路径，虚拟项用解析路径，一行一个、都带引号。
    #[test]
    fn path_text_quotes_local_and_virtual_items() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let local = EntryId::from_path(Arc::from(Path::new("C:\\Windows\\explorer.exe")));
        let virtual_item = host.resolve("C:\\Windows").expect("Windows 应能解析");
        let text = host
            .path_text(&[local, virtual_item])
            .expect("复制路径不应失败")
            .expect("至少有一行");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with('"') && lines[0].ends_with('"'));
        assert!(lines[0].contains("explorer.exe"));
        assert!(lines[1].to_ascii_lowercase().contains("windows"));
        assert!(host.path_text(&[]).expect("空列表不应失败").is_none());
    }

    /// 虚拟位置的打开必须走 STA 的 PIDL 通路；连 PIDL 都没有的伪位置要明确报
    /// `Unsupported`，而不是悄悄落到 `ShellExecuteW` 的本地路径分支。
    #[test]
    fn virtual_open_rejects_positions_without_a_pidl() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let error = host.open(&EntryId::ThisPc).expect_err("此电脑没有可执行的项");
        assert!(matches!(error, PortError::Unsupported(_)), "{error:?}");
    }

    #[test]
    fn bad_target_is_not_found_not_panic() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let result = host.resolve("Q:\\no-such-volume-7c1f");
        assert!(result.is_err());
    }

    /// 图标通路：`C:\Windows\explorer.exe` 是最稳的"一定有图标"的对象。
    #[test]
    fn loads_a_real_icon() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let path = "C:\\Windows\\explorer.exe";
        if !Path::new(path).exists() {
            // 精简镜像上可能没有，跳过而不是假装通过。
            println!("跳过：{path} 不存在");
            return;
        }
        let bitmap = host
            .icon(&entry(path, "C:\\Windows"), 32)
            .expect("取图标应成功");
        assert_eq!((bitmap.width, bitmap.height), (32, 32));
        assert_eq!(bitmap.pixels.len(), 32 * 32 * 4);
        assert!(
            bitmap.pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0),
            "整张图全透明，说明 DIB 读坏了（多半是 GetDIBits 的行序或位深）"
        );
    }

    #[test]
    fn loads_a_file_type_icon_without_an_existing_file() {
        let host = ShellHost::spawn().expect("Shell 线程应能启动");
        let bitmap = host
            .file_type_icon("cabin-unregistered-type-7c1f", 16)
            .expect("未注册的扩展名也应能取到 Windows 的通用文件图标");
        assert!(bitmap.width > 0 && bitmap.height > 0);
        assert_eq!(
            bitmap.pixels.len(),
            bitmap.width as usize * bitmap.height as usize * 4
        );
        assert!(bitmap.pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
    }

    /// 图标缓存键不含路径：扩展名大小写不同也共用一张位图。
    #[test]
    fn icon_key_ignores_path_and_case() {
        let a = entry("C:\\a\\x.TXT", "C:\\a");
        let b = entry("D:\\b\\y.txt", "D:\\b");
        assert_eq!(a.icon_key, b.icon_key);
        assert_ne!(a.icon_key, entry("D:\\b\\z.bin", "D:\\b").icon_key);
    }
}

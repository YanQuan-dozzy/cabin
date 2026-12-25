//! 主视图。
//!
//! 一个组件装下整个窗口：命令栏 / 导航窗格 / 详细信息列表 / 状态栏。
//!
//! ## 为什么从 0.100 迁到 0.108
//!
//! 0.100 上有四个硬伤：`Grid` 的 `STAR` 行不分配、
//! `ScrollViewer` 拿不到视口（内容溢出到状态栏上）、没有键盘事件、`TextBlock` 没有
//! `font_family`。当时的绕法是"竖向 `StackPanel` + 每段写死高度 + 只渲染一屏行"，
//! 代价是**列表不能滚动**。
//!
//! 0.108 全部修好，所以这里回到正常写法：
//! - 布局交给 `Grid` 的 `Pixel`/`STAR` 行，不再自己算宽高；
//! - 列表用 `ScrollViewer` + `ItemsRepeater::virtual_source` 真虚拟化，滚轮可用；
//! - 键盘用 `on_preview_key_down`，语义全部转成 `cabin_core` 的选择模型操作。
//!
//! 视图里**没有任何颜色或尺寸字面量**，全部来自 `Tokens`。
//!
//! ## 图标是怎么来的
//!
//! 目录条目先显示，随后后台按 `IconKey` 去重取图（文件夹逐项取，不能共用一张图）。位图经
//! `cabin-thumbs` 编码成 PNG，经 `Msg::IconsReloaded` 回到 UI 线程，行里直接使用 `Image::source_data`。

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cabin_core::app::EntryFilter;
use cabin_core::breadcrumb;
use cabin_core::columns::{ColumnFilterCriteria, ColumnFilters};
use cabin_core::command::QatCommand;
use cabin_core::folder_view::{FolderView, file_path_key};
use cabin_core::gallery::GalleryRoots;
use cabin_core::i18n::{tr, tr_args, tr_fill};
use cabin_core::entry::Entry;
use cabin_core::naming;
use cabin_core::ports::{
    BackgroundMenuChoice, BackgroundMenuState, ContextMenuOutcome, DesktopPlace, FileOp,
    LibraryPlace, PortError, ThisPcKind, ThisPcPlace, WslPlaces,
};
use cabin_core::prelude::*;
use cabin_core::preview::{self, MediaKind, PreviewDoc, PreviewInline, PreviewKind};
use cabin_core::quick_access::PinnedFolders;
use cabin_core::reconcile::SnapshotDelta;
// 显式导入，避免与 `windows_reactor::WindowPlacement`（屏幕像素、供 `initial_placement`）
// 在同名 glob 导入下产生歧义：两者字段相同，混用会悄悄拿错类型。
use cabin_core::settings::WindowPlacement;
use cabin_core::session::Session;
use cabin_core::shortcuts::ShortcutGroup;
use cabin_core::sort::{FolderOrder, SortDirection, SortKey};
use cabin_fs_win::{
    DirChange, DriveInfo, IndexEvent, IndexHost, WindowsNameOrder, drive_mask, drives,
    enumerate_dir, is_ntfs, read_entry, read_text_preview,
};
use cabin_search::{Hit, Query, SearchOptions, SearchStats, search_folder, search_roots, search_tree};
use cabin_shell_win::{
    ClipboardWatcher, ColumnChoice, ColumnMenuChoice, ColumnMenuState, GroupMenuChoice,
    NavMenuChoice, NewItemType, RecentFileChoice, SearchMenuChoice, ShellHost, SortMenuChoice,
    ThisPcRowChoice, TransferTarget,
    column_choice_menu, column_filter_menu, column_menu, cursor_client_dip, folder_menu,
    group_menu, mapped_drives, nav_menu, recent_file_menu,
    open_folder_options, open_terminal, open_windows_help, open_windows_version,
    search_menu, sort_menu, this_pc_row_menu, unpin_from_quick_access, view_menu,
};
use cabin_thumbs::{CacheKey, CachedIcon, DiskThumbCache, IconCache};
use cabin_ui_kit::{
    CommandArea, IconRef, Theme, backdrop, color, measure_text_width, profile::ThemeProfile,
};
use windows_reactor::*;
use windows_reactor::drag_source::{DragItem, DragItems, DragPayload, DragStarting};

use crate::config::{self, config_file};
use crate::format;

// ---- 拆出的子模块（批次 1：无状态叶子） ----
mod persistence;
mod grouping;
mod ops;
mod batch_rename;
mod watch;
mod load_task;
mod search_filters;
mod column_filters;
mod search_history;
mod recent_files;
mod home_recommendations;
mod picture_commands;
mod media_commands;
mod file_favorites;
mod open_with;
mod print_command;
mod sharing_permissions;
mod recipient_commands;
mod burn_disc;
mod archive_creation;
mod archive_actions;
mod dedupe;
mod tools;
pub use tools::StreamRow;
mod focus;
mod item_info_tip;
mod tab_file_hover;
mod tab_transfer;
mod listing_thumbnails;
mod listing_scroll;
mod details_metadata;
mod progress;
mod properties;
mod wheel_view;

use focus::{FocusArea, FocusRegion, file_pane_action_shortcut, focus_cycle_direction};
use item_info_tip::ItemInfoTip;
use listing_thumbnails::{ListingThumbnails, LoadedThumbnails};
use details_metadata::{DetailsMetadataState, MetadataMessage};
use progress::{FileOpProgressState, FileOpWork};
use wheel_view::{FileWheel, FileWheelScope};
use tab_file_hover::TabFileHover;
use tab_transfer::{
    PendingTabTransfer, TabDropLayout, TabDropPosition, TabTransferReceipt, TabTransferReply,
    TabTransferRequest, TransferredTab, apply_transferred_folder_view,
};
use persistence::*;
use grouping::*;
use ops::*;
use watch::*;
use load_task::*;
use search_filters::SearchFilters;
use recent_files::RecentFiles;
use home_recommendations::HomeRecommendations;
use file_favorites::FileFavoriteState;
pub use search_filters::SearchFilterGroup;
pub use cabin_core::saved_search::{SavedSearch, SearchScope};

// ---- 拆出的子模块（批次 3：update 分域） ----
mod update;
use update::*;
// ---- 拆出的子模块（批次 5：视图分区） ----
mod view;
use view::*;

// ---- 拆出的子模块（批次 2：消息与状态） ----
mod message;
mod state;
mod interaction;

use message::*;

// ---- Win11 自绘弹层菜单（原本在拆分前的 explorer.rs 里） ----
mod menu_overlay;
use menu_overlay::OpenMenu;
// ---- 命令面板（B1） ----
mod palette;
use palette::PaletteState;
use state::*;
use interaction::*;
pub use message::{Msg, PaneDivider, SettingsField, HomeFilter};
pub use cabin_core::home_filter::HomeTypeFilter;
pub use state::{RibbonTab, Startup, ViewToggle};

/// 盘符轮询间隔。设备通知到达后的兜底核查节奏，代价是两秒一次系统调用。
const DRIVE_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// 收到 `WM_DEVICECHANGE` 之后再核查一次的延迟：卷挂载完成前位图可能还是旧的。
const DEVICE_RECHECK_DELAY: std::time::Duration = std::time::Duration::from_millis(700);

/// Shell 命名空间通知的去抖延迟：Explorer 一次固定 / 取消固定会连发多条，
/// 逐条重读快速访问就是几次同步 Shell 调用。
const SHELL_NOTIFY_DELAY: std::time::Duration = std::time::Duration::from_millis(600);

/// 窗口位置落盘的延迟：拖动 / 缩放会连续触发 `Resized`，不能每一帧都写设置文件。
const PLACEMENT_PERSIST_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// 会话落盘的延迟：双击进目录、前进后退、地址栏跳转都会连续触发导航，每次都写
/// `session.txt` 就是每条路径一次 `create_dir_all` + `write` + `rename`。
///
/// 攒在内存里只影响磁盘，不影响恢复——关窗口走 `session_book::window_closed`，
/// 它读的是内存里的最新快照。
const SESSION_PERSIST_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

/// 本进程是否已经用过 `settings.txt` 里的兜底位置。
///
/// 每个窗口的位置来自自己的会话条目（见 `session_book`），这里只挡"没有会话条目时回落到
/// 最近一次矩形"；否则「Ctrl+N / 打开新窗口」出来的窗口会精确叠在同一位置。
static PLACEMENT_RESTORED: AtomicBool = AtomicBool::new(false);

/// 双击判定的时间窗（毫秒）。
///
/// 与资源管理器共用系统「双击速度」：`cabin-shell-win` 每次现查
/// `GetDoubleClickTime()`，改设置后立刻生效；非 Windows 构建回落 500。
fn double_click_window_ms() -> u128 {
    cabin_shell_win::double_click_time_ms() as u128
}

/// 拖动开始的位移阈值（DIP）。太小会把单击时的轻微抖动当成拖放。
const DRAG_THRESHOLD: f64 = 4.0;

/// 拖动悬停在折叠的导航节点上多久后自动展开（原生"弹簧文件夹"约一秒）。
const NAV_SPRING_DELAY: std::time::Duration = std::time::Duration::from_millis(1000);

/// 是否使用 WinUI 原生拖放源（`Border::can_drag` + `DragStarting`）。
///
/// 原生路径由框架接管指针、拖影与跨进程数据协商，不再在 UI 线程上跑 OLE 的嵌套循环。
/// 保留旧的自绘阈值 + `SHDoDragDrop` 分支便于回退：
/// 把这里改成 `false` 就回到旧实现。原生路径接上文件数据后这段旧代码删除。
const NATIVE_DRAG: bool = true;

/// 搜索输入的去抖窗口（毫秒）。
///
/// 每敲一个字就遍历一次目录太贵——网络盘上尤其明显，而且上一轮还没跑完就要取消。
/// 250ms 是"打字停顿"的下限，再短会把连续输入拆成好几轮。
const SEARCH_DEBOUNCE_MS: u64 = 250;

/// 搜索期间把增量结果推给列表的最小间隔（毫秒）。
const SEARCH_PUBLISH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

/// 一次加载最多取多少种按类型共享的图标。
///
/// 一屏 60 行左右，留一倍余量足够。为什么要设上限：Shell 扩展坏的机器上单个图标可能要
/// 几百毫秒，几十个不同扩展名的目录会让首屏等到超时。超出的行先显示占位色块。
const ICON_BUDGET: usize = 96;

/// 一次加载最多逐项取多少个文件夹图标。
///
/// 文件夹图标不能按 `IconKey::folder()` 去重：自定义图标、WSL / OneDrive 角标都只属于
/// 那一个目录。给到普通类型预算的两倍，覆盖常见的项目目录与系统目录；超出后不再请求
/// Shell，避免几千个子目录的目录把图标加载拖到不可接受。
const FOLDER_ICON_BUDGET: usize = 192;

/// 搜索结果收集图标类型时最多查看多少条命中。
///
/// 全盘搜索可能有上百万条结果；逐条查 `HashSet<IconKey>` 只为找出前 96 种图标，
/// 在 UI 线程上要为几十万条重复扩展名白做哈希。前 4096 条已覆盖首屏和随后一段
/// 滚动；目录列表不设这个上限，避免远处出现的扩展名缺图。
const SEARCH_ICON_SCAN_LIMIT: usize = 4096;

/// 地址栏输入补全最多列几项。原生下拉通常 8～10 项，再多会盖住半屏列表。
const ADDRESS_SUGGEST_LIMIT: usize = 10;

/// 导航图标固定按 32px 取（16 DIP × 2 倍超采样），与列表图标同一把尺子。
const NAV_ICON_PX: u32 = 32;

/// 此电脑页的图标按 256px 取：图标视图最大一档是 256 DIP，再按小档位缩放。
/// 项目数固定（盘符 + 命名空间设备），多出来的解码开销可以忽略。
const THIS_PC_ICON_PX: u32 = 256;

/// 详细信息窗格左侧的图标：48 DIP，按 96px 取。
const DETAILS_ICON_PX: u32 = 96;

/// 详细信息窗格顶部预览用的缩略图像素边长。
///
/// 原生 Win11 的横幅约 230×120 DIP，256px 在 200% 缩放下也够用；再大只是多解码。
const DETAILS_THUMB_PX: u32 = 256;

/// 「此电脑」在导航图标表里的键：它没有本地路径，但需要一张原生图标。
const THIS_PC_KEY: &str = "::thispc";
const HOME_KEY: &str = "::home";
/// 导航窗格「图库」的键。没有路径也没有命名空间，点击走 `EntryId::Gallery`。
const GALLERY_KEY: &str = "::gallery";
/// 导航窗格「Linux」（WSL）节点的键：图标取 Shell 给 `\\wsl.localhost` 的那一张，
/// 点击 / 展开走 `Msg::NavToggleWsl`，所以不按路径当普通目录节点。
const LINUX_KEY: &str = "::linux";
/// 导航窗格里「库」的命名空间键（图标表与展开状态都用它）。
const LIBRARIES_KEY: &str = "::libraries";
/// 导航窗格里「网络」的命名空间键。
const NETWORK_KEY: &str = "::network";
const DESKTOP_KEY: &str = "::desktop";
const CONTROL_KEY: &str = "::control";
const RECYCLE_KEY: &str = "::recycle";

/// 功能键（`VK_F*`）与菜单键。Reactor 的 `VirtualKey` 只给了常用字母与导航键的常量，
/// 功能键直接用裸值（值来自 Win32 `VK_*`）。
const VK_F1: VirtualKey = VirtualKey(0x70);
const VK_F2: VirtualKey = VirtualKey(0x71);
const VK_F3: VirtualKey = VirtualKey(0x72);
const VK_F4: VirtualKey = VirtualKey(0x73);
const VK_F5: VirtualKey = VirtualKey(0x74);
const VK_F10: VirtualKey = VirtualKey(0x79);
/// `F11`：原生的全屏切换。
const VK_F11: VirtualKey = VirtualKey(0x7A);
/// 菜单键（键盘上 Win 键右侧那颗），与 `Shift+F10` 同效。
const VK_APPS: VirtualKey = VirtualKey(0x5D);

/// 缩略图落盘缓存的预算：超过 `BUDGET` 就在启动时清到 `TARGET`。
///
/// 256 MB 大约是一万张 128px 缩略图；再大对用户没有意义，只会让"清缓存"变成一件
/// 真要等一会儿的事。
const THUMB_CACHE_BUDGET: u64 = 256 * 1024 * 1024;
const THUMB_CACHE_TARGET: u64 = 192 * 1024 * 1024;

/// 缩略图缓存目录（与设置 / 会话 / 崩溃日志同一层）。
fn thumb_cache_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("Cabin").join("thumbcache"))
}

/// 目录快照目录。与缩略图缓存分开，便于按需单独清理。
fn listing_cache_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("Cabin").join("listing-cache"))
}

/// 正在后台跑的耗时操作。
///
/// 目前只有压缩：它可以报告「正在写入 <名字>（已写入 k 个条目）」（`tar.exe -v` 的条目行），
/// 但没有百分比——递归展开后的条目总数事先不可知，也不伪造分母。名字按控制台代码页解码，
/// 中文系统上已按 ANSI 代码页兜底，仍可能有替换符。"按 Esc 停下"仍是用户等长操作时
/// 最直接的出口。
struct RunningOp {
    cancel: CancelToken,
    /// 已写入的条目数；`0` 表示还没有收到第一条进度。
    entries: u64,
    /// 刚写入的条目名；空串表示这一条进度没带名字。只有压缩会填。
    current: String,
    /// 按 Esc 之后状态栏显示的文案。压缩与批量操作共用这一条通道，文案由发起方定。
    label: &'static str,
}

impl Drop for RunningOp {
    fn drop(&mut self) {
        // 窗口关闭时后台 tar 也应收尾，避免留下仍在写入的包。
        self.cancel.cancel();
    }
}

enum AddressSuggestionSource {
    Empty,
    Loading {
        parent: String,
        cancel: CancelToken,
        task: ComponentTask,
    },
    Ready(cabin_fs_win::CompletionSnapshot),
    /// 父目录超出快照预算或不可读，已尝试枚举当前前缀。
    Prefix,
    /// 网络邻居的服务器 / 某个服务器的共享。
    ///
    /// 键是补全父路径（`\\` 或 `\\server\`）：同一层内换前缀只过滤这份名字，
    /// 不再跑一次会同步访问网络的 WNet 枚举。
    Network {
        parent: String,
        entries: Vec<cabin_fs_win::PathCompletion>,
    },
}

/// 一步模式下系统菜单项的作用对象。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellMenuTarget {
    /// 条目菜单：选区。
    Items(Vec<EntryId>),
    /// 背景菜单：当前文件夹。
    Background(EntryId),
    /// 导航窗格行：单个文件夹 / 驱动器，不要求它在当前列表中被选中。
    NavItem(EntryId),
    /// 「此电脑」格子自己的选择独立于文件列表和导航树。
    ThisPcDrive(EntryId),
    /// 在「网络」中枚举出的原始设备 PIDL。
    NetworkComputer(EntryId),
}

pub struct ExplorerView {
    theme: Theme,
    core: AppCore,
    shell: Option<ShellHost>,
    /// 每次导航 +1。用来丢弃过期的加载结果，也给 `VirtualSource` 当 key revision。
    revision: u64,
    /// 只影响行外观的变化（选中、排序、加载完成）都要 +1。
    ///
    /// `VirtualSource` 用 key revision 判断"要不要重新取行"；选中态变了但 key 没变时，
    /// 已实现的行不会重建，选中色就不会更新。这个计数器专管这件事。
    row_epoch: u64,
    /// 当前虚拟位置的父位置（Shell 命名空间）。本地目录恒为 `None`，用路径的父级。
    virtual_parent: Option<EntryId>,
    /// 当前虚拟位置的解析路径（地址栏编辑态草稿）。本地目录用 `current_path()`。
    virtual_address: Option<String>,
    /// 当前虚拟位置的面包屑（根 → 当前），由加载任务沿 Shell 父 PIDL 算好。
    virtual_crumbs: Vec<(String, EntryId)>,
    /// 「图库」递归的根目录（「图片」已知文件夹）。读不到时为 `None`。
    gallery_root: Option<PathBuf>,
    /// 「管理集锦」添加的额外目录（不含「图片」本身）。
    gallery_roots: GalleryRoots,
    /// 命名工作区（B4），来自 `workspaces.txt`：多份、可命名、可覆盖。
    workspaces: cabin_core::workspace::WorkspaceBook,
    /// 当前选中的集锦；`None` = 「全部照片」。
    gallery_selected: Option<PathBuf>,
    /// 图库扫描的取消令牌：离开图库、换标签或重新扫描时作废旧任务。
    gallery_cancel: CancelToken,
    /// 下一次加载完成后是否把导航树展开到当前文件夹。
    ///
    /// 换目录 / 切标签 / 新标签要展开（原生默认行为）；`F5` 与监听触发的重扫不展开，
    /// 否则用户手动折叠过的树会在每次自动刷新时又被撑开。
    reveal_nav: bool,
    /// 行数据缓存（名称 / 日期 / 大小 / 图标）。键命中时不再逐行格式化。
    ///
    /// 放在 `RefCell` 里是因为 `view(&self)` 只拿得到共享引用；缓存命中也只是
    /// 读一层 `Arc`，不改变任何可观察行为。
    row_cache: RefCell<RowCache>,
    /// 图标 / 缩略图 / 显示设置（隐藏扩展名、列集合）的版本。
    ///
    /// 这些输入不进 `entries`，但会改变行数据；单独计一个版本让缓存失效。
    assets_epoch: u64,
    loading: bool,
    directory_cancel: CancelToken,
    directory_load: Option<ComponentTask>,
    /// 当前列表从哪个目录枚举而来。切换中标签目标可能已经变化。
    displayed_location: Option<EntryId>,
    /// 回收站单独记住列和宽度，离开时一起还原，避免窄名称列影响普通目录。
    recycle_columns: Option<(ColumnSet, ColumnWidths)>,
    /// 进入特殊目录后不能把专用列写成所有目录的默认列。
    general_columns: ColumnSet,
    column_template: cabin_core::columns::ColumnTemplate,
    error: Option<String>,
    last_press: Option<(usize, Instant)>,
    /// 视口能放几行，用于 PageUp/PageDown 的步长。由 `on_window_size` 维护。
    viewport_rows: usize,
    /// 客户区宽度（DIP）。列表视图按它把列宽压到一屏内，避免右侧列被裁掉。
    viewport_width: f64,
    /// 客户区高度（DIP）。命令区折叠后要重算可视行数，得留一份原始高度；
    /// 自绘弹层也要夹在窗口里（`viewport_rows` 只有行数、没有像素）。
    viewport_height: f64,
    /// Win11 的自绘弹层菜单。Win10 仍是 Win32 模态菜单，这里始终是 `None`。
    menu: Option<OpenMenu>,
    /// 命令面板（B1）。`None` 表示没打开；打开时盖住菜单并接管键盘。
    palette: Option<PaletteState>,
    /// 命令面板输入框：打开后要把焦点交给它（与地址栏 / 搜索框同一套重试策略）。
    palette_editor: ElementRef<TextBox>,
    /// 最近使用过的命令键（`Ctrl+Shift+P` 空输入时按它排序），存 `palette-recent.txt`。
    palette_recent: cabin_core::palette::CommandHistory,
    /// 跨目录共用的图标 LRU。后台线程要写它，所以是 `Mutex` + `Arc`，
    /// 但只在"查/插"的瞬间持有锁，Shell 调用一律在锁外。
    icon_cache: Arc<Mutex<IconCache>>,
    /// 当前这一屏可用的图标快照。行渲染只读它，不发请求。
    icons: LoadedIcons,
    /// 因切目录、切视图或更新搜索结果而失效的图标批次应立即结束。
    icon_load: Option<ComponentTask>,
    listing_thumbnails: ListingThumbnails,
    details_metadata: DetailsMetadataState,
    file_wheel: Rc<RefCell<FileWheel>>,
    /// 缩略图的落盘缓存（跨会话复用）。`None` 表示没有可用的缓存目录。
    thumb_disk: Option<DiskThumbCache>,
    /// 目录快照落盘（cache-first）：重进看过的目录先垫出上次的列表。
    listing_cache: Option<cabin_fs_win::ListingCache>,
    /// 取图标位图的像素边长（随视图模式变）。缓存 key 也用它。
    icon_px: u32,
    /// 状态栏的临时提示（操作失败、剪贴板不可用）。下次导航或操作成功时清掉。
    notice: Option<String>,
    /// 正在跑的耗时操作。有值时根节点把 Esc 转成取消，不再往下发快捷键。
    running_op: Option<RunningOp>,
    /// 复制 / 移动 / 删除的队列与进度卡片。
    file_ops: FileOpProgressState,
    /// 系统共享订阅按窗口持有。等待存储项时，新请求会取消旧结果。
    native_share: Option<cabin_shell_win::NativeShare>,
    share_load: Option<ComponentTask>,
    picture_commands: picture_commands::PictureCommands,
    media_commands: media_commands::MediaCommands,
    print_command: print_command::PrintCommand,
    open_with_apps: open_with::OpenWithState,
    archive_actions: archive_actions::ArchiveActions,
    archive_wizard: Option<ComponentTask>,
    sharing_permissions: sharing_permissions::SharingPermissions,
    recipient_commands: recipient_commands::RecipientCommands,
    burn_disc: burn_disc::BurnDisc,
    /// 当前打开的输入框对话框。`None` 表示没有。
    dialog: Option<DialogState>,
    focus_area: FocusArea,
    /// 地址栏是否处于编辑态。编辑时面包屑换成 `TextBox`。
    address_editing: bool,
    /// 最近一次面包屑分段点击的窗口坐标。
    ///
    /// 面包屑装在地址栏的点击容器里（点空白进编辑态），分段点击会冒泡到容器。用坐标
    /// 认出「这是同一次点击」，避免点了某一段之后又莫名其妙进入编辑态。
    crumb_press: Option<(f64, f64)>,
    /// 地址栏编辑中的草稿。回车才提交，Esc / 失焦丢弃。
    address_draft: String,
    /// 地址栏编辑框的元素引用：`Ctrl+L` 后要把键盘焦点交给它。
    ///
    /// 0.108 的元素引用在绑定前入队会失败，所以用定时器延后到渲染提交之后再请求。
    address_editor: ElementRef<TextBox>,
    /// 待触发的地址栏聚焦定时器。持有它才有生命周期，丢弃会取消投递。
    address_focus_timer: Option<ComponentTimer>,
    /// 地址栏输入补全候选（当前草稿的匹配子项）。空表示不画下拉。
    address_suggestions: Vec<cabin_fs_win::PathCompletion>,
    /// 键盘焦点留在编辑框，候选列表只把高亮行滚进视口。
    address_suggestion_rows: ElementRef<ItemsRepeater>,
    /// 键盘高亮的补全候选下标；`None` = 没有高亮，回车按草稿提交。
    address_suggest_index: Option<usize>,
    /// 当前编辑态的父目录枚举；同一父目录只启动一次读取。
    address_suggest_source: AddressSuggestionSource,
    /// 父目录或编辑会话变化时作废此前的后台枚举。
    address_suggest_token: u64,
    /// `Tab` 补全后把光标放到末尾的重试定时器（元素引用绑定前入队会失败）。
    address_caret_timer: Option<ComponentTimer>,
    /// 输入框里正在预览的内联补全。`None` 表示框里就是草稿本身。
    ///
    /// 只影响显示：草稿始终是用户敲进去的那一段，提交 / 继续补全都以草稿为准。
    address_inline: Option<cabin_fs_win::InlineCompletion>,
    /// 刚删掉选中后缀时暂时不补，否则退格会"删一格又补回来"，什么都删不掉。
    /// 下一次真正打字（文本不再是显示文本的前缀）时解除。
    address_inline_suppressed: bool,
    /// 内联补全的后缀选中定时器：文本要等下一次渲染才进输入框。
    address_inline_timer: Option<ComponentTimer>,
    /// 就地重命名状态；`None` 表示没有在改名。
    rename: Option<InlineRename>,
    batch_rename_running: bool,
    shortcut_replay_running: bool,
    /// 行内编辑框的元素引用（与地址栏同样的渲染后再聚焦策略）。
    rename_editor: ElementRef<TextBox>,
    compact_list: ElementRef<ItemsRepeater>,
    details_repeater: ElementRef<ItemsRepeater>,
    /// 图标网格每段一个 repeater（无分组时只有一段）：组内格子行等高，
    /// 标题不进虚拟流，总高确定，滚动到底部不再因高度估算变化而抖动。
    icon_section_repeaters: RefCell<Vec<ElementRef<ItemsRepeater>>>,
    icon_layout: RefCell<Option<Rc<IconStripLayout>>>,
    rename_focus_timer: Option<ComponentTimer>,
    /// 窗口句柄。拖放源只用它取拖影，拖放本身在一次性 STA 线程上跑（`drag::start_detached`）。
    hwnd: isize,
    window_active: bool,
    /// 「按住拖出一个条目」的手势状态。行回调与 `update` 共用同一份（见 `DragTracker`）。
    drag: Rc<DragTracker>,
    right_press_generation: u64,
    tab_file_hover: TabFileHover,
    /// 空白处框选。`None` 表示没在框选。
    marquee: Option<Marquee>,
    marquee_generation: u64,
    marquee_timer: Option<ComponentTimer>,
    marquee_viewport: ElementRef<ScrollViewer>,
    listing_scroll: listing_scroll::ListingScroll,
    /// 标记 / 作者列的按需读取进度。
    property_scan: properties::PropertyScan,
    /// 框选的几何采样（行回调写、`update` 读）。
    marquee_tracker: Rc<MarqueeTracker>,
    /// 系统剪贴板监听。`None` 表示没起来（粘贴仍可用，只是外部复制后不会自动亮起）。
    /// 只作为监听的持有者存在：字段本身不需要读，但一旦丢弃监听线程就退出，
    /// 所以必须挂在视图上活到窗口关闭。
    #[allow(dead_code)]
    clip_watch: Option<ClipboardWatcher>,
    /// 预览窗格状态。
    preview: PreviewState,
    /// 系统「快速访问 / 主页」列表（固定项 + 常用文件夹），由 Shell 命名空间提供。
    quick_access: Vec<NavPlace>,
    /// 用户自己固定的目录只存了路径，云存储属性要问系统（CfAPI）：按路径缓存一次。
    pinned_cloud: RefCell<HashMap<PathBuf, cabin_core::cloud::CloudTraits>>,
    onedrive_roots: Vec<PathBuf>,
    recent_files: RecentFiles,
    home_recommendations: HomeRecommendations,
    file_favorites: FileFavoriteState,
    home_nav_expanded: bool,
    /// Win11 主页三枚胶囊按钮的当前分页。
    home_filter: HomeFilter,
    /// Win11 主页文件表格的类型筛选（命令栏「筛选器」）。
    home_type_filter: HomeTypeFilter,
    /// Win10「常用文件夹」与 Win11「快速访问」共用同一份文件夹列表。
    home_quick_access_collapsed: bool,
    /// Win10 的最近文件可与上面的文件夹独立折叠。
    home_recent_collapsed: bool,
    /// 系统「此电脑」的真实子项（已知文件夹 + 驱动器），顺序与显示名都来自 Shell。
    ///
    /// 不用 `FOLDERID_*` 拼固定列表：此电脑里出现哪些文件夹、叫什么、怎么排，
    /// 每台机器都不同（Win10 有「3D 对象」，Win11 24H2 默认没有用户文件夹分组）。
    this_pc_places: Vec<ThisPcPlace>,
    can_connect_media: bool,
    /// WSL 的「Linux」节点：Shell 根位置与已安装的发行版，启动时问一次 Shell。
    ///
    /// 空表示本机没装 WSL，导航窗格整块不画这个节点（原生也是装了才有这一项）。
    wsl: WslPlaces,
    /// 「Linux」节点是否展开。子项直接来自 `wsl` 快照而不走惰性枚举：
    /// `\\wsl.localhost` 只有 Shell 的 `IShellFolder` 认，`std::fs` 读它报「找不到路径」。
    nav_wsl_expanded: bool,
    /// 导航窗格「库」节点的子项：库的显示名 + 默认保存位置。
    ///
    /// 与「此电脑」的子项不同，库不是文件系统目录能枚举出来的：名字由 Shell 本地化
    /// （中文系统是「文档」而不是 `Documents`），位置要问 `IShellLibrary`。
    library_places: Vec<LibraryPlace>,
    /// 「库」节点是否展开。首次展开时才问 Shell。
    nav_libraries_expanded: bool,
    /// 正在读取库清单的后台任务（失败后保留空列表，收起再展开可重试）。
    library_places_load: Option<ComponentTask>,
    /// 桌面命名空间的子项：打开「显示所有文件夹」时导航窗格的镜像来源。
    ///
    /// 懒加载（只有打开开关才问 Shell），失败就保持空列表，导航窗格退回固定五项。
    desktop_places: Vec<DesktopPlace>,
    /// 已经问过一次 Shell：失败不再反复重试，关掉开关再打开时才重新试。
    desktop_places_requested: bool,
    desktop_places_load: Option<ComponentTask>,
    /// 用户手动固定到快速访问的目录，存 `%LOCALAPPDATA%\Cabin\quick-access.txt`。
    pinned: PinnedFolders,
    /// 系统「发送到」的候选（用户 + 公共 SendTo 文件夹）。Win11 条目菜单打开前重读一次。
    send_to: Vec<cabin_shell_win::SendToEntry>,
    /// 「发送到」各项的图标 PNG。SendTo 多是快捷方式，图标按路径在后台取一次后缓存。
    send_to_icons: HashMap<PathBuf, Arc<[u8]>>,
    /// 已经排过队取图的 SendTo 路径（取不到也不反复重试）。
    send_to_icons_tried: HashSet<PathBuf>,
    /// 用户从 Shell 快速访问里移除的目录，存 `quick-access-hidden.txt`。
    ///
    /// Shell 的"常用文件夹"不保证接受 `unpinfromhome`，所以本地的移除记录是最终兜底：
    /// 只要这里命中，导航区就不再显示它，直到用户再次固定。
    hidden_quick_access: PinnedFolders,
    /// 导航与主页图标的 PNG 快照。键是规范化路径、命名空间或文件类型。
    nav_icons: HashMap<String, Arc<[u8]>>,
    /// 拖动经过的导航项使用导航图标键，普通悬停由每行的原生画刷处理。
    nav_drop_hover: Option<String>,
    /// 拖动悬停触发展开（原生"弹簧文件夹"）：键 + 计时器，离开该行或落到别处即取消。
    nav_spring: Option<(String, ComponentTimer)>,
    /// 此电脑页的大图标（48 DIP @ 96px 位图），键是导航键（路径小写）。
    this_pc_icons: HashMap<EntryId, Arc<[u8]>>,
    /// Shell 提供的已知 BitLocker 状态，缺失时详情 pane 省略该字段。
    this_pc_bitlocker: HashMap<PathBuf, &'static str>,
    this_pc_icon_load: Option<ComponentTask>,
    /// 详细信息窗格左侧的大图标（选中单个项时取，切换选择即作废）。
    details_icon: Option<Arc<[u8]>>,
    /// `details_icon` 对应的是哪一项；`None` 表示当前没有加载目标。
    details_icon_item: Option<EntryId>,
    /// `details_icon` 是文件缩略图（`true`）还是类型图标（`false`）。
    ///
    /// 缩略图按横幅大小铺开，类型图标保持固定边长——把 96px 图标拉满横幅只会糊。
    details_icon_thumbnail: bool,
    /// 正在取预览图的后台任务。换选择时取消，避免方向键连按把 Shell 队列塞满解码。
    details_icon_task: Option<ComponentTask>,
    /// 新建 / 改名之后要选中的名字。`reload` 会清空选择，靠它在 `Loaded` 里补回来。
    pending_select: Option<String>,
    /// 命令行 / 单实例传来的文件：目录加载完成后选中它们（打开所在目录并选中）。
    pending_reveal: Vec<PathBuf>,
    /// 命令行多目标各自的待选文件，按标签记。
    ///
    /// 一次启动只加载活动标签，前面几个标签要等切换时才加载：选区不能只留一份。
    /// 每个标签在自己的 `Loaded` 里取走自己那一份（`select_pending_listing_entries`）。
    launch_reveal: Vec<(TabId, Vec<PathBuf>)>,
    /// 切回标签时要还原的选择（按身份）。只在 `select_tab` / 关标签后设置，
    /// 任何换位置都会在 `load_location` 里清掉。
    pending_selection: Option<Vec<EntryId>>,
    /// 详细信息窗格里文件夹的总大小（只对单个选中的目录计算）。
    details_size: Option<u64>,
    /// `details_size` 属于哪一项；切换选择后旧结果直接丢弃。
    details_size_item: Option<EntryId>,
    /// 大小是否已经算完。`false` 表示后台还在算，窗格显示「正在计算…」。
    details_size_ready: bool,
    /// 上一轮大小扫描的取消令牌：换选择时先停掉，别让旧扫描继续吃盘。
    details_size_cancel: CancelToken,
    /// 「计算文件夹大小」写回列表的大小覆盖值：绝对路径 → 字节数。
    ///
    /// 只在当前目录生命周期内有效：换目录 / 刷新就清空，免得列表里的旧数字骗人。
    folder_sizes: HashMap<PathBuf, u64>,
    /// 大小覆盖值版本：合并新结果后 +1，让行数据缓存失效。
    folder_sizes_epoch: u64,
    /// 列表大小计算的轮次：换目录或重算后，迟到的结果一律丢弃。
    folder_sizes_token: u64,
    /// 列表大小计算的取消令牌：重算或换目录时停掉上一轮扫描。
    folder_sizes_cancel: CancelToken,
    /// 此电脑页的悬停键。
    this_pc_hover: Option<EntryId>,
    /// 此电脑页当前选中的格子（键）。左键按下与右键都会更新它。
    this_pc_selected: Option<EntryId>,
    /// 此电脑页的上一次单击（键 + 时间），用于双击打开。
    this_pc_last_press: Option<(EntryId, Instant)>,
    /// 此电脑页格子上一次右键的窗口坐标。
    ///
    /// 同一次右键会从格子冒泡到页面背景：背景层用坐标认出"这一下已经被格子处理过"，
    /// 否则一次右键会弹出两张菜单（格子菜单 + 页面菜单）。
    this_pc_press_at: Option<(f64, f64)>,
    /// 此电脑页的两个分组是否折叠：`[文件夹, 设备和驱动器]`。
    this_pc_collapsed: [bool; 2],
    /// 导航窗格里「此电脑」的子树是否展开（子项是已知文件夹与盘符）。
    nav_this_pc_expanded: bool,
    /// 惰性展开的导航节点（键为 `nav_key`）。
    nav_expanded: HashSet<String>,
    /// 正在枚举的分支，折叠时取消结果投递。
    nav_child_loads: HashMap<String, ComponentTask>,
    /// 已枚举过的子目录缓存（键为 `nav_key`），避免每次重绘都重新读盘。
    nav_children: HashMap<String, Vec<(String, PathBuf)>>,
    /// 当前悬停的文件行索引。
    row_hover: Option<usize>,
    item_info_tip: ItemInfoTip,
    /// 拖动经过的目录（按目标 id 记，分组视图里行号与条目下标不相等）。
    /// 只有它亮"可放下"的高亮。
    drop_hover: Option<EntryId>,
    /// 这一次按下落在改名框里面（框自己的按下回调会先于行触发）。
    ///
    /// 行上的按下会冒泡到行的事件；用它区分"点输入框"和"点行上的其他地方"：
    /// 前者不能打断编辑，后者按原生语义放弃改名。
    press_in_rename_box: bool,
    /// 最近一次落在某一行上的按下（窗口坐标）。
    ///
    /// 空白点击要"取消选择"，但同一个手势在行上按下时也会冒泡到列表背景的处理器。
    /// 按坐标区间区分在滚动后并不可靠，所以让行把自己的坐标记下来，背景处理器
    /// 只忽略"同一个手势"（坐标完全相同）的那一次。
    row_press_at: Option<(f64, f64)>,
    /// 启动时枚举的盘符（F5 刷新）。导航窗格的「此电脑」子项要用。
    drives: Vec<DriveInfo>,
    /// 上次看到的盘符位图。轮询只比这一位图，变了才走一次完整枚举。
    drive_mask: u32,
    /// 盘符轮询的定时器。每轮重新装一次（`ComponentTimer` 掉落即取消）。
    drive_timer: Option<ComponentTimer>,
    /// Shell 命名空间通知的去抖定时器（桌面镜像 / 快速访问 / 此电脑）。
    shell_notify_timer: Option<ComponentTimer>,
    /// 正在拖动的列宽手柄。`None` 表示没在拖。
    column_drag: Option<ColumnDrag>,
    /// 正在拖动排序的列头。`None` 表示没在拖。
    column_reorder: Option<ColumnReorder>,
    pane_drag: Option<PaneDrag>,
    nav_collapsed_by_drag: bool,
    side_collapsed_by_drag: Option<RightPane>,
    /// 上一次按下列宽手柄的时间，用于判定双击自动列宽。
    column_last_press: Option<(ColumnId, Instant)>,
    /// 悬停中的列头：筛选箭头只在悬停的列上出现（原生行为）。
    header_hover: Option<ColumnId>,
    /// 当前生效的列筛选；换目录 / 切标签时清掉。
    column_filters: ColumnFilters,
    /// Win10 Ribbon 当前页签（Win11 不使用）。
    ribbon_tab: RibbonTab,
    /// 上一帧是否有选中项：用来只在「空 → 非空」时自动切到「管理」，
    /// 用户手动点回主页后不会被下一次选中重新抢走。
    ribbon_had_selection: bool,
    /// 悬停中的 Ribbon 小按钮（键是按钮标签）。
    ///
    /// 小按钮是自绘 `Border`（`Button` 模板会把 22px 行里的 16px 图标裁掉），
    /// 没有 Fluent 的悬停/按下视觉，只能自己记状态。
    ribbon_hover: Option<String>,
    /// 按下中的 Ribbon 小按钮；松开或离开时清空。
    ribbon_pressed: Option<String>,
    /// 命令区是否已折叠。Win10 只收起命令组、页签条留着；Win11 只留 `⌄ / ?` 窄条。
    ///
    /// 只属于本次窗口、不落盘：原生也不跨会话记住这个状态，每次打开都是展开的。
    command_area_collapsed: bool,
    /// `F11` 全屏。全屏时隐藏标题栏（Win11 标签条 / Win10 自绘标题）与命令区，
    /// 只留地址栏、文件区与状态栏；窗口本身交给系统的全屏 presenter。
    ///
    /// 不落盘：原生退出全屏后下次启动仍是普通窗口。
    fullscreen: bool,
    /// 当前目录的变更监听。换目录时整体替换，旧监听在 `Drop` 里停线程。
    watch: Option<DirectoryWatch>,
    /// 已确认不支持目录变更通知的目录（如 WSL 的 `\\wsl.localhost\…`）。
    /// 在该目录上重读时不再重装监听，避免「安装失败 → 重载 → 再安装」的死循环。
    watch_unavailable: Option<PathBuf>,
    /// 当前目录的增量读取与后续通知。换目录或整目录刷新时随导航轮次复位。
    watch_refresh: WatchRefresh,
    /// Win10「文件」Backstage 菜单是否展开。展开时整块内容被菜单页替换。
    backstage: bool,
    /// Backstage 里悬停中的菜单项（键是菜单标签）。
    backstage_hover: Option<&'static str>,
    /// 搜索草稿、范围和结果。Win10 在提交查询后才显示搜索工具。
    search: Option<SearchState>,
    /// 后台标签不持有搜索任务，按稳定的标签身份保存输入和结果。
    tab_searches: HashMap<TabId, SuspendedSearch>,
    /// 保存搜索和最近的查询在打开菜单时直接从窗口内存取用。
    search_recent: Vec<String>,
    search_saved: Vec<SavedSearch>,
    /// 搜索框的元素引用：`Ctrl+F` 后要把焦点交给它。
    search_editor: ElementRef<TextBox>,
    /// 搜索框聚焦重试定时器（与地址栏同一套策略）。
    search_focus_timer: Option<ComponentTimer>,
    /// 输入去抖定时器。新输入直接替换它——丢弃定时器就是取消。
    search_timer: Option<ComponentTimer>,
    /// 索引状态的刷新节拍。只在后台建索引时续上，停止后自动结束。
    index_status_timer: Option<ComponentTimer>,
    /// 搜索轮次。后台批次带着它回来，旧轮次的结果一律丢弃。
    search_token: u64,
    /// 查重轮次。文件夹选择、进度批次与最终报告都带着它回来，旧轮次一律丢弃。
    dedupe_token: u64,
    /// 文件工具（哈希 / 数据流）轮次：切目标或重新加载后，迟到的结果一律丢弃。
    tools_token: u64,
    /// 一步模式枚举到的系统菜单项。空 = 回退「显示更多选项」。
    shell_entries: Vec<cabin_core::menu::ShellEntry>,
    /// 最近一次 Shell 枚举里发现的非内置项文案（第三方扩展等），供「自定义菜单」
    /// 对话框列出可隐藏项。只是展示用缓存，不落盘；隐藏清单本身在 `Settings` 里。
    discovered_shell_items: Vec<String>,
    /// 一步模式下系统项的作用对象；按 id 回放时用它重建同一份菜单。
    shell_menu_target: Option<ShellMenuTarget>,
    /// 弹出菜单时的屏幕坐标（`InvokeCommand` 的 `ptInvoke`）。
    shell_menu_position: (i32, i32),
    /// 一步模式后台枚举的轮次：每次打开新的弹层菜单递增，迟到结果按它丢弃。
    shell_menu_generation: u64,
    /// 搜索框是否持有焦点。为真时根节点不接管快捷键。
    search_focused: bool,
    /// 下一个 `OpDone` 成功后要显示的提示。
    ///
    /// 文件操作的成败在后台线程里才知道，`OpDone` 又统一把 `notice` 写成错误文案；
    /// 成功文案只能先存在这里，等结果回来再取。
    pending_notice: Option<String>,
    /// 分组后的视觉行布局。空向量表示"没有分组"，此时视觉行与条目下标一一对应。
    ///
    /// 分组方式、折叠或内容变化后重算，搜索虚拟行直接共享布局。
    group_slots: Arc<Vec<GroupSlot>>,
    group_slots_key: Option<GroupSlotsKey>,
    group_slots_epoch: u64,
    group_visible: Arc<GroupVisible>,
    /// `ShellNew` 注册的可新建类型。首次点「新建项目」时才枚举，之后直接复用。
    ///
    /// 注册表枚举要遍历整个 `HKCR`（几千个子键），放在每次点按钮时做会让菜单晚半拍；
    /// 但安装程序注册新类型后不重启也不会看到——这与 Explorer 一样（它同样缓存）。
    new_item_types: Vec<NewItemType>,
    /// 新建菜单的图标按模板下标缓存，避免再次打开时重复排队。
    new_item_icons: Option<HashMap<usize, Arc<[u8]>>>,
    /// 本窗口要恢复的位置。`None` 表示用系统默认尺寸（新窗口 / 没记录过）。
    placement: Option<WindowPlacement>,
    /// 本窗口上一次写进设置的矩形，用来判断"位置真的变了"。
    placement_snapshot: Option<WindowPlacement>,
    /// 位置落盘的去抖定时器。拖动期间只更新内存，停手 500ms 后写一次。
    placement_timer: Option<ComponentTimer>,
    /// 窗口 / 任务栏图标（内嵌 ICO 释放到 `%LOCALAPPDATA%` 后的路径）。
    window_icon: Option<String>,
    /// 本窗口在 `session_book` 里的槽位。
    session_slot: u32,
    /// 已请求打开独立窗口，等新窗口创建成功再从本窗口移除。
    detaching_tab: Option<TabId>,
    pending_tab_transfer: Option<PendingTabTransfer>,
    tab_drop_layout: Rc<RefCell<TabDropLayout>>,
    /// 会话落盘的去抖定时器。导航期间只更新内存，停手 200ms 后写一次。
    session_timer: Option<ComponentTimer>,
    /// 上次异常退出留下的其它窗口会话；第一个窗口拿到后各开一个窗口。
    pending_windows: Vec<cabin_core::session::Session>,
    /// 虚拟位置 → 已持久化的 PIDL 字节。
    ///
    /// `IPersistIDList` 要走一次 Shell 往返；会话在同一目录里可能按导航节拍重写多次，
    /// 缓存避免每次都去敲 Shell 线程（失败的 `None` 也缓存，退回原始 PIDL 字节）。
    pidl_persist: RefCell<HashMap<EntryId, Option<Vec<u8>>>>,
}

impl std::fmt::Debug for ExplorerView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExplorerView")
            .field("family", &self.theme.tokens.family)
            .field("revision", &self.revision)
            .field("loading", &self.loading)
            .finish_non_exhaustive()
    }
}

impl Drop for ExplorerView {
    fn drop(&mut self) {
        self.cancel_directory_load();
        if let Some(state) = &self.search {
            state.cancel.cancel();
        }
        if self.hwnd == 0 {
            crate::session_book::abandon(self.session_slot);
        } else {
            crate::instance_windows::unregister(self.hwnd);
            // 关窗前把当前视口 / 选区 / 锚点补记一次：纯滚动不会走导航的保存路径，
            // 否则"滚动到一半关窗口"下次会回到上一次离开时的位置。
            self.remember_departure_state();
            crate::session_book::remember(self.session_slot, self.session_snapshot());
            crate::session_book::window_closed(self.session_slot);
        }
    }
}

impl Component for ExplorerView {
    /// 初始目录。「文件 → 打开新窗口」与命令行都把目录传进来；为空时按会话恢复 / 默认位置。
    type Input = Startup;
    type Message = Msg;

    fn create(input: &Startup, context: &ComponentContext<Self>) -> Self {
        let settings = load_settings();
        // 在任何视图构造之前把语言定下来：后面的 `load_settings` 结果、导航项名称、
        // 命令标签都会读全局语言。多窗口共享同一份设置，重复设置同一个值无副作用。
        cabin_core::i18n::set_lang(resolve_ui_language(&settings));
        crate::format::set_date_only(settings.date_only);
        let theme = match Theme::load(&settings) {
            Ok(theme) => theme,
            Err(error) => {
                // 低于 Win10 1809 才会走到这里。窗口仍要能起，只是按 Win10 观感画。
                tracing::warn!(%error, "系统版本低于支持范围，回退到 Win10 profile");
                Theme::from_profile(
                    ThemeProfile {
                        build: error.build,
                        tier: cabin_ui_kit::BuildTier::Win10,
                        family: ThemeFamily::Win10,
                    },
                    &settings,
                )
            }
        };

        let mut core =
            AppCore::new(theme.family(), settings).with_name_order(Box::new(WindowsNameOrder));
        let preview_visible = core.settings.preview_pane;

        let initial_view = if core.settings.default_view.is_available(theme.family()) {
            core.settings.default_view
        } else {
            ViewMode::Details
        };
        let initial_sort = core.settings.default_sort;

        // 会话恢复：只在"主入口、没有指定目录"时做。
        // 「文件 → 打开新窗口」带来了明确目录，这时候恢复旧标签只会让人困惑；
        // 关掉「启动恢复标签」同样丢弃旧会话，并从空簿记开始。
        //
        // `/select,` 只给选中目标、不给目录，也属于"指定了位置"：不能一边恢复旧标签
        // 一边把这次要选中的文件塞进某个恢复出来的标签。
        let request = cabin_core::cli::OpenRequest {
            paths: input.paths.clone(),
            select: input.select.clone(),
        };
        let has_launch = !request.paths.is_empty() || !request.select.is_empty();
        let should_restore = !has_launch
            && input.session.is_none()
            && input.tab.is_none()
            && core.settings.restore_tabs_on_start;
        let claimed = crate::session_book::claim(should_restore);
        let session_slot = claimed.slot;
        let sessions = claimed.sessions;
        // 本窗口的位置优先级：`Startup` 带进来的（崩溃恢复的第二个及以后的窗口）>
        // 会话文件里本窗口那一份（进程第一个窗口）> `settings.txt` 的最近矩形
        // （命令行直接给了目录、会话文件被丢弃时的兜底）。
        //
        // `PLACEMENT_RESTORED` 只允许进程里的**第一个**窗口回落到 `settings.txt`：
        // 否则 Ctrl+N 出来的窗口会精确叠在同一个位置。
        let first_window = !PLACEMENT_RESTORED.swap(true, Ordering::Relaxed);
        let placement = if let Some(placement) = input.placement {
            Some(placement)
        } else if first_window {
            sessions
                .first()
                .and_then(|session| session.placement)
                .or(core.settings.window)
        } else {
            None
        }
        .filter(|placement| placement.is_valid());

        let shell = match ShellHost::spawn() {
            Ok(host) => Some(host),
            Err(error) => {
                tracing::error!(%error, "Shell 线程启动失败，虚拟位置将不可用");
                None
            }
        };

        let (restored, restored_active) = match input.session.as_ref().or_else(|| sessions.first()) {
            Some(session) => {
                // 非文件系统位置要靠 Shell 把持久化的 PIDL 还原；单条失败只影响那个标签，
                // 调用方按"语义回退位置 → 跳过"静默处理。
                // 整批恢复再给一个总预算：单个命名空间卡住有 600ms 超时，十几个标签
                // 串起来仍然可能让启动明显变慢；超过预算的标签直接按不可用处理。
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1_500);
                let mut resolve = |bytes: &[u8]| {
                    if std::time::Instant::now() >= deadline {
                        return None;
                    }
                    shell.as_ref().and_then(|host| {
                        host.restore_virtual_location(bytes.to_vec()).ok().flatten()
                    })
                };
                restored_tabs_with(
                    session,
                    core.settings.restore_tabs_on_start && core.settings.restore_searches,
                    core.settings.hide_cloud_locations,
                    &mut resolve,
                )
            }
            None => (Vec::new(), None),
        };
        // 每个恢复出来的标签对应的视图（与 `core.tabs` 的顺序一致）。
        let mut resume_views: Vec<Option<cabin_core::session::TabView>> = Vec::new();
        // 上次是被杀 / 崩溃时文件里会留下多个窗口：第一个给本窗口，其余各开一个。
        let pending_windows: Vec<cabin_core::session::Session> =
            sessions.into_iter().skip(1).collect();

        // 命令行给的文件要打开所在目录并选中；目录直接打开。先算好计划。
        //
        // 多目标规则：Win11 每个目标
        // 一个标签，各自的待选文件等该标签首次加载时恢复；Win10 没有标签条，只打开第一个
        // 目标，其余丢弃并在状态栏提示——不再"只保留最后一个选区"。
        let launch = launch_plan(&request);
        let (launch_targets, dropped_targets) = launch_tab_targets(&launch, theme.family().is_win11());
        let mut launch_reveal: Vec<(TabId, Vec<PathBuf>)> = Vec::new();
        if let Some(tab) = &input.tab {
            match tab {
                StartupTab::Location { location, title } => {
                    core.open_tab(location.clone(), title.clone());
                }
                StartupTab::Detached(tab) => {
                    apply_transferred_folder_view(&mut core.settings, tab);
                    core.attach_tab(tab.tab.clone());
                }
            }
        } else if restored.is_empty() {
            if launch_targets.is_empty() {
                let location = if !has_launch && input.session.is_none() {
                    // 「下载」被 OneDrive 重定向时，隐藏云存储后退回此电脑，而不是打开被藏的位置。
                    visible_startup_location(
                        cabin_shell_win::explorer_start_location(),
                        core.settings.hide_cloud_locations,
                    )
                } else {
                    EntryId::Home
                };
                let title = match &location {
                    EntryId::ThisPc => tr("此电脑").to_string(),
                    EntryId::Path(path) => title_for(path),
                    _ => home_title(theme.family()).to_string(),
                };
                core.open_tab(location, title);
            } else {
                for target in launch_targets {
                    let id = core.open_tab(
                        EntryId::from_path(Arc::from(target.dir.as_path())),
                        title_for(&target.dir),
                    );
                    if !target.files.is_empty() {
                        launch_reveal.push((id, target.files.clone()));
                    }
                }
            }
        } else {
            // Win10 profile 不显示标签条：只恢复当时活动的那个目录。
            // 恢复出来的标签顺序与 `resume_views` 一一对应，视图按同一个顺序取。
            let chosen = if theme.family().is_win11() {
                    restored.clone()
                } else {
                    let active = restored_active.unwrap_or(0);
                    vec![restored[active.min(restored.len() - 1)].clone()]
                };
            for restored in &chosen {
                let location = &restored.location;
                let title = match location {
                    EntryId::ThisPc => tr("此电脑").to_string(),
                    EntryId::Gallery => tr("图库").to_string(),
                    EntryId::RecycleBin => tr("回收站").to_string(),
                    EntryId::Network => tr("网络").to_string(),
                    EntryId::Path(path) => title_for(path),
                    _ => home_title(theme.family()).to_string(),
                };
                core.open_tab(location.clone(), title);
                if let (Some(search), Some(tab)) = (&restored.search, core.tabs.active_mut()) {
                    tab.record_search(search.clone());
                }
                // 视口锚点与选区按身份挂回标签；真正加载完成后由 `sync_listing_scroll`
                // 与 `pending_selection` 生效。
                if let Some(restore) = &restored.restore {
                    if let Some(tab) = core.tabs.active_mut() {
                        tab.selection = restore.selection.clone();
                        tab.view.restore_anchor = restore.anchor.clone();
                        tab.view.restore_remainder = restore.remainder;
                    }
                }
            }
            resume_views = chosen.iter().map(|tab| tab.view).collect();
            if theme.family().is_win11() {
                if let Some(index) = restored_active {
                    core.switch_tab(index);
                }
            }
        }
        // 恢复每个标签自己的视图与排序：会话里没记（旧文件 / 新标签）才用窗口默认值。
        // `Tab::new` 只会给默认值，设置在这里覆盖。
        for (index, tab) in core.tabs.tabs_mut().iter_mut().enumerate() {
            if matches!(&input.tab, Some(StartupTab::Detached(..))) {
                continue;
            }
            let saved = resume_views.get(index).copied().flatten();
            tab.view.mode = saved
                .map(|view| view.mode)
                .filter(|mode| mode.is_available(theme.family()))
                .unwrap_or(initial_view);
            tab.view.sort = match saved {
                Some(view) => SortSpec {
                    key: view.sort,
                    direction: view.direction,
                    folder_order: initial_sort.folder_order,
                },
                None => initial_sort,
            };
        }
        let start = core
            .tabs
            .active()
            .map(|tab| (tab.location.clone(), tab.title.clone()));
        let remembered = core.remembered_selection();

        // 先记下窗口的标签，原窗口可能在新窗口拿到句柄前就提交了标签转移。
        crate::session_book::remember(session_slot, session_snapshot(&core, placement));

        let icon_px = theme.tokens.icon_px(core.view_mode());
        let icon_cache = Arc::new(Mutex::new(IconCache::default()));
        // 启动时读一次系统剪贴板：用户可能在 Explorer 里已经复制了文件，
        // 这里不读，「粘贴」按钮就会错误地灰着。
        if let Some(host) = shell.clone() {
            context.spawn_background(move |_| {
                Msg::ClipboardRead(host.clipboard_get().ok().flatten())
            });
        }

        // 剪贴板监听：外部复制 / 剪切后让「粘贴」立刻可用、剪切项置灰。
        // 监听失败只让"自动同步"失效，粘贴按钮仍按启动时读到的那一次工作。
        let clip_watch = {
            let completion = context.completion();
            match ClipboardWatcher::start(move || {
                let _ = completion.clone().complete(Msg::ClipboardChanged);
            }) {
                Ok(watcher) => Some(watcher),
                Err(error) => {
                    tracing::warn!(%error, "剪贴板监听启动失败，改为只在启动时读取");
                    None
                }
            }
        };

        // 原生拖放源：`Border::can_drag(true)` 让 WinUI 自己起拖，起拖时框架回头调用
        // `DragStarting` 并把 `DataPackage` 交给我们。这里写入真正的文件项
        // （`StorageItems`），资源管理器 / 桌面才会按文件接住；取不到时由 shell 层
        // 退回纯文本（一行一个路径）。
        {
            let completion = context.completion();
            let shell = shell.clone();
            let hook: Rc<dyn Fn(DragPayload, DragStarting)> = Rc::new(move |payload, mut starting| {
                let Some(data) = starting.take_data() else {
                    let _ = starting.cancel();
                    return;
                };
                let files: Vec<cabin_shell_win::drag::DragFile> = payload
                    .items
                    .into_iter()
                    .map(|item| cabin_shell_win::drag::DragFile {
                        path: PathBuf::from(item.path.as_ref()),
                        is_dir: item.is_dir,
                    })
                    .collect();
                if let Err(error) = cabin_shell_win::drag::set_data_for_drag(
                    data,
                    &files,
                    payload.source_folder.as_deref(),
                ) {
                    let _ = starting.cancel();
                    let _ = completion
                        .clone()
                        .complete(Msg::Notice(tr_args(
                            "拖放数据写入失败：{error}",
                            &[("error", &error.to_string())],
                        )));
                    return;
                }
                if let Err(error) = starting.allow_link() {
                    tracing::debug!(%error, "无法在系统拖放中协商快捷方式");
                }
                let bitmap = files.first().and_then(|source| {
                    let anchor = EntryId::from_path(Arc::from(source.path.as_path()));
                    shell.as_ref()?.drag_preview(&anchor, files.len())
                });
                let custom = bitmap.is_some_and(|bitmap| {
                    starting.set_preview(bitmap.width, bitmap.height, &bitmap.pixels).is_ok()
                });
                if !custom {
                    let _ = starting.set_content_from_data_package();
                }
            });
            windows_reactor::drag_source::set_handler(Some(hook));
        }

        // 快速访问与「此电脑」都只信 Shell 的枚举结果：先用空表，结果到了再填。
        // 不塞静态已知文件夹当占位——那会在 Shell 失败时显示出本机并不存在的项。
        let pinned = load_pinned_folders();
        let quick_access: Vec<NavPlace> = Vec::new();
        let this_pc_places = Vec::new();
        if let Some(host) = shell.clone() {
            if !start.as_ref().is_some_and(|(location, _)| *location == EntryId::Home) {
                let quick_host = host.clone();
                context.spawn_background(move |_| {
                    Self::quick_access_loaded(&quick_host)
                });
            }
            if !start.as_ref().is_some_and(|(location, _)| matches!(location, EntryId::ThisPc)) {
                context.spawn_background(move |_| {
                    Self::this_pc_loaded(&host)
                });
            }
        }

        let viewport_rows = 30;
        let mut view = Self {
            theme,
            general_columns: core.settings.column_set.clone(),
            column_template: cabin_core::columns::ColumnTemplate::General,
            core,
            shell,
            revision: 1,
            row_epoch: 0,
            virtual_parent: None,
            virtual_address: None,
            virtual_crumbs: Vec::new(),
            gallery_root: None,
            gallery_roots: load_gallery_roots(),
            workspaces: load_workspace_book(),
            gallery_selected: None,
            gallery_cancel: CancelToken::new(),
            reveal_nav: true,
            row_cache: RefCell::new(RowCache::default()),
            assets_epoch: 0,
            loading: true,
            directory_cancel: CancelToken::new(),
            directory_load: None,
            displayed_location: None,
            recycle_columns: None,
            error: None,
            last_press: None,
            viewport_rows,
            viewport_width: 1280.0,
            viewport_height: 800.0,
            menu: None,
            palette: None,
            palette_editor: ElementRef::new(),
            palette_recent: load_palette_recent(),
            icon_cache,
            icons: LoadedIcons::default(),
            icon_load: None,
            listing_thumbnails: ListingThumbnails::new(context.sender()),
            details_metadata: DetailsMetadataState::default(),
            file_wheel: Rc::default(),
            thumb_disk: thumb_cache_dir()
                .map(|dir| DiskThumbCache::with_budget(dir, THUMB_CACHE_BUDGET, THUMB_CACHE_TARGET)),
            listing_cache: listing_cache_dir().map(cabin_fs_win::ListingCache::new),
            icon_px,
            notice: None,
            running_op: None,
            file_ops: FileOpProgressState::default(),
            native_share: None,
            share_load: None,
            picture_commands: picture_commands::PictureCommands::default(),
            media_commands: media_commands::MediaCommands::default(),
            print_command: print_command::PrintCommand::default(),
            open_with_apps: open_with::OpenWithState::default(),
            archive_actions: archive_actions::ArchiveActions::default(),
            archive_wizard: None,
            sharing_permissions: sharing_permissions::SharingPermissions::default(),
            recipient_commands: recipient_commands::RecipientCommands::default(),
            burn_disc: burn_disc::BurnDisc::default(),
            dialog: None,
            focus_area: FocusArea::default(),
            address_editing: false,
            crumb_press: None,
            address_draft: String::new(),
            address_editor: ElementRef::new(),
            address_focus_timer: None,
            address_suggestions: Vec::new(),
            address_suggestion_rows: ElementRef::new(),
            address_suggest_index: None,
            address_suggest_source: AddressSuggestionSource::Empty,
            address_suggest_token: 0,
            address_caret_timer: None,
            address_inline: None,
            address_inline_suppressed: false,
            address_inline_timer: None,
            rename: None,
            batch_rename_running: false,
            shortcut_replay_running: false,
            rename_editor: ElementRef::new(),
            compact_list: ElementRef::new(),
            details_repeater: ElementRef::new(),
            icon_section_repeaters: RefCell::new(Vec::new()),
            icon_layout: RefCell::new(None),
            rename_focus_timer: None,
            hwnd: 0,
            window_active: true,
            drag: Rc::new(DragTracker::default()),
            right_press_generation: 0,
            tab_file_hover: TabFileHover::default(),
            marquee: None,
            marquee_generation: 0,
            marquee_timer: None,
            marquee_viewport: ElementRef::new(),
            listing_scroll: listing_scroll::ListingScroll::default(),
            pidl_persist: RefCell::new(HashMap::new()),
            property_scan: properties::PropertyScan::default(),
            marquee_tracker: Rc::new(MarqueeTracker::default()),
            clip_watch,
            preview: PreviewState {
                visible: preview_visible,
                ..PreviewState::default()
            },
            quick_access,
            pinned_cloud: RefCell::new(HashMap::new()),
            onedrive_roots: Vec::new(),
            recent_files: RecentFiles::default(),
            home_recommendations: HomeRecommendations::default(),
            file_favorites: FileFavoriteState::default(),
            home_nav_expanded: true,
            home_filter: HomeFilter::Recent,
            home_type_filter: HomeTypeFilter::All,
            home_quick_access_collapsed: false,
            home_recent_collapsed: false,
            this_pc_places,
            can_connect_media: false,
            wsl: WslPlaces::default(),
            nav_wsl_expanded: false,
            library_places: Vec::new(),
            nav_libraries_expanded: false,
            library_places_load: None,
            desktop_places: Vec::new(),
            desktop_places_requested: false,
            desktop_places_load: None,
            pinned,
            send_to: Vec::new(),
            send_to_icons: HashMap::new(),
            send_to_icons_tried: HashSet::new(),
            hidden_quick_access: load_hidden_quick_access(),
            nav_icons: HashMap::new(),
            nav_drop_hover: None,
            nav_spring: None,
            this_pc_icons: HashMap::new(),
            this_pc_bitlocker: HashMap::new(),
            this_pc_icon_load: None,
            details_icon: None,
            details_icon_item: None,
            details_icon_thumbnail: false,
            details_icon_task: None,
            pending_select: None,
            pending_reveal: Vec::new(),
            launch_reveal,
            pending_selection: None,
            details_size: None,
            details_size_item: None,
            details_size_ready: false,
            details_size_cancel: CancelToken::new(),
            folder_sizes: HashMap::new(),
            folder_sizes_epoch: 0,
            folder_sizes_token: 0,
            folder_sizes_cancel: CancelToken::new(),
            this_pc_hover: None,
            this_pc_selected: None,
            this_pc_last_press: None,
            this_pc_press_at: None,
            this_pc_collapsed: [false, false],
            nav_this_pc_expanded: true,
            nav_expanded: HashSet::new(),
            nav_child_loads: HashMap::new(),
            nav_children: HashMap::new(),
            row_hover: None,
            item_info_tip: ItemInfoTip::default(),
            drop_hover: None,
            press_in_rename_box: false,
            row_press_at: None,
            drives: drives(),
            drive_mask: drive_mask(),
            drive_timer: None,
            shell_notify_timer: None,
            column_drag: None,
            column_reorder: None,
            pane_drag: None,
            nav_collapsed_by_drag: false,
            side_collapsed_by_drag: None,
            column_last_press: None,
            header_hover: None,
            column_filters: ColumnFilters::default(),
            ribbon_tab: RibbonTab::Home,
            ribbon_had_selection: false,
            ribbon_hover: None,
            ribbon_pressed: None,
            command_area_collapsed: false,
            fullscreen: false,
            watch: None,
            watch_unavailable: None,
            watch_refresh: WatchRefresh::default(),
            backstage: false,
            backstage_hover: None,
            search: None,
            tab_searches: HashMap::new(),
            search_recent: search_history::recent_searches(),
            search_saved: search_history::saved_searches(),
            search_editor: ElementRef::new(),
            search_focus_timer: None,
            search_timer: None,
            search_token: 0,
            dedupe_token: 0,
            tools_token: 0,
            shell_entries: Vec::new(),
            discovered_shell_items: Vec::new(),
            shell_menu_target: None,
            shell_menu_position: (0, 0),
            shell_menu_generation: 0,
            search_focused: false,
            pending_notice: None,
            group_slots: Arc::default(),
            group_slots_key: None,
            group_slots_epoch: 0,
            group_visible: Arc::default(),
            new_item_types: Vec::new(),
            new_item_icons: None,
            placement,
            placement_snapshot: None,
            placement_timer: None,
            window_icon: crate::icon::ensure_icon()
                .map(|path| path.to_string_lossy().into_owned()),
            session_slot,
            detaching_tab: None,
            pending_tab_transfer: None,
            tab_drop_layout: Rc::default(),
            session_timer: None,
            index_status_timer: None,
            pending_windows,
        };
        // 命令行里认不出 / 写不完整的开关，以及 Win10 丢弃的多余目标，都在状态栏说明。
        // release 没有控制台，静默吞掉等于用户永远不知道参数没生效。
        let mut startup_notice: Vec<String> = Vec::new();
        if let Some(text) = launch_issues_notice(&input.issues) {
            startup_notice.push(text);
        }
        if dropped_targets > 0 {
            startup_notice.push(tr_args(
                "当前观感没有标签页，只打开了第一个位置；另有 {count} 个未打开",
                &[("count", &dropped_targets.to_string())],
            ));
        }
        if !startup_notice.is_empty() {
            view.notice = Some(startup_notice.join("；"));
        }
        if let (Some(StartupTab::Detached(tab)), Some(id)) =
            (&input.tab, view.core.tabs.active_id())
        {
            if let Some(search) = &tab.search {
                view.tab_searches.insert(id, (*search.0).clone());
            }
        }
        if let Some((location, title)) = start {
            if !view.restore_tab_search(&location, context) {
                view.restore_browse_column_filters();
                if location == EntryId::Home {
                    view.show_home(context);
                } else if location == EntryId::Gallery {
                    view.show_gallery(context);
                } else if matches!(location, EntryId::ThisPc) {
                    view.show_this_pc(context);
                } else if let Some(path) = location.as_path() {
                    view.apply_folder_view(path, true);
                    view.start_load(path.to_path_buf(), view.revision, context);
                } else {
                    view.load_virtual(location, Some(title), false, context);
                }
                view.pending_selection = (!remembered.is_empty()).then_some(remembered);
            }
        }
        view.sync_listing_scroll();
        if !view.is_home() {
            view.refresh_recent_files(context);
            view.refresh_file_favorites(context);
        }
        // 导航图标的 Shell 往返放在窗口起来之后：首屏先出名字，图标稍后补。
        view.load_nav_icons(context);
        // WSL 的「Linux」节点：本机没装 WSL 时这张表为空，节点整块不画。
        view.load_wsl_places(context);
        // 启动时先清掉上次留下的溢出；运行中由缓存自己的预算计数负责回收
        // （只在超限那一次扫目录，不是每写一张都扫）。
        if let Some(disk) = view.thumb_disk.clone() {
            context.spawn_background(move |_| Msg::ThumbCacheTrimmed {
                deleted: disk
                    .trim(THUMB_CACHE_BUDGET, THUMB_CACHE_TARGET)
                    .deleted,
            });
        }
        // 拖放源需要宿主窗口句柄；`run_window` 在窗口创建后把消息送回。
        let _ = context.run_window(|handle| Msg::WindowHandle(handle.as_raw() as isize));
        view
    }

    fn update(&mut self, message: Msg, context: &ComponentContext<Self>) {
        let burn_device_changed = matches!(&message, Msg::DevicesChanged);
        match message {
            Msg::DetailsMetadata(message) => {
                self.update_details_metadata(message, context);
                self.sync_details_metadata(context);
                return;
            }
            Msg::ShellWatchRoots(roots) => {
                // 窗口上的注册必须在本线程；PIDL 由 Shell 线程解析后带回来。
                if self.hwnd != 0 && !roots.is_empty() {
                    let completion = context.completion();
                    cabin_shell_win::watch_shell_namespace(self.hwnd, roots, move || {
                        let _ =
                            completion.clone().complete(Msg::ShellNamespaceChanged);
                    });
                }
                return;
            }
            Msg::ShellNamespaceChanged => {
                // 后台窗口重读一遍没人看得见，重新激活时本来也会补一次；只让前台窗口付出代价。
                if self.window_active && self.shell_notify_timer.is_none() {
                    self.shell_notify_timer = Some(
                        context.set_timeout(SHELL_NOTIFY_DELAY, Msg::RefreshNamespaceRoots),
                    );
                }
                return;
            }
            Msg::RefreshNamespaceRoots => {
                self.shell_notify_timer = None;
                self.refresh_namespace_roots(context);
                return;
            }
            Msg::WindowActivationChanged { hwnd, active } => {
                if self.hwnd == hwnd {
                    let regained = active && !self.window_active;
                    self.window_active = active;
                    if !active {
                        self.right_press_generation = self.right_press_generation.wrapping_add(1);
                        self.end_marquee();
                    }
                    // 原生快速访问由 Shell 命名空间通知即时更新；Cabin 没有订阅变化，
                    // 在回到前台时补一次枚举，固定项与常用项就不必等用户按 F5。
                    if regained {
                        if !self.is_home() {
                            self.load_quick_access(context);
                            self.refresh_recent_files(context);
                            self.refresh_file_favorites(context);
                        }
                        // OneDrive 账户切换与 WSL 发行版安装写的是注册表，Shell 通知
                        // 不一定会到；回到前台时补一次。WSL 侧按注册表签名门控，
                        // 集合没变时不会唤醒 WSL 服务。
                        //
                        // 「此电脑」只在盘符真的可见时才重扫，否则每切回窗口都白枚举
                        // 一遍所有磁盘（断线的映射盘还要等超时）。
                        let mut reasons =
                            NavRootReasons::ONEDRIVE_ROOTS.union(NavRootReasons::WSL_DISTROS);
                        if wants_this_pc_on_activation(
                            self.core.settings.nav_pane,
                            self.nav_this_pc_expanded,
                            self.is_home(),
                            self.is_this_pc(),
                        ) {
                            reasons = reasons.union(NavRootReasons::THIS_PC);
                        }
                        self.refresh_nav_roots(reasons, context);
                    }
                }
                return;
            }
            m @ Msg::MarqueeTick(..) => self.update_interaction(m, context),
            Msg::FileWheel { scope, notches } => self.apply_file_wheel(scope, notches, context),
            Msg::VisibleThumbnailDemand => {
                self.load_visible_thumbnails(context);
                return;
            }
            Msg::Thumbnails { id, items } => {
                self.listing_thumbnails.finish(id, items);
                self.load_visible_thumbnails(context);
                return;
            }
            m @ (Msg::PaneResizeStart { .. } | Msg::PaneResizeMove { .. } | Msg::PaneResizeEnd { .. }
                | Msg::RestoreCollapsedPane(_)) => {
                self.update_pane_resize(m, context);
            }
            Msg::PictureCapabilitiesLoaded { generation, capabilities } => {
                self.accept_picture_capabilities(generation, capabilities);
            }
            Msg::PictureEdit { generation } => self.edit_picture(generation, context),
            Msg::PictureRotate { generation, direction } => {
                self.rotate_picture(generation, direction, context);
            }
            Msg::PictureRotated { location, result } => self.picture_rotated(location, result, context),
            Msg::PictureSlideshowAvailable(available) => self.accept_picture_slideshow_available(available),
            Msg::PlayPictureSlideshow => self.play_picture_slideshow(context),
            Msg::PictureSlideshowDone(result) => self.picture_slideshow_done(result),
            Msg::MediaCapabilitiesLoaded {
                generation,
                capabilities,
            } => self.accept_media_capabilities(generation, capabilities),
            Msg::PlayMedia { all } => self.play_media(all, context),
            Msg::EnqueueMedia => self.enqueue_media(context),
            Msg::MediaPlayDone(result) => self.media_play_done(result),
            Msg::MediaEnqueueDone(result) => self.media_enqueue_done(result),
            Msg::SelectedSharing { token, info } => self.accept_selected_sharing(token, info),
            Msg::CloudRequested { revision, action, done, error } => {
                if self.revision == revision {
                    if done > 0 {
                        self.reload(context);
                    }
                    let what = match action {
                        cabin_core::entry::CloudAction::Keep => tr("始终保留在此设备上"),
                        cabin_core::entry::CloudAction::Free => tr("释放空间"),
                    };
                    self.notice = Some(match (done, error) {
                        (0, Some(error)) => tr_args("无法更改云文件状态：{error}", &[("error", &error)]),
                        (_, Some(error)) => tr_args(
                            "已请求{what}（{done} 项），另有项目未更改：{error}",
                            &[("what", what), ("done", &done.to_string()), ("error", &error)],
                        ),
                        (done, None) => tr_args("已请求{what}（{done} 项）", &[("what", what), ("done", &done.to_string())]),
                    });
                }
            }
            Msg::QatInvoke(command) => {
                let item = self.qat_item(command);
                if item.enabled {
                    self.update(item.message, context);
                }
                return;
            }
            m @ (Msg::CrumbControlPressed(..) | Msg::CrumbFolderMenu { .. } | Msg::CrumbFoldersRead { .. }) => {
                self.update_navigation(m, context);
            }
            Msg::AcceptTabTransfer(request) => self.accept_tab_transfer(*request, context),
            Msg::TabTransferProgress => self.poll_tab_transfer(context),
            Msg::RevealLoadedListingEntry { tab, revision, target } =>
                self.finish_loaded_listing_reveal(tab, revision, target),
            m @ (Msg::MenuHover(..) | Msg::MenuSubHover(..) | Msg::MenuHoverSettled(..) | Msg::MenuPress(..) | Msg::MenuSubPress(..) | Msg::MenuPick(..) | Msg::MenuSubPick(..) | Msg::MenuClose | Msg::MenuKey(..) | Msg::ClassicItemMenuDone { .. } | Msg::NetworkMenuDone { .. } | Msg::BackgroundMenuDone { .. }) => self.update_menus(m, context),
            m @ (Msg::RowPressed { .. } | Msg::RowClickReleased { .. } | Msg::RowDragBegan | Msg::RowMiddle { .. } | Msg::RowHover { .. } | Msg::ListBackgroundPressed { .. } | Msg::MarqueeMove { .. } | Msg::MarqueeEnd | Msg::FilesDropped { .. } | Msg::RowDragStart { .. } | Msg::RowDragDone { .. } | Msg::RowDragOver { .. } | Msg::TypeAhead(..)) => self.update_interaction(m, context),
            m @ (Msg::Loaded { .. } | Msg::CachedListing { .. } | Msg::NetworkBatch { .. } | Msg::LoadedVirtual { .. } | Msg::DirChanged { .. } | Msg::DirPatched { .. } | Msg::EntryProperties { .. } | Msg::WindowHandle(..) | Msg::PollDrives | Msg::DevicesChanged | Msg::Navigate(..) | Msg::NewTab | Msg::NewWindow | Msg::TabSelected(..) | Msg::TabClose(..) | Msg::TabDuplicate(..) | Msg::ReopenClosedTab | Msg::TabCloseGroup(..) | Msg::TabReorder { .. } | Msg::DetachTab(..) | Msg::TabDetachFinished(..) | Msg::GoUp | Msg::Back | Msg::Forward | Msg::HistoryJump { .. } | Msg::OpenPaths(..) | Msg::AddressEdit | Msg::AddressBarPressed { .. } | Msg::CrumbPressed { .. } | Msg::CrumbEntry { .. } | Msg::FocusAddressEditor { .. } | Msg::AddressDraft(..) | Msg::AddressSubmit | Msg::AddressPathClassified { .. } | Msg::AddressCommandLaunched { .. } | Msg::AddressCancel | Msg::AddressResolved(..) | Msg::AddressSuggestions { .. } | Msg::NetworkSuggestions { .. } | Msg::AddressSuggestionStep(..) | Msg::AddressSuggestionAccept | Msg::AddressSuggestionChosen { .. } | Msg::AddressCaretToEnd { .. } | Msg::AddressInlineSelect { .. } | Msg::OpenNamespace(..) | Msg::OpenLocation(..) | Msg::OpenFileLocation | Msg::ThisPc) => self.update_navigation(m, context),
            Msg::CycleFocus { backwards } => self.cycle_focus(backwards, context),
            Msg::NavToggleHome => self.home_nav_expanded = !self.home_nav_expanded,
            Msg::OpenLocationInBackgroundTab { location, title } => {
                self.open_background_tab_at(location, title);
            }
            m @ (Msg::OpenShortcutTarget | Msg::ShortcutTargetResolved { .. }) => {
                self.update_navigation(m, context);
            }
            Msg::SystemRecentFilesLoaded { generation, result } => {
                self.accept_recent_files(generation, result, context);
            }
            Msg::FileFavoritesLoaded { generation, result } => {
                self.accept_file_favorites(generation, result, context);
            }
            Msg::HomeRecommendationsRead { generation, result } => {
                self.accept_home_recommendations(generation, result, context);
            }
            Msg::OpenHomeRecommendation(id) => self.open_home_recommendation(id, context),
            Msg::HomeFilterChanged(filter) => self.home_filter = filter,
            Msg::HomeTypeFilterChanged(filter) => {
                self.home_type_filter = filter;
                self.bump_rows();
            }
            Msg::HomeQuickAccessToggle => {
                self.home_quick_access_collapsed = !self.home_quick_access_collapsed;
            }
            Msg::HomeRecentToggle => {
                self.home_recent_collapsed = !self.home_recent_collapsed;
            }
            Msg::FileFavoriteChanged(result) => self.accept_file_favorite_change(result, context),
            Msg::FileFavoriteMenuDone => self.complete_file_favorite_menu(context),
            Msg::PrintCapability { generation, enabled } => self.accept_print_capability(generation, enabled),
            Msg::OpenWithApps { target, apps } => self.accept_open_with_apps(target, apps),
            Msg::OpenWithMenu => self.open_with_menu(context),
            Msg::DesktopPlacesLoaded(places) => self.accept_desktop_places(places, context),
            Msg::OpenWithAppDone { id, handler, result } => {
                self.finish_open_with_app(id, handler, result, context);
            }
            Msg::PrintSelected(generation) => self.print_selected(generation, context),
            Msg::PrintFinished(result) => self.print_finished(result),
            m @ (Msg::PreviewMedia { .. } | Msg::PreviewMediaFailed { .. }
                | Msg::PreviewShellBounds { .. } | Msg::PreviewShellLoaded { .. }
                | Msg::PreviewShellFocus { .. } | Msg::PreviewPdfPage { .. }
                | Msg::PreviewPdfLoaded { .. }) => self.update_preview(m, context),
            Msg::SharingPermissionsLoaded { generation, capabilities } => {
                self.accept_sharing_permissions(generation, capabilities);
            }
            Msg::SharingPermissionSelected { generation, command } => {
                self.select_sharing_permission(generation, command, context);
            }
            Msg::SharingPermissionDone { generation, command, result } => {
                self.finish_sharing_permission(generation, command, result);
            }
            Msg::RecipientProvider { generation, availability } => self.accept_recipient_provider(generation, availability),
            Msg::ComposeRecipient(recipient) => self.compose_recipient(recipient, context),
            Msg::RecipientFinished { recipient, result } => self.recipient_finished(recipient, result),
            Msg::BurnDiscCapability { generation, enabled } => self.accept_burn_disc(generation, enabled),
            Msg::BurnSelected(generation) => self.burn_selected(generation, context),
            Msg::BurnDiscFinished { generation, result } => self.burn_disc_finished(generation, result),
            m @ Msg::FileFavoriteContext(..) => self.update_menus(m, context),
            Msg::TabFileHoverChanged(revision) => self.update_tab_file_hover(revision, context),
            Msg::LookupItemInfoTip(revision) => self.lookup_item_info_tip(revision, context),
            Msg::ItemInfoTipReady { revision, text } => self.finish_item_info_tip(revision, text),
            Msg::ActivateHoveredTab(revision) => self.activate_hovered_tab(revision, context),
            m @ (Msg::SearchDraft { .. } | Msg::SearchRun(..) | Msg::SearchSubmit | Msg::SearchCancel
                | Msg::SearchBatch { .. } | Msg::SearchDone { .. } | Msg::SearchFocus(..)
                | Msg::FocusSearchEditor { .. } | Msg::SearchScopeMenu | Msg::SearchRefine(..)
                | Msg::SearchSetScope(..) | Msg::SearchShowFolders | Msg::SearchToggleContents | Msg::SearchRelevance
                | Msg::SearchIn(..) | Msg::SearchPickFolder | Msg::SearchFolderPicked { .. }
                | Msg::SearchSetFilter(..) | Msg::SearchUseRecent(..) | Msg::SearchUseSaved(..)
                | Msg::SearchSave | Msg::SearchSaved(..) | Msg::IndexRebuild(..)
                | Msg::IndexRebuildCancel | Msg::IndexStatusTick) => self.update_search(m, context),
            m @ (Msg::FindDuplicates | Msg::DedupeFolderPicked { .. } | Msg::DedupeProgress { .. }
                | Msg::DedupeDone { .. } | Msg::DedupeCancel | Msg::DedupeReveal(..)
                | Msg::DedupeSelect { .. } | Msg::DedupeShowMoreGroups
                | Msg::DedupeToggleGroup(..)) => {
                self.update_dedupe(m, context);
            }
            m @ (Msg::CompressArchive(..) | Msg::CompressArchiveOptions | Msg::ArchiveFormatChanged(..)
                | Msg::ArchiveLevelChanged(..)) => self.update_file_ops(m, context),
            Msg::ExtractArchive => self.extract_archive(),
            Msg::ExtractArchiveToFolder => self.extract_archives_to_folders(context),
            m @ (Msg::ArchiveExtractDone { .. } | Msg::ArchiveProgress(..)) => {
                self.update_file_ops(m, context);
            }
            Msg::ArchiveExtractCapability { generation, enabled } => self.accept_archive_extract(generation, enabled),
            m @ Msg::VirtualPasteDone { .. } => self.update_file_ops(m, context),
            Msg::ArchiveFolderResolved { generation, item, title, folder } => {
                self.accept_archive_folder(generation, item, title, folder, context);
            }
            Msg::ArchiveWizardDone { source, result } => self.finish_archive_wizard(source, result),
            m @ (Msg::ShortcutCreated { .. } | Msg::ShortcutDropDone(..) | Msg::ShortcutReplayDone { .. }) => {
                self.update_file_ops(m, context);
            }
            m @ (Msg::RenameDraft(..) | Msg::RenameSubmit | Msg::RenameCancel | Msg::RenameBoxPressed | Msg::FocusRenameEditor { .. } | Msg::RenameBatchDone { .. } | Msg::BatchRename | Msg::BatchEdit(..) | Msg::BatchDone { .. } | Msg::Undo | Msg::Redo | Msg::TransferTo(..) | Msg::TransferTarget { .. } | Msg::EditSelected | Msg::Refresh | Msg::Clip(..) | Msg::Paste | Msg::TransferChecked { .. } | Msg::Delete | Msg::NewFolder | Msg::CreateFolderWithSelection | Msg::Rename | Msg::DialogDraft(..) | Msg::DialogClosed(..) | Msg::ClipboardWritten { .. } | Msg::ClipboardRead(..) | Msg::ClipboardChanged | Msg::ClipboardUpdated(..) | Msg::CopyPath | Msg::PasteShortcut | Msg::NewItemMenu | Msg::RestoreFromRecycle { .. } | Msg::RecycleRestored(..) | Msg::EmptyRecycleBin | Msg::SetWallpaper | Msg::RunAsAdmin | Msg::TroubleshootCompatibility | Msg::TroubleshootDone(..) | Msg::SystemTask(..) | Msg::OpDone { .. } | Msg::CancelOp | Msg::ArchiveDone { .. } | Msg::UndoFailed { .. } | Msg::MapDrive | Msg::MapDriveEdit(..) | Msg::MapDriveBrowse | Msg::MapDriveBrowsed { .. } | Msg::MapDriveDone { .. } | Msg::DisconnectDone { .. } | Msg::Compress | Msg::OpenWith | Msg::OpenWithDone(..) | Msg::OpenPath(..) | Msg::FileOpened { .. } | Msg::FileOpProgress { .. } | Msg::FileOpItemDone { .. } | Msg::FileOpFinished { .. }) => self.update_file_ops(m, context),
            m @ (Msg::RightGesture { .. } | Msg::RightDropChosen { .. } | Msg::RowContext { .. } | Msg::GridContext { .. } | Msg::RibbonContext(..) | Msg::QatContext(..) | Msg::QatMenu | Msg::ViewMenu | Msg::CommandMoreMenu | Msg::DeleteMenu | Msg::RenameMenu | Msg::OrganizeMoreMenu | Msg::NavOptionsMenu | Msg::HomeTypeFilterMenu | Msg::BarMenu(..) | Msg::NewItemIcons(..) | Msg::SendToIcons(..) | Msg::ShellMenuPrepared { .. } | Msg::ShellMenuDiscovered(..) | Msg::NavContext(..) | Msg::NavProperties(..) | Msg::NavRecentContext(..) | Msg::NavThisPcContext | Msg::NavNetworkContext { .. } | Msg::NavNetworkMenuDone(..) | Msg::QuickAccessUnpinned(..) | Msg::NavMenuActionDone(..) | Msg::NavItemMenuDone { .. } | Msg::ColumnContext { .. } | Msg::ColumnEdit(..) | Msg::SortMenu | Msg::GroupMenu | Msg::ColumnChooser | Msg::RecentMenu | Msg::AddressHistory | Msg::HistoryMenu { .. } | Msg::TransferMenu(..)) => self.update_menus(m, context),
            m @ (Msg::OpenHashes | Msg::HashesDone { .. } | Msg::OpenDataStreams
                | Msg::DataStreamsLoaded { .. } | Msg::DataStreamAdd | Msg::DataStreamDelete(..)
                | Msg::RunAsAnotherUser | Msg::InstallFont | Msg::InstallCertificate
                | Msg::InstallDriver | Msg::SetLockScreen | Msg::SetSlideshow
                | Msg::TerminalAsAdmin | Msg::FlattenFolder | Msg::FlattenDone(..)
                | Msg::CalculateFolderSize | Msg::FolderSizesDone { .. } | Msg::FormatDrive
                | Msg::FormatDriveDone(..) | Msg::OpenInVSCode | Msg::PinToStart
                | Msg::UnpinFromStart | Msg::SetFolderOrder(..)) => self.update_tools(m, context),
            m @ (Msg::PaletteOpen | Msg::PaletteClose | Msg::PaletteDraft(..) | Msg::PaletteKey { .. }
                | Msg::PaletteHover(..) | Msg::PalettePick(..) | Msg::FocusPaletteEditor { .. }) => {
                self.update_palette(m, context)
            }
            m @ (Msg::IconsReloaded { .. } | Msg::ThumbCacheTrimmed { .. } | Msg::PreviewToggle | Msg::PreviewText { .. } | Msg::PreviewImage { .. } | Msg::Properties | Msg::NamespacePropertiesDone { .. } | Msg::PropertiesLoaded { .. } | Msg::DetailsIcon { .. } | Msg::DetailsSize { .. } | Msg::ShareRequested | Msg::SharePrepared { .. }) => self.update_preview(m, context),
            m @ (Msg::QuickAccess(..) | Msg::OneDriveRoots(..) | Msg::GalleryLoaded { .. } | Msg::GallerySelect(..)
                | Msg::GalleryManage | Msg::GalleryManageAdd | Msg::GalleryManageRemove(..)
                | Msg::GalleryFoldersPicked { .. } | Msg::ThisPcLoaded { .. } | Msg::NavIcons(..) | Msg::NavDragOver { .. } | Msg::NavSpring(..) | Msg::NavToggleThisPc | Msg::NavToggle(..) | Msg::NavChildren { .. } | Msg::PinDropped(..) | Msg::ThisPcIcons { .. } | Msg::ThisPcHover { .. } | Msg::ThisPcPress { .. } | Msg::ThisPcContext { .. } | Msg::ThisPcKeyboardFocus(..) | Msg::ThisPcKeyboardOpen(..) | Msg::ThisPcKeyboardContext(..) | Msg::ThisPcKeyboardClear | Msg::ThisPcClassicDone { .. } | Msg::ThisPcMenuDone { .. } | Msg::ThisPcBackgroundPressed { .. } | Msg::ThisPcBackgroundMenuDone { .. } | Msg::ThisPcToggle { .. } | Msg::TogglePin | Msg::ToggleNavPane | Msg::ToggleDetailsPane | Msg::WslPlacesLoaded(..) | Msg::NavToggleWsl | Msg::LibraryPlacesLoaded(..) | Msg::NavToggleLibraries | Msg::NavToggleNetwork) => self.update_panes(m, context),
            m @ (Msg::PersistPlacement | Msg::FlushSession | Msg::SystemScheme(..) | Msg::SystemThemeChanged | Msg::OpenSettings | Msg::OpenFolderOptions | Msg::SettingsSet(..) | Msg::ThumbCacheCleared { .. } | Msg::OpenHelp | Msg::Backstage(..) | Msg::BackstageHover { .. } | Msg::BackstageCommand(..) | Msg::BackstageResult(..) | Msg::Shortcuts) => self.update_settings(m, context),
            m @ (Msg::OpenWorkspaces | Msg::OpenActivity | Msg::WorkspaceDraft(..) | Msg::WorkspaceSave | Msg::WorkspaceRestore(..) | Msg::WorkspaceDelete(..) | Msg::ActivityClear) => self.update_workspaces(m, context),
            m @ (Msg::Key { .. } | Msg::Resized(..) | Msg::SortBy(..) | Msg::SelectAll | Msg::ToggleAll | Msg::SelectNone | Msg::InvertSelection | Msg::ToggleView(..) | Msg::SetView(..) | Msg::ColumnResizeStart { .. } | Msg::ColumnResizeMove { .. } | Msg::ColumnResizeEnd | Msg::ColumnPress { .. } | Msg::ColumnDragMove { .. } | Msg::ColumnDragEnd | Msg::ColumnDragCancel | Msg::Noop | Msg::HeaderHover { .. } | Msg::ColumnFilter(..) | Msg::RibbonTab(..) | Msg::RibbonHover { .. } | Msg::RibbonPressed(..) | Msg::CommandAreaCollapsed(..) | Msg::OpenSelected | Msg::GridPressed { .. } | Msg::GridMiddle { .. } | Msg::GridHover { .. } | Msg::AutoFitColumns | Msg::HideSelected | Msg::Notice(..)) => self.update_layout(m, context),
        }
        if self.pane_drag.is_some_and(|drag| !self.pane_divider_visible(drag.divider)) {
            self.pane_drag = None;
        }
        if self.core.settings.nav_pane {
            self.nav_collapsed_by_drag = false;
        }
        if self.preview.visible || self.core.settings.details_pane {
            self.side_collapsed_by_drag = None;
        }
        // 选择、内容、窗格开关都可能在上面任何一个分支里变；统一在这里对齐预览，
        // 避免在每个消息分支里各写一次（漏一处就会出现"选了新文件、预览还是旧的"）。
        self.sync_preview(context);
        self.sync_details_metadata(context);
        self.sync_archive_actions(context);
        self.sync_picture_commands(context);
        self.sync_media_commands(context);
        self.sync_print_command(context);
        self.sync_open_with_apps(context);
        self.sync_desktop_places(context);
        self.sync_selected_sharing(context);
        self.sync_sharing_permissions(context);
        self.sync_recipient_commands(context);
        self.sync_burn_disc(burn_device_changed, context);
        self.sync_listing_scroll();
        // 选中项变化决定 Win10「管理」页签是否出现：在消息处理之后统一收口，
        // 不用在点击 / 键盘 / 全选 / 恢复快照等每一条路径上各写一次。
        self.sync_manage_ribbon();
        // 页签切换 / 选中项变化会改变 Ribbon 内容宽，窄窗口下决定是否给横向滚动条
        // 留出底部槽位（命令区高度随之变化）：一屏行数必须在同一轮更新里对齐。
        self.recompute_viewport_rows();
    }

    fn view(&self, _input: &Startup, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        context.window_title(self.window_title());
        // 窗口级主题：让 WinUI 自带控件（TextBox / TabView / ContentDialog / 标题按钮 /
        // 滚动条）跟着我们的亮暗走。0.108 没有 `Application.Resources`，
        // `RequestedTheme` 是唯一能让"非自绘控件"也变深的入口。
        //
        // 「跟随系统」与高对比度都交给 `System`：前者让系统亮暗变化能通过 `on_color_scheme`
        // 传回来，后者让 XAML 用对比度主题里的系统色。
        let window_theme = if tokens.high_contrast
            || self.core.settings.theme == ThemeChoice::FollowSystem
        {
            WindowTheme::System
        } else if tokens.scheme.is_dark() {
            WindowTheme::Dark
        } else {
            WindowTheme::Light
        };
        // 窗口首次显示前就套用上次的矩形：用 Reactor 的 `initial_placement`（它在窗口
        // 可见之前完成恢复），而不是等句柄回来后 `SetWindowPlacement`——后者会先闪一下
        // 默认尺寸。之后的渲染再改这个值也不会重新移动窗口（框架只读初始声明）。
        let window_backdrop = backdrop(self.theme.profile, &tokens);
        let mut visuals = WindowVisuals::new()
            .client_size(1280.0, 800.0)
            .theme(window_theme)
            .fullscreen(self.fullscreen)
            .backdrop(window_backdrop);
        if let Some(saved) = self.placement {
            visuals = visuals.initial_placement(windows_reactor::WindowPlacement {
                x: saved.x,
                y: saved.y,
                width: saved.width,
                height: saved.height,
                maximized: saved.maximized,
            });
        }
        // 窗口图标同时作用于标题栏与任务栏；`AppWindow.SetIcon` 只接受文件路径，
        // 路径由 `icon::ensure_icon` 在首次启动时释放出来。
        if let Some(icon) = &self.window_icon {
            visuals = visuals.icon(icon.clone());
        }
        context.window_visuals(visuals);
        context.on_window_size(context.callback(Msg::Resized));
        // 系统亮暗变化（用户改了「应用模式」）。`set_theme` 也会触发这个回调，
        // 由 `on_system_scheme` 里的"非跟随模式直接返回"过滤掉。
        context.on_color_scheme(context.callback(|scheme: ColorScheme| {
            Msg::SystemScheme(scheme == ColorScheme::Dark)
        }));

        // 为什么套一层 `Border`：窗口内容被以"无限高"测量，`STAR` 行会退化成内容高，
        // 状态栏直接被顶出可视区（迁移后第一次跑起来就是这个症状）。`Border` 会把自身
        // 尺寸当作可用空间传给子元素，`STAR` 才有确定的分配基准。
        //
        // Win10 的地址栏在功能区和可选的快速访问工具栏下方，Win11 的地址栏在命令栏上方。
        //
        // 全屏（`F11`）时标题栏与命令区都不进可视树：原生全屏只剩地址栏、文件区与
        // 状态栏，点击标签或命令栏也没有意义。标题栏的移除由 Reactor 代为撤销
        // `ExtendsContentIntoTitleBar`，退出全屏时再重新注册。
        let body: View = if self.fullscreen {
            Border::new()
                .content(
                    Grid::new()
                        .rows([
                            GridLength::Pixel(tokens.toolbar_height),
                            GridLength::STAR,
                            GridLength::Pixel(tokens.status_bar_height),
                        ])
                        .children((
                            self.address_bar(context, 0),
                            self.body(context, 1),
                            self.status_bar(context, 2),
                        )),
                )
                .into()
        } else if self.theme.tokens.command_area == CommandArea::Ribbon {
            let qat_height = self.qat_row_height();
            let mut children = vec![
                self.command_area(context, 0),
                self.address_bar(context, 2),
                self.body(context, 3),
                self.status_bar(context, 4),
            ];
            if qat_height > 0.0 {
                children.push(self.qat_below_ribbon(context, 1));
            }
            Border::new()
                .content(
                    Grid::new()
                        .rows([
                            GridLength::Auto,
                            GridLength::Pixel(qat_height),
                            GridLength::Pixel(tokens.toolbar_height),
                            GridLength::STAR,
                            GridLength::Pixel(tokens.status_bar_height),
                        ])
                        .children(children),
                )
                .into()
        } else {
            Border::new()
                .content(
                    Grid::new()
                        .rows([
                            GridLength::Pixel(tokens.toolbar_height),
                            GridLength::Pixel(self.command_area_height()),
                            GridLength::STAR,
                            GridLength::Pixel(tokens.status_bar_height),
                        ])
                        .children((
                            self.address_bar(context, 0),
                            self.command_area(context, 1),
                            self.body(context, 2),
                            self.status_bar(context, 3),
                        )),
                )
                .into()
        };

        // Backstage 展开时整块替换客户区，与原生「文件」页的行为一致（仅 Win10）。
        let content: View = if self.backstage {
            self.backstage_view(context)
        } else {
            body
        };
        // 两套 profile 都把内容扩展到标题栏：Win10 放设置及可选的快速访问工具栏，Win11 放标签条。
        // 全屏时不放标题栏那一行，内容直接从客户区顶端开始。
        let page: View = if self.fullscreen {
            content
        } else {
            Grid::new()
                .rows([GridLength::Auto, GridLength::STAR])
                .children((
                    self.title_bar(context),
                    Border::new().grid_row(1).content(content),
                ))
                .into()
        };
        // 键盘挂在根节点上：`PreviewKeyDown` 是隧道式的，会先经过根节点
        // 再到焦点元素，所以点过命令栏 / Ribbon 按钮后 F2、F5 仍然作用在列表上。
        // 地址栏和搜索框仍可切换标签，文本编辑命令留给输入框。
        let dialog_open = self.dialog.is_some();
        let tab_switch_allowed = !dialog_open && self.rename.is_none();
        let search_refresh_allowed = tab_switch_allowed && self.search_focused && self.core.is_searching();
        let palette_open = self.palette.is_some();
        let editing = self.address_editing
            || self.search_focused
            || dialog_open
            || palette_open
            || self.rename.is_some();
        let file_metadata_focused = Rc::clone(&self.details_metadata.input_focused);
        let backstage = self.backstage;
        let menu_open = self.menu.is_some();
        let tabs_visible = self.tabs_visible();
        let nav_visible = self.core.settings.nav_pane;
        let showing_home = self.is_home() && !self.core.is_searching();
        let showing_this_pc = self.is_this_pc() && !self.core.is_searching();
        // 有耗时操作在跑时，Esc 是"取消它"——这条要压过快捷键表的判断，
        // 因为 Esc 本身不在 `window_shortcut` 里，不专门接管就会被框架吞掉。
        let op_running = self.running_op.is_some() || self.file_ops.running();
        let keys = context.sender();
        let page_rows = self.viewport_rows;
        let focused_region = Rc::clone(&self.focus_area.current);
        let tabs_focused = Rc::clone(&self.focus_area.tabs_focused);
        let on_root_key = RoutedCallback::new(move |info: KeyEventInfo| {
            let editing = editing || file_metadata_focused.get();
            // 面板是模态浮层：导航键归它，普通字符继续交给输入框。
            // Alt 组合不拦，否则面板开着就关不掉窗口（与菜单同一套取舍）。
            if palette_open {
                if info.modifiers.contains(InputModifiers::ALT) {
                    return false;
                }
                if matches!(
                    info.key,
                    VirtualKey::ESCAPE
                        | VirtualKey::UP
                        | VirtualKey::DOWN
                        | VirtualKey::ENTER
                        | VirtualKey::TAB
                ) {
                    let _ = keys.send(Msg::PaletteKey {
                        key: info.key,
                        backwards: info.modifiers.contains(InputModifiers::SHIFT),
                    });
                    return true;
                }
                return false;
            }
            // 弹层菜单开着时键盘归它：上下选、左右进出子菜单、Enter、Esc。
            // Alt 组合（Alt+F4 之类）不拦，否则菜单开着就关不掉窗口。
            if menu_open {
                if info.modifiers.contains(InputModifiers::ALT) {
                    return false;
                }
                let _ = keys.send(Msg::MenuKey(info.key));
                return true;
            }
            // Backstage 是模态菜单页：只认 Esc，其余快捷键不作用到背后的列表。
            if backstage {
                if info.key == VirtualKey::ESCAPE {
                    let _ = keys.send(Msg::Backstage(false));
                    return true;
                }
                return false;
            }
            if let Some(backwards) = focus_cycle_direction(info.key, info.modifiers) {
                // 地址、搜索和行内编辑都可用 F6 离开，模态对话框仍持有焦点。
                return !dialog_open
                    && (info.status.was_down || keys.send(Msg::CycleFocus { backwards }));
            }
            // 有操作在跑时 Esc 先取消它；但输入框 / 对话框 / 改名仍在编辑时让位——
            // 那里的 Esc 是"放弃这次输入"，不该顺手把压缩停掉。
            if op_running && !editing && info.key == VirtualKey::ESCAPE {
                let _ = keys.send(Msg::CancelOp);
                return true;
            }
            let focused_region = focused_region.get();
            if tabs_focused.get() && matches!(info.key, VK_APPS | VK_F10) {
                // 标签头自己的 ContextFlyout 由 WinUI 响应，文件区不代为弹出菜单。
                return false;
            }
            if showing_this_pc
                && focused_region == Some(FocusRegion::Files)
                && matches!(info.key, VK_APPS | VK_F10)
            {
                // 此电脑页在格子或页面背景上选择正确的菜单。修饰键由它自己的回调核对。
                return false;
            }
            if ((nav_visible && focused_region == Some(FocusRegion::Navigation))
                || (showing_home && focused_region == Some(FocusRegion::Files)))
                && file_pane_action_shortcut(info.key, info.modifiers)
            {
                // 导航项和主页卡片各自处理按键，焦点不能落回上一目录的选中项。
                return false;
            }
            let switch_tab = tabs_visible && tab_switch_allowed
                && tab_switch_shortcut(info.key, info.modifiers).is_some();
            let refresh_search = search_refresh_allowed && info.key == VK_F5;
            // `Ctrl+Shift+P` 是窗口级命令：地址栏 / 搜索框里打字时也要能唤起，
            // 但模态对话框除外（对话框自己持有焦点）。
            let open_palette = !dialog_open
                && info.key == VirtualKey::P
                && info.modifiers.contains(InputModifiers::CONTROL)
                && info.modifiers.contains(InputModifiers::SHIFT);
            if open_palette {
                let _ = keys.send(Msg::PaletteOpen);
                return true;
            }
            // `F11` 是窗口级命令：地址栏 / 搜索框里打字时也要生效，模态对话框除外。
            let toggle_fullscreen = info.key == VK_F11 && !dialog_open;
            if !switch_tab
                && !refresh_search
                && !toggle_fullscreen
                && (editing || !window_shortcut(info.key, info.modifiers))
            {
                return false;
            }
            let _ = keys.send(Msg::Key {
                key: info.key,
                modifiers: info.modifiers,
                page_rows,
            });
            true
        });
        // 仅当浅色外观确实使用 Mica 时露出背板；其它情况用调色板填实窗口。
        let root_background = if window_backdrop == WindowBackdrop::Mica
            && !tokens.scheme.is_dark()
            && !tokens.high_contrast
        {
            color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0))
        } else {
            color(tokens.palette.window)
        };
        // 弹层菜单要盖住标题栏、命令栏、列表与状态栏，所以挂在整页之上，而不是嵌在列表里。
        // 地址栏补全下拉在菜单**下面**：菜单是模态的，打开时不该被候选列表挡住。
        let suggestions = self.address_suggestions(context);
        // 进度卡片在菜单下面：弹层菜单是模态的，打开时不该被卡片挡住。
        let progress = self.progress_overlay(context);
        let overlay = self.menu_overlay(context);
        // 命令面板在最上层：它是模态浮层，菜单开着时也会先被它接管键盘（打开时菜单已收起）。
        let palette = self.palette_overlay(context);
        let layered = Grid::new().children((page, suggestions, progress, overlay, palette));
        // 冷启动不把键盘焦点交给任何控件（原生资源管理器同样如此）。Reactor 在窗口激活时
        // 会走 `NativeWindowState::initialize_focus`：没人拿焦点就 `FindFirstFocusableElement`
        // 补一个——视觉树里第一个可聚焦的元素是地址栏右侧那个常驻可编辑的搜索 `TextBox`，
        // 于是程序一启动光标就在搜索框里，`Msg::SearchFocus(true)` 还会把地址栏描边切成强调色。
        // 根 `Border` 自己声明成 tab stop，赶在框架兜底之前占住焦点；它没有控件模板，
        // 不开 `use_system_focus_visuals` 就不画焦点框，`Ctrl+F` / 点击搜索框仍照常聚焦。
        let root = Border::new()
            .background(root_background)
            .is_tab_stop(true)
            .on_preview_key_down(on_root_key)
            .content(layered);

        // 对话框挂在根节点上（`ContentDialogExt`）。没有对话框时什么都不挂，
        // 0.108 会把已移除的弹窗对象回收掉。
        match self.dialog_view(context) {
            Some(dialog) => root.content_dialog(dialog),
            None => root.into(),
        }
    }
}

/// 设置里的语言选择 → 实际语言。
///
/// 「跟随系统」要问 Windows。单测里固定按中文解析：大量断言与几何基线都是中文文案，
/// 结果不该取决于跑测试的那台机器装的是哪种界面语言；显式选了 English 的用例
/// （验证翻译本身）仍然生效。
pub(crate) fn resolve_ui_language(settings: &Settings) -> Lang {
    #[cfg(test)]
    {
        match settings.language {
            Language::English => Lang::English,
            Language::Chinese | Language::FollowSystem => Lang::Chinese,
        }
    }
    #[cfg(not(test))]
    {
        settings.language.resolve(cabin_ui_kit::system_language())
    }
}

fn home_title(family: ThemeFamily) -> &'static str {
    if family.is_win11() { tr("主页") } else { tr("快速访问") }
}

impl ExplorerView {
    // —— 预览窗格 ——



}

#[cfg(test)]
mod tests;

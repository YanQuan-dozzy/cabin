//! 组件消息与命令枚举：`update` 的输入契约。
//!
//! 从 `explorer::mod` 机械切出，行为不变。
use super::*;
use cabin_core::extract_batch::ExtractBatchOutcome;
use cabin_core::tab::TabCloseScope;

/// Win11 主页下方的三枚胶囊按钮。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeFilter {
    Recent,
    Favorites,
    Shared,
}

/// 导航根刷新原因位。
///
/// 一次刷新可以同时命中多项，只有被点名的根才付出代价：Shell 枚举（快速访问 /
/// 此电脑 / 桌面镜像）和注册表读取（OneDrive 账户、WSL 发行版签名）都不是免费的。
/// `WslDistros` 的枚举在 `cabin_shell_win::wsl` 里按注册表签名门控，集合没变时
/// 不会唤醒 WSL 服务，所以可以安全地放进「全部」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavRootReasons(u8);

impl NavRootReasons {
    /// 快速访问（固定项 + 常用文件夹）。
    pub const QUICK_ACCESS: Self = Self(1 << 0);
    /// 「此电脑」子项（盘符与已知文件夹）。
    pub const THIS_PC: Self = Self(1 << 1);
    /// 「显示所有文件夹」的桌面命名空间镜像。
    pub const DESKTOP_PLACES: Self = Self(1 << 2);
    /// OneDrive 同步根。注册表才是活数据，环境变量只是启动时的快照。
    pub const ONEDRIVE_ROOTS: Self = Self(1 << 3);
    /// WSL 发行版（`\\wsl.localhost` 的 Shell 枚举）。
    pub const WSL_DISTROS: Self = Self(1 << 4);
    /// 全部导航根，与 `refresh_namespace_roots` 等价。
    pub const ALL: Self = Self(0b1_1111);

    /// 是否点名了 `other` 里的每一项。
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// 合并两个原因位。
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

#[derive(Debug)]
pub enum SearchFinish {
    /// 全盘搜索找不到可用的盘符时为 `None`。
    Walk(Option<SearchStats>),
    /// 正文搜索：`Ok(None)` 表示没有需要报告的收尾信息，`Ok(Some(_))` 是索引覆盖范围
    /// 或本地回退扫描的收尾信息。
    Contents(Result<Option<ContentScanReport>, PortError>),
}

/// 本地正文回退扫描的收尾信息。
///
/// 为什么必须传到 UI：扫描受 `cabin_fs_win::LocalScanBudget`（文件数 / 字节 / 时长）
/// 限制，被预算截断时"没找到"不等于"确实没有"，只报结果数会让用户误判。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentScanReport {
    /// 实际读过内容的文件数。
    pub scanned: usize,
    /// 预算耗尽：只扫了前一段。
    pub truncated: bool,
    /// 系统索引用不了（服务停用 / 索引损坏 / 查询失败）：这一轮的结果全来自本地扫描。
    ///
    /// 只记日志的话，用户只会觉得「内容搜索变慢了」，所以要把原因带到状态栏。
    pub index_unavailable: bool,
    /// 这一轮结果来自系统索引，只覆盖索引已收录的位置。
    ///
    /// 索引有命中就不做本地回退（回退条件不变），但用户需要知道没收录的目录
    /// 这一轮根本没查过，不能把「没找到」当成「确实没有」。
    pub index_covered: bool,
}

/// 一次图库扫描的结果：可能是其中一批（`partial`），也可能是最终回执。
#[derive(Debug)]
pub struct GalleryScan {
    /// 「图片」已知文件夹；系统没给出为 `None`（此时只有额外集锦可读）。
    pub pictures: Option<PathBuf>,
    /// 本批新条目（已按路径去重）；最终回执为空。
    pub entries: Vec<Entry>,
    /// 读取失败的集锦数。只有全部失败才整体报错，单个目录没权限不该清空图库。
    pub failed: usize,
    /// `true` 表示还有后续批次；最终回执为 `false`。
    pub partial: bool,
}

/// 主体中可拖动的窗格分隔线。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneDivider {
    Navigation,
    Side,
}

/// 「计算机」页签里需要拉起系统工具的命令。
///
/// 映射网络驱动器不在其中：它要先收目标路径与凭据（自绘对话框），再走
/// `WNetAddConnection2W`，由 [`Msg::MapDrive`] 单独一条链路处理。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemTask {
    /// `ms-settings:`
    WindowsSettings,
    /// `sysdm.cpl`
    SystemProperties,
    /// 控制面板「程序和功能」
    ProgramsAndFeatures,
    /// `compmgmt.msc`
    ComputerManagement,
    /// 「添加网络位置」向导
    NetworkPlace,
    /// 网络根页的系统命令。
    RemoteDesktop,
    AddNetworkDevice,
    NetworkPrinters,
    DeviceWebpage,
    NetworkSharingCenter,
    /// 轻松使用设置中心（Ribbon「轻松访问」组）
    EaseOfAccess,
    /// 「设置 → 系统 → 显示」（此电脑页空白处右键）
    DisplaySettings,
    /// 「设置 → 个性化」（此电脑页空白处右键）
    Personalization,
    /// 「设置 → 系统 → 存储 → 存储感知」
    StorageSense,
    /// 从「此电脑」打开系统媒体服务器向导。
    ConnectMediaServer,
    /// 从「此电脑」断开选中的媒体服务器。
    DisconnectMediaServer,
}

impl SystemTask {
    /// 状态栏 / 失败提示里的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::WindowsSettings => tr("Windows 设置"),
            Self::SystemProperties => tr("系统属性"),
            Self::ProgramsAndFeatures => tr("程序和功能"),
            Self::ComputerManagement => tr("计算机管理"),
            Self::NetworkPlace => tr("添加网络位置"),
            Self::RemoteDesktop => tr("远程桌面连接"),
            Self::AddNetworkDevice => tr("添加设备和打印机"),
            Self::NetworkPrinters => tr("查看打印机"),
            Self::DeviceWebpage => tr("查看设备网页"),
            Self::NetworkSharingCenter => tr("网络和共享中心"),
            Self::EaseOfAccess => tr("轻松使用设置中心"),
            Self::DisplaySettings => tr("显示设置"),
            Self::Personalization => tr("个性化"),
            Self::StorageSense => tr("存储感知"),
            Self::ConnectMediaServer => tr("连接到媒体服务器"),
            Self::DisconnectMediaServer => tr("从媒体服务器断开连接"),
        }
    }
}

/// Win10「文件」Backstage 菜单里的命令。
///
/// 与菜单项一一对应；标签文案放在视图侧，命令本身只表达语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackstageCommand {
    OpenNewWindow,
    OpenTerminal,
    FolderOptions,
    Help,
    WindowsVersion,
    /// 命名工作区（B4）。
    Workspaces,
    /// 本应用内的文件变更时间线（B7）。
    Activity,
    Close,
}

/// Win10「文件」Backstage 菜单项，顺序与 19045 一致。
pub(super) const BACKSTAGE_ITEMS: &[(&str, BackstageCommand)] = &[
    ("打开新窗口", BackstageCommand::OpenNewWindow),
    ("打开 Windows PowerShell", BackstageCommand::OpenTerminal),
    ("更改文件夹和搜索选项", BackstageCommand::FolderOptions),
    ("帮助", BackstageCommand::Help),
    ("关于 Windows", BackstageCommand::WindowsVersion),
    ("工作区…", BackstageCommand::Workspaces),
    ("活动时间线…", BackstageCommand::Activity),
    ("关闭", BackstageCommand::Close),
];

#[derive(Debug)]
pub enum Msg {
    Loaded {
        revision: u64,
        location: PathBuf,
        entries: Vec<Entry>,
        /// 与目录条目一起返回代表项，Shell 图标等列表就绪后再取。
        icon_requests: Vec<(IconKey, EntryId)>,
        error: Option<String>,
    },
    /// 上次落盘的目录快照（cache-first）。只用来在枚举完成前先垫出内容；
    /// 枚举结果一到就整份替换，任何操作仍以新结果为准。
    CachedListing {
        revision: u64,
        location: PathBuf,
        entries: Option<Vec<Entry>>,
    },
    /// 网络发现分批回执。刷新时保留旧列表，完成后按设备身份替换。
    NetworkBatch {
        revision: u64,
        px: u32,
        entries: Vec<Entry>,
        /// 按扩展名共享的图标。
        icons: HashMap<IconKey, CachedIcon>,
        /// 按项存的图标：带系统角标的文件，以及图标随目录变化的文件夹。
        overlaid: HashMap<EntryId, CachedIcon>,
        finished: Option<PortResult<()>>,
    },
    /// 「图库」的递归扫描完成。
    ///
    /// `revision` 与普通目录加载同一套：离开图库、切标签或重新扫描后，旧结果整批丢弃。
    GalleryLoaded {
        revision: u64,
        result: Result<GalleryScan, String>,
    },
    /// 集锦下拉里选了一个目录；`None` = 「全部照片」。
    GallerySelect(Option<PathBuf>),
    /// 打开「管理集锦」对话框。
    GalleryManage,
    /// 在「管理集锦」里添加一个文件夹（系统选择器）。
    GalleryManageAdd,
    /// 从「管理集锦」草稿里移除第 `index` 个额外目录（0 = 第一个额外目录）。
    GalleryManageRemove(usize),
    /// 系统文件夹选择器返回。`Ok(None)` 表示用户取消。
    GalleryFoldersPicked {
        result: Result<Option<PathBuf>, String>,
    },
    /// 虚拟位置（MTP / 压缩包内 / 命名空间）枚举完成。
    ///
    /// 与 `Loaded` 分开而不是给 `location` 换类型：本地目录的加载链路要起监听、记最近位置、
    /// 用路径拼面包屑，这些在虚拟位置上全都不适用；分成两条消息，本地路径的行为不受影响。
    LoadedVirtual {
        revision: u64,
        location: EntryId,
        /// Shell 给的显示名，用作标签标题与地址栏回退文案。
        title: String,
        /// Shell 的父位置；根节点为 `None`。虚拟目录的「上一级」直接用它，
        /// 不必在按 Up 时再做一次跨线程往返。
        parent: Option<EntryId>,
        /// Shell 的解析路径（`SIGDN_DESKTOPABSOLUTEPARSING`）。地址栏编辑态草稿用它；
        /// 某些命名空间可能拿不到，那时编辑态仍为空。
        address: Option<String>,
        /// 地址栏面包屑：从最上层到当前位置的 `(显示名, EntryId)`。
        crumbs: Vec<(String, EntryId)>,
        paste_target: bool,
        entries: Vec<Entry>,
        icon_requests: Vec<(IconKey, EntryId)>,
        error: Option<String>,
    },
    RevealLoadedListingEntry { tab: TabId, revision: u64, target: EntryId },
    /// 当前目录的监听报告有变化。`revision` 用来丢弃过期监听的迟到消息。
    DirChanged {
        revision: u64,
        change: DirChange,
    },
    /// 监听变化已按名字对好账（新增 / 修改项的元数据已重新读取），只等贴进核心。
    ///
    /// 与 `Loaded` 的区别是它**不换整张表**：选择、滚动位置、已取的图标都原地保留。
    DirPatched {
        revision: u64,
        delta: SnapshotDelta,
    },
    /// 单选共享属性回执，独立于整列批量扫描。
    SelectedSharing {
        token: Arc<()>,
        info: Option<cabin_core::entry::SharingInfo>,
    },
    /// 云文件的保留 / 释放回执。多选时一次提交整组，逐个记成败。
    CloudRequested {
        revision: u64,
        action: cabin_core::entry::CloudAction,
        /// 已成功提交的项数。
        done: usize,
        /// 第一个失败原因；全部成功时为 `None`。
        error: Option<String>,
    },
    /// 标记 / 作者列的一批属性读取结果。
    ///
    /// `requested` 是本批请求过的条目（读失败也要标记为已读，避免反复重试）；
    /// `revision` 不匹配说明已经换目录，整批丢弃。
    EntryProperties {
        revision: u64,
        mode: cabin_shell_win::ColumnRead,
        requested: Vec<EntryId>,
        values: Vec<cabin_shell_win::EntryPropertyText>,
    },
    /// 行被点击。`modifiers` 决定是"单选 / 加选 / 范围选"，语义交给 core。
    /// 窗口坐标用于判断后续移动是否超过拖动阈值。
    RowPressed {
        index: usize,
        modifiers: InputModifiers,
        window_x: f64,
        window_y: f64,
        /// 点击落在行首复选框上：切换选中，不改变焦点/单选语义。
        checkbox: bool,
    },
    /// 按住已选项后原地松开，提交等候区分的单击操作。
    RowClickReleased { source: EntryId, click: DragClick },
    /// WinUI 已消费源手势，后续点击不与这次拖动组成双击。
    RowDragBegan,
    /// 中键点行：原生在新标签 / 新窗口打开文件夹，点文件直接打开。
    RowMiddle {
        index: usize,
    },
    /// 就地重命名的输入变化。编辑框自己保持文本，只有草稿要同步。
    RenameDraft(String),
    /// 就地重命名提交（只有 Enter）。
    RenameSubmit,
    /// 就地重命名取消（Esc / 失焦 / 点了别处）。
    RenameCancel,
    /// 改名框自己被按下（还没冒泡到行）。用来区分"点输入框"和"点行上别处"。
    RenameBoxPressed,
    /// 渲染提交后再请求重命名编辑框焦点。`attempt` 用于重试到元素发布为止。
    FocusRenameEditor {
        attempt: u8,
    },
    /// 自绘行悬停。退出事件只在仍悬停同一行时清除，避免 A→B 移动时误清 B。
    RowHover { index: usize, inside: bool },
    LookupItemInfoTip(u64),
    ItemInfoTipReady { revision: u64, text: Option<String> },
    /// 行上按右键：先按 Explorer 语义调整选择，再弹系统菜单。
    RowContext {
        index: usize,
        window_x: f64,
        window_y: f64,
        extended: bool,
    },
    /// 图标视图格子悬停（自绘格子没有原生悬停视觉）。
    GridHover { index: usize, inside: bool },
    /// 图标视图格子按右键。坐标用于挡住"同一手势冒泡到背景再弹一次菜单"。
    GridContext {
        index: usize,
        window_x: f64,
        window_y: f64,
        extended: bool,
    },
    /// 按下时记录的选择不能被松手前发生的导航或另一次选择替换。
    RightGesture {
        generation: u64,
        revision: u64,
        items: Vec<EntryId>,
        origin: (f64, f64),
        extended: bool,
        action: RightPress,
    },
    RightDropChosen {
        items: Vec<EntryId>,
        dest: EntryId,
        choice: PortResult<Option<cabin_core::drag::RightDropAction>>,
    },
    /// 经典背景菜单结束，回到组件应用属于原文件夹的命令。
    BackgroundMenuDone {
        tab: TabId,
        folder: EntryId,
        /// 在网络根发起搜索后，标签位置仍可能是 Network，但可用命令已经换了一套。
        network_root: bool,
        outcome: PortResult<BackgroundMenuChoice>,
    },
    /// Win11 自绘弹层：主面板悬停（`None` 表示移出，收起子菜单）。
    MenuHover(Option<usize>),
    /// 子菜单里的悬停。
    MenuSubHover(Option<usize>),
    /// 悬停停顿到点：指针仍停在有子菜单的那一行，展开二级。
    MenuHoverSettled(usize),
    /// 菜单项上按下（只记状态，真正的执行在松开时）。
    MenuPress(usize),
    /// 子菜单项上按下。
    MenuSubPress(usize),
    /// 选中主面板的第 n 项。
    MenuPick(usize),
    /// 选中子菜单的第 n 项。
    MenuSubPick(usize),
    /// 关闭弹层（点空白、Esc、导航、窗口尺寸变化）。
    MenuClose,
    /// 弹层打开期间的键盘：上下选、Enter 执行、Esc 关闭、左右进出子菜单。
    MenuKey(VirtualKey),
    /// 经典条目菜单结束，回到组件应用属于原选中项的命令。
    ClassicItemMenuDone {
        tab: TabId,
        folder: EntryId,
        items: Vec<EntryId>,
        outcome: PortResult<ContextMenuOutcome>,
    },
    /// 设备菜单关闭后，核对原始 PIDL 选区再执行宿主命令。
    NetworkMenuDone {
        tab: TabId,
        items: Vec<EntryId>,
        outcome: PortResult<Option<cabin_shell_win::NetworkAction>>,
    },
    /// 导航窗格行（文件夹 / 驱动器）的经典菜单或一步系统项结束。
    NavItemMenuDone {
        item: EntryId,
        outcome: PortResult<ContextMenuOutcome>,
    },
    /// 外部文件拖入。`target` 为 `None` 表示当前目录；`Some` 表示导航窗格里的目录。
    FilesDropped {
        target: Option<EntryId>,
        data: DroppedData,
    },
    /// 拖动经过某个目录（拖放目标高亮）。`inside = false` 表示离开。
    RowDragOver {
        dest: EntryId,
        inside: bool,
    },
    /// 行上按住左键移动超过阈值：发起一次系统拖放。
    ///
    /// 只有真正越过阈值时才会产生这条消息（判断在行回调里，见 `DragTracker`）。
    RowDragStart { index: usize },
    /// 拖放结束，`effect` 是 `SHDoDragDrop` 返回的最终操作（0 表示没落下）。
    RowDragDone { effect: u32, error: Option<String> },
    /// 窗口句柄（拖放源需要）；启动后由 `run_window` 回填。
    WindowHandle(isize),
    /// 窗口激活只改变文件区外观，选区和键盘焦点继续由原模型持有。
    WindowActivationChanged { hwnd: isize, active: bool },
    /// 点击列表中没有被行覆盖的空白区。
    ///
    /// 行内按下会冒泡到这里，`row_press_pending` 用来把「点到行」和「点到空白」分开——
    /// 不按坐标判断是因为滚动后 y 会漂，长目录里点底部空白会失效。
    ListBackgroundPressed {
        window_x: f64,
        window_y: f64,
        /// 相对列表背景的坐标：与窗口坐标一起用，反推出列表左上角（框选的坐标原点）。
        x: f64,
        y: f64,
        /// 右键：弹文件夹背景菜单，而不是取消选择。
        right: bool,
        left: bool,
        /// Ctrl 按住：框选并入已有选择，不清空。
        modifiers: InputModifiers,
    },
    /// 空白处按住拖动：框选矩形更新（窗口坐标）。
    MarqueeMove {
        window_x: f64,
        window_y: f64,
        /// 松开事件的兜底：某些情况下移动回调会先看到按键已抬起。
        left_down: bool,
    },
    /// 框选手势结束（松开左键）。
    MarqueeEnd,
    /// 鼠标停在文件区外时仍继续滚动和更新选区。
    MarqueeTick(u64),
    /// 键盘导航。`page_rows` 由视图按视口高度算好，core 不知道行高。
    Key {
        key: VirtualKey,
        modifiers: InputModifiers,
        page_rows: usize,
    },
    CycleFocus { backwards: bool },
    Navigate(PathBuf),
    Resized(WindowSize),
    SortBy(SortKey),
    SelectAll,
    /// 列头复选框：全选 / 全不选（按当前状态切换）。
    ToggleAll,
    /// 全部取消选择。
    SelectNone,
    /// 反向选择。
    InvertSelection,
    /// 移动到（`Cut`）/ 复制到（`Copy`）：先弹原生文件夹选择器，再执行操作。
    TransferTo(ClipMode),
    /// 文件夹选择器的结果（在后台线程里打开，避免嵌套消息泵）。
    TransferTarget {
        mode: ClipMode,
        items: Vec<EntryId>,
        target: Result<Option<PathBuf>, String>,
    },
    /// 用 `edit` 谓词打开当前选中项。
    EditSelected,
    /// 切换「查看」页签的显示 / 隐藏开关。
    ToggleView(ViewToggle),
    Refresh,
    GoUp,
    Back,
    Forward,
    /// 后退 / 前进按钮右键：列出本标签对应方向的历史位置。
    HistoryMenu {
        forward: bool,
        window_x: f64,
        window_y: f64,
    },
    /// 历史下拉里选中一项：`steps` 是距当前的下标（0 = 相邻一项）。
    HistoryJump {
        forward: bool,
        steps: usize,
    },
    /// 新建标签页（TabView 的「+」或 Ctrl+T）。
    NewTab,
    /// 在当前目录打开一个新窗口（`Ctrl+N` / Win11「…」菜单）。
    NewWindow,
    /// TabView 的选中项变化。
    TabSelected(Option<usize>),
    /// 文件拖放进入或离开标签头。
    TabFileHoverChanged(u64),
    /// 文件仍停留在同一标签头时切换到该标签。
    ActivateHoveredTab(u64),
    /// 关闭标签（payload 是 `TabViewItem` 的 key：`tab-<id>`）。
    TabClose(String),
    /// 按右键所点标签的位置创建副本。
    TabDuplicate(TabId),
    /// 重新打开最近关闭的标签（`Ctrl+Shift+T` 与标签菜单）。
    ReopenClosedTab,
    /// 批量关闭右键所点标签之外的标签。
    TabCloseGroup(TabId, TabCloseScope),
    /// 按同一标签栏中的落点重排。
    TabReorder { source: TabId, anchor: TabId, before: bool },
    /// 在标签条之外释放，坐标为屏幕物理像素。
    DetachTab(TabId, (i32, i32)),
    /// 新窗口创建并激活后才提交标签转移。
    TabDetachFinished(Result<(), String>),
    /// 已打开的窗口收到另一个 Cabin 窗口释放的标签。
    AcceptTabTransfer(Box<TabTransferRequest>),
    /// 来源窗口检查目标回执，成功后才移出标签。
    TabTransferProgress,
    /// 撤销 / 重做。标题栏快速访问工具栏、`Ctrl+Z` / `Ctrl+Y` 都走这里。
    Undo,
    Redo,
    /// 标题栏「查看」按钮：弹出视图菜单（Win32 模态，必须在 UI 线程）。
    ViewMenu,
    /// 搜索框输入变化。去抖后才会真正遍历目录。
    SearchDraft { tab: Option<TabId>, text: String },
    /// 去抖到期：按当前草稿开一轮搜索。
    SearchRun(u64),
    /// 回车或点放大镜立即搜索。
    SearchSubmit,
    /// 后台搜索的中间快照。`token` 用来丢弃上一轮迟到的结果。
    SearchBatch {
        token: u64,
        hits: SearchEntries,
        queued: Arc<AtomicBool>,
    },
    /// 一轮搜索结束。即使中间消息未送达，此快照也包含完整结果。
    SearchDone {
        token: u64,
        hits: SearchEntries,
        finish: SearchFinish,
    },
    /// 渲染提交后再请求搜索框焦点（`Ctrl+F`）。`attempt` 用于重试到元素发布为止。
    FocusSearchEditor {
        attempt: u8,
    },
    /// 搜索框获得 / 失去焦点。焦点在搜索框里时，根节点不接管快捷键（否则 Delete、F2
    /// 会把输入框里的字当成"操作列表"）。
    SearchFocus(bool),
    /// Esc / 清空输入 / 导航：退出搜索并恢复目录列表。
    SearchCancel,
    /// 打开搜索范围菜单（搜索框边上的按钮）。
    SearchScopeMenu,
    /// 切换「在结果中搜索」。
    SearchRefine(bool),
    SearchSetScope(SearchScope),
    SearchShowFolders,
    SearchToggleContents,
    SearchRelevance,
    SearchIn(PathBuf),
    SearchPickFolder,
    SearchFolderPicked {
        token: u64,
        result: Result<Option<PathBuf>, String>,
    },
    SearchSetFilter(SearchFilterGroup, usize),
    SearchUseRecent(String),
    SearchUseSaved(SavedSearch),
    SearchSave,
    SearchSaved(Result<Vec<SavedSearch>, String>),
    /// 设置页 / 搜索选项里点「重建索引」：重建这块卷的索引（可被取消）。
    IndexRebuild(PathBuf),
    /// 取消正在进行的索引重建。
    IndexRebuildCancel,
    /// 索引状态刷新的节拍（建立中才有）。只触发一次重绘，不建索引。
    IndexStatusTick,
    /// 列表里敲入了一个字符：键入定位（原生按首字母跳转）。
    TypeAhead(char),
    /// 系统亮暗变了（窗口 `ActualTheme` 变化）。参数是"系统现在是深色吗"。
    SystemScheme(bool),
    /// 系统强调色 / 高对比度 / 主题包变化（`WM_SETTINGCHANGE` / `WM_THEMECHANGED`）。
    /// 亮暗变化仍走 [`Msg::SystemScheme`]；这条负责 token 里的其它系统色。
    SystemThemeChanged,
    /// 打开系统「文件夹选项」对话框（原生组件，三页：常规 / 查看 / 搜索）。
    ///
    /// 与 [`Msg::OpenSettings`] 分开：这个是 Windows 自己的对话框，管 Explorer 的打开方式、
    /// 索引和单击打开；`OpenSettings` 才是 Cabin 自己的设置页（外观、窗格、自定义菜单）。
    OpenFolderOptions,
    /// 打开本程序的设置窗口（外观 / 视图 / 显示 / 窗格 / 搜索 / 自定义菜单 / 行为）。
    OpenSettings,
    /// 设置窗口里改一项（改的是草稿）。
    SettingsSet(SettingsField),
    /// 地址栏进入编辑态（Ctrl+L / 点击地址栏空白处）。
    AddressEdit,
    /// 落在面包屑子文件夹按钮上的指针按下不进入地址编辑。
    CrumbControlPressed(f64, f64),
    /// 枚举所选路径段的直接子文件夹，标记当前路径所属的分支。
    CrumbFolderMenu { tab: Option<TabId>, parent: EntryId, branch: Option<EntryId> },
    CrumbFoldersRead {
        request: Arc<()>,
        branch: Option<EntryId>,
        entries: Result<Vec<Entry>, PortError>,
    },
    /// 地址栏空白处被按下：进入编辑态。
    ///
    /// 单独一条消息而不是直接复用 `AddressEdit`，是因为面包屑的分段点击会冒泡到同一个
    /// 容器——同一次点击不能既导航又进编辑态。坐标用来把两者区分开。
    AddressBarPressed {
        window_x: f64,
        window_y: f64,
    },
    /// 面包屑某一段被按下：导航到该段，并记下坐标供上面的容器忽略这次冒泡。
    CrumbPressed {
        target: PathBuf,
        window_x: f64,
        window_y: f64,
    },
    /// 渲染提交后再请求地址栏焦点。`attempt` 用于重试到元素发布为止。
    FocusAddressEditor {
        attempt: u8,
    },
    /// 地址栏输入变化。
    AddressDraft(String),
    /// 地址栏回车。
    AddressSubmit,
    /// 地址栏本地路径的探测结果：文件按默认程序打开，目录进入浏览。
    ///
    /// 原生地址栏接受文件路径，回车直接打开文件；探测放到后台，网络路径不卡窗口。
    AddressPathClassified { path: PathBuf, is_dir: bool },
    /// 地址栏输入不是路径时按程序名启动的结果（原生行为：在当前目录里运行 `cmd` 等）。
    AddressCommandLaunched {
        command: String,
        error: Option<String>,
    },
    /// 地址栏取消（Esc / 失焦）。
    AddressCancel,
    /// `shell.resolve` 的结果：`Ok(None)` 表示解析成功但不是本地路径。
    /// 地址栏里带 scheme 的输入解析结果。虚拟位置也走 `EntryId`，由加载链路按 PIDL 枚举。
    AddressResolved(Result<EntryId, String>),
    /// 地址栏补全的后台枚举结果。前缀可能已变化，轮次只标记仍在编辑的父目录。
    AddressSuggestions {
        token: u64,
        prefix: String,
        scan: cabin_fs_win::CompletionScan,
    },
    /// 地址栏网络补全：`\\` 下的服务器或 `\\server\` 下的共享。
    NetworkSuggestions {
        token: u64,
        parent: String,
        entries: Vec<cabin_fs_win::PathCompletion>,
    },
    /// 键盘在补全候选里上下移动：`1` 下一项、`-1` 上一项。
    AddressSuggestionStep(i32),
    /// `Tab`：把下一个候选填进草稿（不提交）。
    AddressSuggestionAccept,
    /// 点选一条候选：目录直接导航，文件跳到所在目录并选中。
    AddressSuggestionChosen { path: PathBuf, is_dir: bool },
    /// `Tab` 补全后把光标移到末尾；元素引用绑定前会失败，按次数重试。
    AddressCaretToEnd { attempt: u8 },
    /// 把内联补全的后缀选中，等着下一次打字替换它。
    AddressInlineSelect { attempt: u8 },
    /// 切换视图模式（详细信息 / 列表 / 平铺 / 各档图标）。
    SetView(ViewMode),
    /// 累计为完整刻度的 Ctrl+滚轮输入，只作用于发起它的文件视图。
    FileWheel { scope: FileWheelScope, notches: i32 },
    /// 打开 Win11 命令栏的「…」菜单。
    CommandMoreMenu,
    /// 打开 Win10 功能区「删除 ▾」菜单：回收 / 永久删除 / 显示回收确认。
    DeleteMenu,
    /// 打开 Win10 功能区「重命名 ▾」菜单：重命名 / 批量重命名。
    RenameMenu,
    /// 打开 Win10 功能区「更多 ▾」菜单：Win11 命令栏与观感里才有的功能组件。
    OrganizeMoreMenu,
    /// 执行 Win11 命令栏「…」菜单里的命令。
    BarMenu(String),
    /// 打开命令面板（B1）。`Ctrl+Shift+P` 与命令栏 / Ribbon 入口共用。
    PaletteOpen,
    /// 关闭命令面板。
    PaletteClose,
    /// 面板输入框内容变化。空输入由 `rank` 按最近使用排序。
    PaletteDraft(String),
    /// 面板键盘导航：上下移动 / 回车执行 / Esc 关闭 / Tab 在结果里循环。
    PaletteKey {
        key: VirtualKey,
        backwards: bool,
    },
    /// 指针悬停到某条结果。
    PaletteHover(usize),
    /// 点选某条结果；可用的直接执行，不可用的只选中并保留原因。
    PalettePick(usize),
    /// 面板渲染提交后再申请焦点；元素引用绑定前会失败，按次数重试。
    FocusPaletteEditor { attempt: u8 },
    /// Shell 返回的可新建类型图标，键与本窗口缓存的类型顺序一致。
    NewItemIcons(HashMap<usize, Arc<[u8]>>),
    /// 「发送到」各项的图标已取回（键是 SendTo 项的路径）。取不到图标的项不出现在表里。
    SendToIcons(HashMap<PathBuf, Arc<[u8]>>),
    /// 一步模式的后台准备结果：系统菜单项，以及同时顺手重读的「发送到」/「新建」数据。
    ///
    /// 系统项在 Shell STA 上枚举，回来时若对应弹层还开着，就原地替换行；
    /// `entries = None` 表示枚举失败 / 为空，弹层保留「显示更多选项」回退。
    ShellMenuPrepared {
        generation: u64,
        target: super::ShellMenuTarget,
        entries: Option<Vec<cabin_core::menu::ShellEntry>>,
        send_to: Option<Vec<cabin_shell_win::SendToEntry>>,
        new_item_types: Option<Vec<cabin_shell_win::NewItemType>>,
    },
    /// 打开自定义菜单对话框时后台枚举到的系统菜单项（只用来补全「其他应用的功能」列表）。
    ShellMenuDiscovered(Option<Vec<cabin_core::menu::ShellEntry>>),
    /// 切换视图后按新像素边长重新取回的图标。
    IconsReloaded {
        revision: u64,
        px: u32,
        icons: HashMap<IconKey, CachedIcon>,
        overlaid: HashMap<EntryId, CachedIcon>,
    },
    /// 虚拟图标条实现或回收，更新当前窗口需要的缩略图。
    VisibleThumbnailDemand,
    /// 每个目标回传 PNG 或负缓存标记，已经取消的批次忽略。
    Thumbnails {
        id: u64,
        items: LoadedThumbnails,
    },
    /// 启动时把缩略图缓存裁到预算内的结果（只记日志，不打扰用户）。
    ThumbCacheTrimmed {
        deleted: usize,
    },
    /// 设置里「清空缩略图缓存」在后台清完的删除数量。
    ThumbCacheCleared {
        removed: usize,
    },
    /// 显示 / 隐藏预览窗格。
    PreviewToggle,
    /// 文本 / Markdown 和 Office 摘录共用段落模型。只有源文本有可显示的编码。
    PreviewText {
        generation: u64,
        result: PortResult<(PreviewDoc, Option<&'static str>)>,
    },
    /// 图片预览位图已编码成 PNG。
    PreviewImage {
        generation: u64,
        result: PortResult<Option<Arc<[u8]>>>,
    },
    /// 当前媒体文件已转换成 Windows 播放器使用的本地 URI。
    PreviewMedia { generation: u64, audio_only: bool, uri: PortResult<String> },
    /// 播放器未能为当前文件加载媒体源。
    PreviewMediaFailed { generation: u64, error: String },
    PreviewShellBounds { generation: u64, bounds: Option<NativeBounds> },
    PreviewShellLoaded { generation: u64, result: PortResult<()> },
    PreviewShellFocus { generation: u64 },
    PreviewPdfPage { generation: u64, index: u32 },
    PreviewPdfLoaded {
        generation: u64,
        index: u32,
        result: PortResult<cabin_shell_win::pdf::PdfPagePreview>,
    },
    /// 打开属性对话框（读取中先显示「正在读取属性…」）。
    Properties,
    /// 模态系统属性命令已返回。仅在原选区仍可见时显示只读回退。
    NamespacePropertiesDone {
        tab: Option<TabId>,
        location: Option<Arc<EntryId>>,
        targets: Vec<EntryId>,
        result: PortResult<bool>,
    },
    /// 属性读取完成。
    PropertiesLoaded {
        target: EntryId,
        items: Vec<PropertyItem>,
        error: Option<String>,
    },
    /// 系统「快速访问 / 主页」枚举完成。
    QuickAccess(Result<Vec<NavPlace>, String>, Vec<PathBuf>),
    /// OneDrive 同步根重读完成（注册表账户数据，环境变量兜底）。
    OneDriveRoots(Vec<PathBuf>),
    /// 开始读取后若又触发了刷新，旧快照不能覆盖新的隐私和文件列表。
    SystemRecentFilesLoaded {
        generation: u64,
        result: PortResult<cabin_core::ports::SystemRecentFiles>,
    },
    /// Win11 主页收藏夹的系统快照。
    FileFavoritesLoaded { generation: u64, result: PortResult<cabin_core::ports::FileFavorites> },
    /// 由系统主页确认的推荐快照。
    HomeRecommendationsRead {
        generation: u64,
        result: PortResult<Vec<cabin_core::ports::HomeRecommendation>>,
    },
    OpenHomeRecommendation(EntryId),
    /// Win11 主页切换「最近使用的文件 / 收藏夹 / 已共享」。
    HomeFilterChanged(HomeFilter),
    /// Win11 主页命令栏「筛选器」下拉。
    HomeTypeFilterMenu,
    /// Win11 主页按文件类型筛选最近文件与收藏夹。
    HomeTypeFilterChanged(HomeTypeFilter),
    /// 折叠 / 展开主页的文件夹分组。
    HomeQuickAccessToggle,
    /// Win10 快速访问单独折叠 / 展开最近文件。
    HomeRecentToggle,
    /// Shell 收藏命令已返回，随后读取系统列表来确认。
    FileFavoriteChanged(PortResult<cabin_core::ports::FileFavoriteChange>),
    /// 窗口已关闭收藏项的系统菜单。
    FileFavoriteMenuDone,
    /// 当前选择对应的系统打印命令可用性。
    PrintCapability { generation: u64, enabled: bool },
    /// 桌面命名空间的子项（「显示所有文件夹」镜像导航窗格时用）。
    DesktopPlacesLoaded(Vec<cabin_core::ports::DesktopPlace>),
    /// 系统为该文件推荐的「打开方式」应用列表。
    OpenWithApps {
        target: EntryId,
        apps: Vec<cabin_core::ports::OpenWithApp>,
    },
    /// 用指定处理程序打开的结果；`opened == false` 时退回系统的应用选择框。
    OpenWithAppDone {
        id: EntryId,
        handler: String,
        result: bool,
    },
    /// 功能区或快速访问工具栏的「打印」。
    PrintSelected(u64),
    /// Windows 已接受或拒绝本次打印命令。
    PrintFinished(PortResult<bool>),
    /// 当前 Windows 用户可调用的邮件和传真处理程序。
    RecipientProvider { generation: u64, availability: cabin_shell_win::RecipientAvailability },
    ComposeRecipient(cabin_shell_win::Recipient),
    RecipientFinished { recipient: cabin_shell_win::Recipient, result: PortResult<()> },
    /// 当前选区是否支持 Windows 的刻录到光盘命令。
    BurnDiscCapability { generation: u64, enabled: bool },
    BurnSelected(u64),
    BurnDiscFinished { generation: u64, result: PortResult<bool> },
    /// 单个选中项的原生「共享对象」命令状态。
    SharingPermissionsLoaded {
        generation: u64,
        capabilities: cabin_shell_win::SharingPermissionCapabilities,
    },
    SharingPermissionSelected {
        generation: u64,
        command: cabin_shell_win::SharingPermissionCommand,
    },
    SharingPermissionDone {
        generation: u64,
        command: cabin_shell_win::SharingPermissionCommand,
        result: PortResult<bool>,
    },
    /// 系统「此电脑」子项枚举完成。
    ThisPcLoaded {
        items: Result<Vec<ThisPcPlace>, String>,
        can_connect_media: bool,
    },
    /// WSL 的「Linux」节点读取完成。`Ok` 为空表表示本机没装 WSL。
    WslPlacesLoaded(Result<WslPlaces, String>),
    /// 折叠 / 展开导航窗格的「Linux」节点（子项是启动时读到的发行版快照）。
    NavToggleWsl,
    /// 导航窗格「库」节点的子项读完了。空表表示这台机器一个库都取不到文件系统路径。
    LibraryPlacesLoaded(Result<Vec<LibraryPlace>, String>),
    /// 折叠 / 展开导航窗格的「库」节点（子项首次展开时才问 Shell）。
    NavToggleLibraries,
    /// 在导航树就地展开或折叠网络计算机，不改变当前标签。
    NavToggleNetwork,
    /// 导航窗格图标加载完成。键是规范化路径或 `::thispc`。
    NavIcons(HashMap<String, Arc<[u8]>>),
    /// 拖动经过导航项：目标行改成可放下高亮（只有真实目录节点会发）。
    ///
    /// `collapsed` 为真时启动"弹簧文件夹"计时：悬停约一秒后自动展开该节点
    /// （原生在导航窗格拖放时的行为）。离开这一行或换目标即取消。
    NavDragOver {
        key: String,
        path: Option<PathBuf>,
        collapsed: bool,
        inside: bool,
    },
    /// 拖动悬停计时到点，展开对应的导航目录。
    NavSpring(PathBuf),
    /// 折叠 / 展开导航窗格里「此电脑」下面的文件夹与驱动器。
    NavToggleThisPc,
    /// 展开或折叠导航树中的快速访问与最近项。
    NavToggleHome,
    /// 折叠 / 展开某个导航目录（惰性子树）。
    NavToggle(PathBuf),
    /// 惰性子树枚举完成。`Ok` 是排好序的子目录。
    NavChildren {
        key: String,
        result: Result<Vec<(String, PathBuf)>, String>,
    },
    /// 打开一个 Shell 命名空间（网络 / 库）。
    OpenNamespace(String),
    /// 打开已解析的虚拟位置。
    OpenLocation(EntryId),
    /// 中键点击主页文件夹或面包屑时，在后台打开该位置。
    OpenLocationInBackgroundTab { location: EntryId, title: String },
    /// 把拖到「快速访问」标题上的文件夹固定。
    PinDropped(DroppedData),
    /// 文件夹导航行右键。`None` 表示没有专用菜单的虚拟节点。
    NavContext(Option<PathBuf>),
    /// 导航行的 `Alt+Enter`：查看该路径的系统属性表。
    NavProperties(PathBuf),
    /// 主页（Win10 称「快速访问」）「最近使用的文件」行右键：打开 / 打开文件位置 / 从列表中移除 / 属性。
    NavRecentContext(PathBuf),
    /// Win11 主页收藏文件的右键菜单。
    FileFavoriteContext(PathBuf),
    /// 导航窗格「此电脑」行右键：刷新 / 系统属性 / 计算机管理 / 添加网络位置。
    NavThisPcContext,
    /// 「网络」节点右键和键盘入口，不依赖内容区选区。
    NavNetworkContext { extended: bool },
    /// 经典导航菜单或内联扩展完成，取消时返回空。
    NavNetworkMenuDone(PortResult<Option<cabin_shell_win::NetworkNavAction>>),
    /// 导航菜单或盘符属性命令返回。只报告错误，不影响文件操作的待选项与提示。
    NavMenuActionDone(Option<String>),
    /// 向 Shell 请求取消固定后的结果；成功后要重新枚举快速访问。
    QuickAccessUnpinned(Result<(), String>),
    /// 导航窗格点「此电脑」：进入聚合页。
    ThisPc,
    /// 此电脑页的大图标加载完成，键是格子对应的 Shell 或路径标识。
    ThisPcIcons {
        icons: HashMap<EntryId, Arc<[u8]>>,
        bitlocker: HashMap<PathBuf, &'static str>,
    },
    /// 详情窗格的属性查询及单字段编辑。
    DetailsMetadata(MetadataMessage),
    /// 详细信息窗格的预览图取回来了。`item` 用来丢弃过期结果，
    /// `thumbnail` 表示这张是文件缩略图（不是类型图标），窗格据此决定画多大。
    DetailsIcon {
        item: EntryId,
        png: Option<Arc<[u8]>>,
        thumbnail: bool,
    },
    /// 文件夹总大小算完了（借 ZSDesk 的可取消扫描）。`None` 表示读不了或被取消。
    DetailsSize {
        item: EntryId,
        bytes: Option<u64>,
    },
    /// 此电脑页格子悬停。
    ThisPcHover { location: EntryId, inside: bool },
    /// 此电脑页格子被右键。菜单在 UI 线程上弹（同其它 Win32 菜单）。
    ///
    /// 带窗口坐标：同一次右键会继续冒泡到页面背景，背景那一层要认出"这一下已经
    /// 被格子处理过"，否则一次右键弹出两张菜单。
    ThisPcContext {
        location: EntryId,
        window_x: f64,
        window_y: f64,
    },
    /// 键盘移动到此电脑中的一格，独立于鼠标的双击检测。
    ThisPcKeyboardFocus(EntryId),
    ThisPcKeyboardOpen(EntryId),
    ThisPcKeyboardContext(Option<EntryId>),
    ThisPcKeyboardClear,
    /// 经典菜单泵消息期间允许切换标签，回执必须携带原目标。
    ThisPcClassicDone {
        tab: TabId,
        location: EntryId,
        outcome: PortResult<ContextMenuOutcome>,
    },
    /// 原生格子菜单关闭后，操作仍以打开菜单时的格子为目标。
    ThisPcMenuDone {
        tab: TabId,
        location: EntryId,
        result: PortResult<Option<cabin_shell_win::ThisPcChoice>>,
    },
    /// 此电脑页空白处的指针按下（页面本身没有背景菜单，原生给的是刷新 / 系统属性 /
    /// 显示设置 / 个性化）。`right = false` 时只用来清选中，不弹菜单。
    ThisPcBackgroundPressed {
        window_x: f64,
        window_y: f64,
        right: bool,
    },
    /// 「此电脑」空白处的经典菜单关闭后，处理用户选择。
    ThisPcBackgroundMenuDone {
        tab: TabId,
        result: PortResult<Option<cabin_shell_win::ThisPcBackgroundChoice>>,
    },
    /// 此电脑页格子单击；双击才导航到 `location`。`Ctrl + 双击` 改为在新窗口打开。
    ThisPcPress {
        location: EntryId,
        window_x: f64,
        window_y: f64,
        modifiers: InputModifiers,
    },
    /// 折叠 / 展开此电脑页的分组。`devices = false` 表示文件夹组。
    ThisPcToggle {
        devices: bool,
        window_x: f64,
        window_y: f64,
    },
    /// 弹出「历史记录」菜单（最近访问的文件夹）。
    RecentMenu,
    /// 地址栏右端下箭头的下拉：**本标签**去过的地方，不足时用全局最近补齐。
    ///
    /// 与 `RecentMenu` 分开是因为语义不同：那个是全局「最近访问」，
    /// 这个要跟当前窗口的浏览路径走（与原生地址栏一致）。
    AddressHistory,
    /// 点击虚拟位置地址栏的一段面包屑（本地路径仍走 `CrumbPressed`）。
    CrumbEntry {
        target: EntryId,
        window_x: f64,
        window_y: f64,
    },
    /// 打开 / 关闭 Win10「文件」Backstage 菜单。
    Backstage(bool),
    /// Backstage 菜单项的悬停状态。`inside = false` 时只在当前悬停项确实是它时才清除，
    /// 避免从 A 移到 B 时 A 的 exit 把 B 的悬停状态清掉（与 Ribbon 小按钮同一套处理）。
    BackstageHover { key: &'static str, inside: bool },
    /// 执行 Backstage 菜单命令。
    BackstageCommand(BackstageCommand),
    /// Backstage 命令里外部程序的启动结果；失败只在状态栏提示。
    BackstageResult(Result<(), String>),
    /// 固定 / 取消固定当前目录到快速访问。
    TogglePin,
    /// 显示键盘快捷方式帮助。
    Shortcuts,
    /// 列宽拖动开始 / 进行 / 结束。`window_x` 由指针事件给出。
    ColumnResizeStart {
        column: ColumnId,
        window_x: f64,
    },
    ColumnResizeMove {
        window_x: f64,
    },
    ColumnResizeEnd,
    /// 列头按下：左键开始拖动排序（松手未移动按点击排序），右键打开列菜单。
    ColumnPress {
        column: ColumnId,
        window_x: f64,
        /// 按在名称列的全选复选框上：切换全选，不开始拖动。
        checkbox: bool,
    },
    /// 不支持的点击（例如导航窗格命名空间中键）：显式吞掉，避免落到别的动作上。
    Noop,
    ColumnDragMove {
        window_x: f64,
    },
    ColumnDragEnd,
    /// 指针捕获丢失：放弃这次拖动，不排序也不改顺序。
    ColumnDragCancel,
    PaneResizeStart { divider: PaneDivider, pointer_id: u32, window_x: f64 },
    PaneResizeMove { divider: PaneDivider, pointer_id: u32, window_x: f64 },
    PaneResizeEnd { divider: PaneDivider, pointer_id: Option<u32>, canceled: bool },
    RestoreCollapsedPane(PaneDivider),
    /// 列头悬停：原生只在悬停的列上显示筛选箭头。
    HeaderHover { column: ColumnId, inside: bool },
    /// 点击列头右侧的筛选箭头：弹出该列的分组桶。
    ColumnFilter(ColumnId),
    /// 列头右键（`column` 是命中的那一列，自动列宽只作用在它上面）。
    ColumnContext { column: ColumnId },
    /// 「选择详细信息」对话框里的一次操作（勾选 / 上移 / 下移）。
    ColumnEdit(ColumnEdit),
    /// Win10 Ribbon 切页签。
    RibbonTab(RibbonTab),
    /// Ribbon 小按钮悬停 / 离开。`inside = false` 时只在当前悬停项确实是它时清除，
    /// 避免从 A 移到 B 时 A 的 exit 把 B 的悬停状态清掉。
    RibbonHover { key: String, inside: bool },
    /// Ribbon 小按钮按下态；`None` 表示松开。
    RibbonPressed(Option<String>),
    /// 在功能区命令或页签上打开右键菜单。
    RibbonContext(Option<QatCommand>),
    /// 折叠 / 展开命令区（功能区命令组或 Win11 命令栏）；`true` 表示折叠。
    CommandAreaCollapsed(bool),
    /// 命令区右上角的「?」：打开 Windows 帮助。
    OpenHelp,
    /// 打开当前选中项（双击 / 回车 / 菜单的「打开」）。
    OpenSelected,
    /// Win10 功能区「打开」下拉：单选本地文件时弹出应用列表（应用 / 搜索商店 / 选择其他应用），
    /// 其余没有应用列表可言的情况仍按 `OpenSelected` 直接打开。
    OpenWithMenu,
    /// 「打开方式」：单选一个文件，弹系统的应用选择框（Win11 右键菜单 / 功能区）。
    OpenWith,
    OpenWithDone(PortResult<()>),
    /// 用默认程序打开一个具体路径（主页「最近使用的文件」）。
    OpenPath(PathBuf),
    /// 打开文件的结果。开始打开时允许记录，才会携带访问时间。
    FileOpened {
        path: Option<PathBuf>,
        error: Option<String>,
        recent_at: Option<std::time::SystemTime>,
        missing: bool,
    },
    /// 「打开文件位置」：跳到选中项所在文件夹并把它选中（搜索结果里最有用）。
    ///
    /// 与 `OpenLocation(EntryId)` 不同：那个是"去某个位置"，这个是以选中项为准算位置。
    OpenFileLocation,
    /// 查看单选快捷方式保存的文件系统目标。
    OpenShortcutTarget,
    ShortcutTargetResolved {
        tab: Option<TabId>,
        location: EntryId,
        shortcut: PathBuf,
        result: PortResult<PathBuf>,
    },
    /// 「压缩为 ZIP 文件」：把选中项打成当前目录下的一个 zip。
    Compress,
    /// 从 Windows 11 风格的「压缩到」菜单直接创建指定格式的归档。
    CompressArchive(cabin_core::archive::ArchiveFormat),
    /// 打开压缩名称、格式与级别对话框。
    CompressArchiveOptions,
    ArchiveWizardDone {
        source: super::archive_creation::ArchiveSource,
        result: PortResult<bool>,
    },
    ArchiveFormatChanged(cabin_core::archive::ArchiveFormat),
    ArchiveLevelChanged(Option<u8>),
    /// 「全部提取」：打开当前归档文件的系统向导。
    ExtractArchive,
    /// 「解压到「<名>」」：把选中的归档复制到各自新建的文件夹（多选合并成一条队列 work）。
    ExtractArchiveToFolder,
    /// 一次「解压到新文件夹」结束。多选已合并成一条 work，成功与失败的包都在这份结果里。
    ArchiveExtractDone {
        parent: PathBuf,
        tab: Option<TabId>,
        outcome: ExtractBatchOutcome,
    },
    /// 压缩进度：`tar.exe -v` 已经写出的条目数与刚写入的条目名。没有百分比（分母不可知）。
    ArchiveProgress(cabin_shell_win::CompressProgress),
    ArchiveExtractCapability { generation: u64, enabled: bool },
    ArchiveFolderResolved {
        generation: u64,
        item: EntryId,
        title: String,
        folder: Option<EntryId>,
    },
    /// 打开 Win10 Ribbon、Win11 命令栏和右键菜单共用的共享面板。
    ShareRequested,
    /// 后台已准备好当时选择的文件，可以在主窗口的 UI 套间显示系统面板。
    SharePrepared {
        items: Vec<EntryId>,
        name: Option<String>,
        result: Result<cabin_shell_win::PreparedShare, PortError>,
    },
    /// 拉起一个系统工具（计算机页签的系统 / 网络组）。
    SystemTask(SystemTask),
    /// 图标视图里按下某一格：单选 / 加选 / 范围选 / 双击打开都在 `core` 里算。
    GridPressed {
        index: usize,
        modifiers: InputModifiers,
        window_x: f64,
        window_y: f64,
        /// 点在格子左上角的复选框上：只切换选中，不改焦点 / 不清空其它项。
        checkbox: bool,
    },
    /// 中键点图标格子（与 `RowMiddle` 同一语义）。
    GridMiddle {
        index: usize,
    },
    /// 复制 / 剪切当前选中项（参数是剪贴板模式）。
    Clip(ClipMode),
    Paste,
    /// 系统文件夹视图是否接受了粘贴命令。
    VirtualPasteDone {
        folder: EntryId,
        result: Result<(), PortError>,
    },
    /// 另一个进程把目录交过来（单实例）。空请求表示"只把窗口叫到前面"。
    OpenPaths(cabin_core::cli::OpenRequest),
    /// 复制 / 移动的冲突预检结果。`conflicts` 非空时先弹自绘对话框决定处理方式。
    TransferChecked {
        op: TransferOp,
        /// 与目标目录中现有项同名的源名字（原样拼写）。
        conflicts: std::io::Result<Vec<String>>,
    },
    Delete,
    NewFolder,
    Rename,
    /// 打开批量重命名 / 规则批处理对话框。
    BatchRename,
    /// 「查找重复文件…」：先弹文件夹选择器。
    FindDuplicates,
    /// 命名工作区与时间线（B4 / B7）。
    OpenWorkspaces,
    OpenActivity,
    WorkspaceDraft(String),
    WorkspaceSave,
    WorkspaceRestore(String),
    WorkspaceDelete(String),
    ActivityClear,
    /// 文件哈希对话框：后台算完六种摘要后回来。
    OpenHashes,
    /// 哈希读盘进度：已读字节与打开文件时拿到的总字节（取不到时为 0）。
    HashesProgress {
        token: u64,
        read: u64,
        total: u64,
    },
    HashesDone {
        token: u64,
        result: Result<cabin_core::hash::HashResults, String>,
    },
    /// 数据流对话框：打开、刷新、新建、删除。
    OpenDataStreams,
    DataStreamsLoaded {
        token: u64,
        streams: Result<Vec<StreamRow>, String>,
        /// 新建 / 删除的结果提示；打开对话框时为 `None`。
        action: Option<String>,
        /// 新建成功后清空名称输入框。
        clear_draft: bool,
    },
    DataStreamAdd,
    DataStreamDelete(String),
    /// 以其他用户身份运行选中的程序或快捷方式。
    RunAsAnotherUser,
    /// 安装字体 / 证书 / INF 驱动。
    InstallFont,
    InstallCertificate,
    InstallDriver,
    /// 锁屏背景、幻灯片背景、管理员终端。
    SetLockScreen,
    SetSlideshow,
    TerminalAsAdmin,
    /// 固定到「开始」菜单 / 取消固定。
    PinToStart,
    UnpinFromStart,
    /// 切换文件夹与文件的排列方式（文件夹优先 / 文件优先 / 混合）。
    SetFolderOrder(cabin_core::sort::FolderOrder),
    /// 用所选项目新建文件夹（弹输入框，确认后建目录并移入）。
    CreateFolderWithSelection,
    /// 展平文件夹：打开确认对话框，完成后回来刷新并提示统计。
    FlattenFolder,
    FlattenDone(Result<cabin_fs_win::FlattenReport, String>),
    /// 计算选中文件夹的总大小并写回「大小」列。
    CalculateFolderSize,
    FolderSizesDone {
        token: u64,
        sizes: Vec<(PathBuf, Option<u64>)>,
    },
    /// 格式化此电脑页选中的驱动器、在 VS Code 中打开当前目录。
    FormatDrive,
    FormatDriveDone(Result<(), PortError>),
    OpenInVSCode,
    /// 文件夹选择器回来了。`token` 用来丢弃迟到的那次选择。
    DedupeFolderPicked {
        token: u64,
        result: Result<Option<PathBuf>, String>,
    },
    /// 查重进度：当前阶段已处理数与总数（`0` 表示总数未知）。
    DedupeProgress { token: u64, done: u64, total: u64 },
    /// 查重结束：分组结果或失败原因。取消走 `Err(PortError::Cancelled)`。
    DedupeDone {
        token: u64,
        result: Result<cabin_dedupe::ScanReport, PortError>,
    },
    /// 取消查重并收起结果对话框。
    DedupeCancel,
    /// 在结果里定位一项：跳到它所在文件夹并选中。
    DedupeReveal(PathBuf),
    /// 在查重结果里勾选 / 取消一个候选副本。
    DedupeSelect { path: PathBuf, selected: bool },
    /// 结果里还有更多组：再展开一页。
    DedupeShowMoreGroups,
    /// 展开 / 收起某一组的全部候选副本（按建议保留项的路径标识）。
    DedupeToggleGroup(PathBuf),
    /// 批量工具里的编辑：查找替换、匹配规则、动作与预览勾选。
    BatchEdit(BatchEdit),
    /// 批量操作逐项执行完成。失败项已在 `report` 里逐条记录。
    BatchDone {
        dir: PathBuf,
        tab: Option<TabId>,
        action: BatchActionKind,
        /// 移动动作的目标目录（撤销要用）。
        destination: Option<PathBuf>,
        report: cabin_core::batch_rule::BatchReport,
        /// 属性动作里实际成功修改的项（撤销 / 重做用）。
        attribute_changes: Vec<cabin_core::undo::AttributeChange>,
    },
    /// 对话框输入变化。
    DialogDraft(String),
    DialogClosed(ContentDialogResult),
    /// 系统剪贴板写入完成。
    ClipboardWritten { error: Option<PortError> },
    /// 启动时读到的系统剪贴板内容（决定「粘贴」按钮初始是否可用）。
    ClipboardRead(Option<ClipboardContent>),
    /// 系统剪贴板变化（监听线程投递），需要重新读一次内容。
    ClipboardChanged,
    /// 重新读取后的剪贴板内容；`None` 表示剪贴板里已经没有文件。
    ClipboardUpdated(Option<ClipboardContent>),
    /// 复制选中项的完整路径（`Ctrl+Shift+C`）。
    CopyPath,
    /// 「粘贴快捷方式」：给选中项在当前目录各建一个 `.lnk`。
    PasteShortcut,
    /// 新建快捷方式完成，返回实际生成的名字以避开重名时选错文件。
    ShortcutCreated {
        parent: PathBuf,
        tab: Option<TabId>,
        result: Result<String, PortError>,
    },
    ShortcutDropDone(PortResult<cabin_shell_win::ShortcutReport>),
    ShortcutReplayDone {
        action: UndoAction,
        redo: bool,
        result: PortResult<cabin_shell_win::ShortcutReport>,
    },
    /// 「新建项目」下拉：列出 `ShellNew` 注册的类型，选完就建一个空文件。
    NewItemMenu,
    /// 回收站：把选中的项（`all = true` 时是完整快照）还原回原位置。
    RestoreFromRecycle { all: bool },
    /// 显示 Shell 实际处理的数量，未记录原位置的项目不计入成功数。
    RecycleRestored(Result<usize, PortError>),
    /// 清空回收站（先弹确认框）。
    EmptyRecycleBin,
    /// 把当前选中的图片设为桌面背景。
    SetWallpaper,
    /// 应用程序工具：以管理员身份运行选中的程序（UAC）。
    RunAsAdmin,
    /// 应用程序工具：打开系统「兼容性疑难解答」。
    TroubleshootCompatibility,
    /// 「兼容性疑难解答」的结果；成功时系统窗口在前台，不需要状态栏提示。
    TroubleshootDone(Result<(), PortError>),
    /// 当前图片可用的系统命令。
    PictureCapabilitiesLoaded {
        generation: u64,
        capabilities: cabin_shell_win::PictureCapabilities,
    },
    PictureEdit { generation: u64 },
    PictureRotate {
        generation: u64,
        direction: cabin_shell_win::PictureRotation,
    },
    PictureRotated {
        location: Option<Arc<EntryId>>,
        result: Result<(), PortError>,
    },
    PictureSlideshowAvailable(bool),
    PlayPictureSlideshow,
    PictureSlideshowDone(Result<(), PortError>),
    /// 音乐 / 视频工具：当前选中媒体可用的系统播放命令。
    MediaCapabilitiesLoaded {
        generation: u64,
        capabilities: cabin_shell_win::MediaCapabilities,
    },
    /// 播放选中的媒体；`all = true` 时播放当前视图里同类型的全部媒体。
    PlayMedia { all: bool },
    /// 把选中的媒体加入系统播放器的播放列表。
    EnqueueMedia,
    MediaPlayDone(Result<(), PortError>),
    MediaEnqueueDone(Result<(), PortError>),
    /// 「查看 → 窗格 → 导航窗格」：显示 / 收起左侧导航。
    ToggleNavPane,
    /// Win10 功能区入口保留快速访问工具栏的单击开关。
    NavOptionsMenu,
    /// 「查看 → 窗格 → 详细信息窗格」：列表下方的信息条（与预览窗格互斥）。
    ToggleDetailsPane,
    /// 轮询盘符位图（插拔 U 盘 / 挂载新卷）。只有集合变了才真正刷新。
    PollDrives,
    /// 系统报告卷设备变化（`WM_DEVICECHANGE`）。比轮询先到，用来把「插上就出现」
    /// 从最坏两秒压到一帧；盘符位图没变时不重绘，只补一次延迟核查。
    DevicesChanged,
    /// Shell 报告导航命名空间变化（`SHChangeNotifyRegister`）：桌面镜像、快速访问与
    /// 「此电脑」需要重读。连续通知先去抖，到期后统一刷新（[`Msg::RefreshNamespaceRoots`]）。
    ShellNamespaceChanged,
    /// 导航根刷新去抖到期：重读全部导航根。WSL 侧按注册表签名门控，
    /// 发行版集合没变时只读几个键，不会唤醒 WSL 服务。
    RefreshNamespaceRoots,
    /// 后台解析好的 Shell 命名空间根（PIDL 字节 + 递归标志），回到 UI 线程注册监听。
    ShellWatchRoots(Vec<(Vec<u8>, bool)>),
    /// 位置落盘去抖到期：把内存里的窗口矩形写进设置文件。
    PersistPlacement,
    /// 会话落盘去抖到期：把内存里的标签快照写进本进程的会话文件。
    FlushSession,
    /// 快速访问工具栏末尾的自定义菜单。
    QatMenu,
    /// 右键点击固定的工具栏按钮。
    QatContext(QatCommand),
    /// 功能区与工具栏共用的命令入口。
    QatInvoke(QatCommand),
    /// 「查看 → 当前视图 → 排序方式」菜单。
    SortMenu,
    /// 「查看 → 当前视图 → 分组依据」菜单。
    GroupMenu,
    /// 「查看 → 添加列 → 路径」：切换路径列的显示。
    /// 「添加到列」按钮：列显示勾选（与右键列头的菜单同源）。
    ColumnChooser,
    /// 「查看 → 将所有列调整为合适的大小」。
    AutoFitColumns,
    /// 「查看 → 显示/隐藏 → 隐藏所选项目」。
    HideSelected,
    /// 「移动到 / 复制到」的小三角：先给常用位置，最后一项是「选择位置…」。
    TransferMenu(ClipMode),
    /// 只更新状态栏提示。
    Notice(String),
    /// 一次文件操作完成。`clear_clipboard` 表示语义剪贴板也该清掉（剪切粘贴成功）。
    /// `undo` 只在操作真正成功时携带，供 `Ctrl+Z` 反向执行。
    OpDone {
        refresh: bool,
        clear_clipboard: bool,
        error: Option<String>,
        undo: Option<UndoAction>,
    },
    /// 取消正在跑的耗时操作（压缩或队列里的文件操作）。Esc 触发，没有在跑的操作时是空操作。
    CancelOp,
    /// 自绘进度中心：Shell 报告当前操作的完成量（单位由 Shell 决定，通常按项数）。
    FileOpProgress {
        id: u64,
        done: u64,
        total: u64,
    },
    /// 当前处理完一项（只用于显示当前项名字；取不到名字的项不会发）。
    FileOpItemDone {
        id: u64,
        name: String,
    },
    /// 队列里的一项结束（无论成败）：开始下一项。
    FileOpFinished {
        id: u64,
    },
    /// 压缩结束。只有发起操作的目录仍可见时才刷新并选中生成的归档。
    ArchiveDone {
        parent: PathBuf,
        tab: Option<TabId>,
        file_name: String,
        result: Result<(), PortError>,
    },
    /// 打开「映射网络驱动器」对话框（Ribbon「映射网络驱动器」）。
    MapDrive,
    /// 对话框里改一项：只改草稿，点「确定」才真正去映射。
    MapDriveEdit(MapDriveEdit),
    /// 「浏览…」：弹系统文件夹选择器挑网络共享（在后台线程上弹，见 `picker.rs`）。
    MapDriveBrowse,
    /// 「浏览…」的结果。`path` 为选中的 UNC / 本地路径，取消时两者都是 `None`。
    MapDriveBrowsed {
        path: Option<String>,
        error: Option<String>,
    },
    /// 映射结束。`drive` 为实际映射到的盘符（自动挑选时才知道），失败时 `error` 有值。
    MapDriveDone {
        drive: Option<char>,
        error: Option<String>,
    },
    /// 断开网络驱动器的结果。
    ///
    /// `in_use` 单独带一个布尔而不是靠错误文案判断：系统错误 1201 要触发的是
    /// 「问一句再强制」，而文案随时可能改；`error` 里也带着同一句话给状态栏用。
    DisconnectDone {
        drive: char,
        error: Option<String>,
        in_use: bool,
    },
    /// 撤销 / 重做执行失败：把动作放回原栈。
    ///
    /// 不这么做会留下一个错误的重做分支：撤销没生效，但动作已经躺在重做栈里，
    /// 按 `Ctrl+Y` 等于把「还没撤掉的操作」再执行一遍。
    UndoFailed {
        action: UndoAction,
        redo: bool,
        message: String,
    },
    RenameBatchDone {
        dir: PathBuf,
        tab: Option<TabId>,
        history: super::batch_rename::BatchRenameHistory,
        result: Result<cabin_shell_win::RenameBatchReport, PortError>,
    },
}

/// 设置窗口里可以被改动的一项。
///
/// 只描述"改什么"，不描述"怎么画"：窗口把这些映射成一行按钮，
/// 提交时统一写进 `Settings` 草稿。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsField {
    Profile(ProfileChoice),
    Theme(ThemeChoice),
    /// 界面语言。确定后立即重建界面。
    Language(cabin_core::Language),
    /// 界面字号档位。
    TextSize(cabin_core::TextSize),
    Toggle(Toggle, bool),
    /// 内容搜索的本地回退扫描量（SRCH-5）。下一次搜索生效。
    ScanBudget(cabin_core::ScanBudgetLevel),
    /// 右键菜单样式（Win11 自绘 / Win10 经典）。下一次右键生效，写盘后跨启动保留。
    MenuStyle(cabin_core::settings::MenuStyle),
    /// 自定义菜单：某个内置 Win11 菜单项是否隐藏。
    MenuHiddenItem(cabin_core::settings::MenuItemId, bool),
    /// 自定义菜单：某个系统 / 第三方扩展项是否隐藏（键为 `visibility_key` 归一化文案）。
    MenuHiddenExtension(String, bool),
    /// 自定义菜单：把菜单相关设置恢复默认（只动菜单字段）。
    ResetMenuDefaults,
    /// 文件夹与文件的排列顺序（文件夹优先 / 文件优先 / 混合）。
    FolderOrder(cabin_core::sort::FolderOrder),
    /// 列宽恢复「自动」：全局列宽 + 每个文件夹记住的列宽一起清掉（保留各自的视图 / 排序）。
    ResetColumns,
    /// 忘掉所有「按文件夹记住的视图」，之后各目录都按当前默认值重开。
    ClearFolderViews,
    /// 仅覆盖没有独立列记录的同类文件夹。
    ApplyColumnTemplate,
    ResetColumnTemplate,
    ResetDefaults,
    /// 切换「清空缩略图缓存」的勾选；点「确定」才真正执行。
    ClearThumbnailCache,
}

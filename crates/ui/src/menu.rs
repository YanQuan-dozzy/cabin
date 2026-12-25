//! Win11 弹出菜单的**数据与几何**（不含渲染）。
//!
//! 原生 24H2 的右键菜单、命令栏下拉都是 XAML `MenuFlyout`：圆角、32px 行高、
//! 图标列、勾选标记、子菜单。Reactor 0.108 的 `Menu` 只能挂在 `Button` / 元素上由框架
//! 自己弹（行是虚拟化的，右键会重建行对象，弹出来立刻被换掉），拿不到「在这一点、现在弹」
//! 的控制权，所以清单与几何自己算，视图在 `explorer::menu_overlay` 里画。
//!
//! 这一层刻意不依赖 `windows` / Reactor：菜单长什么样、点在哪儿，都能单测。
//! 视角色的部分（图标码位、文字宽度）在调用方算好后填进 [`MenuItem`]。

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use cabin_core::settings::{ColumnId, MenuItemId};
use cabin_core::drag::RightDropAction;
use cabin_core::i18n::tr;
use cabin_core::saved_search::SearchScope;
use cabin_core::sort::{SortDirection, SortKey};
use cabin_core::view_mode::ViewMode;
use cabin_core::ClipMode;
use cabin_ui_kit::Tokens;

/// 菜单项左侧的标记（勾 / 圆点）。
///
/// 原生用「勾」表示多选项（视图、显示开关），用「圆点」表示单选项（排序键、升降序）。
/// 两者都占图标列，所以带标记的项不再画命令图标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuMark {
    None,
    Check,
    Radio,
}

/// 选中一条菜单项之后要做什么。
///
/// 菜单状态要能反复渲染，所以由 `explorer` 按命令分发真正的消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    Open,
    /// 「打开方式」：交给系统的应用选择框。
    OpenWith,
    /// 「打开方式 ▸」里的一个应用：按处理程序自己的名字执行。
    OpenWithApp { handler: String },
    /// 「打开文件位置」：跳到该项所在文件夹并选中它（搜索结果里最常用）。
    OpenLocation,
    OpenShortcutTarget,
    /// 打开地址栏路径段菜单中的文件夹。
    OpenCrumbFolder(cabin_core::EntryId),
    /// 「在新标签页中打开」：单选文件夹（Win11 24H2 的条目菜单）。
    OpenInNewTab,
    /// 「在新窗口中打开」：单选文件夹。
    OpenInNewWindow,
    Clip(ClipMode),
    Rename,
    Share,
    Delete,
    /// 回收站：把选中项还原回原位置（原生右键菜单的第一项）。
    RestoreFromRecycle,
    Properties,
    CopyPath,
    /// 「压缩为 ZIP 文件」：在当前目录建一个 zip。
    Compress,
    CompressArchive(cabin_core::archive::ArchiveFormat),
    CompressArchiveOptions,
    /// 打开系统支持的归档提取向导。
    ExtractArchive,
    /// 「解压到「<名>」」：多选也走这条，每个归档各自建一个目标文件夹（整批一条队列 work）。
    ExtractArchiveToFolder,
    /// 「移动到…」/「复制到…」：先弹文件夹选择器。
    TransferTo(ClipMode),
    /// 「发送到 ▸」子菜单里的第 `index` 项（顺序与 `ExplorerView::send_to` 一致）。
    SendTo(usize),
    /// 「发送到 ▸」末尾的驱动器项：复制到该盘根（原生 SendTo 也列驱动器）。
    SendToDrive(usize),
    /// 「固定到快速访问 / 取消固定」当前选中的文件夹。
    PinSelected,
    /// 把当前选区固定到「开始」菜单（文件夹 / 程序 / 快捷方式）。
    PinToStart,
    /// 文件收藏命令绑定弹出菜单时的文件，列表刷新后仍指向同一个目标。
    SetFileFavorite { path: PathBuf, favorite: bool },
    /// 「在终端中打开」当前选中的文件夹（不是当前目录）。
    OpenTerminalSelected,
    /// 文件夹背景菜单的「属性」：作用对象是当前目录，不是选区。
    FolderProperties,
    /// 文件夹背景菜单的「自定义文件夹…」：打开系统属性表的「自定义」页，
    /// desktop.ini 由系统那一页写（SH-7）。
    FolderCustomize,
    /// 文件夹背景菜单的「在终端中打开」：作用对象是当前目录。
    FolderTerminal,
    /// 文件夹背景菜单的「刷新」：重读当前目录。
    FolderRefresh,
    /// 文件夹背景菜单的「粘贴」：把剪贴板内容放到当前目录。
    FolderPaste,
    /// 文件夹背景菜单的「粘贴快捷方式」：给剪贴板里的项在当前目录各建一个快捷方式。
    FolderPasteShortcut,
    /// 文件夹背景菜单的「撤销」：撤销上一次文件操作。
    FolderUndo,
    /// 文件夹背景菜单的「显示更多选项」：交回 Win32 的文件夹背景菜单。
    MoreBackgroundOptions,
    /// 新建菜单里的类型下标（`new_item_types` 的顺序）。
    NewItem(usize),
    /// 沿用命令栏菜单的键名，把已有动作接到自绘面板。
    BarAction(&'static str),
    Sort(SortKey),
    SortDirection(SortDirection),
    Group(Option<SortKey>),
    /// 「排序」下拉顶部的排列方式：文件夹优先 / 文件优先 / 混合排列。
    ///
    /// 这三项原先各自是「…」里的一级项，按用户要求归进「排序 ▾」（原生也在这里）。
    FolderOrder(cabin_core::sort::FolderOrder),
    View(ViewMode),
    /// Win11 主页「筛选器」下拉的一项。
    HomeTypeFilter(cabin_core::home_filter::HomeTypeFilter),
    ToggleExtensions,
    ToggleHidden,
    ToggleCheckboxes,
    ToggleCompact,
    ToggleNavPane,
    TogglePreviewPane,
    ToggleDetailsPane,
    /// 「显示更多选项」：交回 Win32 的 `IContextMenu`，第三方扩展项都在那里。
    MoreItemOptions,
    /// 网络计算机的打开、固定和远程桌面都以设备公布的服务器为目标。
    Network(cabin_shell_win::NetworkAction),
    /// 导航树根的命令不能使用文件区选区。
    NetworkNavigation(cabin_shell_win::NetworkNavAction),
    NetworkNavigationMore,
    CustomizeMenu,
    /// 一步模式：执行枚举出来的系统菜单项，id 由 `QueryContextMenu` 分配。
    ShellEntry(u32),
    /// 绑定打开菜单时的目录版本和目标，避免迟到的命令作用到其它文件。
    ///
    /// 多选时一次带上整组路径：原生也是一条命令作用到全部选中项。
    Cloud {
        revision: u64,
        targets: Vec<std::path::PathBuf>,
        action: cabin_core::entry::CloudAction,
    },
    Print(u64),
    CreateShortcut,
    NavigationOption(cabin_core::settings::Toggle),
    MoreKeys { grouping: bool },
    /// 「选择列…」：打开列选择对话框（原生排序菜单末尾也有这一项）。
    ColumnChooser,
    /// 后退 / 前进历史下拉：`steps` 是距当前的下标（0 = 相邻一项）。
    ///
    /// 带上打开菜单时的标签：自绘弹层不是模态的，菜单开着时仍可能用键盘切标签，
    /// 过期下标不能作用到另一个标签的历史上。
    HistoryJump {
        tab: cabin_core::TabId,
        forward: bool,
        steps: usize,
    },
    // —— Win11 自绘弹层：原先走 Win32 菜单的右键 / 下拉入口 ——
    /// 导航窗格行的「从快速访问中移除」。
    NavRemove(PathBuf),
    /// 导航窗格里展开 / 折叠一个可展开节点。
    NavToggleExpand(PathBuf),
    /// 导航窗格里格式化驱动器（属性表由 Shell 模态弹出）。
    NavFormatDrive(PathBuf),
    /// 「此电脑」行的展开 / 折叠。
    ThisPcToggleExpand,
    /// 「此电脑」在新标签页 / 新窗口中打开。
    ThisPcOpenNewTab,
    /// 「此电脑」行的「显示更多选项」：沿用经典 Win32 导航菜单。
    ThisPcRowMoreOptions,
    /// 导航窗格单文件夹行的右键命令：把内容页的菜单项绑定到该文件夹。
    ///
    /// 内容页菜单的 `MenuCommand` 大多按当前选区执行；导航行指向的文件夹
    /// 通常不在当前列表里，也不一定被选中，所以用这层包装把目标一路带到执行处。
    FolderTarget {
        item: cabin_core::EntryId,
        action: Box<MenuCommand>,
    },
    HomeFileOpen(PathBuf),
    HomeFileShowInFolder(PathBuf),
    HomeFileRemove(PathBuf),
    HomeFileProperties(PathBuf),
    ColumnAutoFit { column: ColumnId },
    ColumnAutoFitAll,
    ToggleColumn(cabin_shell_win::ColumnChoice),
    /// 列筛选菜单里切换一个桶。点完菜单不关闭，可以连续勾选。
    ColumnFilterToggle { column: ColumnId, label: String },
    TransferPlace { mode: ClipMode, path: PathBuf },
    TransferPick(ClipMode),
    ThisPcOpen(cabin_core::EntryId),
    ThisPcNewWindow(cabin_core::EntryId),
    ThisPcTogglePin(cabin_core::EntryId),
    ThisPcProperties(cabin_core::EntryId),
    ThisPcMoreOptions(cabin_core::EntryId),
    ThisPcBackgroundMoreOptions,
    ThisPcOrder(cabin_core::this_pc::ThisPcOrder),
    ThisPcRefresh,
    ThisPcSystemProperties,
    ThisPcDisplaySettings,
    ThisPcPersonalization,
    ThisPcRowRefresh,
    ThisPcRowSystemProperties,
    ThisPcRowComputerManagement,
    ThisPcRowNetworkPlace,
    ThisPcRowMapDrive,
    ThisPcDisconnect(char),
    RecentOpen(PathBuf),
    RecentClear,
    AddressHistoryOpen(cabin_core::EntryId),
    SearchScope(SearchScope),
    SearchFolders,
    SearchRefine,
    SearchRelevance,
    RightDrop {
        items: Vec<cabin_core::EntryId>,
        dest: cabin_core::EntryId,
        action: RightDropAction,
    },
    /// 只关闭菜单（右键拖入菜单的「取消」行）。
    Dismiss,
}

impl MenuCommand {
    /// 执行后菜单是否保持打开（目前只有列筛选的多选切换）。
    pub fn keeps_open(&self) -> bool {
        matches!(self, Self::ColumnFilterToggle { .. })
    }
}

/// 菜单行左侧的位图图标（PNG 字节，来自 `cached_icon.png`）。
///
/// 与图标字体码位不同，应用图标 / 扩展自带的菜单位图是任意多色位图，只能走这个字段。
/// `Debug` 只报字节数，测试失败时不至于打印一整屏 PNG。
#[derive(Clone, PartialEq, Eq)]
pub struct MenuImage(Arc<[u8]>);

impl MenuImage {
    pub fn new(png: Arc<[u8]>) -> Self {
        Self(png)
    }

    pub fn png(&self) -> &Arc<[u8]> {
        &self.0
    }
}

impl fmt::Debug for MenuImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MenuImage({} bytes)", self.0.len())
    }
}

/// 一条可点的菜单项。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub label: String,
    /// 图标字体里的码位；与 `mark` / `image` 互斥（有标记时不画命令图标）。
    pub glyph: Option<char>,
    /// 位图图标（应用 / 扩展自带）；`mark` 优先于它，它优先于 `glyph`。
    pub image: Option<MenuImage>,
    /// 顶部横排命令仍各占一个逻辑索引，键盘与指针共用执行路径。
    pub toolbar: bool,
    pub mark: MenuMark,
    pub enabled: bool,
    pub command: Option<MenuCommand>,
    /// 右侧的快捷键提示（原生「属性」显示 `Alt+Enter`）。
    pub shortcut: Option<String>,
    /// 非空表示这一项是子菜单的入口，`command` 不再使用。
    pub children: Vec<MenuRow>,
    /// 内置项的身份：用户在「自定义菜单」里隐藏它时按这个过滤。Shell 扩展项与
    /// 动态生成的行（SendTo 项、最近记录等）没有身份，始终可见。
    pub menu_id: Option<MenuItemId>,
}

/// 菜单里的一行：要么是分隔线，要么是菜单项。
#[derive(Clone, Debug, PartialEq)]
pub enum MenuRow {
    Separator,
    Item(MenuItem),
}

/// 菜单里的显示文案：翻译后去掉末尾省略号。
///
/// Win11 弹层按现代菜单风格不在命令末尾画「…」；「设置…」「选择列…」这类原文
/// （以及它们的英文译文）都带省略号，集中在构造处去掉，调用点仍可用原文做词典键。
pub(crate) fn menu_label(label: impl Into<String>) -> String {
    let key = label.into();
    strip_trailing_ellipsis(tr(&key)).to_owned()
}

/// 去掉末尾的 `…` / `...`（含重复与尾随空白）；中间的省略号（「…等 N 项」）保留。
fn strip_trailing_ellipsis(text: &str) -> &str {
    let mut text = text.trim_end();
    loop {
        if let Some(rest) = text.strip_suffix('…') {
            text = rest.trim_end();
        } else if let Some(rest) = text.strip_suffix("...") {
            text = rest.trim_end();
        } else {
            return text;
        }
    }
}

impl MenuRow {
    pub fn item(label: impl Into<String>, command: MenuCommand) -> Self {
        Self::Item(MenuItem {
            // 菜单标签只在渲染时被读，翻译放在构造处，调用点不必每处都包一层。
            // 中文原文即键：动态内容（文件名、SendTo 项）查不到译文，原样返回。
            label: menu_label(label),
            glyph: None,
            image: None,
            toolbar: false,
            mark: MenuMark::None,
            enabled: true,
            command: Some(command),
            shortcut: None,
            children: Vec::new(),
            menu_id: None,
        })
    }

    pub fn submenu(label: impl Into<String>, children: Vec<MenuRow>) -> Self {
        Self::Item(MenuItem {
            label: menu_label(label),
            glyph: None,
            image: None,
            toolbar: false,
            mark: MenuMark::None,
            enabled: true,
            command: None,
            shortcut: None,
            children,
            menu_id: None,
        })
    }

    pub fn separator() -> Self {
        Self::Separator
    }

    /// 用在需要反馈读取状态或空列表的菜单里。
    pub fn status(label: impl Into<String>) -> Self {
        Self::Item(MenuItem {
            label: menu_label(label),
            glyph: None,
            image: None,
            toolbar: false,
            mark: MenuMark::None,
            enabled: false,
            command: None,
            shortcut: None,
            children: Vec::new(),
            menu_id: None,
        })
    }

    /// 给内置菜单项打身份，供 `filter_hidden_items` 按用户隐藏清单过滤。
    pub fn menu_id(mut self, id: MenuItemId) -> Self {
        if let Self::Item(item) = &mut self {
            item.menu_id = Some(id);
        }
        self
    }

    pub fn in_toolbar(&self) -> bool {
        matches!(self, Self::Item(item) if item.toolbar)
    }

    /// 给菜单项挂图标（图标字体码位）。
    pub fn glyph(mut self, glyph: char) -> Self {
        if let Self::Item(item) = &mut self {
            item.glyph = Some(glyph);
        }
        self
    }

    /// 给菜单项挂位图图标（PNG 字节）。标记与码位图标仍按各自优先级覆盖它。
    pub fn image(mut self, png: Arc<[u8]>) -> Self {
        if let Self::Item(item) = &mut self {
            item.image = Some(MenuImage::new(png));
        }
        self
    }

    /// 勾选 / 单选标记。标记优先于图标。
    pub fn mark(mut self, mark: MenuMark) -> Self {
        if let Self::Item(item) = &mut self {
            item.mark = mark;
        }
        self
    }

    /// 条件勾选：`on == false` 时保持无标记。
    pub fn checked(self, on: bool) -> Self {
        if on {
            self.mark(MenuMark::Check)
        } else {
            self
        }
    }

    /// 条件单选：排序键 / 升降序这类「一组里只有一个」的项。
    pub fn radio(self, on: bool) -> Self {
        if on {
            self.mark(MenuMark::Radio)
        } else {
            self
        }
    }

    /// 右侧快捷键提示（只影响排版，不参与点击）。
    pub fn shortcut(mut self, text: impl Into<String>) -> Self {
        if let Self::Item(item) = &mut self {
            item.shortcut = Some(text.into());
        }
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        if let Self::Item(item) = &mut self {
            item.enabled = enabled;
        }
        self
    }
}

/// 文本在给定字号下的宽度（DIP）。
///
/// 菜单排版必须和 `TextBlock` 的实际字形宽度一致：估算公式（ASCII 0.55 字宽、其余全角）
/// 在中文或比例字体下会偏窄，`STAR` 列只差几像素就会触发 `CharacterEllipsis`
/// （「命令面板」被截成「命令…」）。这里直接走 ui-kit 的 DirectWrite 度量；
/// 度量不可用时那边会退回同一套估算，调用方不用另外分支。
pub fn text_width(text: &str, font_size: f64, tokens: &Tokens) -> f64 {
    cabin_ui_kit::measure_text_width(text, font_size, tokens)
}

/// 子菜单入口右侧的箭头宽度（与图标同宽）。
fn chevron_width(tokens: &Tokens) -> f64 {
    tokens.menu_icon_size
}

/// 文字列额外留的宽度：DirectWrite 度量是小数，XAML 列宽取整后可能刚好差一点，
/// 让 `STAR` 文字列落到触发省略号的临界值以下。
const ROW_WIDTH_SLACK: f64 = 4.0;

/// 行首的占宽和网格列间距。只有标记与图标并排时，标记才单独占宽。
pub(crate) fn row_columns(tokens: &Tokens) -> (f64, f64) {
    if tokens.menu_mark_slot > 0.0 {
        // 主页没有快捷键，文字右侧的两段网格间距合计留一份图文间距。
        // 左侧只有一段，另一半由图标列末尾补足。
        let spacing = tokens.menu_icon_gap / 2.0;
        (tokens.menu_mark_slot + tokens.menu_icon_size + spacing, spacing)
    } else {
        (tokens.menu_icon_size, tokens.menu_icon_gap)
    }
}

fn row_fixed_width(tokens: &Tokens) -> f64 {
    // 四列网格的空列也占间距，测量和绘制必须使用同一份列宽。
    let (leading, spacing) = row_columns(tokens);
    leading + spacing * 3.0
}

/// 一行文字的完整内容宽（含折行余量，不含左右内边距 / 面板边距）。
fn row_content_width(item: &MenuItem, tokens: &Tokens) -> f64 {
    let mut width = row_fixed_width(tokens)
        + text_width(&item.label, tokens.menu_font_size, tokens);
    if let Some(shortcut) = &item.shortcut {
        width += text_width(shortcut, tokens.font_size_secondary, tokens);
    }
    if !item.children.is_empty() {
        width += chevron_width(tokens);
    }
    width + ROW_WIDTH_SLACK
}

/// 从菜单行里去掉用户隐藏的内置项，并收拢露出来的相邻 / 首尾分隔线。
///
/// 没有 `menu_id` 的行（Shell 扩展项、动态项、分隔线）不动；被隐藏项隔开的两条分隔线
/// 合为一条，开头 / 结尾不再留分隔线，避免出现空组或悬空的「自定义菜单」上方多一条线。
pub fn filter_hidden_items(rows: Vec<MenuRow>, hidden: &std::collections::BTreeSet<MenuItemId>) -> Vec<MenuRow> {
    if hidden.is_empty() {
        return rows;
    }
    let mut out: Vec<MenuRow> = Vec::with_capacity(rows.len());
    for row in rows {
        let is_separator = matches!(row, MenuRow::Separator);
        if let MenuRow::Item(item) = &row {
            if item.menu_id.is_some_and(|id| hidden.contains(&id)) {
                continue;
            }
        }
        if is_separator
            && (out.is_empty() || matches!(out.last(), Some(MenuRow::Separator)))
        {
            continue;
        }
        out.push(row);
    }
    if matches!(out.last(), Some(MenuRow::Separator)) {
        out.pop();
    }
    out
}

/// 测量面板和分配行宽时共用边框与内边距。
fn panel_insets(tokens: &Tokens) -> f64 {
    (tokens.hairline_width + tokens.menu_padding + tokens.menu_item_padding) * 2.0
}

/// 面板外宽换算成行内 `Grid` 的可用宽度。
pub fn grid_width(panel_width: f64, tokens: &Tokens) -> f64 {
    (panel_width - panel_insets(tokens)).max(0.0)
}

/// 这一项的标签一行放不下、需要折成两行显示。
pub fn label_wraps(item: &MenuItem, grid_width: f64, tokens: &Tokens) -> bool {
    !item.toolbar && row_content_width(item, tokens) > grid_width + 0.01
}

/// 一行占的高度（含分隔线上下留白）。
fn row_height(row: &MenuRow, grid_width: f64, tokens: &Tokens) -> f64 {
    match row {
        MenuRow::Separator => tokens.menu_separator_height,
        MenuRow::Item(item) if label_wraps(item, grid_width, tokens) => {
            tokens.menu_wrapped_item_height
        }
        MenuRow::Item(_) => tokens.menu_item_height,
    }
}

/// 横排的逻辑项共用一个高度；所有按钮都以同一行顶边为定位基准。
pub fn toolbar_height(tokens: &Tokens) -> f64 {
    tokens.menu_item_height + tokens.menu_icon_size + tokens.menu_padding
}

/// 面板内容区（不含四周 padding）到第 `index` 行顶部的距离。
///
/// 子菜单要贴着父项弹，靠的就是这个值；折行项按两行高度算，必须传面板的行内宽度
/// `grid_width`。
pub fn item_top(rows: &[MenuRow], index: usize, grid_width: f64, tokens: &Tokens) -> f64 {
    let count = rows.iter().take_while(|row| row.in_toolbar()).count();
    if index < count {
        return tokens.menu_padding;
    }
    let top = if count > 0 { toolbar_height(tokens) } else { 0.0 };
    tokens.menu_padding + top + rows[count..index.min(rows.len())].iter()
        .map(|row| row_height(row, grid_width, tokens)).sum::<f64>()
}

/// 给定宽度上限的面板尺寸：超过上限的长标签不再画省略号，改成行高按两行计。
pub fn panel_size_within(rows: &[MenuRow], tokens: &Tokens, max_width: f64) -> (f64, f64) {
    let mut widest = 0.0_f64;
    let mut toolbar_count = 0usize;
    let mut toolbar_item = 0.0_f64;
    for row in rows {
        let MenuRow::Item(item) = row else {
            continue;
        };
        if item.toolbar {
            // 横排按钮在等分的 `STAR` 列里，最宽的那枚决定每列下限。
            toolbar_count += 1;
            let label = text_width(&item.label, tokens.font_size_secondary, tokens);
            toolbar_item = toolbar_item.max(tokens.menu_icon_size).max(label);
            continue;
        }
        widest = widest.max(row_content_width(item, tokens));
    }
    widest = widest.max(toolbar_item * toolbar_count as f64 + ROW_WIDTH_SLACK);
    let upper = max_width.min(tokens.menu_max_width).max(0.0);
    let lower = tokens.menu_min_width.min(upper);
    let width = (widest + panel_insets(tokens)).clamp(lower, upper);
    let grid = grid_width(width, tokens);
    let height = item_top(rows, rows.len(), grid, tokens) + tokens.menu_padding;
    (width, height)
}

/// 留出窗口边距。命令栏的下拉面板只用锚点以下的空间，较长的清单在面板内滚动。
pub fn fit_panel(
    size: (f64, f64),
    bounds: (f64, f64),
    dropdown_y: Option<f64>,
    tokens: &Tokens,
) -> (f64, f64) {
    let margin = tokens.menu_anchor_margin;
    let top = dropdown_y.unwrap_or(margin).max(margin);
    (
        size.0.min((bounds.0 - margin * 2.0).max(0.0)),
        size.1.min((bounds.1 - top - margin).max(0.0)),
    )
}

/// 返回下一个启用的项目，主菜单和子菜单共用相同的循环顺序。
pub fn step(rows: &[MenuRow], from: Option<usize>, forward: bool) -> Option<usize> {
    let count = rows.len();
    if count == 0 {
        return None;
    }
    let start = from.unwrap_or(if forward { count - 1 } else { 0 });
    (1..=count)
        .map(|offset| {
            if forward {
                (start + offset) % count
            } else {
                (start + count - offset) % count
            }
        })
        .find(|&index| matches!(&rows[index], MenuRow::Item(item) if item.enabled))
}

/// 面板左上角：优先贴在锚点右下方；右侧 / 下方放不下就翻到另一侧，最后夹进窗口。
///
/// `bounds` 是窗口客户区（DIP）。原生菜单在多显示器上会跨窗口，这里受自绘弹层限制，
/// 只保证「不跑出窗口」。
pub fn place(
    anchor: (f64, f64),
    size: (f64, f64),
    bounds: (f64, f64),
    tokens: &Tokens,
) -> (f64, f64) {
    let margin = tokens.menu_anchor_margin;
    let mut x = anchor.0;
    if x + size.0 > bounds.0 - margin {
        x = anchor.0 - size.0;
    }
    let mut y = anchor.1;
    if y + size.1 > bounds.1 - margin {
        y = anchor.1 - size.1;
    }
    let max_x = (bounds.0 - size.0 - margin).max(margin);
    let max_y = (bounds.1 - size.1 - margin).max(margin);
    (x.clamp(margin, max_x), y.clamp(margin, max_y))
}

/// 子菜单面板左上角：贴父面板右边缘、与父项**当前可见的**顶部对齐。
///
/// `parent_scroll` 是父面板内容区已经纵向上滚的距离。菜单过长被窗口夹矮后，父项在
/// 屏幕上的纵坐标是 `item_top - parent_scroll`——不减掉它，菜单一滚动子菜单就会算到
/// 窗口底边、被 `place` 夹成固定最下方，而不是贴在带右箭头的父项旁边。
// 参数是彼此独立的坐标与面板尺寸，凑成结构体反而让每个调用点多一层构造。
#[allow(clippy::too_many_arguments)]
pub fn submenu_place(
    parent: (f64, f64),
    parent_width: f64,
    parent_grid_width: f64,
    rows: &[MenuRow],
    index: usize,
    parent_scroll: f64,
    size: (f64, f64),
    bounds: (f64, f64),
    tokens: &Tokens,
) -> (f64, f64) {
    let anchor = (
        parent.0 + parent_width - tokens.menu_submenu_overlap,
        parent.1 + item_top(rows, index, parent_grid_width, tokens) - parent_scroll.max(0.0),
    );
    // 右侧放不下时翻到父面板左侧（原生同样会翻）。
    if anchor.0 + size.0 > bounds.0 - tokens.menu_anchor_margin {
        return place(
            (parent.0 - size.0 + tokens.menu_submenu_overlap, anchor.1),
            size,
            bounds,
            tokens,
        );
    }
    place(anchor, size, bounds, tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::ThemeFamily;

    fn tokens() -> Tokens {
        Tokens::for_family(ThemeFamily::Win11)
    }

    /// 测试里按 token 上限量面板；运行期由弹层传入窗口可用宽度。
    fn panel_size(rows: &[MenuRow], tokens: &Tokens) -> (f64, f64) {
        panel_size_within(rows, tokens, tokens.menu_max_width)
    }

    fn sample_rows() -> Vec<MenuRow> {
        vec![
            MenuRow::item("打开", MenuCommand::Open).glyph('a'),
            MenuRow::separator(),
            MenuRow::item("剪切", MenuCommand::Clip(ClipMode::Cut)),
            MenuRow::submenu(
                "排序方式",
                vec![MenuRow::item("名称", MenuCommand::Sort(SortKey::Name))],
            ),
        ]
    }

    #[test]
    fn toolbar_keeps_distinct_commands_but_occupies_one_row() {
        let tokens = tokens();
        let mut rows = vec![MenuRow::item("复制", MenuCommand::CopyPath),
            MenuRow::item("删除", MenuCommand::Delete)];
        for row in &mut rows {
            if let MenuRow::Item(item) = row {
                item.toolbar = true;
            }
        }
        rows.extend([MenuRow::separator(), MenuRow::item("属性", MenuCommand::Properties)]);
        let grid = grid_width(tokens.menu_max_width, &tokens);
        assert_eq!(item_top(&rows, 1, grid, &tokens), tokens.menu_padding);
        assert_eq!(
            item_top(&rows, 2, grid, &tokens),
            tokens.menu_padding + toolbar_height(&tokens)
        );
        assert_eq!(panel_size(&rows, &tokens).1, tokens.menu_padding * 2.0
            + toolbar_height(&tokens) + tokens.menu_separator_height + tokens.menu_item_height);
        assert_eq!(step(&rows, Some(0), true), Some(1));
        assert_eq!(step(&rows, Some(1), true), Some(3));
    }

    #[test]
    fn hidden_builtin_items_are_removed_without_leaving_empty_separators() {
        let rows = vec![
            MenuRow::item("剪切", MenuCommand::Clip(ClipMode::Cut)).menu_id(MenuItemId::Cut),
            MenuRow::item("复制", MenuCommand::Clip(ClipMode::Copy)).menu_id(MenuItemId::Copy),
            MenuRow::separator(),
            MenuRow::item("发送到", MenuCommand::SendTo(0)).menu_id(MenuItemId::SendTo),
            MenuRow::separator(),
            MenuRow::item("复制路径", MenuCommand::CopyPath).menu_id(MenuItemId::CopyPath),
            MenuRow::separator(),
            MenuRow::item("自定义菜单", MenuCommand::CustomizeMenu),
        ];
        let hidden: std::collections::BTreeSet<MenuItemId> =
            [MenuItemId::Cut, MenuItemId::SendTo].into_iter().collect();
        let out = filter_hidden_items(rows, &hidden);
        let labels: Vec<&str> = out
            .iter()
            .filter_map(|row| match row {
                MenuRow::Item(item) => Some(item.label.as_str()),
                MenuRow::Separator => None,
            })
            .collect();
        assert_eq!(labels, vec!["复制", "复制路径", "自定义菜单"]);
        assert_eq!(
            out.iter().filter(|row| matches!(row, MenuRow::Separator)).count(),
            2,
            "分隔线收拢后不应出现相邻或末尾的分隔线"
        );
        // 全隐藏内置项时，没有身份的自定义入口仍保留且不带悬空分隔线。
        let hidden: std::collections::BTreeSet<MenuItemId> =
            MenuItemId::ITEM_ALL.into_iter().collect();
        let rows = vec![
            MenuRow::item("剪切", MenuCommand::CopyPath).menu_id(MenuItemId::Cut),
            MenuRow::separator(),
            MenuRow::item("自定义菜单", MenuCommand::CustomizeMenu),
            MenuRow::separator(),
        ];
        let out = filter_hidden_items(rows, &hidden);
        assert_eq!(out.len(), 1);
        assert!(matches!(&out[0], MenuRow::Item(item) if item.label == "自定义菜单"));
    }

    #[test]
    fn panel_height_sums_items_and_separators() {
        let tokens = tokens();
        let (_, height) = panel_size(&sample_rows(), &tokens);
        let expected = tokens.menu_padding * 2.0
            + tokens.menu_item_height * 3.0
            + tokens.menu_separator_height;
        assert!((height - expected).abs() < 0.001, "{height} != {expected}");
    }

    #[test]
    fn width_clamps_between_tokens() {
        let tokens = tokens();
        let narrow = vec![MenuRow::item("A", MenuCommand::Open)];
        let (width, _) = panel_size(&narrow, &tokens);
        assert!((width - tokens.menu_min_width).abs() < 0.001);

        let long = vec![MenuRow::item("很长很长".repeat(40), MenuCommand::Open)];
        let (width, _) = panel_size(&long, &tokens);
        assert!((width - tokens.menu_max_width).abs() < 0.001);
    }

    #[test]
    fn submenu_entry_reserves_chevron_space() {
        let tokens = tokens();
        // 标签要足够长，让两边都越过最小宽度，否则都会被夹到 200、看不出差别。
        let label = "排序方式与分组依据的完整设置入口";
        let flat = vec![MenuRow::item(label, MenuCommand::Open)];
        let nested = vec![MenuRow::submenu(
            label,
            vec![MenuRow::item("名称", MenuCommand::Sort(SortKey::Name))],
        )];
        let (flat_width, _) = panel_size(&flat, &tokens);
        let (nested_width, _) = panel_size(&nested, &tokens);
        // 三段列间距两边都有，子菜单入口多占的只有箭头列本身。
        assert!(
            (nested_width - flat_width - chevron_width(&tokens)).abs() < 0.001,
            "{nested_width} - {flat_width}"
        );
    }

    #[test]
    fn menu_labels_drop_trailing_ellipsis() {
        assert_eq!(strip_trailing_ellipsis("设置…"), "设置");
        assert_eq!(strip_trailing_ellipsis("更多排序键… "), "更多排序键");
        assert_eq!(strip_trailing_ellipsis("Settings..."), "Settings");
        assert_eq!(strip_trailing_ellipsis("…等 3 项"), "…等 3 项");
        let MenuRow::Item(item) = MenuRow::item("设置…", MenuCommand::Open) else {
            panic!("应当是菜单项");
        };
        assert!(!item.label.is_empty());
        assert!(!item.label.ends_with('…'));
        assert!(!item.label.ends_with("..."));
    }

    #[test]
    fn panel_keeps_shortcut_rows_from_ellipsizing_the_label() {
        let tokens = tokens();
        // 截图里的两处：带快捷键的「命令面板」和 9 字标签「从快速访问取消固定」。
        for (label, shortcut) in [
            ("命令面板", Some("Ctrl+Shift+P")),
            ("从快速访问取消固定", None),
        ] {
            let mut row = MenuRow::item(label, MenuCommand::Open);
            if let Some(shortcut) = shortcut {
                row = row.shortcut(shortcut);
            }
            let rows = vec![row];
            let (width, _) = panel_size(&rows, &tokens);
            let shortcut_width = shortcut
                .map_or(0.0, |text| text_width(text, tokens.font_size_secondary, &tokens));
            let label_room = width
                - tokens.hairline_width * 2.0
                - tokens.menu_padding * 2.0
                - tokens.menu_item_padding * 2.0
                - row_fixed_width(&tokens)
                - shortcut_width;
            let needed = text_width(label, tokens.menu_font_size, &tokens);
            assert!(label_room >= needed, "{label}: {label_room} < {needed}");
        }
    }

    #[test]
    fn shortcut_hint_widens_the_panel() {
        let tokens = tokens();
        let label = "打开当前文件夹的属性对话框";
        let plain = vec![MenuRow::item(label, MenuCommand::Properties)];
        let hinted = vec![
            MenuRow::item(label, MenuCommand::Properties).shortcut("Alt+Enter"),
        ];
        let (plain_width, _) = panel_size(&plain, &tokens);
        let (hint_width, _) = panel_size(&hinted, &tokens);
        assert!(hint_width > plain_width, "{hint_width} <= {plain_width}");
    }

    #[test]
    fn item_top_counts_padding_and_previous_rows() {
        let tokens = tokens();
        let rows = sample_rows();
        let third = item_top(&rows, 2, grid_width(tokens.menu_max_width, &tokens), &tokens);
        let expected = tokens.menu_padding + tokens.menu_item_height + tokens.menu_separator_height;
        assert!((third - expected).abs() < 0.001);
    }

    #[test]
    fn tall_dropdown_fits_below_its_anchor() {
        let tokens = tokens();
        let anchor = (16.0, 132.0);
        let bounds = (640.0, 400.0);
        let size = fit_panel((200.0, 960.0), bounds, Some(anchor.1), &tokens);
        let (_, y) = place(anchor, size, bounds, &tokens);
        assert_eq!(y, anchor.1);
        assert_eq!(y + size.1, bounds.1 - tokens.menu_anchor_margin);
    }

    #[test]
    fn menu_keyboard_skips_disabled_items_and_separators() {
        let rows = vec![
            MenuRow::item("A", MenuCommand::Open),
            MenuRow::separator(),
            MenuRow::item("B", MenuCommand::Open).enabled(false),
            MenuRow::item("C", MenuCommand::Open),
        ];
        assert_eq!(step(&rows, None, true), Some(0));
        assert_eq!(step(&rows, Some(0), true), Some(3));
        assert_eq!(step(&rows, Some(3), true), Some(0));
        assert_eq!(step(&rows, Some(0), false), Some(3));
    }

    #[test]
    fn place_flips_when_menu_would_leave_the_window() {
        let tokens = tokens();
        let size = (200.0, 300.0);
        let bounds = (800.0, 600.0);
        // 右下角：翻到锚点左侧 + 上方。
        let (x, y) = place((790.0, 590.0), size, bounds, &tokens);
        assert!(x + size.0 <= bounds.0, "x={x}");
        assert!(y + size.1 <= bounds.1, "y={y}");
        // 正常位置：贴着锚点。
        assert_eq!(place((100.0, 100.0), size, bounds, &tokens), (100.0, 100.0));
        // 比窗口还大的菜单：夹到左上留白处，不出现负坐标。
        let huge = (2000.0, 2000.0);
        let (x, y) = place((10.0, 10.0), huge, bounds, &tokens);
        assert!(x >= tokens.menu_anchor_margin && y >= tokens.menu_anchor_margin);
    }

    #[test]
    fn submenu_opens_to_the_right_and_flips_when_needed() {
        let tokens = tokens();
        let rows = sample_rows();
        let bounds = (800.0, 600.0);
        let parent = (100.0, 100.0);
        let (w, _) = panel_size(&rows, &tokens);
        let sub_size = (180.0, 120.0);
        let parent_grid = grid_width(w, &tokens);
        let (x, y) = submenu_place(parent, w, parent_grid, &rows, 3, 0.0, sub_size, bounds, &tokens);
        assert!(x > parent.0 + w / 2.0, "子菜单应在父面板右侧：{x}");
        assert!(y >= parent.1);

        // 父面板贴右边缘时，子菜单翻到左侧。
        let edge_parent = (bounds.0 - w - 8.0, 100.0);
        let (x, _) = submenu_place(edge_parent, w, parent_grid, &rows, 3, 0.0, sub_size, bounds, &tokens);
        assert!(x < edge_parent.0, "子菜单应翻到左侧：{x}");
    }

    /// 父菜单滚到底时，子菜单仍要贴在父项旁边，而不是按未滚动的坐标落到窗口底边。
    #[test]
    fn submenu_tracks_the_scrolled_parent_row_instead_of_sticking_to_the_bottom() {
        let tokens = tokens();
        let mut rows: Vec<MenuRow> = (0..24)
            .map(|index| MenuRow::item(format!("项目 {index}"), MenuCommand::Open))
            .collect();
        rows[20] = MenuRow::submenu(
            "安装",
            vec![MenuRow::item("安装字体", MenuCommand::Open)],
        );
        let bounds = (800.0, 600.0);
        let parent = (100.0, 100.0);
        let (panel_width, panel_height) = panel_size(&rows, &tokens);
        let grid = grid_width(panel_width, &tokens);
        let sub_size = (180.0, 80.0);
        // 24 行远高于 600 的窗口：面板被夹矮后必须滚动 `max_scroll` 才看得到靠下的父项。
        let visible = bounds.1 - parent.1 - tokens.menu_anchor_margin;
        let max_scroll = (panel_height - visible).max(0.0);
        assert!(max_scroll > 0.0, "该菜单应当需要滚动：{panel_height} vs {visible}");
        let row_top = item_top(&rows, 20, grid, &tokens);
        let (_, y) = submenu_place(
            parent,
            panel_width,
            grid,
            &rows,
            20,
            max_scroll,
            sub_size,
            bounds,
            &tokens,
        );
        let expected = parent.1 + row_top - max_scroll;
        assert!((y - expected).abs() < 0.001, "子菜单应贴在父项旁：y={y}, expected={expected}");
        // 不扣滚动偏移时，同一个父项会落到窗口底边被夹住（旧行为）。
        let (_, unscrolled) = submenu_place(
            parent,
            panel_width,
            grid,
            &rows,
            20,
            0.0,
            sub_size,
            bounds,
            &tokens,
        );
        assert_eq!(
            unscrolled,
            bounds.1 - sub_size.1 - tokens.menu_anchor_margin,
            "旧算式确实会被夹到最下方"
        );
        assert!(y < unscrolled - 1.0, "修正后子菜单应跟着父项上移：y={y}");
    }

    #[test]
    fn long_labels_wrap_to_two_lines_instead_of_ellipsis() {
        let tokens = tokens();
        let rows = vec![MenuRow::item("很长的菜单标签".repeat(10), MenuCommand::Open)];
        let (width, height) = panel_size(&rows, &tokens);
        assert!((width - tokens.menu_max_width).abs() < 0.001, "width={width}");
        let MenuRow::Item(item) = &rows[0] else {
            panic!("应当是菜单项");
        };
        let grid = grid_width(width, &tokens);
        assert!(label_wraps(item, grid, &tokens));
        let expected = tokens.menu_padding * 2.0 + tokens.menu_wrapped_item_height;
        assert!((height - expected).abs() < 0.001, "height={height}");
    }

    #[test]
    fn narrow_panel_wraps_labels_that_no_longer_fit() {
        let tokens = tokens();
        let rows = vec![MenuRow::item("从快速访问取消固定", MenuCommand::Open)];
        let (normal_width, normal_height) = panel_size(&rows, &tokens);
        assert!(normal_width > 200.0);
        let expected = tokens.menu_padding * 2.0 + tokens.menu_item_height;
        assert!((normal_height - expected).abs() < 0.001);

        // 窗口只剩 150 DIP：一行放不下时行高切到两行，而不是画省略号截掉。
        let (width, height) = panel_size_within(&rows, &tokens, 150.0);
        assert!((width - 150.0).abs() < 0.001, "width={width}");
        let MenuRow::Item(item) = &rows[0] else {
            panic!("应当是菜单项");
        };
        assert!(label_wraps(item, grid_width(width, &tokens), &tokens));
        let wrapped = tokens.menu_padding * 2.0 + tokens.menu_wrapped_item_height;
        assert!((height - wrapped).abs() < 0.001, "height={height}");
    }
}

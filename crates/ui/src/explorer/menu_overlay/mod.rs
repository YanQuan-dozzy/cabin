//! Win11 自绘弹层菜单：状态、命令、行清单与视图。
//!
//! 原生 24H2 的条目右键菜单与命令栏下拉都是 XAML `MenuFlyout`：圆角浮层、32px 行高、图标列、
//! 勾选标记、子菜单。0.108 的 `Menu` 只能挂在元素上由框架自己弹——行是虚拟化的，右键会
//! 先改选择再整行重建，挂上去的浮出会被换掉；命令栏按钮的 `on_click` 又不带坐标。
//! 所以弹层自己画：`crate::menu` 管数据与几何，这里管状态、命令与视图。
//! 文件夹背景菜单同样走弹层（`background_menu_rows`）；回收站、虚拟位置与「显示更多选项」
//! 交给 Win32 菜单（`show_*_menu`）。Win10 观感共用同一套弹层，配色与尺码跟随 tokens。
use super::*;

use cabin_core::menu::{ShellEntry, ShellEntryKind};
use cabin_core::settings::{MenuStyle, MenuItemId};
use cabin_shell_win::NewItemKind;
use crate::explorer::tools::is_start_pinnable;

use crate::menu::{MenuCommand, MenuMark, MenuRow};

/// 菜单样式是否使用自绘弹层；观感（`family`）只决定 tokens 配色与尺码。
pub(in crate::explorer) fn overlay_menus_for(family: ThemeFamily, style: MenuStyle) -> bool {
    let _ = family;
    style == MenuStyle::Win11
}

/// Win11 网络菜单的精简命令集。Win10 保留经典命令集，弹窗外观服从文件夹菜单样式。
pub(in crate::explorer) fn network_overlay_for(family: ThemeFamily, style: MenuStyle, extended: bool) -> bool {
    family.is_win11() && overlay_menus_for(family, style) && !extended
}

/// 悬停展开子菜单的停顿。原生 24H2 约 200–300 ms；取中间值，慢手不误触、快手不觉得卡。
const HOVER_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

/// 排序方向的「递增 / 递减」两行：方向是单选，当前方向带圆点。
pub(in crate::explorer) fn direction_rows(spec: SortSpec) -> [MenuRow; 2] {
    [
        MenuRow::item("递增", MenuCommand::SortDirection(SortDirection::Ascending))
            .radio(spec.direction == SortDirection::Ascending),
        MenuRow::item("递减", MenuCommand::SortDirection(SortDirection::Descending))
            .radio(spec.direction == SortDirection::Descending),
    ]
}

/// 「固定 / 取消固定」两种文案。导航右键与条目右键用同一套说法（原生 24H2 也一致）。
pub(in crate::explorer) fn pin_label(pinned: bool) -> &'static str {
    if pinned {
        tr("从快速访问取消固定")
    } else {
        tr("固定到快速访问")
    }
}

/// 「发送到」子菜单的行清单：SendTo 文件夹的项 + 一条分隔线 + 驱动器。
///
/// 驱动器是原生 SendTo 末尾那一组：点它不是执行某个快捷方式，而是把选中项复制到盘根。
/// 纯数据、不碰 Shell，便于单测钉住「空表不出子菜单」「下标与候选顺序一致」。
pub(in crate::explorer) fn send_to_rows(
    entries: &[cabin_shell_win::SendToEntry],
    drives: &[String],
    excluded_drives: usize,
) -> Vec<MenuRow> {
    let mut rows: Vec<MenuRow> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| MenuRow::item(entry.label.clone(), MenuCommand::SendTo(index)))
        .collect();
    if !rows.is_empty() && !drives.is_empty() {
        rows.push(MenuRow::separator());
    }
    rows.extend(
        drives
            .iter()
            .enumerate()
            .map(|(index, label)| MenuRow::item(label.clone(), MenuCommand::SendToDrive(index))),
    );
    // 有盘符被排除时才解释一句：原生不列网络盘 / 光驱，但用户看不到它们容易以为漏了。
    // 这行不可点，也不参与索引，所以不会影响 `SendToDrive` 的下标。
    if excluded_drives > 0 {
        if !rows.is_empty() {
            rows.push(MenuRow::separator());
        }
        rows.push(MenuRow::status("网络盘与光驱不在这里"));
    }
    rows
}

/// 后退 / 前进历史下拉的一行文字。
///
/// 优先用离开时记下的标题：压缩包、MTP 这类虚拟位置没有文件系统路径可拼，
/// 标题是唯一能让人认出来的名字。标题为空（刚建标签、还没加载完）时按类型兜底。
pub(in crate::explorer) fn history_label(
    entry: &cabin_core::tab::HistoryEntry,
    home: &str,
) -> String {
    if let Some(search) = &entry.search {
        return format!("{} · {}", tr("搜索"), search.query);
    }
    if !entry.title.is_empty() {
        return entry.title.clone();
    }
    match &entry.location {
        EntryId::Home => home.to_string(),
        EntryId::Gallery => tr("图库").to_string(),
        EntryId::RecycleBin => tr("回收站").to_string(),
        EntryId::Network => tr("网络").to_string(),
        EntryId::ThisPc => tr("此电脑").to_string(),
        EntryId::Path(path) => path.to_string_lossy().into_owned(),
        EntryId::Pidl(_) | EntryId::FileId { .. } => tr("位置").to_string(),
    }
}
/// 命令栏的专用菜单还决定对齐方式和尺寸，右键菜单允许向上翻转。
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuPlacement {
    Context,
    Dropdown,
    RecycleMore,
    HomeView,
    ThisPcBackground,
    ThisPcDrive,
    NetworkComputer,
    NetworkBackground,
    NetworkNavigation,
}

/// 改变选择或目录时重建浮层。
/// 只存**几何与数据**，视图每次渲染时按 `rows` 重建；这样换目录 / 选中变化不会把菜单
/// 变成一个指向旧数据的面板（Win32 菜单是模态的，不存在这个问题）。
pub(in crate::explorer) struct OpenMenu {
    /// 锚点：右键是光标位置，命令栏下拉是按钮位置（DIP，窗口坐标）。
    pub(in crate::explorer) anchor: (f64, f64),
    placement: MenuPlacement,
    crumb_load: Option<CrumbMenuLoad>,
    pub(in crate::explorer) rows: Vec<MenuRow>,
    row_focus: Vec<ElementRef<Border>>,
    /// 主面板的纵向滚动跟踪：子菜单要贴着**当前可见**的父项，而不是按未滚动的内容坐标算。
    ///
    /// 菜单被窗口夹矮后是带原生滚动条的；`ScrollViewportTracker` 在滚动事件里同步采样
    /// 偏移，悬停展开二级时读到的就是当前滚动量。
    scroll: ScrollViewportTracker,
    /// 主面板自己的 `ScrollViewer`（子菜单面板不挂，避免两个滚动条抢同一个引用）。
    scroll_ref: ElementRef<ScrollViewer>,
    /// 保活滚动观察；丢弃时观察随之撤销。
    _scroll_observation: ElementObservation,
    /// 主面板上悬停的菜单项下标。
    pub(in crate::explorer) hover: Option<usize>,
    /// 展开的子菜单属于主面板的哪一项。
    pub(in crate::explorer) sub: Option<usize>,
    /// 子菜单里悬停的项。
    pub(in crate::explorer) sub_hover: Option<usize>,
    /// 悬停展开子菜单的定时器。
    ///
    /// 原生菜单在指针停住 200–300 ms 后才弹二级：直接跟着悬停展开，扫过一行就会
    /// 连带弹出整棵子树。换行 / 移出时掉落即取消（`ComponentTimer` 的 Drop 语义）。
    hover_timer: Option<ComponentTimer>,
    /// 指针在主面板 / 子菜单上按下的项。
    ///
    /// 只有「在同一项上按下再松开」才算点选：右键菜单是在**按下**时弹出来的，紧接着的
    /// 那次松开会落在光标下面的第一项上，不挡住就会误执行第一条命令。
    pub(in crate::explorer) pressed: Option<usize>,
    pub(in crate::explorer) sub_pressed: Option<usize>,
    /// 一步模式的后台枚举轮次：结果回来时只更新还挂着同一轮次的这一张弹层。
    pub(in crate::explorer) shell_load: Option<u64>,
    /// 导航窗格行或「此电脑」磁盘格子所指的单一路径。
    ///
    /// 行本身仍与内容页共用同一份构造（命令按选区编写），点选时统一包成
    /// `MenuCommand::FolderTarget` 执行，不依赖当前选区或当前目录。
    pub(in crate::explorer) target: Option<EntryId>,
}

struct CrumbMenuLoad {
    request: Arc<()>,
    cancel: CancelToken,
    task: ComponentTask,
}

impl Drop for CrumbMenuLoad {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.cancel();
    }
}

impl OpenMenu {
    /// 仅「此电脑」上弹出菜单的那块盘保留细焦点框。
    pub(in crate::explorer) fn targets_drive(&self, item: &EntryId) -> bool {
        self.placement == MenuPlacement::ThisPcDrive && self.target.as_ref() == Some(item)
    }

    pub(in crate::explorer) fn new(anchor: (f64, f64), rows: Vec<MenuRow>) -> Self {
        let row_focus = rows.iter().map(|_| ElementRef::new()).collect();
        let scroll = ScrollViewportTracker::new([0.0, 0.0]);
        let scroll_ref = ElementRef::new();
        let _scroll_observation = scroll_ref.track_scroll_viewport(scroll.clone());
        Self {
            anchor,
            placement: MenuPlacement::Context,
            crumb_load: None,
            rows,
            row_focus,
            scroll,
            scroll_ref,
            _scroll_observation,
            hover: None,
            sub: None,
            sub_hover: None,
            hover_timer: None,
            pressed: None,
            sub_pressed: None,
            shell_load: None,
            target: None,
        }
    }

    pub(in crate::explorer) fn is_recycle_more(&self) -> bool {
        self.placement == MenuPlacement::RecycleMore
    }

    pub(in crate::explorer) fn loading_crumbs(
        anchor: (f64, f64),
        request: Arc<()>,
        cancel: CancelToken,
        task: ComponentTask,
    ) -> Self {
        let mut menu = Self::new(anchor, vec![MenuRow::status("正在读取文件夹…")]);
        menu.placement = MenuPlacement::Dropdown;
        menu.crumb_load = Some(CrumbMenuLoad { request, cancel, task });
        menu
    }

    pub(in crate::explorer) fn set_crumbs(&mut self, request: &Arc<()>, rows: Vec<MenuRow>) {
        if self.crumb_load.as_ref().is_some_and(|load| Arc::ptr_eq(&load.request, request)) {
            let mut ready = Self::new(self.anchor, rows);
            ready.placement = MenuPlacement::Dropdown;
            *self = ready;
        }
    }

    pub(in crate::explorer) fn crumb_load_rejected(&self) -> bool {
        self.crumb_load.as_ref().is_some_and(|load| load.task.is_rejected())
    }

    /// 一步模式的后台结果到了：就地替换行，保留这张菜单仍打开的事实。
    ///
    /// 系统项只追加在原有行之后（或替换底部的「显示更多选项」），但首次背景菜单还可能补上
    /// 「新建」子菜单。下标可能整体后移，所以清掉悬停 / 按下状态，避免旧下标指到新行上。
    pub(in crate::explorer) fn set_rows(&mut self, rows: Vec<MenuRow>) {
        self.row_focus = rows.iter().map(|_| ElementRef::new()).collect();
        self.rows = rows;
        self.hover = None;
        self.sub = None;
        self.sub_hover = None;
        self.hover_timer = None;
        self.pressed = None;
        self.sub_pressed = None;
    }

    fn sub_rows(&self) -> Option<&[MenuRow]> {
        match self.rows.get(self.sub?)? {
            MenuRow::Item(item) => Some(&item.children),
            MenuRow::Separator => None,
        }
    }

    /// 主面板当前已经纵向上滚的距离（DIP）。还没采样到时按 0 算（新菜单在顶部）。
    pub(in crate::explorer) fn scroll_offset(&self) -> f64 {
        self.scroll.position().map_or(0.0, |offset| offset[1])
    }
}


mod commands;
mod context;
mod dropdowns;
mod events;
mod this_pc;
mod network;
mod view;


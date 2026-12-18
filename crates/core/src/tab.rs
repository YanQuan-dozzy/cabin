//! 标签页与导航历史。
//!
//! 这里没有任何 UI 概念：一个 `Tab` 就是"一个位置 + 一段历史 + 一套视图状态"。
//! Win10 profile 不显示标签条（靠开窗口），但模型层照样是标签——否则两套代码分叉。

use std::sync::Arc;

use crate::columns::ColumnFilters;
use crate::id::EntryId;
use crate::saved_search::SavedSearch;
use crate::sort::SortSpec;
use crate::view_mode::ViewMode;

/// 导航历史的上限。Explorer 的实际行为是逐条压栈、无上限，但无上限意味着大目录切一晚能吃掉
/// 几十 MB（每个 EntryId 都可能是一条长 PIDL）。200 条足够覆盖真实使用。
const HISTORY_LIMIT: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TabId(u64);

impl TabId {
    pub fn get(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for TabId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "tab#{}", self.0)
    }
}

/// 一条历史记录：位置 + 离开时的文件区视口与选区。
///
/// 原生 Explorer 后退 / 前进回到某个目录时会回到当时的滚动位置与选区；
/// `EntryId` 只有在那个目录的列表里才成立，所以选区按身份记，不存行号。
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    /// 结果页沿用浏览位置，另记可重放的查询，不把命中列表压进历史。
    pub search: Option<SavedSearch>,
    pub location: EntryId,
    /// 离开时这一层的显示名。
    ///
    /// 后退 / 前进下拉要按名字列历史；虚拟位置（压缩包、MTP）没有文件系统路径，
    /// 光靠 `EntryId` 拼不出人看得懂的文案，所以在每次离开时把标签标题记下来。
    pub title: String,
    /// 离开时的文件区偏移（XAML 逻辑像素）。
    pub scroll_offset: [f64; 2],
    /// 离开时选中的项。超过 1024 项时留空：整盘全选这类选区重复存进
    /// 200 条历史会把内存吃穿，恢复它也没有实际意义。
    pub selection: Vec<EntryId>,
}

/// 一条历史最多记住多少选中项。正常"打开文件夹前选中的几个"远小于这个数。
const HISTORY_SELECTION_LIMIT: usize = 1024;

impl HistoryEntry {
    fn new(location: EntryId, title: String) -> Self {
        Self {
            location,
            search: None,
            title,
            scroll_offset: [0.0; 2],
            selection: Vec::new(),
        }
    }
}

/// 后退/前进栈。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavigationHistory {
    current: Option<HistoryEntry>,
    back: Vec<HistoryEntry>,
    forward: Vec<HistoryEntry>,
}

impl NavigationHistory {
    pub fn new(location: EntryId) -> Self {
        Self {
            current: Some(HistoryEntry::new(location, String::new())),
            back: Vec::new(),
            forward: Vec::new(),
        }
    }

    pub fn current(&self) -> Option<&EntryId> {
        self.current.as_ref().map(|entry| &entry.location)
    }

    /// 当前层还没有标题（刚建标签、还没加载完）时补一个。
    /// 覆盖空标题，但不覆盖已经加载出来的标题。
    pub fn set_current_title(&mut self, title: &str) {
        if let Some(current) = &mut self.current {
            if current.title.is_empty() {
                current.title = title.to_string();
            }
        }
    }

    pub fn current_entry(&self) -> Option<&HistoryEntry> {
        self.current.as_ref()
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// 后退栈，**最近优先**。后退按钮右键下拉用它。
    pub fn back_entries(&self, limit: usize) -> Vec<&HistoryEntry> {
        self.back.iter().rev().take(limit).collect()
    }

    /// 前进栈，**最近优先**。前进按钮右键下拉用它。
    pub fn forward_entries(&self, limit: usize) -> Vec<&HistoryEntry> {
        self.forward.iter().rev().take(limit).collect()
    }

    /// 后退 / 前进的最大步数，用于夹住菜单下标。
    pub fn back_len(&self) -> usize {
        self.back.len()
    }

    pub fn forward_len(&self) -> usize {
        self.forward.len()
    }

    /// 本标签去过的位置，**最近优先**：后退栈倒序，再补前进栈正序。
    ///
    /// 地址栏右端下拉用它——原生按本窗口给候选，而不是全局最近访问。
    /// 当前目录不在两个栈里（导航时已推进后退栈），所以不会重复列出。
    pub fn visited(&self, limit: usize) -> Vec<&EntryId> {
        self.back
            .iter()
            .rev()
            .chain(self.forward.iter())
            // F4 只列浏览地址，结果页由前进、后退菜单负责。
            .filter(|entry| entry.search.is_none())
            .map(|entry| &entry.location)
            .take(limit)
            .collect()
    }

    /// 离开当前目录前更新它的视口、选区与标题，供后退 / 前进回来时恢复。
    pub fn remember_current(&mut self, scroll_offset: [f64; 2], selection: &[EntryId], title: &str) {
        let Some(current) = &mut self.current else {
            return;
        };
        current.scroll_offset = scroll_offset;
        current.title = title.to_string();
        current.selection = if selection.len() <= HISTORY_SELECTION_LIMIT {
            selection.to_vec()
        } else {
            Vec::new()
        };
    }

    /// 导航到新位置：当前项入后退栈，**清空前进栈**（与浏览器 / Explorer 一致）。
    pub fn navigate(&mut self, target: EntryId) {
        if let Some(current) = self.current.replace(HistoryEntry::new(target, String::new())) {
            self.back.push(current);
            if self.back.len() > HISTORY_LIMIT {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    pub fn go_back(&mut self) -> Option<&EntryId> {
        let target = self.back.pop()?;
        if let Some(current) = self.current.replace(target) {
            self.forward.push(current);
        }
        self.current()
    }

    pub fn go_forward(&mut self) -> Option<&EntryId> {
        let target = self.forward.pop()?;
        if let Some(current) = self.current.replace(target) {
            self.back.push(current);
        }
        self.current()
    }

    /// 一次后退到后退栈的第 `index` 项（0 = 前一个位置）。
    ///
    /// 中间经过的位置保持它们自己的视口与选区：调用方只需在**真正离开**当前位置时
    /// 记一次（`Tab::go_back_to` 负责），这里不能再逐层 `remember_current`，
    /// 否则会把当前目录的状态写进本来只是路过的历史项。
    pub fn go_back_to(&mut self, index: usize) -> Option<&EntryId> {
        if index >= self.back.len() {
            return None;
        }
        for _ in 0..=index {
            let target = self.back.pop()?;
            if let Some(current) = self.current.replace(target) {
                self.forward.push(current);
            }
        }
        self.current()
    }

    /// 一次前进到前进栈的第 `index` 项（0 = 下一个位置）。语义与 `go_back_to` 对称。
    pub fn go_forward_to(&mut self, index: usize) -> Option<&EntryId> {
        if index >= self.forward.len() {
            return None;
        }
        for _ in 0..=index {
            let target = self.forward.pop()?;
            if let Some(current) = self.current.replace(target) {
                self.back.push(current);
            }
        }
        self.current()
    }

    /// 刷新 / 重命名导致的位置变化：只替换当前项，**不产生历史**。
    /// 否则按 F5 五次，后退键就要按五次才回到上一个文件夹。
    /// 视口与选区仍在：刷新后应当留在原处。
    pub fn replace_current(&mut self, location: EntryId) {
        match &mut self.current {
            Some(current) => current.location = location,
            None => self.current = Some(HistoryEntry::new(location, String::new())),
        }
    }
}

/// 一个标签页的视图状态。切回来时要还原到"看起来一样"。
#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    pub mode: ViewMode,
    pub sort: SortSpec,
    /// 筛选属于此标签的当前目录，换位置时清空。
    pub column_filters: ColumnFilters,
    /// 文件区的位置以 XAML 逻辑像素保存，独立于同一目录中的其他标签。
    pub scroll_offset: [f64; 2],
    /// 会话恢复用的视口锚点（`scroll_offset` 的身份版本）。
    ///
    /// 像素偏移只在"这次枚举的顺序"里成立；记下顶端条目的 `EntryId` 后，下次启动
    /// 即使目录里增删了条目也能落回同一项附近。UI 在首屏内容到位后
    /// 把它换算成 `scroll_offset` 并清空；锚点已失效时同样清空并退回列表顶部。
    pub restore_anchor: Option<EntryId>,
    /// 锚点行内已经滚过的像素（`restore_anchor` 的配套余量）。
    pub restore_remainder: i32,
    /// 当前目录里被折叠的分组标题。按标签保存：同一目录开两个标签，
    /// 在 A 里折叠的组不该让 B 也收起（原生标签也是这样）。
    pub collapsed_groups: std::collections::HashSet<String>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            mode: ViewMode::Details,
            sort: SortSpec::default(),
            column_filters: ColumnFilters::default(),
            scroll_offset: [0.0; 2],
            restore_anchor: None,
            restore_remainder: 0,
            collapsed_groups: std::collections::HashSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub id: TabId,
    /// 与 `history.current()` 同步，冗余一份避免每次取三层引用。
    pub location: EntryId,
    pub history: NavigationHistory,
    pub view: ViewState,
    /// 标签标题（通常是文件夹显示名）。
    pub title: String,
    /// 加载状态，供状态栏与空态显示。
    pub status: TabStatus,
    /// 上次离开这个标签时选中的项（按身份记）。
    ///
    /// 切回来要还原成"看起来一样"：行号只在当时的列表里成立，所以存 `EntryId`。
    /// 同一标签换目录 / 后退会清空——旧目录的选择不该跟过去。
    pub selection: Vec<EntryId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabStatus {
    Idle,
    Loading,
    Loaded { count: usize },
    Failed(String),
}

impl Tab {
    fn new(id: TabId, location: EntryId, title: String) -> Self {
        let mut history = NavigationHistory::new(location.clone());
        history.set_current_title(&title);
        Self {
            id,
            history,
            location,
            view: ViewState::default(),
            title,
            status: TabStatus::Idle,
            selection: Vec::new(),
        }
    }

    /// 当前结果页的已提交查询。标签挂起后也可以读取。
    pub fn search(&self) -> Option<&SavedSearch> {
        self.history.current_entry()?.search.as_ref()
    }

    /// 一次搜索占一条历史。连续输入只替换条件，刷新同一查询也不清空前进栈。
    pub fn record_search(&mut self, search: SavedSearch) {
        if self.search().is_none() {
            self.history.remember_current(self.view.scroll_offset, &self.selection, &self.title);
            self.history.navigate(self.location.clone());
            self.history.set_current_title(&self.title);
        }
        if let Some(entry) = &mut self.history.current {
            entry.search = Some(search);
        }
    }

    /// 显式清空搜索时移除结果页，回到底下的浏览位置；历史已截断时保留当前位置。
    pub fn dismiss_search(&mut self) {
        if self.search().is_none() {
            return;
        }
        if self.history.back.last().is_some_and(|entry| {
            entry.location == self.location && entry.search.is_none()
        }) {
            self.history.current = self.history.back.pop();
        } else if let Some(entry) = &mut self.history.current {
            entry.search = None;
        }
    }

    pub fn navigate(&mut self, target: EntryId, title: impl Into<String>) {
        // 离开前先把视口、选区和标题记到历史项上，后退回来时才回得到原处。
        self.history
            .remember_current(self.view.scroll_offset, &self.selection, &self.title);
        self.location = target.clone();
        self.history.navigate(target);
        self.title = title.into();
        self.history.set_current_title(&self.title);
        self.view.column_filters.clear();
        // 分组标题属于旧目录，折叠态不能跟到新目录。
        self.view.collapsed_groups.clear();
        // 同一个标签换目录，旧目录的滚动位置与选择都不再有意义。
        self.view.scroll_offset = [0.0; 2];
        self.view.restore_anchor = None;
        self.view.restore_remainder = 0;
        self.selection.clear();
        self.status = TabStatus::Loading;
    }

    pub fn go_back(&mut self) -> Option<&EntryId> {
        if !self.history.can_go_back() {
            return None;
        }
        self.history
            .remember_current(self.view.scroll_offset, &self.selection, &self.title);
        self.history.go_back()?;
        let entry = self.history.current_entry()?.clone();
        self.apply_history_entry(entry);
        Some(&self.location)
    }

    pub fn go_forward(&mut self) -> Option<&EntryId> {
        if !self.history.can_go_forward() {
            return None;
        }
        self.history
            .remember_current(self.view.scroll_offset, &self.selection, &self.title);
        self.history.go_forward()?;
        let entry = self.history.current_entry()?.clone();
        self.apply_history_entry(entry);
        Some(&self.location)
    }

    /// 后退按钮右键菜单：一次后退多步。语义同 `go_back`，只是跨过中间项。
    pub fn go_back_to(&mut self, index: usize) -> Option<&EntryId> {
        if index >= self.history.back_len() {
            return None;
        }
        self.history
            .remember_current(self.view.scroll_offset, &self.selection, &self.title);
        self.history.go_back_to(index)?;
        let entry = self.history.current_entry()?.clone();
        self.apply_history_entry(entry);
        Some(&self.location)
    }

    pub fn go_forward_to(&mut self, index: usize) -> Option<&EntryId> {
        if index >= self.history.forward_len() {
            return None;
        }
        self.history
            .remember_current(self.view.scroll_offset, &self.selection, &self.title);
        self.history.go_forward_to(index)?;
        let entry = self.history.current_entry()?.clone();
        self.apply_history_entry(entry);
        Some(&self.location)
    }

    /// 回到历史记录里的位置：目录筛选与折叠态属于上一个目录，必须清掉；
    /// 视口和选区是这条记录自己的，原样恢复。
    fn apply_history_entry(&mut self, entry: HistoryEntry) {
        self.location = entry.location;
        if !entry.title.is_empty() {
            self.title = entry.title;
        }
        self.view.column_filters.clear();
        self.view.collapsed_groups.clear();
        self.view.scroll_offset = entry.scroll_offset;
        // 历史项只存像素偏移；会话锚点属于"上一次启动的目录"，不能跟到后退目标上。
        self.view.restore_anchor = None;
        self.view.restore_remainder = 0;
        self.selection = entry.selection;
        self.status = TabStatus::Loading;
    }
}

/// 最近关闭的标签最多记多少个。再多用户也记不住，只是白占内存。
const CLOSED_LIMIT: usize = 16;

/// 保留本次运行中的前进后退栈，不把历史位置写进会话文件。
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTab {
    pub history: NavigationHistory,
    pub location: EntryId,
    pub title: String,
    pub view: ViewState,
}

/// 标签菜单中以所点标签为基准的批量关闭范围。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabCloseScope {
    Others,
    Right,
}

/// 标签页集合。集合非空时，`active` 指向其中一个标签。
#[derive(Debug, Default)]
pub struct TabManager {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: u64,
    /// 最近关闭的标签，后进先出（`Ctrl+Shift+T` 恢复）。
    closed: Vec<ClosedTab>,
}

impl TabManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&mut self, location: EntryId, title: impl Into<String>) -> TabId {
        let id = TabId(self.next_id);
        self.push(Tab::new(id, location, title.into()), true)
    }

    /// 增加一个后台标签。空窗口里的首个标签自动成为活动项。
    pub fn open_background(&mut self, location: EntryId, title: impl Into<String>) -> TabId {
        let id = TabId(self.next_id);
        self.push(Tab::new(id, location, title.into()), false)
    }

    /// 在源标签之后创建独立标签，沿用浏览位置与当前视图，从新的历史开始。
    pub(crate) fn duplicate_after(&mut self, source: &TabId) -> Option<TabId> {
        let index = self.tabs.iter().position(|tab| &tab.id == source)?;
        let source = &self.tabs[index];
        let id = TabId(self.next_id);
        let mut tab = Tab::new(id.clone(), source.location.clone(), source.title.clone());
        tab.view.mode = source.view.mode;
        tab.view.sort = source.view.sort;
        tab.view.column_filters.clone_from(&source.view.column_filters);
        if let Some(search) = source.search() {
            tab.record_search(search.clone());
        }
        self.next_id += 1;
        self.tabs.insert(index + 1, tab);
        Some(id)
    }

    /// 接收另一个窗口的标签，为它分配本窗口的身份。
    pub(crate) fn attach(&mut self, mut tab: Tab) -> TabId {
        tab.id = TabId(self.next_id);
        self.push(tab, true)
    }

    fn push(&mut self, tab: Tab, activate: bool) -> TabId {
        self.next_id += 1;
        let id = tab.id.clone();
        self.tabs.push(tab);
        if activate || self.active.is_none() {
            self.active = Some(id.clone());
        }
        id
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// 可变访问全部标签。只用于"批量恢复视图状态"这类整体初始化，
    /// 不提供单标签的可变借用——那样会绕过 `activate` / `close` 维护的 `active` 不变式。
    pub fn tabs_mut(&mut self) -> &mut [Tab] {
        &mut self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_id(&self) -> Option<TabId> {
        self.active.clone()
    }

    pub fn active(&self) -> Option<&Tab> {
        let id = self.active.as_ref()?;
        self.tabs.iter().find(|tab| &tab.id == id)
    }

    pub fn active_mut(&mut self) -> Option<&mut Tab> {
        let id = self.active.clone()?;
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn get(&self, id: &TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| &tab.id == id)
    }

    pub fn get_mut(&mut self, id: &TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| &tab.id == id)
    }

    /// 激活指定标签。返回是否真的发生了变化（用于决定要不要触发一次加载）。
    pub fn activate(&mut self, id: &TabId) -> bool {
        if self.active.as_ref() == Some(id) || self.get(id).is_none() {
            return false;
        }
        self.active = Some(id.clone());
        true
    }

    /// 关闭标签，并返回**关闭后应当激活的标签**。
    ///
    /// 语义与 Explorer 一致：关掉活动标签时激活右邻，没有右邻就激活左邻；关到空集返回 `None`。
    pub fn close(&mut self, id: &TabId) -> Option<TabId> {
        let tab = self.detach(id)?;
        self.remember_closed(tab);
        self.active.clone()
    }

    /// 关闭所点标签之外的一组标签，活动项被关闭时落到所点标签。
    pub(crate) fn close_group(&mut self, anchor: &TabId, scope: TabCloseScope) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| &tab.id == anchor) else {
            return false;
        };
        let start = match scope {
            TabCloseScope::Others => 0,
            TabCloseScope::Right => index + 1,
        };
        let old_len = self.tabs.len();
        // 从右向左记录关闭，恢复时会从最接近左侧的被关闭标签开始。
        for position in (start..old_len).rev().filter(|position| *position != index) {
            let tab = self.tabs.remove(position);
            if self.active.as_ref() == Some(&tab.id) {
                self.active = Some(anchor.clone());
            }
            self.remember_closed(tab);
        }
        self.tabs.len() != old_len
    }

    fn remember_closed(&mut self, tab: Tab) {
        self.closed.push(ClosedTab {
            history: tab.history,
            location: tab.location,
            title: tab.title,
            view: tab.view,
        });
        if self.closed.len() > CLOSED_LIMIT {
            self.closed.remove(0);
        }
    }

    /// 移出标签。拖出与关闭共用邻居选择规则，恢复关闭的标签时仍只访问关闭记录。
    pub(crate) fn detach(&mut self, id: &TabId) -> Option<Tab> {
        let index = self.tabs.iter().position(|tab| &tab.id == id)?;
        let tab = self.tabs.remove(index);
        if self.active.as_ref() == Some(id) {
            let next = index.min(self.tabs.len().saturating_sub(1));
            self.active = self.tabs.get(next).map(|next| next.id.clone());
        }
        Some(tab)
    }

    /// 恢复最近关掉的那个标签，返回新标签的 id。没有可恢复的返回 `None`。
    ///
    /// 视图（模式 / 排序 / 滚动位置）跟着回来，历史栈也一并恢复。
    pub fn reopen_last(&mut self) -> Option<TabId> {
        let closed = self.closed.pop()?;
        let id = self.open(closed.location, closed.title);
        if let Some(tab) = self.get_mut(&id) {
            tab.view = closed.view;
            tab.history = closed.history;
        }
        Some(id)
    }

    /// 还能恢复几个标签。菜单 / 提示文案用得上。
    pub fn closed_count(&self) -> usize {
        self.closed.len()
    }

    /// 拖动标签重排。返回是否真的动了顺序。
    ///
    /// 活动标签跟着 `Tab` 走，而不是跟着下标走——否则拖一下就把用户正在看的目录换掉了。
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        true
    }

    /// 按落点标签的身份插入，源标签移走后再计算目标下标。
    pub fn move_tab_relative(&mut self, source: &TabId, anchor: &TabId, before: bool) -> bool {
        if source == anchor {
            return false;
        }
        let Some(from) = self.tabs.iter().position(|tab| &tab.id == source) else {
            return false;
        };
        let Some(anchor) = self.tabs.iter().position(|tab| &tab.id == anchor) else {
            return false;
        };
        let anchor_after_removal = anchor - usize::from(from < anchor);
        self.move_tab(from, anchor_after_removal + usize::from(!before))
    }

    /// 按给定顺序重排（`TabView` 的 `on_reordered` 只给 key 列表，不给 from/to）。
    ///
    /// 传入的 id 必须恰好覆盖现有标签的集合；对不上（上游漏发、重复）就整体忽略，
    /// 让界面保持在旧顺序，而不是按残缺列表把某些标签挤丢。
    pub fn reorder(&mut self, order: &[TabId]) -> bool {
        if order.len() != self.tabs.len() {
            return false;
        }
        // 先只算下标，不改动 `tabs`：校验失败时不能留下一个"被拆了一半"的标签条。
        let mut indices = Vec::with_capacity(order.len());
        for id in order {
            let Some(index) = self.tabs.iter().position(|tab| &tab.id == id) else {
                return false;
            };
            if indices.contains(&index) {
                return false;
            }
            indices.push(index);
        }

        let mut slots: Vec<Option<Tab>> = self.tabs.drain(..).map(Some).collect();
        self.tabs = indices
            .into_iter()
            .filter_map(|index| slots[index].take())
            .collect();
        true
    }

    /// 活动标签的当前位置。没有标签时返回 `None`。
    pub fn location(&self) -> Option<Arc<EntryId>> {
        self.active().map(|tab| Arc::new(tab.location.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sort::SortKey;
    use std::path::Path;

    fn loc(path: &str) -> EntryId {
        EntryId::from_path(Path::new(path))
    }

    fn search(query: &str) -> SavedSearch {
        SavedSearch {
            query: query.to_string(),
            scope: crate::saved_search::SearchScope::CurrentFolderOnly,
            root: Some("C:/reports".into()),
            show_folders: true,
        }
    }

    #[test]
    fn search_is_one_history_step_and_replay_preserves_forward_targets() {
        let mut tabs = TabManager::new();
        tabs.open(loc("C:/reports"), "reports");
        let tab = tabs.active_mut().unwrap();
        tab.selection = vec![loc("C:/reports/old.txt")];
        tab.view.scroll_offset = [0.0, 90.0];
        tab.record_search(search("r"));
        tab.record_search(search("report"));
        assert_eq!(tab.history.back_len(), 1);
        tab.navigate(loc("C:/reports/sub"), "sub");
        assert!(tab.search().is_none());
        assert_eq!(tab.history.visited(10), [&loc("C:/reports")]);
        tab.go_back();
        assert_eq!(tab.search(), Some(&search("report")));
        tab.record_search(search("report"));
        assert_eq!(tab.history.forward_len(), 1);
        tab.go_back();
        assert!(tab.search().is_none());
        assert_eq!(tab.selection, [loc("C:/reports/old.txt")]);
        assert_eq!(tab.view.scroll_offset, [0.0, 90.0]);
        tab.go_forward_to(1);
        assert_eq!(tab.location, loc("C:/reports/sub"));
        tab.go_back_to(0);
        assert_eq!(tab.search(), Some(&search("report")));
        tab.dismiss_search();
        assert!(!tab.history.can_go_back());
        assert!(tab.search().is_none());
        assert_eq!(tab.go_forward(), Some(&loc("C:/reports/sub")));
    }

    #[test]
    fn duplicated_and_reopened_search_tabs_have_independent_conditions() {
        let mut tabs = TabManager::new();
        let original = tabs.open(loc("C:/reports"), "reports");
        tabs.active_mut().unwrap().record_search(search("first"));
        let copy = tabs.duplicate_after(&original).unwrap();
        assert_eq!(tabs.get(&copy).unwrap().search(), Some(&search("first")));
        tabs.get_mut(&copy).unwrap().record_search(search("second"));
        tabs.close(&copy);
        let reopened = tabs.reopen_last().unwrap();
        assert_eq!(tabs.get(&reopened).unwrap().search(), Some(&search("second")));
        assert_eq!(tabs.get(&original).unwrap().search(), Some(&search("first")));
        tabs.active_mut().unwrap().go_back();
        assert!(tabs.active().unwrap().search().is_none());
    }

    #[test]
    fn navigate_clears_forward_stack() {
        let mut history = NavigationHistory::new(loc("C:/a"));
        history.navigate(loc("C:/b"));
        history.navigate(loc("C:/c"));
        assert_eq!(history.go_back(), Some(&loc("C:/b")));
        assert!(history.can_go_forward());
        // 后退后再导航：前进栈必须清空
        history.navigate(loc("C:/d"));
        assert!(!history.can_go_forward());
        assert_eq!(history.current(), Some(&loc("C:/d")));
    }

    #[test]
    fn visited_lists_backwards_then_forwards_nearest_first() {
        let mut history = NavigationHistory::new(loc("C:/a"));
        history.navigate(loc("C:/b"));
        history.navigate(loc("C:/c"));
        history.go_back(); // 当前位置 C:/b，前进栈里还有 C:/c
        let visited: Vec<String> = history
            .visited(10)
            .into_iter()
            .map(|id| id.as_path().expect("本地路径").display().to_string())
            .collect();
        // 后退栈倒序（最近去过的 C:/b 之前的 C:/a 先出）再补前进栈；
        // 当前目录 C:/b 不该出现。
        assert_eq!(visited, vec!["C:/a", "C:/c"]);
        assert_eq!(history.visited(1).len(), 1);
    }

    #[test]
    fn back_and_forward_roundtrip() {
        let mut history = NavigationHistory::new(loc("C:/a"));
        history.navigate(loc("C:/b"));
        assert_eq!(history.go_back(), Some(&loc("C:/a")));
        assert_eq!(history.go_forward(), Some(&loc("C:/b")));
        assert!(!history.can_go_forward());
    }

    /// 后退 / 前进按钮右键菜单：一次跨多步，越过的项按顺序转进另一侧栈。
    #[test]
    fn multi_step_history_jump_moves_entries_between_stacks() {
        let mut history = NavigationHistory::new(loc("C:/a"));
        history.navigate(loc("C:/b"));
        history.navigate(loc("C:/c"));
        history.navigate(loc("C:/d"));
        // 后退栈最近优先：C:/c、C:/b、C:/a。
        let back: Vec<_> = history
            .back_entries(10)
            .iter()
            .map(|entry| entry.location.clone())
            .collect();
        assert_eq!(back, vec![loc("C:/c"), loc("C:/b"), loc("C:/a")]);

        // 直接退回 C:/b（距当前两步）：越过的 C:/c 进前进栈，最近的一项排在前面。
        assert_eq!(history.go_back_to(1), Some(&loc("C:/b")));
        let forward: Vec<_> = history
            .forward_entries(10)
            .iter()
            .map(|entry| entry.location.clone())
            .collect();
        assert_eq!(forward, vec![loc("C:/c"), loc("C:/d")]);
        assert_eq!(history.current(), Some(&loc("C:/b")));

        // 再前进两步回到 C:/d，前进栈清空。
        assert_eq!(history.go_forward_to(1), Some(&loc("C:/d")));
        assert!(!history.can_go_forward());

        // 越界的下标不改变任何状态（菜单可能拿到过期下标）。
        assert_eq!(history.go_back_to(99), None);
        assert_eq!(history.current(), Some(&loc("C:/d")));
    }

    /// 历史项带着离开时的标题：虚拟位置没有路径，后退菜单靠它显示名字。
    #[test]
    fn history_entries_carry_the_title_they_had_when_left() {
        let mut tabs = TabManager::new();
        tabs.open(loc("C:/a"), "文件夹 A");
        let tab = tabs.active_mut().unwrap();
        tab.navigate(loc("C:/b"), "文件夹 B");
        tab.navigate(EntryId::ThisPc, "此电脑");
        let titles: Vec<_> = tab
            .history
            .back_entries(10)
            .iter()
            .map(|entry| entry.title.as_str())
            .collect();
        assert_eq!(titles, vec!["文件夹 B", "文件夹 A"]);

        // 跨步后退也把标题还原到那一层。
        tab.go_back_to(1);
        assert_eq!(tab.title, "文件夹 A");
    }

    /// 后退 / 前进要回到离开时的滚动位置与选区，而不是重新从顶部开始。
    #[test]
    fn history_restores_the_viewport_and_selection_of_each_entry() {
        let mut tabs = TabManager::new();
        let a = loc("C:/a");
        tabs.open(a.clone(), "a");
        let tab = tabs.active_mut().unwrap();
        tab.view.scroll_offset = [0.0, 320.0];
        tab.selection = vec![loc("C:/a/one.txt")];

        tab.navigate(loc("C:/b"), "b");
        // 新目录从顶部开始，旧选区不跟过去。
        assert_eq!(tab.view.scroll_offset, [0.0, 0.0]);
        assert!(tab.selection.is_empty());

        tab.go_back();
        assert_eq!(tab.location, a);
        assert_eq!(tab.view.scroll_offset, [0.0, 320.0]);
        assert_eq!(tab.selection, vec![loc("C:/a/one.txt")]);

        tab.go_forward();
        assert_eq!(tab.location, loc("C:/b"));
        assert_eq!(tab.view.scroll_offset, [0.0, 0.0]);
        assert!(tab.selection.is_empty());
    }

    /// 记住视口后再换一个目录：前进栈清空，但新目录自己的视口从零开始。
    #[test]
    fn replacing_the_current_location_keeps_its_viewport() {
        let mut history = NavigationHistory::new(loc("C:/a"));
        history.remember_current([0.0, 40.0], &[loc("C:/a/one.txt")], "a");
        history.replace_current(loc("C:/a-renamed"));
        let entry = history.current_entry().expect("当前项存在");
        assert_eq!(entry.location, loc("C:/a-renamed"));
        assert_eq!(entry.scroll_offset, [0.0, 40.0]);
        assert_eq!(entry.selection, vec![loc("C:/a/one.txt")]);
        assert!(!history.can_go_back());
    }

    #[test]
    fn replace_current_does_not_grow_history() {
        let mut history = NavigationHistory::new(loc("C:/a"));
        history.replace_current(loc("C:/a-renamed"));
        assert!(!history.can_go_back());
        assert_eq!(history.current(), Some(&loc("C:/a-renamed")));
    }

    #[test]
    fn folder_column_filters_follow_the_tab_until_it_navigates() {
        use crate::columns::ColumnFilterCriteria;
        use crate::settings::ColumnId;

        let filters = ColumnFilters::from([(ColumnId::Type, ColumnFilterCriteria {
            labels: [String::from("文本文件")].into(),
            today_days: 0,
            show_extension: false,
        })]);
        let mut tabs = TabManager::new();
        let original = tabs.open(loc("C:/documents"), "documents");
        tabs.active_mut().unwrap().view.column_filters.clone_from(&filters);
        let other = tabs.open(loc("C:/documents"), "same folder");
        assert!(tabs.active().unwrap().view.column_filters.is_empty());
        assert!(tabs.activate(&original));
        assert_eq!(tabs.active().unwrap().view.column_filters, filters);
        let copy = tabs.duplicate_after(&original).unwrap();
        assert_eq!(tabs.get(&copy).unwrap().view.column_filters, filters);
        tabs.close(&copy);
        let reopened = tabs.reopen_last().unwrap();
        let carried = tabs.detach(&reopened).unwrap();
        let mut destination = TabManager::new();
        destination.attach(carried);
        let tab = destination.active_mut().unwrap();
        assert_eq!(tab.view.column_filters, filters);
        tab.navigate(loc("C:/other"), "other");
        assert!(tab.view.column_filters.is_empty());
        tab.view.column_filters.clone_from(&filters);
        tab.go_back();
        assert!(tab.view.column_filters.is_empty());
        tab.view.column_filters.clone_from(&filters);
        tab.go_forward();
        assert!(tab.view.column_filters.is_empty());
        assert!(tabs.get(&other).unwrap().view.column_filters.is_empty());
    }

    #[test]
    fn collapsed_groups_belong_to_their_tab_and_clear_on_navigation() {
        let mut tabs = TabManager::new();
        let first = tabs.open(loc("C:/photos"), "photos");
        tabs.active_mut()
            .unwrap()
            .view
            .collapsed_groups
            .insert("2024 年".to_string());
        // 同一目录另开一个标签：折叠态不能串过去。
        tabs.open(loc("C:/photos"), "same folder");
        assert!(tabs.active().unwrap().view.collapsed_groups.is_empty());
        assert!(tabs.activate(&first));
        assert!(tabs.active().unwrap().view.collapsed_groups.contains("2024 年"));

        // 打开 / 后退 / 前进都会换目录，旧分组标题不再适用。
        let tab = tabs.active_mut().unwrap();
        tab.navigate(loc("C:/other"), "other");
        assert!(tab.view.collapsed_groups.is_empty());
        tab.view.collapsed_groups.insert("文档".to_string());
        tab.go_back();
        assert!(tab.view.collapsed_groups.is_empty());
        tab.view.collapsed_groups.insert("文档".to_string());
        tab.go_forward();
        assert!(tab.view.collapsed_groups.is_empty());

        // 关闭后恢复、拖到另一个窗口：折叠态跟着标签走。
        tabs.active_mut()
            .unwrap()
            .view
            .collapsed_groups
            .insert("文档".to_string());
        tabs.close(&first);
        let reopened = tabs.reopen_last().unwrap();
        assert!(tabs.get(&reopened).unwrap().view.collapsed_groups.contains("文档"));
        let carried = tabs.detach(&reopened).unwrap();
        let mut destination = TabManager::new();
        destination.attach(carried);
        assert!(destination
            .active()
            .unwrap()
            .view
            .collapsed_groups
            .contains("文档"));
    }

    #[test]
    fn closing_active_tab_activates_right_neighbour_then_left() {
        let mut manager = TabManager::new();
        let a = manager.open(loc("C:/a"), "a");
        let b = manager.open(loc("C:/b"), "b");
        let c = manager.open(loc("C:/c"), "c");
        assert_eq!(manager.active_id(), Some(c.clone()));

        // 关掉活动标签 c，右邻不存在 → 左邻
        assert_eq!(manager.close(&c), Some(b.clone()));
        // 关掉 b（活动）→ 左邻 a
        assert_eq!(manager.close(&b), Some(a.clone()));
        // 关掉最后一个 → 空
        assert_eq!(manager.close(&a), None);
        assert!(manager.active().is_none());
    }

    #[test]
    fn closing_background_tab_keeps_active() {
        let mut manager = TabManager::new();
        let a = manager.open(loc("C:/a"), "a");
        let b = manager.open(loc("C:/b"), "b");
        assert_eq!(manager.close(&a), Some(b.clone()));
        assert_eq!(manager.active_id(), Some(b));
    }

    #[test]
    fn opening_background_tab_keeps_the_source_location_and_history() {
        let mut manager = TabManager::new();
        let source = manager.open(loc("C:/a"), "a");
        manager.active_mut().unwrap().navigate(loc("C:/b"), "b");

        let background = manager.open_background(loc("C:/parent"), "上级");

        assert_eq!(manager.active_id(), Some(source));
        let active = manager.active().unwrap();
        assert_eq!(active.location, loc("C:/b"));
        assert_eq!(active.history.visited(5), vec![&loc("C:/a")]);
        let new_tab = manager.tabs().last().unwrap();
        assert_eq!(new_tab.id, background);
        assert_eq!(new_tab.location, loc("C:/parent"));
        assert_eq!(new_tab.title, "上级");
        assert!(!new_tab.history.can_go_back());
    }

    #[test]
    fn history_is_bounded() {
        let mut history = NavigationHistory::new(loc("C:/0"));
        for i in 1..=(HISTORY_LIMIT + 50) {
            history.navigate(loc(&format!("C:/{i}")));
        }
        assert_eq!(history.back.len(), HISTORY_LIMIT);
    }

    #[test]
    fn move_tab_keeps_the_active_tab_bound_to_its_contents() {
        let mut manager = TabManager::new();
        let a = manager.open(loc("C:/a"), "a");
        let b = manager.open(loc("C:/b"), "b");
        let c = manager.open(loc("C:/c"), "c");

        // 把 a 拖到最后：活动标签仍是 c（不是"下标 2 变成了 a"）
        assert!(manager.move_tab(0, 2));
        let ids: Vec<&TabId> = manager.tabs().iter().map(|tab| &tab.id).collect();
        assert_eq!(ids, vec![&b, &c, &a]);
        assert_eq!(manager.active_id(), Some(c));
        assert_eq!(manager.active().map(|tab| tab.title.as_str()), Some("c"));
    }

    #[test]
    fn move_tab_rejects_out_of_range() {
        let mut manager = TabManager::new();
        manager.open(loc("C:/a"), "a");
        assert!(!manager.move_tab(0, 1));
        assert!(!manager.move_tab(0, 0));
        assert_eq!(manager.len(), 1);
    }

    #[test]
    fn dropping_on_either_side_of_a_tab_keeps_the_active_tab() {
        let mut manager = TabManager::new();
        let a = manager.open(loc("C:/a"), "a");
        let b = manager.open(loc("C:/b"), "b");
        let c = manager.open(loc("C:/c"), "c");
        assert!(manager.move_tab_relative(&a, &c, false));
        assert!(manager.move_tab_relative(&c, &b, true));
        assert!(!manager.move_tab_relative(&c, &c, false));

        let ids: Vec<&TabId> = manager.tabs().iter().map(|tab| &tab.id).collect();
        assert_eq!(ids, vec![&c, &b, &a]);
        assert_eq!(manager.active_id(), Some(c));
    }

    #[test]
    fn reorder_accepts_only_complete_permutations() {
        let mut manager = TabManager::new();
        let a = manager.open(loc("C:/a"), "a");
        let b = manager.open(loc("C:/b"), "b");
        let c = manager.open(loc("C:/c"), "c");

        assert!(manager.reorder(&[c.clone(), a.clone(), b.clone()]));
        let titles: Vec<&str> = manager.tabs().iter().map(|tab| tab.title.as_str()).collect();
        assert_eq!(titles, vec!["c", "a", "b"]);

        // 缺一个 / 有重复：整体忽略，顺序不变
        assert!(!manager.reorder(&[c.clone(), a.clone()]));
        assert!(!manager.reorder(&[a.clone(), a.clone(), b.clone()]));
        let titles: Vec<&str> = manager.tabs().iter().map(|tab| tab.title.as_str()).collect();
        assert_eq!(titles, vec!["c", "a", "b"]);
        assert_eq!(manager.active_id(), Some(c));
    }

    #[test]
    fn reopening_restores_back_and_forward_stacks() {
        let mut manager = TabManager::new();
        let id = manager.open(loc("C:/a"), "a");
        let tab = manager.get_mut(&id).unwrap();
        tab.navigate(loc("C:/b"), "b");
        tab.navigate(loc("C:/c"), "c");
        tab.go_back();
        manager.close(&id);
        let new_id = manager.reopen_last().unwrap();
        let tab = manager.get_mut(&new_id).unwrap();
        assert_eq!(tab.location, loc("C:/b"));
        assert_eq!(tab.go_forward(), Some(&loc("C:/c")));
        tab.go_back();
        assert_eq!(tab.go_back(), Some(&loc("C:/a")));
    }

    #[test]
    fn closed_tabs_reopen_with_their_view() {
        let mut manager = TabManager::new();
        let first = manager.open(loc("C:/a"), "a");
        let second = manager.open(loc("C:/b"), "b");
        if let Some(tab) = manager.get_mut(&second) {
            tab.view.mode = ViewMode::List;
            tab.view.sort.key = SortKey::Size;
            tab.view.scroll_offset = [12.0, 42.0];
        }

        manager.close(&second);
        assert_eq!(manager.len(), 1);
        assert_eq!(manager.closed_count(), 1);

        let reopened = manager.reopen_last().expect("应当能恢复");
        let tab = manager.get(&reopened).expect("恢复出来的标签存在");
        assert_eq!(tab.location, loc("C:/b"));
        assert_eq!(tab.title, "b");
        assert_eq!(tab.view.mode, ViewMode::List);
        assert_eq!(tab.view.sort.key, SortKey::Size);
        assert_eq!(tab.view.scroll_offset, [12.0, 42.0], "滚动位置也应当回来");
        assert_eq!(manager.active_id(), Some(reopened));
        assert_eq!(manager.closed_count(), 0);
        assert_eq!(first, manager.tabs()[0].id);
    }

    #[test]
    fn reopen_is_last_in_first_out_and_bounded() {
        let mut manager = TabManager::new();
        let ids: Vec<TabId> = (0..(CLOSED_LIMIT + 4))
            .map(|index| manager.open(loc(&format!("C:/{index}")), format!("{index}")))
            .collect();
        for id in &ids {
            manager.close(id);
        }
        assert_eq!(manager.closed_count(), CLOSED_LIMIT, "只留最近 N 个");

        // 后关的先回来。
        let last = manager.reopen_last().expect("有可恢复的");
        assert_eq!(
            manager.get(&last).map(|tab| tab.title.clone()),
            Some(format!("{}", CLOSED_LIMIT + 3))
        );
    }

    #[test]
    fn reopen_without_history_reports_none() {
        let mut manager = TabManager::new();
        assert!(manager.reopen_last().is_none());
        assert_eq!(manager.closed_count(), 0);
    }
}

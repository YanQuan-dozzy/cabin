use super::*;

impl AppCore {
    /// 打开一个新标签并定位到该位置。
    pub fn open_tab(&mut self, location: EntryId, title: impl Into<String>) -> TabId {
        // 新标签会抢走活动态，先把旧标签的选择按身份记下来。
        self.remember_selection();
        let id = self.tabs.open(location, title);
        self.clear_tab_listing();
        id
    }

    /// 切换活动位置后清空原列表，重算当前位置类型，不启动目录枚举。
    pub fn clear_tab_listing(&mut self) {
        self.entries = Arc::default();
        self.entries_epoch = self.entries_epoch.wrapping_add(1);
        self.all_entries = Arc::default();
        self.selection.clear();
        self.refresh_folder_kind();
    }

    /// 把当前列表里的选择按**身份**记到活动标签上。离开标签或目录前调用。
    ///
    /// 行号只在当前列表里成立；换标签后列表换成别的目录，必须存 `EntryId`。
    /// 后退 / 前进前也要调用：历史项会带走这份选择。
    pub fn remember_selection(&mut self) {
        // 挂起搜索或切换标签时，结果选区由搜索快照负责，不能冲掉浏览目录的选择。
        if self.searching || self.tabs.active().is_some_and(|tab| tab.search().is_some()) {
            return;
        }
        let remembered = self.selected_ids();
        let empty = self.entries.is_empty();
        if let Some(tab) = self.tabs.active_mut()
            .filter(|tab| !(empty && matches!(tab.status, TabStatus::Loading)))
        {
            // 快速切回再切出时，列表可能还没加载；空占位不能覆盖待还原的身份。
            tab.selection = remembered;
        }
    }

    /// 当前标签上次离开时选中的项（按身份）。视图层在加载完成时按它还原选择。
    pub fn remembered_selection(&self) -> Vec<EntryId> {
        self.tabs
            .active()
            .map(|tab| tab.selection.clone())
            .unwrap_or_default()
    }

    // —— 标签页 ——

    /// 按索引激活标签，返回该标签的位置（本地路径 / 虚拟位置都以 `EntryId` 返回）。
    ///
    /// 视图层拿到位置后要重新加载：`AppCore` 只保存「当前目录的内容」一份，
    /// 每个标签各存一份列表会让内存随标签数线性增长，而切标签本来就要重新读盘。
    pub fn switch_tab(&mut self, index: usize) -> Option<EntryId> {
        // 切走之前把选择记在当前标签上；切回来时视图层按身份还原。
        self.remember_selection();
        let id = self.tabs.tabs().get(index)?.id.clone();
        if !self.tabs.activate(&id) {
            return None;
        }
        self.clear_tab_listing();
        self.tabs.active().map(|tab| tab.location.clone())
    }

    /// 复制指定标签并激活副本，返回它的浏览位置。
    pub fn duplicate_tab(&mut self, source: &TabId) -> Option<EntryId> {
        let id = self.tabs.duplicate_after(source)?;
        self.remember_selection();
        self.tabs.activate(&id);
        self.clear_tab_listing();
        self.tabs.active().map(|tab| tab.location.clone())
    }

    /// 关闭标签；返回关闭后需要展示的位置（关到空集返回 `None`，视图层负责补一个新标签）。
    ///
    /// 只有关掉**当前**标签才清空列表：关后台标签时把活动标签的内容也清掉，
    /// 会让用户正在看的目录白闪一次再重读。
    pub fn close_tab(&mut self, index: usize) -> Option<EntryId> {
        let id = self.tabs.tabs().get(index)?.id.clone();
        let was_active = self.tabs.active_id().as_ref() == Some(&id);
        self.tabs.close(&id)?;
        if was_active {
            self.clear_tab_listing();
        } else {
            self.refresh_folder_kind();
        }
        self.tabs.active().map(|tab| tab.location.clone())
    }

    /// 批量关闭标签。活动标签仍存在时保留当前列表与选区。
    pub fn close_tab_group(&mut self, anchor: &TabId, scope: TabCloseScope) -> bool {
        let was_active = self.tabs.active_id();
        if !self.tabs.close_group(anchor, scope) {
            return false;
        }
        if self.tabs.active_id() != was_active {
            self.clear_tab_listing();
        }
        true
    }

    /// 取得标签在新窗口启动所需的状态。原窗口保留标签，直到新窗口确认已经接收。
    pub fn tab_for_transfer(&self, id: &TabId) -> Option<Tab> {
        let mut tab = self.tabs.get(id)?.clone();
        // 刚切回的标签还在加载时，列表没有恢复选择，应使用标签已保存的身份。
        let awaiting_listing = matches!(tab.status, TabStatus::Loading) && self.entries.is_empty();
        if self.tabs.active_id().as_ref() == Some(id) && !awaiting_listing && !self.searching {
            tab.selection = self.selected_ids();
        }
        Some(tab)
    }

    /// 新窗口接收标签并激活它，返回本窗口分配的标签身份。
    pub fn attach_tab(&mut self, tab: Tab) -> TabId {
        self.attach_tab_at(tab, self.tabs.len())
    }

    /// 在指定位置接收并激活另一窗口的标签。超过末尾的落点按追加处理。
    pub fn attach_tab_at(&mut self, tab: Tab, index: usize) -> TabId {
        self.remember_selection();
        let id = self.tabs.attach(tab);
        let last = self.tabs.len() - 1;
        self.tabs.move_tab(last, index.min(last));
        self.clear_tab_listing();
        id
    }

    /// 新窗口接收成功后移出来源标签，保留原窗口的关闭记录。
    pub fn remove_transferred_tab(&mut self, id: &TabId) -> bool {
        let was_active = self.tabs.active_id().as_ref() == Some(id);
        if self.tabs.detach(id).is_none() {
            return false;
        }
        if was_active {
            self.clear_tab_listing();
        }
        true
    }
}

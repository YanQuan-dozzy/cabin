use super::*;

impl ExplorerView {
    /// 用户固定项只存路径：云存储属性问一次系统（CfAPI 同步根）并缓存。
    ///
    /// 不能每帧都问：`navigation_items` 在渲染路径上，而这是一次文件系统调用。
    pub(in crate::explorer) fn pinned_path_cloud(&self, path: &Path) -> cabin_core::cloud::CloudTraits {
        if let Some(traits) = self.pinned_cloud.borrow().get(path).copied() {
            return traits;
        }
        let traits = cabin_fs_win::path_cloud_traits(path);
        self.pinned_cloud
            .borrow_mut()
            .insert(path.to_path_buf(), traits);
        traits
    }
    /// 导航窗格最终显示的顺序：用户固定项在前，系统项按 Shell 顺序，路径去重。
    pub(in crate::explorer) fn navigation_items(&self) -> Vec<NavPlace> {
        let mut items =
            merge_navigation_items(&self.pinned, &self.quick_access, &self.hidden_quick_access);
        for item in &mut items {
            // Shell 给过的项已经带属性；本地固定项要按路径补一次。
            if !item.cloud.is_cloud() {
                item.cloud = self.pinned_path_cloud(&item.path);
            }
        }
        items.retain(|item| !self.cloud_hidden(item.cloud));
        items
    }
    /// 仅查询当前可见的 Shell 项。隐藏后可以在 Cabin 再次固定这个目录。
    pub(in crate::explorer) fn quick_access_system_item(&self, path: &Path) -> Option<&NavPlace> {
        if self.hidden_quick_access.contains(path) {
            return None;
        }
        self.quick_access.iter().find(|item| same_path(&item.path, path))
    }
    pub(in crate::explorer) fn quick_access_is_pinned(&self, path: &Path) -> bool {
        self.pinned.contains(path)
            || self.quick_access_system_item(path).is_some_and(|item| item.pinned == Some(true))
    }
    /// 从 Cabin 的快速访问中移除一个自动显示的目录。
    pub(in crate::explorer) fn remove_from_quick_access(&mut self, path: &Path) {
        if self.quick_access_is_pinned(path) || self.quick_access_system_item(path).is_none() {
            return;
        }
        // 「已移除」清单与固定项共用 `PinnedFolders`，但它不是固定项，不受 20 条上限约束；
        // 以前走到上限后 `pin` 返回 false，菜单点了既不改列表也不提示，看起来像没反应。
        if self.hidden_quick_access.insert(path.to_path_buf()) {
            save_hidden_quick_access(&self.hidden_quick_access);
        }
        self.notice = Some(tr("已从 Cabin 快速访问移除").to_string());
    }

    /// 丢掉已经不在系统清单里的「已移除」记录。
    ///
    /// 原生「从快速访问中移除」删掉的是当时那条记录；目录以后重新出现在固定 / 常用里时
    /// 应该照常显示。记录只在系统清单仍列着它时继续生效，否则会把它以后的再次出现也藏掉。
    pub(in crate::explorer) fn prune_hidden_quick_access(&mut self) {
        let present: Vec<PathBuf> = self
            .hidden_quick_access
            .paths()
            .iter()
            .filter(|path| self.quick_access.iter().any(|item| same_path(&item.path, path)))
            .cloned()
            .collect();
        if present.len() == self.hidden_quick_access.paths().len() {
            return;
        }
        self.hidden_quick_access = PinnedFolders::new(present);
        save_hidden_quick_access(&self.hidden_quick_access);
    }
    pub(in crate::explorer) fn toggle_pin(&mut self, context: &ComponentContext<Self>) {
        let Some(path) = self.current_path() else {
            return;
        };
        self.toggle_pin_at(path, context);
    }

    /// 固定 / 取消固定一个目录（当前文件夹与条目右键共用）。
    ///
    /// 取消系统固定项时先从 Cabin 移除，再交给 Shell；常用推荐仍可正常显示。
    pub(in crate::explorer) fn toggle_pin_at(
        &mut self,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        let system_pinned = self
            .quick_access_system_item(&path)
            .is_some_and(|item| item.pinned == Some(true));
        if !system_pinned && !self.pinned.contains(&path) {
            if self.pinned.pin(path.clone()) {
                save_pinned_folders(&self.pinned);
                // 重新固定时解除本地隐藏，否则导航区仍然看不到它。
                if self.hidden_quick_access.unpin(&path) {
                    save_hidden_quick_access(&self.hidden_quick_access);
                }
                // 新固定项可能不在启动时的图标清单里；补一轮图标取数。
                self.load_nav_icons(context);
                self.load_quick_tiles(context);
                self.notice = Some(tr("已固定到快速访问").to_string());
            }
            return;
        }
        if self.pinned.unpin(&path) {
            save_pinned_folders(&self.pinned);
        }
        self.load_nav_icons(context);
        if system_pinned {
            // 未刷新系统列表时仍需立刻从 Cabin 隐藏，避免一帧后又读到旧固定状态。
            // 用 `insert`：「已移除」簿记不受固定项的 20 条上限约束。
            if self.hidden_quick_access.insert(path.clone()) {
                save_hidden_quick_access(&self.hidden_quick_access);
            }
            context.spawn_background(move |_| {
                Msg::QuickAccessUnpinned(
                    unpin_from_quick_access(&path).map_err(|error| error.to_string()),
                )
            });
        } else {
            self.notice = Some(tr("已从快速访问取消固定").to_string());
        }
    }
    /// 「查看 → 窗格 → 详细信息窗格」。
    ///
    /// 与预览窗格是单选关系（原生点一个会关掉另一个）：两者都占右侧 / 下方，
    /// 同时开会把列表挤成一条。
    pub(in crate::explorer) fn toggle_details_pane(&mut self) {
        self.set_details_pane(!self.core.settings.details_pane);
    }

    /// 直接设定详细信息窗格（菜单开关与设置窗口共用）。
    pub(in crate::explorer) fn set_details_pane(&mut self, visible: bool) {
        self.core.settings.details_pane = visible;
        if visible && self.preview.visible {
            self.preview.visible = false;
            self.core.settings.preview_pane = false;
            self.preview.clear();
        }
        self.persist_settings();
    }
    /// 「查看 → 窗格 → 导航窗格」：整块收起 / 展开。宽度落盘，下次启动保持。
    pub(in crate::explorer) fn toggle_nav_pane(&mut self) {
        self.core.settings.nav_pane = !self.core.settings.nav_pane;
        // 窗格收起后行不再渲染，悬停展开的计时也没有意义。
        self.nav_spring = None;
        self.bump_rows();
        self.persist_settings();
    }
}

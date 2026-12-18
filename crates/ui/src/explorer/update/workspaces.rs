//! 命名工作区与文件变更时间线的消息处理（B4 / B7）。
//!
//! 两者都没有 Shell 侧的新能力：工作区就是把「会话快照」另存成可命名的多份，
//! 时间线就是把「撤销栈写入」同一个动作再记一条。放在同一个文件里，是因为它们共享
//! 一个入口（Win10 的「文件」Backstage 菜单）和一套「打开对话框 → 正文里操作」的形态。

use super::super::*;

impl ExplorerView {
    pub(in crate::explorer) fn update_workspaces(
        &mut self,
        message: Msg,
        _context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::OpenWorkspaces => {
                let draft = self.default_workspace_name();
                self.dialog = Some(DialogState {
                    kind: DialogKind::Workspaces { draft },
                    draft: String::new(),
                });
            }
            Msg::OpenActivity => {
                self.dialog = Some(DialogState {
                    kind: DialogKind::Activity,
                    draft: String::new(),
                });
            }
            Msg::WorkspaceDraft(text) => {
                if let Some(dialog) = &mut self.dialog {
                    if let DialogKind::Workspaces { draft } = &mut dialog.kind {
                        *draft = text;
                    }
                }
            }
            Msg::WorkspaceSave => {
                let draft = match &self.dialog {
                    Some(DialogState { kind: DialogKind::Workspaces { draft }, .. }) => draft.clone(),
                    _ => return,
                };
                self.save_workspace_named(&draft);
            }
            Msg::WorkspaceRestore(name) => {
                if self.workspaces.get(&name).is_none() {
                    self.notice = Some(tr_args("{name}：工作区不存在", &[("name", &name)]));
                    return;
                }
                // 恢复会关掉当前窗口所有标签：先确认，别让一次点击丢掉整组导航历史。
                let tabs = self.core.tabs.tabs().len();
                self.dialog = Some(DialogState {
                    kind: DialogKind::WorkspaceRestoreConfirm { name, tabs },
                    draft: String::new(),
                });
            }
            Msg::WorkspaceDelete(name) => {
                // 删除工作区是唯一不可恢复的用户数据删除：先确认，且默认焦点在取消。
                self.dialog = Some(DialogState {
                    kind: DialogKind::WorkspaceDeleteConfirm { name },
                    draft: String::new(),
                });
            }
            Msg::ActivityClear => self.core.activity.clear(),
            _ => {}
        }
    }

    /// 删掉一条保存的工作区。
    ///
    /// 只动 `workspaces.txt` 里的这一条，不碰任何文件或标签；确认框由调用方负责。
    pub(in crate::explorer) fn delete_workspace(&mut self, name: &str) {
        if self.workspaces.remove(name) {
            save_workspace_book(&self.workspaces);
            self.notice = Some(tr_args("已删除工作区「{name}」。", &[("name", name)]));
        }
    }

    /// 把当前窗口的标签集合存成同名 / 新工作区。
    ///
    /// 快照走 `session_snapshot`：它已经带了位置、视图、筛选与还原点，
    /// 虚拟位置也在这里做了 PIDL 持久化，所以工作区与「关窗再启动」看到的是同一份数据。
    pub(in crate::explorer) fn save_workspace_named(&mut self, draft: &str) {
        let session = self.session_snapshot();
        match self.workspaces.save(draft, session) {
            Some(_) => {
                let name = cabin_core::workspace::sanitize_name(draft).unwrap_or_default();
                save_workspace_book(&self.workspaces);
                // 保存后把草稿换成规范化后的名字：对话框里看到的应与文件里一致。
                if let Some(dialog) = &mut self.dialog {
                    if let DialogKind::Workspaces { draft } = &mut dialog.kind {
                        *draft = name.clone();
                    }
                }
                self.notice = Some(tr_args("已保存工作区「{name}」。", &[("name", &name)]));
            }
            // 名字为空或当前窗口没有可恢复的标签：只提示，不写半条记录。
            None => {
                self.notice =
                    Some(tr("工作区名称不能为空，且当前窗口没有可保存的标签。").to_string());
            }
        }
    }

    /// 用工作区里的标签替换当前窗口的标签集合。
    ///
    /// 与启动恢复共用 `restored_tabs_with`：失效目录被跳过、虚拟位置交回 Shell 验证、
    /// 视图 / 查询 / 还原点按标签挂回。区别只是「放在已经在跑的窗口里」而不是建窗之前，
    /// 所以新标签先按后台标签建好（不立刻读盘），最后只加载活动标签。
    pub(in crate::explorer) fn restore_workspace(
        &mut self,
        name: &str,
        context: &ComponentContext<Self>,
    ) {
        let Some(session) = self.workspaces.get(name).map(|workspace| workspace.session.clone())
        else {
            self.notice = Some(tr_args("{name}：工作区不存在", &[("name", name)]));
            return;
        };
        let hide_cloud = self.core.settings.hide_cloud_locations;
        let mut resolve = |bytes: &[u8]| -> Option<EntryId> {
            self.shell
                .as_ref()
                .and_then(|host| host.restore_virtual_location(bytes.to_vec()).ok().flatten())
        };
        let (tabs, active) = super::super::persistence::restored_tabs_with(
            &session,
            true,
            hide_cloud,
            &mut resolve,
        );
        if tabs.is_empty() {
            self.notice = Some(tr("这套工作区里没有还能打开的标签。").to_string());
            return;
        }
        self.remember_listing_scroll();
        let previous: Vec<TabId> = self.core.tabs.tabs().iter().map(|tab| tab.id.clone()).collect();
        let mut opened: Vec<TabId> = Vec::with_capacity(tabs.len());
        for tab in &tabs {
            let title = self.workspace_tab_title(&tab.location);
            let id = self.core.tabs.open_background(tab.location.clone(), title);
            if let Some(restored) = self.core.tabs.get_mut(&id) {
                if let Some(view) = tab.view {
                    restored.view.mode = view.mode;
                    restored.view.sort.key = view.sort;
                    restored.view.sort.direction = view.direction;
                }
                if let Some(search) = &tab.search {
                    restored.record_search(search.clone());
                }
                if let Some(restore) = &tab.restore {
                    restored.view.restore_anchor = restore.anchor.clone();
                    restored.view.restore_remainder = restore.remainder;
                    restored.selection = restore.selection.clone();
                }
            }
            opened.push(id);
        }
        for id in &previous {
            self.core.tabs.close(id);
        }
        let target = opened
            .get(active.unwrap_or(0))
            .or_else(|| opened.first())
            .cloned();
        if let Some(id) = target {
            self.core.tabs.activate(&id);
        }
        self.reset_tab_transients();
        self.icon_px = self.theme.tokens.icon_px(self.core.view_mode());
        self.sync_qat_hit_area();
        if let Some(location) = self.core.tabs.active().map(|tab| tab.location.clone()) {
            self.restore_active_tab(location, context);
        }
        self.persist_settings();
        self.persist_session();
        self.notice = Some(tr_args("已恢复工作区「{name}」。", &[("name", name)]));
    }

    /// 新建工作区时的默认名字：「工作区 N」，N 取已有条数 + 1。
    ///
    /// 只是给输入框一个能直接按「保存」的起点；重名会被 `save` 当成覆盖，不报错。
    fn default_workspace_name(&self) -> String {
        format!("{} {}", tr("工作区"), self.workspaces.len() + 1)
    }

    /// 与启动恢复同一套标题规则（原生标签就是文件夹名 / 语义位置名）。
    fn workspace_tab_title(&self, location: &EntryId) -> String {
        match location {
            EntryId::ThisPc => tr("此电脑").to_string(),
            EntryId::Gallery => tr("图库").to_string(),
            EntryId::RecycleBin => tr("回收站").to_string(),
            EntryId::Network => tr("网络").to_string(),
            EntryId::Path(path) => title_for(path),
            _ => self.home_label().to_string(),
        }
    }
}


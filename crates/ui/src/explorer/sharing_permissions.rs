//! 功能区和快速访问工具栏共用的共享权限命令状态。

use cabin_shell_win::{SharingPermissionCapabilities, SharingPermissionCommand};

use super::*;

#[derive(Default)]
pub(super) struct SharingPermissions {
    items: Vec<EntryId>,
    pub(super) generation: u64,
    capabilities: SharingPermissionCapabilities,
    query: Option<ComponentTask>,
    invoking: Option<ComponentTask>,
}

pub(super) fn label(command: SharingPermissionCommand) -> &'static str {
    match command {
        SharingPermissionCommand::SpecificPeople => "特定人员…",
        SharingPermissionCommand::RemoveAccess => "删除访问权限",
        SharingPermissionCommand::AdvancedSecurity => "高级安全",
    }
}

impl ExplorerView {
    fn sharing_permissions_targets(&self) -> Vec<EntryId> {
        let pinned = self.core.settings.qat.iter().any(|command| {
            matches!(
                command,
                QatCommand::ShareWith | QatCommand::RemoveAccess | QatCommand::AdvancedSecurity
            )
        });
        if self.theme.tokens.command_area != CommandArea::Ribbon
            || (self.effective_ribbon_tab() != RibbonTab::Share && !pinned)
        {
            return Vec::new();
        }
        let mut items = Vec::with_capacity(self.core.selection.len());
        let multiple = self.core.selection.len() > 1;
        for index in self.core.selection.iter() {
            let Some(entry) = self.core.entry(index) else { return Vec::new() };
            if entry.id.as_path().is_none() || (multiple && entry.is_dir) {
                return Vec::new();
            }
            items.push(entry.id.clone());
        }
        items
    }

    pub(super) fn sync_sharing_permissions(&mut self, context: &ComponentContext<Self>) {
        let items = self.sharing_permissions_targets();
        let state = &mut self.sharing_permissions;
        if state.invoking.as_ref().is_some_and(ComponentTask::is_rejected) {
            state.invoking = None;
            state.items.clear();
            self.notice = Some(tr("未收到系统共享权限命令的结果").to_string());
        }
        if state.items == items && !state.query.as_ref().is_some_and(ComponentTask::is_rejected) {
            return;
        }
        if let Some(query) = state.query.take() {
            query.cancel();
        }
        state.generation = state.generation.wrapping_add(1);
        state.capabilities = SharingPermissionCapabilities::default();
        state.items = items;
        if state.items.is_empty() {
            return;
        }
        if let Some(host) = self.shell.clone() {
            let generation = state.generation;
            let items = state.items.clone();
            state.query = Some(context.spawn_background(move |cancel| {
                let capabilities = if cancel.is_cancelled() {
                    SharingPermissionCapabilities::default()
                } else {
                    host.sharing_permission_capabilities(items).unwrap_or_default()
                };
                Msg::SharingPermissionsLoaded { generation, capabilities }
            }));
        }
    }

    pub(super) fn accept_sharing_permissions(
        &mut self,
        generation: u64,
        capabilities: SharingPermissionCapabilities,
    ) {
        let state = &mut self.sharing_permissions;
        if state.generation == generation {
            state.query = None;
            state.capabilities = capabilities;
        }
    }

    pub(super) fn sharing_permission_enabled(&self, command: SharingPermissionCommand) -> bool {
        self.hwnd != 0
            && self.sharing_permissions.invoking.is_none()
            && self.sharing_permissions.capabilities.enabled(command)
    }

    pub(super) fn select_sharing_permission(
        &mut self,
        generation: u64,
        command: SharingPermissionCommand,
        context: &ComponentContext<Self>,
    ) {
        if generation != self.sharing_permissions.generation
            || !self.sharing_permission_enabled(command)
            || self.sharing_permissions.items != self.sharing_permissions_targets()
        {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        let items = self.sharing_permissions.items.clone();
        self.notice = None;
        let owner = self.hwnd;
        self.sharing_permissions.invoking = Some(context.spawn_background(move |_| {
            Msg::SharingPermissionDone {
                generation,
                command,
                result: host.invoke_sharing_permission(owner, items, command),
            }
        }));
    }

    pub(super) fn finish_sharing_permission(
        &mut self,
        generation: u64,
        command: SharingPermissionCommand,
        result: PortResult<bool>,
    ) {
        let state = &mut self.sharing_permissions;
        state.invoking = None;
        if state.generation != generation {
            return;
        }
        self.notice = match result {
            Ok(true) => None,
            Ok(false) => Some(tr_args(
                "系统未为当前选择提供「{name}」命令",
                &[("name", tr(label(command)))],
            )),
            Err(error) => Some(tr_args(
                "打开「{name}」失败：{error}",
                &[("name", tr(label(command))), ("error", &error.to_string())],
            )),
        };
        // 返回后重新获取系统状态，权限变化可能改变同一个项目支持的命令。
        state.items.clear();
    }
}

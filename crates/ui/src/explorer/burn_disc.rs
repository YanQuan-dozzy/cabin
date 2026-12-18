//! 共享功能区与快速访问工具栏的系统刻录状态。

use super::*;

#[derive(Default)]
pub(super) struct BurnDisc {
    items: Vec<EntryId>,
    drive_mask: u32,
    pub(super) generation: u64,
    enabled: bool,
    query: Option<ComponentTask>,
    running: Option<ComponentTask>,
}

impl ExplorerView {
    fn burn_disc_targets(&self) -> Vec<EntryId> {
        if self.theme.tokens.command_area != CommandArea::Ribbon
            || (self.effective_ribbon_tab() != RibbonTab::Share
                && !self.core.settings.qat.contains(&QatCommand::BurnDisc))
        {
            return Vec::new();
        }
        let items = self.core.selected_ids();
        if items.iter().any(|item| item.as_path().is_none()) {
            return Vec::new();
        }
        items
    }

    pub(super) fn burn_disc_enabled(&self) -> bool {
        self.burn_disc.enabled && self.burn_disc.running.is_none()
    }

    pub(super) fn sync_burn_disc(&mut self, device_changed: bool, context: &ComponentContext<Self>) {
        let items = self.burn_disc_targets();
        let state = &mut self.burn_disc;
        if state.running.as_ref().is_some_and(ComponentTask::is_rejected) {
            state.running = None;
            self.notice = Some(tr("未收到系统刻录结果").to_string());
        }
        // 同一盘符的介质也可能变化，因此卷通知时重新查询系统状态。
        if state.items == items
            && state.drive_mask == self.drive_mask
            && !device_changed
            && !state.query.as_ref().is_some_and(ComponentTask::is_rejected)
        {
            return;
        }
        if let Some(query) = state.query.take() {
            query.cancel();
        }
        state.items = items;
        state.drive_mask = self.drive_mask;
        state.generation = state.generation.wrapping_add(1);
        state.enabled = false;
        if state.items.is_empty() {
            return;
        }
        if let Some(host) = self.shell.clone() {
            let generation = state.generation;
            let items = state.items.clone();
            state.query = Some(context.spawn_background(move |cancel| {
                let enabled = !cancel.is_cancelled() && host.can_burn_disc(items).unwrap_or(false);
                Msg::BurnDiscCapability { generation, enabled }
            }));
        }
    }

    pub(super) fn accept_burn_disc(&mut self, generation: u64, enabled: bool) {
        if self.burn_disc.generation == generation {
            self.burn_disc.query = None;
            self.burn_disc.enabled = enabled;
        }
    }

    pub(super) fn burn_selected(&mut self, generation: u64, context: &ComponentContext<Self>) {
        if !self.burn_disc_enabled()
            || generation != self.burn_disc.generation
            || self.burn_disc.items != self.burn_disc_targets()
        {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        let items = self.burn_disc.items.clone();
        let owner = self.hwnd;
        self.notice = None;
        self.burn_disc.running = Some(context.spawn_background(move |_| Msg::BurnDiscFinished {
            generation,
            result: host.burn_disc(owner, items),
        }));
    }

    pub(super) fn burn_disc_finished(&mut self, generation: u64, result: PortResult<bool>) {
        self.burn_disc.running = None;
        self.notice = match result {
            Ok(true) => None,
            Ok(false) => {
                if self.burn_disc.generation == generation {
                    self.burn_disc.enabled = false;
                }
                Some(tr("系统未为当前选择提供刻录命令").to_string())
            }
            Err(error) => Some(tr_args(
                "刻录到光盘失败：{error}",
                &[("error", &error.to_string())],
            )),
        };
    }
}

//! 功能区与快速访问工具栏共用的系统打印状态。

use super::*;

#[derive(Default)]
pub(super) struct PrintCommand {
    items: Vec<EntryId>,
    generation: u64,
    enabled: bool,
    query: Option<ComponentTask>,
    printing: Option<ComponentTask>,
}

impl ExplorerView {
    fn print_targets(&self) -> Vec<EntryId> {
        // 自绘弹层（两种观感都用）的「打印」由菜单项开关决定；系统经典菜单里没有这一行，
        // 只有功能区「共享」页签或快速访问工具栏的打印按钮才需要在后台查能力。
        let visible = if self.uses_overlay_menus() {
            self.core.settings.menu_print
        } else {
            self.effective_ribbon_tab() == RibbonTab::Share
                || self.core.settings.qat.contains(&QatCommand::Print)
        };
        if !visible {
            return Vec::new();
        }
        let mut items = Vec::with_capacity(self.core.selection.len());
        for index in self.core.selection.iter() {
            let Some(entry) = self.core.entry(index) else { return Vec::new() };
            if entry.is_dir || entry.id.as_path().is_none() {
                return Vec::new();
            }
            items.push(entry.id.clone());
        }
        items
    }

    pub(super) fn print_command_generation(&self) -> u64 {
        self.print_command.generation
    }

    pub(super) fn print_command_enabled(&self) -> bool {
        self.print_command.enabled && self.print_command.printing.is_none()
    }

    pub(super) fn sync_print_command(&mut self, context: &ComponentContext<Self>) {
        let items = self.print_targets();
        let command = &mut self.print_command;
        if command.printing.as_ref().is_some_and(ComponentTask::is_rejected) {
            command.printing = None;
            self.notice = Some(tr("未收到系统打印结果").to_string());
        }
        if command.items == items && !command.query.as_ref().is_some_and(ComponentTask::is_rejected) {
            return;
        }
        if let Some(query) = command.query.take() {
            query.cancel();
        }
        command.enabled = false;
        command.generation = command.generation.wrapping_add(1);
        command.items = items;
        if command.items.is_empty() {
            return;
        }
        if let Some(host) = self.shell.clone() {
            let generation = command.generation;
            let items = command.items.clone();
            command.query = Some(context.spawn_background(move |_| Msg::PrintCapability {
                generation,
                enabled: host.can_print_selection(items).unwrap_or(false),
            }));
        }
    }

    pub(super) fn accept_print_capability(&mut self, generation: u64, enabled: bool) {
        if self.print_command.generation == generation {
            self.print_command.query = None;
            self.print_command.enabled = enabled;
            // 右键也会改变选择，刚打开菜单时 Shell 很可能还没返回能力。
            if let Some(menu) = &mut self.menu {
                // 导航窗格文件夹的目标菜单里「打印」固定置灰（目录不可打印），
                // 不能被当前选区里文件的打印能力误启。
                if menu.target.is_some() {
                    return;
                }
                for row in &mut menu.rows {
                    if let crate::menu::MenuRow::Item(item) = row {
                        if item.command == Some(crate::menu::MenuCommand::Print(generation)) {
                            item.enabled = enabled && self.print_command.printing.is_none();
                        }
                    }
                }
            }
        }
    }

    pub(super) fn print_selected(&mut self, generation: u64, context: &ComponentContext<Self>) {
        if !self.print_command_enabled()
            || generation != self.print_command.generation
            || self.print_command.items != self.print_targets()
        {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        let items = self.print_command.items.clone();
        self.notice = None;
        self.print_command.printing = Some(context.spawn_background(move |_| {
            Msg::PrintFinished(host.print_selection(items))
        }));
    }

    pub(super) fn print_finished(&mut self, result: PortResult<bool>) {
        self.print_command.printing = None;
        self.notice = match result {
            Ok(true) => None,
            Ok(false) => Some(tr("系统未为当前选择提供打印命令").to_string()),
            Err(error) => Some(tr_args("打印失败：{error}", &[("error", &error.to_string())])),
        };
    }
}

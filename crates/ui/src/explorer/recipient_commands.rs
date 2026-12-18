//! 功能区与快速访问工具栏的邮件和传真附件命令。

use cabin_shell_win::{Recipient, RecipientAvailability};

use super::*;

#[derive(Default)]
pub(super) struct RecipientCommands {
    availability: Option<RecipientAvailability>,
    query: Option<ComponentTask>,
    pending: Option<ComponentTask>,
    generation: u64,
}

impl ExplorerView {
    fn has_attachment_selection(&self) -> bool {
        !self.core.selection.is_empty()
            && self.core.selection.iter().all(|index| {
                self.core.entry(index).is_some_and(|entry| !entry.is_dir && entry.id.as_path().is_some())
            })
    }

    pub(super) fn sync_recipient_commands(&mut self, context: &ComponentContext<Self>) {
        let visible = self.theme.tokens.command_area == CommandArea::Ribbon
            && (self.effective_ribbon_tab() == RibbonTab::Share
                || self.core.settings.qat.iter().any(|command| matches!(command, QatCommand::Email | QatCommand::Fax)));
        let applicable = visible && self.has_attachment_selection();
        let state = &mut self.recipient_commands;
        if state.pending.as_ref().is_some_and(ComponentTask::is_rejected) {
            state.pending = None;
            self.notice = Some(tr("未收到 Windows 的附件操作结果").to_string());
        }
        if !applicable {
            state.availability = None;
            if let Some(task) = state.query.take() {
                task.cancel();
                state.generation = state.generation.wrapping_add(1);
            }
            return;
        }
        if state.availability.is_none() && !state.query.as_ref().is_some_and(|task| !task.is_rejected()) {
            let Some(host) = self.shell.clone() else { return };
            state.generation = state.generation.wrapping_add(1);
            let generation = state.generation;
            state.query = Some(context.spawn_background(move |_| Msg::RecipientProvider {
                generation,
                availability: host.recipient_availability().unwrap_or_default(),
            }));
        }
    }

    pub(super) fn accept_recipient_provider(&mut self, generation: u64, availability: RecipientAvailability) {
        let state = &mut self.recipient_commands;
        if state.generation == generation {
            state.query = None;
            state.availability = Some(availability);
        }
    }

    pub(super) fn recipient_enabled(&self, recipient: Recipient) -> bool {
        let state = &self.recipient_commands;
        if state.pending.is_some() || !self.has_attachment_selection() {
            return false;
        }
        state.availability.is_some_and(|available| match recipient {
            Recipient::Email => available.email,
            Recipient::Fax => available.fax && self.core.selection.len() == 1,
        })
    }

    pub(super) fn compose_recipient(&mut self, recipient: Recipient, context: &ComponentContext<Self>) {
        if !self.recipient_enabled(recipient) {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        let items = self.core.selected_ids();
        self.notice = None;
        self.recipient_commands.pending = Some(context.spawn_background(move |_| Msg::RecipientFinished {
            recipient,
            result: host.compose_recipient(recipient, items),
        }));
    }

    pub(super) fn recipient_finished(&mut self, recipient: Recipient, result: PortResult<()>) {
        self.recipient_commands.pending = None;
        self.notice = result.err().map(|error| {
            let name = match recipient {
                Recipient::Email => "电子邮件",
                Recipient::Fax => "传真",
            };
            tr_args(
                "打开{name}失败：{error}",
                &[("name", name), ("error", &error.to_string())],
            )
        });
    }
}

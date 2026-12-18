//! 文件区的悬停信息由 WinUI 决定何时打开，Shell 元数据在后台补齐。
use std::time::Duration;

use super::*;

// 先等光标停在一个项目上，再把请求送入唯一的 Shell STA。鼠标快速扫过时无需查属性。
const INFO_TIP_LOOKUP_DELAY: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(super) struct ItemInfoTip {
    target: Option<(EntryId, u64)>,
    revision: u64,
    text: Option<Arc<str>>,
    timer: Option<ComponentTimer>,
    task: Option<ComponentTask>,
    cancel: CancelToken,
}

impl ItemInfoTip {
    pub(super) fn clear(&mut self) {
        self.cancel.cancel();
        self.timer = None;
        self.task = None;
        self.target = None;
        self.text = None;
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Drop for ItemInfoTip {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl ExplorerView {
    pub(super) fn track_item_info_tip(&mut self, context: &ComponentContext<Self>) {
        self.item_info_tip.clear();
        let Some(entry) = self
            .row_hover
            .and_then(|index| self.core.visible_entries().get(index))
        else {
            return;
        };
        if self.shell.is_none() {
            return;
        }
        let tip = &mut self.item_info_tip;
        tip.target = Some((entry.id.clone(), self.core.entries_epoch()));
        tip.timer = Some(context.set_timeout(
            INFO_TIP_LOOKUP_DELAY,
            Msg::LookupItemInfoTip(tip.revision),
        ));
    }

    pub(super) fn lookup_item_info_tip(&mut self, revision: u64, context: &ComponentContext<Self>) {
        let (Some(item), Some(shell)) = (
            self.active_info_tip_target(revision).cloned(),
            self.shell.clone(),
        ) else {
            return;
        };
        let tip = &mut self.item_info_tip;
        tip.timer = None;
        tip.cancel = CancelToken::new();
        let cancel = tip.cancel.clone();
        tip.task = Some(context.spawn_background(move |_| {
            let text = shell.info_tip(item, cancel).ok().flatten();
            Msg::ItemInfoTipReady { revision, text }
        }));
    }

    pub(super) fn finish_item_info_tip(&mut self, revision: u64, text: Option<String>) {
        if revision != self.item_info_tip.revision {
            return;
        }
        self.item_info_tip.task = None;
        if let Some(text) = text.filter(|_| self.active_info_tip_target(revision).is_some()) {
            self.item_info_tip.text = Some(text.into());
            // 只更新已实现的行，不动分组身份或滚动位置。
            self.bump_assets();
        }
    }

    pub(super) fn item_info_tip_snapshot(&self) -> Option<(EntryId, Arc<str>)> {
        let tip = &self.item_info_tip;
        Some((
            self.active_info_tip_target(tip.revision)?.clone(),
            Arc::clone(tip.text.as_ref()?),
        ))
    }

    fn active_info_tip_target(&self, revision: u64) -> Option<&EntryId> {
        let tip = &self.item_info_tip;
        let (item, epoch) = tip.target.as_ref()?;
        let entry = self.core.visible_entries().get(self.row_hover?)?;
        (revision == tip.revision
            && *epoch == self.core.entries_epoch()
            && *item == entry.id
            && self.rename.is_none()
            && self.marquee.is_none())
        .then_some(item)
    }
}

pub(super) fn item_info_tip_view(
    row_view: View,
    entry: Option<&Entry>,
    row: &Row,
    shell_tip: Option<&(EntryId, Arc<str>)>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let Some(entry) = entry.filter(|_| !row.editing) else {
        return row_view;
    };
    let text = shell_tip
        .filter(|(id, _)| *id == entry.id)
        .map_or_else(|| basic_item_info_tip(entry, row), |(_, text)| text.to_string());
    row_view.tooltip_with(
        Tooltip::rich(
            TextBlock::new()
                .text(&text)
                .font_family(tokens.font_ui)
                .font_size(tokens.font_size_secondary)
                .text_wrapping(TextWrapping::Wrap),
        )
        .placement(TooltipPlacement::Mouse),
    )
}

fn basic_item_info_tip(entry: &Entry, row: &Row) -> String {
    // 这里使用条目原始数据，详细信息视图的列开关不影响提示。
    let mut lines = Vec::with_capacity(4);
    if entry.is_dir {
        let created = format::timestamp(entry.ctime);
        if !created.is_empty() {
            lines.push(tr_args("创建日期: {created}", &[("created", &created)]));
        }
    }
    lines.push(tr_fill("类型: {}", &[&row.kind]));
    if !entry.is_dir && !entry.is_virtual {
        lines.push(tr_fill("大小: {}", &[&format::size(entry.size, false)]));
    }
    if !row.date.is_empty() {
        lines.push(tr_fill("修改日期: {}", &[&row.date]));
    }
    lines.join("\n")
}

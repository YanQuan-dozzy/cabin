//! 跨窗口移动标签时的落点与接收回执。
use super::*;
use crate::instance_windows::WindowEndpoint;
use cabin_core::tab::Tab;

const TRANSFER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// 从松手的标签捕获可随它移动的浏览状态。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TransferredTab {
    pub tab: Tab,
    pub search: Option<DetachedSearch>,
    pub folder_view: FolderView,
}

/// 交给另一窗口处理的标签和屏幕坐标。
#[derive(Debug)]
pub struct TabTransferRequest {
    pub(super) tab: TransferredTab,
    pub(super) point: (i32, i32),
    pub(super) source: WindowEndpoint,
    pub(super) target: WindowEndpoint,
    pub(super) receipt: Arc<TabTransferReceipt>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TabTransferReply {
    #[default]
    Waiting,
    Accepted,
    OutsideStrip,
    Rejected,
}

#[derive(Debug, Default)]
pub(super) struct TabTransferReceipt(Mutex<TabTransferReply>);

impl TabTransferReceipt {
    pub(super) fn waiting(&self) -> bool {
        *self.0.lock().unwrap_or_else(|error| error.into_inner()) == TabTransferReply::Waiting
    }

    pub(super) fn reply(&self, reply: TabTransferReply) {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if *state == TabTransferReply::Waiting {
            *state = reply;
        }
    }

    fn poll(&self, target_alive: bool, expired: bool) -> Option<TabTransferReply> {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if !target_alive || (*state == TabTransferReply::Waiting && expired) {
            // 先使迟到的接收失效，再允许来源发起另一次移动。
            *state = TabTransferReply::Rejected;
        }
        (*state != TabTransferReply::Waiting).then_some(*state)
    }
}

pub(super) struct PendingTabTransfer {
    pub(super) id: TabId,
    pub(super) point: (i32, i32),
    target: WindowEndpoint,
    receipt: Arc<TabTransferReceipt>,
    started: Instant,
}

impl PendingTabTransfer {
    pub(super) fn new(
        id: TabId,
        point: (i32, i32),
        target: WindowEndpoint,
        receipt: Arc<TabTransferReceipt>,
    ) -> Self {
        Self { id, point, target, receipt, started: Instant::now() }
    }

    pub(super) fn poll(&self) -> Option<TabTransferReply> {
        self.receipt.poll(self.target.is_live(), self.started.elapsed() >= TRANSFER_TIMEOUT)
    }
}

impl Drop for PendingTabTransfer {
    fn drop(&mut self) {
        self.receipt.reply(TabTransferReply::Rejected);
    }
}

/// WinUI 测量的标签条和可见标签，和松手坐标换算到同一个物理客户区。
#[derive(Default)]
pub(super) struct TabDropLayout {
    pub(super) strip: Option<NativeBounds>,
    pub(super) tabs: HashMap<TabId, NativeBounds>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabDropPosition {
    Unmeasured,
    OutsideStrip,
    Insert(usize),
}

impl TabDropLayout {
    pub(super) fn position(&self, point: (i32, i32), tabs: &[Tab]) -> TabDropPosition {
        let Some(strip) = self.strip else {
            return TabDropPosition::Unmeasured;
        };
        if !contains(strip, point) {
            return TabDropPosition::OutsideStrip;
        }
        let index = tabs.iter().enumerate().find_map(|(index, tab)| {
            let bounds = *self.tabs.get(&tab.id)?;
            if !contains(bounds, point) {
                return None;
            }
            let right_half = point.0 - bounds.x >= bounds.width / 2 + bounds.width % 2;
            Some(index + usize::from(right_half))
        });
        TabDropPosition::Insert(index.unwrap_or(tabs.len()))
    }
}

fn contains(bounds: NativeBounds, (x, y): (i32, i32)) -> bool {
    (bounds.x..bounds.x.saturating_add(bounds.width)).contains(&x)
        && (bounds.y..bounds.y.saturating_add(bounds.height)).contains(&y)
}

/// 接到另一窗口时使用源标签的列宽、分组和列集合，避免目的窗口已有的同路径设置盖过它。
pub(super) fn apply_transferred_folder_view(settings: &mut Settings, tab: &TransferredTab) {
    settings.columns = tab.folder_view.columns;
    settings.group_by = tab.folder_view.group;
    if let Some(column_set) = &tab.folder_view.column_set {
        settings.column_set = column_set.clone();
    }
    if let Some(path) = tab.tab.location.as_path() {
        settings.folder_views.remember(&path.to_string_lossy(), tab.folder_view.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::TabManager;

    #[test]
    fn transfer_commits_only_after_an_ack_from_a_live_target() {
        let receipt = TabTransferReceipt::default();
        assert_eq!(receipt.poll(true, false), None);
        receipt.reply(TabTransferReply::Accepted);
        assert_eq!(receipt.poll(true, true), Some(TabTransferReply::Accepted));
        assert_eq!(receipt.poll(false, false), Some(TabTransferReply::Rejected));
    }

    #[test]
    fn late_acceptance_cannot_override_an_expired_drop() {
        let receipt = TabTransferReceipt::default();
        assert_eq!(receipt.poll(true, true), Some(TabTransferReply::Rejected));
        receipt.reply(TabTransferReply::Accepted);
        assert_eq!(receipt.poll(true, false), Some(TabTransferReply::Rejected));
    }

    #[test]
    fn drop_uses_the_tab_half_and_appends_on_the_plus_button() {
        use TabDropPosition::{Insert, OutsideStrip, Unmeasured};

        let mut tabs = TabManager::new();
        let a = tabs.open(EntryId::Home, "A");
        let b = tabs.open(EntryId::Home, "B");
        let bounds = |x, width| NativeBounds { x, y: 7, width, height: 24 };
        let mut layout = TabDropLayout::default();
        assert_eq!(layout.position((30, 8), tabs.tabs()), Unmeasured);
        layout.strip = Some(bounds(8, 200));
        layout.tabs.insert(a, bounds(12, 80));
        layout.tabs.insert(b, bounds(92, 80));

        assert_eq!(layout.position((30, 8), tabs.tabs()), Insert(0));
        assert_eq!(layout.position((52, 8), tabs.tabs()), Insert(1));
        assert_eq!(layout.position((131, 8), tabs.tabs()), Insert(1));
        assert_eq!(layout.position((132, 8), tabs.tabs()), Insert(2));
        assert_eq!(layout.position((189, 8), tabs.tabs()), Insert(2));
        assert_eq!(layout.position((189, 50), tabs.tabs()), OutsideStrip);
    }
}

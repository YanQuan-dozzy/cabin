//! Ctrl+滚轮切换文件视图，采用现有图标和详细信息档位。

use super::*;

const WHEEL_DELTA: i64 = 120;
const ZOOM_LEVELS: [ViewMode; 5] = [
    ViewMode::Details,
    ViewMode::SmallIcons,
    ViewMode::MediumIcons,
    ViewMode::LargeIcons,
    ViewMode::ExtraLargeIcons,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileWheelScope {
    tab: Option<TabId>,
    revision: u64,
    search: Option<u64>,
}

#[derive(Clone, Default)]
pub(super) struct FileWheel {
    scope: Option<FileWheelScope>,
    remainder: i32,
}

impl FileWheel {
    fn add(&mut self, scope: &FileWheelScope, delta: i32) -> i32 {
        if self.scope.as_ref() != Some(scope) {
            self.scope = Some(scope.clone());
            self.remainder = 0;
        }
        let total = i64::from(self.remainder) + i64::from(delta);
        // 有符号余数允许反向的小刻度抵消之前尚未满一格的滚动。
        self.remainder = (total % WHEEL_DELTA) as i32;
        (total / WHEEL_DELTA) as i32
    }
}

fn zoom_view(mode: ViewMode, notches: i32) -> Option<ViewMode> {
    if notches == 0 {
        return None;
    }
    // 从列表、平铺或内容开始，第一格向上进入小图标，向下进入详细信息。
    let index = ZOOM_LEVELS.iter().position(|item| *item == mode)
        .unwrap_or(usize::from(notches < 0));
    let next = (index as i64 + i64::from(notches)).clamp(0, ZOOM_LEVELS.len() as i64 - 1);
    let next = ZOOM_LEVELS[next as usize];
    (mode != next).then_some(next)
}

fn is_file_zoom(info: WheelEventInfo) -> bool {
    info.modifiers == InputModifiers::CONTROL && !info.horizontal && info.delta != 0
}

impl ExplorerView {
    fn file_wheel_scope(&self) -> FileWheelScope {
        FileWheelScope {
            tab: self.core.tabs.active_id(),
            revision: self.revision,
            search: self.core.is_searching().then_some(self.search_token),
        }
    }

    fn file_wheel_enabled(&self) -> bool {
        self.rename.is_none() && self.dialog.is_none() && self.menu.is_none()
            && self.marquee.is_none() && !self.backstage && self.error.is_none()
            // 此电脑页也响应 Ctrl+滚轮切档位（原生在聚合页同样能缩放）；主页没有视图档位。
            && (self.core.is_searching() || !self.is_home())
    }

    pub(super) fn file_pane_wheel(&self, context: &ViewContext<Self>) -> RoutedCallback<WheelEventInfo> {
        let sender = context.sender();
        let scroll_input = self.listing_scroll_input();
        let enabled = self.file_wheel_enabled();
        let scope = self.file_wheel_scope();
        let gesture = Rc::clone(&self.file_wheel);
        RoutedCallback::new(move |info| {
            let mut gesture = gesture.borrow_mut();
            if !enabled || !is_file_zoom(info) {
                if enabled {
                    scroll_input();
                }
                *gesture = FileWheel::default();
                return false;
            }
            let previous = gesture.clone();
            let notches = gesture.add(&scope, info.delta);
            // 高频小刻度先在同步回调里累计。没有完整刻度时无需唤醒组件重建视图。
            if notches == 0 || sender.send(Msg::FileWheel { scope: scope.clone(), notches }) {
                return true;
            }
            *gesture = previous;
            false
        })
    }

    pub(super) fn apply_file_wheel(&mut self, scope: FileWheelScope, notches: i32, context: &ComponentContext<Self>) {
        if self.file_wheel_enabled() && self.file_wheel_scope() == scope {
            if let Some(mode) = zoom_view(self.listing_view_mode(), notches) {
                self.switch_view(mode, context);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_resolution_wheel_accumulates_signed_notches_within_one_view() {
        let mut gesture = FileWheel::default();
        let first = FileWheelScope { tab: None, revision: 1, search: None };
        assert_eq!(gesture.add(&first, 60), 0);
        assert_eq!(gesture.add(&first, -60), 0);
        assert_eq!(gesture.add(&first, 60), 0);
        assert_eq!(gesture.add(&first, 60), 1);
        assert_eq!(gesture.add(&first, -250), -2);
        assert_eq!(gesture.add(&first, -110), -1);
        assert_eq!(gesture.add(&first, 60), 0);
        let next = FileWheelScope { revision: 2, ..first };
        assert_eq!(gesture.add(&next, 60), 0);
    }

    #[test]
    fn wheel_zoom_uses_existing_sizes_and_leaves_the_ends_unchanged() {
        assert_eq!(zoom_view(ViewMode::Details, 1), Some(ViewMode::SmallIcons));
        assert_eq!(zoom_view(ViewMode::SmallIcons, 2), Some(ViewMode::LargeIcons));
        assert_eq!(zoom_view(ViewMode::LargeIcons, -2), Some(ViewMode::SmallIcons));
        assert_eq!(zoom_view(ViewMode::List, 1), Some(ViewMode::SmallIcons));
        assert_eq!(zoom_view(ViewMode::Tiles, -1), Some(ViewMode::Details));
        assert_eq!(zoom_view(ViewMode::Content, 1), Some(ViewMode::SmallIcons));
        assert_eq!(zoom_view(ViewMode::LargeIcons, 0), None);
        assert_eq!(zoom_view(ViewMode::Details, i32::MIN), None);
        assert_eq!(zoom_view(ViewMode::ExtraLargeIcons, i32::MAX), None);
    }

    #[test]
    fn ordinary_horizontal_and_modified_wheel_events_pass_through() {
        let ctrl = WheelEventInfo { delta: 120, horizontal: false, modifiers: InputModifiers::CONTROL };
        assert!(is_file_zoom(ctrl));
        assert!(!is_file_zoom(WheelEventInfo { modifiers: InputModifiers::NONE, ..ctrl }));
        assert!(!is_file_zoom(WheelEventInfo { horizontal: true, ..ctrl }));
        let mut modified = ctrl;
        modified.modifiers |= InputModifiers::SHIFT;
        assert!(!is_file_zoom(modified));
    }
}
